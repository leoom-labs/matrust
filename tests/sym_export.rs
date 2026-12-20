//! matlabFunction, equationsToMatrix, fplot on sym, and the diff/gradient/series name clashes
//! (symbolic stage 2 g1). Expected values: published formulas evaluated by hand, cross-checked
//! with SymPy 1.14 lambdify (tool/refs/symbolic/sym_export_refs.py prints the Derive and
//! equationsToMatrix values); code shapes from the matlabFunction doc page.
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

/// func2str of the handle made by `src` (which must assign `h`).
fn shape(src: &str, expected: &str) {
    let mut e = Engine::default();
    let text = run(&mut e, &format!("{src}; s = func2str(h); disp(s)"));
    assert_eq!(text.trim(), expected, "{src}");
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let base = std::env::var_os("CARGO_TARGET_TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("sym_export_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn quoted(p: &std::path::Path) -> String {
    p.display().to_string().replace('\'', "''")
}

// ---- matlabFunction: doc page shapes

#[test]
fn doc_sqrt_two_vars_shape() {
    // matlabFunction doc: r = sqrt(x^2 + y^2) -> @(x,y)sqrt(x.^2+y.^2)
    shape(
        "syms x y; r = sqrt(x^2 + y^2); h = matlabFunction(r)",
        "@(x,y)sqrt(x.^2+y.^2)",
    );
}

#[test]
fn shape_elementwise_ops() {
    shape("syms x y; h = matlabFunction(x*y)", "@(x,y)x.*y");
    shape("syms x y; h = matlabFunction(x/y)", "@(x,y)x./y");
    shape("syms x; h = matlabFunction(x^3)", "@(x)x.^3");
}

#[test]
fn shape_numbers_are_doubles() {
    shape("syms x; h = matlabFunction(x + 1)", "@(x)x+1.0");
    shape("syms x; h = matlabFunction(x/3)", "@(x)x./3.0");
}

#[test]
fn shape_constants() {
    shape("syms x; h = matlabFunction(pi*x)", "@(x)pi.*x");
    shape(
        "syms x; h = matlabFunction(x + exp(sym(1)))",
        "@(x)x+exp(1.0)",
    );
    shape("syms x; h = matlabFunction(x + sym(Inf))", "@(x)x+Inf");
}

#[test]
fn shape_constant_expression_no_inputs() {
    shape("h = matlabFunction(sym(5))", "@()5.0");
}

#[test]
fn shape_vars_order_given() {
    shape(
        "syms x y; h = matlabFunction(x - y, 'Vars', [y x])",
        "@(y,x)x-y",
    );
}

#[test]
fn shape_vars_cell_with_vector() {
    // matlabFunction doc 'Vars',{t,[x y z]}: the vector argument is in2, elements in2(:,k).
    shape(
        "syms x y t; h = matlabFunction(t*x + y, 'Vars', {t, [x y]})",
        "@(t,in2)t.*in2(:,1)+in2(:,2)",
    );
}

#[test]
fn shape_two_outputs_deal() {
    shape(
        "syms x y; h = matlabFunction(x + y, x - y)",
        "@(x,y)deal(x+y,x-y)",
    );
}

#[test]
fn shape_row_and_column_vectors() {
    shape("syms x y; h = matlabFunction([x, y])", "@(x,y)[x,y]");
    shape("syms x y; h = matlabFunction([x; y])", "@(x,y)[x;y]");
}

#[test]
fn shape_matrix_reshape() {
    shape(
        "syms x y; h = matlabFunction([x, y; 2*x, 1])",
        "@(x,y)reshape([x,2.0.*x,y,1.0],[2,2])",
    );
}

#[test]
fn shape_symfun_uses_its_arguments() {
    shape(
        "syms f(x, y); f(x, y) = x + 2*y; h = matlabFunction(f)",
        "@(x,y)x+2.0.*y",
    );
    shape(
        "syms g(b, a); g(b, a) = a - b; h = matlabFunction(g)",
        "@(b,a)a-b",
    );
}

#[test]
fn shape_vpa_float_17_digits() {
    shape(
        "syms x; h = matlabFunction(vpa(sym(1)/3, 20)*x)",
        "@(x)x.*3.3333333333333331e-1",
    );
}

#[test]
fn shape_inverse_sqrt() {
    shape("syms x; h = matlabFunction(1/sqrt(x))", "@(x)1.0./sqrt(x)");
}

// ---- matlabFunction: handles evaluate numerically and vectorised

#[test]
fn handle_class_and_value() {
    ok(
        "syms x y; h = matlabFunction(sqrt(x^2 + y^2)); assert(isa(h, 'function_handle')); assert(abs(h(3, 4) - 5) < 1e-15);",
    );
}

#[test]
fn handle_vectorised_polynomial_vs_sym() {
    // x^2 + 2*x + 1 at x = [-1 0 0.5 2] = [0 1 2.25 9]
    ok(
        "syms x; f = x^2 + 2*x + 1; h = matlabFunction(f); v = h([-1 0 0.5 2]); assert(isequal(size(v), [1 4])); assert(max(abs(v - [0 1 2.25 9])) < 1e-14); for p = [-1 0 0.5 2]; assert(abs(h(p) - double(subs(f, x, p))) < 1e-13); end",
    );
}

#[test]
fn handle_vectorised_trig_vs_sym() {
    ok(
        "syms x; f = sin(x)^2 + cos(x)/2; h = matlabFunction(f); p = [0.1 1.3 -2.7 4]; v = h(p); for k = 1:4; assert(abs(v(k) - double(subs(f, x, p(k)))) < 1e-13); end",
    );
}

#[test]
fn handle_vectorised_two_vars_vs_sym() {
    ok(
        "syms x y; f = x*y/(1 + x^2); h = matlabFunction(f); X = [1 2 -3]; Y = [0.5 -1 4]; v = h(X, Y); for k = 1:3; assert(abs(v(k) - double(subs(f, [x y], [X(k) Y(k)]))) < 1e-13); end",
    );
}

#[test]
fn handle_vectorised_exp_log_vs_sym() {
    ok(
        "syms t; f = exp(-t/2)*log(1 + t^2); h = matlabFunction(f); p = [0.25 1 3]; v = h(p); for k = 1:3; assert(abs(v(k) - double(subs(f, t, p(k)))) < 1e-13); end",
    );
}

#[test]
fn handle_rational_coefficients_vs_sym() {
    ok(
        "syms x; f = x^3/6 - (2*x)/3 + sym(1)/7; h = matlabFunction(f); p = [-2 0.3 5]; v = h(p); for k = 1:3; assert(abs(v(k) - double(subs(f, x, p(k)))) < 1e-12); end",
    );
}

#[test]
fn handle_sqrt_and_abs_vs_sym() {
    ok(
        "syms x; f = sqrt(x^2 + 1) + abs(x - 2); h = matlabFunction(f); p = [-1 2 7.5]; v = h(p); for k = 1:3; assert(abs(v(k) - double(subs(f, x, p(k)))) < 1e-13); end",
    );
}

#[test]
fn handle_pi_constant_vs_sym() {
    ok(
        "syms x; f = pi*x^2; h = matlabFunction(f); p = [1 2 3]; assert(max(abs(h(p) - pi*p.^2)) < 1e-12);",
    );
}

#[test]
fn handle_vars_cell_vector_column_input() {
    // r = t*(x + y/2 + z^2) with Vars {t, [x y z]}: in2 is a row, so in2(:,k) takes columns.
    ok(
        "syms x y z t; r = (x + y/2 + z^2)*t; h = matlabFunction(r, 'Vars', {t, [x y z]}); v = h(2, [1 2 3]); assert(abs(v - 2*(1 + 1 + 9)) < 1e-13); w = h([1; 2], [1 2 3; 0 0 1]); assert(max(abs(w - [11; 2])) < 1e-13);",
    );
}

#[test]
fn handle_vars_column_vector_argument() {
    ok(
        "syms x y; h = matlabFunction(x - 2*y, 'Vars', {[x; y]}); assert(abs(h([5; 1]) - 3) < 1e-14); v = h([5 6; 1 2]); assert(max(abs(v - [3 2])) < 1e-14);",
    );
}

#[test]
fn handle_two_outputs() {
    ok(
        "syms x y; h = matlabFunction(x + y, x*y); [a, b] = h(2, 5); assert(a == 7); assert(b == 10);",
    );
}

#[test]
fn handle_matrix_output() {
    ok(
        "syms x y; h = matlabFunction([x, y; 2*x, 1]); m = h(3, 4); assert(isequal(m, [3 4; 6 1]));",
    );
}

#[test]
fn handle_vector_output() {
    ok("syms x; h = matlabFunction([x^2; x + 1]); assert(isequal(h(3), [9; 4]));");
}

#[test]
fn handle_symfun_input() {
    ok("syms f(x); f(x) = x^2 - 1; h = matlabFunction(f); assert(isequal(h([1 2 3]), [0 3 8]));");
}

#[test]
fn handle_feval_and_arrayfun() {
    ok(
        "syms x; h = matlabFunction(x^2); assert(feval(h, 3) == 9); v = arrayfun(h, [1 2 3]); assert(isequal(v, [1 4 9]));",
    );
}

#[test]
fn handle_constant_no_inputs() {
    ok("h = matlabFunction(sym(5)); assert(h() == 5);");
}

#[test]
fn handle_vpa_value() {
    ok("syms x; h = matlabFunction(vpa(sym(2)/3, 25)*x); assert(abs(h(3) - 2) < 1e-15);");
}

#[test]
fn handle_derivative_vs_formula() {
    // d/dx x*sin(x) = sin(x) + x*cos(x)
    ok(
        "syms x; h = matlabFunction(diff(x*sin(x), x)); p = [0.5 1.5 2.5]; assert(max(abs(h(p) - (sin(p) + p.*cos(p)))) < 1e-14);",
    );
}

#[test]
fn double_only_input_is_not_sym() {
    // matlabFunction is a sym function: a double-only call does not reach it.
    fails("h = matlabFunction(3);", "matlabFunction");
}

// ---- matlabFunction: options and errors

#[test]
fn vars_missing_free_variable_errors() {
    fails(
        "syms x y; h = matlabFunction(x + y, 'Vars', x);",
        "The free variable 'y'",
    );
}

#[test]
fn vars_extra_variable_allowed() {
    ok("syms x y; h = matlabFunction(x^2, 'Vars', [x y]); assert(h(3, 100) == 9);");
}

#[test]
fn vars_text_names() {
    ok(
        "syms x y; h = matlabFunction(x + y, 'Vars', {'y', 'x'}); assert(h(1, 10) == 11); assert(strcmp(func2str(h), '@(y,x)x+y'));",
    );
}

#[test]
fn bad_option_name_errors() {
    fails(
        "syms x; h = matlabFunction(x, 'Colour', 1);",
        "Invalid parameter name",
    );
}

#[test]
fn optimize_option_accepted() {
    ok("syms x; h = matlabFunction(x^2, 'Optimize', false); assert(h(2) == 4);");
}

#[test]
fn sparse_true_not_supported_yet() {
    fails(
        "syms x; h = matlabFunction(x, 'Sparse', true);",
        "not supported yet",
    );
}

#[test]
fn outputs_count_mismatch_errors() {
    let d = tmp_dir("mismatch");
    fails(
        &format!(
            "syms x; h = matlabFunction(x, 'File', '{}', 'Outputs', {{'a', 'b'}});",
            quoted(&d.join("mm.m"))
        ),
        "number of output names",
    );
}

// ---- matlabFunction 'File'

fn file_text(src_before: &str, file: &str, tag: &str) -> (String, Engine, std::path::PathBuf) {
    let d = tmp_dir(tag);
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quoted(&d)));
    run(&mut e, src_before);
    let text = std::fs::read_to_string(d.join(file)).unwrap();
    (text, e, d)
}

