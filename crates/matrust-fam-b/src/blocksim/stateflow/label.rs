//! Stateflow label parser (stage 5 piece `s5a`).
//!
//! Parses Stateflow state labels (`name` + `en:`/`du:`/`ex:`/`entry:`/`during:`/
//! `exit:`/`on <event>:` and combined headers like `en, du:`) and transition
//! labels (`E[C]{c}/t` and `E[C]{c}/{t}`). All MATLAB guard expressions and
//! action bodies are parsed ONCE here using the existing MATLAB parser
//! (`matrust_core_model::syntax`), and syntax errors carry the full label text
//! and exact source position (byte offset, 1-based line and column).
use super::model::MAX_LABEL_BYTES;
use crate::syntax::{self, Expr, Statement};
use std::fmt;

/// Byte range within the original label text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSpan {
    pub start: usize,
    pub end: usize,
}

/// Syntax error in a Stateflow state or transition label, carrying the label
/// and exact source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelError {
    pub label: String,
    pub byte: usize,
    /// 1-based line number in `label`.
    pub line: usize,
    /// 1-based column number (UTF-8 characters) in `label`.
    pub col: usize,
    pub message: String,
}

impl LabelError {
    pub fn at(label: &str, byte: usize, message: impl Into<String>) -> Self {
        let clamped = clamp_char_boundary(label, byte);
        let (line, col) = line_col(label, clamped);
        Self {
            label: label.to_string(),
            byte: clamped,
            line,
            col,
            message: message.into(),
        }
    }
}

impl fmt::Display for LabelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Stateflow label syntax error at line {}, col {} (byte {}) in {:?}: {}",
            self.line, self.col, self.byte, self.label, self.message
        )
    }
}

impl std::error::Error for LabelError {}

/// Trigger in an `on <trigger>:` state action header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnTrigger {
    /// Named event (including implicit `tick`), e.g. `on E:` or `on tick:`.
    Event(String),
    /// Temporal operator trigger, e.g. `on after(5, tick):` or `on every(2, sec):`.
    Temporal { operator: String, args: String },
}

/// Kind of a state action section header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateActionKind {
    Entry,
    During,
    Exit,
    On(OnTrigger),
}

/// One parsed action section inside a state label (e.g. `en, du: y = u;`).
#[derive(Clone, Debug)]
pub struct StateSection {
    /// One or more kinds when combined headers like `en, du:` are used.
    pub kinds: Vec<StateActionKind>,
    /// Raw MATLAB action text of this section.
    pub text: String,
    /// Byte span of the action body in the original state label.
    pub span: TextSpan,
    /// Pre-parsed MATLAB statements (parsed once with `syntax::parse_detailed`).
    pub stmts: Vec<Statement>,
}

/// Parsed Stateflow state label.
#[derive(Clone, Debug)]
pub struct StateLabel {
    pub name: String,
    pub name_span: TextSpan,
    pub sections: Vec<StateSection>,
}

impl StateLabel {
    /// All pre-parsed statements that execute on state entry (`en:`/`entry:`).
    pub fn entry_stmts(&self) -> impl Iterator<Item = &Statement> {
        self.sections
            .iter()
            .filter(|s| s.kinds.contains(&StateActionKind::Entry))
            .flat_map(|s| s.stmts.iter())
    }

    /// All pre-parsed statements that execute on state during (`du:`/`during:`).
    pub fn during_stmts(&self) -> impl Iterator<Item = &Statement> {
        self.sections
            .iter()
            .filter(|s| s.kinds.contains(&StateActionKind::During))
            .flat_map(|s| s.stmts.iter())
    }

    /// All pre-parsed statements that execute on state exit (`ex:`/`exit:`).
    pub fn exit_stmts(&self) -> impl Iterator<Item = &Statement> {
        self.sections
            .iter()
            .filter(|s| s.kinds.contains(&StateActionKind::Exit))
            .flat_map(|s| s.stmts.iter())
    }

    /// All pre-parsed statements matching `on <event>:` for `event_name`.
    pub fn on_event_stmts<'a>(
        &'a self,
        event_name: &'a str,
    ) -> impl Iterator<Item = &'a Statement> + 'a {
        self.sections
            .iter()
            .filter(move |s| {
                s.kinds.iter().any(
                    |k| matches!(k, StateActionKind::On(OnTrigger::Event(e)) if e == event_name),
                )
            })
            .flat_map(|s| s.stmts.iter())
    }
}

