//! Regular expressions (regexp, regexpi, regexprep) and the string conversion
//! and classification helpers (str2double, str2num, strjust, isspace, isletter,
//! isstrprop, validatestring, isvarname, repmat on character arrays).
//! Patterns use the regex crate; those with look-around, references to tokens,
//! atomic groups or possessive quantifiers use a search that goes back, with a
//! limit on its steps. Conditional and dynamic expressions are rejected.
//! Match positions count UTF-16 units, as MATLAB character indices do.
use super::{Engine, Execution, Value, shape_arguments};
use crate::syntax::{self, Expr, StatementKind, Token};
use crate::{
    Array, CellArray, CharacterRow, Complex64, ComplexMatrix, LogicalMatrix, Matrix, Result,
    StructArray, script_containers::MAX_CHARACTER_UNITS,
};
mod bounded;
mod nonempty;
use bounded::{LetterCase, LiteralSearch, Locations, Matcher};
use regex::RegexBuilder;
use std::borrow::Cow;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const NAMES: &[&str] = &[
    "regexp",
    "regexpi",
    "regexprep",
    "str2double",
    "str2num",
    "strjust",
    "isspace",
    "isletter",
    "isstrprop",
    "validatestring",
    "isvarname",
];

/// Functions of this family with more than one output (see `eval_outputs`).
pub(super) fn multiple_outputs(name: &str) -> bool {
    matches!(name, "regexp" | "regexpi" | "str2num")
}

/// Longest pattern accepted, in bytes.
const MAX_PATTERN: usize = 65536;
/// Most capture slots one regexp call may collect.
const MAX_CAPTURE_SLOTS: usize = 4 << 20;
/// Compiled-program bound handed to the regex crate.
const MAX_PROGRAM: usize = 16 << 20;
/// Steps one search with look-around may go back; about a second.
const MAX_STEPS: usize = 20_000_000;
/// MATLAB `namelengthmax`.
const NAME_LENGTH_MAX: usize = 63;
/// Maximum compiled regexprep rules kept per thread (specialized compact rules only).
const RULE_CACHE_CAP: usize = 1;
/// Maximum expression length for specialized linear ASCII plans and caching.
const MAX_FAST_EXPR_LEN: usize = 64;
/// Maximum replacement length for specialized caching.
const MAX_FAST_REP_LEN: usize = 256;
/// Maximum atoms in a specialized linear ASCII regexprep plan.
const MAX_FAST_ATOMS: usize = 16;
/// Maximum capture groups in a specialized linear ASCII regexprep plan.
const MAX_FAST_GROUPS: usize = 16;

/// A text operand: one character row, or the rows of a cell (column-major).
enum Texts {
    One(String),
    Cell(usize, usize, Vec<String>),
}

impl Texts {
    fn len(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::Cell(_, _, items) => items.len(),
        }
    }
    /// Element `i`; a single row stands for every element.
    fn get(&self, i: usize) -> &str {
        match self {
            Self::One(s) => s,
            Self::Cell(_, _, items) => &items[i],
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Output {
    Start,
    End,
    TokenExtents,
    Match,
    Tokens,
    Names,
    Split,
}

impl Output {
    const DEFAULT: [Output; 7] = [
        Self::Start,
        Self::End,
        Self::TokenExtents,
        Self::Match,
        Self::Tokens,
        Self::Names,
        Self::Split,
    ];
    fn parse(option: &str) -> Option<Self> {
        Some(match option {
            "start" => Self::Start,
            "end" => Self::End,
            "tokenextents" => Self::TokenExtents,
            "match" => Self::Match,
            "tokens" => Self::Tokens,
            "names" => Self::Names,
            "split" => Self::Split,
            _ => return None,
        })
    }
}

struct Flags {
    once: bool,
    ignore_case: bool,
    empty_match: bool,
    dot_all: bool,
    line_anchors: bool,
    free_spacing: bool,
}

impl Flags {
    fn new(ignore_case: bool) -> Self {
        Self {
            once: false,
            ignore_case,
            empty_match: false,
            dot_all: true,
            line_anchors: false,
            free_spacing: false,
        }
    }
    /// Apply one lower-case option; false for an unknown one.
    fn set(&mut self, option: &str) -> bool {
        match option {
            "once" => self.once = true,
            "ignorecase" => self.ignore_case = true,
            "matchcase" => self.ignore_case = false,
            "emptymatch" => self.empty_match = true,
            "noemptymatch" => self.empty_match = false,
            "dotall" => self.dot_all = true,
            "dotexceptnewline" => self.dot_all = false,
            "stringanchors" => self.line_anchors = false,
            "lineanchors" => self.line_anchors = true,
            "literalspacing" => self.free_spacing = false,
            "freespacing" => self.free_spacing = true,
            "warnings" => {}
            _ => return false,
        }
        true
    }
}

/// One MATLAB token of a match.
#[derive(Clone, Copy)]
enum Capture {
    Matched(usize, usize),
    /// Skipped by a quantifier: MATLAB returns ''.
    Unmatched,
    /// In an alternation branch the match did not take: MATLAB omits it.
    Excluded,
}

/// One match: byte ranges of the whole match and of each MATLAB token.
struct Hit {
    start: usize,
    end: usize,
    groups: Vec<Capture>,
}

/// A compiled pattern. Alternations that contain tokens get a hidden empty
/// group at the start of each branch, so a match tells which branch it took.
struct Pattern {
    matcher: Matcher,
    /// Regex group of each MATLAB token, in token order.
    tokens: Vec<usize>,
    /// Per token, the branch markers that must have matched for it to count.
    branches: Vec<Vec<usize>>,
    /// Named tokens: field name and token index.
    names: Vec<(String, usize)>,
}

impl Pattern {
    fn token(&self, caps: &Locations, k: usize) -> Capture {
        if self.branches[k].iter().any(|&m| caps.get(m).is_none()) {
            return Capture::Excluded;
        }
        caps.get(self.tokens[k])
            .map_or(Capture::Unmatched, |(a, b)| Capture::Matched(a, b))
    }
}

/// A translated pattern before compiling.
struct Translated {
    source: String,
    tokens: Vec<usize>,
    branches: Vec<Vec<usize>>,
    /// Frames that need branch markers (see `Nesting::needs_markers`).
    needs: Vec<bool>,
    unmatched: Vec<usize>,
    /// The pattern has a part that only a search that goes back can match.
    backtracking: bool,
}

struct GroupFrame {
    id: usize,
    marker: Option<usize>,
    opening: usize,
    outer_free_spacing: bool,
}

/// Group nesting while translating: numbers the regex groups and places the
/// branch markers (frame 0 is the whole pattern).
struct Nesting<'a> {
    marked: &'a [bool],
    alternation: Vec<bool>,
    captures: Vec<bool>,
    stack: Vec<GroupFrame>,
    free_spacing: bool,
    next: usize,
    tokens: Vec<usize>,
    branches: Vec<Vec<usize>>,
}

impl<'a> Nesting<'a> {
    fn new(marked: &'a [bool], out: &mut String, free_spacing: bool) -> Self {
        let mut nesting = Self {
            marked,
            alternation: Vec::new(),
            captures: Vec::new(),
            stack: Vec::new(),
            free_spacing,
            next: 1,
            tokens: Vec::new(),
            branches: Vec::new(),
        };
        nesting.open(out, false, 0);
        nesting
    }
    /// After a group's opening text has been written.
    fn open(&mut self, out: &mut String, capturing: bool, opening: usize) {
        if capturing {
            for frame in self.stack.iter().rev() {
                if self.captures[frame.id] {
                    break;
                }
                self.captures[frame.id] = true;
            }
            self.tokens.push(self.next);
            let branches = if self.marked.is_empty() {
                Vec::new()
            } else {
                self.stack.iter().filter_map(|frame| frame.marker).collect()
            };
            self.branches.push(branches);
            self.next += 1;
        }
        let id = self.alternation.len();
        self.alternation.push(false);
        self.captures.push(false);
        let marker = self.marker(out, id);
        self.stack.push(GroupFrame {
            id,
            marker,
            opening,
            outer_free_spacing: self.free_spacing,
        });
    }
    fn marker(&mut self, out: &mut String, id: usize) -> Option<usize> {
        if !self.marked.get(id).copied().unwrap_or(false) {
            return None;
        }
        out.push_str("()");
        self.next += 1;
        Some(self.next - 1)
    }
    fn branch(&mut self, out: &mut String) {
        out.push('|');
        let id = self.stack.last().expect("frame 0 stays open").id;
        self.alternation[id] = true;
        let marker = self.marker(out, id);
        self.stack.last_mut().expect("frame 0 stays open").marker = marker;
    }
    fn close(&mut self, closing: usize, unmatched: &mut Vec<usize>) {
        if self.stack.len() == 1 {
            unmatched.push(closing);
        } else if let Some(frame) = self.stack.pop() {
            self.free_spacing = frame.outer_free_spacing;
        }
    }
    /// Frames that need branch markers: alternations containing tokens.
    fn needs_markers(&self) -> Vec<bool> {
        self.alternation
            .iter()
            .zip(&self.captures)
            .map(|(&a, &c)| a && c)
            .collect()
    }
}

/// Byte offset to UTF-16 position; ASCII text needs no table.
struct Positions(Option<Vec<u32>>);

impl Positions {
    fn new(s: &str) -> Self {
        if s.is_ascii() {
            return Self(None);
        }
        let mut table = vec![0u32; s.len() + 1];
        let mut units = 0u32;
        for (i, c) in s.char_indices() {
            for slot in &mut table[i..i + c.len_utf8()] {
                *slot = units;
            }
            units += c.len_utf16() as u32;
        }
        table[s.len()] = units;
        Self(Some(table))
    }
    fn at(&self, byte: usize) -> f64 {
        match &self.0 {
            None => byte as f64,
            Some(table) => f64::from(table[byte]),
        }
    }
}

/// A piece of a regexprep replacement text.
enum Piece {
    Literal(String),
    Group(usize, Option<LetterCase>),
}

fn too_few() -> String {
    "Not enough input arguments.".into()
}

fn too_many() -> String {
    "Too many input arguments.".into()
}

/// MATLAB's message for a text input of regexp/regexprep that is not text.
fn not_text(what: &str) -> String {
    format!(
        "The '{what}' input must be either a char row vector or a cell array of char row vectors."
    )
}

/// Text of an option argument as typed.
fn raw_text(v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(Array::Character(c)) if c.rows() <= 1 => {
            String::from_utf16(c.units()).ok()
        }
        _ => None,
    }
}

fn value_of(array: Array) -> Value {
    match array {
        Array::Numeric(m) => Value::Matrix(m),
        Array::Logical(m) => Value::Logical(m),
        Array::Complex(m) => Value::Complex(m),
        other => Value::Container(other),
    }
}

/// Text of an option argument, lower-cased.
fn option_text(v: &Value) -> Option<String> {
    raw_text(v).map(|s| s.to_ascii_lowercase())
}

