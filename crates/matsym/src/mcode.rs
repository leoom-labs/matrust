//! MATLAB code for sym expressions (matlabFunction) and equationsToMatrix (g1, stage 2; CSE in
//! p2, stage 5).
//!
//! Shapes from the public matlabFunction doc page: elementwise operators (`x.^2+y.^2`), no spaces,
//! `sqrt(...)` for square roots, numeric literals as doubles (`2.0`, `x./3.0`), `exp(1.0)`, `pi`,
//! `Inf`; vpa floats and integers beyond 2^53 print with 17 significant digits. The text comes from
//! the display printer (print.rs, so term order matches the display) on a rewritten tree, then one
//! token pass turns `*` `/` `^` into `.*` `./` `.^` and integer literals into doubles.
//! `optimize_code_list` performs bottom-up DAG common subexpression elimination (CSE), emitting
//! sequential temporary assignments (`t2`, `t3`, ...) that avoid collisions with user variables.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dashu_int::ops::BitTest;

use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{Expr, Func, Node, RelOp};
use crate::funcs::{Arg, Out, to_sym};
use crate::{Limits, SymError};

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Literal of a double with up to 17 significant digits (`2.0`, `1.5`, `1.0000000000000001e-1`).
pub fn f64_literal(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Inf".into() } else { "-Inf".into() };
    }
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{v:.1}");
    }
    let s = format!("{v:.16e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let mant = if mant.contains('.') {
        let m = mant.trim_end_matches('0');
        if m.ends_with('.') {
            format!("{m}0")
        } else {
            m.to_string()
        }
    } else {
        mant.to_string()
    };
    let exp: i32 = exp.parse().unwrap_or(0);
    if exp == 0 {
        mant
    } else if exp > 0 {
        format!("{mant}e+{exp}")
    } else {
        format!("{mant}e{exp}")
    }
}

/// Default maximum emitted code size in bytes (1 MiB) for a single code-generation call.
pub const DEFAULT_MAX_CODE_BYTES: usize = 1024 * 1024;

/// Identifiers introduced by lowering (reserved so generated temporaries and placeholder names
/// never shadow them).
const LOWERED_IDENTS: &[&str] = &[
    "feval", "isnan", "min", "max", "sqrt", "reshape", "Inf", "NaN", "pi", "true", "false", "exp",
];

/// Options controlling MATLAB code generation (`expr_code_with_opts`, `array_code_with_opts`,
/// `code_list_with_opts`, `optimize_code_list_with_opts`).
pub struct CodeOpts<'a> {
    /// Active `sympref('HeavisideAtOrigin')` value (default `1/2`).
    pub heaviside_at_origin: Expr,
    /// Cumulative byte budget across all emitted code strings (default `DEFAULT_MAX_CODE_BYTES`).
    pub max_bytes: usize,
    /// Optional cooperative cancellation flag checked throughout emission.
    pub cancel: Option<&'a AtomicBool>,
}

impl Default for CodeOpts<'_> {
    fn default() -> Self {
        Self {
            heaviside_at_origin: Expr::rational(1, 2),
            max_bytes: DEFAULT_MAX_CODE_BYTES,
            cancel: None,
        }
    }
}

impl<'a> CodeOpts<'a> {
    /// Build code-generation options inheriting `HeavisideAtOrigin` and cancellation from `ctx`.
    pub fn from_context(ctx: &'a Context) -> Self {
        Self {
            heaviside_at_origin: ctx.prefs.heaviside_at_origin.clone(),
            max_bytes: DEFAULT_MAX_CODE_BYTES,
            cancel: Some(&ctx.cancel),
        }
    }
}

/// Shared bounded, cancellable emission state carried across all recursive and multi-output
/// code generation calls.
struct EmitState<'a> {
    names: &'a HashMap<String, String>,
    lim: &'a Limits,
    heaviside_at_origin: &'a Expr,
    cancel: Option<&'a AtomicBool>,
    max_bytes: usize,
    bytes_used: usize,
    walk_nodes: usize,
    max_walk_nodes: usize,
    taken: HashSet<Arc<str>>,
    next_hole: usize,
    next_param: usize,
}

impl<'a> EmitState<'a> {
    fn new(names: &'a HashMap<String, String>, lim: &'a Limits, opts: &'a CodeOpts<'a>) -> Self {
        let mut taken: HashSet<Arc<str>> = LOWERED_IDENTS.iter().map(|&s| Arc::from(s)).collect();
        let mut idents = HashSet::new();
        for (k, v) in names {
            taken.insert(Arc::from(k.as_str()));
            collect_idents_from_text(v, &mut idents);
        }
        for id in idents {
            taken.insert(Arc::from(id.as_str()));
        }
        collect_expr_idents(&opts.heaviside_at_origin, &mut taken);
        Self {
            names,
            lim,
            heaviside_at_origin: &opts.heaviside_at_origin,
            cancel: opts.cancel,
            max_bytes: opts.max_bytes,
            bytes_used: 0,
            walk_nodes: 0,
            max_walk_nodes: opts.max_bytes.saturating_mul(2).clamp(256, 500_000),
            taken,
            next_hole: 0,
            next_param: 0,
        }
    }

    fn check_cancel(&self) -> Result<(), SymError> {
        if let Some(flag) = self.cancel
            && flag.load(Ordering::Relaxed)
        {
            return Err(SymError::Cancelled);
        }
        Ok(())
    }

    fn charge_bytes(&mut self, n: usize) -> Result<(), SymError> {
        self.bytes_used = self.bytes_used.saturating_add(n);
        if self.bytes_used > self.max_bytes {
            return Err(invalid(&format!(
                "Generated code exceeds the maximum size limit ({} bytes).",
                self.max_bytes
            )));
        }
        Ok(())
    }

    fn visit_node(&mut self) -> Result<(), SymError> {
        self.check_cancel()?;
        self.walk_nodes = self.walk_nodes.saturating_add(1);
        if self.walk_nodes > self.max_walk_nodes {
            return Err(invalid(&format!(
                "Generated code exceeds the maximum size limit ({} bytes).",
                self.max_bytes
            )));
        }
        Ok(())
    }

    fn fresh_hole_key(&mut self) -> String {
        loop {
            let k = format!("zmc{}z_", self.next_hole);
            self.next_hole += 1;
            if !self.taken.contains(k.as_str()) {
                self.taken.insert(Arc::from(k.as_str()));
                return k;
            }
        }
    }

