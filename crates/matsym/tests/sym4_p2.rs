//! Stage-5 piece p2 tests: `matlabFunction` CSE (`optimize_code_list`, `function_file_optimized`),
//! `piecewise` Inf/NaN-safe mcode emission (t1 follow-up), `sympref` `FloatingPointOutput` &
//! `AbbreviateOutput` (`to_matlab_with_prefs`, `array_rows_with_prefs`), and `pretty` /
//! `pretty_with_prefs` 2-D `piecewise` layout + `#1`/`#2` abbreviations.
//!
//! Reference sources (clean room, never MATLAB):
//! - SymPy 1.14 via `tool/ref-python.sh` for all numerical evaluation targets and CSE structure.
//! - Public MathWorks doc pages (`matlabFunction`, `sympref`, `pretty`, `piecewise`) for printed
//!   shapes (`0.3333`, `3.1416`, `1.5708`, `1.4142`, `t2`/`t3`, `#1 == ...`, `where`).

#![allow(clippy::excessive_precision)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use matsym::mcode::{
    array_code, code_list, element_ref, expr_code, function_file_optimized, optimize_code_list,
};
use matsym::pretty::{pretty, pretty_lines, pretty_with_prefs};
use matsym::print::{array_rows_with_prefs, to_matlab_with_prefs};
use matsym::symfun::Prefs;
use matsym::{Context, Limits, SymArray, SymError, array_rows, eval_str, to_matlab};

fn ev(src: &str) -> SymArray {
    let mut ctx = Context::default();
    eval_str(src, &mut ctx).unwrap_or_else(|e| panic!("eval_str({src:?}) failed: {e}"))
}

fn ev_expr(src: &str) -> matsym::Expr {
    ev(src).data[0].clone()
}

fn assert_close(got: f64, want: f64, ctx: &str) {
    if want.is_nan() {
        assert!(got.is_nan(), "{ctx}: expected NaN, got {got}");
        return;
    }
    if want.is_infinite() {
        assert!(
            got.is_infinite() && got.signum() == want.signum(),
            "{ctx}: expected {want}, got {got}"
        );
        return;
    }
    let scale = want.abs().max(1.0);
    let err = (got - want).abs();
    assert!(
        err <= 1e-12 * scale,
        "{ctx}: got {got:.16e}, want {want:.16e} (err={err:.3e})"
    );
}

// ---- Minimal numeric MATLAB expression evaluator for testing generated mcode ----
// Evaluates scalar MATLAB code emitted by `mcode.rs` (elementwise ops `.*`, `./`, `.^`,
// comparisons, `&`, `|`, `~`, `feval(@(m,v)..., arg1, arg2)`, `min`, `max`, `isnan`, trig/exp/
// log/sqrt/erf/erfc/gamma) so tests execute the actual generated code at real f64 points.

struct MParser<'a> {
    s: &'a [u8],
    i: usize,
    env: &'a HashMap<String, f64>,
}

impl<'a> MParser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.s.get(self.i).copied()
    }
    fn starts_with(&mut self, lit: &str) -> bool {
        self.skip_ws();
        self.s[self.i..].starts_with(lit.as_bytes())
    }
    fn eat(&mut self, lit: &str) -> bool {
        if self.starts_with(lit) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }
    fn parse_expr(&mut self) -> f64 {
        self.parse_or()
    }
    fn parse_or(&mut self) -> f64 {
        let mut v = self.parse_and();
        while self.eat("|") {
            let r = self.parse_and();
            v = if (v != 0.0) || (r != 0.0) { 1.0 } else { 0.0 };
        }
        v
    }
    fn parse_and(&mut self) -> f64 {
        let mut v = self.parse_rel();
        while self.eat("&") {
            let r = self.parse_rel();
            v = if (v != 0.0) && (r != 0.0) { 1.0 } else { 0.0 };
        }
        v
    }
    fn parse_rel(&mut self) -> f64 {
        let mut v = self.parse_add();
        loop {
            if self.eat("==") {
                let r = self.parse_add();
                v = if v == r { 1.0 } else { 0.0 };
            } else if self.eat("~=") {
                let r = self.parse_add();
                v = if v != r { 1.0 } else { 0.0 };
            } else if self.eat("<=") {
                let r = self.parse_add();
                v = if v <= r { 1.0 } else { 0.0 };
            } else if self.eat(">=") {
                let r = self.parse_add();
                v = if v >= r { 1.0 } else { 0.0 };
            } else if self.eat("<") {
                let r = self.parse_add();
                v = if v < r { 1.0 } else { 0.0 };
            } else if self.eat(">") {
                let r = self.parse_add();
                v = if v > r { 1.0 } else { 0.0 };
            } else {
                break;
            }
        }
        v
    }
    fn parse_add(&mut self) -> f64 {
        let mut v = self.parse_mul();
        loop {
            if self.eat("+") {
                v += self.parse_mul();
            } else if self.eat("-") {
                v -= self.parse_mul();
            } else {
                break;
            }
        }
        v
    }
    fn parse_mul(&mut self) -> f64 {
        let mut v = self.parse_unary();
        loop {
            if self.eat(".*") || self.eat("*") {
                v *= self.parse_unary();
            } else if self.eat("./") || self.eat("/") {
                v /= self.parse_unary();
            } else {
                break;
            }
        }
        v
    }
    fn parse_unary(&mut self) -> f64 {
        if self.eat("+") {
            return self.parse_unary();
        }
        if self.eat("-") {
            return -self.parse_unary();
        }
        if self.eat("~") {
            let v = self.parse_unary();
            return if v == 0.0 { 1.0 } else { 0.0 };
        }
        self.parse_pow()
    }
    fn parse_pow(&mut self) -> f64 {
        let mut v = self.parse_atom();
        while self.eat(".^") || self.eat("^") {
            let e = self.parse_unary();
            v = v.powf(e);
        }
        v
    }
    fn read_balanced_until(&mut self, stop: u8) -> String {
        let start = self.i;
        let mut depth = 0usize;
        while self.i < self.s.len() {
            let b = self.s[self.i];
            if b == b'(' || b == b'[' {
                depth += 1;
            } else if b == b')' || b == b']' {
                if depth == 0 && b == stop {
                    break;
                }
                depth -= 1;
            } else if depth == 0 && b == stop {
                break;
            }
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).to_string()
    }
    fn parse_atom(&mut self) -> f64 {
        if self.eat("(") {
            let v = self.parse_expr();
            assert!(self.eat(")"), "expected ')' in {:?}", self.rest());
            return v;
        }
        if let Some(b) = self.peek()
            && (b.is_ascii_digit() || b == b'.')
        {
            let start = self.i;
            while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                self.i += 1;
            }
            if self.i < self.s.len() && self.s[self.i] == b'.' {
                // Stop before `.*`, `./`, `.^`.
                let next = self.s.get(self.i + 1).copied();
                if !matches!(next, Some(b'*' | b'/' | b'^')) {
                    self.i += 1;
                    while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                        self.i += 1;
                    }
                }
            }
            if self.i < self.s.len() && matches!(self.s[self.i], b'e' | b'E') {
                self.i += 1;
                if self.i < self.s.len() && matches!(self.s[self.i], b'+' | b'-') {
                    self.i += 1;
                }
                while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                    self.i += 1;
                }
            }
            let txt = std::str::from_utf8(&self.s[start..self.i]).unwrap();
            return txt
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("bad number {txt:?}: {e}"));
        }
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_')
        {
            self.i += 1;
        }
        let ident = std::str::from_utf8(&self.s[start..self.i]).unwrap();
        assert!(!ident.is_empty(), "unexpected token at {:?}", self.rest());
        if self.eat("(") {
            if ident == "feval" {
                assert!(self.eat("@("), "expected '@(' in feval");
                let params_str = self.read_balanced_until(b')');
                assert!(self.eat(")"));
                let body = self.read_balanced_until(b',');
                assert!(self.eat(","));
                let mut arg_vals = Vec::new();
                loop {
                    arg_vals.push(self.parse_expr());
                    if !self.eat(",") {
                        break;
                    }
                }
                assert!(self.eat(")"), "expected ')' closing feval");
                let mut local = self.env.clone();
                for (p, v) in params_str.split(',').zip(arg_vals) {
                    local.insert(p.trim().to_string(), v);
                }
                return eval_mcode_scalar(&body, &local);
            }
            let mut args = Vec::new();
            if !self.starts_with(")") {
                loop {
                    args.push(self.parse_expr());
                    if !self.eat(",") {
                        break;
                    }
                }
            }
            assert!(self.eat(")"), "expected ')' after call {ident}");
            return eval_builtin(ident, &args);
        }
        match ident {
            "pi" => std::f64::consts::PI,
            "Inf" => f64::INFINITY,
            "NaN" => f64::NAN,
            "true" => 1.0,
            "false" => 0.0,
            name => *self
                .env
                .get(name)
                .unwrap_or_else(|| panic!("unknown variable {name:?} in env {:?}", self.env)),
        }
    }
    fn rest(&self) -> &str {
        std::str::from_utf8(&self.s[self.i..]).unwrap_or("")
    }
}

