//! Symbolic stage 5 engine integration (piece p5): `latex`, `mathml`, `texlabel` (both `sym`
//! and plain text/`'literal'`), `matlabFunction(..., 'Optimize', true|false)` CSE and `g1`
//! validation fixes, `sympref('FloatingPointOutput')` / `sympref('AbbreviateOutput')` display
//! wiring (`disp`, echo, `display`, `char`, `string`, `pretty`), and `pretty` 2-D `piecewise`
//! + `#1` abbreviation output through the interpreter.
//!
//! Reference sources (clean room, never MATLAB):
//! - SymPy 1.14 (`tool/ref-python.sh`) for all numeric CSE evaluation values and structural checks.
//! - Public MathWorks doc pages (`sym/latex`, `sym/mathml`, `texlabel`, `matlabFunction`,
//!   `sympref`, `pretty`, `piecewise`) for printed shapes and option semantics.

#![allow(clippy::excessive_precision)]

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

fn eval_text(src: &str) -> String {
    let mut e = Engine::default();
    let out = run(&mut e, &format!("r_tmp = ({src}); disp(r_tmp)"));
    out.trim_end_matches('\n').to_owned()
}

fn assert_close(actual: f64, expected: f64, rel_tol: f64, label: &str) {
    let scale = expected.abs().max(1.0);
    assert!(
        (actual - expected).abs() <= rel_tol * scale,
        "{label}: actual={actual:.16e}, expected={expected:.16e}"
    );
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let base = std::env::var_os("CARGO_TARGET_TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("sym_display_opt_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn quoted(p: &std::path::Path) -> String {
    p.display().to_string().replace('\'', "''")
}

fn file_text(src_before: &str, file: &str, tag: &str) -> (String, Engine, std::path::PathBuf) {
    let d = tmp_dir(tag);
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quoted(&d)));
    run(&mut e, src_before);
    let text = std::fs::read_to_string(d.join(file)).unwrap();
    (text, e, d)
}

// ===========================================================================
// 1. latex(s) through the engine
// ===========================================================================

#[test]
fn sym4_p5_latex_scalar_and_class() {
    // Public MathWorks `sym/latex` doc: returns char vector, \frac for quotients, \sqrt for roots.
    ok("syms x; \
        L = latex(x^2 + 1/x); \
        assert(ischar(L)); \
        assert(contains(L, 'x^{2}')); \
        assert(contains(L, '\\frac{1}{x}')); \
        S = latex(sqrt(x + 1)); \
        assert(contains(S, '\\sqrt{x + 1}'));");
}

#[test]
fn sym4_p5_latex_matrix_and_numeric_sym() {
    // Public MathWorks `sym/latex` doc: matrices formatted with \begin{array}...\end{array}.
    ok("syms a b; \
        M = latex([a, b; 1, 2]); \
        assert(ischar(M)); \
        assert(contains(M, '\\begin{array}{cc}')); \
        assert(contains(M, 'a & b')); \
        assert(contains(M, '1 & 2')); \
        assert(contains(M, '\\end{array}')); \
        N = latex(sym([1/2, 3/4])); \
        assert(contains(N, '\\frac{1}{2}')); \
        assert(contains(N, '\\frac{3}{4}'));");
}

#[test]
fn sym4_p5_latex_piecewise() {
    // Public MathWorks `sym/latex` doc: piecewise uses \begin{cases}...\end{cases}.
    ok("syms x; \
        pw = piecewise(x < 0, -1, x >= 0, x^2); \
        L = latex(pw); \
        assert(ischar(L)); \
        assert(contains(L, '\\begin{cases}')); \
        assert(contains(L, '\\end{cases}')); \
        assert(contains(L, 'x < 0'));");
}

#[test]
fn sym4_p5_latex_gamma_and_erf() {
    // Special functions from stage 4: \Gamma, \mathrm{erf}, \mathrm{erfc}.
    ok("syms x; \
        Lg = latex(gamma(x)); \
        assert(ischar(Lg)); \
        assert(contains(Lg, '\\Gamma')); \
        Le = latex(erf(x) + erfc(x)); \
        assert(contains(Le, 'erf')); \
        assert(contains(Le, 'erfc'));");
}