    fn fresh_param(&mut self, prefix: &str) -> String {
        loop {
            let idx = self.next_param;
            self.next_param += 1;
            let name = if idx == 0 {
                format!("{prefix}_")
            } else {
                format!("{prefix}{idx}_")
            };
            if !self.taken.contains(name.as_str()) {
                self.taken.insert(Arc::from(name.as_str()));
                return name;
            }
        }
    }
}

/// Collect all symbol and function-call names in `e` in O(unique DAG nodes) time.
fn collect_expr_idents(e: &Expr, out: &mut HashSet<Arc<str>>) {
    let mut visited: HashSet<*const Node> = HashSet::new();
    let mut stack: Vec<&Expr> = vec![e];
    while let Some(x) = stack.pop() {
        let ptr = std::ptr::from_ref(x.node());
        if !visited.insert(ptr) {
            continue;
        }
        match x.node() {
            Node::Sym(s) => {
                out.insert(s.clone());
            }
            Node::Fn(f, args) => {
                out.insert(Arc::from(f.name()));
                stack.extend(args.iter());
            }
            n => stack.extend(n.children()),
        }
    }
}

enum Hole {
    /// Final literal text (variable mapping, double literal, boolean): emit verbatim without
    /// scanning for nested hole keys.
    Literal(String),
    /// Lowered template text (piecewise, heaviside, pulses): may reference earlier `zmcNz_` holes.
    Template(String),
}

/// Placeholders: generated symbol names mapped to their final code text. A generated name never
/// equals a symbol or callable name of the expression (`state.taken`), so `syms zmc0z_` stays
/// the user's variable.
struct Rewrite<'a, 'b> {
    state: &'a mut EmitState<'b>,
    holes: HashMap<String, Hole>,
}

/// True when `e` is proved finite in its emitted MATLAB double representation (cannot produce
/// `Inf`/`NaN` at runtime regardless of variable values).
fn is_finite_emitted_const(e: &Expr, lim: &Limits) -> bool {
    match e.node() {
        Node::Bool(_) | Node::Const(crate::expr::Const::Pi | crate::expr::Const::E) => true,
        Node::Num(_) => crate::convert::to_complex(e, lim)
            .is_ok_and(|(re, im)| re.is_finite() && im.is_finite()),
        _ => false,
    }
}

/// Emit one masked piecewise branch contribution.
///
/// When `v_expr` is not proved finite in its emitted representation (e.g. `1/x`, `log(x)`, `Inf`,
/// an exact integer like `10^400` that overflows double, or any variable expression that could
/// produce `Inf`/`NaN` on an untaken input), naive `mask .* val` poisons the sum via
/// `0 * Inf = NaN` or `0 * NaN = NaN`. Wrapping with `feval` computes:
/// - `min(m.*v, 0.0) + max(m.*v, 0.0)`: preserves all finite and `±Inf` values when `m` is true,
///   and collapses `0 * Inf = NaN` / `0 * NaN = NaN` to `0.0` when `m` is false (MATLAB `min`/`max`
///   ignore `NaN` when the other argument is finite `0.0`).
/// - `+ 0.0 ./ (~(m & isnan(v)))`: restores `NaN` when the *taken* branch (`m` true) genuinely
///   evaluates to `NaN`, and adds `0.0` otherwise.
fn masked_branch(mask: &str, v_expr: &Expr, v_code: &str, lim: &Limits) -> Option<String> {
    if v_expr.is_nan() {
        return Some(format!("0.0./(~({mask}))"));
    }
    if v_expr.is_zero() {
        return None;
    }
    if is_finite_emitted_const(v_expr, lim) {
        return Some(format!("{mask}.*({v_code})"));
    }
    Some(format!(
        "feval(@(m,v)min(m.*v,0.0)+max(m.*v,0.0)+0.0./(~(m&isnan(v))),{mask},({v_code}))"
    ))
}

/// Balanced binary tree of `min(...)` calls (`O(n)` size, `O(log n)` nesting depth).
fn balanced_min(items: &[String]) -> String {
    match items {
        [] => unreachable!("balanced_min requires at least one item"),
        [one] => one.clone(),
        _ => {
            let mid = items.len() / 2;
            format!(
                "min({},{})",
                balanced_min(&items[..mid]),
                balanced_min(&items[mid..])
            )
        }
    }
}

/// Shared elementwise `triangularPulse(a, b, c, u)` evaluation: handles ordinary (`a < b < c`),
/// degenerate (`a == b < c`, `a < b == c`, `a == b == c`), reversed (`a > b` or `b > c`), `±Inf`,
/// and `NaN` propagation without dividing by zero on inactive ramps.
const TRIANGULAR_PULSE_PREFIX: &str = "feval(@(a_,b_,c_,u_)(max((((a_<b_)&(b_<=c_)&(u_>a_)&(u_<b_)).*((u_-a_)./(max(b_-a_,0.0)+(~(a_<b_))))),0.0)+(u_==b_).*(0.5.*((a_<b_)&(b_<=c_))+0.5.*((a_<=b_)&(b_<c_)))+max((((a_<=b_)&(b_<c_)&(u_>b_)&(u_<c_)).*((c_-u_)./(max(c_-b_,0.0)+(~(b_<c_))))),0.0)+0.0./(~(isnan(a_)|isnan(b_)|isnan(c_)|isnan(u_))))";

impl Rewrite<'_, '_> {
    fn hole_literal(&mut self, text: String) -> Expr {
        let key = self.state.fresh_hole_key();
        self.holes.insert(key.clone(), Hole::Literal(text));
        Expr::sym(&key)
    }

    fn hole_template(&mut self, text: String) -> Expr {
        let key = self.state.fresh_hole_key();
        self.holes.insert(key.clone(), Hole::Template(text));
        Expr::sym(&key)
    }

    fn emit_shallow(&mut self, e: &Expr) -> Result<String, SymError> {
        self.state.check_cancel()?;
        let text = crate::print::to_matlab(e);
        tokens_to_code_shallow(&text, self.state)
    }