fn eval_builtin(name: &str, args: &[f64]) -> f64 {
    match (name, args) {
        ("sin", [x]) => x.sin(),
        ("cos", [x]) => x.cos(),
        ("tan", [x]) => x.tan(),
        ("exp", [x]) => x.exp(),
        ("log", [x]) => x.ln(),
        ("sqrt", [x]) => x.sqrt(),
        ("abs", [x]) => x.abs(),
        ("isnan", [x]) => {
            if x.is_nan() {
                1.0
            } else {
                0.0
            }
        }
        // MATLAB min/max ignore NaN when the other operand is non-NaN.
        ("min", [a, b]) => {
            if a.is_nan() {
                *b
            } else if b.is_nan() {
                *a
            } else if b < a {
                *b
            } else {
                *a
            }
        }
        ("max", [a, b]) => {
            if a.is_nan() {
                *b
            } else if b.is_nan() {
                *a
            } else if b > a {
                *b
            } else {
                *a
            }
        }
        ("erf", [x]) => eval_matsym_fn("erf", *x),
        ("erfc", [x]) => eval_matsym_fn("erfc", *x),
        ("gamma", [x]) => eval_matsym_fn("gamma", *x),
        _ => panic!("unsupported builtin {name}({args:?})"),
    }
}

fn eval_matsym_fn(name: &str, x: f64) -> f64 {
    let ctx = Context::default();
    let e = matsym::Expr::call(
        name,
        vec![matsym::Expr::num(matsym::Number::real(
            dashu_ratio::RBig::try_from(x).unwrap(),
        ))],
    );
    let v = matsym::float::vpa_expr(&e, 20, &ctx).unwrap();
    matsym::convert::to_complex(&v, &ctx.limits).unwrap().0
}

fn eval_mcode_scalar(code: &str, env: &HashMap<String, f64>) -> f64 {
    let mut p = MParser {
        s: code.as_bytes(),
        i: 0,
        env,
    };
    let v = p.parse_expr();
    p.skip_ws();
    assert_eq!(p.i, p.s.len(), "trailing text {:?} in {code:?}", p.rest());
    v
}

fn eval_optimized(opt: &matsym::mcode::OptimizedCode, inputs: &[(&str, f64)]) -> Vec<f64> {
    let mut env: HashMap<String, f64> = inputs.iter().map(|(k, v)| ((*k).into(), *v)).collect();
    for (var, rhs) in &opt.temps {
        let v = eval_mcode_scalar(rhs, &env);
        env.insert(var.clone(), v);
    }
    opt.outputs
        .iter()
        .map(|o| eval_mcode_scalar(o, &env))
        .collect()
}

/// Rough count of operator & function-call occurrences in MATLAB code to verify CSE reduction.
fn op_count(code: &str) -> usize {
    let mut c = 0usize;
    for kw in [
        "sin(", "cos(", "tan(", "exp(", "log(", "sqrt(", "erf(", "erfc(", "gamma(",
    ] {
        c += code.matches(kw).count();
    }
    c += code.matches(".*").count();
    c += code.matches("./").count();
    c += code.matches(".^").count();
    c += code.matches('+').count();
    c += code.matches('-').count();
    c
}

fn total_opt_ops(opt: &matsym::mcode::OptimizedCode) -> usize {
    opt.temps.iter().map(|(_, r)| op_count(r)).sum::<usize>()
        + opt.outputs.iter().map(|o| op_count(o)).sum::<usize>()
}

// ============================================================================
// 1. matlabFunction CSE (`optimize_code_list` & `function_file_optimized`)
// ============================================================================

#[test]
fn sym4_p2_cse_spec_example_values_and_reduction() {
    // Reference: SymPy 1.14 `sp.cse([f1, f2])` from task spec.
    let f1 = ev("sin(x + y)^2 + cos(sin(x + y)) + 3*sin(x + y)");
    let f2 = ev("exp(sin(x + y)) / (1 + sin(x + y)^2)");
    let exprs = [f1, f2];
    let names = HashMap::new();
    let taken = HashSet::new();
    let lim = Limits::default();
    let cancel = AtomicBool::new(false);

    let unopt = code_list(&exprs, &names, &lim).unwrap();
    let opt = optimize_code_list(&exprs, &names, &taken, &lim, &cancel).unwrap();

    assert!(
        opt.temps.len() >= 2,
        "expected >= 2 CSE temps (sin(x+y) and its square), got {:?}",
        opt.temps
    );
    assert_eq!(opt.temps[0].0, "t2");
    assert_eq!(opt.temps[1].0, "t3");

    let unopt_ops: usize = unopt.iter().map(|s| op_count(s)).sum();
    let opt_ops = total_opt_ops(&opt);
    assert!(
        opt_ops < unopt_ops,
        "expected strict op reduction: opt={opt_ops} vs unopt={unopt_ops}\nopt={opt:?}"
    );

    // Expected values from SymPy 1.14 via tool/ref-python.sh at 5 points.
    let refs = [
        (0.3, 0.7, 3.8988531180901411, 1.3581247737351705),
        (-1.2, 0.5, -0.7180667855869004, 0.37107212489354524),
        (2.1, -0.4, 4.5056908037113992, 1.3591407822291537),
        (0.0, 1.0, 3.8988531180901411, 1.3581247737351705),
        (-0.8, -1.3, -1.1944957716446551, 0.24170467400435075),
    ];
    for (xv, yv, w1, w2) in refs {
        let env: HashMap<String, f64> = [("x".into(), xv), ("y".into(), yv)].into();
        let u1 = eval_mcode_scalar(&unopt[0], &env);
        let u2 = eval_mcode_scalar(&unopt[1], &env);
        let got = eval_optimized(&opt, &[("x", xv), ("y", yv)]);
        assert_close(got[0], w1, "opt f1 vs SymPy");
        assert_close(got[1], w2, "opt f2 vs SymPy");
        assert_close(got[0], u1, "opt f1 vs unopt");
        assert_close(got[1], u2, "opt f2 vs unopt");
    }
}

