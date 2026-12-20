//! c2 arrays, builtin registry, sym/double conversion. Expected values: MATLAB `sym` doc page
//! examples (sym(1/3) = 1/3, sym(pi) = pi, sym(sqrt(2)) = 2^(1/2), sym(0.1,'e') = eps/40 + 1/10,
//! sym(1/3,'e') = 1/3 - eps/12, sym(pi,'e') = pi - (198*eps)/359), Python `fractions.Fraction(x)`
//! for the exact binary values, and plain matrix arithmetic.

use std::sync::Arc;

use matsym::array::{self, BinOp, SymArray};
use matsym::convert::{Flag, exact_rational, from_f64, to_complex};
use matsym::funcs::{self, Arg};
use matsym::*;

fn lim() -> Limits {
    Limits::default()
}
fn x() -> Expr {
    Expr::sym("x")
}
fn y() -> Expr {
    Expr::sym("y")
}
fn r(v: f64) -> String {
    to_matlab(&from_f64(v, Flag::R, &lim()).unwrap())
}
fn fl(v: f64, f: Flag) -> String {
    to_matlab(&from_f64(v, f, &lim()).unwrap())
}
fn rows(a: &SymArray) -> String {
    array_rows(a).join("; ")
}
fn sa(text: &str) -> SymArray {
    eval_str(text, &mut Context::default()).unwrap()
}
fn ints(v: &[i64], dims: &[usize]) -> SymArray {
    SymArray::from_vec(v.iter().map(|&k| Expr::int(k)).collect(), dims).unwrap()
}
fn dbl(dims: &[usize], re: &[f64]) -> Arg {
    Arg::Double {
        dims: dims.to_vec(),
        re: re.to_vec(),
        im: None,
    }
}
fn call(name: &str, args: &[Arg], nargout: usize) -> Result<Vec<Arg>, SymError> {
    funcs::call(name, args, nargout, &mut Context::default()).expect("known name")
}
fn sym_out(v: Result<Vec<Arg>, SymError>) -> String {
    match v.unwrap().remove(0) {
        Arg::Sym(s) => rows(&s),
        o => panic!("not sym: {o:?}"),
    }
}

// ---------- constructors and indexing

#[test]
fn scalar_and_zeros() {
    let s = SymArray::scalar(x());
    assert_eq!(s.dims, vec![1, 1]);
    assert!(s.is_scalar());
    let z = SymArray::zeros(&[2, 3]).unwrap();
    assert_eq!(z.dims, vec![2, 3]);
    assert_eq!(rows(&z), "[0, 0, 0]; [0, 0, 0]");
}

#[test]
fn from_vec_checks_count_and_drops_trailing_ones() {
    assert!(SymArray::from_vec(vec![x()], &[2, 1]).is_err());
    let a = SymArray::from_vec(vec![x(), y()], &[1, 2, 1, 1]).unwrap();
    assert_eq!(a.dims, vec![1, 2]);
    let b = SymArray::from_vec(vec![x()], &[1]).unwrap();
    assert_eq!(b.dims, vec![1, 1]);
}

#[test]
fn zeros_rejects_huge() {
    assert!(SymArray::zeros(&[usize::MAX, 2]).is_err());
}

#[test]
fn get_is_column_major() {
    let a = ints(&[1, 2, 3, 4, 5, 6], &[2, 3]);
    assert_eq!(a.get(&[1, 0]), Some(&Expr::int(2)));
    assert_eq!(a.get(&[0, 2]), Some(&Expr::int(5)));
    assert_eq!(a.get(&[2, 0]), None);
    assert_eq!(a.linear_index(&[1, 2]), Some(5));
    assert_eq!(a.get_linear(3), Some(&Expr::int(4)));
}

#[test]
fn reshape_shares_storage() {
    let a = ints(&[1, 2, 3, 4], &[1, 4]);
    let b = array::reshape(&a, &[2, 2]).unwrap();
    assert!(Arc::ptr_eq(&a.data, &b.data));
    assert_eq!(rows(&b), "[1, 3]; [2, 4]");
}

// ---------- transpose

#[test]
fn transpose_matrix() {
    let a = ints(&[1, 2, 3, 4, 5, 6], &[2, 3]);
    let t = array::transpose(&a).unwrap();
    assert_eq!(t.dims, vec![3, 2]);
    assert_eq!(rows(&t), "[1, 2]; [3, 4]; [5, 6]");
}