/// Parsed Stateflow transition label (`E[C]{c}/t`).
#[derive(Clone, Debug, Default)]
pub struct TransitionLabel {
    /// Event triggers (`E1 | E2`), empty when unguarded by an event.
    pub events: Vec<String>,
    /// Optional condition `[C]` (raw text, span, and pre-parsed MATLAB `Expr`).
    pub condition_text: Option<String>,
    pub condition_span: Option<TextSpan>,
    pub condition: Option<Expr>,
    /// Optional condition action `{c}` (raw text, span, and pre-parsed statements).
    pub condition_action_text: Option<String>,
    pub condition_action_span: Option<TextSpan>,
    pub condition_action: Vec<Statement>,
    /// Optional transition action `/t` or `/{t}` (raw text, span, pre-parsed statements).
    pub transition_action_text: Option<String>,
    pub transition_action_span: Option<TextSpan>,
    pub transition_action: Vec<Statement>,
}

// ------------------------------------------------------------ position utils

fn clamp_char_boundary(s: &str, mut byte: usize) -> usize {
    byte = byte.min(s.len());
    while byte > 0 && !s.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

fn line_col(s: &str, byte: usize) -> (usize, usize) {
    let prefix = &s[..byte.min(s.len())];
    let mut line = 1usize;
    let mut col = 1usize;
    for ch in prefix.chars() {
        if ch == '\n' {
            line += 1;
            col = 1;
        } else if ch != '\r' {
            col += 1;
        }
    }
    (line, col)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_valid_sf_ident(s: &str) -> bool {
    syntax::valid_name(s) && !syntax::keyword(s)
}

/// True when a `'` immediately after `prev_byte` is a MATLAB transpose rather
/// than the start of a character literal.
fn prev_is_transpose_lhs(prev_byte: Option<u8>) -> bool {
    matches!(
        prev_byte,
        Some(b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b')' | b']' | b'}' | b'.' | b'\'')
    )
}

/// Advances past a MATLAB string literal (`'...'` or `"..."`), returning the
/// byte offset immediately after the closing quote, or `Err` if unclosed.
fn skip_string(src: &str, quote_pos: usize) -> Result<usize, usize> {
    let bytes = src.as_bytes();
    let quote = bytes[quote_pos];
    let mut i = quote_pos + 1;
    while i < bytes.len() {
        if bytes[i] == b'\n' || bytes[i] == b'\r' {
            return Err(quote_pos);
        }
        if bytes[i] == quote {
            if i + 1 < bytes.len() && bytes[i + 1] == quote {
                i += 2;
                continue;
            }
            return Ok(i + 1);
        }
        i += 1;
    }
    Err(quote_pos)
}

/// Scans a balanced delimiter group starting at `open_pos` (`[`..`]` or
/// `{`..`}`), respecting nested `()` / `[]` / `{}`, MATLAB strings, and `%`
/// comments. Returns the byte offset of the matching closing delimiter.
fn scan_balanced(src: &str, open_pos: usize, open: u8, close: u8) -> Result<usize, LabelError> {
    let bytes = src.as_bytes();
    let mut stack: Vec<(u8, usize)> = vec![(close, open_pos)];
    let mut i = open_pos + 1;
    let mut prev: Option<u8> = Some(open);
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'%' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                prev = Some(b'\n');
                continue;
            }
            b'"' => {
                i = skip_string(src, i)
                    .map_err(|p| LabelError::at(src, p, "unterminated double-quoted string"))?;
                prev = Some(b'"');
                continue;
            }
            b'\'' if !prev_is_transpose_lhs(prev) => {
                i = skip_string(src, i)
                    .map_err(|p| LabelError::at(src, p, "unterminated character literal"))?;
                prev = Some(b'\'');
                continue;
            }
            b'(' => stack.push((b')', i)),
            b'[' => stack.push((b']', i)),
            b'{' => stack.push((b'}', i)),
            b')' | b']' | b'}' => match stack.pop() {
                Some((expected, _)) if expected == b => {
                    if stack.is_empty() {
                        return Ok(i);
                    }
                }
                Some((expected, _)) => {
                    return Err(LabelError::at(
                        src,
                        i,
                        format!(
                            "mismatched '{}': expected '{}'",
                            b as char, expected as char
                        ),
                    ));
                }
                None => unreachable!("stack is non-empty in loop"),
            },
            _ => {}
        }
        prev = Some(b);
        i += 1;
    }
    let (expected, start) = stack.last().copied().unwrap_or((close, open_pos));
    Err(LabelError::at(
        src,
        start,
        format!(
            "unclosed '{}': missing matching '{}'",
            bytes[start] as char, expected as char
        ),
    ))
}