#[test]
fn sym4_p5_latex_symfun_formats_body() {
    // `latex(f)` on a symfun formats its formula body as a char vector.
    ok("syms f(x, y); f(x, y) = sin(x)/y; \
        Lf = latex(f); \
        Le = latex(formula(f)); \
        assert(ischar(Lf)); \
        assert(strcmp(Lf, Le)); \
        assert(contains(Lf, '\\frac{\\sin'));");
}

#[test]
fn sym4_p5_latex_greek_and_subscripts() {
    // Greek symbols emit \alpha, \beta, etc.
    ok("syms alpha beta; \
        L = latex(sin(alpha) + beta^2); \
        assert(contains(L, '\\alpha')); \
        assert(contains(L, '\\beta'));");
}

// ===========================================================================
// 2. mathml(s) through the engine
// ===========================================================================

#[test]
fn sym4_p5_mathml_scalar_and_class() {
    // Public MathWorks `sym/mathml` doc: Presentation MathML wrapped in <math xmlns=...>.
    ok("syms x; \
        M = mathml(x^2 + 1/x); \
        assert(ischar(M)); \
        assert(strncmp(M, '<math xmlns=''http://www.w3.org/1998/Math/MathML''>', 46)); \
        assert(endsWith(M, '</math>')); \
        assert(contains(M, '<msup>')); \
        assert(contains(M, '<mfrac>'));");
}

#[test]
fn sym4_p5_mathml_matrix_and_numeric_sym() {
    // Matrix Presentation MathML uses <mtable>, <mtr>, <mtd>.
    ok("syms a b; \
        M = mathml([a, b; 1, 2]); \
        assert(ischar(M)); \
        assert(contains(M, '<mtable>')); \
        assert(contains(M, '<mtr>')); \
        assert(contains(M, '<mtd>')); \
        assert(contains(M, '</mtable>')); \
        N = mathml(sym([1/3; 2/5])); \
        assert(contains(N, '<mtable>')); \
        assert(contains(N, '<mfrac>'));");
}

#[test]
fn sym4_p5_mathml_piecewise() {
    // Piecewise Presentation MathML renders a braced <mtable> of branches.
    ok("syms x; \
        pw = piecewise(x < 0, -1, x >= 0, x^2); \
        M = mathml(pw); \
        assert(ischar(M)); \
        assert(contains(M, '<mtable>')); \
        assert(contains(M, '&lt;')); \
        assert(endsWith(M, '</math>'));");
}

#[test]
fn sym4_p5_mathml_relations_xml_escaped() {
    // XML escaping of `<` and `>` inside MathML operators.
    ok("syms x y; \
        M1 = mathml(x < y); \
        M2 = mathml(x > y); \
        M3 = mathml(x == y); \
        assert(contains(M1, '&lt;')); \
        assert(contains(M2, '&gt;')); \
        assert(contains(M3, '<mo>=</mo>'));");
}

#[test]
fn sym4_p5_mathml_symfun_formats_body() {
    // `mathml(f)` on a symfun formats its formula body identically to `mathml(formula(f))`.
    ok("syms f(x); f(x) = sqrt(x) + 1/x; \
        Mf = mathml(f); \
        Me = mathml(formula(f)); \
        assert(ischar(Mf)); \
        assert(strcmp(Mf, Me)); \
        assert(contains(Mf, '<msqrt>'));");
}

// ===========================================================================
// 3. texlabel on sym, symfun, and plain char / string + 'literal'
// ===========================================================================

#[test]
fn sym4_p5_texlabel_plain_char_no_sym() {
    // Works with NO sym argument in the call or workspace.
    let s = eval_text("texlabel('sin(alpha)^2')");
    assert!(s.contains(r"\alpha"), "got: {s}");
    assert!(s.contains("sin"), "got: {s}");
    assert!(s.contains("^{2}") || s.contains("^2"), "got: {s}");
    ok("t = texlabel('lambda12^(3/2)/pi - pi*delta^(2/3)'); \
        assert(ischar(t)); \
        assert(contains(t, '\\lambda')); \
        assert(contains(t, '\\pi')); \
        assert(contains(t, '\\delta'));");
}