    fn number(&mut self, e: &Expr) -> Result<Expr, SymError> {
        let Some(n) = e.as_number() else {
            return Ok(e.clone());
        };
        // An integer beyond 2^53, or a rational with a numerator or denominator beyond the double
        // range, is emitted as its double value: `(10^350 + 1)/(10^350 + 3)` is `1.0`, not Inf/Inf.
        let big = if n.is_integer() {
            n.bits() > 53
        } else {
            [n.re.numerator().bit_len(), n.re.denominator().bit_len()]
                .into_iter()
                .chain([n.im.numerator().bit_len(), n.im.denominator().bit_len()])
                .any(|b| b > 1000)
        };
        if n.float.is_none() && !big {
            return Ok(e.clone());
        }
        let (re, im) = crate::convert::to_complex(e, self.state.lim)?;
        let text = if im == 0.0 {
            f64_literal(re)
        } else if re == 0.0 {
            format!("{}i", f64_literal(im))
        } else {
            let sign = if im < 0.0 { "-" } else { "+" };
            format!("{}{sign}{}i", f64_literal(re), f64_literal(im.abs()))
        };
        let text = if text.starts_with('-') || (re != 0.0 && im != 0.0) {
            format!("({text})")
        } else {
            text
        };
        Ok(self.hole_literal(text))
    }

    fn heaviside_code(&mut self, arg: &Expr, depth: usize) -> Result<String, SymError> {
        let uw = self.walk(arg, depth + 1)?;
        let uc = self.emit_shallow(&uw)?;
        let h0 = self.state.heaviside_at_origin.clone();
        if h0.is_nan() {
            return Ok(format!(
                "feval(@(u_)((u_>0.0)+0.0./(~(u_==0.0))+0.0./(~isnan(u_))),{uc})"
            ));
        }
        if let Ok((re, im)) = crate::convert::to_complex(&h0, self.state.lim) {
            if re.is_nan() || im.is_nan() {
                return Ok(format!(
                    "feval(@(u_)((u_>0.0)+0.0./(~(u_==0.0))+0.0./(~isnan(u_))),{uc})"
                ));
            }
            if im == 0.0 && re.is_finite() {
                let lit = if re == 0.5 {
                    "0.5".to_string()
                } else {
                    f64_literal(re)
                };
                let lit = if lit.starts_with('-') {
                    format!("({lit})")
                } else {
                    lit
                };
                return Ok(format!(
                    "feval(@(u_)((u_>0.0)+{lit}.*(u_==0.0)+0.0./(~isnan(u_))),{uc})"
                ));
            }
        }
        let h0_walked = self.walk(&h0, depth + 1)?;
        let h0_code = self.emit_shallow(&h0_walked)?;
        match masked_branch("(u_==0.0)", &h0, &h0_code, self.state.lim) {
            Some(origin_term) => Ok(format!(
                "feval(@(u_)((u_>0.0)+{origin_term}+0.0./(~isnan(u_))),{uc})"
            )),
            None => Ok(format!("feval(@(u_)((u_>0.0)+0.0./(~isnan(u_))),{uc})")),
        }
    }

    /// Linear-size piecewise emission: evaluates each condition `c_i` once into a balanced `min`
    /// selector `q` giving the smallest matching 1-based branch index (or `k + 1` when none match),
    /// then binds `q` in a single `feval` so branch masks are `O(1)` (`q == i.0`).
    fn piecewise_code(&mut self, args: &[Expr], depth: usize) -> Result<String, SymError> {
        let (branches, otherwise) = crate::piecewise::split_piecewise(args);
        if branches.is_empty() {
            return match otherwise {
                Some(ow) => {
                    let ow_w = self.walk(&ow, depth + 1)?;
                    self.emit_shallow(&ow_w)
                }
                None => Ok("NaN".into()),
            };
        }
        let k = branches.len();
        let mut conds = Vec::with_capacity(k);
        let mut vals = Vec::with_capacity(k);
        for (c, v) in &branches {
            let cw = self.walk(c, depth + 1)?;
            let vw = self.walk(v, depth + 1)?;
            conds.push(self.emit_shallow(&cw)?);
            vals.push(self.emit_shallow(&vw)?);
        }
        let q = self.state.fresh_param("q");
        let selectors: Vec<String> = conds
            .iter()
            .enumerate()
            .map(|(i, c)| format!("({}.0-{}.0.*({c}))", k + 1, k - i))
            .collect();
        let q_expr = balanced_min(&selectors);

        let mut terms: Vec<String> = Vec::with_capacity(k + 1);
        for (i, (_, v_orig)) in branches.iter().enumerate() {
            let mask = format!("({q}=={}.0)", i + 1);
            if let Some(term) = masked_branch(&mask, v_orig, &vals[i], self.state.lim) {
                terms.push(term);
            }
        }
        match otherwise {
            Some(ow) => {
                if ow.is_nan() {
                    terms.push(format!("0.0./({q}<={k}.0)"));
                } else if !ow.is_zero() {
                    let ow_w = self.walk(&ow, depth + 1)?;
                    let ow_code = self.emit_shallow(&ow_w)?;
                    let mask = format!("({q}=={}.0)", k + 1);
                    if let Some(term) = masked_branch(&mask, &ow, &ow_code, self.state.lim) {
                        terms.push(term);
                    }
                }
            }
            None => {
                // Default value when no branch matches is NaN: 0.0./(q<=k) gives 0 where
                // matched and NaN where unmatched, avoiding 0*NaN = NaN on matched branches.
                terms.push(format!("0.0./({q}<={k}.0)"));
            }
        }
        if terms.is_empty() {
            Ok("0.0".into())
        } else {
            Ok(format!("feval(@({q})({}),{q_expr})", terms.join("+")))
        }
    }