/// Parses MATLAB statements for an action fragment at `base_byte` inside `label`.
fn parse_action_stmts(
    label: &str,
    body: &str,
    base_byte: usize,
) -> Result<Vec<Statement>, LabelError> {
    if is_blank_or_comments(body) {
        return Ok(Vec::new());
    }
    syntax::parse_detailed(body)
        .map_err(|diag| LabelError::at(label, base_byte + diag.byte, diag.message))
}

fn is_blank_or_comments(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('%') {
            return false;
        }
    }
    true
}

// --------------------------------------------------------------- state label

/// Parses a Stateflow state label:
/// `StateName` followed optionally by `/` and any number of action sections
/// (`en:`/`entry:`, `du:`/`during:`, `ex:`/`exit:`, `on <event>:`, or combined
/// headers like `en, du:`).
pub fn parse_state_label(label: &str) -> Result<StateLabel, LabelError> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(LabelError::at(
            label,
            0,
            format!("state label exceeds {MAX_LABEL_BYTES} bytes"),
        ));
    }

    // Iterate over lines with exact byte offsets in `label`.
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    for raw in label.split('\n') {
        let raw_no_cr = raw.strip_suffix('\r').unwrap_or(raw);
        lines.push((pos, pos + raw_no_cr.len()));
        pos += raw.len() + 1;
    }

    // 1. Find the first non-blank, non-comment line for the state name.
    struct NameLine {
        name: String,
        span: TextSpan,
        inline_rest: Option<(usize, usize)>,
    }
    let mut line_idx = 0usize;
    let mut name_info: Option<NameLine> = None;
    while line_idx < lines.len() {
        let (ls, le) = lines[line_idx];
        let line = &label[ls..le];
        let trimmed_start = ls + (line.len() - line.trim_start().len());
        let trimmed = &label[trimmed_start..le];
        if trimmed.is_empty() || trimmed.starts_with('%') {
            line_idx += 1;
            continue;
        }
        // Strip trailing comment on the name line (outside strings; state names
        // have no strings).
        let code_end = trimmed.find('%').map_or(le, |off| trimmed_start + off);
        let code = label[trimmed_start..code_end].trim_end();
        // Optional `/` separator after state name (e.g. `StateA /` or `StateA / en: x=1;`).
        let (name_slice, after_slash) = match code.find('/') {
            Some(slash_off) => {
                let before = code[..slash_off].trim_end();
                let after_start = trimmed_start + slash_off + 1;
                let rest = label[after_start..code_end].trim();
                let rest_span = if rest.is_empty() {
                    None
                } else {
                    let rs = after_start
                        + (label[after_start..code_end].len()
                            - label[after_start..code_end].trim_start().len());
                    Some((rs, code_end))
                };
                (before, rest_span)
            }
            None => (code, None),
        };
        if name_slice.is_empty() {
            return Err(LabelError::at(
                label,
                trimmed_start,
                "missing state name before '/'",
            ));
        }
        if !is_valid_sf_ident(name_slice) {
            return Err(LabelError::at(
                label,
                trimmed_start,
                format!("invalid state name '{name_slice}'"),
            ));
        }
        let name_span = TextSpan {
            start: trimmed_start,
            end: trimmed_start + name_slice.len(),
        };
        name_info = Some(NameLine {
            name: name_slice.to_string(),
            span: name_span,
            inline_rest: after_slash,
        });
        line_idx += 1;
        break;
    }

    let Some(NameLine {
        name,
        span: name_span,
        inline_rest,
    }) = name_info
    else {
        return Err(LabelError::at(label, 0, "state label is empty"));
    };

    // Build a stream of body line slices `(start, end)` to scan for headers.
    let mut body_lines: Vec<(usize, usize)> = Vec::new();
    if let Some(span) = inline_rest {
        body_lines.push(span);
    }
    body_lines.extend_from_slice(&lines[line_idx..]);

    // 2. Partition body lines into sections by recognizing section headers.
    struct RawSection {
        kinds: Vec<StateActionKind>,
        body_start: usize,
        body_end: usize,
        chunks: Vec<(usize, usize)>,
    }

    let mut raw_sections: Vec<RawSection> = Vec::new();

    for (ls, le) in body_lines {
        let line = &label[ls..le];
        let ws = line.len() - line.trim_start().len();
        let trimmed_start = ls + ws;
        let trimmed = &label[trimmed_start..le];
        if trimmed.is_empty() || trimmed.starts_with('%') {
            if let Some(sec) = raw_sections.last_mut() {
                sec.chunks.push((ls, le));
                sec.body_end = le;
            }
            continue;
        }
        match try_parse_section_header(label, trimmed_start, le)? {
            Some((kinds, after_colon)) => {
                let mut chunks = Vec::new();
                let rem = &label[after_colon..le];
                let body_start = if rem.trim().is_empty() {
                    after_colon
                } else {
                    let lead = rem.len() - rem.trim_start().len();
                    let s = after_colon + lead;
                    chunks.push((s, le));
                    s
                };
                raw_sections.push(RawSection {
                    kinds,
                    body_start,
                    body_end: le,
                    chunks,
                });
            }
            None => {
                let Some(sec) = raw_sections.last_mut() else {
                    return Err(LabelError::at(
                        label,
                        trimmed_start,
                        "expected a state action header ('en:', 'du:', 'ex:', or 'on <event>:')",
                    ));
                };
                if sec.chunks.is_empty() {
                    sec.body_start = ls;
                }
                sec.chunks.push((ls, le));
                sec.body_end = le;
            }
        }
    }

    // 3. Parse each section's MATLAB action statements ONCE.
    let mut sections = Vec::with_capacity(raw_sections.len());
    for sec in raw_sections {
        // Reconstruct contiguous slice from original label so byte offsets map 1:1.
        let (text, span) = if sec.chunks.is_empty() {
            (
                String::new(),
                TextSpan {
                    start: sec.body_start,
                    end: sec.body_start,
                },
            )
        } else {
            let start = sec.chunks.first().unwrap().0;
            let end = sec.chunks.last().unwrap().1;
            (label[start..end].to_string(), TextSpan { start, end })
        };
        let stmts = parse_action_stmts(label, &text, span.start)?;
        sections.push(StateSection {
            kinds: sec.kinds,
            text,
            span,
            stmts,
        });
    }

    Ok(StateLabel {
        name,
        name_span,
        sections,
    })
}