#[test]
fn sym4_p2_cse_nested_chain_topological_order() {
    // Nested chain: u = x^2+y^2, v = sqrt(u), w = sin(v); SymPy 1.14 reference at 5 points.
    let g1 = ev("sin(sqrt(x^2 + y^2))^2 + sin(sqrt(x^2 + y^2)) + sqrt(x^2 + y^2) + 1/(x^2 + y^2)");
    let g2 =
        ev("cos(sin(sqrt(x^2 + y^2)))/(1 + sin(sqrt(x^2 + y^2))^2) + sqrt(x^2 + y^2)/(x^2 + y^2)");
    let exprs = [g1, g2];
    let opt = optimize_code_list(
        &exprs,
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let unopt = code_list(&exprs, &HashMap::new(), &Limits::default()).unwrap();

    // Later temporaries must reference earlier temporaries (`t2` used inside `t3`, etc.).
    assert!(
        opt.temps.len() >= 3,
        "expected nested chain temps: {:?}",
        opt.temps
    );
    let any_chain = opt
        .temps
        .iter()
        .enumerate()
        .any(|(i, (_, rhs))| opt.temps[..i].iter().any(|(prev, _)| rhs.contains(prev)));
    assert!(any_chain, "expected temp chaining in {:?}", opt.temps);
    assert!(total_opt_ops(&opt) < unopt.iter().map(|s| op_count(s)).sum::<usize>());

    let refs = [
        (0.3, 0.7, 3.6519672781093058, 1.8354945812273784),
        (-1.2, 0.5, 3.7837185384330279, 1.0651177199024922),
        (2.1, -0.4, 3.9116681118911281, 0.85621290481564705),
        (0.0, 1.0, 3.5495444030814678, 1.3901276949010823),
        (-0.8, -1.3, 3.9526676966636711, 0.92595307638444468),
    ];
    for (xv, yv, w1, w2) in refs {
        let got = eval_optimized(&opt, &[("x", xv), ("y", yv)]);
        assert_close(got[0], w1, "nested g1");
        assert_close(got[1], w2, "nested g2");
    }
}

#[test]
fn sym4_p2_cse_multi_output_jacobian_hessian() {
    // Jacobian + Hessian of f = exp(x*y)*sin(x+y); SymPy 1.14 reference at 5 points.
    let mut ctx = Context::default();
    let j1 = eval_str("diff(exp(x*y)*sin(x + y), x)", &mut ctx).unwrap();
    let j2 = eval_str("diff(exp(x*y)*sin(x + y), y)", &mut ctx).unwrap();
    let h11 = eval_str("diff(exp(x*y)*sin(x + y), x, 2)", &mut ctx).unwrap();
    let h12 = eval_str("diff(diff(exp(x*y)*sin(x + y), x), y)", &mut ctx).unwrap();
    let h22 = eval_str("diff(exp(x*y)*sin(x + y), y, 2)", &mut ctx).unwrap();
    let exprs = [j1, j2, h11, h12, h22];

    let unopt = code_list(&exprs, &HashMap::new(), &Limits::default()).unwrap();
    let opt = optimize_code_list(
        &exprs,
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    assert!(!opt.temps.is_empty(), "expected shared exp/sin/cos temps");
    assert!(total_opt_ops(&opt) < unopt.iter().map(|s| op_count(s)).sum::<usize>());

    let refs = [
        (
            0.3,
            0.7,
            [
                1.3932321049269487,
                0.9779903881078702,
                0.40374955174666116,
                0.8845610018235776,
                -0.5447394454672664,
            ],
        ),
        (
            -1.2,
            0.5,
            [
                0.2429772106905204,
                0.8440192876776863,
                0.6849199143575541,
                -0.0816955067499575,
                -1.1629741328683973,
            ],
        ),
        (
            2.1,
            -0.4,
            [
                -0.22686837782792982,
                0.8434119581386559,
                -0.3151153736261519,
                -0.4541741838093422,
                1.2262435771506635,
            ],
        ),
        (
            0.0,
            1.0,
            [
                1.3817732906760363,
                0.5403023058681398,
                1.0806046117362795,
                0.5403023058681398,
                -0.8414709848078965,
            ],
        ),
        (
            -0.8,
            -1.3,
            [
                1.7465494264287915,
                0.5254461128934778,
                2.0285073181051296,
                0.4595754042488983,
                3.1645050877662646,
            ],
        ),
    ];
    for (xv, yv, wants) in refs {
        let got = eval_optimized(&opt, &[("x", xv), ("y", yv)]);
        for k in 0..5 {
            assert_close(got[k], wants[k], &format!("jac/hess out {k}"));
        }
    }
}

#[test]
fn sym4_p2_cse_matrix_output() {
    let m = ev("[sin(x + y), cos(x + y); sin(x + y)^2, sin(x + y) + cos(x + y)]");
    let opt = optimize_code_list(
        &[m],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    // `t2 = x+y`, `t3 = sin(t2)`, `t4 = cos(t2)`; matrix body references `t3` and `t4`.
    assert!(opt.temps.len() >= 3, "{:?}", opt.temps);
    assert!(opt.outputs[0].starts_with("reshape(["));
    assert!(opt.outputs[0].ends_with(",[2,2])"));
    assert!(
        opt.temps.iter().any(|(v, _)| opt.outputs[0].contains(v)),
        "matrix body should reference CSE temps: {:?} / {}",
        opt.temps,
        opt.outputs[0]
    );
}

#[test]
fn sym4_p2_cse_row_and_col_vectors() {
    let row = ev("[sin(x + 1), sin(x + 1)^2, 3*sin(x + 1)]");
    let col = ev("[cos(x + 1); cos(x + 1)^2]");
    let opt = optimize_code_list(
        &[row, col],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(opt.temps.len() >= 2, "{:?}", opt.temps);
    assert!(opt.outputs[0].starts_with('[') && opt.outputs[0].contains(','));
    assert!(opt.outputs[1].starts_with('[') && opt.outputs[1].contains(';'));
}

#[test]
fn sym4_p2_cse_no_op_when_nothing_repeats() {
    let f = ev("sin(x) + cos(y) + z^3");
    let unopt = code_list(
        std::slice::from_ref(&f),
        &HashMap::new(),
        &Limits::default(),
    )
    .unwrap();
    let opt = optimize_code_list(
        &[f],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        opt.temps.is_empty(),
        "expected no temps, got {:?}",
        opt.temps
    );
    assert_eq!(opt.outputs, unopt);
}

#[test]
fn sym4_p2_cse_constant_only_no_repeat() {
    let c1 = ev("5");
    let c2 = ev("pi/2");
    let opt = optimize_code_list(
        &[c1, c2],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(opt.temps.is_empty());
    assert_eq!(opt.outputs, ["5.0", "pi./2.0"]);
}

#[test]
fn sym4_p2_cse_constant_only_with_repeat() {
    let c = ev("sin(pi/7)^2 + 3*sin(pi/7) + cos(sin(pi/7))");
    let opt = optimize_code_list(
        &[c],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!opt.temps.is_empty(), "expected sin(pi/7) hoisted");
    let got = eval_optimized(&opt, &[]);
    let s = (std::f64::consts::PI / 7.0).sin();
    assert_close(got[0], s * s + 3.0 * s + s.cos(), "constant repeat");
}

#[test]
fn sym4_p2_cse_collision_avoidance_user_t2_t3() {
    // User variables named `t2` and `t3` must never be shadowed by generated temps.
    let f = ev("sin(t2 + t3)^2 + cos(sin(t2 + t3)) + 3*sin(t2 + t3)");
    let opt = optimize_code_list(
        &[f],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!opt.temps.is_empty());
    for (v, _) in &opt.temps {
        assert_ne!(v, "t2", "must not shadow user variable t2");
        assert_ne!(v, "t3", "must not shadow user variable t3");
    }
    assert_eq!(opt.temps[0].0, "t4");
    let got = eval_optimized(&opt, &[("t2", 0.4), ("t3", 0.6)]);
    let s = (0.4f64 + 0.6).sin();
    assert_close(got[0], s * s + s.cos() + 3.0 * s, "collision t2/t3");
}

#[test]
fn sym4_p2_cse_collision_avoidance_taken_outputs() {
    let f = ev("sin(x + y)^2 + cos(sin(x + y))");
    let taken: HashSet<String> = ["t2", "t3", "t4"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let opt = optimize_code_list(
        &[f],
        &HashMap::new(),
        &taken,
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!opt.temps.is_empty());
    assert_eq!(opt.temps[0].0, "t5");
}

#[test]
fn sym4_p2_cse_collision_avoidance_mapped_names() {
    let f = ev("sin(x + y)^2 + cos(sin(x + y))");
    let mut names = HashMap::new();
    names.insert("x".to_string(), "t2(:,1)".to_string());
    names.insert("y".to_string(), "t2(:,2)".to_string());
    let opt = optimize_code_list(
        &[f],
        &names,
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!opt.temps.is_empty());
    assert_ne!(opt.temps[0].0, "t2");
    assert!(opt.temps[0].1.contains("t2(:,1)"));
}

#[test]
fn sym4_p2_cse_with_element_ref_names() {
    let f = ev("sin(x + y)^2 + 2*sin(x + y)");
    let mut names = HashMap::new();
    names.insert("x".to_string(), element_ref("in1", &[1, 2], 0));
    names.insert("y".to_string(), element_ref("in1", &[1, 2], 1));
    let opt = optimize_code_list(
        &[f],
        &names,
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(opt.temps.len(), 1);
    assert!(opt.temps[0].1.contains("in1(:,1)") && opt.temps[0].1.contains("in1(:,2)"));
    assert!(opt.outputs[0].contains("t2"));
}

#[test]
fn sym4_p2_cse_trivial_neg_not_hoisted() {
    // `-x` is trivial unary negation and must not become a separate temporary.
    let f1 = ev("-x");
    let f2 = ev("exp(-x) + 1");
    let opt = optimize_code_list(
        &[f1, f2],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        opt.temps.iter().all(|(_, rhs)| rhs != "-x"),
        "trivial -x should not be hoisted: {:?}",
        opt.temps
    );
}

#[test]
fn sym4_p2_cse_recip_in_larger_expr() {
    // Matches SymPy `sp.cse([sin(1/x) + cos(1/x)])` -> `[(x0, 1/x)], [sin(x0) + cos(x0)]`.
    let f = ev("sin(1/x) + cos(1/x)");
    let opt = optimize_code_list(
        &[f],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(opt.temps.len(), 1, "{:?}", opt.temps);
    assert_eq!(opt.temps[0], ("t2".into(), "1.0./x".into()));
    let got = eval_optimized(&opt, &[("x", 2.5)]);
    assert_close(got[0], (0.4f64).sin() + (0.4f64).cos(), "sin(1/x)+cos(1/x)");
}

#[test]
fn sym4_p2_cse_no_single_use_inner_temp() {
    // `(x^2 + y^2)^2 + sin(x^2 + y^2)` hoists `x^2 + y^2` once without emitting useless
    // single-use temps for `x^2` or `y^2`.
    let f = ev("(x^2 + y^2)^2 + sin(x^2 + y^2)");
    let opt = optimize_code_list(
        &[f],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        opt.temps.len(),
        1,
        "expected exactly 1 temp: {:?}",
        opt.temps
    );
    let got = eval_optimized(&opt, &[("x", 1.5), ("y", -2.0)]);
    let u = 1.5f64 * 1.5 + 4.0;
    assert_close(got[0], u * u + u.sin(), "no single-use inner temp");
}

#[test]
fn sym4_p2_cse_function_file_optimized_layout() {
    let f1 = ev("sin(x + y)^2 + 3*sin(x + y)");
    let f2 = ev("cos(sin(x + y))");
    let opt = optimize_code_list(
        &[f1, f2],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let text = function_file_optimized(
        "myopt",
        &["out1".into(), "out2".into()],
        &["x".into(), "y".into()],
        &[],
        &opt,
        "18-Dec-2026 12:00:00",
    );
    assert!(text.starts_with("function [out1,out2] = myopt(x,y)\n"));
    let t2_pos = text.find("t2 = ").expect("missing t2 assignment");
    let out1_pos = text.find("out1 = ").expect("missing out1 assignment");
    let out2_pos = text.find("out2 = ").expect("missing out2 assignment");
    assert!(t2_pos < out1_pos && out1_pos < out2_pos, "{text}");
    assert!(text.ends_with("end\n"));
}

#[test]
fn sym4_p2_cse_respects_cancel_flag() {
    let f = ev("sin(x + y)^2 + cos(sin(x + y))");
    let cancel = AtomicBool::new(true);
    let err = optimize_code_list(
        &[f],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(err, SymError::Cancelled);
}

#[test]
fn sym4_p2_cse_respects_max_nodes_limit() {
    let f = ev("sin(x + y)^2 + cos(sin(x + y)) + exp(x*y)");
    let lim = Limits {
        max_nodes: 3,
        ..Limits::default()
    };
    let err = optimize_code_list(
        &[f],
        &HashMap::new(),
        &HashSet::new(),
        &lim,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(err, SymError::TooManyNodes { limit: 3 });
}

#[test]
fn sym4_p2_cse_stage4_specfn_erf_gamma() {
    // Stage-4 functions (`erf`, `erfc`, `gamma`) with CSE; SymPy 1.14 reference at 5 points.
    let f1 = ev("erf(x + y)^2 + 2*erf(x + y) + gamma(x^2 + 1)");
    let f2 = ev("erfc(x + y)/(1 + erf(x + y)^2) + 1/gamma(x^2 + 1)");
    let opt = optimize_code_list(
        &[f1, f2],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        opt.temps.len() >= 2,
        "expected erf(x+y) and gamma(x^2+1) hoisted: {:?}",
        opt.temps
    );
    let refs = [
        (0.3, 0.7, 3.3510057005123093, 1.1385969111875889),
        (-1.2, 0.5, 0.3793713620578445, 1.9336097991637275),
        (2.1, -0.4, 48.249956629382858, 0.030305185815523189),
        (0.0, 1.0, 3.395546212337508, 1.0919800609951398),
        (-0.8, -1.3, -0.1013490926120002, 2.1142798772021627),
    ];
    for (xv, yv, w1, w2) in refs {
        let got = eval_optimized(&opt, &[("x", xv), ("y", yv)]);
        assert_close(got[0], w1, "specfn f1");
        assert_close(got[1], w2, "specfn f2");
    }
}

#[test]
fn sym4_p2_cse_stage4_heaviside_and_piecewise() {
    let f1 = ev("heaviside(sin(x + y)) + sin(x + y)^2");
    let f2 = ev("piecewise(sin(x + y) > 0, sin(x + y), 0)");
    let opt = optimize_code_list(
        &[f1, f2],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!opt.temps.is_empty(), "expected sin(x+y) hoisted");
    assert!(opt.temps.iter().any(|(_, rhs)| rhs == "sin(x+y)"));
    let got = eval_optimized(&opt, &[("x", 0.3), ("y", 0.2)]);
    let s = (0.5f64).sin();
    assert_close(got[0], 1.0 + s * s, "heaviside+sin^2");
    assert_close(got[1], s, "piecewise(sin>0)");
    let got_neg = eval_optimized(&opt, &[("x", -0.3), ("y", -0.2)]);
    let sn = (-0.5f64).sin();
    assert_close(got_neg[0], sn * sn, "heaviside neg");
    assert_close(got_neg[1], 0.0, "piecewise neg");
}

#[test]
fn sym4_p2_cse_preserves_unoptimized_code_list() {
    let f = ev("sin(x + y)^2 + 3*sin(x + y)");
    let unopt = code_list(&[f], &HashMap::new(), &Limits::default()).unwrap();
    assert_eq!(unopt[0].matches("sin(x+y)").count(), 2, "{}", unopt[0]);
}

#[test]
fn sym4_p2_cse_empty_array() {
    let empty = SymArray::from_vec(vec![], &[0, 2]).unwrap();
    let opt = optimize_code_list(
        &[empty],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(opt.temps.is_empty());
    assert_eq!(opt.outputs, ["[]"]);
}

// ============================================================================
// 2. mcode piecewise Inf/NaN-safe branch masking (open follow-up from t1)
// ============================================================================

#[test]
fn sym4_p2_mcode_piecewise_div_zero_untaken_at_zero() {
    // Open follow-up from t1: piecewise(x > 0, 1/x, 0) at x = 0 must evaluate to 0, not NaN!
    let pw = ev("piecewise(x > 0, 1/x, 0)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    for (xv, want) in [(0.0, 0.0), (-3.0, 0.0), (2.0, 0.5), (0.25, 4.0)] {
        let env: HashMap<String, f64> = [("x".into(), xv)].into();
        let got = eval_mcode_scalar(&code, &env);
        assert_close(
            got,
            want,
            &format!("piecewise(x>0,1/x,0) at x={xv}, code={code}"),
        );
    }
}

#[test]
fn sym4_p2_mcode_piecewise_log_zero_untaken() {
    // Untaken log(0) = -Inf must not poison the result at x = 0.
    let pw = ev("piecewise(x > 0, log(x), 0)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    for (xv, want) in [(0.0, 0.0), (1.0, 0.0), (std::f64::consts::E, 1.0)] {
        let env: HashMap<String, f64> = [("x".into(), xv)].into();
        assert_close(
            eval_mcode_scalar(&code, &env),
            want,
            &format!("log at x={xv}"),
        );
    }
}

#[test]
fn sym4_p2_mcode_piecewise_sinc_nan_untaken() {
    // Untaken sin(0)/0 = NaN must not poison the taken `otherwise = 1` branch at x = 0.
    let pw = ev("piecewise(x ~= 0, sin(x)/x, 1)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    for (xv, want) in [
        (0.0, 1.0),
        (1.0, 1.0f64.sin()),
        (-2.0, (-2.0f64).sin() / -2.0),
    ] {
        let env: HashMap<String, f64> = [("x".into(), xv)].into();
        assert_close(
            eval_mcode_scalar(&code, &env),
            want,
            &format!("sinc at x={xv}"),
        );
    }
}

#[test]
fn sym4_p2_mcode_piecewise_otherwise_div_zero_untaken() {
    // Untaken `otherwise` branch `1/x` evaluates to Inf at x = 0; must not poison `x == 0 -> 0`.
    let pw = ev("piecewise(x == 0, 0, 1/x)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    for (xv, want) in [(0.0, 0.0), (4.0, 0.25), (-2.0, -0.5)] {
        let env: HashMap<String, f64> = [("x".into(), xv)].into();
        assert_close(
            eval_mcode_scalar(&code, &env),
            want,
            &format!("ow 1/x at x={xv}"),
        );
    }
}

#[test]
fn sym4_p2_mcode_piecewise_taken_inf_preserved() {
    // When the TAKEN branch evaluates to +Inf, +Inf must be preserved.
    let pw = ev("piecewise(x == 0, 1/x, 0)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    let env0: HashMap<String, f64> = [("x".into(), 0.0)].into();
    assert_close(eval_mcode_scalar(&code, &env0), f64::INFINITY, "taken Inf");
    let env1: HashMap<String, f64> = [("x".into(), 2.0)].into();
    assert_close(eval_mcode_scalar(&code, &env1), 0.0, "untaken Inf");
}

#[test]
fn sym4_p2_mcode_piecewise_taken_nan_preserved() {
    // When the TAKEN branch evaluates to NaN (`sin(0)/0`), NaN must be preserved.
    let pw = ev("piecewise(x == 0, sin(x)/x, 1)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    let env0: HashMap<String, f64> = [("x".into(), 0.0)].into();
    assert!(
        eval_mcode_scalar(&code, &env0).is_nan(),
        "taken NaN must stay NaN"
    );
    let env2: HashMap<String, f64> = [("x".into(), 2.0)].into();
    assert_close(eval_mcode_scalar(&code, &env2), 1.0, "untaken sinc");
}

#[test]
fn sym4_p2_mcode_piecewise_explicit_inf_branch() {
    let pw = ev("piecewise(x == 0, Inf, x < 0, -Inf, 1)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 0.0)].into()),
        f64::INFINITY,
        "explicit +Inf",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), -1.0)].into()),
        f64::NEG_INFINITY,
        "explicit -Inf",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 2.0)].into()),
        1.0,
        "explicit Inf untaken",
    );
}

#[test]
fn sym4_p2_mcode_piecewise_optimized_div_zero_at_zero() {
    // CSE + piecewise with untaken 1/x at x = 0.
    let p1 = ev("piecewise(x > 0, 1/x, 0)");
    let p2 = ev("piecewise(x > 0, 1/x + 1, 2)");
    let opt = optimize_code_list(
        &[p1, p2],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let at0 = eval_optimized(&opt, &[("x", 0.0)]);
    assert_close(at0[0], 0.0, "opt pw1 at 0");
    assert_close(at0[1], 2.0, "opt pw2 at 0");
    let at2 = eval_optimized(&opt, &[("x", 2.0)]);
    assert_close(at2[0], 0.5, "opt pw1 at 2");
    assert_close(at2[1], 1.5, "opt pw2 at 2");
}

// ============================================================================
// 3. sympref FloatingPointOutput & AbbreviateOutput (`print.rs`)
// ============================================================================

fn fp_prefs() -> Prefs {
    Prefs {
        floating_point_output: true,
        abbreviate_output: true,
        ..Prefs::default()
    }
}

#[test]
fn sym4_p2_print_fp_rationals() {
    // MathWorks `sympref('FloatingPointOutput', true)` doc: 4 decimal digits (`1/3` -> `0.3333`).
    let p = fp_prefs();
    assert_eq!(to_matlab_with_prefs(&ev_expr("1/3"), &p, 32), "0.3333");
    assert_eq!(to_matlab_with_prefs(&ev_expr("2/3"), &p, 32), "0.6667");
    assert_eq!(to_matlab_with_prefs(&ev_expr("1/2"), &p, 32), "0.5");
    assert_eq!(to_matlab_with_prefs(&ev_expr("-1/3"), &p, 32), "-0.3333");
    assert_eq!(to_matlab_with_prefs(&ev_expr("100/3"), &p, 32), "33.3333");
}

#[test]
fn sym4_p2_print_fp_pi_and_e() {
    // MathWorks `sympref('FloatingPointOutput', true)` doc: `pi` -> `3.1416`, `pi/2` -> `1.5708`.
    let p = fp_prefs();
    assert_eq!(to_matlab_with_prefs(&ev_expr("pi"), &p, 32), "3.1416");
    assert_eq!(to_matlab_with_prefs(&ev_expr("pi/2"), &p, 32), "1.5708");
    assert_eq!(to_matlab_with_prefs(&ev_expr("exp(1)"), &p, 32), "2.7183");
}

#[test]
fn sym4_p2_print_fp_radicals() {
    // MathWorks `sympref('FloatingPointOutput', true)` doc: `sqrt(2)*x` -> `1.4142*x`.
    let p = fp_prefs();
    assert_eq!(to_matlab_with_prefs(&ev_expr("sqrt(2)"), &p, 32), "1.4142");
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("sqrt(2)*x"), &p, 32),
        "1.4142*x"
    );
}

#[test]
fn sym4_p2_print_fp_polynomial_rational_coeffs() {
    let p = fp_prefs();
    assert_eq!(to_matlab_with_prefs(&ev_expr("x/3"), &p, 32), "0.3333*x");
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("x^2 + x/3 + 1/2"), &p, 32),
        "x^2 + 0.3333*x + 0.5"
    );
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("-(2*x)/3 + pi/2"), &p, 32),
        "1.5708 - 0.6667*x"
    );
}

#[test]
fn sym4_p2_print_fp_integers_stay_exact() {
    let p = fp_prefs();
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("2*x^2 + 3*x - 5"), &p, 32),
        "2*x^2 + 3*x - 5"
    );
    assert_eq!(to_matlab_with_prefs(&ev_expr("0"), &p, 32), "0");
}

