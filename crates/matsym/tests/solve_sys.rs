//! s2 stage 3: solve for systems of equations and vpasolve. Expected values: MathWorks doc pages
//! (sym.solve, sym.vpasolve; behaviour and output shapes) and SymPy 1.14 (`sp.solve`,
//! `sp.nonlinsolve`, `sp.nroots`, `sp.nsolve` at 30 digits; expression named in each comment).

use std::sync::atomic::Ordering;

use matsym::funcs::{self, Arg};
use matsym::{Context, SymError, array_rows, convert, eval_str};

fn sym(ctx: &mut Context, t: &str) -> Arg {
    Arg::Sym(eval_str(t, ctx).unwrap_or_else(|e| panic!("{t}: {e}")))
}

fn show(a: &Arg) -> String {
    match a {
        Arg::Sym(s) => array_rows(s).join("; "),
        Arg::Struct(fields) => fields
            .iter()
            .map(|(n, v)| format!("{n}: {}", show(v)))
            .collect::<Vec<_>>()
            .join(" | "),
        other => format!("{other:?}"),
    }
}

/// Items: `'Name'` texts, `true`/`false` logicals, `#1 2 3` doubles (row), `#c 2 4` doubles
/// (column), `#m r c v1 v2 ...` doubles (column-major), else sym expressions.
fn args_of(ctx: &mut Context, items: &[&str]) -> Vec<Arg> {
    items
        .iter()
        .map(|t| match *t {
            "true" => Arg::logical(true),
            "false" => Arg::logical(false),
            _ if t.starts_with('\'') => Arg::Text(t.trim_matches('\'').to_string()),
            _ if t.starts_with("#m ") => {
                let v: Vec<f64> = t[3..]
                    .split_whitespace()
                    .map(|x| x.parse().unwrap())
                    .collect();
                Arg::Double {
                    dims: vec![v[0] as usize, v[1] as usize],
                    re: v[2..].to_vec(),
                    im: None,
                }
            }
            _ if t.starts_with("#c ") => {
                let v: Vec<f64> = t[3..]
                    .split_whitespace()
                    .map(|x| x.parse().unwrap())
                    .collect();
                Arg::Double {
                    dims: vec![v.len(), 1],
                    re: v,
                    im: None,
                }
            }
            _ if t.starts_with('#') => {
                let v: Vec<f64> = t[1..]
                    .split_whitespace()
                    .map(|x| x.parse().unwrap())
                    .collect();
                Arg::Double {
                    dims: vec![1, v.len()],
                    re: v,
                    im: None,
                }
            }
            _ => sym(ctx, t),
        })
        .collect()
}

fn call_in(
    ctx: &mut Context,
    name: &str,
    items: &[&str],
    nargout: usize,
) -> Result<Vec<Arg>, SymError> {
    let args = args_of(ctx, items);
    funcs::call(name, &args, nargout, ctx).expect("known builtin")
}

fn call(name: &str, items: &[&str], nargout: usize) -> Result<Vec<Arg>, SymError> {
    call_in(&mut Context::default(), name, items, nargout)
}

fn one(name: &str, items: &[&str]) -> String {
    match call(name, items, 1) {
        Ok(v) => show(&v[0]),
        Err(e) => format!("error: {e}"),
    }
}

fn outs(name: &str, items: &[&str], nargout: usize) -> Vec<String> {
    match call(name, items, nargout) {
        Ok(v) => v.iter().map(show).collect(),
        Err(e) => vec![format!("error: {e}")],
    }
}

fn err(name: &str, items: &[&str], nargout: usize) -> String {
    match call(name, items, nargout) {
        Ok(v) => panic!(
            "expected an error, got {:?}",
            v.iter().map(show).collect::<Vec<_>>()
        ),
        Err(e) => e.to_string(),
    }
}

fn value(e: &str) -> (f64, f64) {
    let mut ctx = Context::default();
    let s = eval_str(e, &mut ctx).unwrap();
    convert::to_complex(&s.data[0], &ctx.limits).unwrap()
}

/// Every entry of the sym output is numeric; returns them as f64 pairs.
fn nums(a: &Arg) -> Vec<(f64, f64)> {
    let Arg::Sym(s) = a else {
        panic!("not sym: {a:?}")
    };
    let lim = matsym::Limits::default();
    s.data
        .iter()
        .map(|e| convert::to_complex(e, &lim).unwrap())
        .collect()
}

fn field<'a>(a: &'a Arg, name: &str) -> &'a Arg {
    let Arg::Struct(fields) = a else {
        panic!("not a struct: {a:?}")
    };
    &fields.iter().find(|(n, _)| n == name).expect("field").1
}

fn field_names(a: &Arg) -> Vec<String> {
    let Arg::Struct(fields) = a else {
        panic!("not a struct: {a:?}")
    };
    fields.iter().map(|(n, _)| n.clone()).collect()
}

// ---------------------------------------------------------------- solve: linear systems

#[test]
fn doc_struct_output_fields() {
    // doc: S = solve([2*u + v == 0, u - v == 1], [u v]) -> S.u = 1/3, S.v = -2/3
    let v = call("solve", &["[2*u + v == 0, u - v == 1]", "[u, v]"], 1).unwrap();
    assert_eq!(field_names(&v[0]), ["u", "v"]);
    assert_eq!(show(field(&v[0], "u")), "1/3");
    assert_eq!(show(field(&v[0], "v")), "-2/3");
}

