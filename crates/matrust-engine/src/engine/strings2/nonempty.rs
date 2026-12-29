//! A lazy repetition or an earlier empty alternative can hide a consuming
//! match at the same position. Filtering the iterator's empty hits is too late.
//! Edit only operator spans and keep all captures, including branch markers.
use regex_syntax::ast::{
    Ast, RepetitionKind as Kind, RepetitionRange as Count, parse::ParserBuilder,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Width {
    Zero,
    Positive,
    Both,
}

fn width(ast: &Ast) -> Width {
    use Width::*;
    match ast {
        Ast::Empty(_) | Ast::Flags(_) | Ast::Assertion(_) => Zero,
        Ast::Group(g) => width(&g.ast),
        Ast::Repetition(r) => {
            match r.op.kind {
                Kind::Range(Count::Exactly(0) | Count::Bounded(0, 0)) => Zero,
                Kind::ZeroOrOne
                | Kind::ZeroOrMore
                | Kind::Range(Count::AtLeast(0) | Count::Bounded(0, _)) => {
                    if width(&r.ast) == Zero { Zero } else { Both }
                }
                _ => width(&r.ast),
            }
        }
        Ast::Concat(c) => {
            let mut result = Zero;
            for part in &c.asts {
                match width(part) {
                    Positive => return Positive,
                    Both => result = Both,
                    Zero => {}
                }
            }
            result
        }
        Ast::Alternation(a) => {
            let mut branches = a.asts.iter().map(width);
            let first = branches.next().unwrap_or(Zero);
            if branches.all(|w| w == first) {
                first
            } else {
                Both
            }
        }
        _ => Positive,
    }
}

// Walk edits in source order, stopping as soon as the output exceeds
// the expression budget. Never clone or renumber a subtree.
struct Rewrite<'a> {
    source: &'a str,
    last: usize,
    result: String,
}

impl Rewrite<'_> {
    fn replace(&mut self, start: usize, end: usize, text: &str) -> Option<()> {
        let prefix = self.source.get(self.last..start)?;
        if self.result.len() + prefix.len() + text.len() > super::MAX_PATTERN {
            return None;
        }
        self.result.push_str(prefix);
        self.result.push_str(text);
        self.last = end;
        Some(())
    }
}

/// Called only on expressions admitting both empty and consuming matches.
/// Decline cases that would require duplicating captures or reordering paths.
fn require_text(ast: &Ast, edits: &mut Rewrite<'_>) -> Option<()> {
    match ast {
        Ast::Group(g) => require_text(&g.ast, edits)?,
        Ast::Alternation(a) => {
            for branch in &a.asts {
                match width(branch) {
                    Width::Positive => {}
                    Width::Both => require_text(branch, edits)?,
                    Width::Zero => {
                        // Disable this path without removing its capture slots.
                        let at = branch.span().start.offset;
                        edits.replace(at, at, "[a&&b]")?;
                    }
                }
            }
        }
        Ast::Concat(c) => {
            let mut candidates = c.asts.iter().filter(|part| width(part) == Width::Both);
            let part = candidates.next()?;
            if candidates.next().is_some() {
                return None;
            }
            require_text(part, edits)?;
        }
        Ast::Repetition(r) => {
            if width(&r.ast) == Width::Both {
                // Requiring text from every iteration would also exclude
                // legitimate empty iterations in a repeated nullable body.
                if !matches!(
                    r.op.kind,
                    Kind::ZeroOrOne | Kind::Range(Count::Exactly(1) | Count::Bounded(0..=1, 1))
                ) {
                    return None;
                }
                require_text(&r.ast, edits)?;
            }
            let mut operator = match r.op.kind {
                Kind::ZeroOrOne => "{1}".into(),
                Kind::ZeroOrMore | Kind::Range(Count::AtLeast(0)) => "+".into(),
                Kind::Range(Count::Bounded(0, upper)) => format!("{{1,{upper}}}"),
                Kind::Range(Count::Exactly(1) | Count::Bounded(1, 1)) => return Some(()),
                _ => return None,
            };
            if !r.greedy {
                operator.push('?');
            }
            edits.replace(r.op.span.start.offset, r.op.span.end.offset, &operator)?;
        }
        _ => return None,
    }
    Some(())
}