#[test]
fn file_layout_doc_example() {
    // matlabFunction doc: function r = myfile(x,y,z) / %MYFILE / %    R = MYFILE(X,Y,Z)
    let (text, _, _) = file_text(
        "syms x y z; r = x + y/2 + z^2; h = matlabFunction(r, 'File', 'myfile');",
        "myfile.m",
        "layout",
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "function r = myfile(x,y,z)");
    assert_eq!(lines[1], "%MYFILE");
    assert_eq!(lines[2], "%    R = MYFILE(X,Y,Z)");
    assert_eq!(lines[3], "");
    assert!(lines[4].starts_with("%    This function was generated by"));
    assert!(lines[5].starts_with("%    "));
    assert_eq!(lines[6], "");
    // Terms follow the display order (z^2 + x + y/2); the doc prints x+y./2+z.^2.
    assert_eq!(lines[7], "r = z.^2+x+y./2.0;");
    assert_eq!(lines[8], "end");
    assert_eq!(lines.len(), 9);
}

#[test]
fn file_handle_is_named_and_runs() {
    let (_, mut e, _) = file_text(
        "syms x y z; r = x + y/2 + z^2; h = matlabFunction(r, 'File', 'myfile2');",
        "myfile2.m",
        "named",
    );
    let out = run(
        &mut e,
        "disp(func2str(h)); v = h([1 2], [2 4], [3 0]); assert(max(abs(v - [11 4])) < 1e-14); w = myfile2(1, 1, 1); assert(w == 2.5);",
    );
    assert_eq!(out.trim(), "myfile2");
}

