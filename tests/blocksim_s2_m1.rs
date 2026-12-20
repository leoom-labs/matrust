//! Block simulation stage 2, piece m1: the element-wise Math Operations
//! blocks (Divide, Math Function, Trigonometric Function, Sqrt / Signed
//! Sqrt / Reciprocal Sqrt, Rounding Function, MinMax, MinMax Running
//! Resettable, Polynomial) through new_system / add_block / set_param /
//! add_line / sim. Behaviour follows the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html); each test
//! names the source of its expected values.
use matrust::{Array, Engine};

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
    }
}

fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

/// Asserts that a MATLAB condition holds.
fn holds(e: &mut Engine, condition: &str) {
    run(
        e,
        &format!("c__ = {condition}; ok__ = double(all(c__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{text}' does not contain '{part}'");
}

/// Constant(s) -> block `m/B` (from `path`, with extra add_block arguments)
/// -> one Out1 per output, fixed step 0.1 to t = 0.2, saved as an array.
fn model(e: &mut Engine, path: &str, args: &str, values: &[&str], outputs: usize) {
    let mut code = format!("bdclose('all'); new_system('m'); add_block('{path}','m/B'{args});");
    for (k, v) in values.iter().enumerate() {
        code += &format!(
            "add_block('simulink/Sources/Constant','m/C{k}','Value','{v}'); add_line('m','C{k}/1','B/{}');",
            k + 1
        );
    }
    for k in 1..=outputs {
        code +=
            &format!("add_block('simulink/Sinks/Out1','m/O{k}'); add_line('m','B/{k}','O{k}/1');");
    }
    code +=
        "set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.1','StopTime','0.2');";
    run(e, &code);
}

/// The first logged row equals `expected` to a relative 1e-14.
fn first_row(e: &mut Engine, expected: &str) {
    run(e, &format!("a = sim('m'); ref__ = {expected};"));
    holds(e, "size(a.yout, 1) == 3");
    holds(
        e,
        "abs(a.yout(1,:) - ref__) <= 1e-14 * max(1, abs(ref__)) | (isnan(a.yout(1,:)) & isnan(ref__)) | a.yout(1,:) == ref__",
    );
}

// Divide page: y = u1 / u2 element-wise (Inputs '*/'), u / 0 = inf;
// '/*/' is (1/u1)*u2/u3. Analytic quotients. The engine refuses a
// non-finite block output (stage 1), so u / 0 is that error.
#[test]
fn divide_elementwise_quotient() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Divide",
        "",
        &["[6 -9 1 2]", "[3 2 4 8]"],
        1,
    );
    holds(&mut e, "strcmp(get_param('m/B','Inputs'), '*/')");
    first_row(&mut e, "[2 -4.5 0.25 0.25]");
    model(
        &mut e,
        "simulink/Math Operations/Divide",
        "",
        &["[6 -9 1 2]", "[3 2 4 0]"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "Error in 'm/B': the output is not finite (Inf or NaN) at time 0.",
    );
    model(
        &mut e,
        "simulink/Math Operations/Divide",
        ",'Inputs','/*/'",
        &["[2 4]", "[3 3]", "[6 0.5]"],
        1,
    );
    first_row(&mut e, "[0.25 1.5]");
}

// Divide page: Inputs is a number or a list of * and /; anything else is an
// error.
#[test]
fn divide_bad_inputs_text_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); add_block('simulink/Math Operations/Divide','m/B');",
    );
    let err = error(&mut e, "set_param('m/B','Inputs','*x')");
    contains(&err, "Invalid setting '*x' for parameter 'Inputs'");
    // Mismatched widths cannot be expanded.
    model(
        &mut e,
        "simulink/Math Operations/Divide",
        "",
        &["[1 2 3]", "[1 2]"],
        1,
    );
    let err = error(&mut e, "sim('m')");
    assert!(!err.is_empty());
}

