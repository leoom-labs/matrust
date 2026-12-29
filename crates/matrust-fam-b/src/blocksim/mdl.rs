//! Plain-text Simulink `.mdl` model file importer for [`crate::blocksim::Diagram`].
//!
//! Implements a bounded, cancellable lexer and recursive-descent parser for
//! legacy Simulink `.mdl` files following `docs/ref/blocksim-s4-slx-format.md` (§3)
//! and public Simulink model file format documentation:
//! - `# ...` line comments, double-quoted strings with C escapes and adjacent
//!   string concatenation, `[...]` bracketed vectors/matrices, bare tokens,
//!   and nested `<Tag> { ... }` containers.
//! - Top-level `Model` configuration & lifecycle callbacks plus nested
//!   `Simulink.ConfigSet` (`Simulink.SolverCC` / `DataIOCC` / `DiagnosticsCC`,
//!   with `SolverName` -> `Solver` fallback).
//! - `BlockDefaults` -> `BlockParameterDefaults` -> `Block` cascade.
//! - Recursive `System` decoding for primitives, `Reference` blocks, masked
//!   library blocks, and user `SubSystem`s (including masks, `Port` signal
//!   metadata, and `Line`/`Branch` wiring with `state`/`enable`/`trigger`/`ifaction`).
use super::{
    blocks::p1,
    diagram::{BlockRec, Diagram, Handles, MAX_BLOCKS, MAX_LINES, PortKind, PortRef, Result},
    file::MAX_FILE_BYTES,
    library::{self, PortCounts},
    registry::valid_model_name,
    slx::common::{
        self, DecodedBudget, LayeredProps, MAX_DECODED_MODEL_BYTES, OwnedTierMap,
        SystemPortNumbers, TierMap,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Upper bound on nested `{ ... }` container depth (and nested `[...]`).
pub const MAX_DEPTH: usize = 64;
/// Upper bound on lexed tokens per `.mdl` file.
pub const MAX_TOKENS: usize = 2_000_000;
/// Upper bound on a single parsed string or bracketed literal (1 MiB).
const MAX_STRING_BYTES: usize = 1 << 20;
/// Check cancellation every 1024 tokens.
const CANCEL_STRIDE: usize = 1024;

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("MDL: cancelled".into())
    } else {
        Ok(())
    }
}

fn mdl_err(err: String) -> String {
    if err.starts_with("MDL:") || err.starts_with("MDL ") {
        err
    } else {
        format!("MDL: {err}")
    }
}

// ------------------------------------------------------------------ lexer

#[derive(Debug, PartialEq)]
enum TokenKind {
    LBrace,
    RBrace,
    Quoted(String),
    Bracketed(String),
    Bare(String),
    Eof,
}

#[derive(Debug)]
struct Token {
    kind: TokenKind,
    line: usize,
}

