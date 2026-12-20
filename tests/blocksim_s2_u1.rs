//! Block simulation stage 2, piece u1: the User-Defined Functions blocks
//! (Fcn, Interpreted MATLAB Function, MATLAB Function) through new_system /
//! add_block / set_param / add_line / sim. Behaviour follows the public
//! block reference pages (https://www.mathworks.com/help/simulink/slref/fcn.html,
//! interpretedmatlabfunction.html, matlabfunction.html); each test names the
//! source of its expected values.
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
        "abs(a.yout(1,:) - ref__) <= 1e-14 * max(1, abs(ref__)) | a.yout(1,:) == ref__",
    );
}

const FCN: &str = "simulink/User-Defined Functions/Fcn";
const INTERPRETED: &str = "simulink/User-Defined Functions/Interpreted MATLAB Function";
const MATLAB_FUNCTION: &str = "simulink/User-Defined Functions/MATLAB Function";

// Fcn page: the default expression sin(u(1)*exp(2.3*(-u(2)))) of a 2-wide
// input; the output is a scalar. Analytic value sin(0.5*exp(-2.3*0.2)).
#[test]
fn fcn_default_expression_of_u_elements() {
    let mut e = Engine::default();
    model(&mut e, FCN, "", &["[0.5 0.2]"], 1);
    holds(
        &mut e,
        "strcmp(get_param('m/B','Expr'), 'sin(u(1)*exp(2.3*(-u(2))))')",
    );
    first_row(&mut e, "sin(0.5*exp(2.3*(-0.2)))");
}

// Fcn page: operators with C precedence (^ above unary minus, relational
// and logical results 1 or 0, ! and != ), the listed math functions (ln,
// pow, rem, sgn, hypot, atan2) and workspace variables (scalars, indexed
// matrices). u alone is u(1). Analytic values, evaluated by hand below.
#[test]
fn fcn_operators_functions_and_workspace_variables() {
    let mut e = Engine::default();
    run(&mut e, "k = 3; A = [1 2; 4 8];");
    model(
        &mut e,
        FCN,
        ",'Expr','-2^2 + k*u + (u(2) > 1) + !(u >= 2) + (1 != 2 && 0 || 0) + ln(pow(2, 3)) + rem(7, -3) + sgn(-u(2)) + hypot(3, 4) + atan2(1, 1) + A(2,1) + A(4)'",
        &["[2 1.5]"],
        1,
    );
    // -4 + 6 + 1 + 0 + 0 + log(8) + 1 - 1 + 5 + pi/4 + 4 + 8
    first_row(
        &mut e,
        "-4 + 6 + 1 + 0 + 0 + log(8) + 1 - 1 + 5 + pi/4 + 4 + 8",
    );
}

// Fcn page edge cases: u(i) past the input width, a syntax error, an
// unknown name and an unindexed matrix variable are errors.
#[test]
fn fcn_index_past_width_and_bad_expressions_error() {
    let mut e = Engine::default();
    model(&mut e, FCN, ",'Expr','u(3) + 1'", &["[1 2]"], 1);
    let err = error(&mut e, "sim('m');");
    contains(&err, "u(3)");
    contains(&err, "width 2");
    run(&mut e, "set_param('m/B','Expr','u(1) +');");
    contains(
        &error(&mut e, "sim('m');"),
        "invalid Fcn expression 'u(1) +'",
    );
    run(&mut e, "set_param('m/B','Expr','u(1) * nosuchvar__');");
    contains(
        &error(&mut e, "sim('m');"),
        "'nosuchvar__' is not a workspace variable",
    );
    run(&mut e, "W = [1 2 3]; set_param('m/B','Expr','u(1) * W');");
    contains(&error(&mut e, "sim('m');"), "is not a scalar: index it");
    // Nesting is bounded (no stack exhaustion).
    run(
        &mut e,
        "set_param('m/B','Expr',[repmat('(',1,100) 'u' repmat(')',1,100)]);",
    );
    contains(&error(&mut e, "sim('m');"), "nests deeper than 64 levels");
    // A computed index out of range fails at run time.
    run(&mut e, "set_param('m/B','Expr','u(u(2)+1)');");
    contains(&error(&mut e, "sim('m');"), "out of range");
}

