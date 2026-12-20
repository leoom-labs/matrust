//! Symbolic glue (piece g2): native builtins accepting sym, subs(s), assumptions reset,
//! printing. Expected values: SymPy 1.14 (expression named in each comment) or MATLAB doc page text.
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

// ---- sum, prod, cumsum, cumprod

#[test]
fn sum_vector_and_matrix_dims() {
    // SymPy: x + y + z; Matrix([[x, 1], [y, 2]]) column sums [x + y, 3], row sums [x + 1, y + 2].
    ok(
        "syms x y z; assert(isequal(sum([x y z]), x + y + z)); A = [x 1; y 2]; assert(isequal(sum(A), [x + y, sym(3)])); assert(isequal(sum(A, 2), [x + 1; y + 2])); assert(isa(sum(A), 'sym'));",
    );
}

#[test]
fn sum_all_and_empty() {
    // MATLAB sum doc page: sum of a 0-by-0 array is 0; SymPy x + y + 3.
    ok(
        "syms x y; assert(isequal(sum([x 1; y 2], 'all'), x + y + 3)); assert(isequal(sum(sym([])), sym(0)));",
    );
}

#[test]
fn sum_bad_dimension_errors() {
    fails("syms x; sum([x x], 0)", "Dimension argument");
}

#[test]
fn prod_vector_and_dim() {
    // SymPy: x*y*z; Matrix([[x, 2], [y, 3]]) row products [2*x, 3*y].
    ok(
        "syms x y z; assert(isequal(prod([x y z]), x*y*z)); assert(isequal(prod([x 2; y 3], 2), [2*x; 3*y])); assert(isequal(prod(sym([])), sym(1)));",
    );
}

#[test]
fn prod_bad_dimension_errors() {
    fails("syms x; prod([x x], 1.5)", "Dimension argument");
}

#[test]
fn cumsum_and_cumprod() {
    // SymPy: accumulate([x, y, z]) = [x, x + y, x + y + z]; products [x, x*y, x*y*z].
    ok(
        "syms x y z; assert(isequal(cumsum([x y z]), [x, x + y, x + y + z])); assert(isequal(cumprod([x y z]), [x, x*y, x*y*z])); assert(isequal(cumsum(sym([1 2; 3 4]), 2), sym([1 3; 3 7])));",
    );
}

#[test]
fn cumsum_bad_dimension_errors() {
    fails("syms x; cumsum([x x], -1)", "Dimension argument");
}

#[test]
fn cumprod_bad_dimension_errors() {
    fails("syms x; cumprod([x x], 0)", "Dimension argument");
}

// ---- dot, cross, kron

#[test]
fn dot_of_vectors() {
    // dot doc page: dot(A, B) = sum(conj(A).*B); 1*4 + 2*5 + 3*6 = 32; real x gives x*y + 2.
    ok(
        "assert(isequal(dot(sym([1 2 3]), [4; 5; 6]), sym(32))); syms x y real; assert(isequal(dot([x 1], [y 2]), x*y + 2));",
    );
}

#[test]
fn dot_size_mismatch_errors() {
    fails("dot(sym([1 2]), [1 2 3])", "Sizes of A and B must match.");
}

#[test]
fn cross_of_vectors() {
    // SymPy: Matrix([a1, a2, a3]).cross(Matrix([b1, b2, b3])).
    ok(
        "a = sym('a', [1 3]); b = sym('b', [1 3]); c = cross(a, b); assert(isequal(c, [a(2)*b(3) - a(3)*b(2), a(3)*b(1) - a(1)*b(3), a(1)*b(2) - a(2)*b(1)])); assert(isequal(cross(sym([1 0 0]), [0 1 0]), sym([0 0 1])));",
    );
}

#[test]
fn cross_length_errors() {
    fails("cross(sym([1 2]), [3 4])", "length 3");
}

#[test]
fn kron_product() {
    // SymPy: kronecker_product(Matrix([[1, 2]]), Matrix([[x], [y]])) = [[x, 2*x], [y, 2*y]].
    ok("syms x y; assert(isequal(kron(sym([1 2]), [x; y]), [x, 2*x; y, 2*y]));");
}

#[test]
fn kron_nd_errors() {
    fails("syms x y; kron(cat(3, x, y), x)", "not supported yet");
}