    fn walk(&mut self, e: &Expr, depth: usize) -> Result<Expr, SymError> {
        if depth > self.state.lim.max_depth {
            return Err(SymError::TooDeep {
                limit: self.state.lim.max_depth,
            });
        }
        self.state.visit_node()?;
        let kids = |me: &mut Self, v: &[Expr]| -> Result<Vec<Expr>, SymError> {
            v.iter().map(|c| me.walk(c, depth + 1)).collect()
        };
        Ok(match e.node() {
            Node::Num(_) => self.number(e)?,
            Node::Sym(s) => match self.state.names.get(&**s) {
                Some(t) => self.hole_literal(t.clone()),
                None => e.clone(),
            },
            Node::Const(_) => e.clone(),
            Node::Bool(b) => self.hole_literal(if *b { "true" } else { "false" }.into()),
            Node::Add(v) => Expr::from_node(Node::Add(kids(self, v)?)),
            Node::Mul(v) => Expr::from_node(Node::Mul(kids(self, v)?)),
            Node::Pow(b, x) => {
                let base = self.walk(b, depth + 1)?;
                let half = x.as_number().and_then(|n| {
                    if *n == crate::num::Number::rational(1, 2)? {
                        Some(1)
                    } else if *n == crate::num::Number::rational(-1, 2)? {
                        Some(-1)
                    } else {
                        None
                    }
                });
                match half {
                    Some(s) => {
                        let root =
                            Expr::from_node(Node::Fn(Func::Named(Arc::from("sqrt")), vec![base]));
                        if s > 0 {
                            root
                        } else {
                            Expr::from_node(Node::Pow(root, Expr::int(-1)))
                        }
                    }
                    None => {
                        let ex = self.walk(x, depth + 1)?;
                        Expr::from_node(Node::Pow(base, ex))
                    }
                }
            }
            Node::Fn(Func::Piecewise, v) => {
                let code = self.piecewise_code(v, depth)?;
                self.hole_template(code)
            }
            Node::Fn(Func::Heaviside, v) if v.len() == 1 => {
                let code = self.heaviside_code(&v[0], depth)?;
                self.hole_template(code)
            }
            Node::Fn(Func::KroneckerDelta, v) if v.len() == 1 || v.len() == 2 => {
                let mw = self.walk(&v[0], depth + 1)?;
                let m = self.emit_shallow(&mw)?;
                let n = if v.len() == 2 {
                    let nw = self.walk(&v[1], depth + 1)?;
                    self.emit_shallow(&nw)?
                } else {
                    "0.0".to_string()
                };
                self.hole_template(format!("((({m})==({n}))+0.0)"))
            }
            Node::Fn(Func::RectangularPulse, v) if v.len() == 1 || v.len() == 3 => {
                let code = if v.len() == 1 {
                    let uw = self.walk(&v[0], depth + 1)?;
                    let uc = self.emit_shallow(&uw)?;
                    format!(
                        "feval(@(u_)((((u_>-0.5)&(u_<0.5))+0.5.*((u_==-0.5)|(u_==0.5)))+0.0./(~isnan(u_))),{uc})"
                    )
                } else {
                    let aw = self.walk(&v[0], depth + 1)?;
                    let bw = self.walk(&v[1], depth + 1)?;
                    let uw = self.walk(&v[2], depth + 1)?;
                    let ac = self.emit_shallow(&aw)?;
                    let bc = self.emit_shallow(&bw)?;
                    let uc = self.emit_shallow(&uw)?;
                    format!(
                        "feval(@(a_,b_,u_)((((u_>a_)&(u_<b_))+0.5.*((u_==a_)|(u_==b_))).*(a_<b_)+0.0./(~(isnan(a_)|isnan(b_)|isnan(u_)))),{ac},{bc},{uc})"
                    )
                };
                self.hole_template(code)
            }
            Node::Fn(Func::TriangularPulse, v) if matches!(v.len(), 1 | 3 | 4) => {
                let code = match v.len() {
                    1 => {
                        let uw = self.walk(&v[0], depth + 1)?;
                        let uc = self.emit_shallow(&uw)?;
                        format!("{TRIANGULAR_PULSE_PREFIX},-1.0,0.0,1.0,{uc})")
                    }
                    3 => {
                        let aw = self.walk(&v[0], depth + 1)?;
                        let cw = self.walk(&v[1], depth + 1)?;
                        let uw = self.walk(&v[2], depth + 1)?;
                        let ac = self.emit_shallow(&aw)?;
                        let cc = self.emit_shallow(&cw)?;
                        let uc = self.emit_shallow(&uw)?;
                        format!(
                            "feval(@(a_,c_,u_){TRIANGULAR_PULSE_PREFIX},a_,0.5.*(a_+c_),c_,u_),{ac},{cc},{uc})"
                        )
                    }
                    _ => {
                        let aw = self.walk(&v[0], depth + 1)?;
                        let bw = self.walk(&v[1], depth + 1)?;
                        let cw = self.walk(&v[2], depth + 1)?;
                        let uw = self.walk(&v[3], depth + 1)?;
                        let ac = self.emit_shallow(&aw)?;
                        let bc = self.emit_shallow(&bw)?;
                        let cc = self.emit_shallow(&cw)?;
                        let uc = self.emit_shallow(&uw)?;
                        format!("{TRIANGULAR_PULSE_PREFIX},{ac},{bc},{cc},{uc})")
                    }
                };
                self.hole_template(code)
            }
            Node::Fn(f, v) => Expr::from_node(Node::Fn(f.clone(), kids(self, v)?)),
            Node::Rel(op, a, b) => {
                let a = self.walk(a, depth + 1)?;
                let b = self.walk(b, depth + 1)?;
                Expr::from_node(Node::Rel(*op, a, b))
            }
            Node::Logic(op, v) => Expr::from_node(Node::Logic(*op, kids(self, v)?)),
        })
    }
}

/// Display text -> elementwise MATLAB code (no spaces, `.*` `./` `.^`, double literals), leaving
/// hole placeholders (`zmcNz_`) unexpanded for the bounded final expansion pass.
fn tokens_to_code_shallow(text: &str, state: &EmitState<'_>) -> Result<String, SymError> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = ' ';
    let mut k = 0;
    while k < chars.len() {
        if k.is_multiple_of(256) {
            state.check_cancel()?;
        }
        let c = chars[k];
        if c.is_whitespace() {
            k += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = k;
            while k < chars.len() && (chars[k].is_ascii_alphanumeric() || chars[k] == '_') {
                k += 1;
            }
            let word: String = chars[start..k].iter().collect();
            out.push_str(match word.as_str() {
                "symtrue" => "true",
                "symfalse" => "false",
                w => w,
            });
            last = 'a';
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(k + 1).is_some_and(char::is_ascii_digit)) {
            let start = k;
            let mut plain = true;
            while k < chars.len() && chars[k].is_ascii_digit() {
                k += 1;
            }
            if k < chars.len() && chars[k] == '.' {
                plain = false;
                k += 1;
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
            }
            if k < chars.len() && (chars[k] == 'e' || chars[k] == 'E') {
                plain = false;
                k += 1;
                if k < chars.len() && (chars[k] == '+' || chars[k] == '-') {
                    k += 1;
                }
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
            }
            let digits: String = chars[start..k].iter().collect();
            out.push_str(&digits);
            if plain && last != '^' {
                out.push_str(".0");
            }
            if k < chars.len() && (chars[k] == 'i' || chars[k] == 'j') {
                out.push('i');
                k += 1;
            }
            last = '0';
            continue;
        }
        match c {
            '*' => out.push_str(".*"),
            '/' => out.push_str("./"),
            '^' => out.push_str(".^"),
            _ => out.push(c),
        }
        last = c;
        k += 1;
    }
    Ok(out)
}

