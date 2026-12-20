//! c8: relations, isAlways, logical, in(), assumption store and propagation, Arg::List.
//! Expected values follow the MathWorks doc pages (behaviour) and SymPy's assumption rules.

use matsym::assume;
use matsym::funcs::{Arg, call};
use matsym::{Context, Expr, SymArray, array_rows, eval_str, eval_str_value};

fn ev(ctx: &mut Context, s: &str) -> String {
    match eval_str(s, ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn sym(ctx: &mut Context, s: &str) -> Arg {
    Arg::Sym(eval_str(s, ctx).expect("parse"))
}

fn text(s: &str) -> Arg {
    Arg::Text(s.to_string())
}

fn run(ctx: &mut Context, name: &str, args: &[Arg]) -> Result<Vec<Arg>, String> {
    call(name, args, 1, ctx)
        .expect("known builtin")
        .map_err(|e| e.to_string())
}

fn always(ctx: &mut Context, cond: &str) -> bool {
    let a = sym(ctx, cond);
    match run(ctx, "isAlways", &[a]).expect("isAlways").remove(0) {
        Arg::Logical { data, .. } => data[0],
        other => panic!("not logical: {other:?}"),
    }
}

fn always_mode(ctx: &mut Context, cond: &str, mode: &str) -> Result<bool, String> {
    let a = sym(ctx, cond);
    run(ctx, "isAlways", &[a, text("Unknown"), text(mode)]).map(|mut v| match v.remove(0) {
        Arg::Logical { data, .. } => data[0],
        other => panic!("not logical: {other:?}"),
    })
}

fn assume_text(ctx: &mut Context, x: &str, ty: &str) -> Result<(), String> {
    let a = sym(ctx, x);
    call("assume", &[a, text(ty)], 0, ctx)
        .expect("assume")
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn x() -> Expr {
    Expr::sym("x")
}

fn with(conds: &str) -> Context {
    let mut ctx = Context::default();
    eval_str_value(&format!("{conds}; x"), &mut ctx).expect("assume");
    ctx
}

// ---- isAlways truth table on numbers
#[test]
fn always_numeric_eq() {
    assert!(always(&mut Context::default(), "sym(2) == 2"));
}
#[test]
fn always_numeric_ne() {
    assert!(!always(&mut Context::default(), "sym(2) ~= 2"));
}
#[test]
fn always_numeric_lt() {
    assert!(always(&mut Context::default(), "sym(1)/3 < 1/2"));
}
#[test]
fn always_numeric_le() {
    assert!(always(&mut Context::default(), "sym(2) <= 2"));
}
#[test]
fn always_numeric_gt_false() {
    assert!(!always(&mut Context::default(), "sym(1) > 2"));
}
#[test]
fn always_numeric_ge() {
    assert!(always(&mut Context::default(), "sym(3) >= 2"));
}
#[test]
fn always_pi_gt_3() {
    assert!(always(&mut Context::default(), "pi > 3"));
}
#[test]
fn always_identity_eq() {
    assert!(always(&mut Context::default(), "x == x"));
}
#[test]
fn always_x_plus_1_gt_x() {
    assert!(always(&mut Context::default(), "x + 1 > x"));
}
#[test]
fn always_x_ne_x_plus_1() {
    assert!(always(&mut Context::default(), "x ~= x + 1"));
    assert!(!always(&mut Context::default(), "x == x + 1"));
}
#[test]
fn always_bounds_propagate() {
    let mut c = with("assume(x > 2)");
    assert!(always(&mut c, "x > 1"));
    assert!(always(&mut c, "2*x - 3 > 0"));
    assert!(!always(&mut c, "x < 2"));
    let mut c = with("assume(x >= 0 & x <= 1)");
    assert!(always(&mut c, "1 - x >= 0"));
    assert!(!always(&mut c, "x - 1 > 0"));
}
#[test]
fn always_x_ne_x_plus_2() {
    assert!(always(&mut Context::default(), "x + 2 ~= x"));
}
#[test]
fn always_x_eq_x_plus_1_false() {
    assert!(!always(&mut Context::default(), "x == x + 1"));
}
#[test]
fn always_and_or_not() {
    let mut c = Context::default();
    assert!(always(&mut c, "sym(1) < 2 & sym(3) > 2"));
    assert!(always(&mut c, "sym(1) > 2 | sym(3) > 2"));
    assert!(always(&mut c, "~(sym(1) > 2)"));
    assert!(!always(&mut c, "sym(1) > 2 & x == x"));
}
#[test]
fn always_xor() {
    let mut c = Context::default();
    assert!(always(&mut c, "xor(sym(1) > 2, sym(3) > 2)"));
    assert!(!always(&mut c, "xor(sym(1) < 2, sym(3) > 2)"));
}
#[test]
fn always_symtrue_symfalse() {
    let mut c = Context::default();
    assert!(always(&mut c, "symtrue"));
    assert!(!always(&mut c, "symfalse"));
    assert!(always(&mut c, "symtrue()"));
}
#[test]
fn always_array_shape() {
    let mut c = Context::default();
    let a = sym(&mut c, "[sym(1) < 2, sym(2) < 1]");
    let r = run(&mut c, "isAlways", &[a]).unwrap();
    assert_eq!(
        r[0],
        Arg::Logical {
            dims: vec![1, 2],
            data: vec![true, false]
        }
    );
}

// ---- Unknown modes
#[test]
fn unknown_default_false_with_warning() {
    let mut c = Context::default();
    assert!(!always(&mut c, "x > 0"));
    assert_eq!(c.warnings, vec!["Unable to prove 'x > 0'.".to_string()]);
}
#[test]
fn unknown_false_mode() {
    assert_eq!(
        always_mode(&mut Context::default(), "x > 0", "false"),
        Ok(false)
    );
}
#[test]
fn unknown_true_mode() {
    let mut c = Context::default();
    assert_eq!(always_mode(&mut c, "x > 0", "true"), Ok(true));
    assert!(c.warnings.is_empty());
}
#[test]
fn unknown_error_mode() {
    assert_eq!(
        always_mode(&mut Context::default(), "x^2 == 4", "error"),
        Err("Unable to prove 'x^2 == 4'.".to_string())
    );
}
#[test]
fn unknown_mode_decided_ignores_mode() {
    assert_eq!(
        always_mode(&mut Context::default(), "sym(1) < 2", "error"),
        Ok(true)
    );
}
#[test]
fn unknown_bad_value() {
    assert!(
        always_mode(&mut Context::default(), "x > 0", "maybe")
            .unwrap_err()
            .contains("'false', 'true' or 'error'")
    );
}
#[test]
fn unknown_mode_case_insensitive() {
    assert_eq!(
        always_mode(&mut Context::default(), "x > 0", "TRUE"),
        Ok(true)
    );
}

// ---- isAlways with assumptions
#[test]
fn always_assumed_positive() {
    let mut c = with("assume(x > 0)");
    assert!(always(&mut c, "x > 0"));
    assert!(always(&mut c, "x ~= 0"));
    assert!(always(&mut c, "x >= 0"));
    assert!(!always(&mut c, "x < 0"));
}
#[test]
fn always_positive_square_plus_one() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    assert!(always(&mut c, "x^2 + 1 > 0"));
}
#[test]
fn always_unknown_without_real() {
    // x may be complex: x^2 + 1 > 0 is not provable.
    assert!(!always(&mut Context::default(), "x^2 + 1 > 0"));
}
#[test]
fn always_bound_shift() {
    let mut c = with("assume(x > 2)");
    assert!(always(&mut c, "x + 1 > 0"));
}
#[test]
fn always_product_of_positives() {
    let mut c = with("assume(x > 0); assume(y > 0)");
    assert!(always(&mut c, "x*y > 0"));
    assert!(always(&mut c, "x + y > 0"));
    assert!(always(&mut c, "x/y > 0"));
}
#[test]
fn always_negative_times_positive() {
    let mut c = with("assume(x < 0); assume(y > 0)");
    assert!(always(&mut c, "x*y < 0"));
}

// ---- in()
#[test]
fn in_builds_condition() {
    let mut c = Context::default();
    let a = sym(&mut c, "x");
    let r = run(&mut c, "in", &[a, text("integer")]).unwrap();
    match &r[0] {
        Arg::Sym(s) => assert_eq!(array_rows(s), vec!["in(x, 'integer')"]),
        o => panic!("{o:?}"),
    }
}
#[test]
fn in_bad_set() {
    let mut c = Context::default();
    let a = sym(&mut c, "x");
    assert!(
        run(&mut c, "in", &[a, text("prime")])
            .unwrap_err()
            .contains("Invalid set 'prime'")
    );
}
#[test]
fn in_decides_numbers() {
    let mut c = Context::default();
    for (v, ty, want) in [
        ("sym(3)", "integer", true),
        ("sym(1)/2", "integer", false),
        ("sym(1)/2", "rational", true),
        ("pi", "rational", false),
        ("pi", "real", true),
        ("1i", "real", false),
        ("sym(-2)", "positive", false),
    ] {
        let a = sym(&mut c, v);
        let cond = run(&mut c, "in", &[a, text(ty)]).unwrap().remove(0);
        let r = run(&mut c, "isAlways", &[cond]).unwrap();
        assert_eq!(
            r[0],
            Arg::Logical {
                dims: vec![1, 1],
                data: vec![want]
            },
            "{v} in {ty}"
        );
    }
}
#[test]
fn assume_in_integer_condition() {
    let mut c = Context::default();
    let a = sym(&mut c, "x");
    let cond = run(&mut c, "in", &[a, text("integer")]).unwrap().remove(0);
    call("assume", &[cond], 0, &mut c).unwrap().unwrap();
    assert_eq!(assume::is_integer(&x(), &c), Some(true));
    assert_eq!(ev(&mut c, "floor(x)"), "x");
}

// ---- logical()
#[test]
fn logical_numeric() {
    let mut c = Context::default();
    let a = sym(&mut c, "sym(1)/3 < 1/2");
    assert_eq!(run(&mut c, "logical", &[a]).unwrap()[0], Arg::logical(true));
}
#[test]
fn logical_numeric_false() {
    let mut c = Context::default();
    let a = sym(&mut c, "sym(2) == 3");
    assert_eq!(
        run(&mut c, "logical", &[a]).unwrap()[0],
        Arg::logical(false)
    );
}
#[test]
fn logical_symbolic_error() {
    let mut c = Context::default();
    let a = sym(&mut c, "x > 0");
    assert!(
        run(&mut c, "logical", &[a])
            .unwrap_err()
            .contains("Use 'isAlways' to test the statement mathematically.")
    );
}
#[test]
fn logical_ignores_assumptions() {
    let mut c = with("assume(x > 0)");
    let a = sym(&mut c, "x > 0");
    assert!(run(&mut c, "logical", &[a]).is_err());
}
#[test]
fn logical_number_nonzero() {
    let mut c = Context::default();
    let a = sym(&mut c, "[sym(0), 5]");
    assert_eq!(
        run(&mut c, "logical", &[a]).unwrap()[0],
        Arg::Logical {
            dims: vec![1, 2],
            data: vec![false, true]
        }
    );
}

// ---- assumption store
#[test]
fn assumptions_listed() {
    let mut c = with("assume(x > 0)");
    assert_eq!(ev(&mut c, "assumptions()"), "x > 0");
}
#[test]
fn assume_replaces() {
    let mut c = with("assume(x > 0); assume(x < 5)");
    assert_eq!(ev(&mut c, "assumptions()"), "x < 5");
}
#[test]
fn assume_also_adds() {
    let mut c = with("assume(x > 0); assumeAlso(x < 5)");
    assert_eq!(ev(&mut c, "assumptions()"), "[x > 0, x < 5]");
}
#[test]
fn assume_conjunction_split() {
    let mut c = with("assume(x > 0 & x < 5)");
    assert_eq!(ev(&mut c, "assumptions(x)"), "[x > 0, x < 5]");
}
#[test]
fn assumptions_of_one_symbol() {
    let mut c = with("assume(x > 0); assume(y ~= 0)");
    assert_eq!(ev(&mut c, "assumptions(y)"), "y ~= 0");
    assert_eq!(ev(&mut c, "assumptions()"), "[x > 0, y ~= 0]");
}
#[test]
fn assume_clear() {
    let mut c = with("assume(x > 0); assume(y > 0)");
    assume_text(&mut c, "x", "clear").unwrap();
    assert_eq!(ev(&mut c, "assumptions()"), "y > 0");
    assert_eq!(ev(&mut c, "abs(x)"), "abs(x)");
}
#[test]
fn assumptions_empty() {
    let mut c = Context::default();
    assert_eq!(ev(&mut c, "size(assumptions())"), "[1, 0]");
}
#[test]
fn assume_inconsistent_error() {
    let mut c = with("assume(x > 0)");
    assert_eq!(
        ev(&mut c, "assumeAlso(x < 0); x"),
        "error: Inconsistent assumptions."
    );
    // The failed call leaves the store unchanged.
    assert_eq!(ev(&mut c, "assumptions()"), "x > 0");
}
#[test]
fn assume_inconsistent_integer_gap() {
    let mut c = with("assume(x > 0); assumeAlso(x < 1)");
    let a = sym(&mut c, "x");
    let r = call("assumeAlso", &[a, text("integer")], 0, &mut c).unwrap();
    assert_eq!(r.unwrap_err().to_string(), "Inconsistent assumptions.");
}
#[test]
fn assume_type_positive() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "positive").unwrap();
    assert_eq!(ev(&mut c, "assumptions()"), "x > 0");
    assert_eq!(assume::is_positive(&x(), &c), Some(true));
}
#[test]
fn assume_type_real_prints_in() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    assert_eq!(ev(&mut c, "assumptions()"), "in(x, 'real')");
}
#[test]
fn assume_bad_type() {
    let mut c = Context::default();
    assert!(
        assume_text(&mut c, "x", "prime")
            .unwrap_err()
            .contains("Invalid assumption 'prime'")
    );
}
#[test]
fn assume_non_condition_error() {
    let mut c = Context::default();
    assert!(ev(&mut c, "assume(x + 1); x").starts_with("error: Assumptions must be conditions"));
}