pub(super) fn rewrite(source: &str) -> Option<String> {
    if source.len() > super::MAX_PATTERN {
        return None;
    }
    // Skip parsing ordinary translated expressions. Leading flag groups
    // like (?s:...) have a question mark immediately after the opening '('.
    if !source.contains(['|', '*', '{'])
        && !source
            .as_bytes()
            .windows(2)
            .any(|w| w[1] == b'?' && w[0] != b'(')
        && !source.contains(r"\(?")
    {
        return None;
    }
    let ast = ParserBuilder::new()
        .nest_limit(64)
        .build()
        .parse(source)
        .ok()?;
    if width(&ast) != Width::Both {
        return None;
    }
    let mut edits = Rewrite {
        source,
        last: 0,
        result: String::with_capacity(source.len()),
    };
    require_text(&ast, &mut edits)?;
    edits.replace(source.len(), source.len(), "")?;
    Some(edits.result)
}

#[cfg(test)]
mod tests {
    use super::rewrite;
    use regex::Regex;

    #[test]
    fn lazy_quantifiers_take_the_shortest_nonempty_path() {
        for source in ["a*?", "a??", "a{0,3}?", "a{0,}?", "(?i:(a*?))", "(?:a*?)??"] {
            let re = Regex::new(&rewrite(source).unwrap()).unwrap();
            let hits: Vec<_> = re.find_iter("aaXa").map(|m| m.range()).collect();
            assert_eq!(hits, [0..1, 1..2, 3..4], "{source}");
        }
    }

    #[test]
    fn empty_branches_keep_markers_and_group_numbers() {
        let source = "(?s:()()|()(?P<first>a*?)|()(aa))";
        let re = Regex::new(&rewrite(source).unwrap()).unwrap();
        let caps = re.captures("xaa").unwrap();
        assert_eq!(caps.len(), 7);
        assert_eq!(&caps[0], "a");
        assert!(caps.get(1).is_none() && caps.get(2).is_none());
        assert_eq!(caps.get(3).unwrap().range(), 1..1);
        assert_eq!(&caps["first"], "a");
        assert!(caps.get(5).is_none() && caps.get(6).is_none());
        for source in ["|a", "a|", "(?:|a)", "(?:^|a)", "(?x: | a )"] {
            let re = Regex::new(&rewrite(source).unwrap()).unwrap();
            assert_eq!(re.find("xaa").unwrap().range(), 1..2, "{source}");
        }
    }

    #[test]
    fn preserves_unicode_scoped_flags_and_comments() {
        let source = "(?ix: () (É{0,2}? # no | operator here\n) $)";
        let re = Regex::new(&rewrite(source).unwrap()).unwrap();
        let caps = re.captures("xéÉ").unwrap();
        assert_eq!(caps.get(1).unwrap().range(), 1..1);
        assert_eq!(&caps[2], "éÉ");
        assert!(re.find("xyz").is_none());
        assert!(rewrite(&"|".repeat(12_000)).is_none());
        let too_many = format!("{}a", "|".repeat(12_000));
        assert!(rewrite(&too_many).is_none());
    }

    #[test]
    fn avoids_rewriting_required_text_or_ambiguous_products() {
        for source in [
            "",
            "^$",
            "a{0}",
            "(a*?)b",
            "x|a+",
            "(a*?)(b*)",
            "(a?)*",
            "(",
        ] {
            assert!(rewrite(source).is_none(), "{source}");
        }
        assert!(rewrite(&"a".repeat(super::super::MAX_PATTERN + 1)).is_none());
    }
}