struct Lexer<'a> {
    bytes: &'a [u8],
    src: &'a str,
    pos: usize,
    line: usize,
    tokens: usize,
    cancel: &'a AtomicBool,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str, cancel: &'a AtomicBool) -> Self {
        let pos = if src.starts_with('\u{feff}') { 3 } else { 0 };
        Self {
            bytes: src.as_bytes(),
            src,
            pos,
            line: 1,
            tokens: 0,
            cancel,
        }
    }

    fn is_bare_byte(b: u8) -> bool {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'+' | b'$')
    }

    fn skip_ws_and_comments(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\r' => self.pos += 1,
                b'\n' => {
                    self.pos += 1;
                    self.line += 1;
                }
                b'#' => {
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn bump_token(&mut self) -> Result<()> {
        self.tokens += 1;
        if self.tokens.is_multiple_of(CANCEL_STRIDE) {
            check_cancel(self.cancel)?;
        }
        if self.tokens > MAX_TOKENS {
            return Err(format!("MDL: token count exceeds limit of {MAX_TOKENS}"));
        }
        Ok(())
    }

    fn read_quoted(&mut self, start_line: usize) -> Result<String> {
        // Consume opening '"'.
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos >= self.bytes.len() {
                    return Err(format!(
                        "MDL: line {start_line}: unterminated escape in string literal"
                    ));
                }
                let esc = self.src[self.pos..].chars().next().unwrap();
                self.pos += esc.len_utf8();
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\'' => out.push('\''),
                    '0' => out.push('\0'),
                    '\n' => {
                        self.line += 1;
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else if b < 0x80 {
                if b == b'\n' {
                    self.line += 1;
                }
                out.push(b as char);
                self.pos += 1;
            } else {
                let ch = self.src[self.pos..].chars().next().unwrap();
                out.push(ch);
                self.pos += ch.len_utf8();
            }
            if out.len() > MAX_STRING_BYTES {
                return Err(format!(
                    "MDL: line {start_line}: string literal exceeds {MAX_STRING_BYTES} bytes"
                ));
            }
        }
        Err(format!(
            "MDL: line {start_line}: unterminated string literal"
        ))
    }

    fn read_bracketed(&mut self, start_line: usize) -> Result<String> {
        let mut out = String::new();
        let mut depth = 0usize;
        let mut in_quote = false;
        let mut pending_space = false;

        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if in_quote {
                if b == b'\\' && self.pos + 1 < self.bytes.len() {
                    out.push('\\');
                    self.pos += 1;
                    let next = self.src[self.pos..].chars().next().unwrap();
                    if next == '\n' {
                        self.line += 1;
                    }
                    out.push(next);
                    self.pos += next.len_utf8();
                } else if b == b'"' {
                    out.push('"');
                    self.pos += 1;
                    in_quote = false;
                } else if b < 0x80 {
                    if b == b'\n' {
                        self.line += 1;
                    }
                    out.push(b as char);
                    self.pos += 1;
                } else {
                    let ch = self.src[self.pos..].chars().next().unwrap();
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            } else {
                match b {
                    b' ' | b'\t' | b'\r' => {
                        self.pos += 1;
                        if !out.is_empty() && !out.ends_with('[') {
                            pending_space = true;
                        }
                    }
                    b'\n' => {
                        self.pos += 1;
                        self.line += 1;
                        if !out.is_empty() && !out.ends_with('[') {
                            pending_space = true;
                        }
                    }
                    b'[' => {
                        depth += 1;
                        if depth > MAX_DEPTH {
                            return Err(format!(
                                "MDL: line {start_line}: bracket nesting depth exceeds limit of {MAX_DEPTH}"
                            ));
                        }
                        if pending_space {
                            out.push(' ');
                            pending_space = false;
                        }
                        out.push('[');
                        self.pos += 1;
                    }
                    b']' => {
                        pending_space = false;
                        out.push(']');
                        self.pos += 1;
                        depth -= 1;
                        if depth == 0 {
                            return Ok(out);
                        }
                    }
                    b'"' => {
                        if pending_space {
                            out.push(' ');
                            pending_space = false;
                        }
                        out.push('"');
                        self.pos += 1;
                        in_quote = true;
                    }
                    _ if b < 0x80 => {
                        if pending_space && !matches!(b, b',' | b';') {
                            out.push(' ');
                        }
                        pending_space = false;
                        out.push(b as char);
                        self.pos += 1;
                    }
                    _ => {
                        if pending_space {
                            out.push(' ');
                            pending_space = false;
                        }
                        let ch = self.src[self.pos..].chars().next().unwrap();
                        out.push(ch);
                        self.pos += ch.len_utf8();
                    }
                }
            }
            if out.len() > MAX_STRING_BYTES {
                return Err(format!(
                    "MDL: line {start_line}: bracketed literal exceeds {MAX_STRING_BYTES} bytes"
                ));
            }
        }
        Err(format!("MDL: line {start_line}: unclosed '['"))
    }

    fn next_token(&mut self) -> Result<Token> {
        self.skip_ws_and_comments();
        let line = self.line;
        if self.pos >= self.bytes.len() {
            return Ok(Token {
                kind: TokenKind::Eof,
                line,
            });
        }
        self.bump_token()?;
        let b = self.bytes[self.pos];
        match b {
            b'{' => {
                self.pos += 1;
                Ok(Token {
                    kind: TokenKind::LBrace,
                    line,
                })
            }
            b'}' => {
                self.pos += 1;
                Ok(Token {
                    kind: TokenKind::RBrace,
                    line,
                })
            }
            b'"' => {
                let s = self.read_quoted(line)?;
                Ok(Token {
                    kind: TokenKind::Quoted(s),
                    line,
                })
            }
            b'[' => {
                let s = self.read_bracketed(line)?;
                Ok(Token {
                    kind: TokenKind::Bracketed(s),
                    line,
                })
            }
            _ if Self::is_bare_byte(b) => {
                let start = self.pos;
                while self.pos < self.bytes.len() && Self::is_bare_byte(self.bytes[self.pos]) {
                    self.pos += 1;
                }
                let s = self.src[start..self.pos].to_owned();
                Ok(Token {
                    kind: TokenKind::Bare(s),
                    line,
                })
            }
            _ => {
                let ch = self.src[self.pos..].chars().next().unwrap();
                Err(format!(
                    "MDL: line {line}: unexpected character '{}'",
                    ch.escape_debug()
                ))
            }
        }
    }
}

// ------------------------------------------------------------------ AST & parser

#[derive(Debug)]
struct MdlNode {
    tag: String,
    props: Vec<(String, String)>,
    children: Vec<MdlNode>,
}

impl MdlNode {
    fn prop(&self, key: &str) -> Option<&str> {
        self.props
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn child(&self, tag: &str) -> Option<&MdlNode> {
        self.children.iter().find(|c| c.tag == tag)
    }

    fn children_named<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a MdlNode> + 'a {
        self.children.iter().filter(move |c| c.tag == tag)
    }

    fn prop_map(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (k, v) in &self.props {
            out.insert(k.clone(), v.clone());
        }
        out
    }

    fn prop_tier(&self) -> Result<TierMap<'_>> {
        let mut out = TierMap::default();
        for (k, v) in &self.props {
            out.insert(k.as_str(), v.as_str(), false)?;
        }
        Ok(out)
    }
}

