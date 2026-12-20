//! Symbolic glue (piece g1): sym values in the interpreter. Expected values: SymPy 1.14
//! (expression named in each comment) or MATLAB doc page text for display shapes.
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

fn fails(src: &str, part: &str) {
    let mut e = Engine::default();
    match e.execute(src) {
        Ok(_) => panic!("{src}: expected an error containing {part:?}"),
        Err(err) => assert!(err.contains(part), "{src}: {err}"),
    }
}

#[test]
fn spec_example_matrix_index_transpose_class_double() {
    // SymPy: f = x**2 + 2*x*y; Matrix([[f, 1], [y, x]])[1, 0] = y; double(Rational(1, 3)).
    ok(
        "syms x y; f = x^2 + 2*x*y; g = [f, 1; y, x]; assert(isequal(g(2,1), y)); h = g'; assert(isequal(size(h), [2 2])); assert(strcmp(class(f), 'sym')); assert(double(sym(1/3)) == 1/3);",
    );
}

#[test]
fn class_and_isa() {
    ok(
        "x = sym('x'); assert(strcmp(class(x), 'sym')); assert(isa(x, 'sym')); assert(~isa(x, 'numeric')); assert(~isa(x, 'double'));",
    );
}

#[test]
fn size_numel_ndims_length_isempty() {
    ok(
        "syms a [2 3]; assert(isequal(size(a), [2 3])); assert(numel(a) == 6); assert(ndims(a) == 2); assert(length(a) == 3); assert(~isempty(a)); assert(isempty(sym([])));",
    );
}

#[test]
fn linear_and_subscript_indexing() {
    // sym('a',[2 3]) column-major: a(2) = a2_1, a(1,3) = a1_3.
    ok(
        "A = sym('a', [2 3]); assert(isequal(A(2), sym('a2_1'))); assert(isequal(A(1,3), sym('a1_3'))); assert(isequal(size(A(:)), [6 1])); assert(isequal(A(end), sym('a2_3')));",
    );
}

#[test]
fn logical_mask_indexing() {
    ok("syms x y z; v = [x y z]; w = v(logical([1 0 1])); assert(isequal(w, [x z]));");
}

#[test]
fn index_out_of_range_errors() {
    fails("syms x; v = [x 1]; v(5)", "");
}

#[test]
fn loop_growth_from_empty_sym() {
    // SymPy: [x**i for i in 1..3] = [x, x**2, x**3].
    ok(
        "syms x; t = sym([]); for i = 1:3, t(i) = x^i; end; assert(isequal(t, [x, x^2, x^3])); assert(isequal(size(t), [1 3]));",
    );
}

#[test]
fn loop_growth_from_zeros() {
    ok(
        "syms x; t = sym(zeros(1,3)); for i = 1:3, t(i) = x^i; end; assert(isequal(t, [x, x^2, x^3]));",
    );
}

#[test]
fn growth_past_end_pads_with_zero() {
    ok("syms x; t = x; t(3) = 2*x; assert(isequal(t, [x, 0, 2*x]));");
}

#[test]
fn double_assigned_into_sym_is_exact() {
    // SymPy: nsimplify(0.1, rational=True) style flag 'r': sym(0.1) = 1/10.
    ok(
        "syms x; t = [x x]; t(2) = 0.1; assert(isequal(t(2), sym(1)/10)); assert(strcmp(class(t), 'sym'));",
    );
}

#[test]
fn sym_assigned_into_double_converts() {
    // MATLAB: indexed assignment converts the right side to the class of a non-empty numeric
    // target (sym doc: preallocate with sym(zeros(n))); a free variable fails like double(x).
    fails("syms x; a = [1 2 3]; a(2) = x;", "Unable to convert");
    ok(
        "syms x; a = sym([1 2 3]); a(2) = x; assert(strcmp(class(a), 'sym')); assert(isequal(a, [1 x 3]));",
    );
    ok(
        "a = [1 2 3]; a(2) = sym(5); assert(strcmp(class(a), 'double')); assert(isequal(a, [1 5 3]));",
    );
}

