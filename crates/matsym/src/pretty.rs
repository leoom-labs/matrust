//! `pretty(s)`: 2-D ASCII layout (pretty doc page): fractions over bars, exponents on the line
//! above, `x^(1/2)` as sqrt(x), matrices in `/ | \` brackets with a blank line between rows,
//! `piecewise` in left-braced case blocks, and `#1`/`#2` subexpression abbreviations with a
//! `where` legend for wide expressions (`AbbreviateOutput`).
//! Layout runs on the parsed form of the 1-D printer's text, so term order and signs match it.

use std::collections::{HashMap, HashSet};

use crate::SymError;
use crate::array::SymArray;
use crate::expr::{Expr, Node};
use crate::parse::{Ast, Op, PostOp, UnOp};
use crate::symfun::Prefs;

#[derive(Clone, Debug)]
struct Bx {
    lines: Vec<String>,
    base: usize,
}

fn width(s: &str) -> usize {
    s.chars().count()
}

impl Bx {
    fn text(s: &str) -> Bx {
        Bx {
            lines: vec![s.to_string()],
            base: 0,
        }
    }
    fn w(&self) -> usize {
        self.lines.iter().map(|l| width(l)).max().unwrap_or(0)
    }
    fn h(&self) -> usize {
        self.lines.len()
    }
    /// Centered in `w` columns.
    fn center(&self, w: usize) -> Bx {
        let pad = w.saturating_sub(self.w()) / 2;
        let lines = self
            .lines
            .iter()
            .map(|l| format!("{}{l}{}", " ".repeat(pad), " ".repeat(w - pad - width(l))))
            .collect();
        Bx {
            lines,
            base: self.base,
        }
    }
    /// Left-aligned, right-padded to `w` columns.
    fn left_pad(&self, w: usize) -> Bx {
        let lines = self
            .lines
            .iter()
            .map(|l| format!("{l}{}", " ".repeat(w.saturating_sub(width(l)))))
            .collect();
        Bx {
            lines,
            base: self.base,
        }
    }
}

fn hcat(parts: &[Bx]) -> Bx {
    let above = parts.iter().map(|p| p.base).max().unwrap_or(0);
    let below = parts.iter().map(|p| p.h() - p.base - 1).max().unwrap_or(0);
    let mut lines = vec![String::new(); above + below + 1];
    for p in parts {
        let w = p.w();
        let off = above - p.base;
        for (i, line) in lines.iter_mut().enumerate() {
            let s = i
                .checked_sub(off)
                .and_then(|k| p.lines.get(k))
                .map_or("", String::as_str);
            line.push_str(s);
            line.push_str(&" ".repeat(w - width(s)));
        }
    }
    Bx { lines, base: above }
}

fn frac(n: Bx, d: Bx) -> Bx {
    let w = n.w().max(d.w());
    let mut lines = n.center(w).lines;
    let base = lines.len();
    lines.push("-".repeat(w));
    lines.extend(d.center(w).lines);
    Bx { lines, base }
}

fn sup(b: Bx, e: Bx) -> Bx {
    let bw = b.w();
    let mut lines: Vec<String> = e
        .lines
        .iter()
        .map(|l| format!("{}{l}", " ".repeat(bw)))
        .collect();
    let base = lines.len() + b.base;
    lines.extend(b.lines);
    Bx { lines, base }
}

fn paren(b: Bx) -> Bx {
    if b.h() == 1 {
        return hcat(&[Bx::text("("), b, Bx::text(")")]);
    }
    let h = b.h();
    let side = |open: bool| Bx {
        lines: (0..h)
            .map(|i| {
                let c = match (i == 0, i + 1 == h, open) {
                    (true, _, true) | (_, true, false) => "/",
                    (true, _, false) | (_, true, true) => "\\",
                    _ => "|",
                };
                c.to_string()
            })
            .collect(),
        base: b.base,
    };
    hcat(&[side(true), b.clone(), side(false)])
}

fn level(a: &Ast) -> u8 {
    match a {
        Ast::Chain(_, rest) => match rest.first().map(|r| r.0) {
            Some(Op::Or) => 0,
            Some(Op::And) => 1,
            Some(Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge) => 2,
            Some(Op::Plus | Op::Minus) => 3,
            Some(Op::MPower | Op::Power) => 5,
            _ => 4,
        },
        Ast::Unary(..) => 3,
        _ => 6,
    }
}