// Math Function page, one-input operators; references: the engine builtins
// exp, log, log10, abs, conj and the elementwise operators, which match
// Octave on these real arguments.
#[test]
fn math_function_each_one_input_operator() {
    let mut e = Engine::default();
    for (op, reference) in [
        ("exp", "exp(u)"),
        ("log", "log(u)"),
        ("10^u", "10.^u"),
        ("log10", "log10(u)"),
        ("magnitude^2", "abs(u).^2"),
        ("square", "u.^2"),
        ("conj", "conj(u)"),
        ("reciprocal", "1./u"),
    ] {
        // Real output: the logarithm of a negative input does not exist
        // (NaN), which the engine refuses as a non-finite block output
        // (stage 1); the logarithms run on positive inputs.
        let input = if op.starts_with("log") {
            "[0.5 2 3 1.25]"
        } else {
            "[0.5 2 3 -1.25]"
        };
        model(
            &mut e,
            "simulink/Math Operations/Math Function",
            &format!(",'Operator','{op}'"),
            &[input],
            1,
        );
        run(&mut e, &format!("u = {input};"));
        first_row(&mut e, reference);
    }
    model(
        &mut e,
        "simulink/Math Operations/Math Function",
        ",'Operator','log'",
        &["-1.25"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "Error in 'm/B': the output is not finite (Inf or NaN) at time 0.",
    );
    // The library default is exp.
    run(
        &mut e,
        "new_system('d'); add_block('simulink/Math Operations/Math Function','d/F');",
    );
    holds(&mut e, "strcmp(get_param('d/F','Operator'), 'exp')");
}

// Math Function page, two-input operators. Analytic: pow u1^u2; hypot
// sqrt(u1^2+u2^2); rem x - fix(x/y)*y; mod x - floor(x/y)*y (MATLAB rem/mod
// definitions).
#[test]
fn math_function_two_input_operators() {
    let mut e = Engine::default();
    let u1 = "[5 -5 2.5 -7]";
    let u2 = "[3 3 -2 2]";
    for (op, expected) in [
        ("pow", "[125 -125 0.16 49]"),
        ("hypot", "[sqrt(34) sqrt(34) sqrt(10.25) sqrt(53)]"),
        ("rem", "[2 -2 0.5 -1]"),
        ("mod", "[2 1 -1.5 1]"),
    ] {
        model(
            &mut e,
            "simulink/Math Operations/Math Function",
            &format!(",'Operator','{op}'"),
            &[u1, u2],
            1,
        );
        first_row(&mut e, expected);
    }
    // Scalar expansion of the second input.
    model(
        &mut e,
        "simulink/Math Operations/Math Function",
        ",'Operator','mod'",
        &["[7 -7 0]", "3"],
        1,
    );
    first_row(&mut e, "[1 2 0]");
}

// Math Function page: transpose and hermitian swap the dimensions (a 1-D
// vector becomes a row); on real signals hermitian equals transpose.
// Analytic.
#[test]
fn math_function_transpose_and_hermitian() {
    let mut e = Engine::default();
    for op in ["transpose", "hermitian"] {
        run(
            &mut e,
            &format!(
                "bdclose('all'); new_system('m');
                 add_block('simulink/Sources/Constant','m/C','Value','[1 2 3; 4 5 6]','VectorParams1D','off');
                 add_block('simulink/Math Operations/Math Function','m/F','Operator','{op}');
                 add_block('simulink/Sinks/Out1','m/O');
                 add_line('m','C/1','F/1'); add_line('m','F/1','O/1');
                 set_param('m','Solver','ode4','FixedStep','0.1','StopTime','0.2');
                 c = sim('m','SaveFormat','StructureWithTime');"
            ),
        );
        holds(&mut e, "isequal(size(c.yout.signals.values), [3 2 3])");
        holds(
            &mut e,
            "isequal(c.yout.signals.values(:,:,2), [1 4; 2 5; 3 6])",
        );
    }
    run(
        &mut e,
        "set_param('m/C','Value','[1 2 3]','VectorParams1D','on'); c = sim('m','SaveFormat','StructureWithTime');",
    );
    holds(&mut e, "isequal(size(c.yout.signals.values), [1 3 3])");
}

// Math Function page: OutputSignalType 'complex' needs complex signals (a
// later piece) and is refused by name; an unknown operator is an error.
#[test]
fn math_function_complex_output_and_bad_operator_are_refused() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Math Function",
        ",'OutputSignalType','complex'",
        &["2"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "OutputSignalType 'complex' is not supported yet",
    );
    model(
        &mut e,
        "simulink/Math Operations/Math Function",
        ",'Operator','cube'",
        &["2"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "invalid setting 'cube' for parameter 'Operator'",
    );
}

// Trigonometric Function page, the twelve one-input operators; references:
// the engine builtins of the same name (they match Octave on real inputs).
#[test]
fn trigonometric_function_each_one_input_operator() {
    let mut e = Engine::default();
    for op in [
        "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "asinh", "acosh",
        "atanh",
    ] {
        let u = if op == "acosh" {
            "[1 1.5 3]"
        } else {
            "[-0.75 0.25 0.5]"
        };
        model(
            &mut e,
            "simulink/Math Operations/Trigonometric Function",
            &format!(",'Operator','{op}'"),
            &[u],
            1,
        );
        first_row(&mut e, &format!("{op}({u})"));
    }
}

// Trigonometric Function page: atan2(u1, u2) is the four-quadrant angle.
// Analytic: pi/4, 3pi/4, -3pi/4, -pi/4, pi, 0.
#[test]
fn trigonometric_function_atan2_four_quadrants() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Trigonometric Function",
        ",'Operator','atan2'",
        &["[1 1 -1 -1 0 0]", "[1 -1 -1 1 -1 2]"],
        1,
    );
    first_row(&mut e, "[pi/4 3*pi/4 -3*pi/4 -pi/4 pi 0]");
    // Scalar expansion of u2.
    model(
        &mut e,
        "simulink/Math Operations/Trigonometric Function",
        ",'Operator','atan2'",
        &["[1 -1]", "0"],
        1,
    );
    first_row(&mut e, "[pi/2 -pi/2]");
}