/// Attempts to parse a state action section header at the start of a trimmed
/// line (`en:`, `entry:`, `du:`, `during:`, `ex:`, `exit:`, `on <trigger>:`,
/// or comma-separated combinations like `en, du:`).
///
/// Returns `Ok(Some((kinds, byte_after_colon)))` if a header is present,
/// `Ok(None)` if the line is an ordinary MATLAB statement, or `Err` if it
/// looks like a malformed header (e.g. `foo:` or `on 123:`).
fn try_parse_section_header(
    label: &str,
    start: usize,
    end: usize,
) -> Result<Option<(Vec<StateActionKind>, usize)>, LabelError> {
    let line = &label[start..end];
    // Find the first top-level `:` outside parentheses/brackets/quotes/comments.
    let Some(colon_rel) = find_header_colon(line) else {
        return Ok(None);
    };
    let head = line[..colon_rel].trim();
    if head.is_empty() {
        return Ok(None);
    }
    // If the prefix before `:` contains assignment or statement operators
    // (`=`, `;`, `+`, `-`, `*`, `/`, `<`, `>`, `&`, `|`), it's a MATLAB
    // statement containing a colon (e.g. `x = 1:10;` or `for k = 1:3`), not a
    // state section header.
    if head.bytes().any(|b| {
        matches!(
            b,
            b'=' | b';'
                | b'+'
                | b'-'
                | b'*'
                | b'/'
                | b'<'
                | b'>'
                | b'&'
                | b'|'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'\''
                | b'"'
        )
    }) {
        return Ok(None);
    }

    // Split `head` on top-level commas (not inside `(...)` such as `on after(5, tick)`).
    let parts = split_top_level_commas(head);
    let mut kinds = Vec::with_capacity(parts.len());
    for (part_off, part) in parts {
        let part_trimmed = part.trim();
        let part_byte = start + part_off + (part.len() - part.trim_start().len());
        if part_trimmed.is_empty() {
            return Err(LabelError::at(
                label,
                part_byte,
                "empty item in state action header",
            ));
        }
        match part_trimmed {
            "en" | "entry" => kinds.push(StateActionKind::Entry),
            "du" | "during" => kinds.push(StateActionKind::During),
            "ex" | "exit" => kinds.push(StateActionKind::Exit),
            _ if part_trimmed == "on"
                || part_trimmed.starts_with("on ")
                || part_trimmed.starts_with("on\t") =>
            {
                let trig_raw = part_trimmed[2..].trim();
                let trig_byte = part_byte + 2;
                if trig_raw.is_empty() {
                    return Err(LabelError::at(
                        label,
                        trig_byte,
                        "expected an event name or temporal trigger after 'on'",
                    ));
                }
                let trigger = parse_on_trigger(label, trig_raw, trig_byte)?;
                kinds.push(StateActionKind::On(trigger));
            }
            other => {
                // Single-word `<ident>:` at line start is invalid MATLAB too,
                // so report a crisp Stateflow header error.
                return Err(LabelError::at(
                    label,
                    part_byte,
                    format!(
                        "unknown state action header '{other}': use 'en'/'entry', 'du'/'during', 'ex'/'exit', or 'on <event>'"
                    ),
                ));
            }
        }
    }
    Ok(Some((kinds, start + colon_rel + 1)))
}

