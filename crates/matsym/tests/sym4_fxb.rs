//! Stage 4-5 review fix tests (piece fxb): items 7, 8, 9, 10, 11, 12, 13 of
//! `docs/ref/sym4/review.md`.
//!
//! Clean-room expected values: analytic / IEEE 754 semantics and SymPy/mpmath verified formulas.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use matsym::eval::Context;
use matsym::mcode::{
    CodeOpts, array_code, code_list_with_opts, expr_code_with_opts, optimize_code_list,
    optimize_code_list_with_opts,
};
use matsym::print::to_matlab;
use matsym::{Expr, Limits, SymError, eval_str};

fn eval(src: &str) -> String {
    let mut ctx = Context::default();
    let arr = eval_str(src, &mut ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    assert_eq!(arr.data.len(), 1, "expected scalar for {src}");
    to_matlab(&arr.data[0])
}

/// Minimal scalar evaluator for generated elementwise MATLAB expressions (mirrors `sym4_p2`).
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
    fn starts_with(&mut self, tok: &str) -> bool {
        self.skip_ws();
        self.s[self.i..].starts_with(tok.as_bytes())
    }
    fn eat(&mut self, tok: &str) -> bool {
        if self.starts_with(tok) {
            self.i += tok.len();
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
            v = if v != 0.0 || r != 0.0 { 1.0 } else { 0.0 };
        }
        v
    }
    fn parse_and(&mut self) -> f64 {
        let mut v = self.parse_rel();
        while self.eat("&") {
            let r = self.parse_rel();
            v = if v != 0.0 && r != 0.0 { 1.0 } else { 0.0 };
        }
        v
    }
    fn parse_rel(&mut self) -> f64 {
        let mut v = self.parse_add();
        loop {
            let b = if self.eat("==") {
                let r = self.parse_add();
                v == r
            } else if self.eat("~=") {
                let r = self.parse_add();
                v != r
            } else if self.eat("<=") {
                let r = self.parse_add();
                v <= r
            } else if self.eat(">=") {
                let r = self.parse_add();
                v >= r
            } else if self.eat("<") {
                let r = self.parse_add();
                v < r
            } else if self.eat(">") {
                let r = self.parse_add();
                v > r
            } else {
                break;
            };
            v = if b { 1.0 } else { 0.0 };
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
            return match (ident, args.as_slice()) {
                ("sin", [x]) => x.sin(),
                ("cos", [x]) => x.cos(),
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
                _ => panic!("unsupported builtin {ident}({args:?})"),
            };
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

fn assert_close(got: f64, want: f64, label: &str) {
    if want.is_nan() {
        assert!(got.is_nan(), "{label}: expected NaN, got {got}");
    } else if want.is_infinite() {
        assert!(
            got.is_infinite() && got.signum() == want.signum(),
            "{label}: expected {want}, got {got}"
        );
    } else {
        let scale = want.abs().max(1.0);
        assert!(
            (got - want).abs() <= 1e-12 * scale,
            "{label}: got={got:.16e}, want={want:.16e}"
        );
    }
}

// ============================================================================
// Item 7: Merging piecewise conditions preserves NaN (unordered) semantics
// ============================================================================

#[test]
fn sym4_fxb_item7_piecewise_merge_preserves_nan() {
    // Both x < 0 and x > 0 are false at x = NaN, so the otherwise branch 5 must win.
    assert_eq!(eval("subs(piecewise(x < 0, 1, x > 0, 1, 5), x, NaN)"), "5");
    assert_eq!(eval("subs(piecewise(x < 0, 1, x > 0, 1, 5), x, 0)"), "5");
    assert_eq!(eval("subs(piecewise(x < 0, 1, x > 0, 1, 5), x, -2)"), "1");
    assert_eq!(eval("subs(piecewise(x < 0, 1, x > 0, 1, 5), x, 3)"), "1");

    // Reversed order and flipped operands must also preserve NaN.
    assert_eq!(eval("subs(piecewise(x > 0, 1, x < 0, 1, 5), x, NaN)"), "5");
    assert_eq!(eval("subs(piecewise(x < 0, 1, 0 < x, 1, 5), x, NaN)"), "5");

    // Without otherwise: both x < 0 and x > 0 are false at NaN -> NaN.
    assert_eq!(eval("subs(piecewise(x < 0, 1, x > 0, 1), x, NaN)"), "NaN");

    // Generated code must also yield 5 at NaN, 5 at 0, and 1 at +-2.
    let mut ctx = Context::default();
    let pw = eval_str("piecewise(x < 0, 1, x > 0, 1, 5)", &mut ctx).unwrap();
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), f64::NAN)].into()),
        5.0,
        &format!("mcode piecewise at NaN: {code}"),
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 0.0)].into()),
        5.0,
        "mcode piecewise at 0",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), -2.0)].into()),
        1.0,
        "mcode piecewise at -2",
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 2.0)].into()),
        1.0,
        "mcode piecewise at 2",
    );
}