// Trigonometric Function page: sincos has two outputs, sin u and cos u;
// references: the engine sin and cos builtins.
#[test]
fn trigonometric_function_sincos_two_outputs() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Trigonometric Function",
        ",'Operator','sincos'",
        &["[0 0.5 2]"],
        2,
    );
    first_row(&mut e, "[sin([0 0.5 2]) cos([0 0.5 2])]");
}

// Trigonometric Function page: 'cos + jsin' has a complex output (stage 2
// q4 replaced the refusal; OutputSignalType 'real' is refused for it). An
// unknown operator is an error.
#[test]
fn trigonometric_function_cos_jsin_and_bad_operator_are_refused() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Trigonometric Function",
        ",'Operator','cos + jsin','OutputSignalType','real'",
        &["1"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "OutputSignalType 'real' is not allowed",
    );
    model(
        &mut e,
        "simulink/Math Operations/Trigonometric Function",
        ",'Operator','sec'",
        &["1"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "invalid setting 'sec' for parameter 'Operator'",
    );
}

// Sqrt page: sqrt(u), sign(u)*sqrt(|u|) (Signed Sqrt), 1/sqrt(u)
// (Reciprocal Sqrt). References: analytic roots and the engine sqrt builtin.
#[test]
fn sqrt_reciprocal_and_signed_values() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Sqrt",
        "",
        &["[4 2 0 6.25]"],
        1,
    );
    first_row(&mut e, "[2 sqrt(2) 0 2.5]");
    model(
        &mut e,
        "simulink/Math Operations/Reciprocal Sqrt",
        "",
        &["[4 2 0.25]"],
        1,
    );
    holds(&mut e, "strcmp(get_param('m/B','Operator'), 'rSqrt')");
    first_row(&mut e, "[0.5 1/sqrt(2) 2]");
    model(
        &mut e,
        "simulink/Math Operations/Signed Sqrt",
        "",
        &["[-4 9 0 -2]"],
        1,
    );
    first_row(&mut e, "[-2 3 0 -sqrt(2)]");
}