#[test]
fn transpose_nd_is_error() {
    let a = SymArray::zeros(&[2, 2, 2]).unwrap();
    assert_eq!(
        array::transpose(&a).unwrap_err().to_string(),
        "Transpose on ND array is not defined."
    );
}

#[test]
fn ctranspose_conjugates() {
    assert_eq!(
        rows(&sa("[x, 2 + 3i; 1i, pi]'")),
        "[conj(x), -1i]; [ 2 - 3i,  pi]"
    );
    assert_eq!(rows(&sa("(x*y)'")), "conj(x)*conj(y)");
    assert_eq!(rows(&sa("(x + 1i)'")), "conj(x) - 1i");
}

// ---------- concatenation

#[test]
fn horzcat_vertcat_shapes() {
    assert_eq!(rows(&sa("[[x; y], [1; 2]]")), "[x, 1]; [y, 2]");
    assert_eq!(
        rows(&sa("[[x, y]; [1, 2]; [3, 4]]")),
        "[x, y]; [1, 2]; [3, 4]"
    );
    assert_eq!(sa("[[], x, []]").dims, vec![1, 1]);
}

#[test]
fn concat_dimension_errors() {
    let m = "Dimensions of arrays being concatenated are not consistent.";
    let mut ctx = Context::default();
    assert_eq!(
        eval_str("[[x; y], 1]", &mut ctx).unwrap_err().to_string(),
        m
    );
    assert_eq!(
        eval_str("[x, y; 1, 2, 3]", &mut ctx)
            .unwrap_err()
            .to_string(),
        m
    );
}

#[test]
fn cat_third_dim() {
    let a = array::cat(2, &[ints(&[1, 2], &[1, 2]), ints(&[3, 4], &[1, 2])]).unwrap();
    assert_eq!(a.dims, vec![1, 2, 2]);
    assert_eq!(
        array_rows(&a),
        vec!["(:,:,1) =", "", "[1, 2]", "", "(:,:,2) =", "", "[3, 4]"]
    );
}

// ---------- elementwise and implicit expansion

#[test]
fn implicit_expansion_row_by_column() {
    let a = sa("[x; y] .* [1, 2, 3]");
    assert_eq!(a.dims, vec![2, 3]);
    assert_eq!(rows(&a), "[x, 2*x, 3*x]; [y, 2*y, 3*y]");
}

#[test]
fn elementwise_incompatible_sizes() {
    let a = ints(&[1, 2], &[1, 2]);
    let b = ints(&[1, 2, 3], &[1, 3]);
    let e = array::elementwise(BinOp::Plus, &a, &b, &lim(), None).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Arrays have incompatible sizes for this operation."
    );
}

#[test]
fn elementwise_all_ops() {
    let a = sa("[x, 4]");
    let b = sa("[2, y]");
    let f = |op| rows(&array::elementwise(op, &a, &b, &lim(), None).unwrap());
    assert_eq!(f(BinOp::Plus), "[x + 2, y + 4]");
    assert_eq!(f(BinOp::Minus), "[x - 2, 4 - y]");
    assert_eq!(f(BinOp::Times), "[2*x, 4*y]");
    assert_eq!(f(BinOp::RDivide), "[x/2, 4/y]");
    assert_eq!(f(BinOp::LDivide), "[2/x, y/4]");
    assert_eq!(f(BinOp::Power), "[x^2, 4^y]");
}

#[test]
fn division_by_zero_elements() {
    assert_eq!(rows(&sa("[1, -1, 0] ./ 0")), "[Inf, -Inf, NaN]");
}

#[test]
fn uminus_array() {
    assert_eq!(
        rows(&array::uminus(&sa("[x, -2]"), &lim()).unwrap()),
        "[-x, 2]"
    );
}

#[test]
fn empty_array_ops() {
    let e = sa("[] + 1");
    assert_eq!(e.dims, vec![0, 0]);
    assert_eq!(array_rows(&e), vec!["Empty sym: 0-by-0"]);
    let e = SymArray::empty(0, 1);
    assert_eq!(array_rows(&e), vec!["Empty sym: 0-by-1"]);
}

// ---------- mtimes / mpower

#[test]
fn mtimes_two_by_two() {
    let a = ints(&[1, 3, 2, 4], &[2, 2]);
    let b = ints(&[5, 7, 6, 8], &[2, 2]);
    // [1 2; 3 4] * [5 6; 7 8] = [19 22; 43 50]
    assert_eq!(
        rows(&array::mtimes(&a, &b, &lim(), None).unwrap()),
        "[19, 22]; [43, 50]"
    );
}