// ============================================================================
// Item 8: Piecewise differentiation must not expose lower-priority branches at kinks
// ============================================================================

#[test]
fn sym4_fxb_item8_piecewise_diff_kink_priority() {
    // Near 0, piecewise(x <= 0, -x, x < 1, x, 2*x) equals |x|, with one-sided derivatives -1 and +1.
    assert_eq!(
        eval("subs(diff(piecewise(x <= 0, -x, x < 1, x, 2*x), x), x, 0)"),
        "NaN"
    );
    assert_eq!(
        eval("subs(diff(piecewise(x <= 0, -x, x < 1, x, 2*x), x), x, 1)"),
        "NaN"
    );
    assert_eq!(
        eval("subs(diff(piecewise(x <= 0, -x, x < 1, x, 2*x), x), x, -2)"),
        "-1"
    );
    assert_eq!(
        eval("subs(diff(piecewise(x <= 0, -x, x < 1, x, 2*x), x), x, 1/2)"),
        "1"
    );
    assert_eq!(
        eval("subs(diff(piecewise(x <= 0, -x, x < 1, x, 2*x), x), x, 2)"),
        "2"
    );

    // Point discontinuity before an open branch: must stay NaN at x = 0.
    assert_eq!(
        eval("subs(diff(piecewise(x == 0, 5, x < 1, x^2, 0), x), x, 0)"),
        "NaN"
    );
    assert_eq!(
        eval("subs(diff(piecewise(x == 0, 5, x < 1, x^2, 0), x), x, 1/2)"),
        "1"
    );

    // Symbolic breakpoints: derivative at x = a must stay undefined (NaN).
    assert_eq!(
        eval("subs(diff(piecewise(x <= a, -x, x < b, x, 2*x), x), x, a)"),
        "NaN"
    );

    // Complement with empty interior (`x ~= 0` followed by otherwise `5`): must stay NaN at x = 0.
    assert_eq!(
        eval("subs(diff(piecewise(x ~= 0, x^2, 5), x), x, 0)"),
        "NaN"
    );
    assert_eq!(eval("subs(diff(piecewise(x ~= 0, x^2, 5), x), x, 3)"), "6");
}

// ============================================================================
// Item 9: Generated heaviside code respects HeavisideAtOrigin preference
// ============================================================================