#[test]
fn deletion() {
    ok("syms x y z; v = [x y z]; v(2) = []; assert(isequal(v, [x z]));");
}

#[test]
fn char_assignment_into_sym_errors() {
    fails("syms x; v = [x x]; v(1) = 'a';", "str2sym");
}

#[test]
fn concat_mixed_double_logical_int() {
    ok(
        "syms x y; m = [x 1; 2 y]; assert(isequal(size(m), [2 2])); assert(isequal(m(1,2), sym(1))); r = [x, true, int8(3)]; assert(isequal(r, [x, 1, 3]));",
    );
}

#[test]
fn concat_char_errors() {
    fails("syms x; [x 'a']", "str2sym");
}

#[test]
fn concat_dimension_mismatch_errors() {
    fails("syms x; [x x; x]", "");
}

#[test]
fn isequal_on_sym() {
    // SymPy: x + x == 2*x structurally after automatic simplification.
    ok(
        "syms x y; assert(isequal(x + x, 2*x)); assert(~isequal(x, y)); assert(isequal(sym(2), 2));",
    );
}

#[test]
fn arithmetic_with_doubles_promotes() {
    // SymPy: Rational(1, 3) + Rational(1, 6) = 1/2.
    ok("a = sym(1)/3 + 1/6; assert(isequal(a, sym(1)/2)); assert(strcmp(class(2*sym(3)), 'sym'));");
}

#[test]
fn unary_minus_and_power() {
    // SymPy: -(x**2) printed -x**2; (x*y)**2 = x**2*y**2.
    ok("syms x y; assert(strcmp(char(-x^2), '-x^2')); assert(isequal((x*y)^2, x^2*y^2));");
}

#[test]
fn transpose_and_ctranspose() {
    // SymPy: Matrix([[1, I]]).H = Matrix([[1], [-I]]).
    ok(
        "syms x; v = [x, sym(1i)]; t = v.'; assert(isequal(size(t), [2 1])); c = sym([1, 1i])'; assert(isequal(c, sym([1; -1i])));",
    );
}

#[test]
fn matrix_product() {
    // SymPy: Matrix([[x, 1], [0, y]]) * Matrix([[1], [1]]) = Matrix([[x + 1], [y]]).
    ok("syms x y; m = [x 1; 0 y] * [1; 1]; assert(isequal(m, [x + 1; y]));");
}

#[test]
fn relation_builds_equation() {
    ok("syms x; r = x == 1; assert(strcmp(class(r), 'sym')); assert(strcmp(char(r), 'x == 1'));");
}

#[test]
fn if_on_exact_numbers_decides() {
    ok(
        "a = sym(2); if a, ok = 1; else, ok = 0; end; assert(ok == 1); if sym(0), z = 1; else, z = 0; end; assert(z == 0);",
    );
}

#[test]
fn if_on_symbolic_condition_errors() {
    fails(
        "syms x; if x == 1, y = 2; end",
        "Unable to prove 'x == 1' literally. Use 'isAlways' to test the statement mathematically.",
    );
}

#[test]
fn sym_numbers_exact() {
    // SymPy: Rational(1, 3); pi; nsimplify(3).
    ok(
        "assert(strcmp(char(sym(1/3)), '1/3')); assert(strcmp(char(sym(pi)), 'pi')); assert(strcmp(char(sym(3)), '3'));",
    );
}

#[test]
fn sym_numeric_matrix() {
    ok(
        "A = sym([1 2; 3 4]); assert(strcmp(class(A), 'sym')); assert(isequal(double(A), [1 2; 3 4]));",
    );
}