#[test]
fn sym4_p5_texlabel_plain_string_scalar_no_sym() {
    // Double-quoted MATLAB string input works without any sym argument.
    ok("t = texlabel(\"cos(theta)^2 + beta_1\"); \
        assert(ischar(t)); \
        assert(contains(t, '\\theta')); \
        assert(contains(t, '\\beta'));");
}

#[test]
fn sym4_p5_texlabel_literal_mode_text() {
    // Public MathWorks `texlabel` doc: 'literal' escapes _, ^, \ and does not convert Greek.
    ok("t1 = texlabel('x_1', 'literal'); \
        assert(strcmp(t1, 'x\\_1')); \
        t2 = texlabel('alpha_1^2', 'literal'); \
        assert(strcmp(t2, 'alpha\\_1\\^2')); \
        t3 = texlabel(\"a\\b_c\", 'literal'); \
        assert(strcmp(t3, 'a\\\\b\\_c'));");
}

#[test]
fn sym4_p5_texlabel_sym_and_symfun() {
    // Works on both sym expressions and symfun values, and with 'literal'.
    ok("syms x alpha; \
        t = texlabel(sin(alpha)^2 + x); \
        assert(ischar(t)); \
        assert(contains(t, '\\alpha')); \
        syms f(t); f(t) = exp(-t^2); \
        tf = texlabel(f); \
        assert(strcmp(tf, texlabel(formula(f)))); \
        tl = texlabel(alpha^2, 'literal'); \
        assert(contains(tl, 'alpha')); \
        assert(contains(tl, '\\^'));");
}

#[test]
fn sym4_p5_texlabel_invalid_second_arg_errors() {
    fails("texlabel('x_1', 'bogus')", "literal");
    fails("syms x; texlabel(x, 'bogus')", "literal");
}

// ===========================================================================
// 4. matlabFunction(..., 'Optimize', true|false) CSE + g1 validation nits
// ===========================================================================

#[test]
fn sym4_p5_matlab_function_optimize_true_vs_false_spec_example() {
    // SymPy 1.14 reference values (tool/ref-python.sh):
    // f = sin(x + y)^2 + cos(sin(x + y)) + 3*sin(x + y)
    let refs: [(f64, f64, f64); 5] = [
        (0.3, 0.7, 3.8988531180901411e+00),
        (-1.2, 0.5, -7.1806678558690040e-01),
        (2.1, -0.4, 4.5056908037113992e+00),
        (0.0, 1.0, 3.8988531180901411e+00),
        (-0.5, -0.8, -1.3916286534099047e+00),
    ];

    let d = tmp_dir("opt_spec");
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quoted(&d)));
    run(
        &mut e,
        "syms x y; \
         f = sin(x + y)^2 + cos(sin(x + y)) + 3*sin(x + y); \
         h_opt = matlabFunction(f, 'File', 'f_opt', 'Optimize', true); \
         h_raw = matlabFunction(f, 'File', 'f_raw', 'Optimize', false);",
    );

    let opt_src = std::fs::read_to_string(d.join("f_opt.m")).unwrap();
    let raw_src = std::fs::read_to_string(d.join("f_raw.m")).unwrap();

    assert!(
        opt_src.contains("t2 = "),
        "optimized file should emit t2 temporary:\n{opt_src}"
    );
    assert!(
        !raw_src.contains("t2 = "),
        "unoptimized file should not emit t2 temporary:\n{raw_src}"
    );
    // Strict reduction in `sin(` calls: 3 in raw -> 1 in optimized.
    let sin_opt = opt_src.matches("sin(").count();
    let sin_raw = raw_src.matches("sin(").count();
    assert!(
        sin_opt < sin_raw,
        "expected fewer sin() calls: opt={sin_opt} raw={sin_raw}\n{opt_src}"
    );

    for (k, &(xv, yv, want)) in refs.iter().enumerate() {
        run(
            &mut e,
            &format!("v_opt = f_opt({xv:?}, {yv:?}); v_raw = f_raw({xv:?}, {yv:?});"),
        );
        let v_opt = e.variables["v_opt"].data()[0];
        let v_raw = e.variables["v_raw"].data()[0];
        assert_close(v_opt, want, 1e-12, &format!("opt pt {k}"));
        assert_close(v_raw, want, 1e-12, &format!("raw pt {k}"));
        assert_close(v_opt, v_raw, 1e-13, &format!("opt vs raw pt {k}"));
    }
}