#[test]
fn sym4_fxb_item9_heaviside_origin_pref() {
    let mut ctx = Context::default();
    let h = eval_str("heaviside(x)", &mut ctx).unwrap();
    let names = HashMap::new();
    let lim = Limits::default();

    for (pref_expr, want_at_zero) in [
        (Expr::int(1), 1.0),
        (Expr::int(0), 0.0),
        (Expr::rational(1, 2), 0.5),
        (Expr::nan(), f64::NAN),
    ] {
        let opts = CodeOpts {
            heaviside_at_origin: pref_expr,
            ..CodeOpts::default()
        };
        let code = expr_code_with_opts(&h.data[0], &names, &lim, &opts).unwrap();
        assert_close(
            eval_mcode_scalar(&code, &[("x".into(), 0.0)].into()),
            want_at_zero,
            &format!("heaviside(0) with code={code}"),
        );
        assert_close(
            eval_mcode_scalar(&code, &[("x".into(), -2.0)].into()),
            0.0,
            &format!("heaviside(-2) with code={code}"),
        );
        assert_close(
            eval_mcode_scalar(&code, &[("x".into(), 2.0)].into()),
            1.0,
            &format!("heaviside(2) with code={code}"),
        );
        assert_close(
            eval_mcode_scalar(&code, &[("x".into(), f64::NAN)].into()),
            f64::NAN,
            &format!("heaviside(NaN) with code={code}"),
        );
    }

    // Also through optimize_code_list_with_opts
    let h2 = eval_str("heaviside(sin(x)) + sin(x)", &mut ctx).unwrap();
    let opts1 = CodeOpts {
        heaviside_at_origin: Expr::int(1),
        ..CodeOpts::default()
    };
    let opt = optimize_code_list_with_opts(&[h2], &names, &HashSet::new(), &lim, &opts1).unwrap();
    let mut env: HashMap<String, f64> = [("x".into(), 0.0)].into();
    for (v, rhs) in &opt.temps {
        let val = eval_mcode_scalar(rhs, &env);
        env.insert(v.clone(), val);
    }
    assert_close(
        eval_mcode_scalar(&opt.outputs[0], &env),
        1.0,
        "optimized heaviside(sin(0)) + sin(0) with origin=1",
    );
}

// ============================================================================
// Item 10: Optimize temporaries must not shadow Func::Named callable heads
// ============================================================================

#[test]
fn sym4_fxb_item10_cse_reserves_callable_names() {
    let mut ctx = Context::default();
    let f1 = eval_str("sin(x)", &mut ctx).unwrap();
    let f2 = eval_str("t2(x) + sin(x)", &mut ctx).unwrap();
    let opt = optimize_code_list(
        &[f1, f2],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        opt.temps.iter().all(|(v, _)| v != "t2"),
        "CSE must not allocate temporary 't2' when t2(x) is called: {:?}",
        opt.temps
    );
    assert!(
        opt.outputs[1].contains("t2(x)"),
        "second output must still call t2(x): {}",
        opt.outputs[1]
    );

    // Repeated callable t2(x) must be hoisted to a non-colliding temporary (t3, not t2).
    let g1 = eval_str("t2(x) + t2(x)^2", &mut ctx).unwrap();
    let opt2 = optimize_code_list(
        &[g1],
        &HashMap::new(),
        &HashSet::new(),
        &Limits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        opt2.temps.iter().all(|(v, _)| v != "t2"),
        "repeated t2(x) must not hoist to t2: {:?}",
        opt2.temps
    );
    assert!(
        opt2.temps.iter().any(|(_, rhs)| rhs == "t2(x)"),
        "repeated t2(x) should still be CSE'd: {:?}",
        opt2.temps
    );
}

// ============================================================================
// Item 11: Piecewise masks must not trust exact constants that overflow double
// ============================================================================

#[test]
fn sym4_fxb_item11_piecewise_overflow_const_safe() {
    let mut ctx = Context::default();
    let pw = eval_str("piecewise(x > 0, 10^400, 7)", &mut ctx).unwrap();
    let code = array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), -1.0)].into()),
        7.0,
        &format!("piecewise(x>0, 10^400, 7) at x=-1, code={code}"),
    );
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 1.0)].into()),
        f64::INFINITY,
        &format!("piecewise(x>0, 10^400, 7) at x=1, code={code}"),
    );

    let pw_neg = eval_str("piecewise(x > 0, -10^400, 7)", &mut ctx).unwrap();
    let code_neg = array_code(&pw_neg, &HashMap::new(), &Limits::default()).unwrap();
    assert_close(
        eval_mcode_scalar(&code_neg, &[("x".into(), -1.0)].into()),
        7.0,
        "piecewise(x>0, -10^400, 7) at x=-1",
    );
    assert_close(
        eval_mcode_scalar(&code_neg, &[("x".into(), 1.0)].into()),
        f64::NEG_INFINITY,
        "piecewise(x>0, -10^400, 7) at x=1",
    );
}

// ============================================================================
// Item 12: Pulse generated code handles runtime degenerate bounds and NaN
// ============================================================================