fn op_text(op: Op) -> &'static str {
    match op {
        Op::Or => " | ",
        Op::And => " & ",
        Op::Eq => " == ",
        Op::Ne => " ~= ",
        Op::Lt => " < ",
        Op::Le => " <= ",
        Op::Gt => " > ",
        Op::Ge => " >= ",
        Op::Plus => " + ",
        Op::Minus => " - ",
        Op::MTimes => "*",
        Op::Times => ".*",
        Op::MRDivide => "/",
        Op::RDivide => "./",
        Op::MLDivide => "\\",
        Op::LDivide => ".\\",
        Op::MPower => "^",
        Op::Power => ".^",
    }
}

/// One-line text of a parsed expression (exponents).
fn flat(a: &Ast) -> String {
    let wrap = |x: &Ast, min: u8| {
        if level(x) < min {
            format!("({})", flat(x))
        } else {
            flat(x)
        }
    };
    match a {
        Ast::Num(n) => crate::to_matlab(&crate::Expr::num(n.clone())),
        Ast::Name(s) => s.clone(),
        Ast::Call(f, args) => {
            let v: Vec<String> = args.iter().map(flat).collect();
            format!("{f}({})", v.join(", "))
        }
        Ast::Unary(op, x) => {
            let s = match op {
                UnOp::Plus => "+",
                UnOp::Minus => "-",
                UnOp::Not => "~",
            };
            format!("{s}{}", wrap(x, 4))
        }
        Ast::Chain(first, rest) => {
            let l = level(a);
            let mut s = wrap(first, l);
            for (op, x) in rest {
                s.push_str(if l <= 3 {
                    op_text(*op)
                } else {
                    op_text(*op).trim()
                });
                s.push_str(&wrap(x, l + 1));
            }
            s
        }
        Ast::Postfix(x, ops) => {
            let mut s = wrap(x, 6);
            for o in ops {
                s.push_str(if *o == PostOp::Transpose { ".'" } else { "'" });
            }
            s
        }
        Ast::Matrix(rows) => {
            let r: Vec<String> = rows
                .iter()
                .map(|row| row.iter().map(flat).collect::<Vec<_>>().join(", "))
                .collect();
            format!("[{}]", r.join("; "))
        }
    }
}

fn is_half(a: &Ast) -> bool {
    matches!(a, Ast::Chain(n, rest) if matches!(&**n, Ast::Num(x) if crate::to_matlab(&crate::Expr::num(x.clone())) == "1")
        && rest.len() == 1
        && matches!(rest[0].0, Op::MRDivide | Op::RDivide)
        && matches!(&rest[0].1, Ast::Num(x) if crate::to_matlab(&crate::Expr::num(x.clone())) == "2"))
}

fn layout_min(a: &Ast, min: u8, depth: usize) -> Result<Bx, SymError> {
    let b = layout(a, depth)?;
    Ok(if level(a) < min { paren(b) } else { b })
}

fn join(parts: Vec<Bx>, sep: &str) -> Bx {
    let mut v = Vec::with_capacity(parts.len() * 2);
    for (k, p) in parts.into_iter().enumerate() {
        if k > 0 {
            v.push(Bx::text(sep));
        }
        v.push(p);
    }
    hcat(&v)
}