#[test]
fn file_with_m_extension() {
    let (text, _, _) = file_text(
        "syms x; h = matlabFunction(x^2, 'File', 'sq.m');",
        "sq.m",
        "ext",
    );
    assert!(text.starts_with("function out1 = sq(x)\n"), "{text}");
}

#[test]
fn file_default_output_name_for_expression() {
    let (text, _, _) = file_text(
        "syms x; h = matlabFunction(x^2 + 1, 'File', 'expr1');",
        "expr1.m",
        "outname",
    );
    assert!(text.contains("out1 = x.^2+1.0;"), "{text}");
}

#[test]
fn file_outputs_option_and_two_bodies() {
    // matlabFunction doc: 'Outputs',{'name1','name2'} -> function [name1,name2] = new_function(x,y,z)
    let (text, mut e, _) = file_text(
        "syms x y z; r = x^2 + y^2 + z^2; q = x^2 - y^2 - z^2; h = matlabFunction(r, q, 'File', 'new_function', 'Outputs', {'name1', 'name2'});",
        "new_function.m",
        "outputs",
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "function [name1,name2] = new_function(x,y,z)");
    assert_eq!(lines[2], "%    [NAME1,NAME2] = NEW_FUNCTION(X,Y,Z)");
    assert!(text.contains("\nname1 = "), "{text}");
    assert!(text.contains("\nname2 = "), "{text}");
    run(
        &mut e,
        "[a, b] = new_function(1, 2, 3); assert(a == 14); assert(b == -12);",
    );
}