// ---- query API propagation
#[test]
fn query_unknown_symbol() {
    let c = Context::default();
    assert_eq!(assume::is_real(&x(), &c), None);
    assert_eq!(assume::is_positive(&x(), &c), None);
}
#[test]
fn query_positive_square_plus_one() {
    let mut c = with("assume(x > 0)");
    let e = eval_str("x^2 + 1", &mut c).unwrap().data[0].clone();
    assert_eq!(assume::is_positive(&e, &c), Some(true));
}
#[test]
fn query_integer_sum_product() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "integer").unwrap();
    let e = eval_str("2*x^2 + 3*x + 1", &mut c).unwrap().data[0].clone();
    assert_eq!(assume::is_integer(&e, &c), Some(true));
    let h = eval_str("x/2", &mut c).unwrap().data[0].clone();
    assert_eq!(assume::is_integer(&h, &c), None);
}
#[test]
fn query_nonnegative_even_power() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    let e = eval_str("x^2", &mut c).unwrap().data[0].clone();
    assert_eq!(assume::is_nonnegative(&e, &c), Some(true));
    assert_eq!(assume::is_positive(&e, &c), None);
}
#[test]
fn query_negative_odd_power() {
    let mut c = with("assume(x < 0)");
    let e = eval_str("x^3", &mut c).unwrap().data[0].clone();
    assert_eq!(assume::is_positive(&e, &c), Some(false));
    assert_eq!(assume::is_nonnegative(&e, &c), Some(false));
}
#[test]
fn query_numbers_and_constants() {
    let c = Context::default();
    assert_eq!(assume::is_positive(&Expr::pi(), &c), Some(true));
    assert_eq!(assume::is_integer(&Expr::rational(1, 2), &c), Some(false));
    assert_eq!(assume::is_real(&Expr::i(), &c), Some(false));
    assert_eq!(assume::is_nonnegative(&Expr::int(0), &c), Some(true));
}
#[test]
fn query_exp_of_real_positive() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    let e = eval_str("exp(x) + abs(x)", &mut c).unwrap().data[0].clone();
    assert_eq!(assume::is_positive(&e, &c), Some(true));
}