/// Iteratively expand `zmcNz_` hole placeholders into final MATLAB code under `state`'s byte
/// budget and cooperative cancellation flag.
fn expand_holes(
    top: &str,
    holes: &HashMap<String, Hole>,
    state: &mut EmitState<'_>,
) -> Result<String, SymError> {
    let max_frames = state.lim.max_depth.saturating_mul(4).saturating_add(64);
    let mut out = String::new();
    let mut frames: Vec<(&str, usize)> = vec![(top, 0)];
    let mut iters = 0usize;
    'outer: while let Some((s, pos)) = frames.last_mut() {
        let bytes = s.as_bytes();
        while *pos < bytes.len() {
            iters += 1;
            if iters.is_multiple_of(256) {
                state.check_cancel()?;
            }
            let start = *pos;
            if bytes[start].is_ascii_alphabetic() || bytes[start] == b'_' {
                let mut end = start + 1;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                let ident = &s[start..end];
                *pos = end;
                if ident.starts_with("zmc")
                    && ident.ends_with("z_")
                    && let Some(hole) = holes.get(ident)
                {
                    match hole {
                        Hole::Literal(lit) => {
                            state.charge_bytes(lit.len())?;
                            out.push_str(lit);
                        }
                        Hole::Template(tmpl) => {
                            if frames.len() >= max_frames {
                                return Err(SymError::TooDeep {
                                    limit: state.lim.max_depth,
                                });
                            }
                            frames.push((tmpl.as_str(), 0));
                            continue 'outer;
                        }
                    }
                } else {
                    state.charge_bytes(ident.len())?;
                    out.push_str(ident);
                }
            } else {
                let mut end = start + 1;
                while end < bytes.len() && !(bytes[end].is_ascii_alphabetic() || bytes[end] == b'_')
                {
                    end += 1;
                }
                let chunk = &s[start..end];
                *pos = end;
                state.charge_bytes(chunk.len())?;
                out.push_str(chunk);
            }
        }
        frames.pop();
    }
    Ok(out)
}

fn expr_code_with_state(e: &Expr, state: &mut EmitState<'_>) -> Result<String, SymError> {
    state.check_cancel()?;
    let (top, holes) = {
        let mut rw = Rewrite {
            state,
            holes: HashMap::new(),
        };
        let r = rw.walk(e, 0)?;
        let top = rw.emit_shallow(&r)?;
        (top, rw.holes)
    };
    expand_holes(&top, &holes, state)
}

fn array_code_with_state(a: &SymArray, state: &mut EmitState<'_>) -> Result<String, SymError> {
    state.check_cancel()?;
    if a.is_scalar() {
        return expr_code_with_state(&a.data[0], state);
    }
    if a.is_empty() {
        state.charge_bytes(2)?;
        return Ok("[]".into());
    }
    let mut parts: Vec<String> = Vec::with_capacity(a.data.len());
    for e in a.data.iter() {
        parts.push(expr_code_with_state(e, state)?);
    }
    if a.dims.len() == 2 && a.dims[0] == 1 {
        state.charge_bytes(2 + parts.len().saturating_sub(1))?;
        return Ok(format!("[{}]", parts.join(",")));
    }
    if a.dims.len() == 2 && a.dims[1] == 1 {
        state.charge_bytes(2 + parts.len().saturating_sub(1))?;
        return Ok(format!("[{}]", parts.join(";")));
    }
    let d: Vec<String> = a.dims.iter().map(|v| v.to_string()).collect();
    let d_str = d.join(",");
    state.charge_bytes("reshape([],)".len() + 2 + parts.len().saturating_sub(1) + d_str.len())?;
    Ok(format!("reshape([{}],[{d_str}])", parts.join(",")))
}

/// MATLAB code of one expression using explicit options (`HeavisideAtOrigin`, byte budget, cancel).
pub fn expr_code_with_opts(
    e: &Expr,
    names: &HashMap<String, String>,
    lim: &Limits,
    opts: &CodeOpts<'_>,
) -> Result<String, SymError> {
    let mut state = EmitState::new(names, lim, opts);
    collect_expr_idents(e, &mut state.taken);
    expr_code_with_state(e, &mut state)
}

/// MATLAB code of one expression; `names` replaces variables by code text (`in2(:,1)`).
pub fn expr_code(
    e: &Expr,
    names: &HashMap<String, String>,
    lim: &Limits,
) -> Result<String, SymError> {
    expr_code_with_opts(e, names, lim, &CodeOpts::default())
}

/// Code of an array using explicit options (`HeavisideAtOrigin`, byte budget, cancel).
pub fn array_code_with_opts(
    a: &SymArray,
    names: &HashMap<String, String>,
    lim: &Limits,
    opts: &CodeOpts<'_>,
) -> Result<String, SymError> {
    let mut state = EmitState::new(names, lim, opts);
    for e in a.data.iter() {
        collect_expr_idents(e, &mut state.taken);
    }
    array_code_with_state(a, &mut state)
}

/// Code of an array: scalar `e`, row `[a,b]`, column `[a;b]`, else `reshape([...],[r,c])`.
pub fn array_code(
    a: &SymArray,
    names: &HashMap<String, String>,
    lim: &Limits,
) -> Result<String, SymError> {
    array_code_with_opts(a, names, lim, &CodeOpts::default())
}

/// Index text for element `k` (0-based) of a vector or matrix argument named `arg`.
pub fn element_ref(arg: &str, dims: &[usize], k: usize) -> String {
    if dims.len() == 2 && dims[0] == 1 {
        format!("{arg}(:,{})", k + 1)
    } else if dims.len() == 2 && dims[1] == 1 {
        format!("{arg}({},:)", k + 1)
    } else {
        format!("{arg}({})", k + 1)
    }
}