#[test]
fn sym4_p2_print_fp_complex_rationals() {
    let p = fp_prefs();
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("1/3 + 2i/3"), &p, 32),
        "0.3333 + 0.6667i"
    );
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("1/3 - 2i/3"), &p, 32),
        "0.3333 - 0.6667i"
    );
    assert_eq!(to_matlab_with_prefs(&ev_expr("1i/2"), &p, 32), "0.5i");
    assert_eq!(to_matlab_with_prefs(&ev_expr("-1i/3"), &p, 32), "-0.3333i");
}

#[test]
fn sym4_p2_print_fp_scientific_small_and_large() {
    // Reference: SymPy values `1/100000 = 1e-5`, `1/300000 = 3.3333e-6`, `10^10/3 = 3.3333e9`.
    let p = fp_prefs();
    assert_eq!(to_matlab_with_prefs(&ev_expr("1/100000"), &p, 32), "1.0e-5");
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("1/300000"), &p, 32),
        "3.3333e-6"
    );
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("10^10/3"), &p, 32),
        "3.3333e+9"
    );
}

#[test]
fn sym4_p2_print_fp_stage4_specfn_constants() {
    // Reference: SymPy 1.14 `gamma(5/2) = 1.32934...`, `erf(1) = 0.84270...`, `sin(1) = 0.84147...`.
    let p = fp_prefs();
    assert_eq!(
        to_matlab_with_prefs(&ev_expr("gamma(5/2)"), &p, 32),
        "1.3293"
    );
    assert_eq!(to_matlab_with_prefs(&ev_expr("erf(1)"), &p, 32), "0.8427");
    assert_eq!(to_matlab_with_prefs(&ev_expr("sin(1)"), &p, 32), "0.8415");
}

