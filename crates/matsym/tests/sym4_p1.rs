//! Integration tests for symbolic stage 5 piece p1: `latex`, `mathml`, `texlabel`.
//!
//! Expected LaTeX / MathML / TeX shapes come from:
//! - Public MathWorks documentation pages for `sym/latex`, `sym/mathml`, and `texlabel`.
//! - SymPy 1.14 LaTeX and Presentation MathML reference outputs (`tool/refs/symbolic/sym4_p1_refs.py`).
//! - W3C Presentation MathML 3.0 arity & XML 1.0 well-formedness rules.

use std::sync::atomic::Ordering;

use matsym::funcs::call;
use matsym::{Arg, Context, Expr, Func, SymArray, SymError, eval_str, eval_str_value};

fn eval_text(code: &str) -> String {
    let mut ctx = Context::default();
    match eval_str_value(code, &mut ctx).unwrap_or_else(|e| panic!("eval `{code}` failed: {e}")) {
        Arg::Text(s) => s,
        other => panic!("expected Arg::Text from `{code}`, got {other:?}"),
    }
}

fn call_text(name: &str, args: &[Arg], ctx: &mut Context) -> String {
    let out = call(name, args, 1, ctx)
        .unwrap_or_else(|| panic!("builtin `{name}` not registered"))
        .unwrap_or_else(|e| panic!("`{name}` failed: {e}"));
    match out.into_iter().next() {
        Some(Arg::Text(s)) => s,
        other => panic!("expected Arg::Text from `{name}`, got {other:?}"),
    }
}

fn call_err(name: &str, args: &[Arg], ctx: &mut Context) -> SymError {
    call(name, args, 1, ctx)
        .unwrap_or_else(|| panic!("builtin `{name}` not registered"))
        .expect_err(&format!("expected `{name}` to fail"))
}

fn latex_of(expr_src: &str) -> String {
    let mut ctx = Context::default();
    let s = eval_str(expr_src, &mut ctx).unwrap_or_else(|e| panic!("parse `{expr_src}`: {e}"));
    call_text("latex", &[Arg::Sym(s)], &mut ctx)
}

fn mathml_of(expr_src: &str) -> String {
    let mut ctx = Context::default();
    let s = eval_str(expr_src, &mut ctx).unwrap_or_else(|e| panic!("parse `{expr_src}`: {e}"));
    let m = call_text("mathml", &[Arg::Sym(s)], &mut ctx);
    assert_valid_mathml_xml(&m);
    m
}

fn texlabel_sym_of(expr_src: &str) -> String {
    let mut ctx = Context::default();
    let s = eval_str(expr_src, &mut ctx).unwrap_or_else(|e| panic!("parse `{expr_src}`: {e}"));
    call_text("texlabel", &[Arg::Sym(s)], &mut ctx)
}

fn texlabel_text_of(text: &str) -> String {
    let mut ctx = Context::default();
    call_text("texlabel", &[Arg::Text(text.to_string())], &mut ctx)
}

fn texlabel_text_literal(text: &str) -> String {
    let mut ctx = Context::default();
    call_text(
        "texlabel",
        &[
            Arg::Text(text.to_string()),
            Arg::Text("literal".to_string()),
        ],
        &mut ctx,
    )
}

/// Strict XML 1.0 + Presentation MathML validator:
/// - Root element is `<math xmlns='http://www.w3.org/1998/Math/MathML'>...</math>`.
/// - Every open/close tag balances; no stray `<` or `>` in character data.
/// - Every `&...;` entity is a predefined XML 1.0 entity (`lt`, `gt`, `amp`, `quot`, `apos`)
///   or a numeric character reference (`&#...;` / `&#x...;`), ensuring `ET.fromstring` succeeds.
/// - Presentation MathML child-count invariants hold (`mfrac`/`msup`/`msub`/`mroot`/`mover`/`munder`
///   have 2 child elements; `msubsup`/`munderover` have 3 child elements).
fn assert_valid_mathml_xml(xml: &str) {
    assert!(
        xml.starts_with("<math xmlns='http://www.w3.org/1998/Math/MathML'>")
            && xml.ends_with("</math>"),
        "missing <math> wrapper: {xml}"
    );
    let bytes = xml.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<(String, usize)> = Vec::new(); // (tag_name, child_element_count)
    let mut roots = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            let end = xml[i + 1..]
                .find('>')
                .map(|off| i + 1 + off)
                .unwrap_or_else(|| panic!("unclosed `<` in MathML: {xml}"));
            let inner = &xml[i + 1..end];
            assert!(!inner.is_empty(), "empty tag `<>` in MathML: {xml}");
            if let Some(close_name) = inner.strip_prefix('/') {
                let close_name = close_name.trim();
                let (open_name, children) = stack
                    .pop()
                    .unwrap_or_else(|| panic!("extra closing </{close_name}> in MathML: {xml}"));
                assert_eq!(
                    open_name, close_name,
                    "mismatched tags <{open_name}> vs </{close_name}> in MathML: {xml}"
                );
                match open_name.as_str() {
                    "mfrac" | "msup" | "msub" | "mroot" | "mover" | "munder" => {
                        assert_eq!(
                            children, 2,
                            "<{open_name}> must have 2 child elements, got {children} in: {xml}"
                        );
                    }
                    "msubsup" | "munderover" => {
                        assert_eq!(
                            children, 3,
                            "<{open_name}> must have 3 child elements, got {children} in: {xml}"
                        );
                    }
                    _ => {}
                }
            } else {
                let self_closing = inner.ends_with('/');
                let body = inner.strip_suffix('/').unwrap_or(inner).trim();
                let name = body
                    .split_whitespace()
                    .next()
                    .unwrap_or_else(|| panic!("missing tag name in <{inner}>: {xml}"));
                if let Some(parent) = stack.last_mut() {
                    parent.1 += 1;
                } else {
                    roots += 1;
                }
                if !self_closing {
                    stack.push((name.to_string(), 0));
                }
            }
            i = end + 1;
        } else {
            let next_lt = xml[i..].find('<').map_or(bytes.len(), |off| i + off);
            let text = &xml[i..next_lt];
            assert!(
                !text.contains('>'),
                "unescaped `>` in text node `{text}` of MathML: {xml}"
            );
            // Validate every `&` entity reference in text nodes
            let mut pos = 0usize;
            while let Some(amp) = text[pos..].find('&') {
                let abs = pos + amp;
                let semi = text[abs + 1..]
                    .find(';')
                    .map(|off| abs + 1 + off)
                    .unwrap_or_else(|| panic!("unterminated `&` in `{text}` of MathML: {xml}"));
                let ent = &text[abs + 1..semi];
                let valid = matches!(ent, "lt" | "gt" | "amp" | "quot" | "apos")
                    || ent
                        .strip_prefix("#x")
                        .is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()))
                    || ent
                        .strip_prefix('#')
                        .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
                assert!(
                    valid,
                    "non-XML entity `&{ent};` in MathML (would fail ET.fromstring): {xml}"
                );
                pos = semi + 1;
            }
            i = next_lt;
        }
    }
    assert!(stack.is_empty(), "unclosed tags {stack:?} in MathML: {xml}");
    assert_eq!(roots, 1, "expected 1 root element, got {roots} in: {xml}");
}

