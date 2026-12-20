//! Symbolic functions (piece g3): symfun creation and calls, argnames/formula, pretty, sympref,
//! cell2sym/sym2cell, sym-only names without sym arguments (amendment 1).
//! Expected values: MATLAB doc page text (symfun, pretty, sympref, cell2sym, sym2cell, digits,
//! poly2sym) or SymPy 1.14 for the substituted values (named in comments).
use matrust::Engine;

fn run(e: &mut Engine, src: &str) -> String {
    match e.execute(src) {
        Ok(x) => x.output.concat(),
        Err(err) => panic!("{src}: {err}"),
    }
}

fn ok(src: &str) {
    let mut e = Engine::default();
    run(&mut e, src);
}

fn output(src: &str) -> String {
    let mut e = Engine::default();
    run(&mut e, src)
}

fn fails(src: &str, part: &str) {
    let mut e = Engine::default();
    match e.execute(src) {
        Ok(_) => panic!("{src}: expected an error containing {part:?}"),
        Err(err) => assert!(err.contains(part), "{src}: {err}"),
    }
}

// ---- creation

#[test]
fn syms_declares_symfun_class() {
    ok(
        "syms f(x); assert(strcmp(class(f), 'symfun')); assert(isa(f, 'sym')); assert(isa(f, 'symfun'))",
    );
}

#[test]
fn syms_declares_argument_variable() {
    ok("syms f(x); assert(strcmp(class(x), 'sym')); assert(isequal(x, sym('x')))");
}

#[test]
fn syms_two_arguments() {
    ok("syms('g(x,y)'); assert(isequal(argnames(g), [sym('x'), sym('y')]))");
}

#[test]
fn syms_command_two_arguments() {
    ok("syms g(x,y); assert(isequal(argnames(g), [sym('x'), sym('y')]))");
    ok(
        "syms h(s, t); assert(isequal(argnames(h), [sym('s'), sym('t')])); assert(isa(h, 'symfun'))",
    );
}

#[test]
fn syms_command_comma_after_call_ends_command() {
    ok("syms f(x), y = 3; assert(isequal(y, 3)); assert(isa(f, 'symfun'))");
}

#[test]
fn syms_abstract_body() {
    ok("syms f(x); assert(strcmp(char(formula(f)), 'f(x)'))");
}

#[test]
fn syms_function_and_variable_together() {
    ok("syms a f(t); assert(strcmp(class(a), 'sym')); assert(strcmp(class(f), 'symfun'))");
}

#[test]
fn assign_creates_symfun() {
    ok("syms x; f(x) = x^2 + 1; assert(strcmp(class(f), 'symfun'))");
}

#[test]
fn assign_two_arguments() {
    ok("syms x y; f(x, y) = x + 2*y; assert(isequal(f(1, 2), sym(5)))");
}

#[test]
fn assign_replaces_symfun() {
    ok("syms x; f(x) = x^2; f(x) = x^3; assert(isequal(f(2), sym(8)))");
}

#[test]
fn assign_replaces_sym_variable() {
    ok("syms x; f = x; f(x) = 2*x; assert(strcmp(class(f), 'symfun'))");
}

#[test]
fn assign_into_double_stays_indexed() {
    ok("x = 2; f = [1 2 3]; f(x) = 7; assert(isequal(f, [1 7 3]))");
}

#[test]
fn plain_sym_index_still_works() {
    ok("syms x y; v = [x, y]; assert(isequal(v(2), y))");
}

// ---- calls

#[test]
fn call_with_scalar() {
    // x^2 + 1 at 2 = 5.
    ok(
        "syms x; f(x) = x^2 + 1; r = f(2); assert(isequal(r, sym(5))); assert(strcmp(class(r), 'sym'))",
    );
}

#[test]
fn call_with_rational() {
    // x^2 at 1/2 = 1/4 (exact).
    ok("syms x; f(x) = x^2; assert(isequal(f(sym(1)/2), sym(1)/4))");
}

#[test]
fn call_with_array() {
    // x^2 at [1 2 3] = [1 4 9].
    ok("syms x; f(x) = x^2; assert(isequal(f([1 2 3]), sym([1 4 9])))");
}

#[test]
fn call_with_sym_variable() {
    ok("syms x; f(x) = x^2; r = f(x); assert(strcmp(class(r), 'sym')); assert(isequal(r, x^2))");
}

#[test]
fn call_with_expression() {
    // (y + 1)^2 written as the substituted body.
    ok("syms x y; f(x) = x^2; assert(isequal(f(y + 1), (y + 1)^2))");
}

#[test]
fn call_abstract_function() {
    ok("syms f(x); assert(strcmp(char(f(2)), 'f(2)'))");
}

#[test]
fn call_wrong_argument_count() {
    fails(
        "syms x y; f(x, y) = x*y; f(1)",
        "expected 2 input arguments",
    );
}