#[test]
fn file_default_outputs_take_variable_names() {
    let (text, _, _) = file_text(
        "syms x y; r = x + y; q = x - y; h = matlabFunction(r, q, 'File', 'rq');",
        "rq.m",
        "inputname",
    );
    assert!(text.starts_with("function [r,q] = rq(x,y)\n"), "{text}");
}

#[test]
fn file_vars_vector_prelude() {
    // matlabFunction doc 'Vars',{t,[x y z]}: function r = myfile(t,in2), x = in2(:,1); ...
    let (text, mut e, _) = file_text(
        "syms x y z t; r = (x + y/2 + z^2)*t; h = matlabFunction(r, 'File', 'myfile3', 'Vars', {t, [x y z]});",
        "myfile3.m",
        "prelude",
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "function r = myfile3(t,in2)");
    assert_eq!(lines[2], "%    R = MYFILE3(T,IN2)");
    assert_eq!(lines[7], "x = in2(:,1);");
    assert_eq!(lines[8], "y = in2(:,2);");
    assert_eq!(lines[9], "z = in2(:,3);");
    assert!(lines[10].starts_with("r = "), "{text}");
    run(
        &mut e,
        "v = myfile3(2, [1 2 3]); assert(abs(v - 22) < 1e-13);",
    );
}

#[test]
fn file_bad_name_errors() {
    let d = tmp_dir("badname");
    fails(
        &format!(
            "syms x; h = matlabFunction(x, 'File', '{}');",
            quoted(&d.join("1bad.m"))
        ),
        "Invalid function name",
    );
}

// ---- Derive script shapes (varfem, optimtraj)

#[test]
fn derive_varfem_shape() {
    // varfem-style Derive: energy W(u1,u2) -> gradient and Hessian files with 'Vars',{[u1 u2], k}.
    let (text, mut e, _) = file_text(
        "syms u1 u2 k real; W = k/2*(u1 - u2)^2 + u1^4/4; g = jacobian(W, [u1 u2]).'; H = jacobian(g, [u1 u2]); matlabFunction(W, g, H, 'File', 'varfemEnergy', 'Vars', {[u1 u2], k}, 'Outputs', {'W', 'g', 'H'});",
        "varfemEnergy.m",
        "varfem",
    );
    assert!(
        text.starts_with("function [W,g,H] = varfemEnergy(in1,k)\n"),
        "{text}"
    );
    assert!(
        text.contains("\nu1 = in1(:,1);\nu2 = in1(:,2);\n"),
        "{text}"
    );
    // W = 2/2*(1-3)^2 + 1/4 = 4.25; g = [k*(u1-u2) + u1^3; -k*(u1-u2)] = [-3; 4];
    // H = [k + 3*u1^2, -k; -k, k] = [5 -2; -2 2].
    run(
        &mut e,
        "[W, g, H] = varfemEnergy([1 3], 2); assert(abs(W - 4.25) < 1e-14); assert(isequal(g, [-3; 4])); assert(isequal(H, [5 -2; -2 2]));",
    );
}