// Interpreted MATLAB Function page: a function name applies to u ('sin'
// is sin(u)); an expression of u runs as written, with base-workspace
// variables. Output dimensions -1 follow the input. Analytic values.
#[test]
fn interpreted_matlab_function_name_and_expression() {
    let mut e = Engine::default();
    model(&mut e, INTERPRETED, "", &["[0.5 1 2]"], 1);
    holds(&mut e, "strcmp(get_param('m/B','MATLABFcn'), 'sin')");
    first_row(&mut e, "sin([0.5 1 2])");
    run(
        &mut e,
        "g = 10; set_param('m/B','MATLABFcn','u.^2 + g*cumsum(u)');",
    );
    first_row(&mut e, "[0.5 1 2].^2 + 10*cumsum([0.5 1 2])");
    // A width change with explicit OutputDimensions.
    run(
        &mut e,
        "set_param('m/B','MATLABFcn','[sum(u); prod(u)]','OutputDimensions','2');",
    );
    first_row(&mut e, "[3.5 1]");
}

// Interpreted MATLAB Function edge cases: a result whose size differs
// from OutputDimensions, an error raised by the function, a bad
// OutputDimensions value and the unsupported complex output type.
#[test]
fn interpreted_matlab_function_size_mismatch_and_errors() {
    let mut e = Engine::default();
    model(
        &mut e,
        INTERPRETED,
        ",'MATLABFcn','sum(u)'",
        &["[1 2 3]"],
        1,
    );
    let err = error(&mut e, "sim('m');");
    contains(
        &err,
        "the result has 1 elements but the output dimensions [3] need 3",
    );
    run(&mut e, "set_param('m/B','OutputDimensions','1');");
    first_row(&mut e, "6");
    run(
        &mut e,
        "set_param('m/B','MATLABFcn','error(''u1:boom'', ''boom from the function'')');",
    );
    contains(&error(&mut e, "sim('m');"), "boom from the function");
    run(
        &mut e,
        "set_param('m/B','MATLABFcn','sum(u)','OutputDimensions','0');",
    );
    contains(&error(&mut e, "sim('m');"), "'OutputDimensions'");
    run(
        &mut e,
        "set_param('m/B','OutputDimensions','1','OutputSignalType','complex');",
    );
    contains(&error(&mut e, "sim('m');"), "not supported yet");
}

// MATLAB Function page: the ports follow the function signature (two
// inputs, two outputs) and the body runs through the interpreter.
// Analytic values: s = a + b, d = a .* b.
#[test]
fn matlab_function_signature_ports_and_values() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m'); add_block('simulink/User-Defined Functions/MATLAB Function','m/B');",
    );
    // The default script: function y = fcn(u), y = u.
    holds(
        &mut e,
        "isequal(get_param('m/B','Ports'), [1 1 0 0 0 0 0 0 0])",
    );
    holds(&mut e, "strcmp(get_param('m/B','BlockType'), 'SubSystem')");
    run(
        &mut e,
        "set_param('m/B','Script',sprintf('function [s, d] = combine(a, b)\\n%% sum and product\\ns = a + b;\\nd = helper(a, b);\\nend\\nfunction p = helper(x, y)\\np = x .* y;\\nend'));",
    );
    holds(
        &mut e,
        "isequal(get_param('m/B','Ports'), [2 2 0 0 0 0 0 0 0])",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C0','Value','[1 2]'); add_line('m','C0/1','B/1');\
         add_block('simulink/Sources/Constant','m/C1','Value','[3 5]'); add_line('m','C1/1','B/2');\
         add_block('simulink/Sinks/Out1','m/O1'); add_line('m','B/1','O1/1');\
         add_block('simulink/Sinks/Out1','m/O2'); add_line('m','B/2','O2/1');\
         set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.1','StopTime','0.2');",
    );
    first_row(&mut e, "[4 7 3 10]");
    // Functions written without 'end' run too.
    run(
        &mut e,
        "set_param('m/B','Script',sprintf('function [s, d] = combine(a, b)\\ns = a - b;\\nd = helper(a);\\nfunction p = helper(x)\\np = 2*x;'));",
    );
    first_row(&mut e, "[-2 -3 2 4]");
}