#[test]
fn sym4_p2_print_fp_does_not_mutate_expr() {
    let e = ev_expr("pi/2 + x/3");
    let p = fp_prefs();
    let fp_s = to_matlab_with_prefs(&e, &p, 32);
    assert_eq!(fp_s, "0.3333*x + 1.5708");
    // Underlying exact expression is untouched.
    assert_eq!(to_matlab(&e), "x/3 + pi/2");
}

#[test]
fn sym4_p2_print_fp_matrix() {
    let m = ev("[1/3, pi; sqrt(2), 5]");
    let p = fp_prefs();
    let rows = array_rows_with_prefs(&m, &p, 32);
    assert_eq!(rows, ["[0.3333, 3.1416]", "[1.4142,      5]"]);
}

#[test]
fn sym4_p2_print_fp_symbolic_radical_exponent_kept() {
    let e = ev_expr("sqrt(x) + 1/3");
    let p = fp_prefs();
    assert_eq!(to_matlab_with_prefs(&e, &p, 32), "x^(1/2) + 0.3333");
}

#[test]
fn sym4_p2_print_default_prefs_matches_to_matlab() {
    let p = Prefs::default();
    for src in ["x^2 + 2*x + 1", "1/3", "pi/2", "3 + 2i", "sin(x)^2"] {
        let e = ev_expr(src);
        assert_eq!(to_matlab_with_prefs(&e, &p, 32), to_matlab(&e));
    }
    let m = ev("[1/3, x; y, pi]");
    assert_eq!(array_rows_with_prefs(&m, &p, 32), array_rows(&m));
}