/// `dd-Mon-yyyy HH:MM:SS` (UTC) of a Unix time, for the generated file header.
pub fn date_text(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    const MON: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{d:02}-{}-{y} {:02}:{:02}:{:02}",
        MON[(m - 1) as usize],
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

/// Text of a generated function file (matlabFunction doc page layout, unoptimized).
pub fn function_file(
    name: &str,
    outputs: &[String],
    inputs: &[String],
    prelude: &[String],
    bodies: &[String],
    date: &str,
) -> String {
    let outs = if outputs.len() == 1 {
        outputs[0].clone()
    } else {
        format!("[{}]", outputs.join(","))
    };
    let sig_out = if outputs.is_empty() {
        String::new()
    } else {
        format!("{outs} = ")
    };
    let ins = inputs.join(",");
    let mut s = format!("function {sig_out}{name}({ins})\n");
    s.push_str(&format!("%{}\n", name.to_uppercase()));
    s.push_str(&format!(
        "%    {}{}({})\n",
        sig_out.to_uppercase(),
        name.to_uppercase(),
        ins.to_uppercase()
    ));
    s.push('\n');
    s.push_str("%    This function was generated by the MatRust symbolic engine.\n");
    s.push_str(&format!("%    {date}\n"));
    s.push('\n');
    for p in prelude {
        s.push_str(p);
        s.push('\n');
    }
    for (o, b) in outputs.iter().zip(bodies) {
        s.push_str(&format!("{o} = {b};\n"));
    }
    s.push_str("end\n");
    s
}

/// Element limit of a sym array (array.rs `SymArray::zeros`).
const MAX_MATRIX_ELEMENTS: usize = 100_000_000;

fn has_symbol(e: &Expr, names: &[Arc<str>]) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        match x.node() {
            Node::Sym(s) if names.iter().any(|n| n == s) => return true,
            n => stack.extend(n.children().cloned()),
        }
    }
    false
}

/// `[A, b] = equationsToMatrix(eqns, vars)`: A*vars.' = b for a linear system (doc page);
/// `A = equationsToMatrix(...)` returns A only.
pub fn equations_to_matrix_fn(
    args: &[Arg],
    nargout: usize,
    ctx: &mut Context,
) -> Result<Vec<Out>, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let eqs = to_sym(&args[0], ctx)?;
    let mut vars: Vec<Expr> = Vec::new();
    for a in &args[1..] {
        match a {
            Arg::List(items) => {
                for it in items {
                    vars.extend(to_sym(it, ctx)?.data.iter().cloned());
                }
            }
            other => vars.extend(to_sym(other, ctx)?.data.iter().cloned()),
        }
    }
    if args.len() == 1 {
        let mut all: Vec<Arc<str>> = eqs.data.iter().flat_map(crate::assume::symbols).collect();
        all.sort();
        all.dedup();
        vars = all.iter().map(|n| Expr::sym(n)).collect();
    }
    let mut names: Vec<Arc<str>> = Vec::with_capacity(vars.len());
    for v in &vars {
        match v.node() {
            Node::Sym(s) => names.push(s.clone()),
            _ => {
                return Err(invalid(
                    "Second argument must be a vector of symbolic variables.",
                ));
            }
        }
    }
    let lim = ctx.limits.clone();
    let n = eqs.numel();
    let m = names.len();
    // the array element limit (array.rs `SymArray::zeros`), checked before allocating
    n.checked_mul(m)
        .filter(|&k| k <= MAX_MATRIX_ELEMENTS)
        .ok_or_else(|| invalid("Requested array exceeds the maximum size."))?;
    let mut a_data = vec![Expr::int(0); n * m];
    let mut b_data = Vec::with_capacity(n);
    let zeros = SymArray::from_vec(vec![Expr::int(0); m], &[1, m])?;
    let var_row = SymArray::from_vec(vars.clone(), &[1, m])?;
    for (i, eq) in eqs.data.iter().enumerate() {
        ctx.check_cancel()?;
        let e = match eq.node() {
            Node::Rel(RelOp::Eq, l, r) => crate::expr::try_sub(l, r, &lim)?,
            Node::Rel(..) | Node::Logic(..) | Node::Bool(_) => {
                return Err(invalid(
                    "Equations must be symbolic equations or expressions.",
                ));
            }
            _ => eq.clone(),
        };
        let opts = crate::poly::ExpandOpts {
            arithmetic_only: true,
            ignore_analytic: false,
        };
        let e = crate::poly::expand_expr(&e, opts, ctx)?;
        for (j, v) in names.iter().enumerate() {
            ctx.check_cancel()?;
            let c = crate::diff::derivative(&e, v, ctx)?;
            if has_symbol(&c, &names) {
                return Err(invalid(
                    "Unable to convert to matrix form because the system does not seem to be linear.",
                ));
            }
            a_data[i + j * n] = c;
        }
        let at0 = if m == 0 {
            SymArray::scalar(e.clone())
        } else {
            crate::subs::subs(
                &[
                    Arg::Sym(SymArray::scalar(e.clone())),
                    Arg::Sym(var_row.clone()),
                    Arg::Sym(zeros.clone()),
                ],
                ctx,
            )?
        };
        let c0 = at0.data.first().cloned().unwrap_or_else(|| Expr::int(0));
        // A zero derivative does not prove linearity (floor/ceil/round/fix/mod differentiate to
        // a constant): the residual e - (A(i,:)*vars + c0) must be free of the variables.
        let mut lin = c0.clone();
        for (j, v) in vars.iter().enumerate() {
            if j % 256 == 255 {
                ctx.check_cancel()?;
            }
            let t = crate::expr::try_mul(&a_data[i + j * n], v, &lim)?;
            lin = crate::expr::try_add(&lin, &t, &lim)?;
        }
        let res = crate::expr::try_sub(&e, &lin, &lim)?;
        let res = crate::poly::expand_expr(&res, opts, ctx)?;
        if !res.is_zero() && has_symbol(&res, &names) {
            return Err(invalid(
                "Unable to convert to matrix form because the system does not seem to be linear.",
            ));
        }
        b_data.push(crate::expr::neg(&c0));
    }
    let a = SymArray::from_vec(a_data, &[n, m])?;
    let b = SymArray::from_vec(b_data, &[n, 1])?;
    if nargout <= 1 {
        return Ok(vec![Arg::Sym(a)]);
    }
    Ok(vec![Arg::Sym(a), Arg::Sym(b)])
}

/// Result of `optimize_code_list`: ordered temporary assignments `(var, rhs)` (`t2`, `t3`, ...)
/// followed by the rewritten output expression strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptimizedCode {
    pub temps: Vec<(String, String)>,
    pub outputs: Vec<String>,
}

/// Text of a generated function file with CSE temporaries emitted before output assignments
/// (matlabFunction doc page `'Optimize', true` layout).
pub fn function_file_optimized(
    name: &str,
    outputs: &[String],
    inputs: &[String],
    prelude: &[String],
    code: &OptimizedCode,
    date: &str,
) -> String {
    let mut all_prelude = Vec::with_capacity(prelude.len() + code.temps.len());
    all_prelude.extend(prelude.iter().cloned());
    for (var, rhs) in &code.temps {
        all_prelude.push(format!("{var} = {rhs};"));
    }
    function_file(name, outputs, inputs, &all_prelude, &code.outputs, date)
}

