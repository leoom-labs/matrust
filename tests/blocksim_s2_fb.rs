//! Block simulation stage 2 step-end fix round, piece fb: findings of the
//! whole-step review (docs/ref/blocksim-s2-step-review.md). Each test names its
//! finding (report line) and its reference.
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
        &format!("ok__ = {condition}; ok__ = double(all(ok__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

/// A fresh model `m` saved as an array, then `code` (add_block, add_line).
fn model(e: &mut Engine, code: &str) {
    run(
        e,
        &format!("bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array'); {code}"),
    );
}

/// Runs `m` with ode1 at a fixed step to `stop`: t = tout, y = yout.
fn sim(e: &mut Engine, step: &str, stop: &str) {
    run(
        e,
        &format!(
            "out = sim('m','Solver','ode1','FixedStep','{step}','StopTime','{stop}'); t = out.tout; y = out.yout;"
        ),
    );
}

/// The error text of running `m` to t = 1 with step 0.5.
fn sim_error(e: &mut Engine) -> String {
    error(
        e,
        "out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
    )
}

fn assert_contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{part}' not in: {text}");
}

// R10. IC page (https://www.mathworks.com/help/simulink/slref/ic.html): with
// a sample time offset the block outputs its initial value at
// t = n*period + offset, n the smallest integer with t >= tstart, then its
// input. Constant 3 at Ts = [1 .5], IC 7, h = .5: hits .5, 1.5; y = 7 at
// t = .5 (held at 1), 3 at t = 1.5 (held at 2).
#[test]
fn ic_with_an_offset_outputs_the_initial_value_at_its_first_hit() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','3','SampleTime','[1 .5]');
         add_block('simulink/Signal Attributes/IC','m/IC','Value','7');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','IC/1'); add_line('m','IC/1','Out1/1');",
    );
    sim(&mut e, "0.5", "2");
    holds(&mut e, "isequal(t', 0:0.5:2)");
    holds(&mut e, "isequal(y(2:5)', [7 7 3 3])");
}

// R12. Rate Transition page, block label table
// (https://www.mathworks.com/help/simulink/slref/ratetransition.html):
// inTs = outTs with inTsOffset < outTsOffset and integrity + determinism on is
// 'Buf' (input copied to output, no delay); inTsOffset > outTsOffset is
// 'None (error)'. Constant 5 at Ts = 1 -> output [1 .5]: y = 5 at the output
// hits .5 and 1.5 (X0 = 0 before the first one). The review's "error" holds
// only for the reverse offsets.
#[test]
fn rate_transition_equal_periods_with_offsets() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','5','SampleTime','1');
         add_block('simulink/Signal Attributes/Rate Transition','m/RT','OutPortSampleTime','[1 .5]');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','RT/1'); add_line('m','RT/1','Out1/1');",
    );
    sim(&mut e, "0.5", "2");
    holds(&mut e, "isequal(y', [0 5 5 5 5])");
    run(
        &mut e,
        "set_param('m/C','SampleTime','[1 .5]'); set_param('m/RT','OutPortSampleTime','1');",
    );
    let err = sim_error(&mut e);
    assert_contains(&err, "m/RT");
    assert_contains(&err, "offset");
}

// R14. IEEE 754 binary32 has a 24-bit significand: 16777217 = 2^24 + 1 is a
// tie between 2^24 and 2^24 + 2 and rounds to even, 16777216, in both the
// real and the imaginary part (single(16777217) in Octave gives 16777216).
#[test]
fn constant_single_complex_rounds_both_parts() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','16777217+16777217i','OutDataTypeStr','single');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','Out1/1');",
    );
    sim(&mut e, "1", "1");
    holds(
        &mut e,
        "isequal(double(real(y)), [16777216; 16777216]) && isequal(double(imag(y)), [16777216; 16777216])",
    );
}

// R15. Catalogue 'Stop Simulation / error on NaN': a non-finite output is an
// error naming block and time. 2 * 1e308i = 2e308i overflows double to
// +Inf in the imaginary part; single(1e40) is +Inf (binary32 max is about
// 3.4028e38, IEEE 754 round to nearest overflows to Inf).
#[test]
fn gain_infinite_imaginary_part_and_single_overflow_are_errors() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','1e308i');
         add_block('simulink/Math Operations/Gain','m/K','Gain','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','K/1'); add_line('m','K/1','Out1/1');",
    );
    let err = sim_error(&mut e);
    assert_contains(&err, "m/K");
    assert_contains(&err, "not finite");
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','1e40','OutDataTypeStr','single');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','Out1/1');",
    );
    let err = sim_error(&mut e);
    assert_contains(&err, "m/C");
    assert_contains(&err, "not finite");
}