#[test]
fn derive_optimtraj_shape() {
    // optimtraj-style Derive: cart-pole-like dynamics dx = f(x, u), Jacobians A = df/dx, B = df/du.
    let (text, mut e, _) = file_text(
        "syms q dq u m l g real; ddq = (u - m*g*l*sin(q))/(m*l^2); f = [dq; ddq]; A = jacobian(f, [q dq]); B = jacobian(f, u); matlabFunction(f, A, B, 'File', 'autoGen_dyn', 'Vars', {q, dq, u, [m l g]}, 'Outputs', {'dx', 'A', 'B'});",
        "autoGen_dyn.m",
        "optimtraj",
    );
    assert!(
        text.starts_with("function [dx,A,B] = autoGen_dyn(q,dq,u,in4)\n"),
        "{text}"
    );
    assert!(
        text.contains("\nm = in4(:,1);\nl = in4(:,2);\ng = in4(:,3);\n"),
        "{text}"
    );
    // q = pi/2, dq = 0.5, u = 3, m = 2, l = 1, g = 9.81: ddq = (3 - 19.62)/2 = -8.31,
    // A = [0 1; -g*cos(q)/l 0] = [0 1; ~0 0], B = [0; 1/(m*l^2)] = [0; 0.5].
    run(
        &mut e,
        "[dx, A, B] = autoGen_dyn(pi/2, 0.5, 3, [2 1 9.81]); assert(max(abs(dx - [0.5; -8.31])) < 1e-12); assert(max(max(abs(A - [0 1; 0 0]))) < 1e-12); assert(max(abs(B - [0; 0.5])) < 1e-14);",
    );
}

#[test]
fn derive_anonymous_jacobian_vs_sym() {
    ok(
        "syms x y; F = [x^2*y; 5*x + sin(y)]; J = jacobian(F, [x y]); h = matlabFunction(J, 'Vars', {[x y]}); P = [1 2; -0.5 0.25; 3 -1]; for k = 1:3; v = h(P(k, :)); w = double(subs(J, [x y], P(k, :))); assert(max(abs(v(:) - w(:))) < 1e-13); end",
    );
}

// ---- equationsToMatrix

#[test]
fn equations_to_matrix_doc_example() {
    // equationsToMatrix doc: x + y - 2z = 0, x + y + z = 1, 2y - z = -5 -> A = [1 1 -2; 1 1 1; 0 2 -1], b = [0; 1; -5]
    ok(
        "syms x y z; eqns = [x + y - 2*z == 0, x + y + z == 1, 2*y - z == -5]; [A, b] = equationsToMatrix(eqns, [x y z]); assert(isequal(A, sym([1 1 -2; 1 1 1; 0 2 -1]))); assert(isequal(b, sym([0; 1; -5])));",
    );
}

#[test]
fn equations_to_matrix_a_only() {
    ok(
        "syms x y; A = equationsToMatrix([x + 2*y == 3, 4*x - y == 1], [x y]); assert(isequal(A, sym([1 2; 4 -1])));",
    );
}

#[test]
fn equations_to_matrix_default_vars() {
    ok(
        "syms a b; [A, r] = equationsToMatrix([2*a + 3*b == 7, a - b == 1]); assert(isequal(A, sym([2 3; 1 -1]))); assert(isequal(r, sym([7; 1])));",
    );
}

#[test]
fn equations_to_matrix_expressions_mean_zero() {
    ok(
        "syms x y; [A, b] = equationsToMatrix([x + y - 4, x - y], [x y]); assert(isequal(A, sym([1 1; 1 -1]))); assert(isequal(b, sym([4; 0])));",
    );
}

#[test]
fn equations_to_matrix_symbolic_coefficients() {
    ok(
        "syms x y c; [A, b] = equationsToMatrix([c*x + y == c^2, x == 2*y], [x y]); assert(isequal(A, [c, sym(1); sym(1), sym(-2)])); assert(isequal(b, [c^2; sym(0)]));",
    );
}