#[test]
fn sym4_p5_matlab_function_file_default_optimize_is_true() {
    // MathWorks `matlabFunction` doc: default 'Optimize' is true when 'File' is specified.
    let (text, mut e, _) = file_text(
        "syms x y; f = sin(x + y)^2 + cos(sin(x + y)) + 3*sin(x + y); \
         h = matlabFunction(f, 'File', 'f_defopt');",
        "f_defopt.m",
        "defopt",
    );
    assert!(
        text.contains("t2 = "),
        "default File output should optimize:\n{text}"
    );
    run(&mut e, "v = f_defopt(0.3, 0.7);");
    assert_close(
        e.variables["v"].data()[0],
        3.8988531180901411e+00,
        1e-12,
        "defopt",
    );
}

#[test]
fn sym4_p5_matlab_function_optimize_numeric_1_and_0() {
    // Numeric scalar 1 and 0 are accepted as boolean flags for 'Optimize'.
    let d = tmp_dir("opt_num");
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quoted(&d)));
    run(
        &mut e,
        "syms x; f = exp(x)^2 + sin(exp(x)) + 2*exp(x); \
         matlabFunction(f, 'File', 'f_num1', 'Optimize', 1); \
         matlabFunction(f, 'File', 'f_num0', 'Optimize', 0);",
    );
    let s1 = std::fs::read_to_string(d.join("f_num1.m")).unwrap();
    let s0 = std::fs::read_to_string(d.join("f_num0.m")).unwrap();
    assert!(s1.contains("t2 = "), "{s1}");
    assert!(!s0.contains("t2 = "), "{s0}");
    run(&mut e, "assert(abs(f_num1(0.4) - f_num0(0.4)) < 1e-13);");
}

#[test]
fn sym4_p5_matlab_function_optimize_multi_output_and_sympy() {
    // SymPy 1.14 reference values (tool/ref-python.sh):
    // g1 = exp(x*y) + sin(exp(x*y)) + exp(x*y)^2
    // g2 = cos(exp(x*y)) - 2*exp(x*y)
    let refs: [(f64, f64, f64, f64); 5] = [
        (0.2, 0.4, 3.1403002663012272e+00, -1.6981473672585816e+00),
        (-0.5, 1.1, 1.4552909158234206e+00, -3.1576928759215883e-01),
        (0.8, -0.3, 2.1133870267727919e+00, -8.6701900291598899e-01),
        (0.0, 0.0, 2.8414709848078967e+00, -1.4596976941318602e+00),
        (1.0, 0.5, 5.3639684867731416e+00, -3.3752886453472843e+00),
    ];

    let (text, mut e, _) = file_text(
        "syms x y; \
         g1 = exp(x*y) + sin(exp(x*y)) + exp(x*y)^2; \
         g2 = cos(exp(x*y)) - 2*exp(x*y); \
         matlabFunction(g1, g2, 'File', 'f_multi', 'Outputs', {'a', 'b'}, 'Optimize', true);",
        "f_multi.m",
        "opt_multi",
    );
    assert!(text.contains("t2 = "), "{text}");
    assert_eq!(
        text.matches("exp(").count(),
        1,
        "exp(x*y) should be shared:\n{text}"
    );

    for (k, &(xv, yv, w1, w2)) in refs.iter().enumerate() {
        run(&mut e, &format!("[a, b] = f_multi({xv:?}, {yv:?});"));
        assert_close(e.variables["a"].data()[0], w1, 1e-12, &format!("g1 pt {k}"));
        assert_close(e.variables["b"].data()[0], w2, 1e-12, &format!("g2 pt {k}"));
    }
}