// ===========================================================================
// LaTeX tests (33 tests)
// ===========================================================================

#[test]
fn sym4_p1_latex_polynomial() {
    // Source: MathWorks sym/latex doc (`2\,x`) & SymPy ref (`x^{2} + 2 x + 1`)
    assert_eq!(latex_of("x^2 + 2*x + 1"), r"x^{2} + 2\,x + 1");
    assert_eq!(latex_of("x^3 - 3*x + 5"), r"x^{3} - 3\,x + 5");
}

#[test]
fn sym4_p1_latex_negative_leading_reorder() {
    // Source: MATLAB display order (positive term first when mixed)
    assert_eq!(latex_of("1 - x"), "1 - x");
    assert_eq!(latex_of("-x - 1"), "-x - 1");
}

#[test]
fn sym4_p1_latex_rational_and_fraction() {
    // Source: MathWorks sym/latex doc (`\frac{1}{3}`) & SymPy ref
    assert_eq!(latex_of("sym(1)/3"), r"\frac{1}{3}");
    assert_eq!(latex_of("-sym(2)/5"), r"-\frac{2}{5}");
    assert_eq!(latex_of("(2*x)/3"), r"\frac{2\,x}{3}");
    assert_eq!(latex_of("1/(x + 1)"), r"\frac{1}{x + 1}");
    assert_eq!(latex_of("-1/(x + 1)"), r"-\frac{1}{x + 1}");
}

#[test]
fn sym4_p1_latex_nested_fractions() {
    // Source: SymPy / LaTeX nested `\frac` with MATLAB display order (`1/x + 1`)
    assert_eq!(latex_of("1/(1 + 1/x)"), r"\frac{1}{\frac{1}{x} + 1}");
    assert_eq!(latex_of("(x + 1)/(x - 1)"), r"\frac{x + 1}{x - 1}");
}

#[test]
fn sym4_p1_latex_sqrt_and_nth_root() {
    // Source: SymPy ref (`\sqrt{x + 1}`, `\sqrt[3]{x + 1}`) & MathWorks sym/latex doc
    assert_eq!(latex_of("sqrt(x + 1)"), r"\sqrt{x + 1}");
    assert_eq!(latex_of("x^(1/3)"), r"\sqrt[3]{x}");
    assert_eq!(latex_of("(x + 1)^(1/4)"), r"\sqrt[4]{x + 1}");
    assert_eq!(latex_of("x^(-1/2)"), r"\frac{1}{\sqrt{x}}");
    assert_eq!(latex_of("x^(2/3)"), r"x^{\frac{2}{3}}");
}

#[test]
fn sym4_p1_latex_trig_and_inv_trig() {
    // Source: MathWorks sym/latex doc (`{\sin\left(x\right)}^{2}+{\cos\left(x\right)}^{2}`)
    assert_eq!(latex_of("sin(x)/x"), r"\frac{\sin\left(x\right)}{x}");
    assert_eq!(
        latex_of("sin(x)^2 + cos(x)^2"),
        r"{\cos\left(x\right)}^{2} + {\sin\left(x\right)}^{2}"
    );
    assert_eq!(latex_of("tan(x)"), r"\tan\left(x\right)");
    assert_eq!(latex_of("cot(x)"), r"\cot\left(x\right)");
    assert_eq!(latex_of("sec(x)"), r"\sec\left(x\right)");
    assert_eq!(latex_of("csc(x)"), r"\csc\left(x\right)");
    assert_eq!(latex_of("asin(x)"), r"\arcsin\left(x\right)");
    assert_eq!(latex_of("acos(x)"), r"\arccos\left(x\right)");
    assert_eq!(latex_of("atan(x)"), r"\arctan\left(x\right)");
}

#[test]
fn sym4_p1_latex_hyperbolic() {
    // Source: Standard LaTeX hyperbolic operators (`\sinh`, `\cosh`, `\tanh`, `\coth`)
    assert_eq!(latex_of("sinh(x)"), r"\sinh\left(x\right)");
    assert_eq!(latex_of("cosh(x)"), r"\cosh\left(x\right)");
    assert_eq!(latex_of("tanh(x)"), r"\tanh\left(x\right)");
    assert_eq!(latex_of("coth(x)"), r"\coth\left(x\right)");
    assert_eq!(latex_of("asinh(x)"), r"\operatorname{asinh}\left(x\right)");
}

#[test]
fn sym4_p1_latex_exp_and_log() {
    // Source: MathWorks sym/latex doc (`{\mathrm{e}}^x`, `\ln\left(x\right)`)
    assert_eq!(latex_of("exp(x)"), r"{\mathrm{e}}^{x}");
    assert_eq!(latex_of("exp(-alpha*x)"), r"{\mathrm{e}}^{-\alpha\,x}");
    assert_eq!(latex_of("exp(1)"), r"\mathrm{e}");
    assert_eq!(latex_of("log(x)"), r"\ln\left(x\right)");
}

#[test]
fn sym4_p1_latex_constants() {
    // Source: MathWorks sym/latex doc (`\pi`, `\infty`, `\mathrm{NaN}`)
    assert_eq!(latex_of("pi"), r"\pi");
    assert_eq!(latex_of("Inf"), r"\infty");
    assert_eq!(latex_of("-Inf"), r"-\infty");
    assert_eq!(latex_of("NaN"), r"\mathrm{NaN}");
    assert_eq!(latex_of("symtrue"), r"\mathrm{true}");
    assert_eq!(latex_of("symfalse"), r"\mathrm{false}");
}

#[test]
fn sym4_p1_latex_complex_numbers() {
    // Source: MathWorks sym/latex doc (`\mathrm{i}`)
    assert_eq!(latex_of("1i"), r"\mathrm{i}");
    assert_eq!(latex_of("-1i"), r"-\mathrm{i}");
    assert_eq!(latex_of("2i"), r"2\,\mathrm{i}");
    assert_eq!(latex_of("3 + 2i"), r"3 + 2\,\mathrm{i}");
    assert_eq!(latex_of("3 - 2i"), r"3 - 2\,\mathrm{i}");
    assert_eq!(
        latex_of("1/2 + 3i/2"),
        r"\frac{1}{2} + \frac{3}{2}\,\mathrm{i}"
    );
    assert_eq!(latex_of("x + 3 + 2i"), r"x + 3 + 2\,\mathrm{i}");
    assert_eq!(latex_of("(1 + 2i)*x"), r"x\,\left(1 + 2\,\mathrm{i}\right)");
}