struct Parser<'a> {
    lexer: Lexer<'a>,
    peeked: Option<Token>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, cancel: &'a AtomicBool) -> Self {
        Self {
            lexer: Lexer::new(src, cancel),
            peeked: None,
        }
    }

    fn peek(&mut self) -> Result<&Token> {
        if self.peeked.is_none() {
            self.peeked = Some(self.lexer.next_token()?);
        }
        Ok(self.peeked.as_ref().unwrap())
    }

    fn next(&mut self) -> Result<Token> {
        if let Some(tok) = self.peeked.take() {
            Ok(tok)
        } else {
            self.lexer.next_token()
        }
    }

    fn parse_file(&mut self) -> Result<MdlNode> {
        let first = self.next()?;
        let (tag, start_line) = match first.kind {
            TokenKind::Bare(tag) => (tag, first.line),
            TokenKind::Eof => return Err("MDL: empty file; expected 'Model { ... }'".into()),
            _ => {
                return Err(format!(
                    "MDL: line {}: expected top-level 'Model {{ ... }}' container",
                    first.line
                ));
            }
        };
        let open = self.next()?;
        if open.kind != TokenKind::LBrace {
            return Err(format!(
                "MDL: line {}: expected '{{' after top-level '{tag}'",
                open.line
            ));
        }
        let root = self.parse_container(tag, start_line, 1)?;
        loop {
            let trailing = self.next()?;
            match trailing.kind {
                TokenKind::Eof => break,
                TokenKind::Bare(sec_tag) => {
                    if sec_tag == "Stateflow" {
                        let open = self.next()?;
                        if open.kind == TokenKind::LBrace {
                            return Err("MDL: Stateflow charts are not supported.".into());
                        }
                        return Err(format!(
                            "MDL: line {}: expected '{{' after top-level '{sec_tag}'",
                            open.line
                        ));
                    }
                    if sec_tag == "MatData" {
                        let open = self.next()?;
                        if open.kind != TokenKind::LBrace {
                            return Err(format!(
                                "MDL: line {}: expected '{{' after top-level '{sec_tag}'",
                                open.line
                            ));
                        }
                        let _ignored = self.parse_container(sec_tag, trailing.line, 1)?;
                        continue;
                    }
                    return Err(format!(
                        "MDL: line {}: unexpected trailing content after top-level '{}'",
                        trailing.line, root.tag
                    ));
                }
                _ => {
                    return Err(format!(
                        "MDL: line {}: unexpected trailing content after top-level '{}'",
                        trailing.line, root.tag
                    ));
                }
            }
        }
        Ok(root)
    }

    fn parse_container(&mut self, tag: String, start_line: usize, depth: usize) -> Result<MdlNode> {
        if depth > MAX_DEPTH {
            return Err(format!(
                "MDL: line {start_line}: container nesting depth exceeds limit of {MAX_DEPTH}"
            ));
        }
        let mut props = Vec::new();
        let mut children = Vec::new();
        loop {
            let tok = self.next()?;
            match tok.kind {
                TokenKind::RBrace => {
                    return Ok(MdlNode {
                        tag,
                        props,
                        children,
                    });
                }
                TokenKind::Eof => {
                    return Err(format!("MDL: line {start_line}: unclosed '{{' for '{tag}'"));
                }
                TokenKind::Bare(key) => {
                    let key_line = tok.line;
                    let next_kind_is_lbrace = self.peek()?.kind == TokenKind::LBrace;
                    if next_kind_is_lbrace {
                        let _ = self.next()?;
                        let child = self.parse_container(key, key_line, depth + 1)?;
                        children.push(child);
                    } else {
                        let val_tok = self.next()?;
                        let value = match val_tok.kind {
                            TokenKind::Quoted(mut s) => {
                                while matches!(self.peek()?.kind, TokenKind::Quoted(_)) {
                                    if let TokenKind::Quoted(more) = self.next()?.kind {
                                        if s.len() + more.len() > MAX_STRING_BYTES {
                                            return Err(format!(
                                                "MDL: line {key_line}: concatenated string for '{key}' exceeds {MAX_STRING_BYTES} bytes"
                                            ));
                                        }
                                        s.push_str(&more);
                                    }
                                }
                                s
                            }
                            TokenKind::Bracketed(s) | TokenKind::Bare(s) => s,
                            TokenKind::RBrace | TokenKind::Eof => {
                                return Err(format!(
                                    "MDL: line {key_line}: missing value for property '{key}'"
                                ));
                            }
                            TokenKind::LBrace => unreachable!("handled above"),
                        };
                        props.push((key, value));
                    }
                }
                _ => {
                    return Err(format!(
                        "MDL: line {}: expected property or section name inside '{tag}'",
                        tok.line
                    ));
                }
            }
        }
    }
}

// ------------------------------------------------------------------ config

fn is_config_set(node: &MdlNode) -> bool {
    node.tag == "Simulink.ConfigSet"
        || (node.tag == "Object" && node.prop("$ClassName") == Some("Simulink.ConfigSet"))
}