fn layout(a: &Ast, depth: usize) -> Result<Bx, SymError> {
    if depth > 200 {
        return Err(SymError::Invalid(
            "Expression is too deep to pretty-print.".into(),
        ));
    }
    let d = depth + 1;
    Ok(match a {
        Ast::Num(_) | Ast::Name(_) => Bx::text(&flat(a)),
        Ast::Call(f, args) => {
            if f == "piecewise" && args.len() >= 2 {
                return piecewise_box(args, d);
            }
            let parts = args
                .iter()
                .map(|x| layout(x, d))
                .collect::<Result<Vec<_>, _>>()?;
            hcat(&[Bx::text(f), paren(join(parts, ", "))])
        }
        Ast::Unary(op, x) => {
            let s = match op {
                UnOp::Plus => "+",
                UnOp::Minus => "-",
                UnOp::Not => "~",
            };
            hcat(&[Bx::text(s), layout_min(x, 4, d)?])
        }
        Ast::Postfix(x, ops) => {
            let mut s = String::new();
            for o in ops {
                s.push_str(if *o == PostOp::Transpose { ".'" } else { "'" });
            }
            hcat(&[layout_min(x, 6, d)?, Bx::text(&s)])
        }
        Ast::Matrix(rows) => {
            let cells = rows
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|x| layout(x, d))
                        .collect::<Result<Vec<_>, _>>()
                })
                .collect::<Result<Vec<_>, _>>()?;
            matrix(cells)?
        }
        Ast::Chain(first, rest) => match level(a) {
            4 => {
                // Numerator and denominator factors; a leading minus goes in front of the bar.
                let (neg, first) = match &**first {
                    Ast::Unary(UnOp::Minus, x) => (true, &**x),
                    f => (false, f),
                };
                let mut num = vec![first];
                let mut den = Vec::new();
                let mut other = Vec::new();
                for (op, x) in rest {
                    match op {
                        Op::MTimes | Op::Times => num.push(x),
                        Op::MRDivide | Op::RDivide => den.push(x),
                        _ => other.push((*op, x)),
                    }
                }
                if !other.is_empty() {
                    return Ok(Bx::text(&flat(a)));
                }
                let side = |v: &[&Ast]| -> Result<Bx, SymError> {
                    let min = if v.len() == 1 { 0 } else { 4 };
                    let parts = v
                        .iter()
                        .map(|x| layout_min(x, min, d))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(join(parts, " "))
                };
                let body = if den.is_empty() {
                    let parts = num
                        .iter()
                        .map(|x| layout_min(x, 4, d))
                        .collect::<Result<Vec<_>, _>>()?;
                    join(parts, " ")
                } else {
                    frac(side(&num)?, side(&den)?)
                };
                if neg {
                    hcat(&[Bx::text("-"), body])
                } else {
                    body
                }
            }
            5 => {
                let mut acc = layout(first, d)?;
                let mut atomic = level(first) >= 6;
                for (_, e) in rest {
                    if is_half(e) {
                        acc = hcat(&[Bx::text("sqrt"), paren(acc)]);
                    } else {
                        let base = if atomic { acc } else { paren(acc) };
                        acc = sup(base, Bx::text(&flat(e)));
                    }
                    atomic = true;
                }
                acc
            }
            l => {
                let mut parts = vec![layout_min(first, l, d)?];
                for (op, x) in rest {
                    parts.push(Bx::text(op_text(*op)));
                    parts.push(layout_min(x, l + 1, d)?);
                }
                hcat(&parts)
            }
        },
    })
}

/// Max characters of one `pretty` layout (checked before a matrix pads its cells).
const MAX_PRETTY_CHARS: usize = 1 << 22;
/// Line width above which `AbbreviateOutput = true` extracts repeated subexpressions into `#1`...
const ABBREV_WIDTH: usize = 80;
/// Minimum `Expr::size()` of a repeated subexpression eligible for `#1`/`#2` abbreviation.
const ABBREV_MIN_SIZE: usize = 5;

/// 2-D braced case block for `piecewise(c1, v1, c2, v2, ..., [otherwise])`.
fn piecewise_box(args: &[Ast], depth: usize) -> Result<Bx, SymError> {
    let pairs = args.len() / 2;
    let mut rows: Vec<(Bx, Bx)> = Vec::with_capacity(pairs + args.len() % 2);
    for i in 0..pairs {
        let cond = layout(&args[2 * i], depth)?;
        let val = layout(&args[2 * i + 1], depth)?;
        rows.push((val, hcat(&[Bx::text("if "), cond])));
    }
    if args.len() % 2 == 1 {
        let ow = layout(&args[args.len() - 1], depth)?;
        rows.push((ow, Bx::text("otherwise")));
    }
    let val_w = rows.iter().map(|(v, _)| v.w()).max().unwrap_or(0);
    let row_boxes: Vec<Bx> = rows
        .into_iter()
        .map(|(v, c)| hcat(&[v.left_pad(val_w), Bx::text("  "), c]))
        .collect();
    let inner = row_boxes.iter().map(Bx::w).max().unwrap_or(0);
    let total_h = row_boxes
        .iter()
        .fold(0usize, |a, r| a.saturating_add(r.h() + 1));
    if inner.saturating_add(2).saturating_mul(total_h) > MAX_PRETTY_CHARS {
        return Err(SymError::Invalid(
            "Output of pretty is too large to display.".into(),
        ));
    }
    let mut lines = Vec::new();
    for (k, r) in row_boxes.iter().enumerate() {
        if k > 0 {
            lines.push(String::new());
        }
        lines.extend(r.left_pad(inner).lines);
    }
    let h = lines.len();
    if h == 0 {
        return Ok(Bx::text("piecewise()"));
    }
    if h == 1 {
        return Ok(Bx {
            lines: vec![format!("{{ {}", lines[0])],
            base: 0,
        });
    }
    let braced = lines
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let prefix = if i == 0 {
                "/"
            } else if i + 1 == h {
                "\\"
            } else {
                "|"
            };
            format!(
                "{prefix} {l}{}",
                " ".repeat(inner.saturating_sub(width(&l)))
            )
        })
        .collect();
    Ok(Bx {
        lines: braced,
        base: h / 2,
    })
}