#[test]
fn sym4_p1_latex_vpa_floats_and_scientific() {
    // Source: MathWorks sym/latex doc (scientific notation with `\times 10^{e}`)
    assert_eq!(latex_of("vpa(pi, 6)"), "3.14159");
    let big = latex_of("vpa(15*10^39, 6)");
    assert!(
        big.contains(r"\times 10^{40}"),
        "expected scientific notation, got {big}"
    );
    let small = latex_of("vpa(25*10^(-11), 6)");
    assert!(
        small.contains(r"\times 10^{-10}"),
        "expected negative exponent, got {small}"
    );
    let cpx = latex_of("vpa(1 + 2i, 4)");
    assert_eq!(cpx, r"1.0 + 2.0\,\mathrm{i}");
}

#[test]
fn sym4_p1_latex_greek_lowercase() {
    // Source: MathWorks sym/latex doc (Greek symbol mapping)
    assert_eq!(latex_of("alpha"), r"\alpha");
    assert_eq!(latex_of("beta"), r"\beta");
    assert_eq!(latex_of("gamma"), r"\gamma");
    assert_eq!(latex_of("theta"), r"\theta");
    assert_eq!(latex_of("lambda"), r"\lambda");
    assert_eq!(latex_of("omega"), r"\omega");
    assert_eq!(latex_of("phi"), r"\phi");
    assert_eq!(latex_of("psi"), r"\psi");
    assert_eq!(latex_of("xi"), r"\xi");
    assert_eq!(latex_of("zeta"), r"\zeta");
}

#[test]
fn sym4_p1_latex_greek_uppercase() {
    // Source: MathWorks sym/latex doc (uppercase Greek commands)
    assert_eq!(latex_of("Gamma"), r"\Gamma");
    assert_eq!(latex_of("Delta"), r"\Delta");
    assert_eq!(latex_of("Theta"), r"\Theta");
    assert_eq!(latex_of("Lambda"), r"\Lambda");
    assert_eq!(latex_of("Xi"), r"\Xi");
    assert_eq!(latex_of("Pi"), r"\Pi");
    assert_eq!(latex_of("Sigma"), r"\Sigma");
    assert_eq!(latex_of("Upsilon"), r"\Upsilon");
    assert_eq!(latex_of("Phi"), r"\Phi");
    assert_eq!(latex_of("Psi"), r"\Psi");
    assert_eq!(latex_of("Omega"), r"\Omega");
}

#[test]
fn sym4_p1_latex_subscripts() {
    // Source: MathWorks sym/latex doc (`x_1` -> `x_{1}`, `a1_2` -> `a_{1,2}`, `x1` -> `x_{1}`)
    assert_eq!(latex_of("x_1"), "x_{1}");
    assert_eq!(latex_of("a1_2"), "a_{1,2}");
    assert_eq!(latex_of("x1"), "x_{1}");
    assert_eq!(latex_of("alpha_1"), r"\alpha_{1}");
    assert_eq!(latex_of("lambda12"), r"\lambda_{12}");
    assert_eq!(latex_of("x_max"), r"x_{\mathrm{max}}");
    assert_eq!(latex_of("x_1^2"), "{x_{1}}^{2}");
}

#[test]
fn sym4_p1_latex_multichar_symbol() {
    // Source: MathWorks sym/latex doc (multi-character identifiers in `\mathrm{...}`)
    assert_eq!(latex_of("foo"), r"\mathrm{foo}");
    assert_eq!(latex_of("myVar + x"), r"\mathrm{myVar} + x");
}

#[test]
fn sym4_p1_latex_adjacent_numbers_cdot() {
    // Source: Standard LaTeX & MathWorks sym/latex (`\cdot` between adjacent numbers)
    assert_eq!(latex_of("2*3^x"), r"2 \cdot 3^{x}");
}

#[test]
fn sym4_p1_latex_abs_floor_ceil_conj() {
    // Source: MathWorks sym/latex doc (`\left|x\right|`, `\lfloor x \rfloor`, `\lceil x \rceil`)
    assert_eq!(latex_of("abs(x)"), r"\left|x\right|");
    assert_eq!(latex_of("floor(x)"), r"\lfloor x \rfloor");
    assert_eq!(latex_of("ceil(x)"), r"\lceil x \rceil");
    assert_eq!(latex_of("conj(x)"), r"\overline{x}");
    assert_eq!(latex_of("sign(x)"), r"\operatorname{sign}\left(x\right)");
}

#[test]
fn sym4_p1_latex_factorial_and_nchoosek() {
    // Source: Standard LaTeX (`n!`, `\binom{n}{k}`) & SymPy ref
    assert_eq!(latex_of("factorial(n)"), "n!");
    assert_eq!(latex_of("factorial(n + 1)"), r"\left(n + 1\right)!");
    assert_eq!(latex_of("nchoosek(n, k)"), r"\binom{n}{k}");
}

#[test]
fn sym4_p1_latex_matrix_2x2() {
    // Source: MathWorks sym/latex doc example:
    // S = [sym(1)/3, x; exp(x), x^2] -> \left(\begin{array}{cc} \frac{1}{3} & x\\ {\mathrm{e}}^{x} & x^{2} \end{array}\right)
    assert_eq!(
        latex_of("[sym(1)/3, x; exp(x), x^2]"),
        r"\left(\begin{array}{cc} \frac{1}{3} & x\\ {\mathrm{e}}^{x} & x^{2} \end{array}\right)"
    );
}

#[test]
fn sym4_p1_latex_row_and_col_vectors() {
    // Source: MathWorks sym/latex doc (`\left(\begin{array}{...}`)
    assert_eq!(
        latex_of("[x, y, z]"),
        r"\left(\begin{array}{ccc} x & y & z \end{array}\right)"
    );
    assert_eq!(
        latex_of("[x; y; z]"),
        r"\left(\begin{array}{c} x\\ y\\ z \end{array}\right)"
    );
}

#[test]
fn sym4_p1_latex_empty_array() {
    let mut ctx = Context::default();
    let empty = SymArray::empty(0, 0);
    assert_eq!(
        call_text("latex", &[Arg::Sym(empty)], &mut ctx),
        r"\left(\right)"
    );
}

#[test]
fn sym4_p1_latex_piecewise_doc_example() {
    // Source: MathWorks sym/latex piecewise doc (`\begin{cases} ... \text{if } ... \text{otherwise} \end{cases}`)
    let s = latex_of("piecewise(x < 0, -x, x)");
    assert_eq!(
        s,
        r"\begin{cases} -x & \text{if } x < 0 \\ x & \text{otherwise} \end{cases}"
    );

    let s2 = latex_of("piecewise(x < 0, -1, x > 0, 1, 0)");
    assert_eq!(
        s2,
        r"\begin{cases} -1 & \text{if } x < 0 \\ 1 & \text{if } x > 0 \\ 0 & \text{otherwise} \end{cases}"
    );
}