/// Translate a MATLAB pattern into `regex` crate syntax; `marked` lists the
/// group frames that get branch markers. `backtracking` is the answer of an
/// earlier pass: word edges are then written as look-around.
fn translate(
    who: &str,
    pattern: &str,
    literal_parens: &[bool],
    marked: &[bool],
    free_spacing: bool,
    backtracking: bool,
) -> Result<Translated> {
    let unsupported = |what: &str| format!("{who}: {what} are not supported yet");
    let c: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut nesting = Nesting::new(marked, &mut out, free_spacing);
    let mut unmatched = Vec::new();
    let mut needs_backtracking = false;
    let mut i = 0;
    let mut in_class = false;
    // The last pattern character was a quantifier (a following + is possessive).
    let mut quantified = false;
    while i < c.len() {
        let ch = c[i];
        if ch == '#' && !in_class && nesting.free_spacing {
            let end = (i + 1..c.len()).find(|&k| c[k] == '\n').unwrap_or(c.len());
            out.extend(&c[i..end]);
            i = end;
            continue;
        }
        let was_quantified = std::mem::replace(&mut quantified, false);
        if ch == '\\' {
            let Some(&next) = c.get(i + 1) else {
                return Err(format!("{who}: expression ends with a lone backslash"));
            };
            i += 2;
            let class = |name: &str| {
                if in_class {
                    format!("[:{name}:]")
                } else {
                    format!("[[:{name}:]]")
                }
            };
            match next {
                'd' => out.push_str(&class("digit")),
                'D' => out.push_str(&class("^digit")),
                'w' => out.push_str(&class("word")),
                'W' => out.push_str(&class("^word")),
                's' => out.push_str(&class("space")),
                'S' => out.push_str(&class("^space")),
                'b' => out.push_str("\\x{8}"),
                'B' if !in_class && backtracking => {
                    out.push_str("(?:(?<=[[:word:]])(?=[[:word:]])|(?<![[:word:]])(?![[:word:]]))")
                }
                '<' if !in_class && backtracking => {
                    out.push_str("(?:(?<![[:word:]])(?=[[:word:]]))");
                }
                '>' if !in_class && backtracking => {
                    out.push_str("(?:(?<=[[:word:]])(?![[:word:]]))");
                }
                'B' if !in_class => out.push_str("(?-u:\\B)"),
                '<' if !in_class => out.push_str("(?-u:\\b{start})"),
                '>' if !in_class => out.push_str("(?-u:\\b{end})"),
                '1'..='9' if !in_class => {
                    if c.get(i).is_some_and(char::is_ascii_digit) {
                        return Err(unsupported("backreferences with two digits (\\10)"));
                    }
                    let token = next as usize - '0' as usize;
                    let Some(group) = nesting.tokens.get(token - 1) else {
                        return Err(format!("{who}: there is no token {token} before \\{token}"));
                    };
                    out.push_str(&format!("(?:\\{group})"));
                    needs_backtracking = true;
                }
                'k' if !in_class && c.get(i) == Some(&'<') => {
                    let close = c[i..]
                        .iter()
                        .position(|&d| d == '>')
                        .ok_or_else(|| format!("{who}: unterminated \\k<name>"))?;
                    out.push_str("\\k");
                    out.extend(&c[i..=i + close]);
                    i += close + 1;
                    needs_backtracking = true;
                }
                '0' => out.push_str("\\x{0}"),
                'e' => out.push_str("\\x{1B}"),
                'o' | 'x' => {
                    let radix = if next == 'o' { 8 } else { 16 };
                    let digits: String = if c.get(i) == Some(&'{') {
                        let close = c[i..]
                            .iter()
                            .position(|&d| d == '}')
                            .ok_or_else(|| format!("{who}: unterminated \\{next}{{...}}"))?;
                        let digits = c[i + 1..i + close].iter().collect();
                        i += close + 1;
                        digits
                    } else {
                        let limit = if radix == 8 { 3 } else { 2 };
                        let n = c[i..]
                            .iter()
                            .take(limit)
                            .take_while(|d| d.is_digit(radix))
                            .count();
                        let digits = c[i..i + n].iter().collect();
                        i += n;
                        digits
                    };
                    let code = u32::from_str_radix(&digits, radix)
                        .ok()
                        .filter(|&v| char::from_u32(v).is_some())
                        .ok_or_else(|| format!("{who}: invalid character code \\{next}{digits}"))?;
                    out.push_str(&format!("\\x{{{code:X}}}"));
                }
                'c' => {
                    let Some(&letter) = c.get(i).filter(|l| l.is_ascii_alphabetic()) else {
                        return Err(format!("{who}: \\c must be followed by a letter"));
                    };
                    i += 1;
                    out.push_str(&format!(
                        "\\x{{{:X}}}",
                        letter.to_ascii_uppercase() as u32 & 0x1F
                    ));
                }
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            continue;
        }
        if in_class {
            match ch {
                ']' => in_class = false,
                // Literal inside a MATLAB class (which has no POSIX [:name:]
                // classes); set syntax in the regex crate.
                '[' | '&' | '~' => out.push('\\'),
                '-' if out.ends_with('-') => out.push('\\'),
                _ => {}
            }
            out.push(ch);
            i += 1;
            continue;
        }
        match ch {
            '(' | ')' if literal_parens.get(i) == Some(&true) => {
                out.push('\\');
            }
            '[' => {
                in_class = true;
                out.push('[');
                i += 1;
                if c.get(i) == Some(&'^') {
                    out.push('^');
                    i += 1;
                }
                // A leading ] is a literal member.
                if c.get(i) == Some(&']') {
                    out.push_str("\\]");
                    i += 1;
                }
                continue;
            }
            '(' if c.get(i + 1) == Some(&'?') => {
                let opening = i;
                let rest: String = c[i + 2..c.len().min(i + 4)].iter().collect();
                if rest.starts_with('#') {
                    let close = c[i..]
                        .iter()
                        .position(|&d| d == ')')
                        .ok_or_else(|| format!("{who}: unterminated (?# comment"))?;
                    i += close + 1;
                    continue;
                }
                if let Some(mark) = ["=", "!", "<=", "<!", ">"]
                    .into_iter()
                    .find(|mark| rest.starts_with(mark))
                {
                    out.push_str("(?");
                    out.push_str(mark);
                    i += 2 + mark.len();
                    nesting.open(&mut out, false, opening);
                    needs_backtracking = true;
                    continue;
                }
                if rest.starts_with('(') {
                    return Err(unsupported("conditional expressions (?(...)...)"));
                }
                if rest.starts_with('@') || rest.starts_with('?') {
                    return Err(unsupported("dynamic expressions (?@...) and (??...)"));
                }
                let j = i + 2;
                if rest.starts_with('<') || rest.starts_with("P<") {
                    let first = if rest.starts_with('<') { j + 1 } else { j + 2 };
                    let close = c[first..]
                        .iter()
                        .position(|&d| d == '>')
                        .ok_or_else(|| format!("{who}: unterminated token name (?<..."))?;
                    out.push_str("(?<");
                    out.extend(&c[first..first + close]);
                    out.push('>');
                    i = first + close + 1;
                    nesting.open(&mut out, true, opening);
                    continue;
                }
                // (?flags:...) opens a group; (?flags) only sets flags.
                let end = (j..c.len())
                    .find(|&k| !(c[k].is_ascii_alphabetic() || c[k] == '-'))
                    .unwrap_or(c.len());
                let spacing = c[j..end]
                    .iter()
                    .rposition(|&flag| flag == 'x')
                    .map_or(nesting.free_spacing, |x| !c[j..j + x].contains(&'-'));
                out.push_str("(?");
                out.extend(&c[j..end]);
                i = end;
                if c.get(end) == Some(&')') && end > j {
                    out.push(')');
                    i += 1;
                    nesting.free_spacing = spacing;
                    continue;
                }
                if c.get(end) == Some(&':') {
                    out.push(':');
                    i += 1;
                }
                nesting.open(&mut out, false, opening);
                nesting.free_spacing = spacing;
                continue;
            }
            '(' => {
                out.push('(');
                nesting.open(&mut out, true, i);
                i += 1;
                continue;
            }
            ')' => nesting.close(i, &mut unmatched),
            '|' => {
                nesting.branch(&mut out);
                i += 1;
                continue;
            }
            ']' => {
                out.push_str("\\]");
                i += 1;
                continue;
            }
            '*' | '?' => quantified = true,
            '+' if was_quantified => needs_backtracking = true,
            '+' => quantified = true,
            '{' => {
                let close = c[i..].iter().position(|&d| d == '}');
                let body: Option<String> = close.map(|k| c[i + 1..i + k].iter().collect());
                let repetition = body.as_deref().is_some_and(|b| {
                    let mut parts = b.splitn(2, ',');
                    let low = parts.next().unwrap_or("");
                    let high = parts.next();
                    !low.is_empty()
                        && low.chars().all(|d| d.is_ascii_digit())
                        && high.is_none_or(|h| h.chars().all(|d| d.is_ascii_digit()))
                });
                if let (true, Some(k)) = (repetition, close) {
                    out.extend(&c[i..=i + k]);
                    i += k + 1;
                    quantified = true;
                } else {
                    out.push_str("\\{");
                    i += 1;
                }
                continue;
            }
            '}' => {
                out.push_str("\\}");
                i += 1;
                continue;
            }
            _ => {}
        }
        out.push(ch);
        i += 1;
    }
    if in_class {
        return Err(format!("{who}: unterminated character class ["));
    }
    unmatched.extend(nesting.stack.iter().skip(1).map(|frame| frame.opening));
    Ok(Translated {
        needs: nesting.needs_markers(),
        tokens: nesting.tokens,
        branches: nesting.branches,
        source: out,
        unmatched,
        backtracking: needs_backtracking,
    })
}

// String arrays call the scalar kernel for each element. Retain only the
// last compact expression per thread, never input text or match results.
struct CachedPattern {
    source: String,
    flags: u8,
    pattern: Arc<Pattern>,
}

thread_local! {
    static REGEXP_CACHE: RefCell<Option<CachedPattern>> = const { RefCell::new(None) };
}

fn compile(who: &str, pattern: &str, flags: &Flags) -> Result<Arc<Pattern>> {
    let bits = compile_flags_bits(flags);
    let compact = pattern.len() <= MAX_FAST_EXPR_LEN && !pattern.contains('{');
    if compact
        && let Some(hit) = REGEXP_CACHE.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|x| x.flags == bits && x.source == pattern)
                .map(|x| Arc::clone(&x.pattern))
        })
    {
        return Ok(hit);
    }
    let (compiled, _) = compile_with_meta(who, pattern, flags)?;
    let compiled = Arc::new(compiled);
    if compact {
        REGEXP_CACHE.with(|slot| {
            *slot.borrow_mut() = Some(CachedPattern {
                source: pattern.to_owned(),
                flags: bits,
                pattern: Arc::clone(&compiled),
            });
        });
    }
    Ok(compiled)
}

fn compile_with_meta(who: &str, pattern: &str, flags: &Flags) -> Result<(Pattern, bool)> {
    if pattern.len() > MAX_PATTERN {
        return Err(format!("{who}: expression exceeds {MAX_PATTERN} bytes"));
    }
    let expanded = if !flags.free_spacing && pattern.contains('\\') {
        bounded::expand_references(pattern)
    } else {
        None
    };
    let pattern = expanded.as_deref().unwrap_or(pattern);
    if !flags.free_spacing
        && let Some((body, search)) = LiteralSearch::parse(pattern, flags.ignore_case)
    {
        // A literal can only have a single capture around the whole body.
        // Its grammar is already validated. No general regex is needed.
        let captured = body.starts_with('(');
        return Ok((
            Pattern {
                matcher: Matcher::Literal(search),
                tokens: if captured { vec![1] } else { Vec::new() },
                branches: vec![Vec::new(); usize::from(captured)],
                names: Vec::new(),
            },
            false,
        ));
    }
    let translated = |literal_parens: &[bool], marked: &[bool]| {
        let first = translate(
            who,
            pattern,
            literal_parens,
            marked,
            flags.free_spacing,
            false,
        )?;
        if !first.backtracking {
            return Ok::<_, String>(first);
        }
        translate(
            who,
            pattern,
            literal_parens,
            marked,
            flags.free_spacing,
            true,
        )
    };
    let mut literal_parens = Vec::new();
    let mut pass = translated(&[], &[])?;
    let had_unmatched = !pass.unmatched.is_empty();
    if had_unmatched {
        // Recompute captures and branch markers with only the unmatched
        // parentheses interpreted as literals.
        literal_parens.resize(pattern.len(), false);
        for i in pass.unmatched {
            literal_parens[i] = true;
        }
        pass = translated(&literal_parens, &[])?;
    }
    let had_markers = pass.needs.contains(&true);
    if had_markers {
        pass = translated(&literal_parens, &pass.needs)?;
    }
    let translated = pass;
    let mut source = String::from("(?");
    for (on, flag) in [
        (flags.dot_all, 's'),
        (flags.line_anchors, 'm'),
        (flags.ignore_case, 'i'),
        (flags.free_spacing, 'x'),
    ] {
        if on {
            source.push(flag);
        }
    }
    source.push(':');
    source.push_str(&translated.source);
    source.push(')');
    let rewritten = if !flags.empty_match && pattern.contains(['*', '?', '|', '{']) {
        nonempty::rewrite(&source)
    } else {
        None
    };
    let matcher = if translated.backtracking {
        Matcher::Backtracking(Box::new(backtracking(who, pattern, &source, flags)?))
    } else {
        let source = rewritten.as_deref().unwrap_or(&source);
        let re = RegexBuilder::new(source)
            .size_limit(MAX_PROGRAM)
            .dfa_size_limit(MAX_PROGRAM)
            .build()
            .map_err(|e| {
                let text = e.to_string();
                let line = text
                    .lines()
                    .find_map(|l| l.strip_prefix("error: "))
                    .unwrap_or(text.lines().last().unwrap_or("invalid expression"));
                format!("{who}: invalid expression '{pattern}': {line}")
            })?;
        Matcher::General(re)
    };
    let tokens = translated.tokens;
    let names = matcher
        .group_names()
        .into_iter()
        .enumerate()
        .filter_map(|(group, name)| {
            let k = tokens.iter().position(|&t| t == group)?;
            Some((name?.to_owned(), k))
        })
        .collect();
    let fast_eligible = !flags.free_spacing
        && !had_unmatched
        && !had_markers
        && expanded.is_none()
        && rewritten.is_none();
    Ok((
        Pattern {
            matcher,
            tokens,
            branches: translated.branches,
            names,
        },
        fast_eligible,
    ))
}

/// The search for an expression with look-around, references, atomic groups or
/// possessive quantifiers. `source` is the translated `pattern`.
fn backtracking(
    who: &str,
    pattern: &str,
    source: &str,
    flags: &Flags,
) -> Result<fancy_regex::Regex> {
    let build = |skip_empty: bool| {
        fancy_regex::RegexBuilder::new(source)
            .backtrack_limit(MAX_STEPS)
            .delegate_size_limit(MAX_PROGRAM)
            .delegate_dfa_size_limit(MAX_PROGRAM)
            .find_not_empty(skip_empty)
            .build()
    };
    let built = match build(!flags.empty_match) {
        // An assertion alone has only empty matches; the caller drops them.
        Err(fancy_regex::Error::CompileError(e))
            if matches!(*e, fancy_regex::CompileError::PatternCanNeverMatch) =>
        {
            build(false)
        }
        built => built,
    };
    built.map_err(|e| format!("{who}: invalid expression '{pattern}': {e}"))
}

/// Parse a regexprep replacement: $0..$9, $<name>, and \ escapes. `tokens`
/// maps token numbers to regex groups; $N past the last token stays literal.
fn replacement(text: &str, pattern: &Pattern) -> Result<Vec<Piece>> {
    let tokens = &pattern.tokens;
    // Resolve names once. Unknown or unmatched captures expand to empty text.
    let names = text.contains("$<").then(|| {
        pattern
            .matcher
            .group_names()
            .into_iter()
            .enumerate()
            .filter_map(|(i, name)| Some((name?, i)))
            .collect::<std::collections::HashMap<_, _>>()
    });
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some('n') => literal.push('\n'),
                Some('t') => literal.push('\t'),
                Some('r') => literal.push('\r'),
                Some('f') => literal.push('\u{c}'),
                Some('v') => literal.push('\u{b}'),
                Some('a') => literal.push('\u{7}'),
                Some('$') if chars.peek() == Some(&'{') => {
                    // An escaped expression is literal, including its inner token.
                    literal.push('$');
                    for ch in chars.by_ref() {
                        literal.push(ch);
                        if ch == '}' {
                            break;
                        }
                    }
                }
                Some(other) => literal.push(other),
                None => literal.push('\\'),
            },
            '$' => match chars.peek().copied() {
                Some(d @ '0'..='9') => {
                    chars.next();
                    let n = d as usize - '0' as usize;
                    let group = if n == 0 {
                        Some(0)
                    } else {
                        tokens.get(n - 1).copied()
                    };
                    match group {
                        Some(g) => {
                            pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                            pieces.push(Piece::Group(g, None));
                        }
                        None => {
                            literal.push('$');
                            literal.push(d);
                        }
                    }
                }
                Some('<') => {
                    chars.next();
                    let name: String = chars.by_ref().take_while(|&c| c != '>').collect();
                    if let Some(&group) = names.as_ref().and_then(|map| map.get(name.as_str())) {
                        pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                        pieces.push(Piece::Group(group, None));
                    }
                }
                Some('{') => {
                    // Parse a fixed grammar, never execute replacement text.
                    let invalid = || {
                        "regexprep: other dynamic replacement expressions are not supported yet"
                            .to_owned()
                    };
                    let mut expression = String::new();
                    for _ in 0..12 {
                        let c = chars.next().ok_or_else(invalid)?;
                        expression.push(c);
                        if c == '}' {
                            break;
                        }
                    }
                    let (function, token) = expression
                        .strip_prefix('{')
                        .and_then(|s| s.strip_suffix(")}"))
                        .and_then(|s| s.split_once("($"))
                        .ok_or_else(invalid)?;
                    let case = match function {
                        "upper" => LetterCase::Upper,
                        "lower" => LetterCase::Lower,
                        _ => return Err(invalid()),
                    };
                    let group = match token.as_bytes() {
                        [b'0'] => 0,
                        [n @ b'1'..=b'9'] => *tokens
                            .get(usize::from(*n - b'1'))
                            .ok_or("regexprep: unknown case conversion token")?,
                        _ => return Err(invalid()),
                    };
                    pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                    pieces.push(Piece::Group(group, Some(case)));
                }
                _ => literal.push('$'),
            },
            other => literal.push(other),
        }
    }
    pieces.push(Piece::Literal(literal));
    pieces.retain(|piece| !matches!(piece, Piece::Literal(t) if t.is_empty()));
    Ok(pieces)
}

/// Options of one regexprep call.
pub(super) struct RegexprepOptions {
    preserve_case: bool,
    flags: Flags,
    nth: Option<usize>,
}

/// A bit set covering the 128 ASCII code points.
#[derive(Clone, Copy, PartialEq, Eq)]
struct AsciiSet([u64; 2]);