// Sqrt page: real output, so sqrt of a negative input is NaN and 1/sqrt(0)
// is inf (IEEE); the engine refuses both as non-finite block outputs
// (stage 1). An unknown operator and the Newton-Raphson algorithm are
// errors.
#[test]
fn sqrt_negative_input_and_bad_settings() {
    let mut e = Engine::default();
    model(&mut e, "simulink/Math Operations/Sqrt", "", &["[-1 1]"], 1);
    contains(
        &error(&mut e, "sim('m')"),
        "Error in 'm/B': the output is not finite (Inf or NaN) at time 0.",
    );
    model(
        &mut e,
        "simulink/Math Operations/Reciprocal Sqrt",
        "",
        &["0"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "Error in 'm/B': the output is not finite (Inf or NaN) at time 0.",
    );
    model(
        &mut e,
        "simulink/Math Operations/Sqrt",
        ",'Operator','cbrt'",
        &["1"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "invalid setting 'cbrt' for parameter 'Operator'",
    );
    model(
        &mut e,
        "simulink/Math Operations/Sqrt",
        ",'AlgorithmType','Newton-Raphson'",
        &["1"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "AlgorithmType 'Newton-Raphson' is not supported yet",
    );
}

// Rounding Function page: floor, ceil, round (half away from zero) and fix
// (toward zero). Analytic.
#[test]
fn rounding_function_each_operator() {
    let mut e = Engine::default();
    let u = "[-2.5 -1.5 -0.4 0.5 1.5 2.7]";
    for (op, expected) in [
        ("floor", "[-3 -2 -1 0 1 2]"),
        ("ceil", "[-2 -1 0 1 2 3]"),
        ("round", "[-3 -2 0 1 2 3]"),
        ("fix", "[-2 -1 0 0 1 2]"),
    ] {
        model(
            &mut e,
            "simulink/Math Operations/Rounding Function",
            &format!(",'Operator','{op}'"),
            &[u],
            1,
        );
        first_row(&mut e, expected);
    }
}

// Rounding Function page: Operator is one of floor, ceil, round, fix; the
// sample time is inherited (-1) from the driving block. Analytic: a
// Sine Wave sampled every 0.5 s and floored holds between its hits.
#[test]
fn rounding_function_bad_operator_and_inherited_rate() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Rounding Function",
        ",'Operator','trunc'",
        &["1"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "invalid setting 'trunc' for parameter 'Operator'",
    );
    run(
        &mut e,
        "new_system('s');
         add_block('simulink/Sources/Sine Wave','s/S','Amplitude','10','SampleTime','0.5');
         add_block('simulink/Math Operations/Rounding Function','s/F');
         add_block('simulink/Sinks/Out1','s/O');
         add_line('s','S/1','F/1'); add_line('s','F/1','O/1');
         a = sim('s','SaveFormat','Array','Solver','ode4','FixedStep','0.1','StopTime','1');",
    );
    holds(&mut e, "strcmp(get_param('s/F','SampleTime'), '-1')");
    holds(
        &mut e,
        "a.yout == floor(10*sin(floor(a.tout/0.5 + 1e-9)*0.5))",
    );
}

// MinMax page: one input gives the min or max of its elements. Analytic.
#[test]
fn minmax_one_input_reduces_elements() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/MinMax",
        "",
        &["[3 -1 7 2]"],
        1,
    );
    holds(&mut e, "strcmp(get_param('m/B','Function'), 'min')");
    first_row(&mut e, "-1");
    run(&mut e, "set_param('m/B','Function','max');");
    first_row(&mut e, "7");
}

// MinMax page: several inputs give the element-wise min or max, a scalar
// input expanded. Analytic.
#[test]
fn minmax_three_inputs_elementwise() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/MinMax",
        ",'Inputs','3','Function','max'",
        &["[1 5 -2]", "[4 2 -3]", "3"],
        1,
    );
    first_row(&mut e, "[4 5 3]");
    run(&mut e, "set_param('m/B','Function','min');");
    first_row(&mut e, "[1 2 -3]");
}

// MinMax page, zero crossing: the switch between inputs is located.
// Analytic: the integral of max(t, 1.3) over [0, 3] is 1.3^2 + (9 - 1.69)/2
// = 5.345; ode45 is exact for the linear pieces once t = 1.3 is a step end.
#[test]
fn minmax_zero_crossing_is_located() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sources/Constant','m/C','Value','1.3');
         add_block('simulink/Math Operations/MinMax','m/M','Inputs','2','Function','max');
         add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','M/1'); add_line('m','C/1','M/2');
         add_line('m','M/1','Int/1'); add_line('m','Int/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','3');
         out = sim('m');",
    );
    holds(&mut e, "min(abs(out.tout - 1.3)) <= 1e-9");
    holds(&mut e, "abs(out.yout(end) - 5.345) <= 1e-9");
}