#[test]
fn sym4_p1_latex_gamma_family() {
    // Source: SymPy ref (`\Gamma\left(x + \frac{1}{2}\right)`) & stage-4 t2 functions
    assert_eq!(
        latex_of("gamma(x + 1/2)"),
        r"\Gamma\left(x + \frac{1}{2}\right)"
    );
    assert_eq!(
        latex_of("gammaln(x)"),
        r"\operatorname{gammaln}\left(x\right)"
    );
    assert_eq!(latex_of("igamma(a, z)"), r"\Gamma\left(a, z\right)");
    assert_eq!(
        latex_of("pochhammer(x, n)"),
        r"\operatorname{pochhammer}\left(x, n\right)"
    );
    assert_eq!(latex_of("beta(x, y)"), r"\mathrm{B}\left(x, y\right)");
    assert_eq!(latex_of("psi(x)"), r"\psi\left(x\right)");
}

#[test]
fn sym4_p1_latex_erf_family() {
    // Source: SymPy ref (`\operatorname{erf}`, `\operatorname{erfc}`) & stage-4 t2 functions
    assert_eq!(latex_of("erf(x)"), r"\operatorname{erf}\left(x\right)");
    assert_eq!(latex_of("erfc(x)"), r"\operatorname{erfc}\left(x\right)");
    assert_eq!(latex_of("erfi(x)"), r"\operatorname{erfi}\left(x\right)");
    assert_eq!(
        latex_of("erfinv(x)"),
        r"\operatorname{erfinv}\left(x\right)"
    );
    assert_eq!(
        latex_of("erfcinv(x)"),
        r"\operatorname{erfcinv}\left(x\right)"
    );
    assert_eq!(
        latex_of("dawson(x)"),
        r"\operatorname{dawson}\left(x\right)"
    );
}

#[test]
fn sym4_p1_latex_heaviside_dirac_kronecker() {
    // Source: SymPy ref (`\theta\left(x\right)`, `\delta\left(x\right)`, `\delta_{n,k}`) & stage-4 t1
    assert_eq!(latex_of("heaviside(x)"), r"\theta\left(x\right)");
    assert_eq!(latex_of("dirac(x)"), r"\delta\left(x\right)");
    assert_eq!(
        latex_of("dirac(2, x)"),
        r"\delta^{\left(2\right)}\left(x\right)"
    );
    // kroneckerDelta is symmetric and canonicalizes arguments in sorted order (`k, n`).
    assert_eq!(latex_of("kroneckerDelta(n, k)"), r"\delta_{k,n}");
    assert_eq!(
        latex_of("rectangularPulse(a, b, x)"),
        r"\operatorname{rectangularPulse}\left(a, b, x\right)"
    );
    assert_eq!(
        latex_of("triangularPulse(a, b, c, x)"),
        r"\operatorname{triangularPulse}\left(a, b, c, x\right)"
    );
}

#[test]
fn sym4_p1_latex_transforms_unevaluated() {
    // Source: Stage-4 t3/t4/t5 unevaluated transforms
    assert_eq!(
        latex_of("laplace(f(t), t, s)"),
        r"\operatorname{laplace}\left(f\left(t\right), t, s\right)"
    );
    assert_eq!(
        latex_of("ilaplace(F(s), s, t)"),
        r"\operatorname{ilaplace}\left(F\left(s\right), s, t\right)"
    );
    assert_eq!(
        latex_of("fourier(f(t), t, w)"),
        r"\operatorname{fourier}\left(f\left(t\right), t, w\right)"
    );
    assert_eq!(
        latex_of("ifourier(F(w), w, t)"),
        r"\operatorname{ifourier}\left(F\left(w\right), w, t\right)"
    );
    assert_eq!(
        latex_of("ztrans(f(n), n, z)"),
        r"\operatorname{ztrans}\left(f\left(n\right), n, z\right)"
    );
    assert_eq!(
        latex_of("iztrans(F(z), z, n)"),
        r"\operatorname{iztrans}\left(F\left(z\right), z, n\right)"
    );
}

#[test]
fn sym4_p1_latex_unevaluated_calculus_and_root() {
    // Source: MathWorks sym/latex doc (`\int`, `\frac{\partial}{\partial x}`, `\sum`, `\prod`, `\lim`, `\operatorname{root}`)
    let mut ctx = Context::default();
    let fx = Expr::call("f", vec![Expr::sym("x")]);
    let x = Expr::sym("x");

    let e_int = Expr::call("int", vec![fx.clone(), x.clone()]);
    assert_eq!(
        call_text("latex", &[Arg::Sym(SymArray::scalar(e_int))], &mut ctx),
        r"\int f\left(x\right) \,\mathrm{d}x"
    );

    let e_dint = Expr::call("int", vec![fx.clone(), x.clone(), Expr::int(0), Expr::pi()]);
    assert_eq!(
        call_text("latex", &[Arg::Sym(SymArray::scalar(e_dint))], &mut ctx),
        r"\int_{0}^{\pi} f\left(x\right) \,\mathrm{d}x"
    );

    let e_diff = Expr::call("diff", vec![fx.clone(), x.clone()]);
    assert_eq!(
        call_text("latex", &[Arg::Sym(SymArray::scalar(e_diff))], &mut ctx),
        r"\frac{\partial}{\partial x} f\left(x\right)"
    );

    let e_diff2 = Expr::call("diff", vec![fx.clone(), x.clone(), Expr::int(2)]);
    assert_eq!(
        call_text("latex", &[Arg::Sym(SymArray::scalar(e_diff2))], &mut ctx),
        r"\frac{\partial^{2}}{\partial x^{2}} f\left(x\right)"
    );

    let e_sum = Expr::call(
        "symsum",
        vec![
            Expr::call("f", vec![Expr::sym("k")]),
            Expr::sym("k"),
            Expr::int(1),
            Expr::inf(),
        ],
    );
    assert_eq!(
        call_text("latex", &[Arg::Sym(SymArray::scalar(e_sum))], &mut ctx),
        r"\sum_{k = 1}^{\infty} f\left(k\right)"
    );

    let e_prod = Expr::call(
        "symprod",
        vec![
            Expr::call("f", vec![Expr::sym("k")]),
            Expr::sym("k"),
            Expr::int(1),
            Expr::sym("n"),
        ],
    );
    assert_eq!(
        call_text("latex", &[Arg::Sym(SymArray::scalar(e_prod))], &mut ctx),
        r"\prod_{k = 1}^{n} f\left(k\right)"
    );

    let e_lim = Expr::call("limit", vec![fx, x, Expr::int(0), Expr::sym("Right")]);
    assert_eq!(
        call_text("latex", &[Arg::Sym(SymArray::scalar(e_lim))], &mut ctx),
        r"\lim_{x \to 0^{+}} f\left(x\right)"
    );

    assert_eq!(
        latex_of("root(z^5 + z + 1, z, 1)"),
        r"\operatorname{root}\left(z^{5} + z + 1, z, 1\right)"
    );
}