impl AsciiSet {
    const fn empty() -> Self {
        Self([0, 0])
    }
    const fn all() -> Self {
        Self([u64::MAX, u64::MAX])
    }
    const fn insert(&mut self, b: u8) {
        if b < 128 {
            self.0[(b >> 6) as usize] |= 1u64 << (b & 63);
        }
    }
    const fn singleton(b: u8) -> Self {
        let mut set = Self::empty();
        set.insert(b);
        set
    }
    const fn invert(self) -> Self {
        Self([!self.0[0], !self.0[1]])
    }
    fn digit() -> Self {
        let mut s = Self::empty();
        for b in b'0'..=b'9' {
            s.insert(b);
        }
        s
    }
    fn word() -> Self {
        let mut s = Self::empty();
        for b in b'0'..=b'9' {
            s.insert(b);
        }
        for b in b'A'..=b'Z' {
            s.insert(b);
        }
        for b in b'a'..=b'z' {
            s.insert(b);
        }
        s.insert(b'_');
        s
    }
    fn space() -> Self {
        let mut s = Self::empty();
        for b in [b'\t', b'\n', 0x0B, 0x0C, b'\r', b' '] {
            s.insert(b);
        }
        s
    }
    fn fold_ascii_case(mut self) -> Self {
        for b in b'a'..=b'z' {
            let up = b - 32;
            if self.contains_byte(b) || self.contains_byte(up) {
                self.insert(b);
                self.insert(up);
            }
        }
        self
    }
    fn exact_byte(self) -> Option<u8> {
        let c0 = self.0[0].count_ones();
        let c1 = self.0[1].count_ones();
        if c0 == 1 && c1 == 0 {
            Some(self.0[0].trailing_zeros() as u8)
        } else if c0 == 0 && c1 == 1 {
            Some(64 + self.0[1].trailing_zeros() as u8)
        } else {
            None
        }
    }
    #[inline(always)]
    fn contains_byte(self, b: u8) -> bool {
        b < 128 && ((self.0[(b >> 6) as usize] >> (b & 63)) & 1) != 0
    }
    #[inline(always)]
    fn contains_u16(self, u: u16) -> bool {
        u < 128 && ((self.0[(u >> 6) as usize] >> (u & 63)) & 1) != 0
    }
}

enum FastAtomKind {
    Lit(Vec<u8>),
    Class(AsciiSet),
}

struct FastAtom {
    kind: FastAtomKind,
    one_or_more: bool,
}

impl FastAtom {
    fn first_set(&self) -> AsciiSet {
        match &self.kind {
            FastAtomKind::Lit(bytes) => AsciiSet::singleton(bytes[0]),
            FastAtomKind::Class(set) => *set,
        }
    }
    fn is_single_unit(&self) -> bool {
        !self.one_or_more
            && match &self.kind {
                FastAtomKind::Lit(bytes) => bytes.len() == 1,
                FastAtomKind::Class(_) => true,
            }
    }
}

#[derive(Clone, Copy)]
enum SingleSlot {
    Lit(u16),
    Matched,
}

enum SingleStrSlot {
    Lit(String),
    Matched,
}

struct SingleCharPlan {
    exact: Option<u8>,
    set: AsciiSet,
    matches_non_ascii: bool,
    ignore_case: bool,
    rep_ascii: bool,
    inplace_u16: Option<u16>,
    delete: bool,
    rep_u16: Vec<SingleSlot>,
    rep_str: Vec<SingleStrSlot>,
}

#[derive(Clone, Copy)]
enum PairSlot {
    Lit(u16),
    First,
    Second,
}

impl PairSlot {
    #[inline(always)]
    fn eval(self, first: u16, second: u16) -> u16 {
        match self {
            Self::Lit(u) => u,
            Self::First => first,
            Self::Second => second,
        }
    }
}

enum PairRepStr {
    Lit(String),
    First,
    Second,
    Both,
}

struct FixedPairPlan {
    first_exact: Option<u8>,
    first: AsciiSet,
    second: AsciiSet,
    matches_non_ascii: bool,
    ignore_case: bool,
    rep_ascii: bool,
    inplace: Option<[PairSlot; 2]>,
    rep_u16: Vec<PairSlot>,
    rep_str: Vec<PairRepStr>,
}

enum SeqPieceU16 {
    Lit(Vec<u16>),
    Group(usize),
}

enum SeqPieceStr {
    Lit(String),
    Group(usize),
}

struct AsciiSeqPlan {
    atoms: Vec<FastAtom>,
    group_ranges: Vec<(usize, usize)>,
    pieces_u16: Vec<SeqPieceU16>,
    pieces_str: Vec<SeqPieceStr>,
    first_lit: Option<String>,
    first_byte: Option<u8>,
    first_set: AsciiSet,
    matches_non_ascii: bool,
    ignore_case: bool,
    rep_ascii: bool,
}

enum FastPlan {
    SingleChar(SingleCharPlan),
    FixedPair(FixedPairPlan),
    AsciiSeq(AsciiSeqPlan),
    General,
}

impl FastPlan {
    fn is_specialized(&self) -> bool {
        !matches!(self, Self::General)
    }
    fn rep_is_ascii(&self) -> bool {
        match self {
            Self::SingleChar(p) => p.rep_ascii,
            Self::FixedPair(p) => p.rep_ascii,
            Self::AsciiSeq(p) => p.rep_ascii,
            Self::General => false,
        }
    }
    fn can_run_on_str(&self, s: &str) -> bool {
        let (ignore_case, matches_non_ascii) = match self {
            Self::SingleChar(p) => (p.ignore_case, p.matches_non_ascii),
            Self::FixedPair(p) => (p.ignore_case, p.matches_non_ascii),
            Self::AsciiSeq(p) => (p.ignore_case, p.matches_non_ascii),
            Self::General => return false,
        };
        s.is_ascii() || (!ignore_case && !matches_non_ascii)
    }
}

struct CompiledRegexprepRule {
    matcher: Matcher,
    pieces: Vec<Piece>,
    fast: FastPlan,
}

/// One compiled pattern with its parsed replacement.
pub(super) struct RegexprepRule(Arc<CompiledRegexprepRule>);

struct CachedRule {
    expr: String,
    rep: String,
    flags: u8,
    rule: Arc<CompiledRegexprepRule>,
}

thread_local! {
    static REGEXPREP_CACHE: RefCell<Option<CachedRule>> = const { RefCell::new(None) };
}

fn compile_flags_bits(flags: &Flags) -> u8 {
    u8::from(flags.ignore_case)
        | (u8::from(flags.dot_all) << 1)
        | (u8::from(flags.line_anchors) << 2)
        | (u8::from(flags.free_spacing) << 3)
        | (u8::from(flags.empty_match) << 4)
}

fn is_cacheable_rule(expr: &str, rep: &str) -> bool {
    RULE_CACHE_CAP > 0 && expr.len() <= MAX_FAST_EXPR_LEN && rep.len() <= MAX_FAST_REP_LEN
}

enum AsciiEscape {
    Literal(u8),
    Class(AsciiSet, bool),
}

/// Conservative escape allowlist: excludes word boundaries (`\<`, `\>`, `\B`),
/// backreferences, hex/octal/control escapes, and any non-literal escape.
fn parse_escaped_ascii(next: u8) -> Option<AsciiEscape> {
    match next {
        b'd' => Some(AsciiEscape::Class(AsciiSet::digit(), false)),
        b'D' => Some(AsciiEscape::Class(AsciiSet::digit().invert(), true)),
        b'w' => Some(AsciiEscape::Class(AsciiSet::word(), false)),
        b'W' => Some(AsciiEscape::Class(AsciiSet::word().invert(), true)),
        b's' => Some(AsciiEscape::Class(AsciiSet::space(), false)),
        b'S' => Some(AsciiEscape::Class(AsciiSet::space().invert(), true)),
        b't' => Some(AsciiEscape::Literal(b'\t')),
        b'n' => Some(AsciiEscape::Literal(b'\n')),
        b'r' => Some(AsciiEscape::Literal(b'\r')),
        b'f' => Some(AsciiEscape::Literal(0x0C)),
        b'v' => Some(AsciiEscape::Literal(0x0B)),
        b'a' => Some(AsciiEscape::Literal(0x07)),
        b'b' => Some(AsciiEscape::Literal(0x08)),
        b'e' => Some(AsciiEscape::Literal(0x1B)),
        b'0' => Some(AsciiEscape::Literal(0x00)),
        b'\\' | b'.' | b'^' | b'$' | b'*' | b'+' | b'?' | b'(' | b')' | b'[' | b']' | b'{'
        | b'}' | b'|' | b'/' | b'-' => Some(AsciiEscape::Literal(next)),
        _ => None,
    }
}

struct ParsedAsciiSeq {
    atoms: Vec<FastAtom>,
    group_ranges: Vec<(usize, usize)>,
    matches_non_ascii: bool,
}

/// Parse a flat, non-empty, backtracking-free ASCII sequence of atoms and
/// capture groups. Any unsupported construct returns `None` so execution
/// falls back to the compiled `regex::Regex`.
fn parse_ascii_seq(expr: &str, flags: &Flags, pattern: &Pattern) -> Option<ParsedAsciiSeq> {
    if !expr.is_ascii() || expr.is_empty() || expr.len() > MAX_FAST_EXPR_LEN {
        return None;
    }
    let num_groups = pattern.matcher.regex()?.captures_len();
    if num_groups > MAX_FAST_GROUPS {
        return None;
    }
    let bytes = expr.as_bytes();
    let mut atoms: Vec<FastAtom> = Vec::new();
    let mut group_stack: Vec<(Option<usize>, usize)> = Vec::new();
    let mut group_ranges = vec![(0usize, 0usize); num_groups];
    let mut next_token = 0usize;
    let mut matches_non_ascii = false;
    let mut can_quantify = false;
    let mut can_coalesce_lit = false;
    let mut i = 0;

    let push_lit_byte = |b: u8,
                         atoms: &mut Vec<FastAtom>,
                         can_coalesce_lit: &mut bool,
                         can_quantify: &mut bool,
                         next_is_plus: bool|
     -> Option<()> {
        if flags.ignore_case && b.is_ascii_alphabetic() {
            if atoms.len() >= MAX_FAST_ATOMS {
                return None;
            }
            let set = AsciiSet::singleton(b).fold_ascii_case();
            atoms.push(FastAtom {
                kind: FastAtomKind::Class(set),
                one_or_more: false,
            });
            *can_coalesce_lit = false;
            *can_quantify = true;
            return Some(());
        }
        if *can_coalesce_lit
            && !next_is_plus
            && let Some(FastAtom {
                kind: FastAtomKind::Lit(v),
                one_or_more: false,
            }) = atoms.last_mut()
        {
            v.push(b);
            *can_quantify = false;
            return Some(());
        }
        if atoms.len() >= MAX_FAST_ATOMS {
            return None;
        }
        atoms.push(FastAtom {
            kind: FastAtomKind::Lit(vec![b]),
            one_or_more: false,
        });
        *can_coalesce_lit = !next_is_plus;
        *can_quantify = true;
        Some(())
    };

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'|' | b'^' | b'$' | b'*' | b'?' | b'{' | b'}' => return None,
            b'+' => {
                if !can_quantify {
                    return None;
                }
                if matches!(bytes.get(i + 1), Some(b'?' | b'+' | b'*' | b'{')) {
                    return None;
                }
                let last = atoms.last_mut()?;
                match &last.kind {
                    FastAtomKind::Class(_) => {
                        last.one_or_more = true;
                    }
                    FastAtomKind::Lit(v) if v.len() == 1 => {
                        let byte = v[0];
                        last.kind = FastAtomKind::Class(AsciiSet::singleton(byte));
                        last.one_or_more = true;
                    }
                    _ => return None,
                }
                can_quantify = false;
                can_coalesce_lit = false;
                i += 1;
            }
            b'.' => {
                if atoms.len() >= MAX_FAST_ATOMS {
                    return None;
                }
                let set = if flags.dot_all {
                    AsciiSet::all()
                } else {
                    AsciiSet::singleton(b'\n').invert()
                };
                matches_non_ascii = true;
                atoms.push(FastAtom {
                    kind: FastAtomKind::Class(set),
                    one_or_more: false,
                });
                can_quantify = true;
                can_coalesce_lit = false;
                i += 1;
            }
            b'\\' => {
                let next = *bytes.get(i + 1)?;
                i += 2;
                let escaped = parse_escaped_ascii(next)?;
                if let AsciiEscape::Class(set, non_ascii) = escaped {
                    if atoms.len() >= MAX_FAST_ATOMS {
                        return None;
                    }
                    matches_non_ascii |= non_ascii;
                    atoms.push(FastAtom {
                        kind: FastAtomKind::Class(set),
                        one_or_more: false,
                    });
                    can_quantify = true;
                    can_coalesce_lit = false;
                } else {
                    let next_is_plus = bytes.get(i) == Some(&b'+');
                    let AsciiEscape::Literal(lit) = escaped else {
                        return None;
                    };
                    push_lit_byte(
                        lit,
                        &mut atoms,
                        &mut can_coalesce_lit,
                        &mut can_quantify,
                        next_is_plus,
                    )?;
                }
            }
            // The main translator escapes set operators such as doubled
            // hyphens. Delegate bracket syntax to that parser in every case.
            b'[' => return None,
            b'(' => {
                can_quantify = false;
                can_coalesce_lit = false;
                if bytes.get(i + 1) == Some(&b'?') {
                    if bytes.get(i + 2) == Some(&b':') {
                        group_stack.push((None, atoms.len()));
                        i += 3;
                    } else if bytes.get(i + 2) == Some(&b'<')
                        || (bytes.get(i + 2) == Some(&b'P') && bytes.get(i + 3) == Some(&b'<'))
                    {
                        let first = if bytes[i + 2] == b'<' { i + 3 } else { i + 4 };
                        let rel = bytes[first..].iter().position(|&c| c == b'>')?;
                        let group_id = *pattern.tokens.get(next_token)?;
                        next_token += 1;
                        group_stack.push((Some(group_id), atoms.len()));
                        i = first + rel + 1;
                    } else {
                        return None;
                    }
                } else {
                    let group_id = *pattern.tokens.get(next_token)?;
                    next_token += 1;
                    group_stack.push((Some(group_id), atoms.len()));
                    i += 1;
                }
            }
            b')' => {
                let (group_opt, start_atom) = group_stack.pop()?;
                if matches!(bytes.get(i + 1), Some(b'+' | b'*' | b'?' | b'{')) {
                    return None;
                }
                if let Some(g) = group_opt {
                    if start_atom == atoms.len() || g >= num_groups {
                        return None;
                    }
                    group_ranges[g] = (start_atom, atoms.len());
                }
                can_quantify = false;
                can_coalesce_lit = false;
                i += 1;
            }
            b => {
                i += 1;
                let next_is_plus = bytes.get(i) == Some(&b'+');
                push_lit_byte(
                    b,
                    &mut atoms,
                    &mut can_coalesce_lit,
                    &mut can_quantify,
                    next_is_plus,
                )?;
            }
        }
    }

    if !group_stack.is_empty() || next_token != pattern.tokens.len() || atoms.is_empty() {
        return None;
    }
    group_ranges[0] = (0, atoms.len());
    // Only allow `+` on the final atom so failed matches never re-scan
    // arbitrary runs (prevents quadratic behavior on inputs like `a+b` on 'a'*N).
    if atoms[..atoms.len() - 1].iter().any(|atom| atom.one_or_more) {
        return None;
    }
    Some(ParsedAsciiSeq {
        atoms,
        group_ranges,
        matches_non_ascii,
    })
}

