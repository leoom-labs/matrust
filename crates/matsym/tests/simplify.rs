//! c6 simplify, combine, rewrite. Every simplify input is checked for value equality (numeric
//! agreement at 3 complex points with an evaluator independent of the engine) and for
//! `complexity(result) <= complexity(input)`, plus idempotence. Options, errors, cancellation, and the
//! doc-page examples that need text arguments (case files cannot spell them) are here too; printed
//! shapes of the other doc examples are in tests/cases/simplify.tsv (checked by SymPy).

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use matsym::expr::{Const, Func, Node};
use matsym::funcs::{self, Arg};
use matsym::simplify::complexity;
use matsym::*;

// ---------------------------------------------------------------- helpers

fn ctx() -> Context {
    Context::default()
}

fn sa(text: &str) -> SymArray {
    eval_str(text, &mut ctx()).unwrap()
}

fn e(text: &str) -> Expr {
    sa(text).data[0].clone()
}

fn s(text: &str) -> Arg {
    Arg::Sym(sa(text))
}

fn t(text: &str) -> Arg {
    Arg::Text(text.to_string())
}

fn call(name: &str, args: Vec<Arg>) -> Result<SymArray, SymError> {
    let mut c = ctx();
    let out = funcs::call(name, &args, 1, &mut c).expect("registered")?;
    match out.into_iter().next() {
        Some(Arg::Sym(a)) => Ok(a),
        other => panic!("unexpected output {other:?}"),
    }
}

fn show(a: &SymArray) -> String {
    array_rows(a).join("; ")
}

fn simp(text: &str) -> Expr {
    call("simplify", vec![s(text)]).unwrap().data[0].clone()
}

fn printed(name: &str, args: Vec<Arg>) -> String {
    match call(name, args) {
        Ok(a) => show(&a),
        Err(err) => format!("error: {err}"),
    }
}

// ---- a small complex evaluator (independent of the engine's numerics)

#[derive(Clone, Copy, Debug)]
struct C(f64, f64);