fn matrix(cells: Vec<Vec<Bx>>) -> Result<Bx, SymError> {
    let ncol = cells.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0; ncol];
    for r in &cells {
        for (j, c) in r.iter().enumerate() {
            widths[j] = widths[j].max(c.w());
        }
    }
    let total_w = widths
        .iter()
        .fold(4 + 2 * ncol, |a, &w| a.saturating_add(w));
    let total_h = cells.iter().fold(0usize, |a, r| {
        a.saturating_add(r.iter().map(Bx::h).max().unwrap_or(1) + 1)
    });
    if total_w.saturating_mul(total_h) > MAX_PRETTY_CHARS {
        return Err(SymError::Invalid(
            "Output of pretty is too large to display.".into(),
        ));
    }
    let rows: Vec<Bx> = cells
        .into_iter()
        .map(|r| {
            let v: Vec<Bx> = r
                .into_iter()
                .enumerate()
                .map(|(j, c)| c.center(widths[j]))
                .collect();
            join(v, ", ")
        })
        .collect();
    let inner = rows.iter().map(Bx::w).max().unwrap_or(0);
    let mut lines = Vec::new();
    for (k, r) in rows.iter().enumerate() {
        if k > 0 {
            lines.push(String::new());
        }
        lines.extend(r.center(inner).lines);
    }
    let h = lines.len();
    if h <= 1 {
        let body = Bx {
            lines: if lines.is_empty() {
                vec![String::new()]
            } else {
                lines
            },
            base: 0,
        };
        return Ok(paren(body));
    }
    let lines = lines
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let (a, b) = match (i == 0, i + 1 == h) {
                (true, _) => ("/", "\\"),
                (_, true) => ("\\", "/"),
                _ => ("|", "|"),
            };
            format!("{a} {l}{} {b}", " ".repeat(inner - width(&l)))
        })
        .collect();
    Ok(Bx { lines, base: h / 2 })
}

/// Rename placeholder symbols (e.g. `zpp1z_` -> `#1`) in a parsed `Ast` before layout so box
/// widths reflect the `#1` label rather than the placeholder name.
fn rename_ast(ast: &mut Ast, renames: &HashMap<String, String>) {
    if renames.is_empty() {
        return;
    }
    let mut stack: Vec<&mut Ast> = vec![ast];
    while let Some(node) = stack.pop() {
        match node {
            Ast::Name(s) => {
                if let Some(new_name) = renames.get(s.as_str()) {
                    *s = new_name.clone();
                }
            }
            Ast::Num(_) => {}
            Ast::Call(_, args) => {
                for a in args.iter_mut() {
                    stack.push(a);
                }
            }
            Ast::Unary(_, x) | Ast::Postfix(x, _) => stack.push(x),
            Ast::Chain(first, rest) => {
                stack.push(first);
                for (_, x) in rest.iter_mut() {
                    stack.push(x);
                }
            }
            Ast::Matrix(rows) => {
                for r in rows.iter_mut() {
                    for x in r.iter_mut() {
                        stack.push(x);
                    }
                }
            }
        }
    }
}

struct AbbrevDagNode {
    expr: Expr,
    children: Vec<usize>,
}

fn is_abbrev_candidate(e: &Expr) -> bool {
    e.size() >= ABBREV_MIN_SIZE
        && matches!(
            e.node(),
            Node::Add(_) | Node::Mul(_) | Node::Pow(..) | Node::Fn(..)
        )
}