fn find_config_sets<'a>(node: &'a MdlNode, out: &mut Vec<&'a MdlNode>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    if is_config_set(node) {
        out.push(node);
        return;
    }
    for child in &node.children {
        if matches!(
            child.tag.as_str(),
            "Array" | "ConfigurationSets" | "Simulink.ConfigSet" | "Object"
        ) {
            find_config_sets(child, out, depth + 1);
        }
    }
}

fn collect_config_recursive(
    node: &MdlNode,
    d: &mut Diagram,
    seen: &mut BTreeMap<String, String>,
    solver_name: &mut Option<String>,
    cancel: &AtomicBool,
    depth: usize,
) -> Result<()> {
    check_cancel(cancel)?;
    if depth > MAX_DEPTH {
        return Err("MDL: ConfigSet nesting depth exceeds limit".into());
    }
    for (k, v) in &node.props {
        let key_is_solver_name = k.eq_ignore_ascii_case("SolverName");
        let canonical = d.config_key(k).map(str::to_owned);
        if key_is_solver_name || canonical.is_some() {
            let val = v.trim();
            if key_is_solver_name {
                if let Some(prev) = solver_name.as_deref()
                    && prev != val
                {
                    return Err(format!(
                        "MDL ConfigSet: conflicting values for 'SolverName' ('{prev}' vs '{val}')"
                    ));
                }
                *solver_name = Some(val.to_owned());
            } else if let Some(canon) = canonical {
                if let Some(prev) = seen.get(&canon)
                    && prev != val
                {
                    return Err(format!(
                        "MDL ConfigSet: conflicting values for '{canon}' ('{prev}' vs '{val}')"
                    ));
                }
                seen.insert(canon.clone(), val.to_owned());
                d.set_config(&canon, val).map_err(mdl_err)?;
            }
        }
    }
    for child in &node.children {
        collect_config_recursive(child, d, seen, solver_name, cancel, depth + 1)?;
    }
    Ok(())
}

fn read_model_config(model: &MdlNode, d: &mut Diagram, cancel: &AtomicBool) -> Result<()> {
    // 1. Legacy top-level Model properties and model callbacks.
    let mut top_has_solver = false;
    let mut top_solver_name: Option<String> = None;
    for (k, v) in &model.props {
        if k.eq_ignore_ascii_case("SolverName") {
            let val = v.trim();
            if !val.is_empty() {
                top_solver_name = Some(val.to_owned());
            }
        } else if let Some(canon) = d.config_key(k).map(str::to_owned) {
            if canon == "Solver" {
                top_has_solver = true;
            }
            d.set_config(&canon, v).map_err(mdl_err)?;
        }
    }

    // 2. Nested Simulink.ConfigSet (overrides legacy top-level solver/IO keys).
    let mut config_sets = Vec::new();
    for child in &model.children {
        if matches!(
            child.tag.as_str(),
            "Array" | "ConfigurationSets" | "Simulink.ConfigSet" | "Object"
        ) {
            find_config_sets(child, &mut config_sets, 0);
        }
    }
    let active_cs = if config_sets.len() <= 1 {
        config_sets.first().copied()
    } else if let Some(active_name) = model
        .prop("ActiveConfigurationSet")
        .or_else(|| model.prop("ConfigurationSet"))
    {
        config_sets
            .iter()
            .copied()
            .find(|cs| cs.prop("Name") == Some(active_name))
            .or_else(|| config_sets.first().copied())
    } else {
        config_sets.first().copied()
    };

    let mut cs_has_solver = false;
    if let Some(cs) = active_cs {
        let mut seen = BTreeMap::new();
        let mut cs_solver_name = None;
        collect_config_recursive(cs, d, &mut seen, &mut cs_solver_name, cancel, 0)?;
        cs_has_solver = seen.contains_key("Solver");
        if !cs_has_solver
            && let Some(sn) = cs_solver_name
            && !sn.is_empty()
        {
            d.set_config("Solver", &sn).map_err(mdl_err)?;
            cs_has_solver = true;
        }
    }

    if !cs_has_solver
        && !top_has_solver
        && let Some(sn) = top_solver_name
    {
        d.set_config("Solver", &sn).map_err(mdl_err)?;
    }

    Ok(())
}

// ------------------------------------------------------------------ block & line helpers