#[test]
fn call_result_is_plain_sym() {
    ok("syms x; f(x) = x + 1; r = f(x); assert(~isa(r, 'symfun'))");
}

#[test]
fn copy_keeps_symfun() {
    ok(
        "syms x; f(x) = x + 1; g = f; assert(strcmp(class(g), 'symfun')); assert(isequal(g(1), sym(2)))",
    );
}

// ---- arithmetic

#[test]
fn symfun_plus_symfun() {
    ok(
        "syms x; f(x) = x^2; g(x) = 2*x; h = f + g; assert(strcmp(class(h), 'symfun')); assert(isequal(h(1), sym(3)))",
    );
}

#[test]
fn symfun_times_double() {
    ok(
        "syms x; f(x) = x^2; h = 3*f; assert(strcmp(class(h), 'symfun')); assert(isequal(h(2), sym(12)))",
    );
}

#[test]
fn symfun_minus_sym() {
    ok(
        "syms x y; f(x) = x^2; h = f - y; assert(strcmp(class(h), 'symfun')); assert(isequal(h(1), 1 - y))",
    );
}

#[test]
fn symfun_power() {
    ok("syms x; f(x) = x + 1; h = f^2; assert(isequal(h(1), sym(4)))");
}

#[test]
fn symfun_negation() {
    ok(
        "syms x; f(x) = x; h = -f; assert(strcmp(class(h), 'symfun')); assert(isequal(h(3), sym(-3)))",
    );
}

#[test]
fn symfun_mismatched_arguments() {
    fails(
        "syms x y; f(x) = x; g(y) = y; h = f + g;",
        "arguments must be the same",
    );
}

// ---- argnames / formula

#[test]
fn argnames_of_symfun() {
    ok("syms x; f(x) = x^2; assert(isequal(argnames(f), x))");
}

#[test]
fn formula_of_symfun() {
    ok(
        "syms x; f(x) = x^2 + 1; b = formula(f); assert(strcmp(class(b), 'sym')); assert(isequal(b, x^2 + 1))",
    );
}

#[test]
fn formula_of_sum_symfun() {
    ok("syms x; f(x) = sin(x); h = 2*f; assert(isequal(formula(h), 2*sin(x)))");
}

#[test]
fn argnames_of_plain_sym_fails() {
    fails("syms x; argnames(x^2)", "symbolic function");
}

#[test]
fn inline_argnames_still_works() {
    ok("c = argnames(inline('a*x + b')); assert(isequal(c, {'a'; 'b'; 'x'}))");
}

#[test]
fn inline_formula_still_works() {
    ok("s = formula(inline('sin(t)')); assert(strcmp(s, 'sin(t)'))");
}

// ---- display

#[test]
fn display_symfun_loose() {
    let out = output("syms x; f(x) = x^2");
    assert_eq!(out, "\nf(x) =\n\nx^2\n");
}

#[test]
fn display_symfun_two_arguments() {
    let out = output("syms x y; f(x, y) = x + y");
    assert_eq!(out, "\nf(x, y) =\n\nx + y\n");
}

#[test]
fn display_call_result_plain_name() {
    let out = output("syms x; f(x) = x^2; r = f(3)");
    assert_eq!(out, "\nr =\n\n9\n");
}

// ---- pretty

#[test]
fn pretty_doc_example_eig() {
    // pretty doc page, "Pretty-Print Symbolic Expressions".
    let out = output("B = [sym(3)/2 - sqrt(sym(5))/2; sqrt(sym(5))/2 + sym(3)/2]; pretty(B)");
    let want = "/ 3   sqrt(5) \\\n\
                | - - ------- |\n\
                | 2      2    |\n\
                |             |\n\
                | sqrt(5)   3 |\n\
                | ------- + - |\n\
                \\    2      2 /\n";
    assert_eq!(out, want);
}

#[test]
fn pretty_fraction() {
    let out = output("syms x; pretty(x/(x + 1))");
    assert_eq!(out, "  x\n-----\nx + 1\n");
}

#[test]
fn pretty_power_above() {
    let out = output("syms x; pretty(x^2)");
    assert_eq!(out, " 2\nx\n");
}

#[test]
fn pretty_plain_text() {
    let out = output("syms x y; pretty(x + y)");
    assert_eq!(out, "x + y\n");
}

#[test]
fn pretty_matrix_stable() {
    let out = output("pretty(sym([1 2; 3 4]))");
    assert_eq!(out, "/ 1, 2 \\\n|      |\n\\ 3, 4 /\n");
}

// ---- cell2sym / sym2cell

#[test]
fn cell2sym_shape() {
    ok(
        "syms x; s = cell2sym({x, 2; 3, x^2}); assert(isequal(size(s), [2 2])); assert(isequal(s(2, 1), sym(3)))",
    );
}