// MinMax page: Inputs is a positive whole number and Function min or max;
// other values are errors.
#[test]
fn minmax_bad_inputs_and_function() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); add_block('simulink/Math Operations/MinMax','m/B');",
    );
    contains(
        &error(&mut e, "set_param('m/B','Inputs','0')"),
        "Invalid setting '0' for parameter 'Inputs' of a MinMax block",
    );
    model(
        &mut e,
        "simulink/Math Operations/MinMax",
        ",'Function','mean'",
        &["[1 2]"],
        1,
    );
    contains(
        &error(&mut e, "sim('m')"),
        "invalid setting 'mean' for parameter 'Function'",
    );
}

// MinMax Running Resettable page: y = max(u, previous y), the previous
// output starting at the initial condition and replaced by it while R is
// nonzero. Reference: that recurrence evaluated step by step in the test.
#[test]
fn minmax_running_resettable_running_max_and_reset() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/S','Frequency','3');
         add_block('simulink/Sources/Step','m/R','Time','1','After','1');
         add_block('simulink/Sources/Step','m/R2','Time','1.25','After','-1');
         add_block('simulink/Math Operations/Sum','m/Rsum','Inputs','++');
         add_block('simulink/Math Operations/MinMax Running Resettable','m/B','Function','max','vinit','-0.5');
         add_block('simulink/Sinks/Out1','m/O');
         add_line('m','S/1','B/1'); add_line('m','R/1','Rsum/1'); add_line('m','R2/1','Rsum/2');
         add_line('m','Rsum/1','B/2'); add_line('m','B/1','O/1');
         a = sim('m','SaveFormat','Array','Solver','ode4','FixedStep','0.05','StopTime','2');
         t = a.tout; u = sin(3*t); r = (t >= 1 - 1e-9) & (t < 1.25 - 1e-9);
         ref = zeros(size(t)); prev = -0.5;
         for k = 1:numel(t)
           if r(k), prev = -0.5; end
           ref(k) = max(u(k), prev); prev = ref(k);
         end",
    );
    holds(&mut e, "numel(a.tout) == 41");
    holds(&mut e, "abs(a.yout - ref) <= 1e-12");
    // The reset lowered the output below its running maximum.
    holds(&mut e, "a.yout(t > 1.1 & t < 1.2) < 0.9");
}

// MinMax Running Resettable page: a running min from the initial
// condition (analytic: min(5, 3, 4) = 3, min(-1, ...) = -1); Function must
// be min or max and the initial condition nonempty.
#[test]
fn minmax_running_resettable_min_and_bad_settings() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/MinMax Running Resettable",
        ",'vinit','[5 -1]'",
        &["[3 4]", "0"],
        1,
    );
    holds(&mut e, "strcmp(get_param('m/B','Function'), 'min')");
    first_row(&mut e, "[3 -1]");
    holds(&mut e, "isequal(a.yout, repmat([3 -1], 3, 1))");
    run(&mut e, "set_param('m/B','Function','median');");
    contains(
        &error(&mut e, "sim('m')"),
        "invalid setting 'median' for parameter 'Function'",
    );
    run(&mut e, "set_param('m/B','Function','max','vinit','[]');");
    contains(
        &error(&mut e, "sim('m')"),
        "parameter 'vinit' must not be empty",
    );
}

// Polynomial page: y = polyval(coefs, u). Analytic for [1 -3 0 2]; the
// default thermocouple coefficients against the engine polyval builtin
// (matches Octave).
#[test]
fn polynomial_matches_polyval() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Polynomial",
        ",'coefs','[1 -3 0 2]'",
        &["[-1 0 2 3.5]"],
        1,
    );
    first_row(&mut e, "[-2 2 -2 8.125]");
    model(
        &mut e,
        "simulink/Math Operations/Polynomial",
        "",
        &["[500 1000]"],
        1,
    );
    first_row(
        &mut e,
        "polyval(eval(get_param('m/B','coefs')), [500 1000])",
    );
}

// Polynomial page: the coefficients are a nonempty finite real vector.
#[test]
fn polynomial_rejects_bad_coefficients() {
    let mut e = Engine::default();
    for (coefs, message) in [
        ("[]", "parameter 'coefs' must not be empty"),
        ("[1 2; 3 4]", "parameter 'coefs' must be a vector"),
        ("[1 inf]", "parameter 'coefs' must be finite"),
    ] {
        model(
            &mut e,
            "simulink/Math Operations/Polynomial",
            &format!(",'coefs','{coefs}'"),
            &["1"],
            1,
        );
        contains(&error(&mut e, "sim('m')"), message);
    }
}