/// Extracts mask properties from an optional R2012+ `Object { $ClassName "Simulink.Mask" ... }`
/// child container when present, populating `mask_props` (below `own_props`).
fn extract_mask_object(block_node: &MdlNode, mask_props: &mut OwnedTierMap) -> bool {
    let Some(mask_obj) = block_node
        .children_named("Object")
        .find(|o| o.prop("$ClassName") == Some("Simulink.Mask"))
    else {
        return false;
    };
    mask_props.insert_if_absent("Mask", "on".into());
    if let Some(t) = mask_obj.prop("Type").filter(|s| !s.is_empty()) {
        mask_props.insert_if_absent("MaskType", t.to_owned());
    }
    if let Some(init) = mask_obj.prop("Initialization").filter(|s| !s.is_empty()) {
        mask_props.insert_if_absent("MaskInitialization", init.to_owned());
    }
    let mut vars = Vec::new();
    let mut vals = Vec::new();
    let mut prompts = Vec::new();
    let mut idx = 0usize;
    for arr in mask_obj.children_named("Array") {
        if arr.prop("Type") != Some("Simulink.MaskParameter") {
            continue;
        }
        for param_obj in arr.children_named("Object") {
            let Some(name) = param_obj.prop("Name").filter(|s| !s.is_empty()) else {
                continue;
            };
            idx += 1;
            let eval_on = param_obj
                .prop("Evaluate")
                .is_none_or(|e| !e.trim().eq_ignore_ascii_case("off"));
            let sigil = if eval_on { '@' } else { '&' };
            vars.push(format!("{name}={sigil}{idx};"));
            vals.push(param_obj.prop("Value").unwrap_or("").to_owned());
            prompts.push(param_obj.prop("Prompt").unwrap_or("").to_owned());
        }
    }
    if idx > 0 {
        mask_props.insert_if_absent("MaskVariables", vars.concat());
        mask_props.insert_if_absent("MaskValueString", vals.join("|"));
        mask_props.insert_if_absent("MaskPromptString", prompts.join("|"));
    }
    true
}

/// Parses flat `MaskVariables` (`name=@1;...`) and `MaskValueString` (`v1|...`)
/// into `(name, value)` pairs for masked library blocks that store their dialog
/// parameters via mask strings rather than direct properties.
fn flat_mask_pairs(props: &LayeredProps<'_>, block_label: &str) -> Result<Vec<(String, String)>> {
    let Some(vars_str) = props
        .get("MaskVariables", block_label)?
        .filter(|s| !s.is_empty())
    else {
        return Ok(Vec::new());
    };
    let values: Vec<&str> = props
        .get("MaskValueString", block_label)?
        .map(|s| s.split('|').collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in vars_str.split(';') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let Some((name, rhs)) = item.split_once('=') else {
            continue;
        };
        let Ok(k) = rhs.trim().trim_start_matches(['@', '&']).parse::<usize>() else {
            continue;
        };
        if let Some(&val) = values.get(k.wrapping_sub(1)) {
            out.push((name.trim().to_owned(), val.to_owned()));
        }
    }
    Ok(out)
}

fn format_block_path(model_name: &str, parent_scope: &str, name: &str) -> String {
    if parent_scope.is_empty() {
        format!("{model_name}/{name}")
    } else {
        format!("{model_name}/{parent_scope}/{name}")
    }
}

fn apply_block_ports(d: &mut Diagram, block_idx: usize, block_node: &MdlNode) -> Result<()> {
    let block_label = format!("MDL block '{}'", d.block_path(block_idx));
    for port_node in block_node.children_named("Port") {
        let props = port_node.prop_map();
        common::apply_port_signal_props(
            d,
            block_idx,
            &props,
            &block_label,
            "Port section",
            mdl_err,
        )?;
    }
    Ok(())
}

fn resolve_src_port(
    src_block: &str,
    src_port: &str,
    local_blocks: &BTreeMap<String, usize>,
) -> Result<PortRef> {
    let &block = local_blocks
        .get(src_block)
        .ok_or_else(|| format!("MDL: Line references unknown SrcBlock '{src_block}'"))?;
    let trimmed = src_port.trim();
    if trimmed.eq_ignore_ascii_case("state") {
        return Ok(PortRef {
            block,
            port: 1,
            kind: PortKind::State,
        });
    }
    let port: usize = trimmed
        .parse()
        .map_err(|_| format!("MDL: Line from '{src_block}' has invalid SrcPort '{src_port}'"))?;
    if port == 0 {
        return Err(format!(
            "MDL: Line from '{src_block}' has invalid SrcPort '{src_port}' (must be >= 1)"
        ));
    }
    Ok(PortRef {
        block,
        port,
        kind: PortKind::Outport,
    })
}

fn resolve_dst_port(
    d: &Diagram,
    dst_block: &str,
    dst_port: &str,
    local_blocks: &BTreeMap<String, usize>,
) -> Result<PortRef> {
    let &block = local_blocks
        .get(dst_block)
        .ok_or_else(|| format!("MDL: Line references unknown DstBlock '{dst_block}'"))?;
    let trimmed = dst_port.trim();
    let lower = trimmed.to_ascii_lowercase();
    let port = match lower.as_str() {
        "enable" => p1::control_port(d, block, "Enable").ok_or_else(|| {
            format!(
                "MDL: Line DstPort 'enable' targets block '{}' which has no EnablePort",
                d.block_path(block)
            )
        })?,
        "trigger" => p1::control_port(d, block, "Trigger").ok_or_else(|| {
            format!(
                "MDL: Line DstPort 'trigger' targets block '{}' which has no TriggerPort",
                d.block_path(block)
            )
        })?,
        "ifaction" => {
            let [_, _, act] = p1::control_ranges(d, block);
            if act.is_empty() {
                return Err(format!(
                    "MDL: Line DstPort 'ifaction' targets block '{}' which has no ActionPort",
                    d.block_path(block)
                ));
            }
            act.start + 1
        }
        _ => {
            let idx: usize = trimmed.parse().map_err(|_| {
                format!("MDL: Line to '{dst_block}' has invalid DstPort '{dst_port}'")
            })?;
            if idx == 0 {
                return Err(format!(
                    "MDL: Line to '{dst_block}' has invalid DstPort '{dst_port}' (must be >= 1)"
                ));
            }
            idx
        }
    };
    Ok(PortRef {
        block,
        port,
        kind: PortKind::Inport,
    })
}