#[test]
fn mtimes_inner_dimension_error() {
    let a = ints(&[1, 2, 3], &[1, 3]);
    let e = array::mtimes(&a, &a, &lim(), None).unwrap_err();
    assert!(
        e.to_string()
            .starts_with("Incorrect dimensions for matrix multiplication.")
    );
}

#[test]
fn mtimes_row_by_column_is_dot() {
    assert_eq!(rows(&sa("[a, b, c]*[1; 2; 3]")), "a + 2*b + 3*c");
}

#[test]
fn mpower_repeated_squaring() {
    // [1 1; 1 0]^10 = [F11 F10; F10 F9] = [89 55; 55 34]
    let a = ints(&[1, 1, 1, 0], &[2, 2]);
    let p = SymArray::scalar(Expr::int(10));
    assert_eq!(
        rows(&array::mpower(&a, &p, &lim(), None).unwrap()),
        "[89, 55]; [55, 34]"
    );
    let p0 = SymArray::scalar(Expr::int(0));
    assert_eq!(
        rows(&array::mpower(&a, &p0, &lim(), None).unwrap()),
        "[1, 0]; [0, 1]"
    );
}

#[test]
fn mpower_symbolic_square() {
    assert_eq!(rows(&sa("[x, 1; 0, x]^3")), "[x^3, 3*x^2]; [  0,   x^3]");
}

#[test]
fn mpower_errors() {
    let mut ctx = Context::default();
    let m = |s: &str, ctx: &mut Context| eval_str(s, ctx).unwrap_err().to_string();
    assert_eq!(
        m("[x, 1; 0, x]^(1/2)", &mut ctx),
        "Matrix powers with a non-integer exponent are not supported yet."
    );
    assert_eq!(
        m("[x, 1; 0, x]^y", &mut ctx),
        "Matrix powers with a non-integer exponent are not supported yet."
    );
    assert_eq!(
        m("[x, 1; 0, x]^-2", &mut ctx),
        "Negative matrix powers (matrix inverse) are not supported yet."
    );
    assert_eq!(
        m("2^[1, 2; 3, 4]", &mut ctx),
        "Matrix powers with a matrix exponent are not supported yet."
    );
}

#[test]
fn mpower_exponent_limit() {
    let a = ints(&[1, 1, 1, 0], &[2, 2]);
    let p = SymArray::scalar(Expr::int(10_000_000));
    assert!(matches!(
        array::mpower(&a, &p, &lim(), None),
        Err(SymError::ExponentTooLarge { .. })
    ));
}

#[test]
fn cancel_in_mtimes() {
    let flag = std::sync::atomic::AtomicBool::new(true);
    let a = ints(&[1, 2, 3, 4], &[2, 2]);
    assert_eq!(
        array::mtimes(&a, &a, &lim(), Some(&flag)),
        Err(SymError::Cancelled)
    );
}

// ---------- printing

#[test]
fn print_alignment_right() {
    assert_eq!(rows(&sa("[1, 22; 333, 4]")), "[  1, 22]; [333,  4]");
}

#[test]
fn print_row_vector_no_padding() {
    assert_eq!(array_rows(&sa("[x^2, 1, y]")), vec!["[x^2, 1, y]"]);
}

// ---------- convert: sym(double, flag)

#[test]
fn sym_r_doc_examples() {
    assert_eq!(r(0.1), "1/10");
    assert_eq!(r(1.0 / 3.0), "1/3");
    assert_eq!(r(std::f64::consts::PI), "pi");
    assert_eq!(r(2f64.sqrt()), "2^(1/2)");
    assert_eq!(r(2f64.powi(60)), "1152921504606846976");
    assert_eq!(r(1e-20), "1/100000000000000000000");
}

#[test]
fn sym_r_more_shapes() {
    assert_eq!(r(-0.75), "-3/4");
    assert_eq!(r(0.0), "0");
    assert_eq!(r(-0.0), "0");
    assert_eq!(r(std::f64::consts::PI / 2.0), "pi/2");
    assert_eq!(r(3.0 * std::f64::consts::PI / 4.0), "(3*pi)/4");
    assert_eq!(r(-std::f64::consts::PI), "-pi");
    assert_eq!(r(3f64.sqrt() / 2.0), "3^(1/2)/2");
    assert_eq!(r(8f64.sqrt()), "2*2^(1/2)");
    assert_eq!(r(1e23), "100000000000000000000000");
    assert_eq!(r(f64::INFINITY), "Inf");
    assert_eq!(r(f64::NEG_INFINITY), "-Inf");
    assert_eq!(r(f64::NAN), "NaN");
}