struct DagNode {
    expr: Expr,
    children: Vec<usize>,
}

fn is_leaf(e: &Expr) -> bool {
    matches!(
        e.node(),
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_)
    )
}

fn is_cse_candidate(e: &Expr, only_as_root: bool) -> bool {
    match e.node() {
        Node::Fn(..) | Node::Add(_) => true,
        Node::Mul(v) => {
            // Skip trivial `-leaf` (unary negation of a single symbol or constant).
            !(v.len() == 2
                && v[0]
                    .as_number()
                    .is_some_and(crate::num::Number::is_minus_one)
                && is_leaf(&v[1]))
        }
        Node::Pow(b, x) => {
            // Skip trivial `1/leaf` unless appearing repeatedly inside larger expressions.
            if is_leaf(b) && x.as_number().is_some_and(crate::num::Number::is_minus_one) {
                !only_as_root
            } else {
                true
            }
        }
        _ => false,
    }
}

fn rebuild_with_children(e: &Expr, child_ids: &[usize], replaced: &[Expr]) -> Expr {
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

fn collect_idents_from_text(s: &str, out: &mut HashSet<String>) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.insert(s[start..i].to_string());
        } else {
            i += 1;
        }
    }
}

fn alloc_temp(forbidden: &mut HashSet<String>, next_idx: &mut usize) -> String {
    loop {
        let name = format!("t{}", *next_idx);
        *next_idx += 1;
        if !forbidden.contains(&name) {
            forbidden.insert(name.clone());
            return name;
        }
    }
}