fn wire_line_dsts(
    d: &mut Diagram,
    node: &MdlNode,
    src: PortRef,
    local_blocks: &BTreeMap<String, usize>,
    handles: &mut Handles,
    cancel: &AtomicBool,
    depth: usize,
) -> Result<usize> {
    check_cancel(cancel)?;
    if depth > MAX_DEPTH {
        return Err(format!(
            "MDL: Branch nesting depth exceeds limit of {MAX_DEPTH}"
        ));
    }
    let props = node.prop_map();
    if depth > 0 && (props.contains_key("SrcBlock") || props.contains_key("SrcPort")) {
        return Err("MDL: Branch cannot override Line SrcBlock or SrcPort".into());
    }
    if let Some(sig_name) = props.get("Name")
        && !sig_name.is_empty()
        && d.signal(src).name.is_empty()
    {
        d.set_signal(src, |s| s.name = sig_name.clone())
            .map_err(mdl_err)?;
    }

    let mut count = 0usize;
    match (props.get("DstBlock"), props.get("DstPort")) {
        (Some(dst_block), Some(dst_port)) => {
            let dst = resolve_dst_port(d, dst_block, dst_port, local_blocks)?;
            if d.lines.len() >= MAX_LINES {
                return Err(format!("MDL: model exceeds {MAX_LINES} lines"));
            }
            d.connect(src, dst, handles).map_err(mdl_err)?;
            count += 1;
        }
        (Some(dst_block), None) => {
            return Err(format!(
                "MDL: Line to DstBlock '{dst_block}' is missing DstPort"
            ));
        }
        (None, Some(dst_port)) => {
            return Err(format!(
                "MDL: Line with DstPort '{dst_port}' is missing DstBlock"
            ));
        }
        (None, None) => {}
    }

    for branch in node.children_named("Branch") {
        let sub = wire_line_dsts(d, branch, src, local_blocks, handles, cancel, depth + 1)?;
        if sub == 0 {
            return Err("MDL: Branch has no DstBlock or nested Branch".into());
        }
        count += sub;
    }

    Ok(count)
}

// ------------------------------------------------------------------ system decoding

struct DecodeCtx<'a, 'ast> {
    block_defaults: TierMap<'ast>,
    param_defaults: BTreeMap<&'ast str, TierMap<'ast>>,
    budget: DecodedBudget,
    cancel: &'a AtomicBool,
    foreign: common::ForeignBlocks,
}

fn scan_inferred_modelref_dsts(
    node: &MdlNode,
    local_blocks: &BTreeMap<String, usize>,
    inferred: &BTreeSet<usize>,
    counts: &mut BTreeMap<usize, (usize, usize)>,
    depth: usize,
) {
    if depth > MAX_DEPTH {
        return;
    }
    if let (Some(dst_block), Some(dst_port)) = (node.prop("DstBlock"), node.prop("DstPort"))
        && let Some(&blk) = local_blocks.get(dst_block)
        && inferred.contains(&blk)
        && let Ok(port) = dst_port.trim().parse::<usize>()
        && (1..=library::MAX_PORTS).contains(&port)
    {
        let entry = counts.entry(blk).or_default();
        entry.0 = entry.0.max(port);
    }
    for branch in node.children_named("Branch") {
        scan_inferred_modelref_dsts(branch, local_blocks, inferred, counts, depth + 1);
    }
}

fn infer_modelref_ports(
    d: &mut Diagram,
    sys_node: &MdlNode,
    pending_ports: &[(usize, &MdlNode)],
    local_blocks: &BTreeMap<String, usize>,
    inferred: &BTreeSet<usize>,
    handles: &mut Handles,
) {
    if inferred.is_empty() {
        return;
    }
    let mut counts: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for &(at, block_node) in pending_ports {
        if !inferred.contains(&at) {
            continue;
        }
        for port_node in block_node.children_named("Port") {
            if let Some(num_str) = port_node.prop("PortNumber")
                && let Ok(port) = num_str.trim().parse::<usize>()
                && (1..=library::MAX_PORTS).contains(&port)
            {
                let pt = port_node.prop("PortType").map(str::trim).unwrap_or("out");
                if pt.eq_ignore_ascii_case("out") {
                    let entry = counts.entry(at).or_default();
                    entry.1 = entry.1.max(port);
                }
            }
        }
    }
    for line_node in sys_node.children_named("Line") {
        if let (Some(src_block), Some(src_port)) =
            (line_node.prop("SrcBlock"), line_node.prop("SrcPort"))
            && let Some(&blk) = local_blocks.get(src_block)
            && inferred.contains(&blk)
            && let Ok(port) = src_port.trim().parse::<usize>()
            && (1..=library::MAX_PORTS).contains(&port)
        {
            let entry = counts.entry(blk).or_default();
            entry.1 = entry.1.max(port);
        }
        scan_inferred_modelref_dsts(line_node, local_blocks, inferred, &mut counts, 0);
    }
    for (at, (nin, nout)) in counts {
        d.set_block_port_counts(
            at,
            PortCounts {
                inputs: nin,
                outputs: nout,
                state: 0,
            },
            handles,
        );
    }
}