#[test]
fn equations_to_matrix_solves() {
    ok(
        "syms x y z; [A, b] = equationsToMatrix([x + y - 2*z == 0, x + y + z == 1, 2*y - z == -5], [x y z]); s = double(A) \\ double(b); assert(max(abs(s - [3; -7/3; 1/3])) < 1e-12);",
    );
}

#[test]
fn equations_to_matrix_nonlinear_errors() {
    fails(
        "syms x y; [A, b] = equationsToMatrix([x^2 + y == 1, x - y == 0], [x y]);",
        "does not seem to be linear",
    );
    fails(
        "syms x y; [A, b] = equationsToMatrix([x*y == 1, x == 0], [x y]);",
        "does not seem to be linear",
    );
}

#[test]
fn equations_to_matrix_zero_derivative_nonlinear_errors() {
    fails(
        "syms x; [A, b] = equationsToMatrix(x + floor(x) == 3, x);",
        "does not seem to be linear",
    );
    fails(
        "syms x; [A, b] = equationsToMatrix(mod(x, 3) == 1, x);",
        "does not seem to be linear",
    );
    fails(
        "syms x y; [A, b] = equationsToMatrix([ceil(x) + y == 1, x - y == 0], [x y]);",
        "does not seem to be linear",
    );
    ok(
        "syms x y c; [A, b] = equationsToMatrix([floor(c)*x + y == sin(c), x == 2], [x y]); assert(isequal(A, [floor(c), sym(1); sym(1), sym(0)])); assert(isequal(b, [sin(c); sym(2)]));",
    );
}

// ---- fplot on sym

#[test]
fn fplot_sym_expression() {
    ok("syms x; fplot(sin(x)); fplot(x^2, [-2 2]); close all");
}

#[test]
fn fplot_symfun() {
    ok("syms f(t); f(t) = t^3 - t; fplot(f, [-1 1]); close all");
}

#[test]
fn fplot_sym_line_spec_and_handle() {
    ok("syms x; p = fplot(exp(-x^2), [-3 3], 'r--'); close all");
}

#[test]
fn fplot_sym_constant() {
    ok("fplot(sym(2), [0 1]); close all");
}

#[test]
fn s2fb_fplot_sym_array_one_curve_per_element() {
    // MATLAB fplot doc: fplot([f1 f2 ...]) plots each element; hold state is restored.
    let mut e = Engine::default();
    let got = run(
        &mut e,
        "syms x; p = fplot([sin(x) 2 x^2], [0 1]); disp(numel(p)); disp(ishold); \
         c = get(gca, 'Children'); disp(numel(c));",
    );
    assert_eq!(
        got.split_whitespace().collect::<Vec<_>>(),
        ["3", "0", "3"],
        "{got}"
    );
    // Each curve spans the interval [0, 1]; endpoint values are SymPy [sin(1), 2, 1]
    // (tool/refs/symbolic/stage2_fix_b.py), rel 1e-12.
    let want = [0.8414709848078965_f64, 2.0, 1.0];
    let start = [0.0_f64, 2.0, 0.0];
    for (k, (w, s0)) in want.iter().zip(start).enumerate() {
        let i = k + 1;
        let got = run(
            &mut e,
            &format!(
                "xd = get(p({i}), 'XData'); yd = get(p({i}), 'YData'); \
                 fprintf('%.17g %.17g %.17g %.17g %.17g %.17g %d\\n', xd(1), xd(end), min(xd), max(xd), yd(1), yd(end), numel(xd));"
            ),
        );
        let v: Vec<f64> = got
            .split_whitespace()
            .map(|t| t.parse().unwrap_or_else(|_| panic!("{got}")))
            .collect();
        assert_eq!(v.len(), 7, "{got}");
        assert_eq!(
            (v[0], v[1], v[2], v[3]),
            (0.0, 1.0, 0.0, 1.0),
            "curve {i}: {got}"
        );
        assert!((v[4] - s0).abs() <= 1e-12, "curve {i} start: {got}");
        assert!((v[5] - w).abs() <= 1e-12 * w.abs(), "curve {i} end: {got}");
        assert!(v[6] >= 2.0, "curve {i}: {got}");
    }
    run(&mut e, "close all");
}