#[test]
fn sym_named_matrix_shape() {
    // Doc page sym: sym('a', [2 3]) = [a1_1, a1_2, a1_3; a2_1, a2_2, a2_3].
    ok(
        "A = sym('a', [2 3]); assert(strcmp(char(A), '[a1_1, a1_2, a1_3; a2_1, a2_2, a2_3]')); v = sym('b', [1 3]); assert(strcmp(char(v), '[b1, b2, b3]'));",
    );
}

#[test]
fn sym_real_assumption() {
    ok("x = sym('x', 'real'); assert(strcmp(class(x), 'sym')); assert(strcmp(char(x), 'x'));");
}

#[test]
fn sym_expression_text_errors() {
    fails("sym('2*x + 1')", "use 'str2sym'");
}

#[test]
fn str2sym_parses_expression() {
    ok("f = str2sym('2*x + 1'); syms x; assert(isequal(f, 2*x + 1));");
}

#[test]
fn syms_command_and_function_forms() {
    ok("syms x y z; assert(strcmp(class(z), 'sym')); syms('w'); assert(strcmp(char(w), 'w'));");
}

#[test]
fn syms_with_assumption_and_vector() {
    // Doc page syms: syms a [1 3] creates a = [a1, a2, a3].
    ok(
        "syms p positive; syms n integer; syms a [1 3]; assert(strcmp(char(a), '[a1, a2, a3]')); assert(strcmp(class(p), 'sym'));",
    );
}

#[test]
fn syms_alone_lists_variables() {
    let mut e = Engine::default();
    run(&mut e, "syms y x;");
    let out = run(&mut e, "syms");
    assert!(out.contains("x  y"), "{out:?}");
}

#[test]
fn syms_symfun_declares_function() {
    ok("syms f(x); assert(strcmp(class(f), 'symfun'))");
}

#[test]
fn double_of_symbolic_variable_errors() {
    fails("syms x; double(x)", "");
}

#[test]
fn logical_of_exact_numbers() {
    ok("assert(isequal(logical(sym([0 2])), logical([0 1]))); assert(islogical(logical(sym(1))));");
}

#[test]
fn logical_of_variable_errors() {
    fails("syms x; logical(x)", "Unable to prove");
}

#[test]
fn char_and_string() {
    ok(
        "syms x y; f = x^2 + 2*x*y; assert(strcmp(char(f), 'x^2 + 2*x*y')); s = string(f); assert(isa(s, 'string')); assert(s == \"x^2 + 2*x*y\");",
    );
}

#[test]
fn corpus_shape_class_of_product() {
    ok("syms x; f = x^2 + x; g = f*2; assert(strcmp(class(g), 'sym'));");
}

#[test]
fn display_scalar_loose() {
    // MATLAB display of a sym scalar: name line, blank, expression, blank (format loose).
    let mut e = Engine::default();
    let out = run(&mut e, "syms x y; f = x^2 + 2*x*y");
    assert_eq!(out, "\nf =\n\nx^2 + 2*x*y\n");
}

#[test]
fn display_scalar_compact() {
    let mut e = Engine::default();
    let out = run(&mut e, "format compact; syms x; f = x/2");
    assert_eq!(out, "f =\nx/2");
}

#[test]
fn display_row_vector() {
    let mut e = Engine::default();
    let out = run(&mut e, "syms x y; v = [x, y, 1]");
    assert_eq!(out, "\nv =\n\n[x, y, 1]\n");
}

#[test]
fn display_matrix() {
    // Doc shape: one bracketed row per line, columns right-aligned to the widest entry.
    let mut e = Engine::default();
    let out = run(&mut e, "syms x y; m = [x^2, 1; y, x]");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[1], "m =");
    assert!(
        lines[3].starts_with('[') && lines[3].contains("x^2,"),
        "{out:?}"
    );
    assert!(
        lines[4].starts_with('[') && lines[4].ends_with(']'),
        "{out:?}"
    );
    assert_eq!(lines[3].len(), lines[4].len(), "{out:?}");
}

#[test]
fn disp_prints_expression() {
    let mut e = Engine::default();
    let out = run(&mut e, "syms x; disp(x + 1)");
    assert_eq!(out.trim(), "x + 1");
}