fn read_system(
    d: &mut Diagram,
    sys_node: &MdlNode,
    parent_scope: &str,
    handles: &mut Handles,
    ctx: &mut DecodeCtx<'_, '_>,
    depth: usize,
) -> Result<()> {
    check_cancel(ctx.cancel)?;
    if depth > MAX_DEPTH {
        return Err(format!(
            "MDL: System nesting depth exceeds limit of {MAX_DEPTH}"
        ));
    }

    let mut local_blocks: BTreeMap<String, usize> = BTreeMap::new();
    let mut pending_ports: Vec<(usize, &MdlNode)> = Vec::new();
    let mut port_nums = SystemPortNumbers::default();
    let mut inferred_modelrefs: BTreeSet<usize> = BTreeSet::new();

    // Pass 1: insert all blocks in this system (recursing into user SubSystems)
    // before wiring lines.
    for block_node in sys_node.children_named("Block") {
        check_cancel(ctx.cancel)?;
        let own_props = block_node.prop_tier()?;
        let block_type = own_props
            .get("BlockType", "MDL block", "block properties")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("MDL: Block section is missing non-empty BlockType")?;
        let name = own_props
            .get("Name", "MDL block", "block properties")?
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                format!("MDL: Block of type '{block_type}' is missing non-empty Name")
            })?;
        let block_path = format_block_path(&d.name, parent_scope, name);
        let block_label = format!("MDL block '{block_path}'");

        let mut mask_props = OwnedTierMap::default();
        let mut has_mask_props = extract_mask_object(block_node, &mut mask_props);
        let bt_defaults = ctx.param_defaults.get(block_type);
        let base_props = LayeredProps {
            block_defaults: &ctx.block_defaults,
            param_defaults: bt_defaults,
            mask_props: has_mask_props.then_some(&mask_props),
            own_props: &own_props,
        };
        let mask_type = base_props
            .get("MaskType", &block_label)?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let Some(row) =
            common::resolve_library_row(block_type, mask_type, &block_label, &base_props, true)?
        else {
            let path = common::path_in_model(parent_scope, name);
            ctx.foreign
                .add(&path, block_type, mask_type, &base_props, &block_label)?;
            continue;
        };
        let mut rec = BlockRec::from_library(row, name);
        rec.parent = parent_scope.to_owned();

        // For masked library blocks whose dialog parameters were stored in
        // MaskVariables / MaskValueString rather than direct properties.
        if !row.mask_type.is_empty() {
            let pairs = flat_mask_pairs(&base_props, &block_label)?;
            if !pairs.is_empty() {
                has_mask_props = true;
                for (mk, mv) in pairs {
                    mask_props.insert(&mk, mv);
                }
            }
        }
        let props = LayeredProps {
            block_defaults: &ctx.block_defaults,
            param_defaults: bt_defaults,
            mask_props: has_mask_props.then_some(&mask_props),
            own_props: &own_props,
        };

        if let Some(pos_str) = props.get("Position", &block_label)? {
            rec.position = common::parse_position(pos_str, &block_label)?;
        }

        const MDL_SKIP_KEYS: &[&str] = &[
            "BlockType",
            "Name",
            "Position",
            "Ports",
            "SourceBlock",
            "SourceType",
            "BlockMirror",
            "BlockRotation",
            "SFBlockType",
            "MatRustUserSubSystem",
            "SID",
            "ZOrder",
        ];
        common::apply_block_props_and_mirror(
            &mut rec,
            &props,
            MDL_SKIP_KEYS,
            &block_label,
            &mut ctx.budget,
        )?;

        if d.blocks.len() >= MAX_BLOCKS {
            return Err(format!("MDL: model exceeds {MAX_BLOCKS} blocks"));
        }

        let explicit_port = if matches!(rec.block_type.as_str(), "Inport" | "Outport") {
            own_props.get("Port", &block_label, "block properties")?
        } else {
            None
        };

        let at = d.insert_block(rec, handles).map_err(mdl_err)?;
        common::finalize_msfcn(d, at, &props, handles, &block_label)?;
        if common::finalize_model_reference(d, at, &props, handles, &block_label)? {
            inferred_modelrefs.insert(at);
        }
        port_nums.record(d, at, explicit_port, &block_label)?;
        local_blocks.insert(name.to_owned(), at);

        // User SubSystem: recurse into child System without calling p1::populate.
        if p1::is_subsystem(&d.blocks[at]) {
            let child_scope = d.inner_path(at);
            if let Some(child_sys) = block_node.child("System") {
                read_system(d, child_sys, &child_scope, handles, ctx, depth + 1)?;
            }
            d.sync_subsystem_ports(&child_scope, handles);
        }

        if block_node.children_named("Port").next().is_some() {
            pending_ports.push((at, block_node));
        }
    }

    if !ctx.foreign.is_empty() {
        // The file will not be opened; its lines may end at a missing block.
        return Ok(());
    }

    let system_label = if parent_scope.is_empty() {
        format!("MDL model '{}'", d.name)
    } else {
        format!("MDL subsystem '{}/{parent_scope}'", d.name)
    };
    port_nums.finish(d, &system_label)?;

    infer_modelref_ports(
        d,
        sys_node,
        &pending_ports,
        &local_blocks,
        &inferred_modelrefs,
        handles,
    );

    // Apply Port signal metadata after blocks and child subsystems have finalized ports.
    for (at, block_node) in pending_ports {
        apply_block_ports(d, at, block_node)?;
    }

    // Pass 2: wire Line and nested Branch sections in this System.
    for line_node in sys_node.children_named("Line") {
        check_cancel(ctx.cancel)?;
        let props = line_node.prop_map();
        let src_block = props
            .get("SrcBlock")
            .ok_or("MDL: Line section is missing SrcBlock")?;
        let src_port = props
            .get("SrcPort")
            .ok_or_else(|| format!("MDL: Line from '{src_block}' is missing SrcPort"))?;
        let src = resolve_src_port(src_block, src_port, &local_blocks)?;
        let count = wire_line_dsts(d, line_node, src, &local_blocks, handles, ctx.cancel, 0)?;
        if count == 0 {
            return Err(format!(
                "MDL: Line from '{src_block}' port '{src_port}' has no DstBlock or Branch destinations"
            ));
        }
    }

    Ok(())
}