#[test]
fn sym4_p5_matlab_function_optimize_preserves_user_t2_variable() {
    // User input named `t2` must NEVER be clobbered by a generated temporary `t2 = ...;`.
    // SymPy 1.14 reference values (tool/ref-python.sh):
    // M = [sin(x+t2)^2 + sin(x+t2), cos(sin(x+t2)); 3*sin(x+t2), sin(x+t2)^3]
    let refs: [(f64, f64, [f64; 4]); 5] = [
        (
            0.3,
            0.4,
            [
                1.0592341157875704,
                1.932653061713073,
                0.7995698475762932,
                0.2673609237660498,
            ],
        ),
        (
            -0.7,
            1.2,
            [
                0.7092743856701331,
                1.438276615812609,
                0.8872600507176527,
                0.11019540730213864,
            ],
        ),
        (
            1.5,
            -0.5,
            [
                1.5495444030814678,
                2.5244129544236893,
                0.6663667453928805,
                0.5958232365909556,
            ],
        ),
        (
            0.0,
            0.8,
            [
                1.2319558520501672,
                2.1520682726985685,
                0.7535464525892831,
                0.3691512730368544,
            ],
        ),
        (
            2.0,
            -1.1,
            [
                1.3969279569740267,
                2.34998072888245,
                0.7085698609495447,
                0.4806502121621549,
            ],
        ),
    ];

    let (text, mut e, _) = file_text(
        "syms x t2; \
         M = [sin(x + t2)^2 + sin(x + t2), cos(sin(x + t2)); 3*sin(x + t2), sin(x + t2)^3]; \
         matlabFunction(M, 'File', 'f_t2safe', 'Vars', [x, t2], 'Optimize', true);",
        "f_t2safe.m",
        "t2safe",
    );
    assert!(
        !text.contains("\nt2 = "),
        "user variable t2 must not be assigned as a temporary:\n{text}"
    );
    assert!(
        text.contains("\nt3 = "),
        "CSE should allocate t3 when t2 is taken:\n{text}"
    );

    for (k, &(xv, t2v, want)) in refs.iter().enumerate() {
        run(&mut e, &format!("R = f_t2safe({xv:?}, {t2v:?});"));
        let got = e.variables["R"].data();
        assert_eq!(got.len(), 4);
        for (j, (&g, &w)) in got.iter().zip(&want).enumerate() {
            assert_close(g, w, 1e-12, &format!("t2safe pt {k} elem {j}"));
        }
    }
}

#[test]
fn sym4_p5_matlab_function_optimize_preserves_output_named_t2() {
    // Output named `t2` must not collide with CSE temporary names.
    let (text, mut e, _) = file_text(
        "syms x y; \
         f = sin(x + y)^2 + cos(sin(x + y)) + 3*sin(x + y); \
         matlabFunction(f, 'File', 'f_out_t2', 'Outputs', 't2', 'Optimize', true);",
        "f_out_t2.m",
        "out_t2",
    );
    assert!(text.starts_with("function t2 = f_out_t2(x,y)\n"), "{text}");
    assert!(
        text.contains("\nt3 = "),
        "CSE should skip output name t2:\n{text}"
    );
    run(&mut e, "v = f_out_t2(0.3, 0.7);");
    assert_close(
        e.variables["v"].data()[0],
        3.8988531180901411e+00,
        1e-12,
        "out_t2",
    );
}

