//! c2 parser: precedence, exact literals, matrix whitespace rules, errors with message text, depth cap.
//! Expected shapes: MATLAB operator precedence (public "Operator Precedence" doc page) and the
//! c1 display rules (print.rs header).

use matsym::parse::{Ast, MAX_PARSE_DEPTH, parse};
use matsym::{Context, SymError, array_rows, eval_str};

fn ev(s: &str) -> String {
    let mut ctx = Context::default();
    match eval_str(s, &mut ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn err(s: &str) -> SymError {
    let mut ctx = Context::default();
    eval_str(s, &mut ctx).expect_err(s)
}

#[test]
fn precedence_table() {
    // (input, expected display); SymPy: same expression written with Python precedence.
    let table = [
        ("-x^2", "-x^2"),
        ("-2^2", "-4"),
        ("2^-1", "1/2"),
        ("2^-2^2", "1/16"),
        ("2^3^2", "64"),
        ("1 + 2*3", "7"),
        ("(1 + 2)*3", "9"),
        ("12/2/3", "2"),
        ("2\\8", "4"),
        ("1 - 2 - 3", "-4"),
        ("2*3^2", "18"),
        ("-x'", "-conj(x)"),
        ("x.'^2", "x^2"),
        ("~x == y", "~x == y"),
        ("x + 1 == 2", "x + 1 == 2"),
        ("a & b | c", "a & b | c"),
    ];
    for (i, e) in table {
        assert_eq!(ev(i), e, "input {i}");
    }
}

#[test]
fn unary_minus_binds_looser_than_power() {
    assert_eq!(ev("-x^2 + x^2"), "0");
    assert_eq!(ev("(-x)^2 - x^2"), "0");
}

#[test]
fn power_is_left_associative() {
    assert_eq!(ev("x^2^3"), "x^6");
}

#[test]
fn decimal_literals_are_exact() {
    assert_eq!(ev("0.1"), "1/10");
    assert_eq!(ev("0.25"), "1/4");
    assert_eq!(ev("1.0"), "1");
    assert_eq!(ev("123.456"), "15432/125");
    assert_eq!(ev("0.1 + 0.2"), "3/10");
}

#[test]
fn exponent_literals_are_exact() {
    assert_eq!(ev("1e-3"), "1/1000");
    assert_eq!(ev("1E3"), "1000");
    assert_eq!(ev("2.5e+2"), "250");
    assert_eq!(ev("1e30"), "1000000000000000000000000000000");
}

#[test]
fn imaginary_literals() {
    assert_eq!(ev("2i"), "2i");
    assert_eq!(ev("1.5j"), "3i/2");
    assert_eq!(ev("1i"), "1i");
    assert_eq!(ev("i"), "1i");
    assert_eq!(ev("j"), "1i");
    assert_eq!(ev("3 - 4i"), "3 - 4i");
}

#[test]
fn constants_by_name() {
    assert_eq!(ev("pi"), "pi");
    assert_eq!(ev("Inf"), "Inf");
    assert_eq!(ev("-inf"), "-Inf");
    assert_eq!(ev("NaN"), "NaN");
    assert_eq!(ev("e"), "e");
}

#[test]
fn names_and_calls() {
    assert_eq!(ev("x_1 + y2"), "x_1 + y2");
    assert_eq!(ev("f(x)"), "f(x)");
    assert_eq!(ev("g(x, y + 1)"), "g(x, y + 1)");
    assert_eq!(ev("f(f(x))"), "f(f(x))");
}

#[test]
fn undefined_function_maps_elementwise() {
    assert_eq!(ev("f([x, y])"), "[f(x), f(y)]");
}

#[test]
fn call_without_arguments_is_error() {
    assert_eq!(
        err("f()").to_string(),
        "Undefined function or variable 'f'."
    );
}

#[test]
fn relations_all_operators() {
    for (i, e) in [
        ("x == y", "x == y"),
        ("x ~= y", "x ~= y"),
        ("x != y", "x ~= y"),
        ("x < y", "x < y"),
        ("x <= y", "x <= y"),
        ("x > y", "x > y"),
        ("x >= y", "x >= y"),
    ] {
        assert_eq!(ev(i), e);
    }
}

#[test]
fn logic_operators() {
    assert_eq!(ev("x & y"), "x & y");
    assert_eq!(ev("x && y"), "x & y");
    assert_eq!(ev("x || y"), "x | y");
    assert_eq!(ev("~x"), "~x");
}

#[test]
fn transpose_postfix_chain() {
    assert_eq!(ev("x''"), "x");
    assert_eq!(ev("[x, y]'"), "[conj(x)]; [conj(y)]");
    assert_eq!(ev("[x, y].'.'"), "[x, y]");
}

#[test]
fn matrix_whitespace_rules() {
    assert_eq!(ev("[x -y]"), "[x, -y]");
    assert_eq!(ev("[x - y]"), "x - y");
    assert_eq!(ev("[x-y]"), "x - y");
    assert_eq!(ev("[x +y]"), "[x, y]");
    assert_eq!(ev("[f (x)]"), "[f, x]");
    assert_eq!(ev("[f(x) 1]"), "[f(x), 1]");
    assert_eq!(ev("[(x -y)]"), "x - y");
}

#[test]
fn matrix_rows_by_semicolon_and_newline() {
    assert_eq!(ev("[a b\n c d]"), "[a, b]; [c, d]");
    assert_eq!(ev("[a, b;\n c, d]"), "[a, b]; [c, d]");
    assert_eq!(ev("[a, b;]"), "[a, b]");
}

#[test]
fn continuation_dots() {
    assert_eq!(ev("x + ...\n y"), "x + y");
}

#[test]
fn parse_builds_flat_chain() {
    match parse("a + b - c").unwrap() {
        Ast::Chain(_, rest) => assert_eq!(rest.len(), 2),
        other => panic!("{other:?}"),
    }
}

#[test]
fn long_sum_does_not_overflow() {
    let text = vec!["x"; 20_000].join(" + ");
    assert_eq!(ev(&text), "20000*x");
}

#[test]
fn depth_cap_parentheses() {
    let deep = format!("{}x{}", "(".repeat(200), ")".repeat(200));
    assert_eq!(
        err(&deep),
        SymError::TooDeep {
            limit: MAX_PARSE_DEPTH
        }
    );
    let ok = format!("{}x{}", "(".repeat(100), ")".repeat(100));
    assert_eq!(ev(&ok), "x");
}

#[test]
fn depth_cap_unary_and_brackets() {
    let minus = format!("{}x", "-".repeat(1000));
    assert!(matches!(err(&minus), SymError::TooDeep { .. }));
    let br = format!("{}x{}", "[".repeat(300), "]".repeat(300));
    assert!(matches!(err(&br), SymError::TooDeep { .. }));
    let pw = format!("2^{}1", "-".repeat(500));
    assert!(matches!(err(&pw), SymError::TooDeep { .. }));
}

#[test]
fn error_messages() {
    for (i, m) in [
        ("(x + 1", "Invalid expression: unbalanced parentheses."),
        ("[x, y", "Invalid expression: unbalanced brackets."),
        ("x +", "Invalid expression: unexpected end of input."),
        ("", "Invalid expression: empty input."),
        ("x y", "Invalid expression: unexpected 'y'."),
        ("x)", "Invalid expression: unexpected ')'."),
        ("x $ y", "Invalid character '$' in expression."),
        (
            "'abc'",
            "Text literals are not supported in symbolic expressions.",
        ),
        (
            "1e100000",
            "Number literal is too large. The maximum exponent is 10000.",
        ),
        ("f(x; y)", "Invalid expression: expected ',' or ')'."),
    ] {
        assert_eq!(err(i).to_string(), m, "input {i:?}");
    }
}

#[test]
fn cancel_flag_stops_evaluation() {
    let mut ctx = Context::default();
    ctx.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(eval_str("x + 1", &mut ctx), Err(SymError::Cancelled));
}

#[test]
fn deep_nesting_fits_in_one_megabyte_stack() {
    // wasm has ~1 MB of stack: parse + evaluate near the depth cap on a 1 MB thread.
    let levels = 60; // two depth units per level: '(' and unary minus
    let text = format!("{}z{}", "(x + -y*(".repeat(levels), "))".repeat(levels));
    let out = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || ev(&text))
        .unwrap()
        .join()
        .unwrap();
    assert!(!out.starts_with("error"), "{out}");
    // Every grammar level per nesting step (4 depth units each): | & == + * unary - ^ unary - postfix '.
    let worst = format!(
        "{}z{}",
        "(a | b & c == d + e*-f^-(".repeat(31),
        ")')".repeat(31)
    );
    let out = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || ev(&worst))
        .unwrap()
        .join()
        .unwrap();
    assert!(!out.starts_with("error"), "{out}");
}
