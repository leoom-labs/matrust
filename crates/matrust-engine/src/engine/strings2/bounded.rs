//! Regular subsets of constructs that normally require backtracking.
use super::{MAX_PATTERN, Result};
use fancy_regex::Regex as Backtracking;
use regex::{CaptureLocations, Regex};
use std::borrow::Cow;
use std::ops::Range;
use std::sync::atomic::AtomicBool;

fn literal(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(regex_syntax::is_meta_character)
}

/// In a concatenation of mandatory literal captures and literal text, each
/// numbered reference can be expanded at compile time. Leave every other
/// construct for the normal translator and its explicit diagnostics.
pub(super) fn expand_references(pattern: &str) -> Option<String> {
    if !pattern
        .as_bytes()
        .windows(2)
        .any(|w| w[0] == b'\\' && w[1].is_ascii_digit())
    {
        return None;
    }
    let mut rest = pattern;
    let mut groups = Vec::new();
    let mut out = String::new();
    while !rest.is_empty() {
        if let Some(group) = rest.strip_prefix('(') {
            let (text, tail) = group.split_once(')')?;
            if !literal(text) {
                return None;
            }
            groups.push(text);
            out.push_str(&rest[..rest.len() - tail.len()]);
            rest = tail;
        } else if let Some(reference) = rest.strip_prefix('\\') {
            let digit = *reference.as_bytes().first()?;
            if !matches!(digit, b'1'..=b'9')
                || reference.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            {
                return None;
            }
            out.push_str(groups.get(usize::from(digit - b'1'))?);
            rest = &reference[1..];
        } else {
            let c = rest.chars().next()?;
            if regex_syntax::is_meta_character(c) {
                return None;
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        if out.len() > MAX_PATTERN {
            return None;
        }
    }
    Some(out)
}

struct Edge {
    re: Regex,
    positive: bool,
}

impl Edge {
    fn new(text: &str, positive: bool, behind: bool, ignore_case: bool) -> Option<Self> {
        if text.len() > 256 || !literal(text) {
            return None;
        }
        let escaped = regex::escape(text);
        let expr = if behind {
            format!(r"{escaped}\z")
        } else {
            format!(r"\A{escaped}")
        };
        let re = regex::RegexBuilder::new(&expr)
            .case_insensitive(ignore_case)
            .build()
            .ok()?;
        Some(Self { re, positive })
    }
    fn accepts(&self, text: &str) -> bool {
        self.re.is_match(text) == self.positive
    }
}

// A long repeated literal can force the general matcher to examine a large
// partial match at every position. Knuth-Morris-Pratt also lets an assertion
// fail without restarting a long overlapping search from scratch.
pub(super) struct LiteralSearch {
    before: Option<Edge>,
    after: Option<Edge>,
    bytes: usize,
    chars: Vec<char>,
    prefix: Vec<usize>,
    fold: std::collections::HashMap<char, char>,
}

impl LiteralSearch {
    fn new(body: &str, ignore_case: bool, before: Option<Edge>, after: Option<Edge>) -> Self {
        use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};
        let mut fold = std::collections::HashMap::new();
        let mut chars: Vec<_> = body.chars().collect();
        if ignore_case {
            // Use the same simple Unicode folding as the regular expression.
            // Full lowercase mapping can change the number of characters.
            for c in &mut chars {
                if let Some(&key) = fold.get(c) {
                    *c = key;
                    continue;
                }
                let mut class = ClassUnicode::new([ClassUnicodeRange::new(*c, *c)]);
                class.case_fold_simple();
                // The smallest member is a stable representative for the class.
                // Use ASCII uppercase for the fast lookup below, including
                // patterns that first mention the Kelvin sign or long s.
                *c = class.ranges()[0].start().to_ascii_uppercase();
                for range in class.ranges() {
                    for member in range.start()..=range.end() {
                        fold.insert(member, *c);
                    }
                }
            }
        }
        let mut prefix = vec![0; chars.len()];
        for i in 1..chars.len() {
            prefix[i] = Self::advance(&chars, &prefix, prefix[i - 1], chars[i]);
        }
        Self {
            before,
            after,
            bytes: body.len(),
            chars,
            prefix,
            fold,
        }
    }

    fn advance(chars: &[char], prefix: &[usize], mut matched: usize, c: char) -> usize {
        while matched > 0 && chars[matched] != c {
            matched = prefix[matched - 1];
        }
        matched + usize::from(chars[matched] == c)
    }

    fn find(&self, text: &str, start: usize, cancel: &AtomicBool) -> Result<Option<Range<usize>>> {
        let n = self.chars.len();
        if text.len() - start < n {
            return Ok(None);
        }
        // Skip an absent first character with the standard string search.
        let start = if self.fold.is_empty() {
            let Some(skip) = text[start..].find(self.chars[0]) else {
                return Ok(None);
            };
            start + skip
        } else {
            start
        };
        // Remember byte positions, since folded equivalents such as K and K
        // can differ in UTF-8 length. Each accepted match consumes n scalars.
        let mut offsets = if self.fold.is_empty() {
            Vec::new()
        } else {
            vec![0; n]
        };
        let mut matched = 0;
        for (i, (offset, c)) in text[start..].char_indices().enumerate() {
            if i.is_multiple_of(1024) {
                super::check_cancel_flag(cancel)?;
            }
            let key = if self.fold.is_empty() {
                c
            } else {
                offsets[i % n] = start + offset;
                if c.is_ascii() {
                    c.to_ascii_uppercase()
                } else {
                    self.fold.get(&c).copied().unwrap_or(c)
                }
            };
            matched = Self::advance(&self.chars, &self.prefix, matched, key);
            if matched == n {
                let end = start + offset + c.len_utf8();
                let first = if self.fold.is_empty() {
                    end - self.bytes
                } else {
                    offsets[(i + 1) % n]
                };
                let hit = first..end;
                if self.accepts(text, &hit) {
                    return Ok(Some(hit));
                }
                matched = self.prefix[n - 1];
            }
        }
        Ok(None)
    }

    /// The body must be literal (optionally captured). A variable-width
    /// body could need to backtrack when the assertion fails.
    pub(super) fn parse(pattern: &str, ignore_case: bool) -> Option<(&str, Box<Self>)> {
        if pattern.len() <= 128 && !pattern.contains("(?") {
            return None;
        }
        let mut body = pattern;
        let mut before = None;
        let mut after = None;
        if body.starts_with("(?<=") || body.starts_with("(?<!") {
            let (text, rest) = body[4..].split_once(')')?;
            before = Some(Edge::new(
                text,
                body.starts_with("(?<="),
                true,
                ignore_case,
            )?);
            body = rest;
        }
        if let Some((rest, assertion)) = body.rsplit_once("(?") {
            let text = assertion.strip_suffix(')')?;
            let positive = text.starts_with('=');
            if !positive && !text.starts_with('!') {
                return None;
            }
            after = Some(Edge::new(&text[1..], positive, false, ignore_case)?);
            body = rest;
        }
        if before.is_none() && after.is_none() && body.len() <= 128 {
            return None;
        }
        let text = body
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(body);
        if !literal(text) {
            return None;
        }
        Some((body, Box::new(Self::new(text, ignore_case, before, after))))
    }

    fn accepts(&self, s: &str, m: &Range<usize>) -> bool {
        self.before
            .as_ref()
            .is_none_or(|b| b.accepts(&s[..m.start]))
            && self.after.as_ref().is_none_or(|a| a.accepts(&s[m.end..]))
    }
}

pub(super) enum Matcher {
    Literal(Box<LiteralSearch>),
    General(Regex),
    /// Look-around, references to tokens, atomic groups: only a search that
    /// goes back can match these. Its number of steps is limited.
    Backtracking(Box<Backtracking>),
}

/// Where the groups of the last match are.
pub(super) enum Locations {
    General(CaptureLocations),
    Backtracking(Vec<Option<(usize, usize)>>),
}

impl Locations {
    pub(super) fn get(&self, group: usize) -> Option<(usize, usize)> {
        match self {
            Self::General(locations) => locations.get(group),
            Self::Backtracking(groups) => groups.get(group).copied().flatten(),
        }
    }
}

fn too_many_steps(error: fancy_regex::Error) -> String {
    match error {
        fancy_regex::Error::RuntimeError(_) => {
            "The regular expression needs too many steps on this text; make it simpler.".into()
        }
        other => format!("Invalid regular expression: {other}"),
    }
}

impl Matcher {
    pub(super) fn regex(&self) -> Option<&Regex> {
        match self {
            Self::General(re) => Some(re),
            Self::Literal(_) | Self::Backtracking(_) => None,
        }
    }

    pub(super) fn is_literal(&self) -> bool {
        matches!(self, Self::Literal(_))
    }

    /// Room for the groups of a match; a literal has none.
    pub(super) fn locations(&self) -> Option<Locations> {
        match self {
            Self::Literal(_) => None,
            Self::General(re) => Some(Locations::General(re.capture_locations())),
            Self::Backtracking(_) => Some(Locations::Backtracking(Vec::new())),
        }
    }

    /// The name of every group, the whole match first.
    pub(super) fn group_names(&self) -> Vec<Option<&str>> {
        match self {
            Self::Literal(_) => Vec::new(),
            Self::General(re) => re.capture_names().collect(),
            Self::Backtracking(re) => re.capture_names().collect(),
        }
    }

    pub(super) fn find(
        &self,
        locations: &mut Option<Locations>,
        text: &str,
        start: usize,
        cancel: &AtomicBool,
    ) -> Result<Option<Range<usize>>> {
        let found = match self {
            Self::Literal(search) => return search.find(text, start, cancel),
            Self::General(re) => match locations {
                Some(Locations::General(locations)) => re.captures_read_at(locations, text, start),
                _ => re.find_at(text, start),
            },
            Self::Backtracking(re) => {
                let found = match locations {
                    Some(Locations::Backtracking(groups)) => {
                        let found = re.captures_from_pos(text, start).map_err(too_many_steps)?;
                        groups.clear();
                        if let Some(found) = &found {
                            groups.extend(found.iter().map(|m| m.map(|m| (m.start(), m.end()))));
                        }
                        found.and_then(|found| found.get(0))
                    }
                    _ => re.find_from_pos(text, start).map_err(too_many_steps)?,
                };
                return Ok(found.map(|m| m.range()));
            }
        };
        Ok(found.map(|m| m.range()))
    }
}

#[derive(Clone, Copy)]
pub(super) enum LetterCase {
    Upper,
    Lower,
    Title,
}

impl LetterCase {
    pub(super) fn of(text: &str) -> Option<Self> {
        let mut letters = text
            .chars()
            .filter(|c| c.is_uppercase() || c.is_lowercase());
        let first = letters.next()?;
        let mut upper = first.is_uppercase();
        let mut lower_rest = true;
        for c in letters {
            upper &= c.is_uppercase();
            lower_rest &= c.is_lowercase();
        }
        if upper {
            Some(Self::Upper)
        } else if lower_rest {
            Some(if first.is_uppercase() {
                Self::Title
            } else {
                Self::Lower
            })
        } else {
            None
        }
    }

    pub(super) fn map(self, text: &str) -> Cow<'_, str> {
        match self {
            Self::Upper => text.to_uppercase().into(),
            Self::Lower => text.to_lowercase().into(),
            Self::Title => {
                let Some(i) = text.find(|c: char| c.is_uppercase() || c.is_lowercase()) else {
                    return Cow::Borrowed(text);
                };
                let mut result = text[..i].to_owned();
                let mut letters = text[i..].chars();
                result.extend(letters.next().unwrap().to_uppercase());
                result.push_str(&letters.as_str().to_lowercase());
                result.into()
            }
        }
    }
}
