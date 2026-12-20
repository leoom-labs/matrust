//! Block simulation stage 2, piece q4: complex signals (a real and an
//! imaginary part per element) through Constant, Gain, Sum, Product,
//! Outport/yout and To Workspace, Complex to Real-Imag and Complex to
//! Magnitude-Angle, and the blocks that make complex signals: Real-Imag to
//! Complex, Magnitude-Angle to Complex and Trigonometric Function
//! 'cos + jsin'. Behaviour follows the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html); expected
//! values are analytic complex arithmetic, worked out in each comment.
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
    run(e, &format!("ok__ = double(all({condition}));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{text}' does not contain '{part}'");
}

/// Constants `values` -> block `m/B` (from `path`, extra add_block
/// arguments `args`) -> one To Workspace `y<k>` (Array) per output; fixed
/// step 0.1 to t = 0.2 (three samples).
fn model(e: &mut Engine, path: &str, args: &str, values: &[&str], outputs: usize) {
    let mut code = format!("bdclose('all'); new_system('m'); add_block('{path}','m/B'{args});");
    for (k, v) in values.iter().enumerate() {
        code += &format!(
            "add_block('simulink/Sources/Constant','m/C{k}','Value','{v}'); add_line('m','C{k}/1','B/{}');",
            k + 1
        );
    }
    for k in 1..=outputs {
        code += &format!(
            "add_block('simulink/Sinks/To Workspace','m/Y{k}','VariableName','y{k}','SaveFormat','Array'); add_line('m','B/{k}','Y{k}/1');"
        );
    }
    code += "set_param('m','SaveFormat','Array','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','0.2');";
    run(e, &code);
}

/// Runs the model; every sample (row) of `y<k>` equals `expected` (a row)
/// within 1e-14 relative.
fn rows(e: &mut Engine, checks: &[(usize, &str)]) {
    run(e, "a = sim('m');");
    for (k, expected) in checks {
        run(e, &format!("v__ = a.y{k}; ref__ = {expected};"));
        holds(
            e,
            "size(v__, 1) == 3 && size(v__, 2) == numel(ref__) && all(all(abs(v__ - repmat(ref__, 3, 1)) <= 1e-14 * max(1, abs(repmat(ref__, 3, 1)))))",
        );
    }
}

fn sim_error(e: &mut Engine) -> String {
    error(e, "sim('m');")
}

const GAIN: &str = "simulink/Math Operations/Gain";
const SUM: &str = "simulink/Math Operations/Sum";
const PRODUCT: &str = "simulink/Math Operations/Product";
const RE_IM_TO: &str = "simulink/Math Operations/Real-Imag to Complex";
const MAG_ANGLE_TO: &str = "simulink/Math Operations/Magnitude-Angle to Complex";
const TRIG: &str = "simulink/Math Operations/Trigonometric Function";

// Complex signals, value: a real gain scales both parts, 3*[1+2i 3-4i] =
// [3+6i 9-12i]; Sum adds a real input as imaginary part 0:
// (1+2i) - 4 = -3+2i; Product (1+2i)*(3-1i) = 3 - i + 6i + 2 = 5+5i and
// (1+2i)/(3-1i) = (1+2i)(3+1i)/10 = (1+7i)/10 (analytic).
#[test]
fn complex_signals_through_gain_sum_and_product() {
    let mut e = Engine::default();
    model(&mut e, GAIN, ",'Gain','3'", &["[1+2i 3-4i]"], 1);
    rows(&mut e, &[(1, "[3+6i 9-12i]")]);
    model(&mut e, SUM, ",'Inputs','+-'", &["1+2i", "4"], 1);
    rows(&mut e, &[(1, "-3+2i")]);
    model(&mut e, PRODUCT, "", &["1+2i", "3-1i"], 1);
    rows(&mut e, &[(1, "5+5i")]);
    model(&mut e, PRODUCT, ",'Inputs','*/'", &["1+2i", "3-1i"], 1);
    rows(&mut e, &[(1, "0.1+0.7i")]);
    // Product of Elements of [1+1i 1-1i 2] = (1+1)(2) = 4 with a complex
    // zero imaginary part: (1+i)(1-i) = 2, times 2.
    model(&mut e, PRODUCT, ",'Inputs','*'", &["[1+1i 1-1i 2]"], 1);
    rows(&mut e, &[(1, "complex(4, 0)")]);
    holds(&mut e, "~isreal(a.y1)");
}