#[test]
fn sym4_p2_print_abbrev_huge_single_expr_true_vs_false() {
    // Construct a long expression (> 500 chars) by summing 60 symbolic terms.
    let terms: String = (1..=60)
        .map(|k| format!("sin(x{k} + y{k})"))
        .collect::<Vec<_>>()
        .join(" + ");
    let e = ev_expr(&terms);
    let p_true = Prefs {
        abbreviate_output: true,
        ..Prefs::default()
    };
    let p_false = Prefs {
        abbreviate_output: false,
        ..Prefs::default()
    };
    let full = to_matlab_with_prefs(&e, &p_false, 32);
    let abbr = to_matlab_with_prefs(&e, &p_true, 32);
    assert!(full.len() > 500, "expected > 500 chars, got {}", full.len());
    assert!(abbr.contains(" ... "), "expected ellipsis: {abbr}");
    assert!(abbr.len() < full.len());
    assert!(!full.contains(" ... "));
}

#[test]
fn sym4_p2_print_abbrev_many_rows_true_vs_false() {
    let data: Vec<matsym::Expr> = (0..60).map(matsym::Expr::int).collect();
    let arr = SymArray::from_vec(data, &[30, 2]).unwrap();
    let p_true = Prefs {
        abbreviate_output: true,
        ..Prefs::default()
    };
    let p_false = Prefs {
        abbreviate_output: false,
        ..Prefs::default()
    };
    let full = array_rows_with_prefs(&arr, &p_false, 32);
    let abbr = array_rows_with_prefs(&arr, &p_true, 32);
    assert_eq!(full.len(), 30);
    assert_eq!(
        abbr.len(),
        16,
        "expected 10 + 1 ellipsis + 5 rows: {abbr:?}"
    );
    assert!(abbr[10].contains("..."));
}