#[test]
fn sym4_fxb_item12_pulse_degenerate_bounds_and_nan() {
    let mut ctx = Context::default();
    let lim = Limits::default();
    let names = HashMap::new();

    // Generic triangularPulse(a, b, c, x) evaluated at degenerate bounds a == b and b == c
    let tp = eval_str("triangularPulse(a, b, c, x)", &mut ctx).unwrap();
    let tp_code = array_code(&tp, &names, &lim).unwrap();
    let eval_tp = |a: f64, b: f64, c: f64, x: f64| -> f64 {
        eval_mcode_scalar(
            &tp_code,
            &[
                ("a".into(), a),
                ("b".into(), b),
                ("c".into(), c),
                ("x".into(), x),
            ]
            .into(),
        )
    };
    // Falling ramp a == b < c
    assert_close(eval_tp(0.0, 0.0, 2.0, 1.0), 0.5, "tp(0,0,2,1)");
    assert_close(eval_tp(0.0, 0.0, 2.0, 0.0), 0.5, "tp(0,0,2,0)");
    assert_close(eval_tp(0.0, 0.0, 2.0, -1.0), 0.0, "tp(0,0,2,-1)");
    assert_close(eval_tp(0.0, 0.0, 2.0, 2.0), 0.0, "tp(0,0,2,2)");
    // Rising ramp a < b == c
    assert_close(eval_tp(0.0, 2.0, 2.0, 1.0), 0.5, "tp(0,2,2,1)");
    assert_close(eval_tp(0.0, 2.0, 2.0, 2.0), 0.5, "tp(0,2,2,2)");
    assert_close(eval_tp(0.0, 2.0, 2.0, 0.0), 0.0, "tp(0,2,2,0)");
    // Completely degenerate a == b == c or reversed
    assert_close(eval_tp(1.0, 1.0, 1.0, 1.0), 0.0, "tp(1,1,1,1)");
    assert_close(eval_tp(2.0, 1.0, 0.0, 1.0), 0.0, "tp(2,1,0,1)");
    // Ordinary triangle + Inf + NaN
    assert_close(eval_tp(0.0, 1.0, 2.0, 1.0), 1.0, "tp(0,1,2,1)");
    assert_close(eval_tp(0.0, 1.0, 2.0, 0.5), 0.5, "tp(0,1,2,0.5)");
    assert_close(eval_tp(0.0, 1.0, 2.0, f64::INFINITY), 0.0, "tp(0,1,2,Inf)");
    assert_close(eval_tp(0.0, 1.0, 2.0, f64::NAN), f64::NAN, "tp(0,1,2,NaN)");
    assert_close(eval_tp(f64::NAN, 1.0, 2.0, 1.0), f64::NAN, "tp(NaN,1,2,1)");

    // rectangularPulse(x) at NaN must return NaN (matching symbolic evaluator)
    let rp = eval_str("rectangularPulse(x)", &mut ctx).unwrap();
    let rp_code = array_code(&rp, &names, &lim).unwrap();
    assert_close(
        eval_mcode_scalar(&rp_code, &[("x".into(), f64::NAN)].into()),
        f64::NAN,
        &format!("rp(NaN), code={rp_code}"),
    );
    assert_close(
        eval_mcode_scalar(&rp_code, &[("x".into(), 0.0)].into()),
        1.0,
        "rp(0)",
    );
    assert_close(
        eval_mcode_scalar(&rp_code, &[("x".into(), 0.5)].into()),
        0.5,
        "rp(0.5)",
    );

    // 3-arg rectangularPulse(a, b, x) propagates NaN from any argument.
    let rp3 = eval_str("rectangularPulse(a, b, x)", &mut ctx).unwrap();
    let rp3_code = array_code(&rp3, &names, &lim).unwrap();
    for (a, b, x) in [
        (f64::NAN, 1.0, 0.5),
        (0.0, f64::NAN, 0.5),
        (0.0, 1.0, f64::NAN),
    ] {
        assert_close(
            eval_mcode_scalar(
                &rp3_code,
                &[("a".into(), a), ("b".into(), b), ("x".into(), x)].into(),
            ),
            f64::NAN,
            &format!("rp3({a},{b},{x})"),
        );
    }
}

// ============================================================================
// Item 13: Linear-size emission, shared byte budget, and cancellation
// ============================================================================