// Complex signals, value: Complex to Real-Imag and Complex to
// Magnitude-Angle split a complex signal: [3+4i -1-1i] gives real [3 -1],
// imag [4 -1], |u| = [5 sqrt(2)], angle = [atan2(4,3) -3*pi/4]; the root
// Outport keeps the complex signal in yout (analytic).
#[test]
fn complex_signals_split_into_parts_and_logged_by_outport() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Complex to Real-Imag",
        "",
        &["[3+4i -1-1i]"],
        2,
    );
    rows(&mut e, &[(1, "[3 -1]"), (2, "[4 -1]")]);
    holds(&mut e, "isreal(a.y1) && isreal(a.y2)");
    model(
        &mut e,
        "simulink/Math Operations/Complex to Magnitude-Angle",
        "",
        &["[3+4i -1-1i]"],
        2,
    );
    rows(&mut e, &[(1, "[5 sqrt(2)]"), (2, "[atan2(4,3) -3*pi/4]")]);
    run(
        &mut e,
        "add_block('simulink/Sinks/Out1','m/O'); add_line('m','C0/1','O/1'); b = sim('m');",
    );
    holds(&mut e, "isequal(b.yout, repmat([3+4i -1-1i], 3, 1))");
    // Structure With Time keeps both parts too.
    run(
        &mut e,
        "set_param('m','SaveFormat','StructureWithTime'); c = sim('m');",
    );
    holds(
        &mut e,
        "isequal(c.yout.signals.values, repmat([3+4i -1-1i], 3, 1))",
    );
}

// Complex signals, edge: a block outside the complex-aware set refuses a
// complex input by its type (Integrator: continuous states stay real; Abs),
// and timeseries logging of a complex signal is refused instead of losing
// the imaginary part.
#[test]
fn complex_signals_refused_where_not_supported() {
    let mut e = Engine::default();
    model(&mut e, "simulink/Continuous/Integrator", "", &["1+2i"], 1);
    run(&mut e, "set_param('m','Solver','ode4');");
    contains(
        &sim_error(&mut e),
        "Integrator does not accept complex signals yet",
    );
    model(&mut e, "simulink/Math Operations/Abs", "", &["1+2i"], 1);
    contains(
        &sim_error(&mut e),
        "Abs does not accept complex signals yet",
    );
    model(&mut e, GAIN, "", &["1+2i"], 1);
    run(&mut e, "set_param('m/Y1','SaveFormat','Timeseries');");
    contains(&sim_error(&mut e), "is complex: logging it as a timeseries");
    // An algebraic loop on a complex signal (y = (1+2i) + 0.5 y): refused,
    // not solved on the real parts alone.
    model(&mut e, SUM, "", &["1+2i"], 1);
    run(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/G','Gain','0.5'); add_line('m','B/1','G/1'); add_line('m','G/1','B/2');",
    );
    let loop_error = sim_error(&mut e);
    contains(&loop_error, "algebraic loops take real signals only");
    // A real model is untouched: real in, real out.
    model(&mut e, GAIN, ",'Gain','2'", &["[1 2]"], 1);
    rows(&mut e, &[(1, "[2 4]")]);
    holds(&mut e, "isreal(a.y1)");
}

// Real-Imag to Complex page: y = u1 + j u2 with scalar expansion
// ([1 2] + j*3 = [1+3i 2+3i]); Input 'Real' takes the imaginary part from
// ConstantPart (2 + 5j), Input 'Imag' the real part (-1 + 2j).
#[test]
fn real_imag_to_complex_values() {
    let mut e = Engine::default();
    model(&mut e, RE_IM_TO, "", &["[1 2]", "3"], 1);
    rows(&mut e, &[(1, "[1+3i 2+3i]")]);
    model(
        &mut e,
        RE_IM_TO,
        ",'Input','Real','ConstantPart','5'",
        &["2"],
        1,
    );
    rows(&mut e, &[(1, "2+5i")]);
    model(
        &mut e,
        RE_IM_TO,
        ",'Input','Imag','ConstantPart','-1'",
        &["2"],
        1,
    );
    rows(&mut e, &[(1, "-1+2i")]);
}

