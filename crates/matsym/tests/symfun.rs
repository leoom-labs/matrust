//! Symbolic functions and pretty layout (piece g3). Expected shapes: symfun, sympref and pretty
//! doc pages; substituted values checked by hand (x^2 + 1 at 2 = 5, x^2 at [1 2 3] = [1 4 9]).
use matsym::pretty::pretty_lines;
use matsym::symfun::{Prefs, SymFun, common_args};
use matsym::{Arg, Context, SymArray, eval_str, to_matlab};
use std::sync::Arc;

fn s(t: &str) -> SymArray {
    eval_str(t, &mut Context::default()).unwrap()
}

fn fun(args: &[&str], body: &str) -> SymFun {
    SymFun::new(args.iter().map(|a| Arc::from(*a)).collect(), s(body)).unwrap()
}

#[test]
fn registered_value_is_found() {
    let v = fun(&["x"], "x^2 + 1").into_value();
    let f = SymFun::of(&v).unwrap();
    assert_eq!(&*f.args[0], "x");
    assert!(SymFun::of(&s("x^2 + 1")).is_none());
}

#[test]
fn copies_share_registration() {
    let v = fun(&["x"], "x").into_value();
    let w = v.clone();
    assert!(SymFun::of(&w).is_some());
}

#[test]
fn call_scalar() {
    let f = fun(&["x"], "x^2 + 1");
    let r = f
        .call(&[Arg::scalar_f64(2.0)], &mut Context::default())
        .unwrap();
    assert_eq!(to_matlab(&r.data[0]), "5");
    assert!(SymFun::of(&r).is_none());
}

#[test]
fn call_array() {
    let f = fun(&["x"], "x^2");
    let a = Arg::Double {
        dims: vec![1, 3],
        re: vec![1.0, 2.0, 3.0],
        im: None,
    };
    let r = f.call(&[a], &mut Context::default()).unwrap();
    let t: Vec<String> = r.data.iter().map(to_matlab).collect();
    assert_eq!(t, ["1", "4", "9"]);
}

#[test]
fn call_two_arguments() {
    let f = fun(&["x", "y"], "x + 2*y");
    let r = f
        .call(
            &[Arg::scalar_f64(1.0), Arg::scalar_f64(2.0)],
            &mut Context::default(),
        )
        .unwrap();
    assert_eq!(to_matlab(&r.data[0]), "5");
}

#[test]
fn call_count_checked() {
    let f = fun(&["x", "y"], "x*y");
    assert!(
        f.call(&[Arg::scalar_f64(1.0)], &mut Context::default())
            .is_err()
    );
}

#[test]
fn duplicate_arguments_rejected() {
    assert!(SymFun::new(vec![Arc::from("x"), Arc::from("x")], s("x")).is_err());
}

#[test]
fn argnames_and_formula() {
    let f = fun(&["x", "y"], "x*y");
    let a: Vec<String> = f.argnames().data.iter().map(to_matlab).collect();
    assert_eq!(a, ["x", "y"]);
    assert_eq!(to_matlab(&f.formula().data[0]), "x*y");
}

#[test]
fn common_args_rules() {
    let f = fun(&["x"], "x");
    let g = fun(&["y"], "y");
    assert!(common_args(Some(&f), Some(&g)).is_err());
    assert_eq!(
        common_args(None, Some(&f)).unwrap().unwrap()[0].as_ref(),
        "x"
    );
    assert!(common_args(None, None).unwrap().is_none());
}

#[test]
fn prefs_defaults_and_set() {
    let ctx = Context::default();
    let mut p = Prefs::default();
    assert_eq!(p.get("FloatingPointOutput").unwrap(), Arg::logical(false));
    assert_eq!(p.get("abbreviateoutput").unwrap(), Arg::logical(true));
    let old = p
        .set("HeavisideAtOrigin", &Arg::scalar_f64(0.0), &ctx)
        .unwrap();
    assert_eq!(
        old,
        Arg::Sym(SymArray::scalar(matsym::Expr::rational(1, 2)))
    );
    p.set("HeavisideAtOrigin", &Arg::Text("default".into()), &ctx)
        .unwrap();
    assert_eq!(p, Prefs::default());
    assert!(p.get("Nope").is_err());
}

#[test]
fn pretty_doc_example() {
    let b = s("[3/2 - sqrt(5)/2; sqrt(5)/2 + 3/2]");
    assert_eq!(
        pretty_lines(&b).unwrap(),
        [
            "/ 3   sqrt(5) \\",
            "| - - ------- |",
            "| 2      2    |",
            "|             |",
            "| sqrt(5)   3 |",
            "| ------- + - |",
            "\\    2      2 /",
        ]
    );
}

#[test]
fn pretty_fraction_and_power() {
    assert_eq!(
        pretty_lines(&s("x/(x + 1)")).unwrap(),
        ["  x", "-----", "x + 1"]
    );
    assert_eq!(pretty_lines(&s("x^2")).unwrap(), [" 2", "x"]);
}

#[test]
fn pretty_deep_input_is_an_error_not_a_crash() {
    let deep = (0..300).fold("x".to_string(), |a, _| format!("sin({a})"));
    if let Ok(e) = eval_str(&deep, &mut Context::default()) {
        let _ = pretty_lines(&e);
    }
}