#[test]
fn doc_two_outputs_follow_vars_order() {
    // doc: [solv, solu] = solve([2*u^2 + v^2 == 0, u - v == 1], [v u]); 3*v^2 + 4*v + 2 = 0
    let o = outs("solve", &["[2*u^2 + v^2 == 0, u - v == 1]", "[v, u]"], 2);
    assert_eq!(o.len(), 2);
    let v = call("solve", &["[2*u^2 + v^2 == 0, u - v == 1]", "[v, u]"], 2).unwrap();
    let (sv, su) = (nums(&v[0]), nums(&v[1]));
    assert_eq!(sv.len(), 2);
    for (a, b) in sv.iter().zip(&su) {
        assert!((b.0 - a.0 - 1.0).abs() < 1e-12 && (b.1 - a.1).abs() < 1e-12);
        assert!((a.0 + 2.0 / 3.0).abs() < 1e-12);
        assert!((a.1.abs() - 2f64.sqrt() / 3.0).abs() < 1e-12);
    }
}

#[test]
fn doc_inconsistent_one_unknown_is_empty() {
    assert_eq!(
        one("solve", &["[3*u + 2, 3*u + 1]", "u"]),
        "Empty sym: 0-by-1"
    );
}

#[test]
fn linear_unique_three_unknowns() {
    let v = outs(
        "solve",
        &[
            "[x + 2*y + 3*z == 6, 2*x - y + z == 2, x + y - z == 1]",
            "[x, y, z]",
        ],
        3,
    );
    assert_eq!(v, ["1", "1", "1"]);
}

#[test]
fn linear_default_vars_from_symvar() {
    let v = call("solve", &["[x + y == 3, x - y == 1]"], 1).unwrap();
    assert_eq!(field_names(&v[0]), ["x", "y"]);
    assert_eq!(show(field(&v[0], "x")), "2");
}

#[test]
fn linear_inconsistent_is_empty_struct() {
    let v = call("solve", &["[x + y == 1, 2*x + 2*y == 3]", "[x, y]"], 1).unwrap();
    assert_eq!(show(field(&v[0], "x")), "Empty sym: 0-by-1");
    assert_eq!(show(field(&v[0], "y")), "Empty sym: 0-by-1");
}

#[test]
fn linear_underdetermined_keeps_free_unknown() {
    // sp.solve([x + y - 1], [x, y]) -> {x: 1 - y}
    let v = outs("solve", &["[x + y == 1, 2*x + 2*y == 2]", "[x, y]"], 2);
    assert_eq!(v, ["1 - y", "y"]);
}

#[test]
fn linear_underdetermined_return_conditions_parameter() {
    let v = call(
        "solve",
        &[
            "[x + y == 1, 2*x + 2*y == 2]",
            "[x, y]",
            "'ReturnConditions'",
            "true",
        ],
        1,
    )
    .unwrap();
    assert_eq!(field_names(&v[0]), ["x", "y", "parameters", "conditions"]);
    assert_eq!(show(field(&v[0], "x")), "1 - z");
    assert_eq!(show(field(&v[0], "y")), "z");
    assert_eq!(show(field(&v[0], "parameters")), "z");
    assert_eq!(show(field(&v[0], "conditions")), "symtrue");
}

#[test]
fn linear_return_conditions_parameter_avoids_used_names() {
    let v = call(
        "solve",
        &[
            "[x + y == z, 2*x + 2*y == 2*z]",
            "[x, y]",
            "'ReturnConditions'",
            "true",
        ],
        1,
    )
    .unwrap();
    assert_eq!(show(field(&v[0], "parameters")), "z1");
    assert_eq!(show(field(&v[0], "x")), "z - z1");
}

#[test]
fn linear_return_conditions_four_outputs() {
    let v = outs(
        "solve",
        &[
            "[x + y == 3, x - y == 1]",
            "[x, y]",
            "'ReturnConditions'",
            "true",
        ],
        4,
    );
    assert_eq!(v, ["2", "1", "Empty sym: 1-by-0", "symtrue"]);
}

#[test]
fn linear_symbolic_coefficients() {
    // sp.solve([a*x + b*y - c, x - y], [x, y]) -> c/(a + b)
    assert_eq!(
        outs("solve", &["[a*x + b*y == c, x - y == 0]", "[x, y]"], 2),
        ["c/(a + b)", "c/(a + b)"]
    );
}

#[test]
fn linear_rational_coefficients() {
    assert_eq!(
        outs("solve", &["[x/2 + y/3 == 1, x - y == 1/2]", "[x, y]"], 2),
        ["7/5", "9/10"]
    );
}

#[test]
fn linear_overdetermined_consistent() {
    assert_eq!(
        outs(
            "solve",
            &["[x + y == 1, x - y == 0, 2*x == 1]", "[x, y]"],
            2
        ),
        ["1/2", "1/2"]
    );
}

#[test]
fn linear_overdetermined_inconsistent() {
    assert_eq!(
        outs("solve", &["[x + y == 1, x - y == 0, x == 2]", "[x, y]"], 2),
        ["Empty sym: 0-by-1", "Empty sym: 0-by-1"]
    );
}

#[test]
fn linear_expressions_without_equals() {
    assert_eq!(
        outs("solve", &["[x + y - 3, x - y - 1]", "[x, y]"], 2),
        ["2", "1"]
    );
}

#[test]
fn linear_column_of_equations() {
    assert_eq!(
        outs("solve", &["[x + y == 3; x - y == 1]", "[x; y]"], 2),
        ["2", "1"]
    );
}

#[test]
fn linear_four_unknowns() {
    // sp.solve([a+b+c+d-10, a-b-1, c-d-1, a-c-1]) -> a=7/2, b=5/2, c=5/2, d=3/2
    assert_eq!(
        outs(
            "solve",
            &[
                "[a + b + c + d == 10, a - b == 1, c - d == 1, a - c == 1]",
                "[a, b, c, d]"
            ],
            4,
        ),
        ["7/2", "5/2", "5/2", "3/2"]
    );
}

// ---------------------------------------------------------------- solve: polynomial systems