// MATLAB Function page: persistent variables keep their values from step
// to step (a counter: 1, 2, 3, ... at each 0.1 s sample hit); a function
// without persistent variables also runs in minor steps, so y = u^2 of the
// Clock integrated by ode4 gives t^3/3 exactly (RK4 is exact for a
// quadratic integrand). Analytic values.
#[test]
fn matlab_function_persistent_counter_and_minor_steps() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');\
         add_block('simulink/User-Defined Functions/MATLAB Function','m/B','SampleTime','0.1');\
         set_param('m/B','Script',sprintf('function y = count(u)\\npersistent n\\nif isempty(n)\\n  n = 0;\\nend\\nn = n + u;\\ny = n;'));\
         add_block('simulink/Sources/Constant','m/C','Value','2'); add_line('m','C/1','B/1');\
         add_block('simulink/Sinks/Out1','m/O'); add_line('m','B/1','O/1');\
         set_param('m','SaveFormat','Array','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','0.5');\
         a = sim('m');",
    );
    holds(&mut e, "isequal(a.yout(:)', 2*(1:6))");
    // A second run starts with fresh persistent variables.
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(a.yout(:)', 2*(1:6))");
    // Inherited sample time in a continuous run: once per major step.
    run(
        &mut e,
        "set_param('m/B','SampleTime','-1'); delete_line('m','C/1','B/1'); delete_block('m/C');\
         add_block('simulink/Sources/Clock','m/T'); add_line('m','T/1','B/1');\
         set_param('m/B','Script',sprintf('function y = count(u)\\npersistent n\\nif isempty(n)\\n  n = 0;\\nend\\nn = n + 1;\\ny = n;'));\
         set_param('m','Solver','ode4');\
         a = sim('m');",
    );
    holds(&mut e, "isequal(a.yout(:)', 1:6)");
    run(
        &mut e,
        "set_param('m/B','Script',sprintf('function y = sq(u)\\ny = u^2;'));\
         delete_line('m','B/1','O/1');\
         add_block('simulink/Continuous/Integrator','m/I'); add_line('m','B/1','I/1'); add_line('m','I/1','O/1');\
         set_param('m','StopTime','1');\
         a = sim('m');",
    );
    holds(
        &mut e,
        "abs(a.yout(end) - 1/3) < 1e-13 && abs(a.yout(6) - 0.5^3/3) < 1e-13",
    );
}

// MATLAB Function edge cases: a script without a function declaration is
// refused by set_param; an error inside the function stops the run with its
// message; an output that changes size is an error.
#[test]
fn matlab_function_bad_script_and_runtime_errors() {
    let mut e = Engine::default();
    model(&mut e, MATLAB_FUNCTION, "", &["4"], 1);
    first_row(&mut e, "4");
    let err = error(&mut e, "set_param('m/B','Script','y = u;');");
    contains(&err, "must start with a function declaration");
    let err = error(&mut e, "set_param('m/B','Script','function y = f(u');");
    contains(&err, "unclosed argument list");
    run(
        &mut e,
        "set_param('m/B','Script',sprintf('function y = f(u)\\nif u > 1\\n  error(''too big: %%g'', u);\\nend\\ny = u;\\nend'));",
    );
    contains(&error(&mut e, "sim('m');"), "too big: 4");
    run(
        &mut e,
        "set_param('m/B','Script',sprintf('function y = f(u)\\nif u ~= 0\\n  y = [u u];\\nelse\\n  y = u;\\nend\\nend'));",
    );
    contains(
        &error(&mut e, "sim('m');"),
        "changed size from 1 to 2 elements",
    );
}