#[test]
fn sym4_p5_matlab_function_optimize_vector_vars_and_vectorized_eval() {
    // Vector 'Vars' prelude + CSE temporaries + vectorized array input.
    let (text, mut e, _) = file_text(
        "syms x y; \
         f = sin(x + y)^2 + cos(sin(x + y)) + 3*sin(x + y); \
         matlabFunction(f, 'File', 'f_vecopt', 'Vars', {[x y]}, 'Optimize', true);",
        "f_vecopt.m",
        "vecopt",
    );
    assert!(text.contains("x = in1(:,1);"), "{text}");
    assert!(text.contains("y = in1(:,2);"), "{text}");
    assert!(text.contains("t2 = "), "{text}");
    run(&mut e, "v = f_vecopt([0.3, 0.7; -1.2, 0.5; 2.1, -0.4]);");
    let got = e.variables["v"].data();
    assert_close(got[0], 3.8988531180901411e+00, 1e-12, "vec 0");
    assert_close(got[1], -7.1806678558690040e-01, 1e-12, "vec 1");
    assert_close(got[2], 4.5056908037113992e+00, 1e-12, "vec 2");
}

#[test]
fn sym4_p5_matlab_function_inline_handle_accepts_optimize_flag() {
    // Inline anonymous handle accepts 'Optimize' true/false and returns @(x,y)... without File.
    ok("syms x y; \
        f = sin(x + y)^2 + 3*sin(x + y); \
        h1 = matlabFunction(f, 'Optimize', true); \
        h2 = matlabFunction(f, 'Optimize', false); \
        assert(isa(h1, 'function_handle')); \
        assert(abs(h1(0.3, 0.7) - h2(0.3, 0.7)) < 1e-14);");
}

#[test]
fn sym4_p5_matlab_function_g1_invalid_scalar_outputs_errors() {
    // g1 leftover F11: scalar 'Outputs' text must be a valid MATLAB identifier.
    let d = tmp_dir("bad_out");
    fails(
        &format!(
            "syms x; matlabFunction(x^2, 'File', '{}', 'Outputs', '1bad');",
            quoted(&d.join("okname.m"))
        ),
        "Invalid output variable name",
    );
    fails(
        &format!(
            "syms x; matlabFunction(x^2, 'File', '{}', 'Outputs', 'a b');",
            quoted(&d.join("okname2.m"))
        ),
        "Invalid output variable name",
    );
}

#[test]
fn sym4_p5_matlab_function_g1_duplicate_vars_and_outputs_errors() {
    // g1 leftover F1/F7/F13: duplicate 'Vars' or 'Outputs' must be rejected.
    fails("syms x; matlabFunction(x^2, 'Vars', [x, x]);", "Duplicate");
    fails(
        "syms x; matlabFunction(x^2, 'Vars', {'x', 'x'});",
        "Duplicate",
    );
    fails(
        "syms x y; matlabFunction(x + y, 'Vars', {x, [x, y]});",
        "Duplicate",
    );
    let d = tmp_dir("dup_out");
    fails(
        &format!(
            "syms x; matlabFunction(x, x^2, 'File', '{}', 'Outputs', {{'r', 'r'}});",
            quoted(&d.join("dupout.m"))
        ),
        "Duplicate",
    );
}

#[test]
fn sym4_p5_matlab_function_invalid_optimize_flag_errors() {
    fails(
        "syms x; matlabFunction(x^2, 'Optimize', 'yes');",
        "Optimize",
    );
    fails("syms x; matlabFunction(x^2, 'Optimize', 2);", "Optimize");
    fails(
        "syms x; matlabFunction(x^2, 'Optimize', [1 0]);",
        "Optimize",
    );
}

// ===========================================================================
// 5. sympref('FloatingPointOutput') & sympref('AbbreviateOutput') display wiring
// ===========================================================================

#[test]
fn sym4_p5_sympref_floating_point_disp_and_exact_arithmetic() {
    // Public MathWorks `sympref('FloatingPointOutput', true)` doc:
    // 1/3 displays as 0.3333, pi as 3.1416, while underlying exact arithmetic is unchanged.
    let out = output(
        "sympref('FloatingPointOutput', true); \
         s = sym(1/3); \
         disp(s); \
         disp(sym(pi)); \
         assert(double(3*s) == 1); \
         assert(isequal(3*s, sym(1))); \
         sympref('default'); \
         disp(s);",
    );
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(lines[0], "0.3333", "disp(sym(1/3)) with FP on: {out:?}");
    assert_eq!(lines[1], "3.1416", "disp(sym(pi)) with FP on: {out:?}");
    assert_eq!(
        lines[2], "1/3",
        "disp(sym(1/3)) restored by default: {out:?}"
    );
}