fn rows_of(name: &str, items: &[&str], n: usize) -> Vec<Vec<(f64, f64)>> {
    let v = call(name, items, n).unwrap();
    let cols: Vec<Vec<(f64, f64)>> = v.iter().map(nums).collect();
    (0..cols[0].len())
        .map(|k| cols.iter().map(|c| c[k]).collect())
        .collect()
}

fn has_row(rows: &[Vec<(f64, f64)>], want: &[(f64, f64)]) -> bool {
    rows.iter().any(|r| {
        r.iter()
            .zip(want)
            .all(|(a, b)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9)
    })
}

#[test]
fn poly_circle_and_line() {
    let r = rows_of("solve", &["[x^2 + y^2 == 1, x - y == 0]", "[x, y]"], 2);
    let h = 0.5f64.sqrt();
    assert_eq!(r.len(), 2);
    assert!(has_row(&r, &[(h, 0.0), (h, 0.0)]));
    assert!(has_row(&r, &[(-h, 0.0), (-h, 0.0)]));
}

#[test]
fn poly_four_real_solutions() {
    // sp.solve([x**2 + y**2 - 5, x*y - 2]) -> (+-1, +-2), (+-2, +-1)
    let r = rows_of("solve", &["[x^2 + y^2 == 5, x*y == 2]", "[x, y]"], 2);
    assert_eq!(r.len(), 4);
    for w in [(1.0, 2.0), (2.0, 1.0), (-1.0, -2.0), (-2.0, -1.0)] {
        assert!(has_row(&r, &[(w.0, 0.0), (w.1, 0.0)]));
    }
}

#[test]
fn poly_parabola_and_line() {
    let r = rows_of("solve", &["[x^2 - y == 0, x + y == 2]", "[x, y]"], 2);
    assert_eq!(r.len(), 2);
    assert!(has_row(&r, &[(1.0, 0.0), (1.0, 0.0)]));
    assert!(has_row(&r, &[(-2.0, 0.0), (4.0, 0.0)]));
}

#[test]
fn poly_double_root_listed_once() {
    // x*y = 1, x + y = 2: (x - 1)^2 = 0, one solution (sp.solve gives one dict)
    assert_eq!(
        outs("solve", &["[x*y == 1, x + y == 2]", "[x, y]"], 2),
        ["1", "1"]
    );
}

#[test]
fn poly_complex_solutions() {
    // x^2 = y, y^2 = x: x^4 = x -> 0, 1 and the two complex cube roots of unity
    let r = rows_of("solve", &["[x^2 == y, y^2 == x]", "[x, y]"], 2);
    assert_eq!(r.len(), 4);
    let w = (-0.5, 3f64.sqrt() / 2.0);
    assert!(has_row(&r, &[w, (w.0, -w.1)]));
}

#[test]
fn poly_three_unknowns_symmetric() {
    // roots of t^3 - 6 t^2 + 11 t - 6: all 6 permutations of (1, 2, 3)
    let r = rows_of(
        "solve",
        &[
            "[x + y + z == 6, x*y + y*z + x*z == 11, x*y*z == 6]",
            "[x, y, z]",
        ],
        3,
    );
    assert_eq!(r.len(), 6);
    assert!(has_row(&r, &[(3.0, 0.0), (1.0, 0.0), (2.0, 0.0)]));
}

#[test]
fn poly_inconsistent_circles() {
    assert_eq!(
        outs("solve", &["[x^2 + y^2 == 1, x^2 + y^2 == 2]", "[x, y]"], 2),
        ["Empty sym: 0-by-1", "Empty sym: 0-by-1"]
    );
}

#[test]
fn poly_product_zero() {
    let r = rows_of("solve", &["[x*y == 0, x + y == 1]", "[x, y]"], 2);
    assert_eq!(r.len(), 2);
    assert!(has_row(&r, &[(1.0, 0.0), (0.0, 0.0)]));
    assert!(has_row(&r, &[(0.0, 0.0), (1.0, 0.0)]));
}

#[test]
fn poly_real_option_drops_complex() {
    let r = rows_of(
        "solve",
        &["[x^2 == y, y^2 == x]", "[x, y]", "'Real'", "true"],
        2,
    );
    assert_eq!(r.len(), 2);
}

#[test]
fn poly_principal_value_one_solution() {
    let r = rows_of(
        "solve",
        &[
            "[x^2 + y^2 == 5, x*y == 2]",
            "[x, y]",
            "'PrincipalValue'",
            "true",
        ],
        2,
    );
    assert_eq!(r.len(), 1);
}

#[test]
fn poly_radical_solutions_exact() {
    // x^2 + y = 3, x + y^2 = 3: (2, -1), (-1, 2), x = y = (-1 +- sqrt(13))/2
    let r = rows_of("solve", &["[x^2 + y == 3, x + y^2 == 3]", "[x, y]"], 2);
    assert_eq!(r.len(), 4);
    let a = (13f64.sqrt() - 1.0) / 2.0;
    assert!(has_row(&r, &[(a, 0.0), (a, 0.0)]));
    assert!(has_row(&r, &[(2.0, 0.0), (-1.0, 0.0)]));
}

#[test]
fn poly_struct_rows_aligned() {
    let v = call("solve", &["[x^2 - y == 0, x + y == 2]", "[x, y]"], 1).unwrap();
    let (xs, ys) = (nums(field(&v[0], "x")), nums(field(&v[0], "y")));
    for (x, y) in xs.iter().zip(&ys) {
        assert!((x.0 * x.0 - y.0).abs() < 1e-12);
    }
}

#[test]
fn poly_cubic_with_line() {
    // x^3 + x - 2 = (x - 1)(x^2 + x + 2)
    let r = rows_of("solve", &["[x^3 + y == 2, x - y == 0]", "[x, y]"], 2);
    assert_eq!(r.len(), 3);
    assert!(has_row(&r, &[(1.0, 0.0), (1.0, 0.0)]));
}