impl C {
    fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn div(self, o: C) -> C {
        let d = o.0 * o.0 + o.1 * o.1;
        C(
            (self.0 * o.0 + self.1 * o.1) / d,
            (self.1 * o.0 - self.0 * o.1) / d,
        )
    }
    fn exp(self) -> C {
        let m = self.0.exp();
        C(m * self.1.cos(), m * self.1.sin())
    }
    fn log(self) -> C {
        C(self.0.hypot(self.1).ln(), self.1.atan2(self.0))
    }
    fn pow(self, o: C) -> C {
        if self.0 == 0.0 && self.1 == 0.0 {
            return C(0.0, 0.0);
        }
        // exact integer powers keep accuracy
        if o.1 == 0.0 && o.0.fract() == 0.0 && o.0.abs() <= 64.0 {
            let mut r = C(1.0, 0.0);
            for _ in 0..(o.0.abs() as i64) {
                r = r.mul(self);
            }
            return if o.0 < 0.0 { C(1.0, 0.0).div(r) } else { r };
        }
        o.mul(self.log()).exp()
    }
    fn sin(self) -> C {
        // sin z = (e^{iz} - e^{-iz}) / 2i
        let iz = C(-self.1, self.0);
        let a = iz.exp();
        let b = C(-iz.0, -iz.1).exp();
        C(a.0 - b.0, a.1 - b.1).div(C(0.0, 2.0))
    }
    fn cos(self) -> C {
        let iz = C(-self.1, self.0);
        let a = iz.exp();
        let b = C(-iz.0, -iz.1).exp();
        C((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
    }
    fn sinh(self) -> C {
        let a = self.exp();
        let b = C(-self.0, -self.1).exp();
        C((a.0 - b.0) / 2.0, (a.1 - b.1) / 2.0)
    }
    fn cosh(self) -> C {
        let a = self.exp();
        let b = C(-self.0, -self.1).exp();
        C((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
    }
    fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
}

fn value(x: &Expr, point: &dyn Fn(&str) -> C) -> C {
    let one = C(1.0, 0.0);
    match x.node() {
        Node::Num(_) => {
            let (re, im) = matsym::convert::to_complex(x, &Limits::default()).unwrap();
            C(re, im)
        }
        Node::Sym(n) => point(n),
        Node::Const(Const::Pi) => C(std::f64::consts::PI, 0.0),
        Node::Const(Const::E) => C(std::f64::consts::E, 0.0),
        Node::Const(_) => C(f64::NAN, 0.0),
        Node::Add(v) => v
            .iter()
            .fold(C(0.0, 0.0), |acc, k| acc.add(value(k, point))),
        Node::Mul(v) => v.iter().fold(one, |acc, k| acc.mul(value(k, point))),
        Node::Pow(b, p) => value(b, point).pow(value(p, point)),
        Node::Fn(f, a) => {
            let z = value(&a[0], point);
            match f {
                Func::Sin => z.sin(),
                Func::Cos => z.cos(),
                Func::Tan => z.sin().div(z.cos()),
                Func::Cot => z.cos().div(z.sin()),
                Func::Sec => one.div(z.cos()),
                Func::Csc => one.div(z.sin()),
                Func::Sinh => z.sinh(),
                Func::Cosh => z.cosh(),
                Func::Tanh => z.sinh().div(z.cosh()),
                Func::Coth => z.cosh().div(z.sinh()),
                Func::Exp => z.exp(),
                Func::Log => z.log(),
                Func::Abs => C(z.abs(), 0.0),
                Func::Conj => C(z.0, -z.1),
                Func::Atan => {
                    // atan z = (i/2) (log(1 - iz) - log(1 + iz))
                    let iz = C(-z.1, z.0);
                    let d = C(1.0 - iz.0, -iz.1).log();
                    let u = C(1.0 + iz.0, iz.1).log();
                    C(0.0, 0.5).mul(C(d.0 - u.0, d.1 - u.1))
                }
                Func::Asin => {
                    // asin z = -i log(iz + sqrt(1 - z^2))
                    let r = C(1.0, 0.0).add(C(-1.0, 0.0).mul(z.mul(z))).pow(C(0.5, 0.0));
                    C(0.0, -1.0).mul(C(-z.1, z.0).add(r).log())
                }
                Func::Acos => {
                    let r = C(1.0, 0.0).add(C(-1.0, 0.0).mul(z.mul(z))).pow(C(0.5, 0.0));
                    C(0.0, -1.0).mul(z.add(C(0.0, 1.0).mul(r)).log())
                }
                // principal-branch definitions (MATLAB doc): atanh, acot = atan(1/z)
                Func::Atanh => {
                    let u = C(1.0 + z.0, z.1).log();
                    let d = C(1.0 - z.0, -z.1).log();
                    C((u.0 - d.0) / 2.0, (u.1 - d.1) / 2.0)
                }
                Func::Acot => {
                    let w = one.div(z);
                    let iz = C(-w.1, w.0);
                    let d = C(1.0 - iz.0, -iz.1).log();
                    let u = C(1.0 + iz.0, iz.1).log();
                    C(0.0, 0.5).mul(C(d.0 - u.0, d.1 - u.1))
                }
                _ => C(f64::NAN, 0.0),
            }
        }
        _ => C(f64::NAN, 0.0),
    }
}

const POINTS: [[(f64, f64); 4]; 3] = [
    [(0.7, 0.3), (1.3, -0.2), (0.4, 0.9), (1.1, 0.15)],
    [(1.9, -0.4), (0.6, 0.5), (1.2, -0.7), (0.35, 0.2)],
    [(0.45, 0.8), (1.7, 0.1), (0.9, -0.35), (1.4, -0.6)],
];

fn at(k: usize) -> impl Fn(&str) -> C {
    move |n: &str| {
        let slot = match n {
            "x" => 0,
            "y" => 1,
            "a" => 2,
            "b" => 3,
            "c" => 1,
            _ => 2,
        };
        let (re, im) = POINTS[k][slot];
        C(re, im)
    }
}

fn assert_same_value(a: &Expr, b: &Expr, what: &str) {
    for k in 0..3 {
        let p = at(k);
        let (va, vb) = (value(a, &p), value(b, &p));
        let d = C(va.0 - vb.0, va.1 - vb.1).abs();
        assert!(
            d <= 1e-9 * (1.0 + vb.abs()),
            "{what}: {} != {} at point {k}: {va:?} vs {vb:?}",
            to_matlab(a),
            to_matlab(b)
        );
    }
}

/// simplify keeps the value, never grows the complexity, and is idempotent.
fn check(input: &str) {
    let x = e(input);
    let r = simp(input);
    assert_same_value(&x, &r, input);
    assert!(
        complexity(&r) <= complexity(&x),
        "{input}: result {} is larger",
        to_matlab(&r)
    );
    let again = call("simplify", vec![Arg::Sym(SymArray::scalar(r.clone()))]).unwrap();
    assert_eq!(again.data[0], r, "{input}: simplify is not idempotent");
}

macro_rules! eq_cases {
    ($($name:ident: $input:expr;)*) => {
        $( #[test] fn $name() { check($input); } )*
    };
}

// ---------------------------------------------------------------- equality + size, 45 inputs

eq_cases! {
    trig_pythagoras: "sin(x)^2 + cos(x)^2";
    trig_pythagoras_scaled: "3*sin(x)^2 + 3*cos(x)^2 + y";
    trig_cos_double: "cos(x)^2 - sin(x)^2";
    trig_sin_double: "2*sin(x)*cos(x)";
    trig_sin2_over_cos: "sin(2*x)/cos(x)";
    trig_tan_ratio: "sin(x)/cos(x)";
    trig_cot_ratio: "cos(x)/sin(x)";
    trig_tan_times_cos: "tan(x)*cos(x)";
    trig_one_minus_sin2: "1 - sin(x)^2";
    trig_fraction: "(1 - cos(x)^2)/sin(x)";
    trig_fourth_powers: "sin(x)^4 - cos(x)^4";
    trig_angle_sum_sin: "sin(x)*cos(y) + cos(x)*sin(y)";
    trig_angle_sum_cos: "cos(x)*cos(y) - sin(x)*sin(y)";
    trig_angle_diff_sin: "sin(x)*cos(y) - cos(x)*sin(y)";
    trig_doc_matrix_entry: "sin(x)*sin(2*x) + cos(x)*cos(2*x)";
    trig_sec_cos: "sec(x)*cos(x)";
    trig_tan2_plus1: "tan(x)^2 + 1";
    trig_cubic: "sin(x)^2*cos(x) + cos(x)^3";
    trig_half_angle_fraction: "sin(x)^2/(1 - cos(x))";
    trig_square_sum: "(sin(x) + cos(x))^2 - 2*sin(x)*cos(x)";
    trig_tan_over_sin: "tan(x)/sin(x)";
    rational_cancel: "(x^2 - 1)/(x - 1)";
    rational_cubic: "(x^3 - 1)/(x - 1)";
    rational_sum: "x/(x + 1) + 1/(x + 1)";
    rational_difference: "1/(x - 1) - 1/(x + 1)";
    rational_two_vars: "(a^2 - b^2)/(a + b)";
    rational_quartic: "(x^4 - 1)/(x^2 + 1)";
    rational_ratio: "(x^2 - 2*x + 1)/(x^2 - 1)";
    poly_squares: "(x + 1)^2 - (x - 1)^2";
    poly_cancel: "x*(x + 1) - x^2";
    poly_factorable: "x^2*y + x*y^2";
    exp_product: "exp(x)*exp(y)";
    exp_powers: "exp(x)^2*exp(-x)";
    exp_log: "exp(log(x))";
    exp_two_log: "exp(2*log(x))";
    exp_log_sum: "exp(log(x) + y)";
    exp_doc_sqrt: "exp(c*log(sqrt(a + b)))";
    exp_euler_cos: "(exp(x*i) + exp(-x*i))/2";
    exp_euler_sin: "(exp(x*i) - exp(-x*i))/(2*i)";
    exp_doc_tan: "((exp(-x*i)*i)/2 - (exp(x*i)*i)/2)/(exp(-x*i)/2 + exp(x*i)/2)";
    pow_sqrt_squared: "sqrt(x)*sqrt(x)";
    pow_nested: "(x^(1/2))^4";
    radical_small: "sqrt(sym(8)) + sqrt(sym(2))";
    radical_ratio: "sqrt(sym(12))/sqrt(sym(3))";
    radical_denest_plus: "sqrt(3 + 2*sqrt(sym(2)))";
    radical_denest_minus: "sqrt(5 - 2*sqrt(sym(6)))";
    radical_denest_sum: "sqrt(4 + 2*sqrt(sym(3))) - sqrt(sym(3))";
    radical_not_denestable: "sqrt(2 + sqrt(sym(2)))";
    hyp_angle_sum: "sinh(x)*cosh(y) + cosh(x)*sinh(y)";
    hyp_cosh_sum: "cosh(x)*cosh(y) + sinh(x)*sinh(y)";
    mixed_trig_rational: "(sin(x)^2 + cos(x)^2)/(x + 1) - 1/(x + 1)";
    mixed_exp_rational: "(exp(x)*exp(y) - exp(x + y))*x + x";
    unchanged_log_sum: "log(x^2) + log(x)";
    unchanged_atom: "x + y";
}

// ---------------------------------------------------------------- printed doc examples

#[test]
fn doc_simplify_shapes() {
    assert_eq!(to_matlab(&simp("sin(x)^2 + cos(x)^2")), "1");
    assert_eq!(to_matlab(&simp("exp(c*log(sqrt(a + b)))")), "(a + b)^(c/2)");
    assert_eq!(to_matlab(&simp("cos(x)^2 - sin(x)^2")), "cos(2*x)");
}

#[test]
fn doc_log_ignore_analytic_constraints() {
    let r = printed(
        "simplify",
        vec![
            s("log(x^2) + log(x)"),
            t("IgnoreAnalyticConstraints"),
            Arg::logical(true),
        ],
    );
    assert_eq!(r, "3*log(x)");
    // without the option the log rules do not apply (not valid for all complex x)
    assert_eq!(
        printed("simplify", vec![s("log(x^2) + log(x)")]),
        "log(x) + log(x^2)"
    );
}

#[test]
fn iac_sqrt_and_log_exp() {
    let iac = || vec![t("IgnoreAnalyticConstraints"), Arg::logical(true)];
    let mut a = vec![s("sqrt(x^2)")];
    a.extend(iac());
    assert_eq!(printed("simplify", a), "x");
    let mut b = vec![s("log(exp(x))")];
    b.extend(iac());
    assert_eq!(printed("simplify", b), "x");
    assert_eq!(printed("simplify", vec![s("sqrt(x^2)")]), "(x^2)^(1/2)");
    assert_eq!(printed("simplify", vec![s("log(exp(x))")]), "log(exp(x))");
}

#[test]
fn doc_steps_example_reaches_tan() {
    let f = "((exp(-x*i)*i)/2 - (exp(x*i)*i)/2)/(exp(-x*i)/2 + exp(x*i)/2)";
    for n in [1.0, 10.0, 30.0, 50.0] {
        let r = printed("simplify", vec![s(f), t("Steps"), Arg::scalar_f64(n)]);
        assert_eq!(r, "tan(x)", "Steps {n}");
    }
}

#[test]
fn doc_matrix_elementwise() {
    let m = "[(x^2 + 5*x + 6)/(x + 2), sin(x)*sin(2*x) + cos(x)*cos(2*x); (exp(-x*i)*i)/2 - (exp(x*i)*i)/2, sqrt(sym(16))]";
    let r = call("simplify", vec![s(m)]).unwrap();
    assert_eq!(r.dims, vec![2, 2]);
    assert_eq!(show(&r), "[ x + 3, cos(x)]; [sin(x),      4]");
}

// ---------------------------------------------------------------- options and errors

#[test]
fn steps_must_be_positive_integer() {
    for bad in [0.0, -1.0, 1.5] {
        assert_eq!(
            printed("simplify", vec![s("x"), t("Steps"), Arg::scalar_f64(bad)]),
            "error: Steps must be a positive integer."
        );
    }
}

#[test]
fn unknown_option_is_an_error() {
    assert_eq!(
        printed("simplify", vec![s("x"), t("Foo"), Arg::logical(true)]),
        "error: Invalid option 'Foo'."
    );
    assert_eq!(
        printed("simplify", vec![s("x"), t("Steps")]),
        "error: Option 'Steps' needs a value."
    );
    assert_eq!(
        printed("simplify", vec![]),
        "error: Not enough input arguments."
    );
}

#[test]
fn criterion_prefer_real() {
    let f = "(exp(x*i) + exp(-x*i))/2";
    let r = printed("simplify", vec![s(f), t("Criterion"), t("preferReal")]);
    assert_eq!(r, "cos(x)");
    assert_eq!(
        printed("simplify", vec![s(f), t("Criterion"), t("best")]),
        "error: Criterion must be 'default' or 'preferReal'."
    );
    assert_eq!(
        printed("simplify", vec![s(f), t("Criterion"), t("default")]),
        "cos(x)"
    );
}

#[test]
fn seconds_option_accepted() {
    assert_eq!(
        printed(
            "simplify",
            vec![s("sin(x)^2 + cos(x)^2"), t("Seconds"), Arg::scalar_f64(5.0)]
        ),
        "1"
    );
}

#[test]
fn all_option_lists_equivalent_forms() {
    let input = "cos(x)^4 - sin(x)^4";
    let r = call("simplify", vec![s(input), t("All"), Arg::logical(true)]).unwrap();
    assert!(r.numel() >= 2, "only {} forms", r.numel());
    assert_eq!(r.dims[1], 1, "column vector");
    assert_eq!(to_matlab(&r.data[0]), "cos(2*x)");
    let x = e(input);
    for f in r.data.iter() {
        assert_same_value(&x, f, "All form");
    }
    assert_eq!(
        printed("simplify", vec![s("[x, y]"), t("All"), Arg::logical(true)]),
        "error: simplify with 'All', true needs a scalar input."
    );
}

#[test]
fn elementwise_keeps_shape() {
    let r = call(
        "simplify",
        vec![s(
            "[x/x, (x^2 - 4)/(x - 2); sin(x)^2 + cos(x)^2, exp(x)*exp(-x)]",
        )],
    )
    .unwrap();
    assert_eq!(r.dims, vec![2, 2]);
    assert_eq!(show(&r), "[1, x + 2]; [1,     1]");
}

#[test]
fn numbers_and_atoms_unchanged() {
    for (i, o) in [
        ("sym(0)", "0"),
        ("x", "x"),
        ("sym(3)/4", "3/4"),
        ("pi", "pi"),
    ] {
        assert_eq!(printed("simplify", vec![s(i)]), o);
    }
}

#[test]
fn idempotence_over_inputs() {
    for input in [
        "sin(x)^2 + cos(x)^2 + tan(x)",
        "(x^2 - 1)/(x + 1) + exp(x)*exp(2*x)",
        "cos(x)^4 + 2*sin(x)^2*cos(x)^2 + sin(x)^4",
        "1/(x + 1) + 1/(x - 1)",
    ] {
        let r = simp(input);
        let r2 = call("simplify", vec![Arg::Sym(SymArray::scalar(r.clone()))]).unwrap();
        assert_eq!(r2.data[0], r, "{input}");
        assert_same_value(&e(input), &r, input);
    }
}

#[test]
fn cancel_flag_stops_huge_input() {
    let mut c = ctx();
    let big = eval_str(
        "(x + y + a + b + c + 1)^20*(sin(x) + cos(y))^8 + 1/(x + y)",
        &mut c,
    )
    .unwrap();
    let flag = c.cancel.clone();
    let start = Instant::now();
    let h = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        flag.store(true, Ordering::Relaxed);
    });
    let r = funcs::call("simplify", &[Arg::Sym(big)], 1, &mut c).expect("registered");
    h.join().unwrap();
    assert!(
        matches!(r, Err(SymError::Cancelled)),
        "not cancelled after {:?}: {:?}",
        start.elapsed(),
        r.map(|v| v.len())
    );
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "took {:?}",
        start.elapsed()
    );
}

#[test]
fn cancel_flag_set_before() {
    let mut c = ctx();
    c.cancel.store(true, Ordering::Relaxed);
    let r = funcs::call("simplify", &[s("sin(x)^2 + cos(x)^2")], 1, &mut c).expect("registered");
    assert_eq!(r, Err(SymError::Cancelled));
}

// ---------------------------------------------------------------- combine

#[test]
fn combine_default_powers() {
    assert_eq!(
        printed("combine", vec![s("sqrt(sym(2))*sqrt(sym(3))")]),
        "6^(1/2)"
    );
    assert_eq!(printed("combine", vec![s("exp(x)*exp(y)")]), "exp(x + y)");
    // x^y*y^y = (x*y)^y is not valid for all complex values
    assert_eq!(printed("combine", vec![s("x^y*y^y")]), "x^y*y^y");
    assert_eq!(
        printed(
            "combine",
            vec![
                s("x^y*y^y"),
                t("IgnoreAnalyticConstraints"),
                Arg::logical(true)
            ]
        ),
        "(x*y)^y"
    );
}

#[test]
fn combine_log_needs_constraints() {
    assert_eq!(
        printed("combine", vec![s("log(x) + log(y)"), t("log")]),
        "log(x) + log(y)"
    );
    assert_eq!(
        printed(
            "combine",
            vec![
                s("log(x) + log(y)"),
                t("log"),
                t("IgnoreAnalyticConstraints"),
                Arg::logical(true)
            ]
        ),
        "log(x*y)"
    );
    assert_eq!(
        printed("combine", vec![s("log(sym(2)) + log(sym(3))"), t("log")]),
        "log(6)"
    );
}

#[test]
fn combine_sincos_doc() {
    let r = call("combine", vec![s("sin(a)*cos(b) + sin(b)^2"), t("sincos")]).unwrap();
    assert_same_value(&e("sin(a)*cos(b) + sin(b)^2"), &r.data[0], "sincos");
    assert_eq!(show(&r), "sin(a + b)/2 - cos(2*b)/2 + sin(a - b)/2 + 1/2");
}

#[test]
fn combine_sinhcosh() {
    let input = "sinh(a)*cosh(b) + cosh(a)*cosh(b)";
    let r = call("combine", vec![s(input), t("sinhcosh")]).unwrap();
    assert_same_value(&e(input), &r.data[0], "sinhcosh");
    assert!(!show(&r).contains('*') || !show(&r).contains("sinh(a)*"));
}

#[test]
fn combine_exp_gamma_atan() {
    assert_eq!(
        printed("combine", vec![s("exp(x)^3*exp(y)"), t("exp")]),
        "exp(3*x + y)"
    );
    assert_eq!(
        printed("combine", vec![s("x*gamma(x)"), t("gamma")]),
        "gamma(x + 1)"
    );
    assert_eq!(
        printed(
            "combine",
            vec![s("atan(sym(1)/2) + atan(sym(1)/3)"), t("atan")]
        ),
        "pi/4"
    );
}

#[test]
fn combine_errors() {
    assert_eq!(
        printed("combine", vec![s("x"), t("int")]),
        "error: combine with target 'int' is not supported yet."
    );
    assert_eq!(
        printed("combine", vec![s("x"), t("foo")]),
        "error: Target must be one of 'atan', 'exp', 'gamma', 'int', 'log', 'pow', 'sincos', 'sinhcosh'."
    );
}

// ---------------------------------------------------------------- rewrite

fn rw(input: &str, target: &str) -> String {
    let r = call("rewrite", vec![s(input), t(target)]).unwrap();
    if !matches!(target, "sqrt") {
        assert_same_value(&e(input), &r.data[0], &format!("rewrite {input} {target}"));
    }
    show(&r)
}

#[test]
fn rewrite_exp_targets() {
    assert_eq!(rw("sin(x)", "exp"), "(exp(-x*1i)*1i)/2 - (exp(x*1i)*1i)/2");
    assert_eq!(rw("cos(x)", "exp"), "exp(-x*1i)/2 + exp(x*1i)/2");
    rw("tan(x)", "exp");
    rw("sinh(x) + cosh(x)", "exp");
    rw("tanh(x)", "exp");
}

#[test]
fn rewrite_log_targets() {
    assert_eq!(rw("acos(x)", "log"), "-log(x + (1 - x^2)^(1/2)*1i)*1i");
    rw("atan(x)", "log");
    rw("asin(x)", "log");
}

#[test]
fn rewrite_trig_targets() {
    assert_eq!(rw("cos(x)", "sin"), "1 - 2*sin(x/2)^2");
    rw("sin(x)", "tan");
    rw("cos(x)", "tan");
    rw("sin(x)", "cot");
    rw("tan(x)", "sincos");
    rw("sin(x)", "cos");
    assert_eq!(rw("tan(x)", "sincos"), "sin(x)/cos(x)");
}

#[test]
fn rewrite_hyperbolic_and_inverse_targets() {
    rw("exp(x)", "sinhcosh");
    rw("tanh(x)", "sinhcosh");
    rw("sinh(x)", "tanh");
    rw("exp(x)", "sincos");
    assert_eq!(rw("acos(x)", "asin"), "pi/2 - asin(x)");
    rw("asin(x)", "acos");
    rw("abs(x)", "sqrt");
}

#[test]
fn rewrite_unsupported_and_invalid_targets() {
    for tgt in ["nchoosek", "factorial"] {
        assert_eq!(
            printed("rewrite", vec![s("x"), t(tgt)]),
            format!("error: rewrite with target '{tgt}' is not supported yet.")
        );
    }
    assert_eq!(
        printed("rewrite", vec![s("x"), t("bogus")]),
        "error: Invalid target 'bogus'."
    );
    assert_eq!(
        printed("rewrite", vec![s("x")]),
        "error: Not enough input arguments."
    );
}

#[test]
fn rewrite_every_target_keeps_value() {
    for (i, tg) in [
        ("tan(x)", "exp"),
        ("cot(x)", "exp"),
        ("sinh(x)", "exp"),
        ("tanh(x)", "exp"),
        ("atan(x)", "log"),
        ("asin(x)", "log"),
        ("sin(x)", "tan"),
        ("cos(x)", "tan"),
        ("sin(x)", "cot"),
        ("cos(x)", "cot"),
        ("sin(x)", "cos"),
        ("exp(x)", "sinhcosh"),
        ("tanh(x)", "sinhcosh"),
        ("sinh(x)", "tanh"),
        ("cosh(x)", "tanh"),
        ("exp(x)", "sincos"),
        ("asin(x)", "acos"),
        ("atanh(x)", "log"),
        ("acot(x)", "atan"),
        ("atan(x)", "acot"),
        ("tan(x)", "sin"),
        ("sec(x) + csc(x)", "sincos"),
        ("sinh(x)", "sincos"),
    ] {
        rw(i, tg);
    }
    assert_eq!(rw("tan(x)", "exp"), "-(exp(x*2i)*1i - 1i)/(exp(x*2i) + 1)");
    assert_eq!(rw("sinh(x)", "exp"), "exp(x)/2 - exp(-x)/2");
    assert_eq!(rw("sin(x)", "tan"), "(2*tan(x/2))/(tan(x/2)^2 + 1)");
    assert_eq!(rw("cos(x)", "tan"), "-(tan(x/2)^2 - 1)/(tan(x/2)^2 + 1)");
    assert_eq!(rw("exp(x)", "sincos"), "cos(x*1i) - sin(x*1i)*1i");
    assert_eq!(rw("abs(x)", "sqrt"), "(x*conj(x))^(1/2)");
}

#[test]
fn combine_value_checks() {
    for (i, tg) in [
        ("sinh(a)*cosh(b) + cosh(a)*cosh(b)", "sinhcosh"),
        ("cos(x)^2", "sincos"),
        ("sin(x)*sin(y)", "sincos"),
        ("cos(x)^3*sin(x)", "sincos"),
        ("exp(x)*exp(2*y)^2", "exp"),
    ] {
        let r = call("combine", vec![s(i), t(tg)]).unwrap();
        assert_same_value(&e(i), &r.data[0], i);
    }
    assert_eq!(
        printed("combine", vec![s("cos(x)^2"), t("sincos")]),
        "cos(2*x)/2 + 1/2"
    );
}

// ---------------------------------------------------------------- coord fix round (review must-fix)

#[test]
fn rewrite_exp_and_hyperbolic_to_sin() {
    // doc example rewrite(exp(x),'sin'): 1 - 2*sin((x*1i)/2)^2 - sin(x*1i)*1i (value + no exp left)
    let r = rw("exp(x)", "sin");
    assert!(!r.contains("exp") && !r.contains("cos"), "{r}");
    for f in ["sinh(x)", "cosh(x)", "tanh(x)", "coth(x)"] {
        let r = rw(f, "sin");
        assert!(!r.contains('h') && !r.contains("cos"), "{f} -> {r}");
    }
    recip("sin");
}

/// sech/csch: the test evaluator has no sech/csch, so compare with 1/cosh, 1/sinh.
fn recip(target: &str) {
    for (f, same) in [("sech(x)", "1/cosh(x)"), ("csch(x)", "1/sinh(x)")] {
        let r = call("rewrite", vec![s(f), t(target)]).unwrap();
        assert_same_value(&e(same), &r.data[0], &format!("rewrite {f} {target}"));
        let out = show(&r);
        assert!(!out.contains('h'), "{f} -> {out}");
    }
}

#[test]
fn rewrite_reciprocal_hyperbolic_to_sincos() {
    let r = rw("coth(x)", "sincos");
    assert!(!r.contains('h'), "coth -> {r}");
    recip("sincos");
}

#[test]
fn rewrite_circular_to_sinhcosh() {
    for f in ["sin(x)", "cos(x)", "tan(x)", "cot(x)", "sec(x)", "csc(x)"] {
        let r = rw(f, "sinhcosh");
        assert!(r.contains("sinh") || r.contains("cosh"), "{f} -> {r}");
    }
}

#[test]
fn combine_sincos_high_power_is_never_truncated() {
    // cos(x)^65 has value -1 at x = pi; the old 64-factor cap returned 1
    let r = call("combine", vec![s("cos(x)^65"), t("sincos")]).unwrap();
    assert_same_value(&e("cos(x)^65"), &r.data[0], "combine cos(x)^65 sincos");
    let r = call("combine", vec![s("cos(x)^65*sin(x)"), t("sincos")]).unwrap();
    assert_same_value(
        &e("cos(x)^65*sin(x)"),
        &r.data[0],
        "combine cos^65*sin sincos",
    );
}

/// optimtraj simpleWalker `simplify(ddq2)`: Pythagoras on the expanded sum took 188 s per candidate.
#[test]
fn simple_walker_ddq2_fast() {
    let input = "((d*l*m*cos(q1)*cos(q2) + d*l*m*sin(q1)*sin(q2))*(d*dq1^2*l*m*cos(q1)*sin(q2) - d*dq1^2*l*m*cos(q2)*sin(q1) - d*dq2^2*l*m*cos(q1)*sin(q2) + d*dq2^2*l*m*cos(q2)*sin(q1) - d*g*m*sin(q1) - d*g*m*sin(q2) + 2*g*l*m*sin(q1)) - (d*dq1^2*l*m*cos(q1)*sin(q2) - d*dq1^2*l*m*cos(q2)*sin(q1) - d*g*m*sin(q2) + u)*(2*d*l*m*cos(q1)^2 - d^2*m*cos(q1)^2 - d^2*m*sin(q1)^2 + 2*d*l*m*sin(q1)^2 + d*l*m*cos(q1)*cos(q2) + d*l*m*sin(q1)*sin(q2) - 2*l^2*m*cos(q1)^2 - 2*l^2*m*sin(q1)^2 - I))/(d^4*m^2*cos(q1)^2*cos(q2)^2 + d^4*m^2*cos(q1)^2*sin(q2)^2 + d^4*m^2*cos(q2)^2*sin(q1)^2 + d^4*m^2*sin(q1)^2*sin(q2)^2 - 2*d^3*l*m^2*cos(q1)^2*cos(q2)^2 - 2*d^3*l*m^2*cos(q1)^2*sin(q2)^2 - 2*d^3*l*m^2*cos(q2)^2*sin(q1)^2 - 2*d^3*l*m^2*sin(q1)^2*sin(q2)^2 + d^2*l^2*m^2*cos(q1)^2*cos(q2)^2 + 2*d^2*l^2*m^2*cos(q1)^2*sin(q2)^2 + 2*d^2*l^2*m^2*cos(q2)^2*sin(q1)^2 + d^2*l^2*m^2*sin(q1)^2*sin(q2)^2 - 2*d^2*l^2*m^2*cos(q1)*cos(q2)*sin(q1)*sin(q2) + I*d^2*m*cos(q1)^2 + I*d^2*m*cos(q2)^2 + I*d^2*m*sin(q1)^2 + I*d^2*m*sin(q2)^2 - 2*I*d*l*m*cos(q1)^2 - 2*I*d*l*m*sin(q1)^2 + 2*I*l^2*m*cos(q1)^2 + 2*I*l^2*m*sin(q1)^2 + I^2)";
    let start = Instant::now();
    check(input);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    let r = to_matlab(&simp(input));
    assert!(!r.contains("sin(q2)^2"), "{r}");
}
