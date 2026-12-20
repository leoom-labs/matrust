//! vpa / digits (c7): kernels against mpmath references (tests/vpa_refs.txt from
//! tool/refs/symbolic/vpa_refs.py), display shapes, contagion, digits, limits, errors.
//! Kernel values must match the reference to the last displayed digit (round half to even).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use matsym::float::sci_text;
use matsym::{Context, Expr, Node, array_rows, eval_str, to_matlab};

fn render(ctx: &mut Context, input: &str) -> String {
    match eval_str(input, ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn show(input: &str) -> String {
    render(&mut Context::default(), input)
}

struct Ref {
    input: String,
    d: u32,
    re: String,
    im: String,
}

fn refs() -> &'static BTreeMap<String, Vec<Ref>> {
    static R: OnceLock<BTreeMap<String, Vec<Ref>>> = OnceLock::new();
    R.get_or_init(|| {
        let text = include_str!("vpa_refs.txt");
        let mut m: BTreeMap<String, Vec<Ref>> = BTreeMap::new();
        for line in text.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            assert_eq!(f.len(), 5, "bad ref line {line}");
            m.entry(f[0].to_string()).or_default().push(Ref {
                input: f[1].to_string(),
                d: f[2].parse().unwrap(),
                re: f[3].to_string(),
                im: f[4].to_string(),
            });
        }
        m
    })
}