#[test]
fn sym4_p2_print_abbrev_many_cols_true_vs_false() {
    let data: Vec<matsym::Expr> = (0..35).map(matsym::Expr::int).collect();
    let arr = SymArray::from_vec(data, &[1, 35]).unwrap();
    let p_true = Prefs {
        abbreviate_output: true,
        ..Prefs::default()
    };
    let p_false = Prefs {
        abbreviate_output: false,
        ..Prefs::default()
    };
    let full = array_rows_with_prefs(&arr, &p_false, 32);
    let abbr = array_rows_with_prefs(&arr, &p_true, 32);
    assert_eq!(full.len(), 1);
    assert_eq!(abbr.len(), 1);
    assert!(abbr[0].contains("..."), "{}", abbr[0]);
    assert!(!full[0].contains("..."));
    assert!(abbr[0].len() < full[0].len());
}

#[test]
fn sym4_p2_print_abbrev_3d_array_and_empty() {
    let empty = SymArray::from_vec(vec![], &[0, 2]).unwrap();
    assert_eq!(
        array_rows_with_prefs(&empty, &Prefs::default(), 32),
        ["Empty sym: 0-by-2"]
    );
    let data: Vec<matsym::Expr> = (0..28).map(matsym::Expr::int).collect();
    let arr3 = SymArray::from_vec(data, &[2, 2, 7]).unwrap();
    let p_true = Prefs {
        abbreviate_output: true,
        ..Prefs::default()
    };
    let p_false = Prefs {
        abbreviate_output: false,
        ..Prefs::default()
    };
    let full = array_rows_with_prefs(&arr3, &p_false, 32);
    let abbr = array_rows_with_prefs(&arr3, &p_true, 32);
    assert!(abbr.iter().any(|l| l == "..."));
    assert!(abbr.len() < full.len());
}

// ============================================================================
// 4. pretty & pretty_with_prefs (`pretty.rs`)
// ============================================================================

#[test]
fn sym4_p2_pretty_piecewise_two_branches() {
    let pw = ev("piecewise(x < 0, -1, x >= 0, 1)");
    let out = pretty(&pw).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.len() >= 3, "{out}");
    assert!(lines[0].starts_with("/ "), "{out}");
    assert!(lines.last().unwrap().starts_with("\\ "), "{out}");
    assert!(lines.iter().any(|l| l.starts_with('|')), "{out}");
    assert!(out.contains("if "), "{out}");
    assert!(out.contains("-1") && out.contains("1"), "{out}");
}

#[test]
fn sym4_p2_pretty_piecewise_three_branches_and_otherwise() {
    let pw = ev("piecewise(x < 0, -1, x == 0, 0, x > 0, 1, 2)");
    let out = pretty(&pw).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("/ "), "{out}");
    assert!(lines.last().unwrap().starts_with("\\ "), "{out}");
    assert_eq!(out.matches("if ").count(), 3, "{out}");
    assert!(out.contains("otherwise"), "{out}");
}

#[test]
fn sym4_p2_pretty_piecewise_nested_fraction() {
    let pw = ev("piecewise(x > 0, x/(x + 1), 0)");
    let out = pretty(&pw).unwrap();
    // Fraction bar `-----` must appear on the same line as `if x > 0` (baseline alignment).
    let bar_line = out
        .lines()
        .find(|l| l.contains("-----"))
        .unwrap_or_else(|| panic!("expected fraction bar in:\n{out}"));
    assert!(
        bar_line.contains("if "),
        "expected condition aligned with fraction bar, got line {bar_line:?}\nfull:\n{out}"
    );
    assert!(out.contains("otherwise"), "{out}");
}

#[test]
fn sym4_p2_pretty_piecewise_single_branch() {
    let pw = ev("piecewise(x > 0, x^2)");
    let out = pretty(&pw).unwrap();
    assert!(out.contains("if ") && out.contains("x"), "{out}");
}

#[test]
fn sym4_p2_pretty_piecewise_embedded_in_sum() {
    let e = ev("1 + piecewise(x > 0, x, -x)");
    let out = pretty(&e).unwrap();
    assert!(out.contains("1 + ") || out.contains("+ 1"), "{out}");
    assert!(out.contains("if ") && out.contains("otherwise"), "{out}");
}

#[test]
fn sym4_p2_pretty_piecewise_with_floating_point() {
    let pw = ev("piecewise(x > 0, x/3, pi/2)");
    let out = pretty_with_prefs(&pw, &fp_prefs(), 32).unwrap();
    assert!(out.contains("0.3333") && out.contains("1.5708"), "{out}");
    assert!(out.contains("if ") && out.contains("otherwise"), "{out}");
}

#[test]
fn sym4_p2_pretty_abbrev_wide_repeated_expr() {
    // Wide (> 80 cols) expression containing repeated non-trivial subexpression (size >= 5).
    let e = ev(
        "sin(x^2 + y^2 + 1) + cos(sin(x^2 + y^2 + 1)) + exp(sin(x^2 + y^2 + 1)) + \
         tan(sin(x^2 + y^2 + 1)) + atan(sin(x^2 + y^2 + 1)) + sinh(sin(x^2 + y^2 + 1))",
    );
    let p = Prefs {
        abbreviate_output: true,
        ..Prefs::default()
    };
    let out = pretty_with_prefs(&e, &p, 32).unwrap();
    assert!(out.contains("#1"), "expected #1 abbreviation:\n{out}");
    assert!(out.contains("\nwhere\n\n"), "expected where legend:\n{out}");
    assert!(out.contains("   #1 == "), "expected #1 definition:\n{out}");
}

#[test]
fn sym4_p2_pretty_abbrev_nested_hash1_hash2() {
    // Nested repeated subexpressions (`x^2 + y^2 + 1` inside `sin(...)` and directly).
    let e = ev(
        "sin(x^2 + y^2 + 1)^2 + cos(sin(x^2 + y^2 + 1)^2) + exp(sin(x^2 + y^2 + 1)) + \
         tan(sin(x^2 + y^2 + 1)) + atan(x^2 + y^2 + 1) + sinh(x^2 + y^2 + 1) + cosh(x^2 + y^2 + 1)",
    );
    let p = Prefs {
        abbreviate_output: true,
        ..Prefs::default()
    };
    let out = pretty_with_prefs(&e, &p, 32).unwrap();
    assert!(
        out.contains("#1") && out.contains("#2"),
        "expected #1 and #2:\n{out}"
    );
    assert!(
        out.contains("   #1 == ") && out.contains("   #2 == "),
        "{out}"
    );
}