// ---- diag, tril, triu, trace

#[test]
fn diag_build_and_extract() {
    // SymPy: diag(x, y); Matrix([[a, b], [c, d]]).diagonal() = [a, d]; offset 1 superdiagonal.
    ok(
        "syms x y a b c d; assert(isequal(diag([x y]), [x 0; 0 y])); assert(isequal(diag([a b; c d]), [a; d])); assert(isequal(diag([a b; c d], 1), b)); assert(isequal(size(diag([x y], -1)), [3 3]));",
    );
}

#[test]
fn diag_bad_offset_errors() {
    fails("syms x; diag([x x], 0.5)", "K-th diagonal");
}

#[test]
fn tril_and_triu() {
    // SymPy: Matrix([[a, b], [c, d]]).lower_triangular() = [[a, 0], [c, d]], upper [[a, b], [0, d]].
    ok(
        "syms a b c d; A = [a b; c d]; assert(isequal(tril(A), [a 0; c d])); assert(isequal(triu(A), [a b; 0 d])); assert(isequal(triu(A, 1), [0 b; 0 0])); assert(isequal(tril(A, -1), [0 0; c 0]));",
    );
}

#[test]
fn tril_nd_errors() {
    fails("syms x y; tril(cat(3, x, y))", "not supported yet");
}

#[test]
fn trace_of_square() {
    // SymPy: Matrix([[a, b], [c, d]]).trace() = a + d.
    ok("syms a b c d; assert(isequal(trace([a b; c d]), a + d));");
}

#[test]
fn trace_non_square_errors() {
    fails("syms a b; trace([a b])", "Matrix must be square.");
}

// ---- repmat, flip, circshift, permute, squeeze, cat

#[test]
fn repmat_forms() {
    ok(
        "syms x y; assert(isequal(repmat([x y], 2, 1), [x y; x y])); assert(isequal(repmat(x, [1 3]), [x x x])); assert(isequal(repmat(x, 2), [x x; x x]));",
    );
}

#[test]
fn repmat_bad_factor_errors() {
    fails("syms x; repmat(x, 'a')", "Replication factors");
}

#[test]
fn flip_fliplr_flipud() {
    ok(
        "syms a b c d; A = [a b; c d]; assert(isequal(flip([a b c]), [c b a])); assert(isequal(flip(A), [c d; a b])); assert(isequal(fliplr(A), [b a; d c])); assert(isequal(flipud(A), [c d; a b])); assert(isequal(flip(A, 2), [b a; d c]));",
    );
}

#[test]
fn flip_bad_dimension_errors() {
    fails("syms x; flip([x x], 0)", "Dimension argument");
}

#[test]
fn circshift_forms() {
    ok(
        "syms x y z a b c d; assert(isequal(circshift([x y z], 1), [z x y])); assert(isequal(circshift([x y z], -1), [y z x])); assert(isequal(circshift([a b; c d], 1, 2), [b a; d c]));",
    );
}

#[test]
fn circshift_bad_shift_errors() {
    fails("syms x; circshift([x x], 0.5)", "Shift amount");
}

#[test]
fn permute_and_squeeze() {
    ok(
        "syms a b c d x y; assert(isequal(permute([a b; c d], [2 1]), [a c; b d])); T = cat(3, x, y); assert(isequal(size(T), [1 1 2])); assert(isequal(squeeze(T), [x; y])); assert(isequal(size(permute(T, [3 1 2])), [2 1]));",
    );
}

#[test]
fn permute_bad_order_errors() {
    fails("syms a b; permute([a b], [1 1])", "ORDER");
}

#[test]
fn cat_dims() {
    ok(
        "syms x y; assert(isequal(cat(1, [x y], [1 2]), [x y; 1 2])); assert(isequal(cat(2, x, 2), [x 2])); assert(isa(cat(2, x, 2), 'sym'));",
    );
}

#[test]
fn cat_inconsistent_errors() {
    fails("syms x y; cat(1, [x y], [1 2 3])", "not consistent");
}

// ---- colon

#[test]
fn colon_on_sym_endpoints() {
    // MATLAB colon doc page: 1:3 = [1 2 3], 1:2:6 = [1 3 5]; endpoints stay exact.
    ok(
        "v = sym(1):3; assert(isa(v, 'sym')); assert(isequal(v, sym([1 2 3]))); assert(isequal(sym(1):2:6, sym([1 3 5]))); assert(isequal(sym(1)/2:2, [sym(1)/2, sym(3)/2])); assert(isempty(sym(3):1));",
    );
}