/// Every reference of `kind` at digit count `d`.
fn check(kind: &str, d: u32) {
    let list = refs()
        .get(kind)
        .unwrap_or_else(|| panic!("no refs for {kind}"));
    let mut n = 0;
    let mut bad = Vec::new();
    for r in list.iter().filter(|r| r.d == d) {
        n += 1;
        let mut ctx = Context::default();
        let a = eval_str(&format!("vpa({}, {})", r.input, r.d), &mut ctx)
            .unwrap_or_else(|e| panic!("{}: {e}", r.input));
        let e = &a.data[0];
        let Node::Num(num) = e.node() else {
            bad.push(format!("{} -> not a number: {}", r.input, to_matlab(e)));
            continue;
        };
        assert_eq!(num.float, Some(d), "{}", r.input);
        let re = sci_text(&num.re, d);
        let im = sci_text(&num.im, d);
        if re != r.re || im != r.im {
            bad.push(format!(
                "{} d={}: got {re} {im}, want {} {}",
                r.input, r.d, r.re, r.im
            ));
        }
    }
    assert!(n > 0, "no refs for {kind} at {d}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

macro_rules! kernel_tests {
    ($($name:ident: $kind:expr, $d:expr;)*) => {
        $(#[test]
        fn $name() {
            check($kind, $d);
        })*
    };
}

kernel_tests! {
    pi_32: "pi", 32;
    pi_50: "pi", 50;
    pi_100: "pi", 100;
    e_32: "e", 32;
    e_50: "e", 50;
    e_100: "e", 100;
    exp_32: "exp", 32;
    exp_50: "exp", 50;
    exp_100: "exp", 100;
    log_32: "log", 32;
    log_50: "log", 50;
    log_100: "log", 100;
    sqrt_32: "sqrt", 32;
    sqrt_50: "sqrt", 50;
    sqrt_100: "sqrt", 100;
    power_32: "power", 32;
    power_50: "power", 50;
    power_100: "power", 100;
    sin_32: "sin", 32;
    sin_50: "sin", 50;
    sin_100: "sin", 100;
    cos_32: "cos", 32;
    cos_50: "cos", 50;
    cos_100: "cos", 100;
    tan_32: "tan", 32;
    tan_50: "tan", 50;
    tan_100: "tan", 100;
    atan_32: "atan", 32;
    atan_50: "atan", 50;
    atan_100: "atan", 100;
    asin_acos_32: "asin", 32;
    asin_acos_50: "asin", 50;
    asin_acos_100: "asin", 100;
    hyperbolic_32: "hyp", 32;
    hyperbolic_50: "hyp", 50;
    hyperbolic_100: "hyp", 100;
    inverse_hyperbolic_32: "ahyp", 32;
    inverse_hyperbolic_50: "ahyp", 50;
    inverse_hyperbolic_100: "ahyp", 100;
    reduction_32: "reduce", 32;
    reduction_50: "reduce", 50;
    reduction_100: "reduce", 100;
    complex_32: "complex", 32;
    complex_50: "complex", 50;
    complex_100: "complex", 100;
    expression_32: "expr", 32;
    expression_50: "expr", 50;
    expression_100: "expr", 100;
    review_fixes_32: "fixes", 32;
    review_fixes_50: "fixes", 50;
    review_fixes_100: "fixes", 100;
}

#[test]
fn review_fix_regressions() {
    // Float powers dispatch before the exact shortcuts, at the larger precision.
    assert_eq!(show("2^vpa(3)"), "8.0");
    assert_eq!(show("vpa(2, 5)^vpa(1/3, 20)"), "1.2599210498948731648");
    // Value equality ignores the float tag.
    assert_eq!(show("all(vpa(1) == 1)"), "1");
    // abs/real/imag of float products: no endless recursion, float tag kept.
    assert_eq!(show("abs(vpa(3)*x)"), "3.0*abs(x)");
    assert_eq!(show("real(vpa(pi, 5))"), "3.1416");
    assert_eq!(show("imag(vpa(1 + pi*1i, 5))"), "3.1416");
    assert_eq!(show("conj(vpa(1 + pi*1i, 5))"), "1.0 - 3.1416i");
    // Exponent and size limits give errors, not panics.
    assert!(show("vpa(2)^100001").starts_with("error:"));
    assert!(show("vpa(10^200)^(2^60)").starts_with("error:"));
    // Nested functions of a symbol evaluate each child once (2^30 visits would hang).
    let mut s = "x".to_string();
    for _ in 0..30 {
        s = format!("sin({s})");
    }
    assert_eq!(show(&format!("vpa({s}, 5)")), s);
}

#[test]
fn display_doc_shapes() {
    assert_eq!(show("vpa(pi)"), "3.1415926535897932384626433832795");
    assert_eq!(show("vpa(1/3)"), "0.33333333333333333333333333333333");
    assert_eq!(show("vpa(pi, 4)"), "3.142");
    assert_eq!(show("vpa(2)"), "2.0");
    assert_eq!(show("vpa(-1/4)"), "-0.25");
    assert_eq!(show("vpa(0)"), "0.0");
    assert_eq!(show("vpa(1 + 2i)"), "1.0 + 2.0i");
    assert_eq!(show("vpa(sqrt(-2), 10)"), "1.414213562i");
    assert_eq!(show("vpa(10^40, 10)"), "1.0e+40");
    assert_eq!(show("vpa(1/10^20, 10)"), "1.0e-20");
    assert_eq!(show("vpa(2/3, 1)"), "0.7");
}

#[test]
fn symbols_stay() {
    assert_eq!(show("vpa(x + pi)"), "x + 3.1415926535897932384626433832795");
    assert_eq!(show("vpa(pi*x, 5)"), "3.1416*x");
    assert_eq!(show("vpa(x^(1/2), 5)"), "x^(1/2)");
    assert_eq!(show("vpa(sin(x + 1/2), 5)"), "sin(x + 0.5)");
}

#[test]
fn arrays_elementwise() {
    assert_eq!(show("vpa([1/3, pi], 5)"), "[0.33333, 3.1416]");
}

#[test]
fn contagion() {
    // exact op float -> float; float op float -> larger precision.
    assert_eq!(show("vpa(1/3, 5) + 1"), "1.3333");
    assert_eq!(show("vpa(1/3, 5)*3"), "1.0");
    assert_eq!(show("vpa(1/3, 5) + vpa(1/3, 10)"), "0.6666666667");
    assert_eq!(show("2*vpa(pi, 8)"), "6.2831853");
    assert_eq!(show("sqrt(vpa(2, 20))"), "1.4142135623730950488");
    assert_eq!(show("vpa(2, 10)^(1/3)"), "1.25992105");
    assert_eq!(show("vpa(3, 10)^-2"), "0.1111111111");
}

#[test]
fn digits_get_set_restore() {
    let mut ctx = Context::default();
    assert_eq!(render(&mut ctx, "digits()"), "32");
    assert_eq!(render(&mut ctx, "digits(10)"), "32");
    assert_eq!(ctx.digits, 10);
    assert_eq!(render(&mut ctx, "vpa(pi)"), "3.141592654");
    assert_eq!(render(&mut ctx, "digits(32)"), "10");
    assert_eq!(
        render(&mut ctx, "vpa(pi)"),
        "3.1415926535897932384626433832795"
    );
    let r = matsym::funcs::call("digits", &[matsym::Arg::scalar_f64(20.0)], 0, &mut ctx)
        .unwrap()
        .unwrap();
    assert!(r.is_empty());
    assert_eq!(ctx.digits, 20);
}

#[test]
fn digit_errors_and_limits() {
    let msg = "error: Number of digits must be a positive integer not greater than 2^29.";
    assert_eq!(show("vpa(pi, 0)"), msg);
    assert_eq!(show("vpa(pi, 2.5)"), msg);
    assert_eq!(show("digits(-3)"), msg);
    assert_eq!(show("vpa(pi, 2^30)"), msg);
    let lim = show("vpa(pi, 2^29)");
    assert!(
        lim.starts_with("error: Number of digits is too large."),
        "{lim}"
    );
    assert_eq!(show("vpa()"), "error: Not enough input arguments.");
    assert_eq!(show("vpa(1, 2, 3)"), "error: Too many input arguments.");
    let big = show("vpa(exp(10^9))");
    assert!(big.starts_with("error: Result is too large."), "{big}");
}

#[test]
fn double_of_float_and_sym_d() {
    let mut ctx = Context::default();
    let a = eval_str("vpa(1/3)", &mut ctx).unwrap();
    let (re, im) = matsym::convert::to_complex(&a.data[0], &ctx.limits).unwrap();
    assert_eq!(re, 1.0 / 3.0);
    assert_eq!(im, 0.0);
    let x = matsym::convert::from_f64(1.0 / 3.0, matsym::convert::Flag::D, &ctx.limits).unwrap();
    assert_eq!(to_matlab(&x), "0.33333333333333331482961625624739");
    let y = matsym::convert::from_f64(0.1, matsym::convert::Flag::D, &ctx.limits).unwrap();
    assert_eq!(to_matlab(&y), "0.10000000000000000555111512312578");
}

/// Rosetta Code "Arithmetic-geometric mean/Calculate Pi" pattern with vpa at 100 digits.
#[test]
fn agm_pi_100_digits() {
    let mut ctx = Context::default();
    let lim = ctx.limits.clone();
    ctx.digits = 100;
    let v = |s: &str, ctx: &mut Context| eval_str(s, ctx).unwrap().data[0].clone();
    let mut a = v("vpa(1)", &mut ctx);
    let mut g = v("1/sqrt(vpa(2))", &mut ctx);
    let mut z = v("vpa(1/4)", &mut ctx);
    let mut n = Expr::int(1);
    let half = Expr::rational(1, 2);
    for _ in 0..8 {
        let x1 = matsym::try_mul(&matsym::try_add(&a, &g, &lim).unwrap(), &half, &lim).unwrap();
        let x2 = matsym::try_pow(&matsym::try_mul(&a, &g, &lim).unwrap(), &half, &lim).unwrap();
        let dlt = matsym::try_sub(&x1, &a, &lim).unwrap();
        let sq = matsym::try_pow(&dlt, &Expr::int(2), &lim).unwrap();
        z = matsym::try_sub(&z, &matsym::try_mul(&n, &sq, &lim).unwrap(), &lim).unwrap();
        n = matsym::try_mul(&n, &Expr::int(2), &lim).unwrap();
        a = x1;
        g = x2;
    }
    let pi = matsym::try_div(&matsym::try_pow(&a, &Expr::int(2), &lim).unwrap(), &z, &lim).unwrap();
    let want = v("vpa(pi)", &mut ctx);
    assert_eq!(to_matlab(&pi), to_matlab(&want));
    assert!(to_matlab(&pi).starts_with("3.14159265358979323846264338327950288419716939937510"));
}

#[test]
fn gamma_evaluates_vpa() {
    // Stage 4 t2 added arbitrary-precision vpa for gamma: mpmath.gamma(1/3) = 2.6789385347...
    assert_eq!(show("vpa(gamma(sym(1)/3), 5)"), "2.6789");
}

#[test]
fn infinities_stay() {
    assert_eq!(show("vpa(sym(Inf))"), "Inf");
    assert_eq!(show("vpa(log(sym(0)))"), "-Inf");
}

#[test]
fn functions_of_floats() {
    // sin(vpa(10^30)) reduces with enough pi digits (mpmath: -0.090116901912138058030386428952987).
    assert_eq!(
        show("sin(vpa(10^30))"),
        "-0.090116901912138058030386428952987"
    );
    assert_eq!(show("exp(vpa(1, 10))"), "2.718281828");
    assert_eq!(show("log(vpa(-1, 5))"), "3.1416i");
    assert_eq!(show("abs(vpa(3 + 4i, 5))"), "5.0");
    assert_eq!(show("atan(vpa(1, 20))*4"), "3.1415926535897932385");
}

#[test]
fn negative_base_half_powers_are_imaginary() {
    assert_eq!(show("vpa(-2, 10)^vpa(1/2, 10)"), "1.414213562i");
    assert_eq!(show("vpa(-4, 10)^(3/2)"), "-8.0i");
    assert_eq!(show("vpa(-8, 10)^(1/3)"), "1.0 + 1.732050808i");
}

#[test]
fn quartic_ferrari_vpa_residual_32_digits() {
    // s1 open doubt: vpa(subs(x^4 - 4*x^2 + 2*x + 7, x, r), 32) gave ~0.3i for a true Ferrari root
    use matsym::funcs::{self, Arg};
    let mut ctx = Context::default();
    let eq = eval_str("x^4 - 4*x^2 + 2*x + 7 == 0", &mut ctx).unwrap();
    let xv = eval_str("x", &mut ctx).unwrap();
    let args = [
        Arg::Sym(eq),
        Arg::Sym(xv),
        Arg::Text("MaxDegree".into()),
        Arg::scalar_f64(4.0),
    ];
    let out = funcs::call("solve", &args, 1, &mut ctx).unwrap().unwrap();
    let Arg::Sym(sols) = &out[0] else {
        panic!("expected sym");
    };
    assert_eq!(sols.numel(), 4);
    let poly = eval_str("x^4 - 4*x^2 + 2*x + 7", &mut ctx).unwrap().data[0].clone();
    let x = Expr::sym("x");
    for (idx, r) in sols.data.iter().enumerate() {
        let sub = matsym::subs::subs_map(&poly, &[(x.clone(), r.clone())]).unwrap();
        let res = matsym::float::vpa_expr(&sub, 32, &ctx).unwrap();
        let (re, im) = matsym::convert::to_complex(&res, &ctx.limits).unwrap();
        assert!(
            re.hypot(im) < 1e-25,
            "root {idx} residual at 32 digits too large: {} ({re:e} + {im:e}i)",
            to_matlab(&res)
        );
    }
}