fn build_fast_plan(expr: &str, flags: &Flags, pattern: &Pattern, pieces: &[Piece]) -> FastPlan {
    let Some(parsed) = parse_ascii_seq(expr, flags, pattern) else {
        return FastPlan::General;
    };
    let ParsedAsciiSeq {
        atoms,
        group_ranges,
        matches_non_ascii,
    } = parsed;

    // Verify every referenced group has a valid span.
    for piece in pieces {
        if matches!(piece, Piece::Group(_, Some(_))) {
            return FastPlan::General;
        }
        if let Piece::Group(g, _) = piece {
            let Some(&(sa, ea)) = group_ranges.get(*g) else {
                return FastPlan::General;
            };
            if sa >= ea {
                return FastPlan::General;
            }
        }
    }

    let rep_ascii = pieces
        .iter()
        .all(|p| !matches!(p, Piece::Literal(t) if !t.is_ascii()));

    // Tier 1: single 1-byte ASCII atom (e.g. 'a'->'X', 'a'->'', '\d'->'ü', '(\d)'->'<$1>').
    if atoms.len() == 1 && atoms[0].is_single_unit() {
        let set = atoms[0].first_set();
        let exact = set.exact_byte();
        let mut rep_u16 = Vec::new();
        let mut rep_str = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Literal(t) => {
                    for u in t.encode_utf16() {
                        rep_u16.push(SingleSlot::Lit(u));
                    }
                    rep_str.push(SingleStrSlot::Lit(t.clone()));
                }
                Piece::Group(_, _) => {
                    rep_u16.push(SingleSlot::Matched);
                    rep_str.push(SingleStrSlot::Matched);
                }
            }
        }
        let inplace_u16 = match rep_u16.as_slice() {
            [SingleSlot::Lit(u)] => Some(*u),
            _ => None,
        };
        let delete = rep_u16.is_empty();
        return FastPlan::SingleChar(SingleCharPlan {
            exact,
            set,
            matches_non_ascii,
            ignore_case: flags.ignore_case,
            rep_ascii,
            inplace_u16,
            delete,
            rep_u16,
            rep_str,
        });
    }

    // Tier 2: fixed 2-byte ASCII sequence (e.g. 'a(\w)'->'$1A', 'a(?<v>\w)'->'$<v>A', '(a)(b)'->'$2$1').
    if atoms.len() == 2 && atoms[0].is_single_unit() && atoms[1].is_single_unit() {
        let first = atoms[0].first_set();
        let first_exact = first.exact_byte();
        let second = atoms[1].first_set();
        let mut rep_u16 = Vec::new();
        let mut rep_str = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Literal(t) => {
                    for u in t.encode_utf16() {
                        rep_u16.push(PairSlot::Lit(u));
                    }
                    rep_str.push(PairRepStr::Lit(t.clone()));
                }
                Piece::Group(g, _) => match group_ranges[*g] {
                    (0, 1) => {
                        rep_u16.push(PairSlot::First);
                        rep_str.push(PairRepStr::First);
                    }
                    (1, 2) => {
                        rep_u16.push(PairSlot::Second);
                        rep_str.push(PairRepStr::Second);
                    }
                    (0, 2) => {
                        rep_u16.push(PairSlot::First);
                        rep_u16.push(PairSlot::Second);
                        rep_str.push(PairRepStr::Both);
                    }
                    _ => return FastPlan::General,
                },
            }
        }
        let inplace = match rep_u16.as_slice() {
            [s0, s1] => Some([*s0, *s1]),
            _ => None,
        };
        return FastPlan::FixedPair(FixedPairPlan {
            first_exact,
            first,
            second,
            matches_non_ascii,
            ignore_case: flags.ignore_case,
            rep_ascii,
            inplace,
            rep_u16,
            rep_str,
        });
    }

    // Tier 3: general linear ASCII sequence (e.g. 'item_(\d+)'->'id_$1', '(\w+) (\w+)'->'$2 $1').
    let first_lit = match &atoms[0].kind {
        FastAtomKind::Lit(bytes) if bytes.len() >= 2 => String::from_utf8(bytes.clone()).ok(),
        _ => None,
    };
    let first_set = atoms[0].first_set();
    let first_byte = first_set.exact_byte();
    let pieces_u16 = pieces
        .iter()
        .map(|p| match p {
            Piece::Literal(t) => SeqPieceU16::Lit(t.encode_utf16().collect()),
            Piece::Group(g, _) => SeqPieceU16::Group(*g),
        })
        .collect();
    let pieces_str = pieces
        .iter()
        .map(|p| match p {
            Piece::Literal(t) => SeqPieceStr::Lit(t.clone()),
            Piece::Group(g, _) => SeqPieceStr::Group(*g),
        })
        .collect();
    FastPlan::AsciiSeq(AsciiSeqPlan {
        atoms,
        group_ranges,
        pieces_u16,
        pieces_str,
        first_lit,
        first_byte,
        first_set,
        matches_non_ascii,
        ignore_case: flags.ignore_case,
        rep_ascii,
    })
}

pub(super) fn regexprep_options(options: &[Value]) -> Result<RegexprepOptions> {
    let who = "regexprep";
    let mut flags = Flags::new(false);
    let mut nth = None;
    let mut preserve_case = false;
    for option in options {
        if let Value::Matrix(m) = option
            && m.len() == 1
        {
            let n = m.data()[0];
            if !(n >= 1. && n.fract() == 0. && n <= MAX_CHARACTER_UNITS as f64 + 1.) {
                return Err(format!(
                    "{who}: the match number must be a positive integer"
                ));
            }
            nth = Some(n as usize);
            continue;
        }
        let raw = raw_text(option).ok_or(format!("{who}: options must be text"))?;
        let text = raw.to_ascii_lowercase();
        if text == "preservecase" {
            preserve_case = true;
            flags.ignore_case = true;
            continue;
        }
        if !flags.set(&text) {
            return Err(format!("Invalid option for {who}: {raw}."));
        }
    }
    if flags.once && nth.is_none() {
        nth = Some(1);
    }
    Ok(RegexprepOptions {
        flags,
        nth,
        preserve_case,
    })
}

pub(super) fn regexprep_rule(
    expr: &str,
    rep: &str,
    options: &RegexprepOptions,
) -> Result<RegexprepRule> {
    let flags_bits = compile_flags_bits(&options.flags);
    let cacheable = !options.preserve_case && is_cacheable_rule(expr, rep);
    if cacheable
        && let Some(hit) = REGEXPREP_CACHE.with(|cache| {
            let cache = cache.borrow();
            cache.as_ref().and_then(|entry| {
                (entry.flags == flags_bits && entry.expr == expr && entry.rep == rep)
                    .then(|| Arc::clone(&entry.rule))
            })
        })
    {
        return Ok(RegexprepRule(hit));
    }
    let (pattern, fast_eligible) = compile_with_meta("regexprep", expr, &options.flags)?;
    let pieces = replacement(rep, &pattern)?;
    let fast = if fast_eligible && !options.preserve_case {
        build_fast_plan(expr, &options.flags, &pattern, &pieces)
    } else {
        FastPlan::General
    };
    let should_cache = cacheable && fast.is_specialized();
    let rule = Arc::new(CompiledRegexprepRule {
        matcher: pattern.matcher,
        pieces,
        fast,
    });
    if should_cache {
        REGEXPREP_CACHE.with(|cache| {
            *cache.borrow_mut() = Some(CachedRule {
                expr: expr.to_owned(),
                rep: rep.to_owned(),
                flags: flags_bits,
                rule: Arc::clone(&rule),
            });
        });
    }
    Ok(RegexprepRule(rule))
}

#[inline(always)]
fn check_cancel_flag(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Calculation cancelled".into())
    } else {
        Ok(())
    }
}

/// Fast vectorized check that every UTF-16 code unit is ASCII (< 128).
/// Pure ASCII implies zero UTF-16 surrogates.
fn is_ascii_u16(units: &[u16], cancel: &AtomicBool) -> Result<bool> {
    for chunk in units.chunks(4096) {
        check_cancel_flag(cancel)?;
        let acc = chunk.iter().fold(0u16, |a, &u| a | u);
        if acc >= 128 {
            return Ok(false);
        }
    }
    Ok(true)
}

fn ascii_u16_to_string(units: &[u16], cancel: &AtomicBool) -> Result<String> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(units.len())
        .map_err(|_| "Unable to allocate character projection")?;
    for chunk in units.chunks(4096) {
        check_cancel_flag(cancel)?;
        bytes.extend(chunk.iter().map(|&u| u as u8));
    }
    Ok(String::from_utf8(bytes).expect("verified ASCII units"))
}

fn char_row_to_utf8(c: &CharacterRow, cancel: &AtomicBool) -> Result<String> {
    let units = c.units();
    if units.is_empty() {
        return Ok(String::new());
    }
    if is_ascii_u16(units, cancel)? {
        ascii_u16_to_string(units, cancel)
    } else {
        c.to_utf8(cancel)
    }
}

fn utf8_to_char_row(s: &str, cancel: &AtomicBool) -> Result<Array> {
    check_cancel_flag(cancel)?;
    if s.is_ascii() {
        if s.len() > MAX_CHARACTER_UNITS {
            return Err("Character row exceeds 65536 UTF-16 units".into());
        }
        let mut units = Vec::new();
        units
            .try_reserve_exact(s.len())
            .map_err(|_| "Unable to allocate character row")?;
        for chunk in s.as_bytes().chunks(4096) {
            check_cancel_flag(cancel)?;
            units.extend(chunk.iter().map(|&b| u16::from(b)));
        }
        return Ok(CharacterRow::from_units(units, cancel)?.into());
    }
    Ok(CharacterRow::from_text(s, cancel)?.into())
}

#[inline(always)]
fn push_u16_unit(out: &mut Vec<u16>, unit: u16) -> Result<()> {
    let new_len = out.len() + 1;
    if new_len > MAX_CHARACTER_UNITS {
        return Err("Character row exceeds 65536 UTF-16 units".into());
    }
    if new_len > out.capacity() {
        let target = out
            .capacity()
            .saturating_mul(2)
            .max(new_len)
            .min(MAX_CHARACTER_UNITS);
        out.try_reserve_exact(target - out.len())
            .map_err(|_| "Unable to allocate character row")?;
    }
    out.push(unit);
    Ok(())
}

#[inline(always)]
fn push_u16_slice(out: &mut Vec<u16>, slice: &[u16]) -> Result<()> {
    let new_len = out.len().saturating_add(slice.len());
    if new_len > MAX_CHARACTER_UNITS {
        return Err("Character row exceeds 65536 UTF-16 units".into());
    }
    if new_len > out.capacity() {
        let target = out
            .capacity()
            .saturating_mul(2)
            .max(new_len)
            .min(MAX_CHARACTER_UNITS);
        out.try_reserve_exact(target - out.len())
            .map_err(|_| "Unable to allocate character row")?;
    }
    out.extend_from_slice(slice);
    Ok(())
}

fn push_str_bounded(out: &mut String, text: &str, limit: usize) -> Result<()> {
    if out.len().saturating_add(text.len()) > limit {
        return Err(format!(
            "regexprep: result exceeds {MAX_CHARACTER_UNITS} characters"
        ));
    }
    out.push_str(text);
    Ok(())
}

fn fast_single_char_u16(
    units: &[u16],
    plan: &SingleCharPlan,
    nth: Option<usize>,
    cancel: &AtomicBool,
) -> Result<Option<Vec<u16>>> {
    check_cancel_flag(cancel)?;
    let len = units.len();
    if len == 0 {
        return Ok(None);
    }
    if nth.is_none() {
        if let Some(rep_u16) = plan.inplace_u16 {
            if let Some(exact) = plan.exact {
                let needle = u16::from(exact);
                let mut first = None;
                for (ci, chunk) in units.chunks(4096).enumerate() {
                    check_cancel_flag(cancel)?;
                    if let Some(pos) = chunk.iter().position(|&u| u == needle) {
                        first = Some(ci * 4096 + pos);
                        break;
                    }
                }
                let Some(start) = first else {
                    return Ok(None);
                };
                let mut out = units.to_vec();
                for chunk in out[start..].chunks_mut(4096) {
                    check_cancel_flag(cancel)?;
                    for u in chunk {
                        if *u == needle {
                            *u = rep_u16;
                        }
                    }
                }
                return Ok(Some(out));
            }
            let set = plan.set;
            let mut first = None;
            for (ci, chunk) in units.chunks(4096).enumerate() {
                check_cancel_flag(cancel)?;
                if let Some(pos) = chunk.iter().position(|&u| set.contains_u16(u)) {
                    first = Some(ci * 4096 + pos);
                    break;
                }
            }
            let Some(start) = first else {
                return Ok(None);
            };
            let mut out = units.to_vec();
            for chunk in out[start..].chunks_mut(4096) {
                check_cancel_flag(cancel)?;
                for u in chunk {
                    if set.contains_u16(*u) {
                        *u = rep_u16;
                    }
                }
            }
            return Ok(Some(out));
        }
        if plan.delete {
            let set = plan.set;
            let exact = plan.exact.map(u16::from);
            let mut first = None;
            for (ci, chunk) in units.chunks(4096).enumerate() {
                check_cancel_flag(cancel)?;
                let pos = match exact {
                    Some(n) => chunk.iter().position(|&u| u == n),
                    None => chunk.iter().position(|&u| set.contains_u16(u)),
                };
                if let Some(pos) = pos {
                    first = Some(ci * 4096 + pos);
                    break;
                }
            }
            let Some(start) = first else {
                return Ok(None);
            };
            let mut out = Vec::new();
            out.try_reserve_exact(len.min(MAX_CHARACTER_UNITS))
                .map_err(|_| "Unable to allocate character row")?;
            out.extend_from_slice(&units[..start]);
            for chunk in units[start..].chunks(4096) {
                check_cancel_flag(cancel)?;
                if let Some(n) = exact {
                    for &u in chunk {
                        if u != n {
                            out.push(u);
                        }
                    }
                } else {
                    for &u in chunk {
                        if !set.contains_u16(u) {
                            out.push(u);
                        }
                    }
                }
            }
            return Ok(Some(out));
        }
    }

    let set = plan.set;
    let exact = plan.exact.map(u16::from);
    let mut out: Option<Vec<u16>> = None;
    let mut last = 0usize;
    let mut match_index = 0usize;
    let mut i = 0usize;
    while i < len {
        check_cancel_flag(cancel)?;
        let chunk_end = (i + 4096).min(len);
        while i < chunk_end {
            let u = units[i];
            let matched = match exact {
                Some(n) => u == n,
                None => set.contains_u16(u),
            };
            if !matched {
                i += 1;
                continue;
            }
            match_index += 1;
            if nth.is_some_and(|n| match_index < n) {
                i += 1;
                continue;
            }
            let buf = match &mut out {
                Some(b) => b,
                None => {
                    let mut b = Vec::new();
                    b.try_reserve_exact(len.min(MAX_CHARACTER_UNITS))
                        .map_err(|_| "Unable to allocate character row")?;
                    out = Some(b);
                    out.as_mut().unwrap()
                }
            };
            push_u16_slice(buf, &units[last..i])?;
            for (pi, &slot) in plan.rep_u16.iter().enumerate() {
                if pi > 0 && pi.is_multiple_of(1024) {
                    check_cancel_flag(cancel)?;
                }
                let unit = match slot {
                    SingleSlot::Lit(lit) => lit,
                    SingleSlot::Matched => u,
                };
                push_u16_unit(buf, unit)?;
            }
            i += 1;
            last = i;
            if nth.is_some() {
                push_u16_slice(buf, &units[last..])?;
                return Ok(out);
            }
        }
    }
    if let Some(mut buf) = out {
        push_u16_slice(&mut buf, &units[last..])?;
        Ok(Some(buf))
    } else {
        Ok(None)
    }
}