fn find_header_colon(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut paren = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => return None,
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b':' if paren == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut paren = 0usize;
    let mut start = 0usize;
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b',' if paren == 0 => {
                out.push((start, &s[start..i]));
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push((start, &s[start..]));
    out
}

fn parse_on_trigger(label: &str, text: &str, base_byte: usize) -> Result<OnTrigger, LabelError> {
    if let Some(open) = text.find('(') {
        let op = text[..open].trim();
        let rest = text[open + 1..].trim_end();
        let Some(args) = rest.strip_suffix(')') else {
            return Err(LabelError::at(
                label,
                base_byte + open,
                format!("unclosed '(' in 'on {text}:'"),
            ));
        };
        if !matches!(op, "after" | "before" | "at" | "every") {
            return Err(LabelError::at(
                label,
                base_byte,
                format!(
                    "unknown temporal operator '{op}' in 'on' header: use 'after', 'before', 'at', or 'every'"
                ),
            ));
        }
        if args.trim().is_empty() {
            return Err(LabelError::at(
                label,
                base_byte + open + 1,
                format!("empty arguments in 'on {op}(...):'"),
            ));
        }
        Ok(OnTrigger::Temporal {
            operator: op.to_string(),
            args: args.trim().to_string(),
        })
    } else if is_valid_sf_ident(text) {
        Ok(OnTrigger::Event(text.to_string()))
    } else {
        Err(LabelError::at(
            label,
            base_byte,
            format!("invalid event name '{text}' in 'on' header"),
        ))
    }
}

// ---------------------------------------------------------- transition label

/// Parses a Stateflow transition label of the form `E[C]{c}/t` (or `E[C]{c}/{t}`).
/// Every component is optional; condition `[C]` is parsed once via
/// `syntax::parse_expression`, and `{c}` / `/t` are parsed once via
/// `syntax::parse_detailed`.
pub fn parse_transition_label(label: &str) -> Result<TransitionLabel, LabelError> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(LabelError::at(
            label,
            0,
            format!("transition label exceeds {MAX_LABEL_BYTES} bytes"),
        ));
    }

    let mut out = TransitionLabel::default();
    let bytes = label.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;

    let skip_ws_and_comments = |idx: &mut usize| {
        while *idx < n {
            let b = bytes[*idx];
            if b.is_ascii_whitespace() {
                *idx += 1;
            } else if b == b'%' || label[*idx..].starts_with("...") {
                while *idx < n && bytes[*idx] != b'\n' {
                    *idx += 1;
                }
            } else {
                break;
            }
        }
    };

    skip_ws_and_comments(&mut i);
    if i >= n {
        return Ok(out);
    }

    // 1. Optional event list: `E` or `E1 | E2` before `[`, `{`, `/`.
    if !matches!(bytes[i], b'[' | b'{' | b'/') {
        loop {
            if !is_ident_start(bytes[i]) {
                return Err(LabelError::at(
                    label,
                    i,
                    format!(
                        "unexpected '{}' in transition label: expected an event name, '[condition]', '{{action}}', or '/action'",
                        label[i..].chars().next().unwrap_or('?')
                    ),
                ));
            }
            let start = i;
            i += 1;
            while i < n && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let ev = &label[start..i];
            if !is_valid_sf_ident(ev) {
                return Err(LabelError::at(
                    label,
                    start,
                    format!("'{ev}' is not a valid event name"),
                ));
            }
            skip_ws_and_comments(&mut i);
            if i < n
                && bytes[i] == b'('
                && matches!(ev, "after" | "before" | "at" | "every")
                && out.events.is_empty()
            {
                let close = scan_balanced(label, i, b'(', b')')?;
                let text = &label[start..=close];
                out.condition = Some(
                    syntax::parse_expression(text)
                        .map_err(|msg| LabelError::at(label, start, msg))?,
                );
                out.condition_text = Some(text.to_string());
                out.condition_span = Some(TextSpan {
                    start,
                    end: close + 1,
                });
                i = close + 1;
                break;
            }
            out.events.push(ev.to_string());
            skip_ws_and_comments(&mut i);
            if i < n && bytes[i] == b'|' {
                i += 1;
                skip_ws_and_comments(&mut i);
                if i >= n || matches!(bytes[i], b'[' | b'{' | b'/') {
                    return Err(LabelError::at(label, i, "expected an event name after '|'"));
                }
                continue;
            }
            break;
        }
    }

    skip_ws_and_comments(&mut i);

    // 2. Optional condition `[C]`.
    if i < n && bytes[i] == b'[' {
        let open = i;
        let close = scan_balanced(label, open, b'[', b']')?;
        let inner_raw = &label[open + 1..close];
        let lead = inner_raw.len() - inner_raw.trim_start().len();
        let inner_start = open + 1 + lead;
        let inner = inner_raw.trim();
        if inner.is_empty() {
            return Err(LabelError::at(label, open, "empty condition '[]'"));
        }
        let expr = syntax::parse_expression(inner).map_err(|msg| {
            // Try parse_detailed for a finer byte offset when available.
            let offset = match syntax::parse_detailed(inner) {
                Err(diag) => inner_start + diag.byte,
                Ok(_) => inner_start,
            };
            LabelError::at(label, offset, msg)
        })?;
        out.condition_text = Some(inner.to_string());
        out.condition_span = Some(TextSpan {
            start: inner_start,
            end: inner_start + inner.len(),
        });
        out.condition = Some(if let Some(trigger) = out.condition.take() {
            Expr::Binary(syntax::Token::ShortAnd, Box::new(trigger), Box::new(expr))
        } else {
            expr
        });
        i = close + 1;
        skip_ws_and_comments(&mut i);
    }

    // 3. Optional condition action `{c}`.
    if i < n && bytes[i] == b'{' {
        let open = i;
        let close = scan_balanced(label, open, b'{', b'}')?;
        let inner_raw = &label[open + 1..close];
        let lead = inner_raw.len() - inner_raw.trim_start().len();
        let inner_start = open + 1 + lead;
        let inner = inner_raw.trim();
        let stmts = parse_action_stmts(label, inner, inner_start)?;
        out.condition_action_text = Some(inner.to_string());
        out.condition_action_span = Some(TextSpan {
            start: inner_start,
            end: inner_start + inner.len(),
        });
        out.condition_action = stmts;
        i = close + 1;
        skip_ws_and_comments(&mut i);
    }

    // 4. Optional transition action `/t` or `/{t}`.
    if i < n && bytes[i] == b'/' {
        let slash = i;
        i += 1;
        skip_ws_and_comments(&mut i);
        if i >= n {
            return Err(LabelError::at(
                label,
                slash,
                "expected transition action after '/'",
            ));
        }
        let (body_start, body_end) = if bytes[i] == b'{' {
            let open = i;
            let close = scan_balanced(label, open, b'{', b'}')?;
            let mut after = close + 1;
            skip_ws_and_comments(&mut after);
            if after < n {
                return Err(LabelError::at(
                    label,
                    after,
                    "unexpected trailing text after '/{...}' transition action",
                ));
            }
            let inner_raw = &label[open + 1..close];
            let lead = inner_raw.len() - inner_raw.trim_start().len();
            let trimmed = inner_raw.trim();
            (open + 1 + lead, open + 1 + lead + trimmed.len())
        } else {
            let raw = label[i..].trim_end();
            (i, i + raw.len())
        };
        let body = &label[body_start..body_end];
        if is_blank_or_comments(body) {
            return Err(LabelError::at(
                label,
                slash,
                "expected transition action after '/'",
            ));
        }
        let stmts = parse_action_stmts(label, body, body_start)?;
        out.transition_action_text = Some(body.to_string());
        out.transition_action_span = Some(TextSpan {
            start: body_start,
            end: body_end,
        });
        out.transition_action = stmts;
        return Ok(out);
    }

    // Anything left over is out-of-order or invalid syntax.
    if i < n {
        let msg = match bytes[i] {
            b'[' if out.condition.is_some() => "duplicate '[condition]' in transition label",
            b'[' => "'[condition]' must appear before '{condition_action}'",
            b'{' => "duplicate '{condition_action}' in transition label",
            _ => "unexpected trailing text in transition label",
        };
        return Err(LabelError::at(label, i, msg));
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_label_sections_short_long_combined_and_on_event() {
        let text = "Green\nen: light = 1;\ndu: elapsed = elapsed + 1;\nex:\n  cycles = cycles + 1;\non tick: seen = 1;\nen, du: active = 1;";
        let parsed = parse_state_label(text).unwrap();
        assert_eq!(parsed.name, "Green");
        assert_eq!(parsed.sections.len(), 5);
        assert_eq!(parsed.entry_stmts().count(), 2);
        assert_eq!(parsed.during_stmts().count(), 2);
        assert_eq!(parsed.exit_stmts().count(), 1);
        assert_eq!(parsed.on_event_stmts("tick").count(), 1);

        let long = parse_state_label(
            "Heating /\nentry: u = 1;\nduring:\n  for k = 1:3\n    s = s + k;\n  end\nexit: u = 0;",
        )
        .unwrap();
        assert_eq!(long.name, "Heating");
        assert_eq!(long.entry_stmts().count(), 1);
        assert_eq!(long.during_stmts().count(), 1);
        assert_eq!(long.exit_stmts().count(), 1);
    }

    #[test]
    fn transition_label_full_and_partial_forms() {
        let full = parse_transition_label("E1 | E2 [p <= 0 && v < 0] {p = 0; v = -e*v;} / y = p;")
            .unwrap();
        assert_eq!(full.events, vec!["E1", "E2"]);
        assert_eq!(full.condition_text.as_deref(), Some("p <= 0 && v < 0"));
        assert!(full.condition.is_some());
        assert_eq!(full.condition_action.len(), 2);
        assert_eq!(full.transition_action.len(), 1);

        let braced_t = parse_transition_label("[isequal(x, [1 2])]/{y = x(1) + x(2);}").unwrap();
        assert!(braced_t.events.is_empty());
        assert!(braced_t.condition.is_some());
        assert!(braced_t.condition_action.is_empty());
        assert_eq!(braced_t.transition_action.len(), 1);

        let empty = parse_transition_label("  % comment only\n").unwrap();
        assert!(empty.events.is_empty() && empty.condition.is_none());
    }

    #[test]
    fn label_syntax_errors_report_label_and_position() {
        let e1 = parse_transition_label("[x > 0").unwrap_err();
        assert_eq!(e1.label, "[x > 0");
        assert_eq!(e1.byte, 0);
        assert_eq!((e1.line, e1.col), (1, 1));

        let e2 = parse_transition_label("{a = 1;} [x > 0]").unwrap_err();
        assert_eq!(e2.byte, 9);
        assert!(e2.to_string().contains("[condition]"));

        let e3 = parse_state_label("S\nen: x = 1 + ;").unwrap_err();
        assert_eq!(e3.line, 2);
        assert!(e3.label.contains("x = 1 + ;"));

        let e4 = parse_state_label("S\nfoo: x = 1;").unwrap_err();
        assert_eq!(e4.line, 2);
        assert_eq!(e4.col, 1);
        assert!(e4.message.contains("foo"));
    }
}