#[test]
fn fplot_sym_hex_colour_name_value() {
    // MATLAB R2019a+: Color accepts '#RRGGBB' and '#RGB'.
    ok(
        "syms x; f(x) = 2*x + 1; fplot(f(x), Color='#0000ff', LineWidth=1); \
        fplot(x, 'Color', '#f00'); close all",
    );
}

#[test]
fn fplot_numeric_handle_unchanged() {
    ok("fplot(@(x) x.^2, [0 1]); close all");
}

// ---- name clashes: numeric meaning unchanged

#[test]
fn numeric_diff_unchanged() {
    ok(
        "assert(isequal(diff([1 4 9 16]), [3 5 7])); assert(isequal(diff([1 4 9 16], 2), [2 2])); assert(isequal(diff([1 2; 4 8]), [3 6]));",
    );
}

#[test]
fn numeric_gradient_unchanged() {
    ok(
        "assert(isequal(gradient([1 4 9 16]), [3 4 6 7])); [gx, gy] = gradient([1 2 4; 2 4 8]); assert(isequal(gx, [1 1.5 2; 2 3 4])); assert(isequal(gy, [1 2 4; 1 2 4]));",
    );
}

#[test]
fn sym_diff_and_gradient_go_to_crate() {
    ok(
        "syms x y; assert(isequal(diff(x^3), 3*x^2)); assert(isequal(gradient(x^2*y, [x y]), [2*x*y; x^2]));",
    );
}

#[test]
fn s2fb_series_sym_goes_to_crate_not_lti() {
    // A sym argument never reaches control-LTI series. SymPy series(exp(x), x, 0, 6).removeO() =
    // x^5/120 + x^4/24 + x^3/6 + x^2/2 + x + 1 (tool/refs/symbolic/stage2_fix_b.py).
    let mut e = Engine::default();
    let got = run(
        &mut e,
        "syms x; s = series(exp(x), x); disp(class(s)); \
         disp(isequal(expand(s - (1 + x + x^2/2 + x^3/6 + x^4/24 + x^5/120)), sym(0)));",
    );
    assert_eq!(
        got.split_whitespace().collect::<Vec<_>>(),
        ["sym", "1"],
        "{got}"
    );
}

#[test]
fn s2fb_matlab_function_placeholder_keeps_user_symbol() {
    // `zmc0z_` is the first constant placeholder name: the input must stay the user's variable.
    // SymPy: 0 + 2^60 = 1152921504606846976 (exact in double), not 2^61.
    let mut e = Engine::default();
    let got = run(
        &mut e,
        "syms zmc0z_; h = matlabFunction(zmc0z_ + sym(2)^60); disp(isequal(h(0), 2^60)); \
         disp(h(2^50) - 2^60 == 2^50); disp(func2str(h));",
    );
    assert_eq!(
        got.split_whitespace().collect::<Vec<_>>(),
        ["1", "1", "@(zmc0z_)zmc0z_+1.152921504606847e+18"],
        "{got}"
    );
}

#[test]
fn s2fb_matlab_function_big_rational_is_finite() {
    // SymPy float(Rational(10^350 + 1, 10^350 + 3)) = 1.0, not Inf/Inf = NaN.
    let mut e = Engine::default();
    let got = run(
        &mut e,
        "N = sym(10)^350; h = matlabFunction((N + 1)/(N + 3)); disp(isequal(h(), 1)); \
         syms x; g = matlabFunction(x*(N + 1)/(N + 3)); disp(isequal(g(2), 2)); disp(func2str(h));",
    );
    assert_eq!(
        got.split_whitespace().collect::<Vec<_>>(),
        ["1", "1", "@()1.0"],
        "{got}"
    );
}

#[test]
fn s2fb_typed_and_logical_targets_take_sym_values() {
    // MATLAB indexed assignment keeps the left side's class (Indexed Assignment doc page):
    // the sym right side converts through double, then follows the double rules (a logical
    // target stays logical, nonzero = true, as `t(2) = 5` does).
    ok(
        "a = single([1 2]); a(2) = sym(5); assert(isa(a, 'single')); assert(isequal(a, single([1 5]))); \
         a(1, 1) = sym(1)/4; assert(isa(a, 'single') && a(1) == single(0.25)); \
         b = int8([1 2]); b(2) = sym(300); assert(isa(b, 'int8') && isequal(b, int8([1 127]))); \
         c = uint8([1 2]); c(1) = sym(7)/2; assert(isa(c, 'uint8') && isequal(c, uint8([4 2]))); \
         d = int16([1 2 3]); d([1 3]) = [sym(-4) sym(9)]; assert(isa(d, 'int16') && isequal(d, int16([-4 2 9]))); \
         u = uint64([1 2]); u(2) = sym(5); assert(isa(u, 'uint64') && isequal(u, uint64([1 5]))); \
         t = [true false]; t(2) = sym(5); assert(isa(t, 'logical') && isequal(t, [true true])); \
         t(1) = sym(0); assert(isa(t, 'logical') && isequal(t, [false true]));",
    );
    fails("syms y; a = single([1 2]); a(2) = y;", "convert");
}