fn fast_fixed_pair_u16(
    units: &[u16],
    plan: &FixedPairPlan,
    nth: Option<usize>,
    cancel: &AtomicBool,
) -> Result<Option<Vec<u16>>> {
    check_cancel_flag(cancel)?;
    let len = units.len();
    if len < 2 {
        return Ok(None);
    }
    let second = plan.second;
    if nth.is_none()
        && let Some([s0, s1]) = plan.inplace
    {
        if let Some(fb) = plan.first_exact {
            let fb16 = u16::from(fb);
            let mut i = 0usize;
            let mut found = false;
            while i + 1 < len {
                check_cancel_flag(cancel)?;
                let end = (i + 4096).min(len - 1);
                while i < end {
                    if units[i] == fb16 && second.contains_u16(units[i + 1]) {
                        found = true;
                        break;
                    }
                    i += 1;
                }
                if found {
                    break;
                }
            }
            if !found {
                return Ok(None);
            }
            let mut out = units.to_vec();
            if let (PairSlot::Second, PairSlot::Lit(rep1)) = (s0, s1) {
                while i + 1 < len {
                    check_cancel_flag(cancel)?;
                    let end = (i + 4096).min(len - 1);
                    while i < end {
                        if out[i] == fb16 {
                            let c = out[i + 1];
                            if second.contains_u16(c) {
                                out[i] = c;
                                out[i + 1] = rep1;
                                i += 2;
                                continue;
                            }
                        }
                        i += 1;
                    }
                }
            } else {
                while i + 1 < len {
                    check_cancel_flag(cancel)?;
                    let end = (i + 4096).min(len - 1);
                    while i < end {
                        if out[i] == fb16 {
                            let c = out[i + 1];
                            if second.contains_u16(c) {
                                out[i] = s0.eval(fb16, c);
                                out[i + 1] = s1.eval(fb16, c);
                                i += 2;
                                continue;
                            }
                        }
                        i += 1;
                    }
                }
            }
            return Ok(Some(out));
        }

        let first = plan.first;
        let mut i = 0usize;
        let mut found = false;
        while i + 1 < len {
            check_cancel_flag(cancel)?;
            let end = (i + 4096).min(len - 1);
            while i < end {
                if first.contains_u16(units[i]) && second.contains_u16(units[i + 1]) {
                    found = true;
                    break;
                }
                i += 1;
            }
            if found {
                break;
            }
        }
        if !found {
            return Ok(None);
        }
        let mut out = units.to_vec();
        while i + 1 < len {
            check_cancel_flag(cancel)?;
            let end = (i + 4096).min(len - 1);
            while i < end {
                let a = out[i];
                if first.contains_u16(a) {
                    let c = out[i + 1];
                    if second.contains_u16(c) {
                        out[i] = s0.eval(a, c);
                        out[i + 1] = s1.eval(a, c);
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
        }
        return Ok(Some(out));
    }

    let first = plan.first;
    let first_exact = plan.first_exact.map(u16::from);
    let mut out: Option<Vec<u16>> = None;
    let mut last = 0usize;
    let mut match_index = 0usize;
    let mut i = 0usize;
    while i + 1 < len {
        check_cancel_flag(cancel)?;
        let end = (i + 4096).min(len - 1);
        while i < end {
            let a = units[i];
            let first_ok = match first_exact {
                Some(fb) => a == fb,
                None => first.contains_u16(a),
            };
            if !first_ok {
                i += 1;
                continue;
            }
            let c = units[i + 1];
            if !second.contains_u16(c) {
                i += 1;
                continue;
            }
            match_index += 1;
            if nth.is_some_and(|n| match_index < n) {
                i += 2;
                continue;
            }
            let buf = match &mut out {
                Some(b) => b,
                None => {
                    let mut b = Vec::new();
                    b.try_reserve_exact(len.min(MAX_CHARACTER_UNITS))
                        .map_err(|_| "Unable to allocate character row")?;
                    out = Some(b);
                    out.as_mut().unwrap()
                }
            };
            push_u16_slice(buf, &units[last..i])?;
            for (pi, &slot) in plan.rep_u16.iter().enumerate() {
                if pi > 0 && pi.is_multiple_of(1024) {
                    check_cancel_flag(cancel)?;
                }
                push_u16_unit(buf, slot.eval(a, c))?;
            }
            i += 2;
            last = i;
            if nth.is_some() {
                push_u16_slice(buf, &units[last..])?;
                return Ok(out);
            }
        }
    }
    if let Some(mut buf) = out {
        push_u16_slice(&mut buf, &units[last..])?;
        Ok(Some(buf))
    } else {
        Ok(None)
    }
}

#[inline(always)]
fn seq_match_at_u16(
    plan: &AsciiSeqPlan,
    units: &[u16],
    pos: usize,
    starts: &mut [usize; MAX_FAST_ATOMS + 1],
) -> Option<usize> {
    let len = units.len();
    let mut p = pos;
    for (idx, atom) in plan.atoms.iter().enumerate() {
        starts[idx] = p;
        match &atom.kind {
            FastAtomKind::Lit(lit) => {
                if p + lit.len() > len {
                    return None;
                }
                for (k, &b) in lit.iter().enumerate() {
                    if units[p + k] != u16::from(b) {
                        return None;
                    }
                }
                p += lit.len();
            }
            FastAtomKind::Class(set) => {
                if p >= len || !set.contains_u16(units[p]) {
                    return None;
                }
                p += 1;
                if atom.one_or_more {
                    while p < len && set.contains_u16(units[p]) {
                        p += 1;
                    }
                }
            }
        }
    }
    starts[plan.atoms.len()] = p;
    Some(p)
}

fn fast_ascii_seq_u16(
    units: &[u16],
    plan: &AsciiSeqPlan,
    nth: Option<usize>,
    cancel: &AtomicBool,
) -> Result<Option<Vec<u16>>> {
    check_cancel_flag(cancel)?;
    let len = units.len();
    if len == 0 {
        return Ok(None);
    }
    let mut starts = [0usize; MAX_FAST_ATOMS + 1];
    let mut out: Option<Vec<u16>> = None;
    let mut last = 0usize;
    let mut match_index = 0usize;
    let mut i = 0usize;
    let first_byte = plan.first_byte.map(u16::from);
    let first_set = plan.first_set;
    while i < len {
        check_cancel_flag(cancel)?;
        let chunk_end = (i + 4096).min(len);
        while i < chunk_end {
            let lead_ok = match first_byte {
                Some(fb) => units[i] == fb,
                None => first_set.contains_u16(units[i]),
            };
            if !lead_ok {
                i += 1;
                continue;
            }
            let Some(end) = seq_match_at_u16(plan, units, i, &mut starts) else {
                i += 1;
                continue;
            };
            match_index += 1;
            if nth.is_some_and(|n| match_index < n) {
                i = end;
                continue;
            }
            let buf = match &mut out {
                Some(b) => b,
                None => {
                    let mut b = Vec::new();
                    b.try_reserve_exact(len.min(MAX_CHARACTER_UNITS))
                        .map_err(|_| "Unable to allocate character row")?;
                    out = Some(b);
                    out.as_mut().unwrap()
                }
            };
            push_u16_slice(buf, &units[last..i])?;
            for (pi, piece) in plan.pieces_u16.iter().enumerate() {
                if pi > 0 && pi.is_multiple_of(1024) {
                    check_cancel_flag(cancel)?;
                }
                match piece {
                    SeqPieceU16::Lit(lit) => push_u16_slice(buf, lit)?,
                    SeqPieceU16::Group(g) => {
                        let (sa, ea) = plan.group_ranges[*g];
                        push_u16_slice(buf, &units[starts[sa]..starts[ea]])?;
                    }
                }
            }
            last = end;
            i = end;
            if nth.is_some() {
                push_u16_slice(buf, &units[last..])?;
                return Ok(out);
            }
        }
    }
    if let Some(mut buf) = out {
        push_u16_slice(&mut buf, &units[last..])?;
        Ok(Some(buf))
    } else {
        Ok(None)
    }
}

fn fast_replace_ascii_u16(
    units: &[u16],
    rule: &CompiledRegexprepRule,
    nth: Option<usize>,
    cancel: &AtomicBool,
) -> Result<Option<Vec<u16>>> {
    match &rule.fast {
        FastPlan::SingleChar(plan) => fast_single_char_u16(units, plan, nth, cancel),
        FastPlan::FixedPair(plan) => fast_fixed_pair_u16(units, plan, nth, cancel),
        FastPlan::AsciiSeq(plan) => fast_ascii_seq_u16(units, plan, nth, cancel),
        FastPlan::General => Ok(None),
    }
}

#[inline(always)]
fn seq_match_at_bytes(
    plan: &AsciiSeqPlan,
    bytes: &[u8],
    pos: usize,
    starts: &mut [usize; MAX_FAST_ATOMS + 1],
) -> Option<usize> {
    let len = bytes.len();
    let mut p = pos;
    for (idx, atom) in plan.atoms.iter().enumerate() {
        starts[idx] = p;
        match &atom.kind {
            FastAtomKind::Lit(lit) => {
                if p + lit.len() > len || &bytes[p..p + lit.len()] != lit.as_slice() {
                    return None;
                }
                p += lit.len();
            }
            FastAtomKind::Class(set) => {
                if p >= len || !set.contains_byte(bytes[p]) {
                    return None;
                }
                p += 1;
                if atom.one_or_more {
                    while p < len && set.contains_byte(bytes[p]) {
                        p += 1;
                    }
                }
            }
        }
    }
    starts[plan.atoms.len()] = p;
    Some(p)
}

fn fast_replace_str(
    s: &str,
    rule: &CompiledRegexprepRule,
    nth: Option<usize>,
    cancel: &AtomicBool,
) -> Result<Option<String>> {
    check_cancel_flag(cancel)?;
    let bytes = s.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return Ok(None);
    }
    let limit = 3 * MAX_CHARACTER_UNITS;
    let mut out = String::new();
    let mut replaced = false;
    let mut last = 0usize;
    let mut match_index = 0usize;

    match &rule.fast {
        FastPlan::SingleChar(plan) => {
            let mut i = 0usize;
            while i < len {
                check_cancel_flag(cancel)?;
                if let Some(exact) = plan.exact {
                    let Some(rel) = s[i..].find(exact as char) else {
                        break;
                    };
                    i += rel;
                } else {
                    let chunk_end = (i + 4096).min(len);
                    while i < chunk_end && !plan.set.contains_byte(bytes[i]) {
                        i += 1;
                    }
                    if i == chunk_end {
                        continue;
                    }
                }
                match_index += 1;
                if nth.is_some_and(|n| match_index < n) {
                    i += 1;
                    continue;
                }
                if !replaced {
                    out.reserve(len);
                    replaced = true;
                }
                push_str_bounded(&mut out, &s[last..i], limit)?;
                let matched = &s[i..i + 1];
                for (pi, slot) in plan.rep_str.iter().enumerate() {
                    if pi > 0 && pi.is_multiple_of(1024) {
                        check_cancel_flag(cancel)?;
                    }
                    let text = match slot {
                        SingleStrSlot::Lit(lit) => lit.as_str(),
                        SingleStrSlot::Matched => matched,
                    };
                    push_str_bounded(&mut out, text, limit)?;
                }
                i += 1;
                last = i;
                if nth.is_some() {
                    break;
                }
            }
        }
        FastPlan::FixedPair(plan) => {
            let mut i = 0usize;
            while i + 1 < len {
                check_cancel_flag(cancel)?;
                if let Some(fb) = plan.first_exact {
                    let Some(rel) = s[i..].find(fb as char) else {
                        break;
                    };
                    i += rel;
                    if i + 1 >= len {
                        break;
                    }
                    if !plan.second.contains_byte(bytes[i + 1]) {
                        i += 1;
                        continue;
                    }
                } else {
                    let chunk_end = (i + 4096).min(len - 1);
                    while i < chunk_end
                        && !(plan.first.contains_byte(bytes[i])
                            && plan.second.contains_byte(bytes[i + 1]))
                    {
                        i += 1;
                    }
                    if i == chunk_end {
                        continue;
                    }
                }
                match_index += 1;
                if nth.is_some_and(|n| match_index < n) {
                    i += 2;
                    continue;
                }
                if !replaced {
                    out.reserve(len);
                    replaced = true;
                }
                push_str_bounded(&mut out, &s[last..i], limit)?;
                for (pi, slot) in plan.rep_str.iter().enumerate() {
                    if pi > 0 && pi.is_multiple_of(1024) {
                        check_cancel_flag(cancel)?;
                    }
                    let text = match slot {
                        PairRepStr::Lit(lit) => lit.as_str(),
                        PairRepStr::First => &s[i..i + 1],
                        PairRepStr::Second => &s[i + 1..i + 2],
                        PairRepStr::Both => &s[i..i + 2],
                    };
                    push_str_bounded(&mut out, text, limit)?;
                }
                i += 2;
                last = i;
                if nth.is_some() {
                    break;
                }
            }
        }
        FastPlan::AsciiSeq(plan) => {
            let mut starts = [0usize; MAX_FAST_ATOMS + 1];
            let mut i = 0usize;
            while i < len {
                check_cancel_flag(cancel)?;
                if let Some(prefix) = &plan.first_lit {
                    let Some(rel) = s[i..].find(prefix.as_str()) else {
                        break;
                    };
                    i += rel;
                } else if let Some(fb) = plan.first_byte {
                    let Some(rel) = s[i..].find(fb as char) else {
                        break;
                    };
                    i += rel;
                } else {
                    let chunk_end = (i + 4096).min(len);
                    while i < chunk_end && !plan.first_set.contains_byte(bytes[i]) {
                        i += 1;
                    }
                    if i == chunk_end {
                        continue;
                    }
                }
                let Some(end) = seq_match_at_bytes(plan, bytes, i, &mut starts) else {
                    i += 1;
                    continue;
                };
                match_index += 1;
                if nth.is_some_and(|n| match_index < n) {
                    i = end;
                    continue;
                }
                if !replaced {
                    out.reserve(len);
                    replaced = true;
                }
                push_str_bounded(&mut out, &s[last..i], limit)?;
                for (pi, piece) in plan.pieces_str.iter().enumerate() {
                    if pi > 0 && pi.is_multiple_of(1024) {
                        check_cancel_flag(cancel)?;
                    }
                    let text = match piece {
                        SeqPieceStr::Lit(lit) => lit.as_str(),
                        SeqPieceStr::Group(g) => {
                            let (sa, ea) = plan.group_ranges[*g];
                            &s[starts[sa]..starts[ea]]
                        }
                    };
                    push_str_bounded(&mut out, text, limit)?;
                }
                last = end;
                i = end;
                if nth.is_some() {
                    break;
                }
            }
        }
        FastPlan::General => return Ok(None),
    }

    if !replaced {
        return Ok(None);
    }
    push_str_bounded(&mut out, &s[last..], limit)?;
    Ok(Some(out))
}

enum BorrowedTexts<'a> {
    One(Cow<'a, str>),
    Cell(Vec<String>),
}

impl<'a> BorrowedTexts<'a> {
    fn len(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::Cell(items) => items.len(),
        }
    }
    fn get(&self, i: usize) -> &str {
        match self {
            Self::One(s) => s.as_ref(),
            Self::Cell(items) => &items[i],
        }
    }
}

fn validate_char_row(what: &str, c: &CharacterRow) -> Result<()> {
    if c.units().is_empty() {
        return Ok(());
    }
    if c.rows() != 1 {
        return Err(not_text(what));
    }
    if c.is_oversized() {
        return Err(format!("{what} exceeds {MAX_CHARACTER_UNITS} UTF-16 units"));
    }
    Ok(())
}

fn borrowed_texts<'a>(what: &str, v: &'a Value, cancel: &AtomicBool) -> Result<BorrowedTexts<'a>> {
    Ok(match v {
        Value::Text(s) | Value::QuotedString(s) => BorrowedTexts::One(Cow::Borrowed(s.as_str())),
        Value::Container(Array::Character(c)) => {
            validate_char_row(what, c)?;
            BorrowedTexts::One(Cow::Owned(char_row_to_utf8(c, cancel)?))
        }
        Value::Container(Array::Cell(cell)) => {
            let mut items = Vec::with_capacity(cell.len());
            for i in 0..cell.len() {
                if i.is_multiple_of(1024) {
                    check_cancel_flag(cancel)?;
                }
                match cell.get_linear(i)?.as_ref() {
                    Array::Character(c) => {
                        validate_char_row(what, c)?;
                        items.push(char_row_to_utf8(c, cancel)?);
                    }
                    _ => return Err(not_text(what)),
                }
            }
            BorrowedTexts::Cell(items)
        }
        _ => return Err(not_text(what)),
    })
}