#[test]
fn whos_shows_sym_class() {
    let mut e = Engine::default();
    let out = run(&mut e, "syms x; whos");
    assert!(out.contains("sym"), "{out:?}");
}

#[test]
fn typed_and_single_left_operand_with_sym_right() {
    // SymPy: 2 + x, 2*x; MATLAB converts the integer/single operand to sym.
    ok(
        "syms x; a = int8(2) + x; assert(strcmp(class(a), 'sym')); assert(isequal(a, x + 2)); b = single(2) * x; assert(isequal(b, 2*x)); c = x + int8(2); assert(isequal(a, c));",
    );
}

#[test]
fn syms_with_output_returns_cell_of_names() {
    ok(
        "syms b a; S = syms; assert(iscell(S)); assert(isequal(size(S), [2 1])); assert(strcmp(S{1}, 'a')); assert(strcmp(S{2}, 'b'));",
    );
    let mut e = Engine::default();
    let shown = run(&mut e, "syms x; syms");
    assert!(shown.contains("Your symbolic variables are:"), "{shown}");
    assert!(!shown.contains("ans"), "{shown}");
}

#[test]
fn if_on_exact_number_relation() {
    // 2 == 2 and 1/3 < 1/2 are literally true; x == 2 cannot be proved.
    ok(
        "if sym(2) == 2, r = 1; else, r = 0; end; assert(r == 1); assert(logical(sym(1)/3 < sym(1)/2)); assert(~logical(sym(3) >= 4));",
    );
    fails("syms x; if x == 2, end", "Unable to prove");
}

#[test]
fn local_function_shadows_sym_call() {
    // A local function named like a crate function wins over the sym hook.
    let mut e = Engine::default();
    let shown = run(
        &mut e,
        "syms x; r = abs(x); disp(r)\nfunction y = abs(v)\n  y = 7;\nend\n",
    );
    assert!(shown.contains('7'), "{shown}");
}

// ---- c8 glue (fix round 1): assumptions store, logic, cells of sym.

#[test]
fn syms_assumption_kinds_reach_the_store() {
    // Doc syms/assume: syms x positive -> isAlways(x > 0); syms x clear removes it.
    ok(
        "syms x positive; assert(isAlways(x > 0)); assert(isequal(abs(x), x)); syms x clear; assert(~isAlways(x > 0, 'Unknown', 'false'));",
    );
    ok(
        "syms n integer; assert(isAlways(in(n, 'integer'))); syms q rational; assert(isAlways(in(q, 'rational')));",
    );
    ok(
        "syms r real; assert(isequal(conj(r), r)); y = sym('y', 'real'); assert(isequal(imag(y), sym(0)));",
    );
}

#[test]
fn children_of_array_is_a_cell() {
    // Doc children: an array input gives a cell array of operand rows.
    ok(
        "syms x y; c = children([x + y, x^2*y]); assert(iscell(c)); assert(isequal(c{1}, [x y])); assert(isequal(c{2}, [x^2 y]));",
    );
}

#[test]
fn logical_and_if_share_one_implementation() {
    // pi - 3 = 0.1415... (safe numeric margin); exact rationals compare exactly.
    ok(
        "if sym(pi) > 3, r = 1; else, r = 0; end; assert(r == 1); assert(isequal(logical([sym(1)/3 < sym(1)/2, sym(pi) < 3]), [true false]));",
    );
    fails(
        "syms x; logical(x > 1)",
        "Unable to prove 'x > 1' literally. Use 'isAlways' to test the statement mathematically.",
    );
}

#[test]
fn subs_with_cell_olds_and_news() {
    // SymPy: (x + 2*y).subs({x: 1, y: 2}, simultaneous=True) = 5.
    ok("syms x y; assert(isequal(subs(x + 2*y, {x, y}, {1, 2}), sym(5)));");
}