#[test]
fn colon_numeric_step_count_with_symbolic_endpoints() {
    // x:x+2 = [x, x + 1, x + 2] (SymPy x + k for k = 0, 1, 2).
    ok("syms x; assert(isequal(x:x+2, [x, x + 1, x + 2]));");
}

#[test]
fn colon_symbolic_endpoint_errors() {
    fails(
        "syms x; v = x:3;",
        "Unable to compute number of steps from x to 3 by 1.",
    );
}

#[test]
fn for_loop_over_sym_range() {
    // SymPy: Sum(k, (k, 1, 4)) = 10.
    ok("s = sym(0); for k = sym(1):4, s = s + k; end; assert(isequal(s, sym(10)));");
}

// ---- shape predicates

#[test]
fn shape_predicates_on_sym() {
    ok(
        "syms x y; r = [x y]; c = [x; y]; assert(isrow(r)); assert(~isrow(c)); assert(iscolumn(c)); assert(isvector(r)); assert(~isvector([x y; y x])); assert(isscalar(x)); assert(~isscalar(r)); assert(ismatrix(r));",
    );
}

#[test]
fn length_ndims_isempty_on_sym() {
    ok(
        "syms x; A = sym('a', [2 3]); assert(length(A) == 3); assert(ndims(cat(3, x, x)) == 3); assert(isempty(sym(zeros(0, 3)))); assert(~isempty(A)); assert(length(sym(zeros(0, 3))) == 0);",
    );
}

#[test]
fn shape_predicate_arity_errors() {
    fails("syms x; isrow(x, x)", "Too many input arguments.");
}

// ---- num2str, mat2str, sprintf, fprintf, disp

#[test]
fn num2str_exact_and_symbolic() {
    // Exact numbers print through double: num2str(1/3) = '0.33333'; symbolic: printed form.
    ok(
        "assert(strcmp(num2str(sym(1)/3), '0.33333')); assert(strcmp(num2str(sym(7)), '7')); syms x; assert(strcmp(num2str(x^2 + 1), 'x^2 + 1'));",
    );
}

#[test]
fn mat2str_exact_and_symbolic() {
    ok(
        "assert(strcmp(mat2str(sym([1 2; 3 4])), '[1 2;3 4]')); syms x y; assert(strcmp(mat2str([x 1; y 2]), '[x 1;y 2]')); assert(strcmp(mat2str(x), 'x'));",
    );
}

#[test]
fn sprintf_numeric_conversions_use_double() {
    ok(
        "assert(strcmp(sprintf('%d', sym(5)), '5')); assert(strcmp(sprintf('%.4f', sym(1)/3), '0.3333')); assert(strcmp(sprintf('%g ', sym([1 2 3])), '1 2 3 ')); assert(strcmp(sprintf('%.3f', sqrt(sym(2))), '1.414'));",
    );
}

#[test]
fn sprintf_s_and_symbolic_print_form() {
    // %s takes the printed form; a symbolic element under %d also prints its form (no doc error text).
    ok(
        "syms x; assert(strcmp(sprintf('%s', x^2), 'x^2')); assert(strcmp(sprintf('f = %s', 2*x + 1), 'f = 2*x + 1')); assert(strcmp(sprintf('%d', x), 'x')); assert(strcmp(sprintf('%s=%d', x, sym(3)), 'x=3'));",
    );
}

#[test]
fn sprintf_bad_extra_argument_errors() {
    fails("syms x; sprintf('%d', sym(1), {1})", "");
}

#[test]
fn fprintf_of_a_sym_result() {
    // Course-script shape: fprintf of a computed sym value; SymPy diff-free: sum(1/k, k=1..3) = 11/6.
    let out = output(
        "s = sym(0); for k = 1:3, s = s + sym(1)/k; end; fprintf('total = %s\\n', s); fprintf('approx = %.4f\\n', s); fprintf(1, '%d\\n', sym(42));",
    );
    assert!(out.contains("total = 11/6"), "{out}");
    assert!(out.contains("approx = 1.8333"), "{out}");
    assert!(out.contains("42"), "{out}");
}