#[test]
fn sym4_p1_latex_relations() {
    // Source: Standard LaTeX relations (`=`, `\neq`, `<`, `\le`, `>`, `\ge`)
    assert_eq!(latex_of("x == 1"), "x = 1");
    assert_eq!(latex_of("x ~= 1"), r"x \neq 1");
    assert_eq!(latex_of("x < 1"), "x < 1");
    assert_eq!(latex_of("x <= 1"), r"x \le 1");
    assert_eq!(latex_of("x > 1"), "x > 1");
    assert_eq!(latex_of("x >= 1"), r"x \ge 1");
}

#[test]
fn sym4_p1_latex_logic_and_in() {
    // Source: Standard LaTeX logic (`\wedge`, `\vee`, `\neg`, `\in`)
    assert_eq!(latex_of("(x > 0) & (y < 1)"), r"x > 0 \wedge y < 1");
    assert_eq!(latex_of("(x < 0) | (x > 1)"), r"x < 0 \vee x > 1");
    assert_eq!(latex_of("~(x == 0)"), r"\neg \left(x = 0\right)");
    let mut ctx = Context::default();
    let in_expr = call(
        "in",
        &[
            Arg::Sym(SymArray::scalar(Expr::sym("x"))),
            Arg::Text("integer".into()),
        ],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap()
    .pop()
    .unwrap();
    assert_eq!(
        call_text("latex", &[in_expr], &mut ctx),
        r"x \in \mathbb{Z}"
    );
}

#[test]
fn sym4_p1_latex_tall_parens_power_base() {
    // Source: MathWorks sym/latex doc (`\left(...\right)`)
    assert_eq!(latex_of("(x + 1)^2"), r"\left(x + 1\right)^{2}");
    assert_eq!(latex_of("(1/x + 1)^3"), r"\left(\frac{1}{x} + 1\right)^{3}");
    assert_eq!(latex_of("(x/y)^n"), r"\left(\frac{x}{y}\right)^{n}");
}

#[test]
fn sym4_p1_latex_deep_tree_no_stack_overflow() {
    // Iterative walker must handle 1500-deep trees without overflowing the stack.
    let mut e = Expr::sym("x");
    for _ in 0..1500 {
        e = Expr::func(Func::Sin, vec![e]);
    }
    let mut ctx = Context::default();
    let out = call_text("latex", &[Arg::Sym(SymArray::scalar(e))], &mut ctx);
    assert!(out.starts_with(r"\sin\left(\sin\left("));
    assert!(out.ends_with(r"\right)\right)"));
}

#[test]
fn sym4_p1_latex_cancelled_error() {
    let mut e = Expr::sym("x");
    for _ in 0..400 {
        e = Expr::func(Func::Sin, vec![e]);
    }
    let mut ctx = Context::default();
    ctx.cancel.store(true, Ordering::Relaxed);
    let err = call_err("latex", &[Arg::Sym(SymArray::scalar(e))], &mut ctx);
    assert_eq!(err, SymError::Cancelled);
}

#[test]
fn sym4_p1_latex_arg_errors() {
    let mut ctx = Context::default();
    assert!(matches!(
        call_err("latex", &[], &mut ctx),
        SymError::Invalid(_)
    ));
    let x = Arg::Sym(SymArray::scalar(Expr::sym("x")));
    assert!(matches!(
        call_err("latex", &[x.clone(), x], &mut ctx),
        SymError::Invalid(_)
    ));
    assert!(matches!(
        call_err("latex", &[Arg::Text("x".into())], &mut ctx),
        SymError::Invalid(_)
    ));
}

// ===========================================================================
// MathML tests (19 tests — every one validated with strict XML + MathML arity)
// ===========================================================================

#[test]
fn sym4_p1_mathml_scalar_and_number() {
    // Source: MathWorks sym/mathml doc (`<math xmlns='http://www.w3.org/1998/Math/MathML'>...`)
    assert_eq!(
        mathml_of("42"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><mn>42</mn></math>"
    );
    assert_eq!(
        mathml_of("-7"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><mrow><mo>-</mo><mn>7</mn></mrow></math>"
    );
    assert_eq!(
        mathml_of("x"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><mi>x</mi></math>"
    );
    assert_eq!(
        mathml_of("pi"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><mi>&#x03C0;</mi></math>"
    );
}

#[test]
fn sym4_p1_mathml_polynomial() {
    // Source: SymPy Presentation MathML ref (`<msup>`, `<mo>&#x2062;</mo>`, `<mrow>`)
    assert_eq!(
        mathml_of("x^2 + 2*x + 1"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><mrow><msup><mi>x</mi><mn>2</mn></msup><mo>+</mo><mrow><mn>2</mn><mo>&#x2062;</mo><mi>x</mi></mrow><mo>+</mo><mn>1</mn></mrow></math>"
    );
}

#[test]
fn sym4_p1_mathml_fraction_and_nested() {
    // Source: SymPy Presentation MathML ref (`<mfrac>`)
    assert_eq!(
        mathml_of("sin(x)/x"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><mfrac><mrow><mi>sin</mi><mo>(</mo><mi>x</mi><mo>)</mo></mrow><mi>x</mi></mfrac></math>"
    );
    let nested = mathml_of("1/(1 + 1/x)");
    assert_eq!(nested.matches("<mfrac>").count(), 2);
}

#[test]
fn sym4_p1_mathml_power_and_roots() {
    // Source: SymPy Presentation MathML ref (`<msqrt>`, `<mroot>`, `<msup>`)
    assert_eq!(
        mathml_of("sqrt(x + 1)"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><msqrt><mrow><mi>x</mi><mo>+</mo><mn>1</mn></mrow></msqrt></math>"
    );
    assert_eq!(
        mathml_of("(x + 1)^(1/3)"),
        "<math xmlns='http://www.w3.org/1998/Math/MathML'><mroot><mrow><mi>x</mi><mo>+</mo><mn>1</mn></mrow><mn>3</mn></mroot></math>"
    );
    let p = mathml_of("(x + 1)^3");
    assert!(p.contains("<msup>"));
    assert!(p.contains("<mo>(</mo>"));
}

#[test]
fn sym4_p1_mathml_trig_and_exp_and_log() {
    // Source: MathWorks sym/mathml & SymPy Presentation MathML ref
    let e = mathml_of("exp(-alpha*x)");
    assert!(e.contains("<msup><mi mathvariant='normal'>e</mi>"));
    assert!(e.contains("&#x03B1;"));
    assert!(mathml_of("exp(1)").contains("<mi mathvariant='normal'>e</mi>"));
    assert!(mathml_of("log(x)").contains("<mi>log</mi>"));
}

#[test]
fn sym4_p1_mathml_complex_and_vpa() {
    // Source: Presentation MathML (`<mn>`, `<mi mathvariant='normal'>i</mi>`, `&#x00D7;`)
    let c = mathml_of("3 + 2i");
    assert!(c.contains("<mn>3</mn>") && c.contains("<mi mathvariant='normal'>i</mi>"));
    assert!(mathml_of("-1i").contains("<mo>-</mo><mi mathvariant='normal'>i</mi>"));
    let f = mathml_of("vpa(pi, 6)");
    assert!(f.contains("<mn>3.14159</mn>"));
    let sci = mathml_of("vpa(15*10^39, 6)");
    assert!(sci.contains("&#x00D7;") && sci.contains("<msup><mn>10</mn><mn>40</mn></msup>"));
}

#[test]
fn sym4_p1_mathml_greek_and_subscripts() {
    // Source: Presentation MathML (`<msub>`, hex Greek entities)
    assert!(mathml_of("alpha").contains("<mi>&#x03B1;</mi>"));
    assert!(mathml_of("Gamma").contains("<mi>&#x0393;</mi>"));
    assert!(mathml_of("x_1").contains("<msub><mi>x</mi><mn>1</mn></msub>"));
    assert!(
        mathml_of("a1_2")
            .contains("<msub><mi>a</mi><mrow><mn>1</mn><mo>,</mo><mn>2</mn></mrow></msub>")
    );
    assert!(mathml_of("lambda12").contains("<msub><mi>&#x03BB;</mi><mn>12</mn></msub>"));
}

#[test]
fn sym4_p1_mathml_matrix_2x2() {
    // Source: MathWorks sym/mathml & SymPy Presentation MathML (`<mtable><mtr><mtd>`)
    let m = mathml_of("[sym(1)/3, x; exp(x), x^2]");
    assert!(m.contains("<mtable>"));
    assert_eq!(m.matches("<mtr>").count(), 2);
    assert_eq!(m.matches("<mtd>").count(), 4);
    assert!(m.contains("<mfrac><mn>1</mn><mn>3</mn></mfrac>"));
}

#[test]
fn sym4_p1_mathml_row_col_and_empty_array() {
    let row = mathml_of("[x, y, z]");
    assert_eq!(row.matches("<mtr>").count(), 1);
    assert_eq!(row.matches("<mtd>").count(), 3);
    let col = mathml_of("[x; y]");
    assert_eq!(col.matches("<mtr>").count(), 2);
    assert_eq!(col.matches("<mtd>").count(), 2);
    let mut ctx = Context::default();
    let empty = call_text("mathml", &[Arg::Sym(SymArray::empty(0, 0))], &mut ctx);
    assert_valid_mathml_xml(&empty);
}

#[test]
fn sym4_p1_mathml_piecewise() {
    // Source: MathWorks sym/mathml piecewise (cases `<mtable>`, `<` XML-escaped as `&lt;`)
    let pw = mathml_of("piecewise(x < 0, -x, x)");
    assert!(pw.contains("<mtable>"));
    assert!(pw.contains("<mo>&lt;</mo>"));
    assert!(pw.contains("<mtext>otherwise</mtext>"));
}

#[test]
fn sym4_p1_mathml_relations_xml_escaped() {
    // Source: XML 1.0 escaping (`&lt;`, `&gt;`, `&#x2264;`, `&#x2265;`, `&#x2260;`)
    assert!(mathml_of("x < 1").contains("<mo>&lt;</mo>"));
    assert!(mathml_of("x > 2").contains("<mo>&gt;</mo>"));
    assert!(mathml_of("x <= 3").contains("<mo>&#x2264;</mo>"));
    assert!(mathml_of("x >= 4").contains("<mo>&#x2265;</mo>"));
    assert!(mathml_of("x == 5").contains("<mo>=</mo>"));
    assert!(mathml_of("x ~= 6").contains("<mo>&#x2260;</mo>"));
}

#[test]
fn sym4_p1_mathml_logic_and_in() {
    let a = mathml_of("(x < 1) & (y > 0)");
    assert!(a.contains("<mo>&lt;</mo>") && a.contains("<mo>&gt;</mo>") && a.contains("&#x2227;"));
    assert!(mathml_of("(x < 0) | (x > 1)").contains("&#x2228;"));
    assert!(mathml_of("~(x == 0)").contains("&#x00AC;"));
    let mut ctx = Context::default();
    let in_expr = call(
        "in",
        &[
            Arg::Sym(SymArray::scalar(Expr::sym("x"))),
            Arg::Text("real".into()),
        ],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap()
    .pop()
    .unwrap();
    let mem = call_text("mathml", &[in_expr], &mut ctx);
    assert_valid_mathml_xml(&mem);
    assert!(mem.contains("&#x2208;") && mem.contains("double-struck"));
}

#[test]
fn sym4_p1_mathml_stage4_gamma_erf() {
    assert!(mathml_of("gamma(x + 1/2)").contains("<mi>&#x0393;</mi>"));
    assert!(mathml_of("gammaln(x)").contains("<mi>gammaln</mi>"));
    assert!(mathml_of("igamma(a, z)").contains("<mi>&#x0393;</mi>"));
    assert!(mathml_of("beta(x, y)").contains("<mi mathvariant='normal'>B</mi>"));
    assert!(mathml_of("erf(x)").contains("<mi>erf</mi>"));
    assert!(mathml_of("erfc(x)").contains("<mi>erfc</mi>"));
    assert!(mathml_of("dawson(x)").contains("<mi>dawson</mi>"));
}

#[test]
fn sym4_p1_mathml_stage4_distributions() {
    assert!(mathml_of("heaviside(x)").contains("<mi>&#x03B8;</mi>"));
    assert!(mathml_of("dirac(x)").contains("<mi>&#x03B4;</mi>"));
    assert!(mathml_of("dirac(2, x)").contains("<msup><mi>&#x03B4;</mi>"));
    assert!(mathml_of("kroneckerDelta(n, k)").contains("<msub><mi>&#x03B4;</mi>"));
    assert!(mathml_of("rectangularPulse(a, b, x)").contains("<mi>rectangularPulse</mi>"));
}

#[test]
fn sym4_p1_mathml_stage4_transforms() {
    assert!(mathml_of("laplace(f(t), t, s)").contains("<mi>laplace</mi>"));
    assert!(mathml_of("fourier(f(t), t, w)").contains("<mi>fourier</mi>"));
    assert!(mathml_of("ztrans(f(n), n, z)").contains("<mi>ztrans</mi>"));
}

#[test]
fn sym4_p1_mathml_abs_floor_ceil_factorial_binom() {
    assert!(mathml_of("abs(x)").contains("<mo>|</mo>"));
    assert!(mathml_of("floor(x)").contains("&#x230A;"));
    assert!(mathml_of("ceil(x)").contains("&#x2308;"));
    assert!(mathml_of("conj(x)").contains("<mover>"));
    assert!(mathml_of("factorial(n)").contains("<mo>!</mo>"));
    assert!(mathml_of("nchoosek(n, k)").contains("linethickness='0'"));
}

#[test]
fn sym4_p1_mathml_unevaluated_calculus_and_root() {
    let mut ctx = Context::default();
    let fx = Expr::call("f", vec![Expr::sym("x")]);
    let x = Expr::sym("x");

    for expr in [
        Expr::call("int", vec![fx.clone(), x.clone()]),
        Expr::call("int", vec![fx.clone(), x.clone(), Expr::int(0), Expr::pi()]),
        Expr::call("diff", vec![fx.clone(), x.clone()]),
        Expr::call("diff", vec![fx.clone(), x.clone(), Expr::int(2)]),
        Expr::call(
            "symsum",
            vec![
                Expr::call("f", vec![Expr::sym("k")]),
                Expr::sym("k"),
                Expr::int(1),
                Expr::inf(),
            ],
        ),
        Expr::call(
            "symprod",
            vec![
                Expr::call("f", vec![Expr::sym("k")]),
                Expr::sym("k"),
                Expr::int(1),
                Expr::sym("n"),
            ],
        ),
        Expr::call("limit", vec![fx, x, Expr::int(0), Expr::sym("Right")]),
    ] {
        let m = call_text("mathml", &[Arg::Sym(SymArray::scalar(expr))], &mut ctx);
        assert_valid_mathml_xml(&m);
    }

    let r = mathml_of("root(z^5 + z + 1, z, 1)");
    assert!(r.contains("<mi>root</mi>"));
}

#[test]
fn sym4_p1_mathml_deep_tree_no_stack_overflow() {
    let mut e = Expr::sym("x");
    for _ in 0..1500 {
        e = Expr::func(Func::Sin, vec![e]);
    }
    let mut ctx = Context::default();
    let m = call_text("mathml", &[Arg::Sym(SymArray::scalar(e))], &mut ctx);
    assert_valid_mathml_xml(&m);
}

#[test]
fn sym4_p1_mathml_cancelled_and_arg_errors() {
    let mut e = Expr::sym("x");
    for _ in 0..400 {
        e = Expr::func(Func::Sin, vec![e]);
    }
    let mut ctx = Context::default();
    ctx.cancel.store(true, Ordering::Relaxed);
    assert_eq!(
        call_err("mathml", &[Arg::Sym(SymArray::scalar(e))], &mut ctx),
        SymError::Cancelled
    );

    ctx.cancel.store(false, Ordering::Relaxed);
    assert!(matches!(
        call_err("mathml", &[], &mut ctx),
        SymError::Invalid(_)
    ));
    assert!(matches!(
        call_err("mathml", &[Arg::Text("x".into())], &mut ctx),
        SymError::Invalid(_)
    ));
}

// ===========================================================================
// texlabel tests (15 tests)
// ===========================================================================

#[test]
fn sym4_p1_texlabel_char_trig_greek_subscript() {
    // Source: MathWorks texlabel doc (`sin(alpha)^2 + x_1`)
    assert_eq!(
        texlabel_text_of("sin(alpha)^2 + x_1"),
        r"sin(\alpha)^{2} + x_{1}"
    );
}

#[test]
fn sym4_p1_texlabel_sym_polynomial() {
    // Source: MathWorks texlabel doc (`x^2 + 2*x + 1`)
    assert_eq!(texlabel_sym_of("x^2 + 2*x + 1"), "x^{2} + 2 x + 1");
    assert_eq!(eval_text("texlabel(x^2 + 2*x + 1)"), "x^{2} + 2 x + 1");
}

#[test]
fn sym4_p1_texlabel_doc_lambda_delta() {
    // Source: MathWorks texlabel doc example (`lambda12^(3/2)/pi - pi*delta^(2/3)`)
    assert_eq!(
        texlabel_text_of("lambda12^(3/2)/pi - pi*delta^(2/3)"),
        r"\lambda_{12}^{3/2}/\pi - \pi \delta^{2/3}"
    );
}

#[test]
fn sym4_p1_texlabel_greek_lowercase_and_uppercase() {
    // Source: MathWorks texlabel doc (Greek names)
    assert_eq!(
        texlabel_text_of("alpha + beta + gamma"),
        r"\alpha + \beta + \gamma"
    );
    assert_eq!(
        texlabel_text_of("theta + pi + omega"),
        r"\theta + \pi + \omega"
    );
    assert_eq!(
        texlabel_text_of("Delta + Sigma + Omega"),
        r"\Delta + \Sigma + \Omega"
    );
}

#[test]
fn sym4_p1_texlabel_subscripts_variants() {
    // Source: MathWorks texlabel doc (subscripts `x_1`, `a1_2`, `x1`)
    assert_eq!(texlabel_text_of("x_1"), "x_{1}");
    assert_eq!(texlabel_text_of("a1_2"), "a_{1,2}");
    assert_eq!(texlabel_text_of("x1"), "x_{1}");
    assert_eq!(texlabel_text_of("alpha_2"), r"\alpha_{2}");
    assert_eq!(texlabel_text_of("x_max"), "x_{max}");
}

#[test]
fn sym4_p1_texlabel_superscripts_simple_and_parenthesized() {
    // Source: MathWorks texlabel doc (`^expr` -> `^{expr}`)
    assert_eq!(texlabel_text_of("x^2"), "x^{2}");
    assert_eq!(texlabel_text_of("x^(n + 1)"), "x^{n + 1}");
    assert_eq!(texlabel_text_of("e^-x"), "e^{-x}");
    assert_eq!(texlabel_text_of("x^(-1/2)"), "x^{-1/2}");
    assert_eq!(texlabel_text_of("x^(a^2 + 1)"), "x^{a^{2} + 1}");
}

#[test]
fn sym4_p1_texlabel_relations_and_inf() {
    // Source: MathWorks texlabel doc (`<=`, `>=`, `~=`, `Inf`)
    assert_eq!(texlabel_text_of("x <= Inf"), r"x \leq \infty");
    assert_eq!(texlabel_text_of("y >= 0"), r"y \geq 0");
    assert_eq!(texlabel_text_of("a ~= b"), r"a \neq b");
    assert_eq!(texlabel_text_of("x == 1"), "x = 1");
}

#[test]
fn sym4_p1_texlabel_literal_escapes_and_no_greek() {
    // Source: MathWorks texlabel(f, 'literal') doc (escapes `_`, `^`, `\` and keeps Greek literal)
    assert_eq!(
        texlabel_text_literal(r"alpha_1^2 + x\y"),
        r"alpha\_1\^2 + x\\y"
    );
    assert_eq!(texlabel_text_literal("lambda12"), "lambda12");
}

#[test]
fn sym4_p1_texlabel_literal_sym_input() {
    // Source: MathWorks texlabel(sym, 'literal') doc
    let mut ctx = Context::default();
    let s1 = eval_str("lambda12", &mut ctx).unwrap();
    assert_eq!(
        call_text(
            "texlabel",
            &[Arg::Sym(s1), Arg::Text("literal".into())],
            &mut ctx
        ),
        "lambda12"
    );
    let s2 = eval_str("x_1^2", &mut ctx).unwrap();
    assert_eq!(
        call_text(
            "texlabel",
            &[Arg::Sym(s2), Arg::Text("literal".into())],
            &mut ctx
        ),
        r"x\_1\^2"
    );
}

#[test]
fn sym4_p1_texlabel_function_names_preserved() {
    // Function call names keep their identifier form (`log10`, `atan2`, `gamma(...)`).
    assert_eq!(
        texlabel_text_of("log10(x) + atan2(y, x)"),
        "log10(x) + atan2(y, x)"
    );
    assert_eq!(texlabel_text_of("gamma(x) + gamma"), r"gamma(x) + \gamma");
}

#[test]
fn sym4_p1_texlabel_sym_vector_and_matrix() {
    assert_eq!(texlabel_sym_of("[alpha, x_1^2]"), r"[\alpha, x_{1}^{2}]");
    assert_eq!(
        texlabel_sym_of("[x, y; alpha, beta]"),
        r"[x, y; \alpha, \beta]"
    );
    let mut ctx = Context::default();
    assert_eq!(
        call_text("texlabel", &[Arg::Sym(SymArray::empty(0, 0))], &mut ctx),
        "[]"
    );
}

#[test]
fn sym4_p1_texlabel_double_and_logical_inputs() {
    let mut ctx = Context::default();
    assert_eq!(
        call_text("texlabel", &[Arg::scalar_f64(3.5)], &mut ctx),
        "7/2"
    );
    assert_eq!(call_text("texlabel", &[Arg::logical(true)], &mut ctx), "1");
}

#[test]
fn sym4_p1_texlabel_invalid_flag_and_arity_errors() {
    let mut ctx = Context::default();
    let txt = Arg::Text("alpha".into());
    assert!(matches!(
        call_err(
            "texlabel",
            &[txt.clone(), Arg::Text("bogus".into())],
            &mut ctx
        ),
        SymError::Invalid(_)
    ));
    assert!(matches!(
        call_err("texlabel", &[txt.clone(), Arg::scalar_f64(1.0)], &mut ctx),
        SymError::Invalid(_)
    ));
    assert!(matches!(
        call_err("texlabel", &[], &mut ctx),
        SymError::Invalid(_)
    ));
    assert!(matches!(
        call_err(
            "texlabel",
            &[txt.clone(), Arg::Text("literal".into()), txt],
            &mut ctx
        ),
        SymError::Invalid(_)
    ));
}

#[test]
fn sym4_p1_texlabel_deep_nested_parens_and_cancel() {
    // Deeply nested superscripts handled iteratively without stack overflow.
    let mut s = "x".to_string();
    for _ in 0..300 {
        s = format!("x^({s})");
    }
    let out = texlabel_text_of(&s);
    assert!(out.starts_with("x^{x^{"));

    let mut ctx = Context::default();
    ctx.cancel.store(true, Ordering::Relaxed);
    assert_eq!(
        call_err("texlabel", &[Arg::Text(s)], &mut ctx),
        SymError::Cancelled
    );
}

#[test]
fn sym4_p1_texlabel_stage4_expr_sym() {
    let out = texlabel_sym_of("heaviside(x) + erf(alpha) + gamma(x)");
    assert!(out.contains("heaviside(x)"));
    assert!(out.contains(r"erf(\alpha)"));
    assert!(out.contains("gamma(x)"));
}

#[test]
fn sym4_fxc_texlabel_power_chains() {
    // Review item 16: MATLAB power is left-to-right; consecutive carets must group
    // the base rather than emitting invalid double superscripts (`x^{2}^{3}`).
    assert_eq!(texlabel_text_of("x^2^3"), "{x^{2}}^{3}");
    assert_eq!(texlabel_text_of("x^2^3^4"), "{{x^{2}}^{3}}^{4}");
    assert_eq!(texlabel_text_of("x.^2.^3"), "{x^{2}}^{3}");
    assert_eq!(texlabel_text_of("x^2 ^ 3"), "{x^{2}}^{3}");
    assert_eq!(texlabel_text_of("x^(n + 1)^2"), "{x^{n + 1}}^{2}");
    assert_eq!(texlabel_text_of("x^2^(n + 1)"), "{x^{2}}^{n + 1}");
    assert_eq!(texlabel_text_of("sin(alpha)^2^3"), r"{sin(\alpha)^{2}}^{3}");
    assert_eq!(texlabel_text_of("(x + 1)^2^3"), "{(x + 1)^{2}}^{3}");
    assert_eq!(texlabel_text_of("x_1^2^3"), "{x_{1}^{2}}^{3}");
    assert_eq!(texlabel_text_of("a + 2*x^2^3 + b"), "a + 2 {x^{2}}^{3} + b");
    // Explicitly nested powers and signed exponents (MATLAB: 2^-3^2 == 2^-(3^2))
    assert_eq!(texlabel_text_of("x^(2^3)"), "x^{2^{3}}");
    assert_eq!(texlabel_text_of("(x^2)^3"), "(x^{2})^{3}");
    assert_eq!(texlabel_text_of("(x^2)^3^4"), "{(x^{2})^{3}}^{4}");
    assert_eq!(texlabel_text_of("x^(a^b^c)"), "x^{{a^{b}}^{c}}");
    assert_eq!(texlabel_text_of("x^(a^2)^3"), "{x^{a^{2}}}^{3}");
    assert_eq!(texlabel_text_of("x^2^-3"), "{x^{2}}^{-3}");
    assert_eq!(texlabel_text_of("x^-2^3"), "x^{-2^{3}}");
    // Symbolic input formatted via to_matlab also stays valid TeX
    assert_eq!(texlabel_sym_of("(x^y)^z"), "(x^{y})^{z}");
    assert_eq!(texlabel_sym_of("x^(y^z)"), "x^{y^{z}}");
}