#[test]
fn sym_r_falls_back_to_exact_binary() {
    // Fraction(0.1 + 0.2) = 1351079888211149/4503599627370496
    assert_eq!(r(0.1 + 0.2), "1351079888211149/4503599627370496");
}

#[test]
fn sym_f_exact_binary() {
    // Fraction(0.1) = 3602879701896397/36028797018963968
    assert_eq!(fl(0.1, Flag::F), "3602879701896397/36028797018963968");
    assert_eq!(fl(0.5, Flag::F), "1/2");
    assert_eq!(fl(5e-324, Flag::F), format!("1/{}", dashu_pow2(1074)));
    assert_eq!(fl(-3.0, Flag::F), "-3");
}

fn dashu_pow2(k: usize) -> String {
    (dashu_int::UBig::ONE << k).to_string()
}

#[test]
fn sym_d_placeholder_is_exact() {
    // c7: 'd' is now a vpa float (was the exact 'f' value until c7).
    assert_eq!(fl(0.1, Flag::D), "0.10000000000000000555111512312578");
}

#[test]
fn sym_e_doc_examples() {
    assert_eq!(fl(0.1, Flag::E), "eps/40 + 1/10");
    assert_eq!(fl(1.0 / 3.0, Flag::E), "1/3 - eps/12");
    assert_eq!(fl(std::f64::consts::PI, Flag::E), "pi - (198*eps)/359");
    assert_eq!(fl(0.5, Flag::E), "1/2");
}

#[test]
fn exact_rational_values() {
    assert_eq!(exact_rational(f64::NAN), None);
    assert_eq!(exact_rational(0.25).unwrap().to_string(), "1/4");
    assert_eq!(exact_rational(-1024.0).unwrap().to_string(), "-1024");
}

#[test]
fn sym_builtin_flags_and_text() {
    assert_eq!(sym_out(call("sym", &[dbl(&[1, 1], &[0.1])], 1)), "1/10");
    assert_eq!(
        sym_out(call(
            "sym",
            &[dbl(&[1, 1], &[0.1]), Arg::Text("f".into())],
            1
        )),
        "3602879701896397/36028797018963968"
    );
    assert_eq!(
        sym_out(call("sym", &[Arg::Text("x + 1".into())], 1)),
        "x + 1"
    );
    assert_eq!(
        sym_out(call("sym", &[dbl(&[1, 2], &[0.5, 2.0])], 1)),
        "[1/2, 2]"
    );
    let c = Arg::Double {
        dims: vec![1, 1],
        re: vec![1.0],
        im: Some(vec![0.5]),
    };
    assert_eq!(sym_out(call("sym", &[c], 1)), "1 + 1i/2");
    let e = call("sym", &[dbl(&[1, 1], &[1.0]), Arg::Text("real".into())], 1).unwrap_err();
    assert!(e.to_string().contains("not supported yet"));
}

// ---------- double

fn dbl_of(text: &str) -> (Vec<f64>, Option<Vec<f64>>) {
    let s = sa(text);
    match call("double", &[Arg::Sym(s)], 1).unwrap().remove(0) {
        Arg::Double { re, im, .. } => (re, im),
        o => panic!("{o:?}"),
    }
}

#[test]
fn double_round_trips() {
    for v in [
        0.1,
        1.0 / 3.0,
        std::f64::consts::PI,
        2f64.sqrt(),
        1e-20,
        2f64.powi(60),
        -0.75,
        0.1 + 0.2,
    ] {
        let e = from_f64(v, Flag::R, &lim()).unwrap();
        assert_eq!(to_complex(&e, &lim()).unwrap(), (v, 0.0), "value {v}");
    }
}

#[test]
fn double_constants_and_functions() {
    assert_eq!(dbl_of("exp(1)").0, vec![std::f64::consts::E]);
    assert_eq!(
        dbl_of("[pi, -Inf]").0,
        vec![std::f64::consts::PI, f64::NEG_INFINITY]
    );
    assert!(dbl_of("NaN").0[0].is_nan());
    assert_eq!(dbl_of("sin(1)").0, vec![1f64.sin()]);
    assert_eq!(dbl_of("2^(1/2)").0, vec![2f64.sqrt()]);
}

