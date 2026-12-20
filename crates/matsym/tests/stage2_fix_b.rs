//! Stage-2 whole-stage review fixes B (s2fb_*): linsolve zero test, gcd exponent cap,
//! matlabFunction placeholders and big rationals, equationsToMatrix size cap.
//! Expected values: SymPy 1.14 (tool/refs/symbolic/stage2_fix_b.py via tool/ref-python.sh).

use std::collections::HashMap;

use matsym::funcs::{self, Arg};
use matsym::*;

fn show(text: &str) -> String {
    let mut ctx = Context::default();
    match eval_str(text, &mut ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn call(name: &str, args: Vec<Arg>, ctx: &mut Context) -> Result<SymArray, SymError> {
    let v = funcs::call(name, &args, 1, ctx)
        .expect("registered")?
        .into_iter()
        .next()
        .expect("one output");
    match v {
        Arg::Sym(s) => Ok(s),
        other => panic!("expected sym, got {other:?}"),
    }
}

fn eval(text: &str, ctx: &mut Context) -> SymArray {
    eval_str(text, ctx).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn entries(a: &SymArray) -> Vec<String> {
    a.data.iter().map(to_matlab).collect()
}

#[test]
fn s2fb_inv_simplify_proven_zero_pivot_is_singular() {
    // SymPy: diag(sin(x)^2 + cos(x)^2 - 1, 1).applyfunc(trigsimp).rank() = 1 -> singular.
    let mut ctx = Context::default();
    let a = eval("[sin(x)^2 + cos(x)^2 - 1, 0; 0, 1]", &mut ctx);
    let r = call("inv", vec![Arg::Sym(a.clone())], &mut ctx).unwrap();
    assert!(
        r.data.iter().all(|e| e.is_const(Const::Inf)),
        "{:?}",
        entries(&r)
    );
    assert!(!ctx.warnings.is_empty());
    // the same zero through the n >= 4 Bareiss path (pivot search) and det
    let mut ctx = Context::default();
    let b = eval(
        "[sin(x)^2 + cos(x)^2 - 1, 0, 0, 0; 0, 1, 0, 0; 0, 0, 1, 0; 0, 0, 0, 1]",
        &mut ctx,
    );
    let r = call("inv", vec![Arg::Sym(b.clone())], &mut ctx).unwrap();
    assert!(
        r.data.iter().all(|e| e.is_const(Const::Inf)),
        "{:?}",
        entries(&r)
    );
    assert!(!ctx.warnings.is_empty());
    assert_eq!(
        entries(&call("det", vec![Arg::Sym(b)], &mut ctx).unwrap()),
        ["0"]
    );
    // a nonzero symbolic pivot still solves: inv([sin(x), 0; 0, 1]) = [1/sin(x), 0; 0, 1]
    let mut ctx = Context::default();
    let c = eval("[sin(x), 0; 0, 1]", &mut ctx);
    let r = call("inv", vec![Arg::Sym(c)], &mut ctx).unwrap();
    assert_eq!(entries(&r), ["1/sin(x)", "0", "0", "1"]);
    assert!(ctx.warnings.is_empty(), "{:?}", ctx.warnings);
    // log(4) - 2*log(2) is still proven zero (simplify), so singular
    assert_eq!(
        show("inv([log(4) - 2*log(2), 0; 0, 1])"),
        "[Inf, Inf]; [Inf, Inf]"
    );
}

#[test]
fn s2fb_undecided_cancellation_is_nonzero() {
    // SymPy: d = exp(1/10^250) - 1; diag(d, 1).inv() = diag(1/d, 1); diag(d, 1, 1, 1).det() = d.
    let d = "(exp(10^(-250)) - 1)";
    let d_text = show(d);
    let inv_d = show(&format!("1/{d}"));
    let mut ctx = Context::default();
    let a = eval(&format!("[{d}, 0; 0, 1]"), &mut ctx);
    let r = call("inv", vec![Arg::Sym(a)], &mut ctx).unwrap();
    assert_eq!(entries(&r), [inv_d.as_str(), "0", "0", "1"]);
    assert!(ctx.warnings.is_empty(), "{:?}", ctx.warnings);
    let mut ctx = Context::default();
    let b = eval(
        &format!("[{d}, 0, 0, 0; 0, 1, 0, 0; 0, 0, 1, 0; 0, 0, 0, 1]"),
        &mut ctx,
    );
    let det = call("det", vec![Arg::Sym(b.clone())], &mut ctx).unwrap();
    assert_eq!(entries(&det), [d_text.as_str()]);
    let r = call("inv", vec![Arg::Sym(b)], &mut ctx).unwrap();
    assert_eq!(entries(&r)[0], inv_d);
    assert_eq!(entries(&r)[5], "1");
    assert!(ctx.warnings.is_empty(), "{:?}", ctx.warnings);
}

#[test]
fn s2fb_gcd_reciprocal_exponent_is_capped() {
    // A reciprocal generator obeys the exponent cap: an error, not a 32 GiB GF(p) image.
    let r = show("gcd(x^(-4294967295) + 1, x^(-1) + 1)");
    assert!(r.starts_with("error") && r.contains("xponent"), "{r}");
    let r = show("gcd(x^(-100001) + 1, x^(-1) + 1)");
    assert!(r.starts_with("error") && r.contains("xponent"), "{r}");
    // under the cap the gcd is unchanged: SymPy gcd(1/x^3 + 1, 1/x + 1) = 1 + 1/x
    let mut ctx = Context::default();
    let g = eval("gcd(x^(-3) + 1, x^(-1) + 1)", &mut ctx);
    let want = eval("1 + 1/x", &mut ctx);
    let diff = eval(
        &format!(
            "simplifyFraction(({}) - ({}))",
            to_matlab(&g.data[0]),
            to_matlab(&want.data[0])
        ),
        &mut ctx,
    );
    assert_eq!(entries(&diff), ["0"], "{}", to_matlab(&g.data[0]));
}

#[test]
fn s2fb_mcode_placeholders_and_big_rationals() {
    let lim = Limits::default();
    let mut ctx = Context::default();
    // `syms zmc0z_`: the constant placeholder must not take the user's name (2^60 + x, not 2^61).
    let a = eval("zmc0z_ + 2^60", &mut ctx);
    let code = mcode::array_code(&a, &HashMap::new(), &lim).unwrap();
    assert!(code.contains("zmc0z_"), "{code}");
    assert!(code.contains("1.152921504606847e+18"), "{code}");
    assert_eq!(code.matches("e+18").count(), 1, "{code}");
    // SymPy float(Rational(10^350 + 1, 10^350 + 3)) = 1.0: one double literal, not Inf/Inf.
    let b = eval("(10^350 + 1)/(10^350 + 3)", &mut ctx);
    let code = mcode::array_code(&b, &HashMap::new(), &lim).unwrap();
    assert_eq!(code, "1.0");
    let c = eval("x*(10^350 + 1)/(10^350 + 3)", &mut ctx);
    let code = mcode::array_code(&c, &HashMap::new(), &lim).unwrap();
    assert!(!code.contains("Inf") && code.contains("x"), "{code}");
    // small rationals keep the doc shape
    let d = eval("x/3", &mut ctx);
    assert_eq!(
        mcode::array_code(&d, &HashMap::new(), &lim).unwrap(),
        "x./3.0"
    );
}

#[test]
fn s2fb_equations_to_matrix_size_cap() {
    // 65536^2 = 4294967296 entries > the 100-million element limit: an error before allocating.
    let mut ctx = Context::default();
    let names: Vec<Expr> = (0..65536).map(|k| Expr::sym(&format!("v{k}"))).collect();
    let v = SymArray::from_vec(names, &[1, 65536]).unwrap();
    let r = funcs::call(
        "equationsToMatrix",
        &[Arg::Sym(v.clone()), Arg::Sym(v)],
        1,
        &mut ctx,
    )
    .expect("registered");
    let e = r.unwrap_err().to_string();
    assert!(e.contains("maximum size"), "{e}");
    // a small system still converts: [x + 2*y == 3] -> A = [1, 2], b = 3
    let eqs = eval("[x + 2*y == 3]", &mut ctx);
    let vars = eval("[x, y]", &mut ctx);
    let out = funcs::call(
        "equationsToMatrix",
        &[Arg::Sym(eqs), Arg::Sym(vars)],
        2,
        &mut ctx,
    )
    .expect("registered")
    .unwrap();
    let Arg::Sym(a) = &out[0] else { panic!() };
    let Arg::Sym(b) = &out[1] else { panic!() };
    assert_eq!(entries(a), ["1", "2"]);
    assert_eq!(entries(b), ["3"]);
}
