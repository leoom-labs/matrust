//! Block simulation stage 2, piece e2: signal data types (boolean, int8 ..
//! uint64, single) and the Data Type Conversion block. Expected values are
//! MATLAB's integer conversion rules as Octave implements them (round half
//! away from zero, saturate) or two's-complement wrapping, worked out in each
//! comment; behaviour follows the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/datatypeconversion.html).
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

const FIXED: &str = "set_param('m','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','0.2','SaveFormat','Array');";

/// Constant (value `value`, dialog data type `dtype`) -> block `path` -> Out1.
fn chain(e: &mut Engine, value: &str, dtype: &str, path: &str, set: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','{value}','OutDataTypeStr','{dtype}');
             add_block('{path}','m/B'{set});
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','B/1'); add_line('m','B/1','Y/1'); {FIXED}"
        ),
    );
}

// Data types, value: int8 100 * Gain 2 = 200. Saturate off (the Gain
// default) wraps two's complement: 200 - 256 = -56; saturate on gives
// intmax('int8') = 127 (Octave: int8(200) = 127). yout keeps the class.
#[test]
fn data_types_int8_gain_wraps_or_saturates() {
    let mut e = Engine::default();
    chain(
        &mut e,
        "100",
        "int8",
        "simulink/Math Operations/Gain",
        ",'Gain','2'",
    );
    run(&mut e, "a = sim('m');");
    holds(
        &mut e,
        "strcmp(class(a.yout), 'int8') && all(a.yout == -56)",
    );
    run(
        &mut e,
        "set_param('m/B','SaturateOnIntegerOverflow','on'); b = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(b.yout), 'int8') && all(b.yout == 127)",
    );
}

// Data types, value: single and boolean ports. Constant 0.1 as single logs
// single(0.1) (nearest float, 0.100000001490116); Constant 3 as boolean logs
// logical true. A To Workspace array keeps the class too.
#[test]
fn data_types_single_and_boolean_signals() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','0.1','OutDataTypeStr','single');
             add_block('simulink/Sinks/To Workspace','m/W','VariableName','w','SaveFormat','Array');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','W/1'); add_line('m','C/1','Y/1'); {FIXED}
             a = sim('m');"
        ),
    );
    holds(&mut e, "strcmp(class(a.yout), 'single')");
    holds(
        &mut e,
        "all(a.yout == single(0.1)) && abs(double(a.yout(1)) - 0.100000001490116) < 1e-15",
    );
    holds(&mut e, "strcmp(class(a.w), 'single') && numel(a.w) == 3");
    run(
        &mut e,
        "set_param('m/C','Value','3','OutDataTypeStr','boolean'); b = sim('m');",
    );
    holds(&mut e, "islogical(b.yout) && all(b.yout == true)");
}

// Data types, value: a Constant inherits the class of its value; int16(-300)
// through a Sum with itself is -600 (exact, no overflow).
#[test]
fn data_types_constant_inherits_the_value_class() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','int16(-300)');
             add_block('simulink/Math Operations/Sum','m/S');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','S/1'); add_line('m','C/1','S/2'); add_line('m','S/1','Y/1'); {FIXED}
             a = sim('m');"
        ),
    );
    holds(
        &mut e,
        "strcmp(class(a.yout), 'int16') && all(a.yout == -600)",
    );
}

// Data types, edge: two integer classes combined by the internal rule are
// refused (MATLAB: "Integers can only be combined with integers of the same
// class"; 'Same as first input', the Sum default, takes int8 instead); a
// fixed-point type is refused by name; continuous states stay double (an
// Integrator of an int8 signal logs double: 0, 0.5, 1 for int8 5 at h = 0.1).
#[test]
fn data_types_mixed_integers_and_fixed_point_are_refused() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/A','Value','1','OutDataTypeStr','int8');
             add_block('simulink/Sources/Constant','m/B','Value','1','OutDataTypeStr','int16');
             add_block('simulink/Math Operations/Sum','m/S');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','A/1','S/1'); add_line('m','B/1','S/2'); add_line('m','S/1','Y/1'); {FIXED}
             a = sim('m');"
        ),
    );
    holds(&mut e, "strcmp(class(a.yout), 'int8') && all(a.yout == 2)");
    run(
        &mut e,
        "set_param('m/S','OutDataTypeStr','Inherit: Inherit via internal rule');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("int8 and int16"), "{err}");
    run(&mut e, "set_param('m/B','OutDataTypeStr','fixdt(1,16,2)');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("fixdt(1,16,2)") && err.contains("not supported"),
        "{err}"
    );
    let mut e = Engine::default();
    chain(&mut e, "5", "int8", "simulink/Continuous/Integrator", "");
    run(
        &mut e,
        "set_param('m','Solver','ode1','FixedStep','0.1','StopTime','0.2'); a = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(a.yout), 'double') && max(abs(a.yout - [0; 0.5; 1])) < 1e-12",
    );
}