// ------------------------------------------------------------------ public entry points

/// Parses a plain-text `.mdl` model source into a [`Diagram`].
pub fn from_mdl_str(
    source: &str,
    model_name: &str,
    handles: &mut Handles,
    cancel: &AtomicBool,
) -> Result<Diagram> {
    check_cancel(cancel)?;
    if source.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "MDL: file has {} bytes; the limit is {MAX_FILE_BYTES}",
            source.len()
        ));
    }
    if !valid_model_name(model_name) {
        return Err(format!("MDL: '{model_name}' is not a valid model name"));
    }

    let mut parser = Parser::new(source, cancel);
    let root = parser.parse_file()?;
    match root.tag.as_str() {
        "Model" => {}
        "Library" => {
            return Err("MDL: Library files are not supported yet; open a Model .mdl file.".into());
        }
        other => {
            return Err(format!(
                "MDL: expected top-level 'Model {{ ... }}', found '{other}'"
            ));
        }
    }

    let mut d = Diagram::new(model_name, handles.next());
    read_model_config(&root, &mut d, cancel)?;

    let block_defaults = match root.child("BlockDefaults") {
        Some(node) => node.prop_tier()?,
        None => TierMap::default(),
    };
    let mut param_defaults: BTreeMap<&str, TierMap<'_>> = BTreeMap::new();
    if let Some(bpd) = root.child("BlockParameterDefaults") {
        for blk in bpd.children_named("Block") {
            let bt = blk
                .prop("BlockType")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("MDL BlockParameterDefaults: Block missing non-empty BlockType")?;
            let entry = param_defaults.entry(bt).or_default();
            for (k, v) in &blk.props {
                if !k.eq_ignore_ascii_case("BlockType") {
                    entry.insert(k.as_str(), v.as_str(), false)?;
                }
            }
        }
    }

    let mut systems = root.children_named("System");
    let root_sys = systems
        .next()
        .ok_or("MDL: Model is missing a top-level 'System' section")?;
    if systems.next().is_some() {
        return Err("MDL: Model has multiple top-level 'System' sections".into());
    }

    let mut budget = DecodedBudget::new(MAX_DECODED_MODEL_BYTES);
    for v in d.config.values() {
        budget.charge(v.len(), "MDL config")?;
    }

    let mut ctx = DecodeCtx {
        block_defaults,
        param_defaults,
        budget,
        cancel,
        foreign: Default::default(),
    };
    read_system(&mut d, root_sys, "", handles, &mut ctx, 0)?;
    if !ctx.foreign.is_empty() {
        return Err(ctx.foreign.message());
    }

    d.dirty = false;
    Ok(d)
}

/// Reads and parses a plain-text `.mdl` file from disk into a [`Diagram`].
pub fn load_file(path: &Path, handles: &mut Handles, cancel: &AtomicBool) -> Result<Diagram> {
    check_cancel(cancel)?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !valid_model_name(stem) {
        return Err(format!(
            "MDL: '{stem}' is not a valid model name (a letter followed by letters, digits or underscores)"
        ));
    }
    let source = super::file::read_bounded_string(path, MAX_FILE_BYTES, cancel)
        .map_err(|e| format!("MDL: cannot read {}: {e}", path.display()))?;
    let mut d = from_mdl_str(&source, stem, handles, cancel)?;
    d.file = Some(path.to_path_buf());
    d.dirty = false;
    Ok(d)
}