#[test]
fn poly_symbolic_coefficients_by_substitution() {
    // x*y = a, x + y = b: x, y = (b +- sqrt(b^2 - 4a))/2
    let v = outs("solve", &["[x*y == a, x + y == b]", "[x, y]"], 2);
    assert!(v[0].contains("(b^2 - 4*a)^(1/2)"), "{v:?}");
    let mut ctx = Context::default();
    let s = call_in(&mut ctx, "solve", &["[x*y == a, x + y == b]", "[x, y]"], 2).unwrap();
    let (Arg::Sym(xs), Arg::Sym(ys)) = (&s[0], &s[1]) else {
        panic!()
    };
    assert_eq!(xs.data.len(), 2);
    for k in 0..2 {
        let t = format!(
            "subs(subs(({})*({}) - a, a, 2), b, 5)",
            matsym::to_matlab(&xs.data[k]),
            matsym::to_matlab(&ys.data[k])
        );
        let r = value(&t);
        assert!(r.0.abs() < 1e-12 && r.1.abs() < 1e-12, "{t}");
    }
}

// ---------------------------------------------------------------- solve: non-polynomial systems

#[test]
fn nonpoly_exp_substitution() {
    assert_eq!(
        outs("solve", &["[exp(x) == y, y == 2]", "[x, y]"], 2),
        ["log(2)", "2"]
    );
}

#[test]
fn nonpoly_log_substitution() {
    assert_eq!(
        outs("solve", &["[log(x) + y == 1, y == 1]", "[x, y]"], 2),
        ["1", "1"]
    );
}

#[test]
fn nonpoly_sqrt_substitution() {
    assert_eq!(
        outs("solve", &["[sqrt(x) == y, y == 3]", "[x, y]"], 2),
        ["9", "3"]
    );
}

#[test]
fn nonpoly_pole_excluded() {
    // 1/x + 1/y = 1, x = y: x = 2 (x = 0 is a pole)
    assert_eq!(
        outs("solve", &["[1/x + 1/y == 1, x - y == 0]", "[x, y]"], 2),
        ["2", "2"]
    );
}

#[test]
fn nonpoly_unable_warns_and_is_empty() {
    let mut ctx = Context::default();
    let v = call_in(
        &mut ctx,
        "solve",
        &[
            "[sin(x*y) + exp(x + y^3) == x, cos(x - y^2) == log(y + x^5)]",
            "[x, y]",
        ],
        2,
    )
    .unwrap();
    assert_eq!(show(&v[0]), "Empty sym: 0-by-1");
    assert!(
        ctx.warnings
            .iter()
            .any(|w| w == "Unable to find explicit solution. For options, see help."),
        "{:?}",
        ctx.warnings
    );
}

#[test]
fn nonpoly_return_conditions_family() {
    // sin(x) = y, y = 0 with ReturnConditions: x = pi*k
    let v = call(
        "solve",
        &[
            "[sin(x) == y, y == 0]",
            "[x, y]",
            "'ReturnConditions'",
            "true",
        ],
        1,
    )
    .unwrap();
    let x = show(field(&v[0], "x"));
    assert!(x.contains('k'), "{x}");
    assert!(show(field(&v[0], "parameters")).contains('k'));
}

// ---------------------------------------------------------------- solve: arguments and outputs

#[test]
fn too_many_outputs_is_an_error() {
    let e = err("solve", &["[x + y == 3, x - y == 1]", "[x, y]"], 3);
    assert!(e.contains("output arguments"), "{e}");
}

#[test]
fn return_conditions_three_outputs_is_an_error() {
    let e = err(
        "solve",
        &[
            "[x + y == 3, x - y == 1]",
            "[x, y]",
            "'ReturnConditions'",
            "true",
        ],
        3,
    );
    assert!(e.contains("output arguments"), "{e}");
}

#[test]
fn inequality_in_system_rejected() {
    let e = err("solve", &["[x + y == 3, x > 0]", "[x, y]"], 2);
    assert!(e.contains("not supported"), "{e}");
}

#[test]
fn single_unknown_two_equations_common_root() {
    assert_eq!(one("solve", &["[x^2 == 4, x + 2 == 0]", "x"]), "-2");
}