// ---- assumption-dependent elementary values
#[test]
fn elem_real_symbol_conj_transpose() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    assert_eq!(ev(&mut c, "[x, 2*x]'"), "[  x]; [2*x]");
    assert_eq!(ev(&mut c, "imag(x)"), "0");
}
#[test]
fn elem_log_exp_real() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    assert_eq!(ev(&mut c, "log(exp(x))"), "x");
}
#[test]
fn elem_sqrt_square_real() {
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    assert_eq!(ev(&mut c, "sqrt(x^2)"), "abs(x)");
    assert_eq!(ev(&mut c, "sqrt(x^4)"), "x^2");
}
#[test]
fn elem_round_integer() {
    let mut c = Context::default();
    assume_text(&mut c, "n", "integer").unwrap();
    assert_eq!(ev(&mut c, "floor(n) + ceil(n) + round(n) + fix(n)"), "4*n");
    assert_eq!(ev(&mut c, "floor(n/2)"), "floor(n/2)");
}

// ---- Arg::List, subs and structure through the registry
#[test]
fn list_dims() {
    let l = Arg::List(vec![Arg::scalar_f64(1.0), text("a")]);
    assert_eq!(l.dims(), vec![1, 2]);
}
#[test]
fn list_subs_cells() {
    let mut c = Context::default();
    let s = sym(&mut c, "x + 2*y");
    let olds = Arg::List(vec![sym(&mut c, "x"), sym(&mut c, "y")]);
    let news = Arg::List(vec![Arg::scalar_f64(1.0), sym(&mut c, "z")]);
    match run(&mut c, "subs", &[s, olds, news]).unwrap().remove(0) {
        Arg::Sym(r) => assert_eq!(array_rows(&r), vec!["2*z + 1"]),
        o => panic!("{o:?}"),
    }
}
#[test]
fn list_subs_cell_array_values() {
    let mut c = Context::default();
    let s = sym(&mut c, "x*y");
    let olds = Arg::List(vec![sym(&mut c, "x"), sym(&mut c, "y")]);
    let news = Arg::List(vec![sym(&mut c, "[1, 2]"), Arg::scalar_f64(3.0)]);
    match run(&mut c, "subs", &[s, olds, news]).unwrap().remove(0) {
        Arg::Sym(r) => assert_eq!(array_rows(&r), vec!["[3, 6]"]),
        o => panic!("{o:?}"),
    }
}
#[test]
fn list_cell_to_sym_error() {
    let mut c = Context::default();
    let r = run(&mut c, "sin", &[Arg::List(vec![])]);
    assert!(r.unwrap_err().contains("Cell array"));
}
#[test]
fn children_of_array_is_cell() {
    let mut c = Context::default();
    let a = sym(&mut c, "[x + y, sin(z)]");
    match run(&mut c, "children", &[a]).unwrap().remove(0) {
        Arg::List(v) => {
            assert_eq!(v.len(), 2);
            assert_eq!(v[0], Arg::Sym(SymArray::row(vec![x(), Expr::sym("y")])));
            assert_eq!(v[1], Arg::Sym(SymArray::row(vec![Expr::sym("z")])));
        }
        o => panic!("{o:?}"),
    }
}
#[test]
fn has_subexpression() {
    let mut c = Context::default();
    let s = sym(&mut c, "[sin(x) + y, z]");
    let t = sym(&mut c, "sin(x)");
    assert_eq!(
        run(&mut c, "has", &[s, t]).unwrap()[0],
        Arg::Logical {
            dims: vec![1, 2],
            data: vec![true, false]
        }
    );
}
#[test]
fn has_any_of_cell() {
    let mut c = Context::default();
    let s = sym(&mut c, "x + 1");
    let t = Arg::List(vec![sym(&mut c, "y"), sym(&mut c, "x")]);
    assert_eq!(run(&mut c, "has", &[s, t]).unwrap()[0], Arg::logical(true));
}
#[test]
fn sym_type_values() {
    let mut c = Context::default();
    for (e, want) in [
        ("sym(2)", "integer"),
        ("sym(1)/2", "rational"),
        ("1 + 2i", "complex"),
        ("pi", "constant"),
        ("x", "variable"),
        ("x + 1", "expression"),
        ("x == 1", "equation"),
        ("x < 1", "equation"),
        ("x ~= y", "equation"),
        ("symtrue", "logicalconstant"),
    ] {
        let a = sym(&mut c, e);
        assert_eq!(run(&mut c, "symType", &[a]).unwrap()[0], text(want), "{e}");
    }
}
#[test]
fn sym_fun_type_values() {
    let mut c = Context::default();
    for (e, want) in [
        ("x + 1", "plus"),
        ("2*x", "times"),
        ("x^2", "power"),
        ("sin(x)", "sin"),
        ("f(x)", "f"),
        ("x > 1 & y > 1", "and"),
        // Doc symFunType: variables are "variable"; x > 1 is stored as 1 < x, x >= y as y <= x.
        ("x", "variable"),
        ("x > 1", "lt"),
        ("x >= y", "le"),
        ("x == 1", "eq"),
    ] {
        let a = sym(&mut c, e);
        assert_eq!(
            run(&mut c, "symFunType", &[a]).unwrap()[0],
            text(want),
            "{e}"
        );
    }
}
#[test]
fn subs_map_api() {
    let e = eval_str("x^2 + y", &mut Context::default()).unwrap().data[0].clone();
    let r = matsym::subs::subs_map(&e, &[(x(), Expr::int(3)), (Expr::sym("y"), x())]).unwrap();
    assert_eq!(matsym::to_matlab(&r), "x + 9");
}
#[test]
fn subs_simultaneous_swap() {
    let mut c = Context::default();
    assert_eq!(ev(&mut c, "subs(x - y, [x, y], [y, x])"), "y - x");
}
#[test]
fn query_deep_complex_nesting_is_fast() {
    // Nested (i*(...) + 1) sums: one walk per node, not 2^depth.
    let mut s = String::from("x");
    for _ in 0..60 {
        s = format!("1i*({s}) + 1");
    }
    let mut c = Context::default();
    let e = eval_str(&s, &mut c).unwrap().data[0].clone();
    let t = std::time::Instant::now();
    let _ = assume::is_real(&e, &c);
    assert!(t.elapsed().as_secs_f64() < 1.0);
}