// Data Type Conversion, value: [-1.5 0.5 2.7 300] to uint8. Defaults (Floor,
// no saturation): floor -> [-2 0 2 300], wrapped mod 256 -> [254 0 2 44].
// Round + saturate is MATLAB's uint8(): [0 1 3 255] (Octave).
#[test]
fn data_type_conversion_double_to_uint8_rounds_and_wraps() {
    let mut e = Engine::default();
    chain(
        &mut e,
        "[-1.5 0.5 2.7 300]",
        "Inherit: Inherit from ''Constant value''",
        "simulink/Signal Attributes/Data Type Conversion",
        ",'OutDataTypeStr','uint8'",
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "strcmp(class(a.yout), 'uint8')");
    holds(&mut e, "isequal(double(a.yout(1,:)), [254 0 2 44])");
    run(
        &mut e,
        "set_param('m/B','RndMeth','Round','SaturateOnIntegerOverflow','on'); b = sim('m');",
    );
    holds(&mut e, "isequal(b.yout(1,:), uint8([-1.5 0.5 2.7 300]))");
    holds(&mut e, "isequal(double(b.yout(1,:)), [0 1 3 255])");
}

// Data Type Conversion, value: -2.5 and 2.5 to int16 under each rounding
// mode (definitions on the block page): Floor -3 2, Ceiling -2 3, Zero -2 2,
// Round (half away) -3 3, Nearest (half up) -2 3, Convergent (half even) -2 2.
#[test]
fn data_type_conversion_rounding_modes() {
    let mut e = Engine::default();
    chain(
        &mut e,
        "[-2.5 2.5]",
        "double",
        "simulink/Signal Attributes/Data Type Conversion",
        ",'OutDataTypeStr','int16'",
    );
    for (mode, expected) in [
        ("Floor", "[-3 2]"),
        ("Ceiling", "[-2 3]"),
        ("Zero", "[-2 2]"),
        ("Round", "[-3 3]"),
        ("Nearest", "[-2 3]"),
        ("Convergent", "[-2 2]"),
    ] {
        run(
            &mut e,
            &format!("set_param('m/B','RndMeth','{mode}'); r = sim('m');"),
        );
        holds(
            &mut e,
            &format!("strcmp(class(r.yout), 'int16') && isequal(double(r.yout(1,:)), {expected})"),
        );
    }
}

// Data Type Conversion, edge: 'Stored Integer (SI)' equals 'Real World Value
// (RWV)' for built-in types (no scaling): int8 -7 to double is -7 either way;
// the default 'Inherit via back propagation' keeps the input type (single).
#[test]
fn data_type_conversion_stored_integer_and_inherited_type() {
    let mut e = Engine::default();
    chain(
        &mut e,
        "-7",
        "int8",
        "simulink/Signal Attributes/Data Type Conversion",
        ",'OutDataTypeStr','double','ConvertRealWorld','Stored Integer (SI)'",
    );
    run(&mut e, "a = sim('m');");
    holds(
        &mut e,
        "strcmp(class(a.yout), 'double') && all(a.yout == -7)",
    );
    run(
        &mut e,
        "set_param('m/C','OutDataTypeStr','single','Value','0.1');
         set_param('m/B','OutDataTypeStr','Inherit: Inherit via back propagation'); b = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(b.yout), 'single') && all(b.yout == single(0.1))",
    );
}

// Data Type Conversion, edge: bad dialog values are refused with the
// parameter named.
#[test]
fn data_type_conversion_bad_settings_are_refused() {
    let mut e = Engine::default();
    chain(
        &mut e,
        "1",
        "double",
        "simulink/Signal Attributes/Data Type Conversion",
        ",'ConvertRealWorld','Bogus'",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("ConvertRealWorld") && err.contains("Stored Integer (SI)"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/B','ConvertRealWorld','Real World Value (RWV)','RndMeth','Up');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("RndMeth") && err.contains("Convergent"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/B','RndMeth','Floor','OutDataTypeStr','half');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'half'") && err.contains("not supported"),
        "{err}"
    );
}

// Complex signals, value (stage 2 q4 replaced the refusal): a complex
// Constant keeps its imaginary part through a Gain of 2 (2*(1+2i) = 2+4i,
// analytic) into a complex double yout.
#[test]
fn complex_signals_keep_their_imaginary_part() {
    let mut e = Engine::default();
    chain(
        &mut e,
        "1+2i",
        "Inherit: Inherit from ''Constant value''",
        "simulink/Math Operations/Gain",
        ",'Gain','2'",
    );
    run(&mut e, "a = sim('m');");
    holds(
        &mut e,
        "~isreal(a.yout) && strcmp(class(a.yout), 'double') && all(a.yout == 2+4i)",
    );
}