enum CharSubject<'a> {
    Empty,
    Ascii(&'a CharacterRow),
    Utf8(String, &'a CharacterRow),
}

enum RegexprepSubject<'a> {
    Str(&'a str),
    Char(CharSubject<'a>),
    Cell(usize, usize, Vec<CharSubject<'a>>),
}

fn prepare_char_subject<'a>(c: &'a CharacterRow, cancel: &AtomicBool) -> Result<CharSubject<'a>> {
    validate_char_row("STRING", c)?;
    if c.units().is_empty() {
        Ok(CharSubject::Empty)
    } else if is_ascii_u16(c.units(), cancel)? {
        Ok(CharSubject::Ascii(c))
    } else {
        // Validate UTF-16 surrogates up front to preserve exact error ordering.
        Ok(CharSubject::Utf8(c.to_utf8(cancel)?, c))
    }
}

fn apply_rules_to_str(
    s: &str,
    rules: &[RegexprepRule],
    options: &RegexprepOptions,
    engine: &Engine,
) -> Result<Array> {
    let mut current: Cow<'_, str> = Cow::Borrowed(s);
    for rule in rules {
        if let Some(changed) = engine.strings2_replace(&current, rule, options)? {
            current = Cow::Owned(changed);
        }
    }
    utf8_to_char_row(&current, &engine.cancel)
}

fn apply_rules_to_char_subject(
    subject: CharSubject<'_>,
    rules: &[RegexprepRule],
    options: &RegexprepOptions,
    engine: &Engine,
) -> Result<Array> {
    match subject {
        CharSubject::Empty => apply_rules_to_str("", rules, options, engine),
        CharSubject::Utf8(mut text, orig) => {
            let mut modified = false;
            for rule in rules {
                if let Some(changed) = engine.strings2_replace(&text, rule, options)? {
                    text = changed;
                    modified = true;
                }
            }
            if !modified {
                if !orig.is_nd() {
                    Ok(Array::Character(orig.clone()))
                } else {
                    utf8_to_char_row(&text, &engine.cancel)
                }
            } else {
                utf8_to_char_row(&text, &engine.cancel)
            }
        }
        CharSubject::Ascii(orig) => {
            let mut current: Cow<'_, [u16]> = Cow::Borrowed(orig.units());
            let mut buf_is_ascii = true;
            let mut rule_idx = 0usize;
            while rule_idx < rules.len() && buf_is_ascii && rules[rule_idx].0.fast.is_specialized()
            {
                if let Some(next) = fast_replace_ascii_u16(
                    &current,
                    &rules[rule_idx].0,
                    options.nth,
                    &engine.cancel,
                )? {
                    buf_is_ascii = rules[rule_idx].0.fast.rep_is_ascii();
                    current = Cow::Owned(next);
                }
                rule_idx += 1;
            }
            if rule_idx == rules.len() {
                return Ok(match current {
                    Cow::Borrowed(_) if !orig.is_nd() => Array::Character(orig.clone()),
                    Cow::Borrowed(units) => {
                        CharacterRow::from_units(units.to_vec(), &engine.cancel)?.into()
                    }
                    Cow::Owned(mut units) => {
                        if units.capacity() > MAX_CHARACTER_UNITS {
                            units.shrink_to_fit();
                        }
                        CharacterRow::from_units(units, &engine.cancel)?.into()
                    }
                });
            }
            let mut modified = matches!(current, Cow::Owned(_));
            let mut text = if buf_is_ascii {
                ascii_u16_to_string(&current, &engine.cancel)?
            } else {
                String::from_utf16(&current)
                    .map_err(|_| "Character row contains an unpaired UTF-16 surrogate")?
            };
            for rule in &rules[rule_idx..] {
                if let Some(changed) = engine.strings2_replace(&text, rule, options)? {
                    text = changed;
                    modified = true;
                }
            }
            if !modified && !orig.is_nd() {
                Ok(Array::Character(orig.clone()))
            } else {
                utf8_to_char_row(&text, &engine.cancel)
            }
        }
    }
}

enum RuleList {
    One(RegexprepRule),
    Many(Vec<RegexprepRule>),
}

impl RuleList {
    fn as_slice(&self) -> &[RegexprepRule] {
        match self {
            Self::One(r) => std::slice::from_ref(r),
            Self::Many(v) => v.as_slice(),
        }
    }
}

/// str2double grammar: an optional real part and an optional imaginary part
/// ending in i or j, commas between digits, e/E exponents, Inf and NaN.
fn parse_double(text: &str) -> Option<(f64, f64)> {
    let b = text
        .trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0')
        .as_bytes();
    if b.is_empty() {
        return None;
    }
    let skip = |p: &mut usize| {
        while *p < b.len() && b[*p].is_ascii_whitespace() {
            *p += 1;
        }
    };
    let unit = |p: usize| p < b.len() && matches!(b[p], b'i' | b'j');
    match number(b, 0, true) {
        Some((value, mut p)) => {
            skip(&mut p);
            if p == b.len() {
                return Some((value, 0.));
            }
            if unit(p) {
                p += 1;
                skip(&mut p);
                return (p == b.len()).then_some((0., value));
            }
            let sign = match b[p] {
                b'+' => 1.,
                b'-' => -1.,
                _ => return None,
            };
            p += 1;
            skip(&mut p);
            let (magnitude, mut p) = number(b, p, false).unwrap_or((1., p));
            skip(&mut p);
            if !unit(p) {
                return None;
            }
            p += 1;
            skip(&mut p);
            (p == b.len()).then_some((value, sign * magnitude))
        }
        None => {
            let mut p = 0;
            let mut sign = 1.;
            if matches!(b[0], b'+' | b'-') {
                sign = if b[0] == b'-' { -1. } else { 1. };
                p = 1;
                skip(&mut p);
            }
            if !unit(p) {
                return None;
            }
            p += 1;
            skip(&mut p);
            (p == b.len()).then_some((0., sign))
        }
    }
}

/// One real number at `p`: digits (commas allowed between digits), a decimal
/// point, an exponent, or Inf/NaN in any case.
fn number(b: &[u8], mut p: usize, signed: bool) -> Option<(f64, usize)> {
    let mut negative = false;
    if signed && p < b.len() && matches!(b[p], b'+' | b'-') {
        negative = b[p] == b'-';
        p += 1;
    }
    let rest = &b[p..];
    let word = |w: &[u8]| rest.len() >= w.len() && rest[..w.len()].eq_ignore_ascii_case(w);
    let sign = if negative { -1. } else { 1. };
    if word(b"inf") {
        return Some((sign * f64::INFINITY, p + 3));
    }
    if word(b"nan") {
        return Some((f64::NAN, p + 3));
    }
    let mut text = String::new();
    let mut digits = 0;
    while p < b.len() {
        if b[p].is_ascii_digit() {
            text.push(b[p] as char);
            digits += 1;
        } else if !(b[p] == b',' && digits > 0 && b.get(p + 1).is_some_and(u8::is_ascii_digit)) {
            break;
        }
        p += 1;
    }
    if p < b.len() && b[p] == b'.' {
        text.push('.');
        p += 1;
        while p < b.len() && b[p].is_ascii_digit() {
            text.push(b[p] as char);
            digits += 1;
            p += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if p < b.len() && matches!(b[p], b'e' | b'E') {
        let mut q = p + 1;
        let mut exponent = String::from("e");
        if q < b.len() && matches!(b[q], b'+' | b'-') {
            exponent.push(b[q] as char);
            q += 1;
        }
        let first = q;
        while q < b.len() && b[q].is_ascii_digit() {
            exponent.push(b[q] as char);
            q += 1;
        }
        if q > first {
            text.push_str(&exponent);
            p = q;
        }
    }
    text.parse::<f64>().ok().map(|v| (sign * v, p))
}

/// Rewrite the constants str2num admits into literals; None rejects the text.
/// `logical` stays true while every leaf is true/false; `operators` records
/// any arithmetic (whose result is double, as in MATLAB).
fn literal(e: &Expr, logical: &mut bool, operators: &mut bool) -> Option<Expr> {
    Some(match e {
        Expr::Number(v) => {
            *logical = false;
            Expr::Number(*v)
        }
        Expr::Imaginary(v) => {
            *logical = false;
            Expr::Imaginary(*v)
        }
        Expr::Name(name) => match name.as_str() {
            "true" => Expr::Number(1.),
            "false" => Expr::Number(0.),
            other => {
                *logical = false;
                match other {
                    "Inf" | "inf" => Expr::Number(f64::INFINITY),
                    "NaN" | "nan" => Expr::Number(crate::MATLAB_NAN),
                    "i" | "j" => Expr::Imaginary(1.),
                    "pi" => Expr::Number(std::f64::consts::PI),
                    "eps" => Expr::Number(f64::EPSILON),
                    _ => return None,
                }
            }
        },
        Expr::Unary(negative, inner) => {
            *operators = true;
            Expr::Unary(*negative, Box::new(literal(inner, logical, operators)?))
        }
        Expr::Binary(token, a, b)
            if matches!(
                token,
                Token::Plus
                    | Token::Minus
                    | Token::Star
                    | Token::Slash
                    | Token::Power
                    | Token::DotStar
                    | Token::DotSlash
                    | Token::DotBackslash
                    | Token::DotPower
            ) =>
        {
            *operators = true;
            Expr::Binary(
                token.clone(),
                Box::new(literal(a, logical, operators)?),
                Box::new(literal(b, logical, operators)?),
            )
        }
        Expr::Range(a, step, b) => {
            *operators = true;
            let step = match step {
                Some(s) => Some(Box::new(literal(s, logical, operators)?)),
                None => None,
            };
            Expr::Range(
                Box::new(literal(a, logical, operators)?),
                step,
                Box::new(literal(b, logical, operators)?),
            )
        }
        Expr::Transpose(inner) => {
            *operators = true;
            Expr::Transpose(Box::new(literal(inner, logical, operators)?))
        }
        Expr::NonConjugateTranspose(inner) => {
            *operators = true;
            Expr::NonConjugateTranspose(Box::new(literal(inner, logical, operators)?))
        }
        Expr::Matrix(rows) => {
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let mut items = Vec::with_capacity(row.len());
                for item in row {
                    items.push(literal(item, logical, operators)?);
                }
                out.push(items);
            }
            Expr::Matrix(out)
        }
        _ => return None,
    })
}

fn is_space_char(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r') || (!c.is_ascii() && c.is_whitespace())
}

/// Unicode punctuation (categories Pc Pd Ps Pe Pi Pf Po): exact for ASCII
/// and Latin-1, the General and CJK punctuation blocks beyond. ASCII symbols
/// such as $ + < = > ^ ` | ~ are not punctuation (as in the reference).
fn is_punctuation(c: char) -> bool {
    matches!(
        c,
        '!'..='#'
            | '%'..='*'
            | ','..='/'
            | ':'
            | ';'
            | '?'
            | '@'
            | '['..=']'
            | '_'
            | '{'
            | '}'
            | '\u{A1}'
            | '\u{A7}'
            | '\u{AB}'
            | '\u{B6}'
            | '\u{B7}'
            | '\u{BB}'
            | '\u{BF}'
            | '\u{2010}'..='\u{2027}'
            | '\u{2030}'..='\u{2043}'
            | '\u{2045}'..='\u{2051}'
            | '\u{2053}'..='\u{205E}'
            | '\u{3001}'..='\u{3003}'
            | '\u{3008}'..='\u{3011}'
    )
}

/// isstrprop categories.
fn property(category: &str) -> Option<fn(char) -> bool> {
    let test: fn(char) -> bool = match category {
        "alpha" => char::is_alphabetic,
        "alphanum" => char::is_alphanumeric,
        "cntrl" => char::is_control,
        "digit" => |c| c.is_ascii_digit(),
        "graphic" => |c| !c.is_control() && !is_space_char(c),
        "lower" => char::is_lowercase,
        "upper" => char::is_uppercase,
        "print" => |c| !c.is_control() && (c == ' ' || !is_space_char(c)),
        "punct" => is_punctuation,
        "wspace" => is_space_char,
        "xdigit" => |c| c.is_ascii_hexdigit(),
        _ => return None,
    };
    Some(test)
}

fn is_varname(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && s.len() <= NAME_LENGTH_MAX
        && !syntax::keyword(s)
}

impl Engine {
    /// One-output calls of this family; `repmat` only for character input.
    pub fn strings2_call(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>> {
        if name == "repmat" {
            return match args.first() {
                Some(
                    Value::Text(_) | Value::QuotedString(_) | Value::Container(Array::Character(_)),
                ) => self.strings2_repmat(args).map(Some),
                _ => Ok(None),
            };
        }
        if !NAMES.contains(&name) {
            return Ok(None);
        }
        Ok(Some(self.strings2_outputs(name, args, 1)?.remove(0)))
    }

    /// `count` outputs of a call of this family.
    pub(super) fn strings2_outputs(
        &mut self,
        name: &str,
        args: &[Value],
        count: usize,
    ) -> Result<Vec<Value>> {
        self.check_cancel()?;
        if matches!(name, "regexp" | "regexpi")
            && args.first().is_some_and(super::string_class::is_string)
        {
            return self.str_regexp(name, args, count);
        }
        if count > 1 && !multiple_outputs(name) {
            return Err("Too many output arguments.".into());
        }
        let value = match name {
            "regexp" | "regexpi" => return self.strings2_regexp(name, args, count),
            "str2num" => return self.strings2_str2num(args, count),
            "regexprep" => self.strings2_regexprep(args)?,
            "str2double" => self.strings2_str2double(args)?,
            "strjust" => self.strings2_strjust(args)?,
            "isspace" => self.strings2_classify(args, is_space_char)?,
            "isletter" => self.strings2_classify(args, char::is_alphabetic)?,
            "isstrprop" => self.strings2_isstrprop(args)?,
            "validatestring" => self.strings2_validatestring(args)?,
            "isvarname" => {
                match args.len() {
                    0 => return Err(too_few()),
                    1 => {}
                    _ => return Err(too_many()),
                }
                let name = match &args[0] {
                    Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
                    Value::Container(Array::Character(c)) if c.rows() == 1 => {
                        String::from_utf16(c.units()).ok()
                    }
                    _ => None,
                };
                Value::Logical(LogicalMatrix::scalar(name.is_some_and(|s| is_varname(&s))))
            }
            _ => unreachable!("NAMES and the match above agree"),
        };
        Ok(vec![value])
    }

    /// A character row or a cell of character rows; `what` names the input in
    /// MATLAB's message (STRING, EXPRESSION, REPLACE).
    fn strings2_texts(&self, what: &str, v: &Value) -> Result<Texts> {
        let row = |c: &CharacterRow| -> Result<String> {
            validate_char_row(what, c)?;
            char_row_to_utf8(c, &self.cancel)
        };
        Ok(match v {
            Value::Text(s) | Value::QuotedString(s) => Texts::One(s.clone()),
            Value::Container(Array::Character(c)) => Texts::One(row(c)?),
            Value::Container(Array::Cell(cell)) => {
                let mut items = Vec::with_capacity(cell.len());
                for i in 0..cell.len() {
                    if i.is_multiple_of(1024) {
                        self.check_cancel()?;
                    }
                    match cell.get_linear(i)?.as_ref() {
                        Array::Character(c) => items.push(row(c)?),
                        _ => return Err(not_text(what)),
                    }
                }
                Texts::Cell(cell.rows(), cell.cols(), items)
            }
            _ => return Err(not_text(what)),
        })
    }

    /// A character row; empty text is 0x0, as regexp and regexprep return it.
    fn strings2_row(&self, s: &str) -> Result<Array> {
        utf8_to_char_row(s, &self.cancel)
    }

    fn strings2_cell(&self, rows: usize, cols: usize, items: Vec<Array>) -> Result<Array> {
        let mut slots = Vec::with_capacity(items.len());
        slots.extend(items.into_iter().map(Arc::new));
        Ok(CellArray::from_shared(rows, cols, slots, &self.cancel)?.into())
    }

    /// The matches of `pattern` in `s`; tokens only when `want_groups`.
    fn strings2_hits(
        &self,
        pattern: &Pattern,
        s: &str,
        flags: &Flags,
        want_groups: bool,
    ) -> Result<Vec<Hit>> {
        let mut hits = Vec::new();
        let width = if want_groups { pattern.tokens.len() } else { 0 };
        let mut locations = pattern.matcher.locations().filter(|_| width != 0);
        let mut start = 0;
        let mut previous_end = None;
        loop {
            self.check_cancel()?;
            let Some(whole) = pattern
                .matcher
                .find(&mut locations, s, start, &self.cancel)?
            else {
                break;
            };
            if whole.is_empty() && previous_end == Some(whole.end) {
                let Some(next) = s[start..].chars().next() else {
                    break;
                };
                start += next.len_utf8();
                continue;
            }
            start = whole.end;
            previous_end = Some(start);
            if whole.is_empty() && !flags.empty_match {
                continue;
            }
            if (hits.len() + 1).saturating_mul(width.max(1)) > MAX_CAPTURE_SLOTS {
                return Err(format!(
                    "regexp: matches times capture groups exceed {MAX_CAPTURE_SLOTS}"
                ));
            }
            let groups = if width != 0 && locations.is_none() {
                // The only capture allowed by the literal matcher is the entire body.
                vec![Capture::Matched(whole.start, whole.end)]
            } else {
                locations.as_ref().map_or_else(Vec::new, |caps| {
                    (0..width).map(|k| pattern.token(caps, k)).collect()
                })
            };
            hits.push(Hit {
                start: whole.start,
                end: whole.end,
                groups,
            });
            if flags.once {
                break;
            }
        }
        Ok(hits)
    }

    fn strings2_regexp(&mut self, name: &str, args: &[Value], count: usize) -> Result<Vec<Value>> {
        let who = name;
        if args.len() < 2 {
            return Err(too_few());
        }
        let texts = self.strings2_texts("STRING", &args[0])?;
        let exprs = self.strings2_texts("EXPRESSION", &args[1])?;
        let mut flags = Flags::new(name == "regexpi");
        let mut order = Vec::new();
        let mut selectors = Vec::new();
        let mut case_option: Option<String> = None;
        for option in &args[2..] {
            let raw = raw_text(option).ok_or(format!("{who}: options must be text"))?;
            let text = raw.to_ascii_lowercase();
            if let Some(kind) = Output::parse(&text) {
                order.push(kind);
                selectors.push(raw);
                continue;
            }
            if matches!(text.as_str(), "ignorecase" | "matchcase") {
                if let Some(earlier) = case_option.as_deref()
                    && earlier != text
                {
                    return Err(format!(
                        "The '{text}' option may not be used in conjunction with the '{earlier}' option."
                    ));
                }
                case_option = Some(text.clone());
            }
            if !flags.set(&text) {
                return Err(format!("Invalid option for {who}: {raw}."));
            }
        }
        let count = count.max(1);
        if let Some(missing) = selectors.get(count) {
            return Err(format!(
                "Not enough outputs specified for '{missing}' option."
            ));
        }
        for kind in Output::DEFAULT {
            if !order.contains(&kind) {
                order.push(kind);
            }
        }
        if count > order.len() {
            return Err("Too many output arguments.".into());
        }
        order.truncate(count);
        let (rows, cols, n, cell) = match (&texts, &exprs) {
            (Texts::One(_), Texts::One(_)) => (1, 1, 1, false),
            (Texts::Cell(r, c, v), Texts::One(_)) | (Texts::One(_), Texts::Cell(r, c, v)) => {
                (*r, *c, v.len(), true)
            }
            (Texts::Cell(r, c, v), Texts::Cell(r2, c2, _)) => {
                if (r, c) != (r2, c2) {
                    return Err(format!("{who}: cell array inputs must have the same size"));
                }
                (*r, *c, v.len(), true)
            }
        };
        let mut patterns = Vec::with_capacity(exprs.len());
        for i in 0..exprs.len() {
            self.check_cancel()?;
            patterns.push(compile(who, exprs.get(i), &flags)?);
        }
        let want_groups = order
            .iter()
            .any(|k| matches!(k, Output::Tokens | Output::TokenExtents | Output::Names));
        let mut results: Vec<Vec<Array>> =
            (0..order.len()).map(|_| Vec::with_capacity(n)).collect();
        for i in 0..n {
            self.check_cancel()?;
            let s = texts.get(i);
            let pattern = &patterns[if patterns.len() == 1 { 0 } else { i }];
            let hits = self.strings2_hits(pattern, s, &flags, want_groups)?;
            let positions = if order
                .iter()
                .any(|k| matches!(k, Output::Start | Output::End | Output::TokenExtents))
            {
                Positions::new(s)
            } else {
                Positions(None)
            };
            for (k, kind) in order.iter().enumerate() {
                let value =
                    self.strings2_regexp_output(*kind, s, pattern, &hits, &positions, flags.once)?;
                results[k].push(value);
            }
        }
        let mut outputs = Vec::with_capacity(order.len());
        for items in results {
            outputs.push(value_of(if cell {
                self.strings2_cell(rows, cols, items)?
            } else {
                items.into_iter().next().expect("one result per output")
            }));
        }
        Ok(outputs)
    }

    /// One regexp output for one text. Without 'once', no match gives 0x0
    /// values; with it, the first match's value itself (or 0x0).
    fn strings2_regexp_output(
        &self,
        kind: Output,
        s: &str,
        pattern: &Pattern,
        hits: &[Hit],
        at: &Positions,
        once: bool,
    ) -> Result<Array> {
        let first = |h: &Hit| at.at(h.start) + 1.;
        let empty_cell = || -> Result<Array> { Ok(CellArray::empty(0, 0, &self.cancel)?.into()) };
        let present = |h: &Hit| -> Vec<Capture> {
            h.groups
                .iter()
                .copied()
                .filter(|t| !matches!(t, Capture::Excluded))
                .collect()
        };
        let tokens = |h: &Hit| -> Result<Array> {
            let mut items = Vec::new();
            for token in present(h) {
                items.push(match token {
                    Capture::Matched(a, b) => self.strings2_row(&s[a..b])?,
                    _ => self.strings2_row("")?,
                });
            }
            self.strings2_cell(1, items.len(), items)
        };
        let extents = |h: &Hit| -> Result<Array> {
            let spans: Vec<(f64, f64)> = present(h)
                .iter()
                .map(|t| match t {
                    Capture::Matched(a, b) => (at.at(*a) + 1., at.at(*b)),
                    _ => (first(h), first(h) - 1.),
                })
                .collect();
            if spans.is_empty() {
                return Ok(Matrix::filled(0, 0, 0.)?.into());
            }
            let mut data: Vec<f64> = spans.iter().map(|p| p.0).collect();
            data.extend(spans.iter().map(|p| p.1));
            Ok(Matrix::from_column_vec(spans.len(), 2, data)?.into())
        };
        let positions = |f: &dyn Fn(&Hit) -> f64| -> Result<Array> {
            let data: Vec<f64> = hits.iter().map(f).collect();
            Ok(match (once, data.first()) {
                (_, None) => Matrix::filled(0, 0, 0.)?,
                (true, Some(&v)) => Matrix::scalar(v),
                (false, Some(_)) => Matrix::from_column_vec(1, data.len(), data)?,
            }
            .into())
        };
        let per_hit = |f: &dyn Fn(&Hit) -> Result<Array>, none: Array| -> Result<Array> {
            if once {
                return match hits.first() {
                    Some(h) => f(h),
                    None => Ok(none),
                };
            }
            if hits.is_empty() {
                return empty_cell();
            }
            let mut items = Vec::with_capacity(hits.len());
            for (n, h) in hits.iter().enumerate() {
                if n.is_multiple_of(1024) {
                    self.check_cancel()?;
                }
                items.push(f(h)?);
            }
            self.strings2_cell(1, items.len(), items)
        };
        match kind {
            Output::Start => positions(&first),
            Output::End => positions(&|h: &Hit| at.at(h.end)),
            Output::Match => per_hit(
                &|h: &Hit| self.strings2_row(&s[h.start..h.end]),
                self.strings2_row("")?,
            ),
            Output::Tokens => per_hit(&tokens, empty_cell()?),
            Output::TokenExtents => per_hit(&extents, empty_cell()?),
            Output::Names => {
                let fields: Vec<String> = pattern.names.iter().map(|n| n.0.clone()).collect();
                let used = if once { hits.len().min(1) } else { hits.len() };
                let mut slots = Vec::with_capacity(used.saturating_mul(fields.len()));
                for (n, h) in hits[..used].iter().enumerate() {
                    if n.is_multiple_of(1024) {
                        self.check_cancel()?;
                    }
                    for &(_, k) in &pattern.names {
                        let text = match h.groups[k] {
                            Capture::Matched(a, b) => &s[a..b],
                            _ => "",
                        };
                        slots.push(Arc::new(self.strings2_row(text)?));
                    }
                }
                let (rows, cols) = if used == 0 { (0, 0) } else { (1, used) };
                Ok(Array::Struct(StructArray::from_slots(
                    rows,
                    cols,
                    fields,
                    slots,
                    &self.cancel,
                )?))
            }
            Output::Split => {
                let mut items = Vec::with_capacity(hits.len() + 1);
                let mut last = 0;
                for (n, h) in hits.iter().enumerate() {
                    if n.is_multiple_of(1024) {
                        self.check_cancel()?;
                    }
                    items.push(self.strings2_row(&s[last..h.start])?);
                    last = h.end;
                }
                items.push(self.strings2_row(&s[last..])?);
                self.strings2_cell(1, items.len(), items)
            }
        }
    }

    fn strings2_regexprep(&mut self, args: &[Value]) -> Result<Value> {
        if args.len() < 3 {
            return Err(too_few());
        }
        let subject = match &args[0] {
            Value::Text(s) | Value::QuotedString(s) => RegexprepSubject::Str(s.as_str()),
            Value::Container(Array::Character(c)) => {
                RegexprepSubject::Char(prepare_char_subject(c, &self.cancel)?)
            }
            Value::Container(Array::Cell(cell)) => {
                let mut items = Vec::with_capacity(cell.len());
                for i in 0..cell.len() {
                    if i.is_multiple_of(1024) {
                        self.check_cancel()?;
                    }
                    match cell.get_linear(i)?.as_ref() {
                        Array::Character(c) => {
                            items.push(prepare_char_subject(c, &self.cancel)?);
                        }
                        _ => return Err(not_text("STRING")),
                    }
                }
                RegexprepSubject::Cell(cell.rows(), cell.cols(), items)
            }
            _ => return Err(not_text("STRING")),
        };
        let exprs = borrowed_texts("EXPRESSION", &args[1], &self.cancel)?;
        let reps = borrowed_texts("REPLACE", &args[2], &self.cancel)?;
        if reps.len() != 1 && reps.len() != exprs.len() {
            return Err(
                "Multiple replace strings and patterns given must have the same quantity.".into(),
            );
        }
        let options = regexprep_options(&args[3..])?;
        let rules = if exprs.len() == 1 {
            self.check_cancel()?;
            RuleList::One(regexprep_rule(exprs.get(0), reps.get(0), &options)?)
        } else {
            let mut list = Vec::with_capacity(exprs.len());
            for i in 0..exprs.len() {
                self.check_cancel()?;
                let rep = reps.get(if reps.len() == 1 { 0 } else { i });
                list.push(regexprep_rule(exprs.get(i), rep, &options)?);
            }
            RuleList::Many(list)
        };
        let rule_slice = rules.as_slice();
        Ok(value_of(match subject {
            RegexprepSubject::Str(s) => apply_rules_to_str(s, rule_slice, &options, self)?,
            RegexprepSubject::Char(ch) => {
                apply_rules_to_char_subject(ch, rule_slice, &options, self)?
            }
            RegexprepSubject::Cell(rows, cols, items) => {
                let mut results = Vec::with_capacity(items.len());
                for (i, item) in items.into_iter().enumerate() {
                    if i.is_multiple_of(1024) {
                        self.check_cancel()?;
                    }
                    results.push(apply_rules_to_char_subject(
                        item, rule_slice, &options, self,
                    )?);
                }
                self.strings2_cell(rows, cols, results)?
            }
        }))
    }

    /// Apply one rule to `s`; `None` when nothing was replaced.
    pub(super) fn strings2_replace(
        &self,
        s: &str,
        rule: &RegexprepRule,
        options: &RegexprepOptions,
    ) -> Result<Option<String>> {
        let compiled = rule.0.as_ref();
        if compiled.fast.can_run_on_str(s) {
            return fast_replace_str(s, compiled, options.nth, &self.cancel);
        }
        let pieces = &compiled.pieces;
        let nth = options.nth;
        let mut out = String::new();
        let mut replaced = false;
        let mut last = 0;
        let mut index = 0usize;
        let limit = 3 * MAX_CHARACTER_UNITS;
        let too_long = || format!("regexprep: result exceeds {MAX_CHARACTER_UNITS} characters");
        // Reuse capture storage for the entire input. Literal replacements
        // and $0 only need the match bounds, even for capturing patterns.
        let mut groups = compiled.matcher.locations().filter(|_| {
            pieces
                .iter()
                .any(|p| matches!(p, Piece::Group(i, _) if *i != 0))
        });
        let mut previous_end = None;
        let mut start = 0;
        for visited in 0usize.. {
            if visited.is_multiple_of(1024) {
                self.check_cancel()?;
            }
            let found = compiled.matcher.find(&mut groups, s, start, &self.cancel)?;
            let Some(whole) = found else { break };
            // Match regex::find_iter: suppress an empty match immediately
            // following another match, and resume on a UTF-8 boundary.
            if whole.is_empty() && previous_end == Some(whole.end) {
                let Some(next) = s[start..].chars().next() else {
                    break;
                };
                start += next.len_utf8();
                continue;
            }
            start = whole.end;
            previous_end = Some(start);
            if whole.is_empty() && !options.flags.empty_match {
                continue;
            }
            index += 1;
            if nth.is_some_and(|n| index < n) {
                continue;
            }
            if out.len().saturating_add(whole.start - last) > limit {
                return Err(too_long());
            }
            if !replaced {
                out.reserve(s.len());
                replaced = true;
            }
            out.push_str(&s[last..whole.start]);
            let replacement_start = out.len();
            for (i, piece) in pieces.iter().enumerate() {
                if i > 0 && i.is_multiple_of(1024) {
                    self.check_cancel()?;
                }
                let text = match piece {
                    Piece::Literal(t) => t.as_str(),
                    Piece::Group(0, _) => &s[whole.clone()],
                    Piece::Group(1, _) if compiled.matcher.is_literal() => &s[whole.clone()],
                    Piece::Group(g, _) => groups
                        .as_ref()
                        .and_then(|c| c.get(*g))
                        .map_or("", |(a, b)| &s[a..b]),
                };
                let mapped;
                let text = if let Piece::Group(_, Some(case)) = piece {
                    mapped = case.map(text);
                    mapped.as_ref()
                } else {
                    text
                };
                if out.len().saturating_add(text.len()) > limit {
                    return Err(too_long());
                }
                out.push_str(text);
            }
            if options.preserve_case
                && let Some(case) = LetterCase::of(&s[whole.clone()])
            {
                let mapped = case.map(&out[replacement_start..]).into_owned();
                if replacement_start.saturating_add(mapped.len()) > limit {
                    return Err(too_long());
                }
                out.truncate(replacement_start);
                out.push_str(&mapped);
            }
            last = whole.end;
            if nth.is_some() {
                break;
            }
        }
        if out.len().saturating_add(s.len() - last) > limit {
            return Err(too_long());
        }
        if !replaced {
            return Ok(None);
        }
        out.push_str(&s[last..]);
        Ok(Some(out))
    }

    fn strings2_str2double(&self, args: &[Value]) -> Result<Value> {
        match args.len() {
            0 => return Err(too_few()),
            1 => {}
            _ => return Err(too_many()),
        }
        let parse = |c: &CharacterRow| -> (f64, f64) {
            // A character matrix is one number in column-major order.
            // Its UTF-16 units are already stored in that order.
            String::from_utf16(c.units())
                .ok()
                .and_then(|s| parse_double(&s))
                .unwrap_or((f64::NAN, 0.))
        };
        let (rows, cols, values) = match &args[0] {
            Value::Text(s) | Value::QuotedString(s) => {
                (1, 1, vec![parse_double(s).unwrap_or((f64::NAN, 0.))])
            }
            Value::Container(Array::Character(c)) => (1, 1, vec![parse(c)]),
            Value::Container(Array::Cell(cell)) => {
                let mut values = Vec::with_capacity(cell.len());
                for i in 0..cell.len() {
                    if i.is_multiple_of(1024) {
                        self.check_cancel()?;
                    }
                    values.push(match cell.get_linear(i)?.as_ref() {
                        Array::Character(c) if c.rows() == 1 => parse(c),
                        _ => (f64::NAN, 0.),
                    });
                }
                (cell.rows(), cell.cols(), values)
            }
            _ => (1, 1, vec![(f64::NAN, 0.)]),
        };
        if values.iter().any(|v| v.1 != 0.) {
            let data = values
                .iter()
                .map(|&(re, im)| Complex64::new(re, im))
                .collect();
            return Ok(Value::Complex(ComplexMatrix::from_column_vec(
                rows,
                cols,
                data,
                &self.cancel,
            )?));
        }
        Ok(Value::Matrix(Matrix::from_column_vec(
            rows,
            cols,
            values.into_iter().map(|v| v.0).collect(),
        )?))
    }

    fn strings2_str2num(&mut self, args: &[Value], count: usize) -> Result<Vec<Value>> {
        match args.len() {
            0 => return Err(too_few()),
            1 => {}
            _ => return Err(too_many()),
        }
        if count > 2 {
            return Err("Too many output arguments.".into());
        }
        let text = match &args[0] {
            Value::Text(s) | Value::QuotedString(s) => s.replace('\0', " "),
            Value::Container(Array::Character(c)) => {
                // Each row of a character matrix is one row of the result.
                let (rows, cols) = (c.rows(), c.cols());
                let mut text = String::with_capacity(c.units().len() + rows);
                for r in 0..rows {
                    if r > 0 {
                        text.push(';');
                    }
                    let row: Vec<u16> = (0..cols).map(|k| c.units()[k * rows + r]).collect();
                    text.push_str(
                        &String::from_utf16(&row)
                            .map_err(|_| "str2num: text contains an unpaired UTF-16 surrogate")?,
                    );
                }
                text.replace('\0', " ")
            }
            _ => return Err("Requires string or character array input.".into()),
        };
        let value = if text.is_empty() {
            None
        } else {
            self.strings2_literal_matrix(&text)?
        };
        let ok = value.is_some();
        let mut outputs = vec![value.unwrap_or(Value::Matrix(Matrix::filled(0, 0, 0.)?))];
        if count == 2 {
            outputs.push(Value::Logical(LogicalMatrix::scalar(ok)));
        }
        Ok(outputs)
    }

    /// Evaluate `[text]` when it holds only numeric literals, the constants
    /// `literal` admits and arithmetic on them; anything else is None.
    fn strings2_literal_matrix(&mut self, text: &str) -> Result<Option<Value>> {
        let Ok(statements) = syntax::parse(&format!("[{text}\n]")) else {
            return Ok(None);
        };
        let [statement] = statements.as_slice() else {
            return Ok(None);
        };
        let StatementKind::Evaluate(evaluation) = &statement.kind else {
            return Ok(None);
        };
        if !evaluation.targets.is_empty()
            || evaluation.list_target.is_some()
            || evaluation.indexed_target.is_some()
            || evaluation.cell_content_target
        {
            return Ok(None);
        }
        let (mut logical, mut operators) = (true, false);
        let Some(expr) = literal(&evaluation.expr, &mut logical, &mut operators) else {
            return Ok(None);
        };
        let mut out = Execution::default();
        let Ok(value) = self.eval(&expr, None, &mut out) else {
            return Ok(None);
        };
        Ok(Some(match value {
            Value::Matrix(m) if logical && !operators && !m.is_empty() => {
                let data = m.data().iter().map(|&v| u8::from(v != 0.)).collect();
                Value::Logical(LogicalMatrix::from_column_vec(
                    m.rows(),
                    m.cols(),
                    data,
                    &self.cancel,
                )?)
            }
            value @ (Value::Matrix(_) | Value::Complex(_) | Value::Logical(_)) => value,
            _ => return Ok(None),
        }))
    }

    /// Character content with its shape (a row for text values).
    fn strings2_chars(&self, v: &Value) -> Result<Option<CharacterRow>> {
        Ok(match v {
            Value::Text(s) | Value::QuotedString(s) => {
                Some(CharacterRow::from_text(s, &self.cancel)?)
            }
            Value::Container(Array::Character(c)) => Some(c.clone()),
            _ => None,
        })
    }

    /// isspace/isletter: a per-character test; false everywhere for non-character input.
    fn strings2_classify(&self, args: &[Value], test: fn(char) -> bool) -> Result<Value> {
        match args.len() {
            0 => return Err(too_few()),
            1 => {}
            _ => return Err(too_many()),
        }
        self.strings2_property(&args[0], test, false)
    }

    /// Logical array of `test` over the characters of `v`; numeric input counts
    /// as character codes when `codes`, else gives false.
    fn strings2_property(&self, v: &Value, test: fn(char) -> bool, codes: bool) -> Result<Value> {
        let (rows, cols, data): (usize, usize, Vec<u8>) = if let Some(c) = self.strings2_chars(v)? {
            let data = c
                .units()
                .iter()
                .map(|&u| u8::from(char::from_u32(u32::from(u)).is_some_and(test)))
                .collect();
            (c.rows(), c.cols(), data)
        } else {
            let (rows, cols) = v.shape(&self.cancel)?;
            let data = match v {
                Value::Matrix(m) if codes => m
                    .data()
                    .iter()
                    .map(|&x| {
                        u8::from(
                            x >= 0.
                                && x.fract() == 0.
                                && x <= f64::from(u32::MAX)
                                && char::from_u32(x as u32).is_some_and(test),
                        )
                    })
                    .collect(),
                _ => vec![0; Matrix::checked_len(rows, cols)?],
            };
            (rows, cols, data)
        };
        Ok(Value::Logical(LogicalMatrix::from_column_vec(
            rows,
            cols,
            data,
            &self.cancel,
        )?))
    }

    fn strings2_isstrprop(&self, args: &[Value]) -> Result<Value> {
        let who = "isstrprop";
        match args.len() {
            0 | 1 => return Err(too_few()),
            2 => {}
            _ => return Err(too_many()),
        }
        let category = raw_text(&args[1]).ok_or(format!("{who}: the category must be text"))?;
        let test = property(&category.to_ascii_lowercase())
            .ok_or(format!("{category} is an invalid qualifier string."))?;
        if let Value::Container(Array::Cell(cell)) = &args[0] {
            let mut items = Vec::with_capacity(cell.len());
            for i in 0..cell.len() {
                if i.is_multiple_of(1024) {
                    self.check_cancel()?;
                }
                let element = value_of(cell.get_linear(i)?.as_ref().clone());
                if matches!(element, Value::Container(Array::Cell(_))) {
                    return Err(format!("{who}: nested cell arrays are not supported"));
                }
                items.push(
                    self.strings2_property(&element, test, true)?
                        .array(&self.cancel)?,
                );
            }
            return Ok(value_of(self.strings2_cell(
                cell.rows(),
                cell.cols(),
                items,
            )?));
        }
        self.strings2_property(&args[0], test, true)
    }

    fn strings2_strjust(&self, args: &[Value]) -> Result<Value> {
        let who = "strjust";
        match args.len() {
            0 => return Err(too_few()),
            1 | 2 => {}
            _ => return Err(too_many()),
        }
        let mode = match args.get(1) {
            None => "right".to_owned(),
            Some(v) => option_text(v).unwrap_or_default(),
        };
        if !matches!(mode.as_str(), "right" | "left" | "center") {
            return Err(
                "Second argument to strjust must be one of: left, right, center.".to_owned(),
            );
        }
        if let Value::Container(Array::Cell(cell)) = &args[0] {
            let mut items = Vec::with_capacity(cell.len());
            for i in 0..cell.len() {
                match cell.get_linear(i)?.as_ref() {
                    Array::Character(c) => items.push(self.strings2_justify(c, &mode)?.into()),
                    _ => return Err(format!("{who}: input must be a character array")),
                }
            }
            return Ok(value_of(self.strings2_cell(
                cell.rows(),
                cell.cols(),
                items,
            )?));
        }
        let Some(chars) = self.strings2_chars(&args[0])? else {
            return Err(format!("{who}: input must be a character array"));
        };
        let result = self.strings2_justify(&chars, &mode)?;
        Ok(match &args[0] {
            Value::Text(_) | Value::QuotedString(_) => Value::Text(result.to_utf8(&self.cancel)?),
            _ => Value::Container(result.into()),
        })
    }

    /// Move each row's text (spaces and NULs are padding) to `mode`.
    fn strings2_justify(&self, chars: &CharacterRow, mode: &str) -> Result<CharacterRow> {
        let (rows, cols) = (chars.rows(), chars.cols());
        let source = chars.units();
        let pad = |u: u16| u == u16::from(b' ') || u == 0;
        let mut units = vec![u16::from(b' '); source.len()];
        for r in 0..rows {
            if r.is_multiple_of(1024) {
                self.check_cancel()?;
            }
            let at = |k: usize| source[k * rows + r];
            let Some(first) = (0..cols).find(|&k| !pad(at(k))) else {
                continue;
            };
            let last = (0..cols).rev().find(|&k| !pad(at(k))).unwrap_or(first);
            let width = last - first + 1;
            let offset = match mode {
                "left" => 0,
                "right" => cols - width,
                _ => (cols - width) / 2,
            };
            for k in 0..width {
                units[(offset + k) * rows + r] = at(first + k);
            }
        }
        CharacterRow::from_column_major(rows, cols, units, &self.cancel)
    }

    fn strings2_validatestring(&self, args: &[Value]) -> Result<Value> {
        let who = "validatestring";
        if args.len() < 2 {
            return Err(too_few());
        }
        if args.len() > 5 {
            return Err(too_many());
        }
        // Non-text input fails like a string that matches nothing (as in the reference).
        let text = match self.strings2_texts("STRING", &args[0]) {
            Ok(Texts::One(s)) => Some(s),
            _ => None,
        };
        let Ok(Texts::Cell(_, _, options)) = self.strings2_texts("STRINGS", &args[1]) else {
            return Err(format!(
                "{who}: the second input must be a cell array of character rows"
            ));
        };
        // Optional funcname, varname and argument position: the variable name
        // and position shape the message.
        let mut names = Vec::new();
        let mut position = None;
        for extra in &args[2..] {
            match extra {
                Value::Matrix(m) if m.len() == 1 => position = Some(m.data()[0]),
                Value::Text(s) | Value::QuotedString(s) => names.push(s.clone()),
                _ => {
                    return Err(format!("{who}: function and variable names must be text"));
                }
            }
        }
        let varname = names.get(1).filter(|s| !s.is_empty());
        let lower = text.as_deref().map(str::to_lowercase);
        let candidates: Vec<&String> = options
            .iter()
            .filter(|o| {
                lower
                    .as_ref()
                    .is_some_and(|l| o.to_lowercase().starts_with(l))
            })
            .collect();
        if let Some(exact) = candidates.iter().find(|o| Some(o.to_lowercase()) == lower) {
            return Ok(Value::Text((*exact).clone()));
        }
        let shortest = candidates.iter().min_by_key(|o| o.chars().count());
        if let Some(best) = shortest {
            let best_lower = best.to_lowercase();
            if candidates
                .iter()
                .all(|o| o.to_lowercase().starts_with(&best_lower))
            {
                return Ok(Value::Text((*best).clone()));
            }
        }
        let subject = match (varname, position) {
            (Some(v), Some(p)) => format!("input number {p}, {v},"),
            (Some(v), None) => v.clone(),
            (None, Some(p)) => format!("input number {p}"),
            (None, None) => "input".to_owned(),
        };
        let list = options
            .iter()
            .map(|o| format!("'{o}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let reason = match (&text, candidates.is_empty()) {
            (None, _) => "The input was not a character row.".to_owned(),
            (Some(t), true) => format!("The input, '{t}', did not match any of the valid strings."),
            (Some(t), false) => format!("The input, '{t}', matched more than one valid string."),
        };
        Err(format!(
            "Expected {subject} to match one of these strings:\n\n{list}\n\n{reason}"
        ))
    }

    fn strings2_repmat(&self, args: &[Value]) -> Result<Value> {
        if args.len() < 2 {
            return Err(too_few());
        }
        let chars = self
            .strings2_chars(&args[0])?
            .expect("caller checked character input");
        let (row_copies, col_copies) = shape_arguments::shape(&args[1..], None)?;
        let (sr, sc) = (chars.rows(), chars.cols());
        let rows = sr
            .checked_mul(row_copies)
            .ok_or("repmat: result size overflows")?;
        let cols = sc
            .checked_mul(col_copies)
            .ok_or("repmat: result size overflows")?;
        let count = CharacterRow::checked_len(rows, cols)?;
        let source = chars.units();
        let mut units = Vec::with_capacity(count);
        for j in 0..cols {
            if j.is_multiple_of(1024) {
                self.check_cancel()?;
            }
            let column = &source[(j % sc) * sr..(j % sc + 1) * sr];
            for _ in 0..row_copies {
                units.extend_from_slice(column);
            }
        }
        Ok(Value::Container(
            CharacterRow::from_column_major(rows, cols, units, &self.cancel)?.into(),
        ))
    }
}