#[test]
fn sym4_p5_sympref_floating_point_char_and_string() {
    // `char` and `string` reflect FloatingPointOutput and restore on sympref('default').
    ok("sympref('FloatingPointOutput', true); \
        assert(strcmp(char(sym(1/3)), '0.3333')); \
        assert(strcmp(char(sqrt(sym(2))), '1.4142')); \
        assert(string(sym(pi)) == \"3.1416\"); \
        syms x; \
        c = char(x + sym(1/3)); \
        assert(contains(c, '0.3333')); \
        assert(contains(c, 'x')); \
        sympref('default'); \
        assert(strcmp(char(sym(1/3)), '1/3')); \
        assert(string(sym(pi)) == \"pi\");");
}

#[test]
fn sym4_p5_sympref_floating_point_echo_and_display() {
    // Unsuppressed assignment echo and `display(s)` also honor FloatingPointOutput.
    let out = output(
        "sympref('FloatingPointOutput', true); \
         r = sym(1/3)\n\
         display(r);\n\
         sympref('FloatingPointOutput', false); \
         r",
    );
    assert!(
        out.contains("0.3333"),
        "echo/display should show 0.3333: {out:?}"
    );
    assert!(
        out.contains("1/3"),
        "restored echo should show 1/3: {out:?}"
    );
    assert!(
        out.matches("0.3333").count() >= 2,
        "both echo and display(r) should show 0.3333: {out:?}"
    );
}

#[test]
fn sym4_p5_sympref_floating_point_matrix() {
    // FloatingPointOutput applies elementwise to symbolic matrices in disp and char.
    ok("sympref('FloatingPointOutput', true); \
        A = [sym(1/3), sym(pi)/2; sqrt(sym(2)), sym(2/3)]; \
        c = char(A); \
        assert(contains(c, '0.3333')); \
        assert(contains(c, '1.5708')); \
        assert(contains(c, '1.4142')); \
        assert(contains(c, '0.6667')); \
        assert(isequal(3*A(1,1) + 3*A(2,2), sym(3))); \
        sympref('default');");
}

#[test]
fn sym4_p5_sympref_abbreviate_output_long_expr_disp_vs_char() {
    // Long 1-D expression (>500 chars): disp abbreviates with `...` when AbbreviateOutput is true,
    // prints in full when false; char(s) never truncates with `...`.
    let out_abbrev = output(
        "v = sym('x', [1 80]); s = sum(v.^2); \
         assert(sympref('AbbreviateOutput') == true); \
         assert(~contains(char(s), '...')); \
         disp(s);",
    );
    assert!(
        out_abbrev.contains(" ... "),
        "long expr disp should abbreviate when AbbreviateOutput=true: len={}",
        out_abbrev.len()
    );

    let out_full = output(
        "v = sym('x', [1 80]); s = sum(v.^2); \
         sympref('AbbreviateOutput', false); \
         disp(s);",
    );
    assert!(
        !out_full.contains(" ... "),
        "long expr disp should not abbreviate when AbbreviateOutput=false"
    );
    assert!(out_full.len() > out_abbrev.len());
}

#[test]
fn sym4_p5_sympref_abbreviate_output_large_matrix() {
    // Matrix >25 rows: disp abbreviates rows with `...` when AbbreviateOutput=true,
    // shows all 30 rows when AbbreviateOutput=false.
    let out_abbrev = output(
        "A = sym('a', [30 2]); \
         disp(A);",
    );
    assert!(
        out_abbrev.contains("..."),
        "30x2 matrix should abbreviate when AbbreviateOutput=true:\n{out_abbrev}"
    );
    assert!(
        out_abbrev.lines().filter(|l| l.contains('[')).count() < 30,
        "abbreviated matrix should print fewer than 30 rows"
    );

    let out_full = output(
        "A = sym('a', [30 2]); \
         sympref('AbbreviateOutput', false); \
         disp(A);",
    );
    assert!(
        !out_full.contains("..."),
        "30x2 matrix should not abbreviate when AbbreviateOutput=false"
    );
    assert_eq!(
        out_full.lines().filter(|l| l.contains('[')).count(),
        30,
        "unabbreviated matrix should print all 30 rows"
    );
}