/// Bottom-up DAG common subexpression elimination (CSE) across all elements of `exprs` using
/// explicit code-generation options (`HeavisideAtOrigin`, byte budget, cancellation).
///
/// Emits sequential temporaries `t2`, `t3`, ... skipping any identifier in `taken`, `names`,
/// free symbols, callable function names (including `Func::Named`), and lowered helper names.
pub fn optimize_code_list_with_opts(
    exprs: &[SymArray],
    names: &HashMap<String, String>,
    taken: &HashSet<String>,
    lim: &Limits,
    opts: &CodeOpts<'_>,
) -> Result<OptimizedCode, SymError> {
    let check_cancel = || -> Result<(), SymError> {
        if let Some(flag) = opts.cancel
            && flag.load(Ordering::Relaxed)
        {
            return Err(SymError::Cancelled);
        }
        Ok(())
    };
    check_cancel()?;

    // Collect all forbidden variable names so generated `t2`, `t3`, ... never collide with
    // inputs, outputs, free symbols, callable heads, or identifiers introduced by lowering.
    let mut forbidden: HashSet<String> = taken.clone();
    for &id in LOWERED_IDENTS {
        forbidden.insert(id.to_string());
    }
    for (k, v) in names {
        forbidden.insert(k.clone());
        collect_idents_from_text(v, &mut forbidden);
    }
    {
        let mut h0_idents = HashSet::new();
        collect_expr_idents(&opts.heaviside_at_origin, &mut h0_idents);
        for id in h0_idents {
            forbidden.insert(id.to_string());
        }
    }

    // Step 1: Iterative post-order DAG construction across all elements of all arrays.
    let mut nodes: Vec<DagNode> = Vec::new();
    let mut index: HashMap<Expr, usize> = HashMap::new();
    let mut root_ids: Vec<Vec<usize>> = Vec::with_capacity(exprs.len());
    let mut stack: Vec<(Expr, bool)> = Vec::new();
    let mut steps = 0usize;

    for arr in exprs {
        let mut arr_roots = Vec::with_capacity(arr.data.len());
        for elem in arr.data.iter() {
            if !index.contains_key(elem) {
                stack.push((elem.clone(), false));
                while let Some((e, expanded)) = stack.pop() {
                    steps += 1;
                    if steps.is_multiple_of(1024) {
                        check_cancel()?;
                    }
                    if index.contains_key(&e) {
                        continue;
                    }
                    if !expanded {
                        match e.node() {
                            Node::Sym(s) => {
                                forbidden.insert(s.to_string());
                            }
                            Node::Fn(f, _) => {
                                forbidden.insert(f.name().to_string());
                            }
                            _ => {}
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
                        if nodes.len() >= lim.max_nodes {
                            return Err(SymError::TooManyNodes {
                                limit: lim.max_nodes,
                            });
                        }
                        let id = nodes.len();
                        nodes.push(DagNode {
                            expr: e.clone(),
                            children,
                        });
                        index.insert(e, id);
                    }
                }
            }
            arr_roots.push(index[elem]);
        }
        root_ids.push(arr_roots);
    }

    // Step 2: Reverse-topological effective use count propagation.
    // A hoisted node emits once, so it contributes 1 (not `uses[id]`) to each child's use count;
    // this prevents hoisting single-use subexpressions that only appear inside a larger hoisted
    // expression (matching SymPy `sp.cse` / MATLAB `matlabFunction(..., 'Optimize', true)`).
    let n = nodes.len();
    let mut uses = vec![0usize; n];
    let mut has_parent = vec![false; n];
    for arr_roots in &root_ids {
        for &r in arr_roots {
            uses[r] = uses[r].saturating_add(1);
        }
    }
    for node in &nodes {
        for &c in &node.children {
            has_parent[c] = true;
        }
    }
    let mut hoist = vec![false; n];
    for id in (0..n).rev() {
        if id.is_multiple_of(1024) {
            check_cancel()?;
        }
        let u = uses[id];
        if u == 0 {
            continue;
        }
        let only_as_root = !has_parent[id];
        if u >= 2 && is_cse_candidate(&nodes[id].expr, only_as_root) {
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

    // Step 3: Forward-topological replacement and bounded MATLAB code emission.
    let mut state = EmitState::new(names, lim, opts);
    for f in &forbidden {
        state.taken.insert(Arc::from(f.as_str()));
    }
    let mut replaced: Vec<Expr> = Vec::with_capacity(n);
    let mut temps: Vec<(String, String)> = Vec::new();
    let mut next_idx = 2usize;
    for id in 0..n {
        if id.is_multiple_of(1024) {
            state.check_cancel()?;
        }
        let node = &nodes[id];
        let rebuilt = rebuild_with_children(&node.expr, &node.children, &replaced);
        if hoist[id] {
            let var = alloc_temp(&mut forbidden, &mut next_idx);
            state.taken.insert(Arc::from(var.as_str()));
            let rhs = expr_code_with_state(&rebuilt, &mut state)?;
            collect_idents_from_text(&rhs, &mut forbidden);
            temps.push((var.clone(), rhs));
            replaced.push(Expr::sym(&var));
        } else {
            replaced.push(rebuilt);
        }
    }

    let mut outputs = Vec::with_capacity(exprs.len());
    for (arr, arr_roots) in exprs.iter().zip(&root_ids) {
        state.check_cancel()?;
        let data: Vec<Expr> = arr_roots.iter().map(|&r| replaced[r].clone()).collect();
        let rewritten = SymArray::from_vec(data, &arr.dims)?;
        outputs.push(array_code_with_state(&rewritten, &mut state)?);
    }

    Ok(OptimizedCode { temps, outputs })
}

/// Bottom-up DAG common subexpression elimination (CSE) across all elements of `exprs`.
///
/// Emits sequential temporaries `t2`, `t3`, ... skipping any identifier in `taken`, `names`, or
/// free symbols / callables of `exprs`. Respects `lim.max_nodes` and `cancel`.
pub fn optimize_code_list(
    exprs: &[SymArray],
    names: &HashMap<String, String>,
    taken: &HashSet<String>,
    lim: &Limits,
    cancel: &AtomicBool,
) -> Result<OptimizedCode, SymError> {
    let opts = CodeOpts {
        cancel: Some(cancel),
        ..CodeOpts::default()
    };
    optimize_code_list_with_opts(exprs, names, taken, lim, &opts)
}

/// Code of each expression in `exprs` under one shared bounded, cancellable emission context.
pub fn code_list_with_opts(
    exprs: &[SymArray],
    names: &HashMap<String, String>,
    lim: &Limits,
    opts: &CodeOpts<'_>,
) -> Result<Vec<String>, SymError> {
    let mut state = EmitState::new(names, lim, opts);
    for arr in exprs {
        for e in arr.data.iter() {
            collect_expr_idents(e, &mut state.taken);
        }
    }
    exprs
        .iter()
        .map(|a| array_code_with_state(a, &mut state))
        .collect()
}

/// `matlabFunctionCode(f, names...)`-free helper for the glue: code of each expression with
/// `names` replacing variables. Exposed so the glue never prints sym itself.
pub fn code_list(
    exprs: &[SymArray],
    names: &HashMap<String, String>,
    lim: &Limits,
) -> Result<Vec<String>, SymError> {
    code_list_with_opts(exprs, names, lim, &CodeOpts::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval_str;

    fn code(src: &str) -> String {
        let mut ctx = Context::default();
        let a = eval_str(src, &mut ctx).unwrap();
        array_code(&a, &HashMap::new(), &Limits::default()).unwrap()
    }

    #[test]
    fn literals() {
        assert_eq!(f64_literal(2.0), "2.0");
        assert_eq!(f64_literal(-3.0), "-3.0");
        assert_eq!(f64_literal(1.5), "1.5");
        assert_eq!(f64_literal(0.1), "1.0000000000000001e-1");
        assert_eq!(f64_literal(1e20), "1.0e+20");
        assert_eq!(f64_literal(f64::INFINITY), "Inf");
        assert_eq!(f64_literal(f64::NAN), "NaN");
    }

    #[test]
    fn doc_shapes() {
        assert_eq!(code("sqrt(x^2 + y^2)"), "sqrt(x.^2+y.^2)");
        assert_eq!(code("x/3"), "x./3.0");
        assert_eq!(code("x^3"), "x.^3");
        assert_eq!(code("pi*x"), "pi.*x");
        assert_eq!(code("1/sqrt(x)"), "1.0./sqrt(x)");
        assert_eq!(code("[x, y]"), "[x,y]");
        assert_eq!(code("[x; y]"), "[x;y]");
    }

    #[test]
    fn vector_element_refs() {
        assert_eq!(element_ref("in2", &[1, 3], 1), "in2(:,2)");
        assert_eq!(element_ref("in1", &[3, 1], 0), "in1(1,:)");
        assert_eq!(element_ref("in1", &[2, 2], 3), "in1(4)");
        let mut ctx = Context::default();
        let a = eval_str("t*x + y", &mut ctx).unwrap();
        let mut names = HashMap::new();
        names.insert("x".to_string(), "in2(:,1)".to_string());
        names.insert("y".to_string(), "in2(:,2)".to_string());
        let c = array_code(&a, &names, &Limits::default()).unwrap();
        assert!(c.contains("t.*in2(:,1)") && c.contains("in2(:,2)"), "{c}");
    }

    #[test]
    fn date_header() {
        assert_eq!(date_text(0), "01-Jan-1970 00:00:00");
        // 2019-09-01 10:15:35 UTC = 1567332935
        assert_eq!(date_text(1_567_332_935), "01-Sep-2019 10:15:35");
    }

    #[test]
    fn file_layout() {
        let t = function_file(
            "myfile",
            &["r".into()],
            &["x".into(), "y".into()],
            &[],
            &["x+y".into()],
            "01-Sep-2019 10:15:35",
        );
        assert!(t.starts_with("function r = myfile(x,y)\n%MYFILE\n%    R = MYFILE(X,Y)\n\n"));
        assert!(t.ends_with("\nr = x+y;\nend\n"));
    }

    #[test]
    fn equations_to_matrix_linear_and_errors() {
        let mut ctx = Context::default();
        let eqs = eval_str(
            "[x + y - 2*z == 0, x + y + z == 1, 2*y - z == -5]",
            &mut ctx,
        )
        .unwrap();
        let vars = eval_str("[x, y, z]", &mut ctx).unwrap();
        let out =
            equations_to_matrix_fn(&[Arg::Sym(eqs), Arg::Sym(vars.clone())], 2, &mut ctx).unwrap();
        let Arg::Sym(a) = &out[0] else { panic!() };
        let Arg::Sym(b) = &out[1] else { panic!() };
        let a_text: Vec<String> = a.data.iter().map(crate::to_matlab).collect();
        assert_eq!(a_text, ["1", "1", "0", "1", "1", "2", "-2", "1", "-1"]);
        let b_text: Vec<String> = b.data.iter().map(crate::to_matlab).collect();
        assert_eq!(b_text, ["0", "1", "-5"]);
        let bad = eval_str("[x^2 + y == 1, x - y == 0]", &mut ctx).unwrap();
        let e = equations_to_matrix_fn(&[Arg::Sym(bad), Arg::Sym(vars)], 2, &mut ctx);
        assert!(e.unwrap_err().to_string().contains("linear"));
    }
}