fn rebuild_expr(e: &Expr, child_ids: &[usize], replaced: &[Expr]) -> Expr {
    let kids = |ids: &[usize]| -> Vec<Expr> { ids.iter().map(|&c| replaced[c].clone()).collect() };
    match e.node() {
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_) => e.clone(),
        Node::Add(_) => Expr::from_node(Node::Add(kids(child_ids))),
        Node::Mul(_) => Expr::from_node(Node::Mul(kids(child_ids))),
        Node::Pow(..) => Expr::from_node(Node::Pow(
            replaced[child_ids[0]].clone(),
            replaced[child_ids[1]].clone(),
        )),
        Node::Fn(f, _) => Expr::from_node(Node::Fn(f.clone(), kids(child_ids))),
        Node::Rel(op, ..) => Expr::from_node(Node::Rel(
            *op,
            replaced[child_ids[0]].clone(),
            replaced[child_ids[1]].clone(),
        )),
        Node::Logic(op, _) => Expr::from_node(Node::Logic(*op, kids(child_ids))),
    }
}

struct AbbrevResult {
    rewritten: SymArray,
    defs: Vec<(String, Expr)>,
    renames: HashMap<String, String>,
}

/// Extract repeated non-trivial subexpressions (`size >= 5`, `uses >= 2`) from `s` into `#1`,
/// `#2`, ... placeholders.
fn extract_abbreviations(
    s: &SymArray,
    check: &dyn Fn() -> Result<(), SymError>,
) -> Result<AbbrevResult, SymError> {
    let mut nodes: Vec<AbbrevDagNode> = Vec::new();
    let mut index: HashMap<Expr, usize> = HashMap::new();
    let mut root_ids: Vec<usize> = Vec::with_capacity(s.data.len());
    let mut taken: HashSet<String> = HashSet::new();
    let mut stack: Vec<(Expr, bool)> = Vec::new();
    let mut steps = 0usize;

    for elem in s.data.iter() {
        if !index.contains_key(elem) {
            stack.push((elem.clone(), false));
            while let Some((e, expanded)) = stack.pop() {
                steps += 1;
                if steps.is_multiple_of(1024) {
                    check()?;
                }
                if index.contains_key(&e) {
                    continue;
                }
                if !expanded {
                    if let Node::Sym(name) = e.node() {
                        taken.insert(name.to_string());
                    }
                    let kids: Vec<Expr> = e.node().children().cloned().collect();
                    stack.push((e, true));
                    for c in kids.into_iter().rev() {
                        if !index.contains_key(&c) {
                            stack.push((c, false));
                        }
                    }
                } else {
                    let children: Vec<usize> = e.node().children().map(|c| index[c]).collect();
                    let id = nodes.len();
                    nodes.push(AbbrevDagNode {
                        expr: e.clone(),
                        children,
                    });
                    index.insert(e, id);
                }
            }
        }
        root_ids.push(index[elem]);
    }

    let n = nodes.len();
    let mut uses = vec![0usize; n];
    for &r in &root_ids {
        uses[r] = uses[r].saturating_add(1);
    }
    let mut hoist = vec![false; n];
    for id in (0..n).rev() {
        if id % 1024 == 0 {
            check()?;
        }
        let u = uses[id];
        if u == 0 {
            continue;
        }
        if u >= 2 && is_abbrev_candidate(&nodes[id].expr) {
            hoist[id] = true;
            for &c in &nodes[id].children {
                uses[c] = uses[c].saturating_add(1);
            }
        } else {
            for &c in &nodes[id].children {
                uses[c] = uses[c].saturating_add(u);
            }
        }
    }

    let mut replaced: Vec<Expr> = Vec::with_capacity(n);
    let mut defs: Vec<(String, Expr)> = Vec::new();
    let mut renames: HashMap<String, String> = HashMap::new();
    let mut next_ph = 1usize;
    let mut next_label = 1usize;
    for id in 0..n {
        if id % 1024 == 0 {
            check()?;
        }
        let node = &nodes[id];
        let rebuilt = rebuild_expr(&node.expr, &node.children, &replaced);
        if hoist[id] {
            let ph = loop {
                let cand = format!("zpp{next_ph}z_");
                next_ph += 1;
                if !taken.contains(&cand) {
                    taken.insert(cand.clone());
                    break cand;
                }
            };
            let label = format!("#{next_label}");
            next_label += 1;
            renames.insert(ph.clone(), label.clone());
            defs.push((label, rebuilt));
            replaced.push(Expr::sym(&ph));
        } else {
            replaced.push(rebuilt);
        }
    }

    let data: Vec<Expr> = root_ids.iter().map(|&r| replaced[r].clone()).collect();
    let rewritten = SymArray::from_vec(data, &s.dims)?;
    Ok(AbbrevResult {
        rewritten,
        defs,
        renames,
    })
}