#[test]
fn disp_sym_inside_cell_and_struct() {
    let out = output("syms x; disp({x, 1}); s.a = x; disp(s)");
    assert!(out.contains("1x1 sym"), "{out}");
    assert!(out.matches("1x1 sym").count() >= 2, "{out}");
}

// ---- course-script shapes

#[test]
fn term_growth_in_loop_then_sum() {
    // SymPy: series of exp(x) to order 5 = 1 + x + x**2/2 + x**3/6 + x**4/24.
    ok(
        "syms x; term = sym(1); terms = term; for k = 1:4, term = term*x/k; terms(end+1) = term; end; s = sum(terms); assert(isequal(s, 1 + x + x^2/2 + x^3/6 + x^4/24)); assert(isequal(size(terms), [1 5]));",
    );
}

// ---- subs(s) from the workspace

#[test]
fn subs_after_assigning_x() {
    // subs doc page: subs(s) takes values from the workspace; SymPy (x**2 + 1).subs(x, 2) = 5.
    ok(
        "syms x; f = x^2 + 1; x = 2; g = subs(f); assert(isequal(g, sym(5))); assert(isa(g, 'sym'));",
    );
}

#[test]
fn subs_keeps_unassigned_symbols() {
    // SymPy: (x + y).subs(x, 3) = y + 3.
    ok("syms x y; f = x + y; x = 3; assert(isequal(subs(f), y + 3));");
}

#[test]
fn subs_with_sym_and_matrix_values() {
    // SymPy: x**2 with x = t + 1 -> (t + 1)**2; elementwise x**2 at [1, 2] -> [1, 4].
    ok(
        "syms x t; f = x^2; x = t + 1; assert(isequal(subs(f), (t + 1)^2)); syms x; g = x^2; x = [1 2]; assert(isequal(subs(g), sym([1 4])));",
    );
}

#[test]
fn subs_without_workspace_values_is_unchanged() {
    ok("syms x y; f = x*y; assert(isequal(subs(f), x*y));");
}

#[test]
fn subs_too_many_arguments_errors() {
    fails("syms x; subs(x, x, 1, 2, 3)", "");
}

// ---- assumptions: syms, clear, assume

#[test]
fn assume_relation_reaches_crate() {
    ok(
        "syms x; assume(x > 0); a = assumptions(x); assert(isequal(a, x > 0)); assert(isequal(assumptions(), x > 0));",
    );
}

#[test]
fn syms_redeclaration_clears_assumptions() {
    // syms doc page: re-declaring x with syms clears its assumptions.
    ok(
        "syms x positive; assert(~isempty(assumptions(x))); syms x; assert(isempty(assumptions(x))); assert(isempty(assumptions()));",
    );
}

#[test]
fn clear_x_keeps_assumptions_clear_all_resets() {
    // assume doc page: after `clear x` the assumptions remain in the engine; `clear all` clears them.
    ok(
        "syms x y; assume(x > 0); assume(y, 'integer'); clear x; assert(~isempty(assumptions(sym('x')))); clear; assert(~isempty(assumptions(sym('y')))); clear all; assert(isempty(assumptions()));",
    );
}

#[test]
fn assume_clear_resets_assumptions() {
    // assume doc page: assume(var, "clear") clears all assumptions set on var.
    ok(
        "syms x y; assume(x > 0); assume(y, 'integer'); assume(x, 'clear'); assert(isempty(assumptions(x))); assert(~isempty(assumptions(y)));",
    );
}

#[test]
fn clear_all_resets_the_assumption_store() {
    // Overwriting x keeps its assumptions in the store; `clear all` resets the store.
    ok(
        "syms x; assume(x > 0); x = 1; assert(~isempty(assumptions())); clear all; assert(isempty(assumptions()));",
    );
}

#[test]
fn assume_bad_type_errors() {
    fails("syms x; assume(x, 'bogus')", "");
}

// ---- save