#[test]
fn sym4_fxb_item13_nested_heaviside_linear_and_budget() {
    let ctx = Context::default();
    let lim = Limits::default();
    let names = HashMap::new();

    // Build 20-deep nested heaviside(heaviside(...(x)...))
    let mut g = Expr::sym("x");
    for _ in 0..20 {
        g = matsym::piecewise::eval_heaviside(&g, &ctx).unwrap();
    }
    let code = expr_code_with_opts(&g, &names, &lim, &CodeOpts::default()).unwrap();
    // Linear in depth (~1-2 KB), never 3^20 (~3.5 GB).
    assert!(
        code.len() < 10_000,
        "20-deep heaviside blew up to {} bytes",
        code.len()
    );
    // At x = 1: heaviside(1) = 1 -> 1 -> ... -> 1
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), 1.0)].into()),
        1.0,
        "20-deep heaviside(1)",
    );
    // At x = -1: heaviside(-1) = 0, then heaviside(0) = 0.5, then heaviside(0.5) = 1 -> ... -> 1
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), -1.0)].into()),
        1.0,
        "20-deep heaviside(-1)",
    );
    // At x = NaN -> NaN
    assert_close(
        eval_mcode_scalar(&code, &[("x".into(), f64::NAN)].into()),
        f64::NAN,
        "20-deep heaviside(NaN)",
    );

    // Flat 50-branch piecewise must emit linearly, not quadratically.
    let mut pw_args = Vec::with_capacity(101);
    for k in 0..50 {
        pw_args.push(Expr::rel(matsym::RelOp::Lt, &Expr::sym("x"), &Expr::int(k)));
        pw_args.push(Expr::int(k));
    }
    pw_args.push(Expr::int(50));
    let pw = matsym::piecewise::eval_piecewise(&pw_args, &ctx).unwrap();
    let pw_code = expr_code_with_opts(&pw, &names, &lim, &CodeOpts::default()).unwrap();
    assert!(
        pw_code.len() < 8_000,
        "50-branch piecewise should be linear, got {} bytes",
        pw_code.len()
    );
    assert_close(
        eval_mcode_scalar(&pw_code, &[("x".into(), 25.5)].into()),
        26.0,
        "50-branch piecewise at 25.5",
    );

    // Tight byte budget produces a clean error (never panics or OOMs).
    let tight = CodeOpts {
        max_bytes: 120,
        ..CodeOpts::default()
    };
    let err = expr_code_with_opts(&g, &names, &lim, &tight).unwrap_err();
    assert!(
        matches!(err, SymError::Invalid(_)),
        "expected budget error, got {err:?}"
    );

    // Deep binary DAG with 2^25 tree paths hits the shared byte budget cleanly without OOM/hang.
    let mut dag = Expr::sym("x");
    for _ in 0..25 {
        let s = Expr::call("sin", vec![dag.clone()]);
        let c = Expr::call("cos", vec![dag]);
        dag = Expr::from_node(matsym::Node::Add(vec![s, c]));
    }
    let dag_err = expr_code_with_opts(&dag, &names, &lim, &CodeOpts::default()).unwrap_err();
    assert!(
        matches!(dag_err, SymError::Invalid(_)),
        "expected budget error for 2^25 DAG, got {dag_err:?}"
    );

    // Depth limit is preserved across nested heaviside (never reset on recursion).
    let shallow_lim = Limits {
        max_depth: 5,
        ..Limits::default()
    };
    let depth_err =
        expr_code_with_opts(&g, &names, &shallow_lim, &CodeOpts::default()).unwrap_err();
    assert!(
        matches!(depth_err, SymError::TooDeep { limit: 5 }),
        "expected TooDeep(5), got {depth_err:?}"
    );

    // Cooperative cancellation produces SymError::Cancelled.
    let cancel = AtomicBool::new(true);
    let cancel_opts = CodeOpts {
        cancel: Some(&cancel),
        ..CodeOpts::default()
    };
    let arr = matsym::SymArray::scalar(g);
    let err = code_list_with_opts(&[arr], &names, &lim, &cancel_opts).unwrap_err();
    assert!(
        matches!(err, SymError::Cancelled),
        "expected Cancelled, got {err:?}"
    );
}