#[test]
fn cancel_flag_stops_system_solve() {
    let mut ctx = Context::default();
    let args = args_of(&mut ctx, &["[x^2 + y^2 == 5, x*y == 2]", "[x, y]"]);
    ctx.cancel.store(true, Ordering::Relaxed);
    let r = funcs::call("solve", &args, 2, &mut ctx).unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

#[test]
fn groebner_respects_size_limits() {
    // High-degree dense system with a tight coefficient bit limit must fail with the limit error.
    let mut ctx = Context::default();
    ctx.limits.max_bits = 64;
    let r = call_in(
        &mut ctx,
        "solve",
        &[
            "[x^5 + 3*y^4 == 7*x*y + 11, y^5 - 2*x^3 == 13*y - 5]",
            "[x, y]",
        ],
        2,
    );
    assert!(
        matches!(
            r,
            Err(SymError::NumberTooLarge { .. } | SymError::TooManyNodes { .. })
        ),
        "expected size/bit limit error, got {r:?}"
    );
}

// ---------------------------------------------------------------- vpasolve

#[test]
fn vpa_doc_polynomial_all_roots() {
    assert_eq!(
        one("vpasolve", &["2*x^4 + 3*x^3 - 4*x^2 - 3*x + 2 == 0", "x"]),
        "[-2.0]; [-1.0]; [ 0.5]; [ 1.0]"
    );
}

#[test]
fn vpa_doc_nonpolynomial_one_solution() {
    assert_eq!(
        one("vpasolve", &["sin(x) == 1/2", "x"]),
        "0.52359877559829887307710723054658"
    );
}

#[test]
fn vpa_doc_start_points() {
    assert_eq!(
        one("vpasolve", &["200*sin(x) == x^3 - 1", "x", "-3"]),
        "-3.0009954677086430679926572924945"
    );
    assert_eq!(
        one("vpasolve", &["200*sin(x) == x^3 - 1", "x", "#4"]),
        "3.0098746383859522384063444361906"
    );
}

#[test]
fn vpa_doc_system_struct() {
    let v = call("vpasolve", &["[v^3 + 2*u == v, v^2 == u]", "[u, v]"], 1).unwrap();
    assert_eq!(field_names(&v[0]), ["u", "v"]);
    assert_eq!(nums(field(&v[0], "u")).len(), 3);
}

#[test]
fn vpa_doc_no_solution_empty() {
    assert_eq!(
        one("vpasolve", &["[3*x + 2, 3*x + 1]", "x"]),
        "Empty sym: 0-by-1"
    );
}

#[test]
fn vpa_doc_real_range() {
    assert_eq!(
        one("vpasolve", &["x^6 - x^2 == 3", "x", "[-Inf, Inf]"]),
        "[-1.2929423350084724369196550436382]; [ 1.2929423350084724369196550436382]"
    );
}

#[test]
fn vpa_doc_nonnegative_range_double() {
    let mut ctx = Context::default();
    let mut args = args_of(&mut ctx, &["x^6 - x^2 == 3", "x"]);
    args.push(Arg::Double {
        dims: vec![1, 2],
        re: vec![0.0, f64::INFINITY],
        im: None,
    });
    let v = funcs::call("vpasolve", &args, 1, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(show(&v[0]), "1.2929423350084724369196550436382");
}

#[test]
fn vpa_doc_complex_box() {
    let v = call("vpasolve", &["x^6 - x^2 == 3", "x", "[-1, 1 + 2i]"], 1).unwrap();
    let r = nums(&v[0]);
    assert_eq!(r.len(), 2);
    assert!(r.iter().all(|z| z.1 > 0.0 && z.0.abs() <= 1.0));
}

#[test]
fn vpa_doc_system_start_column() {
    let o = outs(
        "vpasolve",
        &[
            "[exp(-x^2 - y^2)*(x - 4) - exp((-x^2 - y^2)/2)*(x - 2) == 0, exp(-x^2 - y^2)*(y - 2) - exp((-x^2 - y^2)/2)*(y - 4) == 0]",
            "[x, y]",
            "#c 2 4",
        ],
        2,
    );
    assert_eq!(
        o,
        [
            "1.9999092125057125429174334656647",
            "4.0000907874942874570825665343353"
        ]
    );
}

#[test]
fn vpa_doc_default_start_zero() {
    assert_eq!(one("vpasolve", &["x - tan(x)", "x"]), "0");
}

#[test]
fn vpa_doc_range_with_random() {
    // doc: vpasolve(x - tan(x), x, [10 12], Random=true) = 10.904121659428899827148702790189
    assert_eq!(
        one(
            "vpasolve",
            &["x - tan(x)", "x", "#10 12", "'Random'", "true"]
        ),
        "10.904121659428899827148702790189"
    );
}

#[test]
fn vpa_random_gives_a_root() {
    let v = call("vpasolve", &["x - tan(x)", "x", "'Random'", "true"], 1).unwrap();
    let r = nums(&v[0]);
    assert_eq!(r.len(), 1);
    assert!((r[0].0 - r[0].0.tan()).abs() < 1e-6 * (1.0 + r[0].0.abs()));
}

#[test]
fn vpa_digits_follow_context() {
    let mut ctx = Context {
        digits: 10,
        ..Default::default()
    };
    let v = call_in(&mut ctx, "vpasolve", &["x^2 - 2 == 0", "x", "[0, Inf]"], 1).unwrap();
    assert_eq!(show(&v[0]), "1.414213562");
}

#[test]
fn vpa_fifty_digits() {
    // mpmath.mp.dps = 50; mpmath.sqrt(2)
    let mut ctx = Context {
        digits: 50,
        ..Default::default()
    };
    let v = call_in(&mut ctx, "vpasolve", &["x^2 == 2", "x", "#0 2"], 1).unwrap();
    assert_eq!(
        show(&v[0]),
        "1.4142135623730950488016887242096980785696718753769"
    );
}

#[test]
fn vpa_quintic_all_roots() {
    // sp.Poly(x**5 + x + 3).nroots(n=30): one real root -1.1329975658850652667...
    let v = call("vpasolve", &["x^5 + x + 3 == 0", "x"], 1).unwrap();
    let r = nums(&v[0]);
    assert_eq!(r.len(), 5);
    assert!((r[0].0 + 1.1329975658850653).abs() < 1e-14 && r[0].1 == 0.0);
}

#[test]
fn vpa_repeated_roots_with_multiplicity() {
    assert_eq!(
        one("vpasolve", &["(x - 1)^2*(x + 2) == 0", "x"]),
        "[-2.0]; [ 1.0]; [ 1.0]"
    );
}

#[test]
fn vpa_dottie_number() {
    // mpmath.findroot(lambda x: mpmath.cos(x) - x, 0.7) at 32 digits
    assert_eq!(
        one("vpasolve", &["cos(x) == x", "x"]),
        "0.73908513321516064165531208767387"
    );
}

#[test]
fn vpa_omega_constant() {
    // mpmath.lambertw(1) = 0.56714329040978387299996866221036
    assert_eq!(
        one("vpasolve", &["x*exp(x) == 1", "x"]),
        "0.56714329040978387299996866221036"
    );
}

#[test]
fn vpa_scalar_start_for_log() {
    assert_eq!(
        one("vpasolve", &["log(x) == 1", "x", "#2"]),
        "2.7182818284590452353602874713527"
    );
}

#[test]
fn vpa_default_variable() {
    assert_eq!(
        one("vpasolve", &["exp(x) == 3"]),
        "1.0986122886681096913952452369225"
    );
}

#[test]
fn vpa_linear_system_two_outputs() {
    assert_eq!(
        outs("vpasolve", &["[x + y == 3, x - y == 1]", "[x, y]"], 2),
        ["2.0", "1.0"]
    );
}

#[test]
fn vpa_polynomial_system_all_solutions() {
    let r = rows_of("vpasolve", &["[x^2 + y^2 == 4, x*y == 1]", "[x, y]"], 2);
    assert_eq!(r.len(), 4);
    for s in &r {
        assert!((s[0].0 * s[0].0 + s[1].0 * s[1].0 - 4.0).abs() < 1e-12);
    }
}

#[test]
fn vpa_nonpoly_system_newton() {
    // sp.nsolve([sin(x) + y - 1, x - y], [x, y], [0.5, 0.5], prec=30)
    let o = outs(
        "vpasolve",
        &["[sin(x) + y == 1, x - y == 0]", "[x, y]", "#c 0.5 0.5"],
        2,
    );
    assert_eq!(o[0], "0.51097342938856910952001397114508");
    assert_eq!(o[0], o[1]);
}

#[test]
fn vpa_system_scalar_start_for_all() {
    let o = outs("vpasolve", &["[cos(x) == y, x == y]", "[x, y]", "#1"], 2);
    assert_eq!(o[0], "0.73908513321516064165531208767387");
}

#[test]
fn vpa_system_range_matrix() {
    // ranges [0 2; 0 2] (2-by-2, one row per unknown)
    let o = outs(
        "vpasolve",
        &["[exp(x) + y == 4, x + y == 2]", "[x, y]", "#m 2 2 0 0 2 2"],
        2,
    );
    assert_eq!(o[0], "1.1461932206205825852370610285214");
}

#[test]
fn vpa_range_without_root_is_empty() {
    assert_eq!(
        one("vpasolve", &["x^2 == 2", "x", "#5 6"]),
        "Empty sym: 0-by-1"
    );
}

#[test]
fn vpa_bad_init_shape() {
    let e = err("vpasolve", &["x + y == 1", "[x, y]", "#1 2 3"], 1);
    assert!(e.contains("Initial guesses"), "{e}");
}

#[test]
fn vpa_bad_random_value() {
    let e = err("vpasolve", &["x == 1", "x", "'Random'", "[x]"], 1);
    assert!(e.contains("Random"), "{e}");
}

#[test]
fn vpa_unknown_option() {
    let e = err("vpasolve", &["x == 1", "x", "'Digits'", "true"], 1);
    assert!(e.contains("Invalid argument"), "{e}");
}

#[test]
fn vpa_too_many_outputs_single_unknown() {
    let e = err("vpasolve", &["x^2 == 2", "x"], 2);
    assert!(e.contains("output"), "{e}");
}

#[test]
fn vpa_underdetermined_rejected() {
    let e = err(
        "vpasolve",
        &["[x + y + z == 1, x - y == 0]", "[x, y, z]"],
        1,
    );
    assert!(e.contains("Number of equations"), "{e}");
}

#[test]
fn vpa_cancel_flag() {
    let mut ctx = Context::default();
    let args = args_of(&mut ctx, &["cos(x) == x", "x"]);
    ctx.cancel.store(true, Ordering::Relaxed);
    let r = funcs::call("vpasolve", &args, 1, &mut ctx).unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

#[test]
fn poly_three_products() {
    // sp.solve([x*y - 2, y*z - 6, x*z - 3]) -> (1, 2, 3), (-1, -2, -3)
    let r = rows_of("solve", &["[x*y == 2, y*z == 6, x*z == 3]", "[x, y, z]"], 3);
    assert_eq!(r.len(), 2);
    assert!(has_row(&r, &[(1.0, 0.0), (2.0, 0.0), (3.0, 0.0)]));
    assert!(has_row(&r, &[(-1.0, 0.0), (-2.0, 0.0), (-3.0, 0.0)]));
}

#[test]
fn linear_three_unknowns_symbolic_right_side() {
    assert_eq!(
        outs(
            "solve",
            &["[x + y + z == a, x - y == b, x + z == c]", "[x, y, z]"],
            3
        ),
        ["a + b - c", "a - c", "2*c - a - b"]
    );
}

#[test]
fn vpa_polynomial_system_with_root_objects() {
    // x^3 + y^3 = 2, x^2 + y^2 = 2: exact solutions hold root(z^4 + ...) objects, evaluated numerically
    let r = rows_of(
        "vpasolve",
        &["[x^3 + y^3 == 2, x^2 + y^2 == 2]", "[x, y]"],
        2,
    );
    assert!(r.len() >= 4, "{r:?}");
    for s in &r {
        let (x, y) = (s[0], s[1]);
        let x2 = (x.0 * x.0 - x.1 * x.1, 2.0 * x.0 * x.1);
        let y2 = (y.0 * y.0 - y.1 * y.1, 2.0 * y.0 * y.1);
        assert!(
            (x2.0 + y2.0 - 2.0).abs() < 1e-9 && (x2.1 + y2.1).abs() < 1e-9,
            "{s:?}"
        );
    }
}

// ---------------------------------------------------------------- s2b: review must-fix items

/// One output per unknown, shown.
fn shown(name: &str, items: &[&str], n: usize) -> Vec<String> {
    outs(name, items, n)
}

#[test]
fn fix_f24_random_has_no_wall_clock() {
    // wasm32-unknown-unknown has no clock: the crate must not read std::time
    let src = include_str!("../src/solve_sys.rs");
    assert!(
        !src.contains("SystemTime"),
        "solve_sys.rs reads the wall clock"
    );
    // deterministic seed: the same call gives the same root
    let a = one("vpasolve", &["x - tan(x)", "x", "'Random'", "true"]);
    let b = one("vpasolve", &["x - tan(x)", "x", "'Random'", "true"]);
    assert_eq!(a, b);
    assert!(!a.starts_with("error"), "{a}");
}

#[test]
fn fix_f18_empty_three_dim_init_is_an_error() {
    let mut ctx = Context::default();
    let mut args = args_of(&mut ctx, &["[x + y == 1, x - y == 0]", "[x, y]"]);
    args.push(Arg::Double {
        dims: vec![2, 2, 0],
        re: Vec::new(),
        im: None,
    });
    let e = funcs::call("vpasolve", &args, 2, &mut ctx).expect("known builtin");
    let e = e.expect_err("empty 2x2x0 start must be rejected");
    assert!(e.to_string().contains("Initial guesses"), "{e}");
    // a 2x2x1 array is the 2x2 range matrix
    let mut args = args_of(&mut ctx, &["[x + y == 1, x - y == 0]", "[x, y]"]);
    args.push(Arg::Double {
        dims: vec![2, 2, 1],
        re: vec![0.0, 0.0, 1.0, 1.0],
        im: None,
    });
    let v = funcs::call("vpasolve", &args, 2, &mut ctx)
        .expect("known builtin")
        .unwrap();
    assert_eq!(v.iter().map(show).collect::<Vec<_>>(), ["0.5", "0.5"]);
}

#[test]
fn fix_f27_exponent_overflow_is_not_wrapped() {
    // x = y^65536, y = z^65536: interreduction reaches z^(2^32) (u32 overflow). Wrapping gave a
    // corrupt basis (a factor error on a degree-131073 polynomial). The exact answer
    // x = z^4294967296 exceeds the exponent limit: the Groebner path stops at its size limit
    // and the substitution path finds no explicit solution.
    let sys = "[x == y^65536, y == z^65536]";
    let mut ctx = Context::default();
    let o: Vec<String> = call_in(&mut ctx, "solve", &[sys, "[x, y, z]"], 3)
        .map(|v| v.iter().map(show).collect())
        .unwrap_or_else(|e| vec![format!("error: {e}")]);
    assert_eq!(o[0], "Empty sym: 0-by-1", "{sys}: {o:?}");
    assert_eq!(
        ctx.warnings,
        ["Unable to find explicit solution. For options, see help."],
        "{sys}"
    );
    // small exponents still go through the Groebner path: x = z^9, y = z^3
    assert_eq!(
        shown("solve", &["[x == y^3, y == z^3]", "[x, y, z]"], 3),
        ["z^9", "z^3", "z"]
    );
}

#[test]
fn fix_f5_large_polynomial_system_checks_basis_size_first() {
    // 401 polynomial equations: over the basis limit before any pair is built; the
    // substitution path still solves it (x^2 = 1, y = 2)
    let mut eqs: Vec<String> = (0..400)
        .map(|k| format!("{}*x^2 == {}", k + 1, k + 1))
        .collect();
    eqs.push("y*x^2 == 2".to_string());
    let sys = format!("[{}]", eqs.join(", "));
    let t = std::time::Instant::now();
    let r = rows_of("solve", &[&sys, "[x, y]"], 2);
    assert_eq!(r.len(), 2, "{r:?}");
    assert!(has_row(&r, &[(-1.0, 0.0), (2.0, 0.0)]));
    assert!(has_row(&r, &[(1.0, 0.0), (2.0, 0.0)]));
    assert!(t.elapsed().as_secs() < 30);
}

#[test]
fn fix_f21_independent_families_get_distinct_parameters() {
    // sin(x) = 0, sin(y) = 0: x = pi*k, y = pi*k1 (two independent integers)
    let v = call(
        "solve",
        &[
            "[sin(x) == 0, sin(y) == 0]",
            "[x, y]",
            "'ReturnConditions'",
            "true",
        ],
        1,
    )
    .unwrap();
    let x = show(field(&v[0], "x"));
    let y = show(field(&v[0], "y"));
    let p = show(field(&v[0], "parameters"));
    let c = show(field(&v[0], "conditions"));
    assert_eq!(x, "pi*k", "{x} {y} {p} {c}");
    assert_eq!(y, "pi*k1", "{x} {y} {p} {c}");
    assert_eq!(p, "[k, k1]");
    assert!(
        c.contains("in(k, 'integer')") && c.contains("in(k1, 'integer')"),
        "{c}"
    );
    // a user symbol named k is not reused as a parameter
    let v = call(
        "solve",
        &[
            "[sin(x) == 0, y == k]",
            "[x, y]",
            "'ReturnConditions'",
            "true",
        ],
        1,
    )
    .unwrap();
    let x = show(field(&v[0], "x"));
    assert_eq!(show(field(&v[0], "y")), "k");
    assert!(x.starts_with("pi*k") && x != "pi*k", "{x}");
}

#[test]
fn fix_f12_cancelled_denominator_is_a_pole() {
    // (x^2 - 2*x + 1)/(x - 1) = 0 has no solution (x = 1 is a pole); sp.solve -> []
    assert_eq!(
        shown(
            "solve",
            &["[(x^2 - 2*x + 1)/(x - 1) == 0, y == 1]", "[x, y]"],
            2
        ),
        ["Empty sym: 0-by-1", "Empty sym: 0-by-1"]
    );
}

fn with_assumption(cond: &str) -> Context {
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &[cond], 0).unwrap();
    ctx
}

#[test]
fn fix_f29_linear_systems_honor_assumptions() {
    let mut ctx = with_assumption("x > 0");
    let v = call_in(&mut ctx, "solve", &["[x == -1, y == 0]", "[x, y]"], 2).unwrap();
    assert_eq!(
        v.iter().map(show).collect::<Vec<_>>(),
        ["Empty sym: 0-by-1", "Empty sym: 0-by-1"]
    );
    let v = call_in(
        &mut ctx,
        "solve",
        &["[x == -1, y == 0]", "[x, y]", "'IgnoreProperties'", "true"],
        2,
    )
    .unwrap();
    assert_eq!(v.iter().map(show).collect::<Vec<_>>(), ["-1", "0"]);
    let v = call_in(&mut ctx, "solve", &["[x == 2, y == 0]", "[x, y]"], 2).unwrap();
    assert_eq!(v.iter().map(show).collect::<Vec<_>>(), ["2", "0"]);
}

#[test]
fn fix_f10_vpasolve_ignores_assumptions() {
    // doc: vpasolve ignores assumptions; x^2 = 4, y = 1 has x = -2 and x = 2
    let mut ctx = with_assumption("x > 0");
    let v = call_in(&mut ctx, "vpasolve", &["[x^2 == 4, y == 1]", "[x, y]"], 2).unwrap();
    let mut xs: Vec<f64> = nums(&v[0]).iter().map(|z| z.0).collect();
    xs.sort_by(f64::total_cmp);
    assert_eq!(xs, [-2.0, 2.0]);
}

#[test]
fn fix_f14_random_keeps_polynomial_roots_and_starts() {
    // doc: polynomial equations give all solutions, also with 'Random'
    assert_eq!(
        one("vpasolve", &["x^2 - 2 == 0", "x", "'Random'", "true"]),
        "[-1.4142135623730950488016887242097]; [ 1.4142135623730950488016887242097]"
    );
    let r = rows_of(
        "vpasolve",
        &["[x^2 + y^2 == 4, x*y == 1]", "[x, y]", "'Random'", "true"],
        2,
    );
    assert_eq!(r.len(), 4, "{r:?}");
    // doc: 'Random' has no effect when every unknown has a start point;
    // sp.nsolve(x - tan(x), 4.5, prec=30) = 4.49340945790906417530788092728
    assert_eq!(
        one("vpasolve", &["x - tan(x)", "x", "#4.5", "'Random'", "true"]),
        "4.4934094579090641753078809272803"
    );
}

#[test]
fn fix_f16_irrational_polynomial_system_all_roots() {
    // [x^2 == pi, y == 1]: x = -sqrt(pi), sqrt(pi) (mpmath.sqrt(mpmath.pi) at 32 digits)
    let r = rows_of("vpasolve", &["[x^2 == pi, y == 1]", "[x, y]"], 2);
    assert_eq!(r.len(), 2, "{r:?}");
    let s = std::f64::consts::PI.sqrt();
    assert!(has_row(&r, &[(-s, 0.0), (1.0, 0.0)]), "{r:?}");
    assert!(has_row(&r, &[(s, 0.0), (1.0, 0.0)]), "{r:?}");
}

#[test]
fn fix_f32_tiny_exact_solution_is_kept() {
    // y/x = 0, 10^13*x = 1: x = 1/10^13, y = 0 (sp.solve -> {x: 1/10000000000000, y: 0})
    assert_eq!(
        shown("solve", &["[y/x == 0, 10^13*x == 1]", "[x, y]"], 2),
        ["1/10000000000000", "0"]
    );
}

#[test]
fn f1_m5_groebner_mixed_dim_component() {
    // SymPy solve([x*y, x**2 - x], [x, y]) = [(0, y), (1, 0)]
    let out = shown("solve", &["[x*y == 0, x^2 - x == 0]", "[x, y]"], 2);
    assert!(
        (out[0] == "[0]; [1]" && out[1] == "[y]; [0]")
            || (out[0] == "[1]; [0]" && out[1] == "[0]; [y]"),
        "got {out:?}"
    );
}

#[test]
fn f1_m6_vpasolve_cancelled_pole_empty() {
    // SymPy solve((x**2 - 2*x + 1)/(x - 1), x) = []
    assert_eq!(
        one("vpasolve", &["(x^2 - 2*x + 1)/(x - 1) == 0", "x"]),
        "Empty sym: 0-by-1"
    );
    assert_eq!(
        one("vpasolve", &["(x^2 - 1)/(x - 1) == 2", "x"]),
        "Empty sym: 0-by-1"
    );
}

#[test]
fn f1_m14_vpasolve_high_precision_200_digits() {
    // mpmath.findroot(cos(z) - z, 0.7390851332) at 200 digits:
    let mut ctx = Context {
        digits: 200,
        ..Default::default()
    };
    let out = call_in(
        &mut ctx,
        "vpasolve",
        &["cos(x) == x", "x", "#0.7390851332"],
        1,
    )
    .unwrap();
    let s = show(&out[0]);
    let want = "0.73908513321516064165531208767387340401341175890075746496568063577328465488354759459937610693176653184980124664398716302771490369130842031578044057462077868852490389153928943884509523480133563127677223";
    assert_eq!(s, want);
}

#[test]
fn f1_s19_vpasolve_random_advances_seed() {
    let mut ctx = Context::default();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..8 {
        let out = call_in(
            &mut ctx,
            "vpasolve",
            &["sin(x) == 0", "x", "'Random'", "true"],
            1,
        )
        .unwrap();
        seen.insert(show(&out[0]));
    }
    assert!(
        seen.len() > 1,
        "expected varying random roots, got {seen:?}"
    );
}