#[test]
fn sym4_p2_pretty_abbrev_disabled_shows_full() {
    let e = ev(
        "sin(x^2 + y^2 + 1) + cos(sin(x^2 + y^2 + 1)) + exp(sin(x^2 + y^2 + 1)) + \
         tan(sin(x^2 + y^2 + 1)) + atan(sin(x^2 + y^2 + 1)) + sinh(sin(x^2 + y^2 + 1))",
    );
    let p = Prefs {
        abbreviate_output: false,
        ..Prefs::default()
    };
    let out = pretty_with_prefs(&e, &p, 32).unwrap();
    assert!(
        !out.contains("#1"),
        "abbreviate=false must not emit #1:\n{out}"
    );
    assert!(
        !out.contains("where"),
        "abbreviate=false must not emit where:\n{out}"
    );
}

#[test]
fn sym4_p2_pretty_abbrev_short_expr_unchanged() {
    // Width <= 80: even with repeated size >= 5 subexpression, do not abbreviate.
    let e = ev("sin(x^2 + 1) + cos(sin(x^2 + 1))");
    let out = pretty(&e).unwrap();
    assert!(
        !out.contains("#1"),
        "short expr should not abbreviate:\n{out}"
    );
    assert!(!out.contains("where"), "{out}");
}

#[test]
fn sym4_p2_pretty_abbrev_wide_no_repeats_no_where() {
    let terms: String = (1..=15)
        .map(|k| format!("sin(a{k} + b{k})"))
        .collect::<Vec<_>>()
        .join(" + ");
    let e = ev(&terms);
    let out = pretty(&e).unwrap();
    assert!(
        !out.contains("where"),
        "no repeats -> no where clause:\n{out}"
    );
}

#[test]
fn sym4_p2_pretty_abbrev_matrix_shared_subexpr() {
    let m = ev(
        "[sin(x^2 + y^2 + 1) + cos(x^2 + y^2 + 1) + exp(x^2 + y^2 + 1), \
          tan(x^2 + y^2 + 1) + sinh(x^2 + y^2 + 1) + cosh(x^2 + y^2 + 1)]",
    );
    let out = pretty(&m).unwrap();
    assert!(
        out.contains("#1") && out.contains("where"),
        "expected matrix #1:\n{out}"
    );
}

#[test]
fn sym4_p2_pretty_stage4_gamma_erf_heaviside_dirac() {
    let g = pretty(&ev("gamma(x/(x + 1))")).unwrap();
    assert!(g.contains("gamma") && g.contains("-----"), "{g}");

    let ef = pretty(&ev("erf(x^2) + erfc(x)")).unwrap();
    assert!(ef.contains("erf") && ef.contains("erfc"), "{ef}");

    let hv = pretty(&ev("heaviside(x - 1)")).unwrap();
    assert!(hv.contains("heaviside(x - 1)"), "{hv}");

    let dr = pretty(&ev("dirac(1, x)")).unwrap();
    assert!(dr.contains("dirac(1, x)"), "{dr}");
}

#[test]
fn sym4_p2_pretty_stage4_transforms_display() {
    let lp = pretty(&ev("laplace(f(t), t, s)")).unwrap();
    assert!(lp.contains("laplace"), "{lp}");
    let fr = pretty(&ev("fourier(f(t), t, w)")).unwrap();
    assert!(fr.contains("fourier"), "{fr}");
    let zt = pretty(&ev("ztrans(f(n), n, z)")).unwrap();
    assert!(zt.contains("ztrans"), "{zt}");
}

#[test]
fn sym4_p2_pretty_floating_point_fraction_and_sqrt() {
    let e = ev("sqrt(x) + 1/3 + pi/2");
    let out = pretty_with_prefs(&e, &fp_prefs(), 32).unwrap();
    assert!(out.contains("sqrt(x)"), "{out}");
    assert!(out.contains("1.9041"), "{out}");
}

#[test]
fn sym4_p2_pretty_default_matches_pretty_lines() {
    let m = ev("[x/(x + 1), x^2; sin(y), 1/2]");
    assert_eq!(pretty(&m).unwrap(), pretty_lines(&m).unwrap().join("\n"));
}

// Extra coverage tests to verify edge cases in mcode, print, and pretty.

#[test]
fn sym4_p2_mcode_piecewise_nested_in_expr_and_with_var_map() {
    let e = ev("2 + piecewise(x > 0, 1/x, 0)");
    let mut names = HashMap::new();
    names.insert("x".to_string(), "u".to_string());
    let code = expr_code(&e.data[0], &names, &Limits::default()).unwrap();
    assert_close(
        eval_mcode_scalar(&code, &[("u".into(), 0.0)].into()),
        2.0,
        "2+pw at 0",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("u".into(), 4.0)].into()),
        2.25,
        "2+pw at 4",
    );
}

#[test]
fn sym4_p2_mcode_piecewise_three_branches_mutually_exclusive_inf() {
    // Branch 1 has 1/x (Inf at 0), branch 2 has 1/(x-1) (Inf at 1), otherwise 5.
    let pw = ev("piecewise(x < 0, 1/x, x > 1, 1/(x - 1), 5)");
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 0.0)].into()),
        5.0,
        "at 0",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 1.0)].into()),
        5.0,
        "at 1",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), -2.0)].into()),
        -0.5,
        "at -2",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 3.0)].into()),
        0.5,
        "at 3",
    );
}

#[test]
fn sym4_p2_cse_power_of_shared_subexpr() {
    // `(x + y)^(x + y)` uses `x + y` twice as both base and exponent -> hoists `t2 = x+y`.
    let f = ev("(x + y)^(x + y)");
    let opt = optimize_code_list(
        &[f],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(opt.temps.len(), 1);
    assert_eq!(opt.temps[0].0, "t2");
    let got = eval_optimized(&opt, &[("x", 1.2), ("y", 0.8)]);
    assert_close(got[0], 2.0f64.powf(2.0), "(x+y)^(x+y)");
}

#[test]
fn sym4_p2_print_fp_relation_and_logic() {
    let r = ev_expr("x == 1/3");
    assert_eq!(to_matlab_with_prefs(&r, &fp_prefs(), 32), "x == 0.3333");
}

#[test]
fn sym4_p2_pretty_abbrev_with_floating_point() {
    let e = ev(
        "sin(x^2 + y^2 + 1/3) + cos(sin(x^2 + y^2 + 1/3)) + exp(sin(x^2 + y^2 + 1/3)) + \
         tan(sin(x^2 + y^2 + 1/3)) + atan(sin(x^2 + y^2 + 1/3)) + sinh(sin(x^2 + y^2 + 1/3))",
    );
    let out = pretty_with_prefs(&e, &fp_prefs(), 32).unwrap();
    assert!(
        out.contains("#1") && out.contains("where") && out.contains("0.3333"),
        "{out}"
    );
}

#[test]
fn sym4_p2_cse_duplicate_outputs_share_temp() {
    let f = ev("sin(x) + cos(y)");
    let opt = optimize_code_list(
        &[f.clone(), f],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(opt.temps.len(), 1);
    assert_eq!(opt.outputs, ["t2", "t2"]);
}