#[test]
fn double_complex() {
    let (re, im) = dbl_of("[3 + 2i, 1]");
    assert_eq!(re, vec![3.0, 1.0]);
    assert_eq!(im, Some(vec![2.0, 0.0]));
    let (re, im) = dbl_of("(-1)^(1/2)");
    assert!(re[0].abs() < 1e-15);
    assert_eq!(im.unwrap()[0], 1.0);
}

#[test]
fn double_symbolic_error() {
    let e = call("double", &[Arg::Sym(sa("[1, x]"))], 1).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Unable to convert expression containing symbolic variables into double array."
    );
    assert!(call("double", &[Arg::Sym(sa("f(1)"))], 1).is_err());
}

// ---------- registry

#[test]
fn unknown_name_is_none() {
    assert!(funcs::call("mupad", &[], 1, &mut Context::default()).is_none());
}

#[test]
fn size_outputs() {
    let a = Arg::Sym(SymArray::zeros(&[2, 3, 4]).unwrap());
    assert_eq!(
        call("size", std::slice::from_ref(&a), 1).unwrap(),
        vec![dbl(&[1, 3], &[2.0, 3.0, 4.0])]
    );
    assert_eq!(
        call("size", std::slice::from_ref(&a), 2).unwrap(),
        vec![Arg::scalar_f64(2.0), Arg::scalar_f64(12.0)]
    );
    assert_eq!(
        call("size", &[a.clone(), Arg::scalar_f64(5.0)], 1).unwrap(),
        vec![Arg::scalar_f64(1.0)]
    );
    assert_eq!(call("numel", &[a], 1).unwrap(), vec![Arg::scalar_f64(24.0)]);
}

#[test]
fn symvar_sorted_uppercase_first() {
    assert_eq!(
        sym_out(call("symvar", &[Arg::Sym(sa("b + A*a + f(c)"))], 1)),
        "[A, a, b, c]"
    );
}

#[test]
fn isequal_values() {
    let t = call(
        "isequal",
        &[
            Arg::Sym(sa("[x, 1]")),
            Arg::Sym(sa("[x, 1]")),
            dbl(&[1, 1], &[1.0]),
        ],
        1,
    );
    assert_eq!(t.unwrap(), vec![Arg::logical(false)]);
    let t = call(
        "isequal",
        &[Arg::Sym(sa("[1/2, 2]")), dbl(&[1, 2], &[0.5, 2.0])],
        1,
    );
    assert_eq!(t.unwrap(), vec![Arg::logical(true)]);
    assert!(call("isequal", &[Arg::Sym(sa("x"))], 1).is_err());
}

#[test]
fn reshape_builtin_forms() {
    let a = Arg::Sym(sa("[a, b, c, d, e, f]"));
    assert_eq!(
        sym_out(call(
            "reshape",
            &[a.clone(), Arg::scalar_f64(3.0), Arg::scalar_f64(2.0)],
            1
        )),
        "[a, d]; [b, e]; [c, f]"
    );
    assert_eq!(
        sym_out(call("reshape", &[a.clone(), dbl(&[1, 2], &[2.0, 3.0])], 1)),
        "[a, c, e]; [b, d, f]"
    );
    let e = call("reshape", &[a, dbl(&[1, 0], &[]), Arg::scalar_f64(4.0)], 1).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Product of known dimensions, 4, not divisible into total number of elements, 6."
    );
}

#[test]
fn mixed_double_and_sym_ops() {
    assert_eq!(
        sym_out(call(
            "plus",
            &[Arg::Sym(sa("x")), dbl(&[1, 2], &[0.5, 0.25])],
            1
        )),
        "[x + 1/2, x + 1/4]"
    );
    let l = Arg::Logical {
        dims: vec![1, 1],
        data: vec![true],
    };
    assert_eq!(sym_out(call("times", &[l, Arg::Sym(sa("x"))], 1)), "x");
    assert!(call("plus", &[Arg::Text("a".into()), Arg::Sym(sa("x"))], 1).is_err());
}

#[test]
fn argument_count_errors() {
    assert_eq!(
        call("plus", &[Arg::Sym(sa("x"))], 1)
            .unwrap_err()
            .to_string(),
        "Not enough input arguments."
    );
    assert_eq!(
        call("uminus", &[Arg::Sym(sa("x")), Arg::Sym(sa("y"))], 1)
            .unwrap_err()
            .to_string(),
        "Too many input arguments."
    );
}