#[test]
fn sym4_p5_default_prefs_byte_identical_stage1_4_shapes() {
    // Regression check: default prefs preserve exact stage 1-4 display shapes.
    ok("syms x y; \
        assert(strcmp(char(sym(1/3)), '1/3')); \
        assert(strcmp(char(x^2 + 2*x*y), 'x^2 + 2*x*y')); \
        assert(strcmp(char([x, y; 1, 2]), '[x, y; 1, 2]'));");
    let out = output("syms x; disp(x + 1)");
    assert_eq!(out, "x + 1\n");
}

// ===========================================================================
// 6. pretty(piecewise(...)) and pretty #1 abbreviation through the engine
// ===========================================================================

#[test]
fn sym4_p5_pretty_piecewise_2d_brace_layout() {
    // Public MathWorks `pretty(piecewise(...))` doc: 2-D left brace `/` `|` `\` with `if`.
    let out = output(
        "syms x; \
         pw = piecewise(x < 0, -1, x >= 0, x^2); \
         pretty(pw);",
    );
    assert!(
        out.contains("if"),
        "pretty(piecewise) should contain 'if':\n{out}"
    );
    assert!(
        out.contains('/') && out.contains('\\'),
        "pretty(piecewise) should draw 2-D brace:\n{out}"
    );
    assert!(
        out.contains("x < 0"),
        "pretty(piecewise) should show condition:\n{out}"
    );
}

#[test]
fn sym4_p5_pretty_wide_expr_abbreviates_with_hash1_where() {
    // Wide repeated subexpression (>80 columns) triggers `#1` abbreviation and `where` legend.
    let out_abbrev = output(
        "syms x y z; \
         big = sin(x^2 + y^2 + z^2 + x*y + y*z + x*z); \
         expr = big^3 + big^2 + 5*big + cos(big) + exp(big); \
         pretty(expr);",
    );
    assert!(
        out_abbrev.contains("#1"),
        "wide expr pretty should emit #1 abbreviation:\n{out_abbrev}"
    );
    assert!(
        out_abbrev.contains("where"),
        "wide expr pretty should emit 'where' legend:\n{out_abbrev}"
    );
    assert!(
        out_abbrev.contains("#1 =="),
        "wide expr pretty legend should define '#1 ==':\n{out_abbrev}"
    );

    // Turning AbbreviateOutput off disables `#1` abbreviation in pretty().
    let out_full = output(
        "syms x y z; \
         big = sin(x^2 + y^2 + z^2 + x*y + y*z + x*z); \
         expr = big^3 + big^2 + 5*big + cos(big) + exp(big); \
         sympref('AbbreviateOutput', false); \
         pretty(expr);",
    );
    assert!(
        !out_full.contains("#1"),
        "AbbreviateOutput=false should disable #1 in pretty:\n{out_full}"
    );
}

#[test]
fn sym4_p5_pretty_honors_floating_point_output() {
    // `pretty(s)` honors `sympref('FloatingPointOutput', true)` and restores on `'default'`.
    let out_fp = output(
        "sympref('FloatingPointOutput', true); \
         pretty(sym(1/3));",
    );
    assert!(
        out_fp.contains("0.3333"),
        "pretty with FloatingPointOutput=true should show 0.3333:\n{out_fp}"
    );

    let out_exact = output(
        "sympref('FloatingPointOutput', true); \
         sympref('default'); \
         pretty(sym(1/3));",
    );
    assert!(
        out_exact.contains('1') && out_exact.contains('3') && !out_exact.contains("0.3333"),
        "pretty after sympref('default') should restore exact fraction:\n{out_exact}"
    );
}