fn render_array(
    s: &SymArray,
    fp_short: bool,
    renames: &HashMap<String, String>,
    check: &dyn Fn() -> Result<(), SymError>,
) -> Result<Vec<String>, SymError> {
    let boxes = s
        .data
        .iter()
        .map(|e| {
            check()?;
            let text = crate::print::render_matlab(e, fp_short);
            let mut ast = crate::parse::parse_display(&text)?;
            rename_ast(&mut ast, renames);
            layout(&ast, 0)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let b = if s.is_scalar() {
        boxes.into_iter().next().unwrap_or_else(|| Bx::text(""))
    } else if s.is_empty() {
        Bx::text("[]")
    } else {
        let r = s.dims.first().copied().unwrap_or(1);
        let c = s.numel() / r.max(1);
        let mut cells: Vec<Vec<Bx>> = (0..r).map(|_| Vec::with_capacity(c)).collect();
        for (k, b) in boxes.into_iter().enumerate() {
            cells[k % r].push(b);
        }
        check()?;
        matrix(cells)?
    };
    Ok(b.lines.iter().map(|l| l.trim_end().to_string()).collect())
}

fn lines_with_prefs(
    s: &SymArray,
    prefs: &Prefs,
    digits: u32,
    check: &dyn Fn() -> Result<(), SymError>,
) -> Result<Vec<String>, SymError> {
    let evaluated = if prefs.floating_point_output {
        let data: Vec<Expr> = s
            .data
            .iter()
            .map(|e| crate::print::fp_eval_for_display(e, digits))
            .collect();
        SymArray::from_vec(data, &s.dims)?
    } else {
        s.clone()
    };
    let empty_renames = HashMap::new();
    let base_lines = render_array(
        &evaluated,
        prefs.floating_point_output,
        &empty_renames,
        check,
    )?;
    let max_w = base_lines.iter().map(|l| width(l)).max().unwrap_or(0);
    if !prefs.abbreviate_output || max_w <= ABBREV_WIDTH {
        return Ok(base_lines);
    }

    let abbrev = extract_abbreviations(&evaluated, check)?;
    if abbrev.defs.is_empty() {
        return Ok(base_lines);
    }
    let mut out = render_array(
        &abbrev.rewritten,
        prefs.floating_point_output,
        &abbrev.renames,
        check,
    )?;
    out.push(String::new());
    out.push("where".into());
    for (label, def_expr) in &abbrev.defs {
        check()?;
        out.push(String::new());
        let text = crate::print::render_matlab(def_expr, prefs.floating_point_output);
        let mut ast = crate::parse::parse_display(&text)?;
        rename_ast(&mut ast, &abbrev.renames);
        let def_box = layout(&ast, 0)?;
        let entry = hcat(&[Bx::text(&format!("   {label} == ")), def_box]);
        out.extend(entry.lines.iter().map(|l| l.trim_end().to_string()));
    }
    Ok(out)
}

/// The lines of `pretty(s)`, trailing spaces removed.
pub fn pretty_lines(s: &SymArray) -> Result<Vec<String>, SymError> {
    lines_with_prefs(s, &Prefs::default(), crate::float::DEFAULT_DIGITS, &|| {
        Ok(())
    })
}

/// 2-D ASCII pretty-printed string of `a` honoring `sympref` display preferences.
pub fn pretty_with_prefs(a: &SymArray, prefs: &Prefs, digits: u32) -> Result<String, SymError> {
    Ok(lines_with_prefs(a, prefs, digits, &|| Ok(()))?.join("\n"))
}

/// 2-D ASCII pretty-printed string of `a` with default preferences.
pub fn pretty(a: &SymArray) -> Result<String, SymError> {
    pretty_with_prefs(a, &Prefs::default(), crate::float::DEFAULT_DIGITS)
}

/// `pretty(s)` registry entry: the text (lines then a newline) for the glue to print.
pub fn pretty_fn(args: &[crate::Arg], ctx: &crate::Context) -> Result<Vec<crate::Out>, SymError> {
    let [a] = args else {
        return Err(SymError::Invalid("pretty takes one argument.".into()));
    };
    let s = crate::funcs::to_sym(a, ctx)?;
    let mut t = lines_with_prefs(&s, &ctx.prefs, ctx.digits, &|| ctx.check_cancel())?.join("\n");
    t.push('\n');
    Ok(vec![crate::Arg::Text(t)])
}