#[test]
fn save_sym_values_errors() {
    let dir = std::env::temp_dir().join(format!("sym_builtins_save_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("s.mat");
    let src = format!("syms x; save('{}', 'x')", file.display());
    fails(&src, "Saving sym values is not supported yet.");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- g2 review fix round (F22, F17, F10, F18)

#[test]
fn fprintf_sym_file_id_is_an_error() {
    // fprintf doc page: the file identifier comes from fopen; a sym id must not recurse into the hook.
    fails("fprintf(sym(1), '%d', 2)", "Invalid file identifier");
}

#[test]
fn diag_huge_offset_is_an_error_not_an_abort() {
    // diag(sym(1), 1e6) would be a (1e6+1)^2 matrix: refused before allocating.
    fails("diag(sym(1), 1e6)", "");
}

#[test]
fn subs_takes_complex_workspace_value() {
    // SymPy (x**2).subs(x, 1 + 2*I).expand() = -3 + 4*I.
    ok("syms x; f = x^2; x = 1 + 2i; g = expand(subs(f)); assert(isequal(g, sym(-3 + 4i)));");
}

#[test]
fn colon_with_empty_sym_operand_is_empty() {
    // colon doc page: an empty operand gives a 1x0 result.
    ok(
        "v = sym([]):3; assert(isempty(v)); assert(isequal(size(v), [1 0])); w = sym(1):sym([]); assert(isempty(w));",
    );
}

// ---- stage-1 whole-stage review fixes (sfix_*)

#[test]
fn sfix_nd_indexed_assignment_keeps_dims() {
    // reshape(1:8, 2, 2, 2) column-major; A(1) = 9 keeps size [2 2 2] (MATLAB indexed assignment).
    ok(
        "A = reshape(sym(1:8), 2, 2, 2); A(1) = 9; assert(isequal(size(A), [2 2 2])); assert(isequal(A(1), sym(9))); assert(isequal(A(8), sym(8))); assert(isequal(A(7), sym(7))); assert(isequal(A(2), sym(2)));",
    );
    ok(
        "A = reshape(sym(1:8), 2, 2, 2); A(:, :, 3) = sym([1 2; 3 4]); assert(isequal(size(A), [2 2 3])); assert(isequal(A(10), sym(3))); assert(isequal(A(12), sym(4))); assert(isequal(A(8), sym(8)));",
    );
}

#[test]
fn sfix_symfun_kept_by_function_calls() {
    // symfun doc: functions of a symfun are symfuns of the same arguments; sin(f)(1) = sin(1).
    ok(
        "syms x; f(x) = x^2; g = sin(f); assert(isa(g, 'symfun')); assert(isequal(g(1), sin(sym(1)))); h = plus(f, 2); assert(isa(h, 'symfun')); assert(isequal(h(3), sym(11))); s = simplify(f); assert(isa(s, 'symfun')); assert(isequal(s(2), sym(4))); e = expand(f + (x + 1)^2); assert(isa(e, 'symfun')); assert(isequal(e(1), sym(5))); assert(isequal(formula(e), 2*x^2 + 2*x + 1));",
    );
    // A plain sym argument stays a sym.
    ok("syms x; g = sin(x^2); assert(~isa(g, 'symfun')); assert(isequal(class(g), 'sym'));");
}

#[test]
fn sfix_syms_matrix_assumptions_on_elements() {
    // syms doc: `syms a [1 2] positive` sets the assumption on a1 and a2 (printed as the crate
    // prints `syms x positive; assumptions(x)`: `x > 0`).
    ok(
        "syms a [1 2] positive; assert(isAlways(a(1) > 0)); assert(isAlways(a(2) > 0)); assert(strcmp(char(assumptions(a(1))), 'a1 > 0')); assert(strcmp(char(assumptions(a(2))), 'a2 > 0')); assert(isempty(assumptions(sym('a'))));",
    );
    // Re-declaring without a kind clears them again.
    ok("syms a [1 2] positive; syms a [1 2]; assert(isempty(assumptions(a(1))));");
}

#[test]
fn sfix_int64_uint64_exact() {
    // intmax('uint64') = 2^64 - 1, intmin('int64') = -2^63, intmax('int64') = 2^63 - 1 (exact).
    ok(
        "assert(strcmp(char(sym(intmax('uint64'))), '18446744073709551615')); assert(strcmp(char(sym(intmin('int64'))), '-9223372036854775808')); assert(strcmp(char(sym(intmax('int64'))), '9223372036854775807'));",
    );
    ok(
        "s = sym([intmax('uint64') uint64(7)]); assert(isequal(size(s), [1 2])); assert(isequal(s(2), sym(7))); assert(isequal(s(1) - sym(2)^64, sym(-1)));",
    );
}

#[test]
fn sfix_coeffs_two_outputs() {
    // coeffs doc: [c, t] = coeffs(16*x^2 + 19*x + 11) gives c = [16, 19, 11], t = [x^2, x, 1].
    ok(
        "syms x; [c, t] = coeffs(16*x^2 + 19*x + 11); assert(isequal(c, sym([16 19 11]))); assert(isequal(t, [x^2, x, 1]));",
    );
}

#[test]
fn sfix_numden_two_outputs() {
    // numden doc: [n, d] = numden(x/y + y/x) gives n = x^2 + y^2, d = x*y.
    ok(
        "syms x y; [n, d] = numden(x/y + y/x); assert(isequal(n, x^2 + y^2)); assert(isequal(d, x*y));",
    );
}

#[test]
fn sfix_isalways_not_of_relation() {
    // ~(x == x) is the negated relation; isAlways of it is logical 0.
    ok(
        "syms x; r = isAlways(~(x == x)); assert(islogical(r)); assert(isequal(r, false)); assert(isa(~(x == x), 'sym')); assert(isAlways(~(x == x + 1)));",
    );
}

#[test]
fn syms_redeclare_resets_assumptions() {
    // syms doc page: re-running syms x clears the assumptions on x.
    ok("syms x; assume(x > 0); syms x; assert(isempty(assumptions(x)))");
}

// ---- indexed assignment of sym into a numeric array keeps the numeric class (MATLAB: the
// right side converts to the target class; `[]` and new names take the sym class).

#[test]
fn sym_into_double_array_stays_double() {
    let got = output(
        "root(1) = 3.8; syms B; fn(B) = asin(B/4); root(2) = fn(root(1)); \
         fprintf('%s %.15f %d\\n', class(root), root(2), abs(root(2) - root(1)) < 4)",
    );
    // asin(19/20) = 1.253235897503375 (Python math.asin)
    assert_eq!(
        got.split_whitespace().collect::<Vec<_>>(),
        ["double", "1.253235897503375", "1"],
        "{got}"
    );
}

#[test]
fn sym_into_empty_or_new_takes_sym() {
    let got =
        output("a = []; a(2) = sym(3); b(2) = sym(1)/3; fprintf('%s %s\\n', class(a), class(b))");
    assert_eq!(
        got.split_whitespace().collect::<Vec<_>>(),
        ["sym", "sym"],
        "{got}"
    );
}

#[test]
fn sym_with_free_variable_into_double_errors() {
    fails("syms x; A = zeros(2); A(1) = x;", "convert");
}

// ---- s1 stage 3: solve output glue (struct output, ReturnConditions, root objects, assume).

#[test]
fn solve_struct_output() {
    // solve doc: several variables and one output give a structure, one field per variable.
    ok(
        "syms x y; S = solve(x + y == 1, [x y]); assert(isstruct(S)); \
        assert(isequal(fieldnames(S), {'x'; 'y'})); assert(isequal(S.x, 1 - y)); \
        assert(isequal(S.y, y))",
    );
}

#[test]
fn solve_return_conditions_three_outputs() {
    // solve doc: solx = pi*k, parameters = k, conditions = in(k, 'integer').
    ok(
        "syms x k; [s, p, c] = solve(sin(x) == 0, x, 'ReturnConditions', true); \
        assert(isequal(s, pi*k)); assert(isequal(p, k)); assert(isequal(c, in(k, 'integer')))",
    );
}

#[test]
fn solve_struct_argument_is_rejected() {
    ok(
        "syms x; S.a = 1; try, solve(x == 1, S); error('no error'), catch e, \
        assert(contains(e.message, 'Unable to convert a struct value to sym')), end",
    );
}

#[test]
fn solve_root_object_display() {
    let got = output("syms x; S = solve(x^5 + x + 3 == 0, x)");
    assert!(got.contains("root(z^5 + z + 3, z, 1)"), "{got}");
    assert!(got.contains("root(z^5 + z + 3, z, 5)"), "{got}");
}

#[test]
fn solve_equation_with_assume() {
    // x^2 == 4 with x > 0 keeps only 2 (SymPy solveset(x**2 - 4, x, Interval.open(0, oo)))
    ok("syms x; assume(x > 0); S = solve(x^2 == 4, x); assert(isequal(S, sym(2)))");
}

#[test]
fn solve_return_conditions_struct_output() {
    // s1 F29: one-variable + ReturnConditions + one output returns a struct with x, parameters,
    // conditions; two outputs errors; multi-variable ReturnConditions struct has all fields.
    ok(
        "syms x k; S = solve(sin(x) == 0, x, 'ReturnConditions', true); \
        assert(isstruct(S)); \
        assert(isequal(fieldnames(S), {'x'; 'parameters'; 'conditions'})); \
        assert(isequal(S.x, pi*k)); \
        assert(isequal(S.parameters, k)); \
        assert(isequal(S.conditions, in(k, 'integer')))",
    );
    fails(
        "syms x; [a, b] = solve(sin(x) == 0, x, 'ReturnConditions', true);",
        "output",
    );
    ok(
        "syms x y; S = solve([x + y == 3, x - y == 1], [x y], 'ReturnConditions', true); \
        assert(isstruct(S)); \
        assert(isequal(S.x, sym(2))); assert(isequal(S.y, sym(1))); \
        assert(isequal(S.conditions, symtrue))",
    );
}

#[test]
fn stage3_multi_output_engine_dispatch() {
    // Multi-output stage-3 calls through the engine: quorem, vpasolve, eig, lu, qr, chol, rref, linsolve
    ok(
        "syms x; [q, r] = quorem(x^3 + 1, x + 1, x); assert(isequal(q, x^2 - x + 1)); assert(isequal(r, sym(0)))",
    );
    ok(
        "syms x y; [sx, sy] = vpasolve([x + y == 3, x - y == 1], [x, y]); assert(abs(double(sx) - 2) < 1e-12); assert(abs(double(sy) - 1) < 1e-12)",
    );
    ok("A = sym([2 1; 1 2]); [V, D] = eig(A); assert(isequal(simplify(A*V - V*D), sym(zeros(2))))");
    ok("A = sym([1 2; 3 4]); [L, U] = lu(A); assert(isequal(simplify(L*U - A), sym(zeros(2))))");
    ok("A = sym([1 2; 3 4]); [Q, R] = qr(A); assert(isequal(simplify(Q*R - A), sym(zeros(2))))");
    ok("A = sym([1 1 1; 1 2 3; 1 3 5]); [T, p] = chol(A); assert(isempty(T)); assert(p == 1)");
    ok(
        "A = sym([1 2; 2 4]); [R, jb] = rref(A); assert(isequal(R, sym([1 2; 0 0]))); assert(isequal(jb, 1))",
    );
    ok(
        "A = sym([2 1; 1 3]); b = sym([1; 2]); [X, R] = linsolve(A, b); assert(isequal(X, sym([1/5; 3/5]))); assert(isequal(R, sym(5)/16))",
    );
    // Numeric fallback when expression mentions a sym variable converted to double
    ok(
        "A = sym([2 1; 1 2]); [V, D] = eig(double(A)); assert(isa(V, 'double')); assert(norm(double(A)*V - V*D) < 1e-12)",
    );
}

#[test]
fn f1_m15_value_based_multi_output_dispatch() {
    // Stage-review item 15: decide sym vs numeric from evaluated values, not syntax.
    ok(
        "f = @() sym([2 1; 1 2]); [V, D] = eig(f()); assert(isa(V, 'sym')); assert(isa(D, 'sym')); assert(isequal(simplify(f()*V - V*D), sym(zeros(2))))",
    );
    ok(
        "f = @() sym([1 2; 3 4]); [L, U] = lu(f()); assert(isa(L, 'sym')); assert(isequal(simplify(L*U - f()), sym(zeros(2))))",
    );
    ok(
        "f = @() sym([1 2; 3 4]); [Q, R] = qr(f()); assert(isa(Q, 'sym')); assert(isequal(simplify(Q*R - f()), sym(zeros(2))))",
    );
    ok(
        "f = @() sym([2 1; 1 3]); b = @() sym([1; 2]); [X, R] = linsolve(f(), b()); assert(isa(X, 'sym')); assert(isequal(X, sym([1/5; 3/5])))",
    );
    // Numeric handles and quoted option flags fall back cleanly without double-evaluation.
    ok(
        "g = @() [2 1; 1 2]; [V, D] = eig(g()); assert(isa(V, 'double')); assert(norm(g()*V - V*D) < 1e-12)",
    );
    ok(
        "[V, d] = eig([2 1; 1 2], 'vector'); assert(isa(V, 'double')); assert(isequal(size(d), [2 1]))",
    );
    ok(
        "[V, d] = eig([2 1; 1 2], \"vector\"); assert(isa(V, 'double')); assert(isequal(size(d), [2 1]))",
    );
    // Ignored single output (`[~] = eig(sym(...))`) also dispatches to sym.
    ok("[~] = eig(sym([2 1; 1 2]));");
}

#[test]
fn f1_s16_drain_sym_warnings_to_engine() {
    // Stage-review item 16: crate_call drains engine.sym_ctx.warnings through warning(),
    // prints them, sets lastwarn, respects `warning off`, and clears the list after each call.
    let mut e = Engine::default();
    let out = run(
        &mut e,
        "lastwarn(''); [X, R] = linsolve(sym([1 1; 1 1]), sym([1; 2])); w = lastwarn;",
    );
    assert!(
        out.contains("Warning: Solution does not exist because the system is inconsistent."),
        "expected printed warning, got: {out:?}"
    );
    run(
        &mut e,
        "assert(strcmp(w, 'Solution does not exist because the system is inconsistent.'));",
    );

    // Subsequent non-warning call does not re-emit old warnings (list was cleared).
    let out2 = run(
        &mut e,
        "lastwarn(''); z = sym(1) + sym(2); assert(isempty(lastwarn));",
    );
    assert!(
        !out2.contains("Warning:"),
        "stale warning re-emitted: {out2:?}"
    );

    // `warning off` suppresses console output while still updating lastwarn and draining the list.
    let out3 = run(
        &mut e,
        "warning('off', 'all'); lastwarn(''); \
         [X, R] = linsolve(sym([1 1; 1 1]), sym([1; 2])); \
         assert(strcmp(lastwarn, 'Solution does not exist because the system is inconsistent.')); \
         warning('on', 'all');",
    );
    assert!(
        !out3.contains("Warning:"),
        "warning printed while warning off: {out3:?}"
    );

    // Binary operator (`\`) also drains warnings through the same path.
    let out4 = run(
        &mut e,
        "lastwarn(''); x = sym([1 1; 1 1]) \\ sym([1; 2]); \
         assert(strcmp(lastwarn, 'Solution does not exist because the system is inconsistent.'));",
    );
    assert!(
        out4.contains("Warning: Solution does not exist because the system is inconsistent."),
        "expected mldivide warning, got: {out4:?}"
    );
}

#[test]
fn f1_s20_numeric_input_charpoly_adjoint_quorem() {
    // Stage-review item 20: numeric input to charpoly/adjoint returns double; sym input stays sym;
    // single-output quorem matches two-output quorem; dispatch decides on evaluated values.
    ok(
        "c = charpoly(ones(3)); assert(isa(c, 'double')); assert(isequal(c, [1 -3 0 0])); \
         f = @() ones(3); assert(isa(charpoly(f()), 'double')); assert(isequal(charpoly(f()), [1 -3 0 0]));",
    );
    ok(
        "cs = charpoly(sym(ones(3))); assert(isa(cs, 'sym')); assert(isequal(cs, sym([1 -3 0 0]))); \
         syms x; p = charpoly(ones(3), x); assert(isa(p, 'sym')); assert(isequal(p, x^3 - 3*x^2));",
    );
    ok(
        "B = adjoint([1 2; 3 4]); assert(isa(B, 'double')); assert(isequal(B, [4 -2; -3 1])); \
         g = @() [1 2; 3 4]; assert(isa(adjoint(g()), 'double')); assert(isequal(adjoint(g()), [4 -2; -3 1]));",
    );
    ok(
        "Bs = adjoint(sym([1 2; 3 4])); assert(isa(Bs, 'sym')); assert(isequal(Bs, sym([4 -2; -3 1])));",
    );
    ok("q1 = quorem(7, 3); [q2, r2] = quorem(7, 3); \
         assert(isa(q1, 'sym')); assert(isequal(q1, q2)); assert(isequal(q1, sym(2))); assert(isequal(r2, sym(1)));");
}