#[test]
fn series_lti_unchanged() {
    ok(
        "s1 = tf(1, [1 1]); s2 = tf(2, [1 3]); s = series(s1, s2); [n, d] = tfdata(s, 'v'); assert(max(abs(n - [0 0 2])) < 1e-12); assert(max(abs(d - [1 4 3])) < 1e-12);",
    );
}

// ---- o1 stage 3: odeToVectorField + matlabFunction + ode45 and dsolve engine integration

#[test]
fn o1_van_der_pol_ode45() {
    // MathWorks odeToVectorField doc example (van der Pol, mu = 1, y(0) = 2, y'(0) = 0, t in [0 20]).
    // SciPy DOP853 / Radau (rtol=1e-13, atol=1e-15) via tool/ref-python.sh:
    // y(20) = 2.008149762174942, y'(20) = -0.042508875273228.
    let mut e = Engine::default();
    let got = run(
        &mut e,
        "syms y(t); \
         [V, S] = odeToVectorField(diff(y, 2) == (1 - y^2)*diff(y) - y); \
         assert(isequal(size(V), [2 1])); \
         assert(isequal(size(S), [2 1])); \
         M = matlabFunction(V, 'vars', {'t', 'Y'}); \
         assert(isa(M, 'function_handle')); \
         [ts, ys] = ode45(M, [0 20], [2 0]); \
         opts = odeset('RelTol', 1e-9, 'AbsTol', 1e-11); \
         [t2, y2] = ode45(M, [0 20], [2 0], opts); \
         fprintf('%.12f %.12f %.12f %.12f\\n', ts(end), ys(end, 1), y2(end, 1), y2(end, 2));",
    );
    let vals: Vec<f64> = got
        .split_whitespace()
        .map(|s| s.parse().unwrap_or_else(|_| panic!("bad output: {got}")))
        .collect();
    assert_eq!(vals.len(), 4, "{got}");
    assert!((vals[0] - 20.0).abs() < 1e-12, "t_end={}", vals[0]);
    // Default ode45 tolerance (RelTol=1e-3, AbsTol=1e-6) over 3 limit cycles
    assert!(
        (vals[1] - 2.008149762174942).abs() < 2e-2,
        "default y(20) = {}",
        vals[1]
    );
    // Tight tolerance (1e-9, 1e-11)
    assert!(
        (vals[2] - 2.008149762174942).abs() < 1e-7,
        "tight y(20) = {}",
        vals[2]
    );
    assert!(
        (vals[3] - (-0.042508875273228)).abs() < 1e-7,
        "tight y'(20) = {}",
        vals[3]
    );
}

#[test]
fn o1_dsolve_symfun_dy_and_system() {
    // Engine-level dsolve with symfun `Dy = diff(y); Dy(0) == 0`, struct output, and `[u, v]` output.
    ok("syms y(t); \
         Dy = diff(y); \
         sol = dsolve(diff(y, t, 2) == cos(2*t) - y, [y(0) == 1, Dy(0) == 0]); \
         assert(isequal(simplify(sol - ((4*cos(t))/3 - cos(2*t)/3)), sym(0))); \
         syms u(t) v(t); \
         odes = [diff(u) == 3*u + 4*v; diff(v) == -4*u + 3*v]; \
         conds = [u(0) == 0, v(0) == 1]; \
         S = dsolve(odes, conds); \
         assert(isstruct(S)); \
         assert(isequal(simplify(S.u - exp(3*t)*sin(4*t)), sym(0))); \
         assert(isequal(simplify(S.v - exp(3*t)*cos(4*t)), sym(0))); \
         [uSol, vSol] = dsolve(odes, conds); \
         assert(isequal(simplify(uSol - exp(3*t)*sin(4*t)), sym(0))); \
         assert(isequal(simplify(vSol - exp(3*t)*cos(4*t)), sym(0)));");
}