// ---- fix round 1

fn assume_arr(ctx: &mut Context, conds: &str, also: bool) -> Result<(), String> {
    let a = sym(ctx, conds);
    call(if also { "assumeAlso" } else { "assume" }, &[a], 0, ctx)
        .expect("assume")
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn stored(ctx: &mut Context) -> String {
    let r = run(ctx, "assumptions", &[]).unwrap().remove(0);
    match r {
        Arg::Sym(s) => array_rows(&s).join("; "),
        o => panic!("{o:?}"),
    }
}

#[test]
fn sqrt_x4_needs_real() {
    // Principal root: sqrt((1i)^4) = 1, so sqrt(x^4) = x^2 only for real x.
    let mut c = Context::default();
    assert_eq!(ev(&mut c, "sqrt(x^4)"), "(x^4)^(1/2)");
    assert_eq!(ev(&mut c, "subs(sqrt(x^4), x, 1i)"), "1");
    assume_text(&mut c, "x", "real").unwrap();
    assert_eq!(ev(&mut c, "sqrt(x^4)"), "x^2");
    assert_eq!(ev(&mut c, "sqrt(x^2)"), "abs(x)");
    assert_eq!(ev(&mut c, "sqrt(x^6)"), "abs(x)^3");
}
#[test]
fn assume_array_is_a_conjunction() {
    let mut c = Context::default();
    assume_arr(&mut c, "[x > 0, x < 2]", false).unwrap();
    assert_eq!(stored(&mut c), "[x > 0, x < 2]");
    assert!(always(&mut c, "x < 3"));
    assert!(always(&mut c, "x > -1"));
}
#[test]
fn assume_array_error_leaves_store_unchanged() {
    let mut c = Context::default();
    assume_arr(&mut c, "x > 0", false).unwrap();
    let before = stored(&mut c);
    let e = assume_arr(&mut c, "[y > 0, x < 0]", true).unwrap_err();
    assert_eq!(e, "Inconsistent assumptions.");
    assert_eq!(stored(&mut c), before);
}
#[test]
fn assume_type_array_error_leaves_store_unchanged() {
    let mut c = Context::default();
    assume_arr(&mut c, "y == 1i", false).unwrap();
    let before = stored(&mut c);
    let a = sym(&mut c, "[x, y]");
    let r = call("assumeAlso", &[a, text("real")], 0, &mut c).unwrap();
    assert_eq!(r.unwrap_err().to_string(), "Inconsistent assumptions.");
    assert_eq!(stored(&mut c), before);
}
#[test]
fn assume_nonzero_proves_nonzero() {
    let mut c = with("assume(x ~= 0)");
    assert!(always(&mut c, "x ~= 0"));
    assert!(!always(&mut c, "x == 0"));
    assert!(always(&mut c, "2*x ~= 0"));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
}
#[test]
fn assume_equality_proves_equality() {
    let mut c = with("assume(x == 2)");
    assert!(always(&mut c, "x == 2"));
    assert!(always(&mut c, "x ~= 3"));
    assert!(always(&mut c, "x >= 2"));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
}
#[test]
fn real_then_imaginary_is_inconsistent() {
    // Doc assumeAlso: assume(x, 'real') then assumeAlso(x == i) -> conflicting assumptions.
    let mut c = Context::default();
    assume_text(&mut c, "x", "real").unwrap();
    assert_eq!(
        assume_arr(&mut c, "x == 1i", true).unwrap_err(),
        "Inconsistent assumptions."
    );
    assert_eq!(stored(&mut c), "in(x, 'real')");
}
#[test]
fn imaginary_then_real_is_inconsistent() {
    let mut c = Context::default();
    assume_arr(&mut c, "x == 1i", false).unwrap();
    assert_eq!(
        assume_text_also(&mut c, "x", "real").unwrap_err(),
        "Inconsistent assumptions."
    );
    assert_eq!(assume::is_real(&x(), &c), Some(false));
}

fn assume_text_also(ctx: &mut Context, x: &str, ty: &str) -> Result<(), String> {
    let a = sym(ctx, x);
    call("assumeAlso", &[a, text(ty)], 0, ctx)
        .expect("assumeAlso")
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn symvar_skips_in_type_tag() {
    let mut c = Context::default();
    let a = sym(&mut c, "x");
    let cond = run(&mut c, "in", &[a, text("integer")]).unwrap().remove(0);
    let v = run(&mut c, "symvar", std::slice::from_ref(&cond))
        .unwrap()
        .remove(0);
    assert_eq!(v, Arg::Sym(SymArray::row(vec![x()])));
    let n = Arg::Double {
        dims: vec![1, 1],
        re: vec![5.0],
        im: None,
    };
    let v = run(&mut c, "symvar", &[cond, n]).unwrap().remove(0);
    assert_eq!(v, Arg::Sym(SymArray::row(vec![x()])));
}
#[test]
fn unknown_explicit_false_does_not_warn() {
    let mut c = Context::default();
    assert_eq!(always_mode(&mut c, "x > 0", "false"), Ok(false));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    assert!(!always(&mut c, "x > 0"));
    assert_eq!(c.warnings.len(), 1);
}
#[test]
fn children_product_printed_order() {
    let mut c = Context::default();
    assert_eq!(ev(&mut c, "children(x^2*y)"), "[x^2, y]");
    assert_eq!(ev(&mut c, "children(x/y)"), "[x, 1/y]");
}
#[test]
fn logical_is_the_literal_truth() {
    let mut c = Context::default();
    let t = |c: &mut Context, s: &str| -> Result<Arg, String> {
        let a = sym(c, s);
        run(c, "logical", &[a]).map(|mut v| v.remove(0))
    };
    assert_eq!(t(&mut c, "sym(1)/3 < sym(1)/2"), Ok(Arg::logical(true)));
    assert_eq!(t(&mut c, "sym(3) >= 4"), Ok(Arg::logical(false)));
    // Constants: decided numerically with a safe margin (pi - 3 = 0.14).
    assert_eq!(t(&mut c, "pi > 3"), Ok(Arg::logical(true)));
    assert_eq!(t(&mut c, "sqrt(sym(2)) < 1"), Ok(Arg::logical(false)));
    assert_eq!(t(&mut c, "x == x"), Ok(Arg::logical(true)));
    assert_eq!(t(&mut c, "sym(1) < 2 & sym(3) > 2"), Ok(Arg::logical(true)));
    // mpmath (55 digits): sin(100000000000001345) = -0.7716...; doubles cannot decide it.
    let e = t(&mut c, "sin(sym(100000000000001345)) > 0").unwrap_err();
    assert!(
        e.starts_with("Unable to prove 'sin(100000000000001345) > 0' literally."),
        "{e}"
    );
    let e = t(&mut c, "x == 2").unwrap_err();
    assert_eq!(
        e,
        "Unable to prove 'x == 2' literally. Use 'isAlways' to test the statement mathematically."
    );
    assert!(
        matsym::elem::truth(&Expr::rel(
            matsym::expr::RelOp::Lt,
            &Expr::int(1),
            &Expr::int(2)
        ))
        .unwrap()
    );
}
#[test]
fn is_always_huge_sine_is_unknown() {
    let mut c = Context::default();
    assert!(always_mode(&mut c, "sin(sym(100000000000001345)) > 0", "error").is_err());
    assert!(always(&mut c, "pi > 3"));
}