// Real-Imag to Complex page, edge: Input is one of three settings, the
// inputs must be real, and mismatched widths are an error.
#[test]
fn real_imag_to_complex_bad_settings_and_complex_input() {
    let mut e = Engine::default();
    model(&mut e, RE_IM_TO, "", &["1", "2"], 1);
    run(&mut e, "set_param('m/B','Input','Phase');");
    contains(
        &sim_error(&mut e),
        "invalid setting 'Phase' for parameter 'Input'",
    );
    model(&mut e, RE_IM_TO, "", &["1+1i", "2"], 1);
    contains(&sim_error(&mut e), "the inputs must be real");
    model(&mut e, RE_IM_TO, "", &["[1 2]", "[1 2 3]"], 1);
    contains(&sim_error(&mut e), "do not match");
}

// Magnitude-Angle to Complex page: y = u1 (cos u2 + j sin u2):
// 2 (cos(pi/3) + j sin(pi/3)) = 1 + j sqrt(3); Input 'Angle' with magnitude
// ConstantPart 2 and angle [0 pi/2] gives [2 2j] (analytic, to 1e-14).
#[test]
fn magnitude_angle_to_complex_values() {
    let mut e = Engine::default();
    model(&mut e, MAG_ANGLE_TO, "", &["2", "pi/3"], 1);
    rows(&mut e, &[(1, "2*cos(pi/3) + 2i*sin(pi/3)")]);
    holds(&mut e, "abs(a.y1(1) - (1 + sqrt(3)*1i)) < 1e-14");
    model(
        &mut e,
        MAG_ANGLE_TO,
        ",'Input','Angle','ConstantPart','2'",
        &["[0 pi/2]"],
        1,
    );
    rows(&mut e, &[(1, "[2 2*cos(pi/2)+2i]")]);
}

// Magnitude-Angle to Complex page, edge: ApproximationMethod 'CORDIC' is
// not simulated (only 'None'), an empty ConstantPart is an error, and a
// complex input is refused.
#[test]
fn magnitude_angle_to_complex_cordic_empty_constant_and_complex_input() {
    let mut e = Engine::default();
    model(
        &mut e,
        MAG_ANGLE_TO,
        ",'ApproximationMethod','CORDIC'",
        &["1", "0"],
        1,
    );
    contains(&sim_error(&mut e), "'ApproximationMethod' = 'CORDIC'");
    model(
        &mut e,
        MAG_ANGLE_TO,
        ",'Input','Magnitude','ConstantPart','[]'",
        &["1"],
        1,
    );
    contains(&sim_error(&mut e), "ConstantPart");
    model(&mut e, MAG_ANGLE_TO, "", &["1i", "0"], 1);
    contains(&sim_error(&mut e), "the inputs must be real");
}

// Trigonometric Function page, 'cos + jsin': y = cos u + j sin u = e^(ju):
// u = [0 pi/2 pi] gives [1, cos(pi/2) + j, -1 + j sin(pi)] (analytic).
#[test]
fn trigonometric_function_cos_jsin_values() {
    let mut e = Engine::default();
    model(
        &mut e,
        TRIG,
        ",'Operator','cos + jsin'",
        &["[0 pi/2 pi]"],
        1,
    );
    rows(&mut e, &[(1, "[1, cos(pi/2)+1i, -1+1i*sin(pi)]")]);
    holds(&mut e, "abs(a.y1(1,3) + 1) < 1e-15 && ~isreal(a.y1)");
}

// Trigonometric Function page, edge: 'cos + jsin' outputs a complex
// signal, so OutputSignalType 'real' is an error, and its input must be
// real.
#[test]
fn trigonometric_function_cos_jsin_real_output_and_complex_input() {
    let mut e = Engine::default();
    model(
        &mut e,
        TRIG,
        ",'Operator','cos + jsin','OutputSignalType','real'",
        &["0"],
        1,
    );
    contains(&sim_error(&mut e), "OutputSignalType 'real' is not allowed");
    model(&mut e, TRIG, ",'Operator','cos + jsin'", &["1+1i"], 1);
    contains(&sim_error(&mut e), "takes a real input");
}