// R16. A complex signal logged with DataLogging would lose its imaginary part
// in the timeseries (yout keeps 3+4i): it is refused with an error, as the
// complex timeseries of To Workspace are (output.rs, stage 2 q4).
#[test]
fn constant_complex_signal_logging_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','3+4i');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','Out1/1');",
    );
    sim(&mut e, "1", "1");
    holds(&mut e, "isequal(y, [3+4i; 3+4i])");
    run(
        &mut e,
        "ph = get_param('m/C','PortHandles'); set_param(ph.Outport(1),'DataLogging','on');",
    );
    let err = sim_error(&mut e);
    assert_contains(&err, "m/C");
    assert_contains(&err, "is not supported yet");
}

// R25. Data Store Write page
// (https://www.mathworks.com/help/simulink/slref/datastorewrite.html): a
// Read that executes after the Write in the same step reads the written
// value. Priorities Constant 0, Write 1, Read 2, Ts = h = 1, store 0
// initially: y = 7 from t = 0.
#[test]
fn data_store_write_before_read_by_priority() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Signal Routing/Data Store Memory','m/M','DataStoreName','A','InitialValue','0');
         add_block('simulink/Sources/Constant','m/C','Value','7','SampleTime','1','Priority','0');
         add_block('simulink/Signal Routing/Data Store Write','m/W','DataStoreName','A','SampleTime','1','Priority','1');
         add_block('simulink/Signal Routing/Data Store Read','m/R','DataStoreName','A','SampleTime','1','Priority','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','W/1'); add_line('m','R/1','Out1/1');",
    );
    sim(&mut e, "1", "2");
    holds(&mut e, "isequal(y', [7 7 7])");
    // Reversed priorities: the Read runs first and sees the previous step.
    run(
        &mut e,
        "set_param('m/W','Priority','2'); set_param('m/R','Priority','1');",
    );
    sim(&mut e, "1", "2");
    holds(&mut e, "isequal(y', [0 7 7])");
}

// R26. Goto page (https://www.mathworks.com/help/simulink/slref/goto.html):
// a 'local' tag is visible only in the subsystem of its Goto; a 'global'
// tag everywhere. Constant 7 -> local Goto X in subsystem S, root From X:
// unresolved tag error; with TagVisibility 'global' the From gives 7.
#[test]
fn goto_local_tag_inside_a_subsystem_is_not_visible_at_the_root() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Subsystem','m/S');
         add_block('simulink/Sources/Constant','m/S/C','Value','7');
         add_block('simulink/Signal Routing/Goto','m/S/G','GotoTag','X');
         add_line('m/S','C/1','G/1');
         add_block('simulink/Signal Routing/From','m/F','GotoTag','X');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','F/1','Out1/1');",
    );
    let err = sim_error(&mut e);
    assert_contains(&err, "m/F");
    assert_contains(&err, "'X'");
    run(&mut e, "set_param('m/S/G','TagVisibility','global');");
    sim(&mut e, "0.5", "1");
    holds(&mut e, "isequal(y', [7 7 7])");
}

// R27. Goto / From are virtual: the signal at a From's output is the Goto's
// input, so logging the From port records 7 (Constant 7 -> Goto X, From X ->
// Out1), as yout does.
#[test]
fn from_logged_port_records_the_goto_signal() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','7');
         add_block('simulink/Signal Routing/Goto','m/G','GotoTag','X');
         add_block('simulink/Signal Routing/From','m/F','GotoTag','X');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','G/1'); add_line('m','F/1','Out1/1');
         ph = get_param('m/F','PortHandles'); set_param(ph.Outport(1),'DataLogging','on');
         out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','1');
         el = out.logsout{1};",
    );
    holds(
        &mut e,
        "isequal(el.BlockPath, 'm/F') && isequal(el.Values.Data(:)', [7 7 7]) && isequal(el.Values.Time(:)', [0 0.5 1])",
    );
}

// R30. Width page: the output is the number of elements of the input (300
// for ones(1,300)), in its own (intrinsic) type, not the input's uint8
// (which saturates at 255). Probe page: the sample time output is
// [period offset] = [.5 0] of the input, double by default.
#[test]
fn width_and_probe_of_a_uint8_input_are_double() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','ones(1,300)','OutDataTypeStr','uint8','SampleTime','.5');
         add_block('simulink/Signal Attributes/Width','m/W');
         add_block('simulink/Signal Attributes/Probe','m/P');
         add_block('simulink/Sinks/Terminator','m/T2');
         add_block('simulink/Sinks/Terminator','m/T3');
         add_block('simulink/Sinks/To Workspace','m/YW','VariableName','w','SaveFormat','Array');
         add_block('simulink/Sinks/To Workspace','m/YP','VariableName','p','SaveFormat','Array');
         add_line('m','C/1','W/1'); add_line('m','C/1','P/1');
         add_line('m','W/1','YW/1'); add_line('m','P/1','T2/1');
         add_line('m','P/2','YP/1'); add_line('m','P/3','T3/1');",
    );
    run(
        &mut e,
        "out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
    );
    holds(&mut e, "isa(out.w, 'double') && all(out.w(:) == 300)");
    holds(
        &mut e,
        "isa(out.p, 'double') && isequal(out.p(end, :), [0.5 0])",
    );
}