#[test]
fn eval_str_value_keeps_double() {
    let v = eval_str_value("size([x, y])", &mut Context::default()).unwrap();
    assert_eq!(v, dbl(&[1, 2], &[1.0, 2.0]));
}

#[test]
fn empty_inner_dimension_product_is_zeros() {
    let a = SymArray::zeros(&[2, 0]).unwrap();
    let b = SymArray::zeros(&[0, 3]).unwrap();
    let p = array::mtimes(&a, &b, &lim(), None).unwrap();
    assert_eq!(rows(&p), "[0, 0, 0]; [0, 0, 0]");
    let e = array::mtimes(&b, &SymArray::zeros(&[3, 0]).unwrap(), &lim(), None).unwrap();
    assert_eq!(array_rows(&e), vec!["Empty sym: 0-by-0"]);
}

#[test]
fn sym_r_ten_powers() {
    assert_eq!(r(1e-5), "1/100000");
    assert_eq!(r(1e300), format!("1{}", "0".repeat(300)));
    assert_eq!(r(1e-300), format!("1/1{}", "0".repeat(300)));
}

// --- c2 review fixes (rev1 F1-F8)

#[test]
fn r_flag_exact_powers_before_pi() {
    // MATLAB `sym` doc: 'r' recognises 2^q and 10^q; exact integers stay integers.
    assert_eq!(r(2f64.powi(54)), "18014398509481984");
    assert_eq!(r(-(2f64.powi(60))), "-1152921504606846976");
    assert_eq!(r(1e16), "10000000000000000");
    assert_eq!(r(1e22), "10000000000000000000000");
    assert_eq!(r(std::f64::consts::PI / 2.0), "pi/2");
}

#[test]
fn power_and_transpose_share_one_level() {
    // ^ .^ ' .' left to right (src/syntax.rs): [a, b].^2.' is ([a, b].^2).'
    assert_eq!(rows(&sa("[a, b].^2.'")), "[a^2]; [b^2]");
    assert_eq!(rows(&sa("[a, b]'.^2")), "[conj(a)^2]; [conj(b)^2]");
    // signed exponent takes the rest of the power level: 2^-3^2 = 2^-(3^2)
    assert_eq!(rows(&sa("2^-3^2")), "1/512");
    assert_eq!(rows(&sa("2^-3")), "1/8");
}

#[test]
fn mpower_first_power_keeps_zeros() {
    let a = SymArray::from_vec(
        vec![Expr::inf(), Expr::int(0), Expr::int(0), Expr::int(1)],
        &[2, 2],
    )
    .unwrap();
    let p = SymArray::scalar(Expr::int(1));
    assert_eq!(
        rows(&array::mpower(&a, &p, &lim(), None).unwrap()),
        rows(&a)
    );
}

#[test]
fn double_asin_acos_outside_unit_interval() {
    // MATLAB asin doc: asin(1.5) = 1.5708 - 0.9624i; acos(-1.5) = pi - 0.9624i (acosh(1.5) = 0.96242365...)
    let t = 1.5f64.acosh();
    let h = std::f64::consts::FRAC_PI_2;
    let c = |f: Func, v: f64| {
        to_complex(
            &Expr::func(f, vec![from_f64(v, Flag::R, &lim()).unwrap()]),
            &lim(),
        )
        .unwrap()
    };
    assert_eq!(c(Func::Asin, 1.5), (h, -t));
    assert_eq!(c(Func::Asin, -1.5), (-h, t));
    assert_eq!(c(Func::Acos, 1.5), (0.0, t));
    assert_eq!(c(Func::Acos, -1.5), (std::f64::consts::PI, -t));
    assert_eq!(c(Func::Asin, 0.5), (0.5f64.asin(), 0.0));
}

#[test]
fn size_overflow_is_an_error_not_a_panic() {
    let mut ctx = Context::default();
    assert!(eval_str("reshape(1, 1e12, 1e12)", &mut ctx).is_err());
    let a = SymArray::from_vec(vec![], &[2_000_000_000, 0]).unwrap();
    let b = SymArray::from_vec(vec![], &[0, 2_000_000_000]).unwrap();
    assert!(array::mtimes(&a, &b, &lim(), None).is_err());
    assert!(eval_str("1.0e-9223372036854775807", &mut ctx).is_err());
    assert!(eval_str("1.5e-9223372036854775808", &mut ctx).is_err());
}