#[test]
fn sym2cell_shape() {
    ok(
        "syms x y; c = sym2cell([x, y; 1, 2]); assert(iscell(c)); assert(isequal(size(c), [2 2])); assert(isequal(c{1, 2}, y))",
    );
}

#[test]
fn cell_round_trip() {
    ok("syms a b; s = [a, b; a*b, 1]; assert(isequal(cell2sym(sym2cell(s)), s))");
}

// ---- sympref

#[test]
fn sympref_defaults() {
    ok(
        "assert(sympref('FloatingPointOutput') == false); assert(sympref('AbbreviateOutput') == true); assert(isequal(sympref('HeavisideAtOrigin'), sym(1)/2))",
    );
}

#[test]
fn sympref_set_returns_old() {
    ok(
        "old = sympref('HeavisideAtOrigin', 0); assert(isequal(old, sym(1)/2)); assert(isequal(sympref('HeavisideAtOrigin'), sym(0)))",
    );
}

#[test]
fn sympref_default_restores() {
    ok(
        "sympref('FloatingPointOutput', true); sympref('default'); assert(sympref('FloatingPointOutput') == false)",
    );
}

#[test]
fn sympref_one_default() {
    ok(
        "sympref('AbbreviateOutput', false); sympref('AbbreviateOutput', 'default'); assert(sympref('AbbreviateOutput') == true)",
    );
}

#[test]
fn sympref_listing_struct() {
    ok(
        "s = sympref(); assert(isstruct(s)); assert(isfield(s, 'FloatingPointOutput')); assert(isfield(s, 'HeavisideAtOrigin'))",
    );
}

#[test]
fn sympref_unknown_name() {
    fails("sympref('NoSuchPref')", "Invalid preference");
}

// ---- amendment 1: sym-only names without sym arguments

#[test]
fn digits_default_32() {
    ok("d = digits; assert(d == 32)");
}

#[test]
fn digits_set_vpa_restore() {
    ok(
        "old = digits(50); a = vpa(pi); assert(isa(a, 'sym')); assert(digits == 50); digits(old); d = digits; assert(d == 32)",
    );
}

#[test]
fn vpa_with_digits_argument() {
    ok("a = vpa(1/3, 50); assert(isa(a, 'sym'))");
}

#[test]
fn poly2sym_numeric_vector() {
    // poly2sym doc page: poly2sym([1 2 3]) = x^2 + 2*x + 3.
    ok("p = poly2sym([1 2 3]); syms x; assert(isequal(p, x^2 + 2*x + 3))");
}

#[test]
fn symtrue_without_arguments() {
    ok("t = symtrue; assert(isa(t, 'sym')); assert(isAlways(t))");
}

#[test]
fn user_variable_shadows_digits() {
    ok("digits = 7; assert(digits == 7)");
}

// ---- g3 review fix round (must-fix F6, F19, F2, F7, F10, F16)

#[test]
fn symfun_call_with_three_args_and_cs_list_args() {
    ok("syms x y z; f(x, y, z) = x + y + z; assert(isequal(f(1, 2, 3), sym(6)))");
    ok("syms x; g(x) = x^2; c = {2}; assert(isequal(g(c{1}), sym(4)))");
    ok("syms x; g(x) = x^2; s.a = 3; assert(isequal(g(s.a), sym(9)))");
    ok("syms x y; h(x, y) = x*y; c = {2, 5}; assert(isequal(h(c{:}), sym(10)))");
}

#[test]
fn cell2sym_doc_example_text_cells() {
    // cell2sym doc page: cell2sym({'x','y';1,2}) = [x, y; 1, 2].
    ok("syms x y; S = cell2sym({'x', 'y'; 1, 2}); assert(isequal(S, [x, y; 1, 2]))");
}

#[test]
fn pretty_keeps_or_parens_inside_and() {
    let out = output("syms x y z; pretty((x == 2 | y == 1) & z == 3)");
    assert_eq!(out.trim_end(), "(x == 2 | y == 1) & z == 3");
}

#[test]
fn pretty_vpa_prints_decimal() {
    let out = output("pretty(vpa(pi, 10))");
    assert_eq!(out.trim_end(), "3.141592654");
}

#[test]
fn pretty_huge_padded_matrix_is_an_error() {
    fails(
        "v = sym(zeros(2000, 1)); v(1) = sum(sym('a', [1 3000])); pretty(v)",
        "too large",
    );
}

#[test]
fn syms_symfun_with_size_is_explicit_error() {
    fails("syms f(x) [1 2]", "not supported");
}

#[test]
fn syms_bad_name_changes_nothing() {
    let mut e = Engine::default();
    run(&mut e, "x = 5;");
    assert!(e.execute("syms f(x) 1bad").is_err());
    run(&mut e, "assert(isequal(x, 5)); assert(~exist('f', 'var'))");
}
