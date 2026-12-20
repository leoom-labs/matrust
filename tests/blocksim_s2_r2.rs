//! Block simulation stage 2, piece `r2`: Goto, From, Goto Tag Visibility,
//! Data Store Memory / Read / Write, IC, Signal Specification, Width, Probe
//! and Rate Transition through the model API (new_system, add_block,
//! set_param, add_line, sim). Expected values are the closed forms named in
//! each test's comment, from the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html).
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

/// Runs `m` with ode1 at a fixed step to `stop`.
fn sim(e: &mut Engine, step: &str, stop: &str) {
    run(
        e,
        &format!(
            "out = sim('m','Solver','ode1','FixedStep','{step}','StopTime','{stop}'); t = out.tout; y = out.yout;"
        ),
    );
}

/// The error text of running `m`.
fn sim_error(e: &mut Engine) -> String {
    error(
        e,
        "out = sim('m','Solver','ode1','FixedStep','0.1','StopTime','1');",
    )
}

fn assert_contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{part}' not in: {text}");
}

// ---- Goto ----

// Goto page: the From blocks with the Goto's tag output the Goto's input:
// 3 * 2 = 6 at every step.
#[test]
fn goto_sends_its_input_to_the_matching_from() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','3');
         add_block('simulink/Signal Routing/Goto','m/G','GotoTag','sig');
         add_block('simulink/Signal Routing/From','m/F','GotoTag','sig');
         add_block('simulink/Math Operations/Gain','m/K','Gain','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','G/1'); add_line('m','F/1','K/1'); add_line('m','K/1','Out1/1');",
    );
    sim(&mut e, "0.5", "2");
    holds(&mut e, "isequal(size(y), [5 1]) && all(y == 6)");
}

// Goto page: a tag names exactly one Goto block in its scope.
#[test]
fn goto_two_blocks_with_one_tag_are_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C');
         add_block('simulink/Signal Routing/Goto','m/G1');
         add_block('simulink/Signal Routing/Goto','m/G2');
         add_block('simulink/Signal Routing/From','m/F');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','G1/1'); add_line('m','C/1','G2/1'); add_line('m','F/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "both use tag 'A'");
    // The tag must be a valid identifier.
    run(
        &mut e,
        "delete_block('m/G2'); set_param('m/G1','GotoTag','1x'); set_param('m/F','GotoTag','1x');",
    );
    assert_contains(&sim_error(&mut e), "valid identifier");
}

// ---- From ----

// From page: a From can feed a Goto of another tag; both hops carry the
// Clock, so y = t.
#[test]
fn from_reads_a_clock_through_a_chain_of_tags() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Clock','m/Clk');
         add_block('simulink/Signal Routing/Goto','m/G1','GotoTag','a','TagVisibility','global');
         add_block('simulink/Signal Routing/From','m/F1','GotoTag','a');
         add_block('simulink/Signal Routing/Goto','m/G2','GotoTag','b');
         add_block('simulink/Signal Routing/From','m/F2','GotoTag','b');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clk/1','G1/1'); add_line('m','F1/1','G2/1'); add_line('m','F2/1','Out1/1');",
    );
    sim(&mut e, "0.25", "1");
    holds(&mut e, "max(abs(y - t)) < 1e-12 && numel(t) == 5");
}

// From page: a From needs a Goto of its tag.
#[test]
fn from_without_a_goto_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Signal Routing/From','m/F','GotoTag','missing');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','F/1','Out1/1');",
    );
    let err = sim_error(&mut e);
    assert_contains(
        &err,
        "From block 'm/F' has no matching Goto block for tag 'missing'",
    );
}

// ---- Goto Tag Visibility ----

// Goto Tag Visibility page: a scoped tag reaches From blocks where a Goto
// Tag Visibility block of the tag is visible; the Step is 0 then 1 at t = 1.
#[test]
fn goto_tag_visibility_makes_a_scoped_tag_visible() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Step','m/S');
         add_block('simulink/Signal Routing/Goto','m/G','GotoTag','s','TagVisibility','scoped');
         add_block('simulink/Signal Routing/Goto Tag Visibility','m/V','GotoTag','s');
         add_block('simulink/Signal Routing/From','m/F','GotoTag','s');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','S/1','G/1'); add_line('m','F/1','Out1/1');",
    );
    sim(&mut e, "0.5", "2");
    holds(&mut e, "isequal(y', [0 0 1 1 1])");
}

// Goto Tag Visibility page: without the block a scoped tag is not visible;
// its tag must be a valid identifier.
#[test]
fn goto_tag_visibility_missing_for_a_scoped_tag_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Step','m/S');
         add_block('simulink/Signal Routing/Goto','m/G','GotoTag','s','TagVisibility','scoped');
         add_block('simulink/Signal Routing/From','m/F','GotoTag','s');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','S/1','G/1'); add_line('m','F/1','Out1/1');",
    );
    assert_contains(
        &sim_error(&mut e),
        "no Goto Tag Visibility block makes it visible",
    );
    run(
        &mut e,
        "set_param('m/G','TagVisibility','local');
         add_block('simulink/Signal Routing/Goto Tag Visibility','m/V','GotoTag','s t');",
    );
    assert_contains(&sim_error(&mut e), "valid identifier");
}

// ---- Data Store Memory / Read / Write ----

// Data Store Read/Write pages: a Read before the Write of its step sees the
// previous write, so Read -> +1 -> Write counts: y(k) = k (initial value 0).
#[test]
fn data_store_memory_read_write_counter() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Signal Routing/Data Store Memory','m/M','DataStoreName','n');
         add_block('simulink/Signal Routing/Data Store Read','m/R','DataStoreName','n');
         add_block('simulink/Signal Routing/Data Store Write','m/W','DataStoreName','n');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Math Operations/Sum','m/S');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','R/1','S/1'); add_line('m','One/1','S/2'); add_line('m','S/1','W/1');
         add_line('m','R/1','Out1/1');",
    );
    sim(&mut e, "1", "5");
    holds(&mut e, "isequal(y', 0:5)");
    // A vector store keeps its initial value until written.
    run(
        &mut e,
        "set_param('m/M','InitialValue','[4 5]'); delete_line('m','S/1','W/1'); delete_block('m/W');",
    );
    sim(&mut e, "1", "2");
    holds(&mut e, "isequal(y, repmat([4 5], 3, 1))");
}

// Data Store Read page: the store must be defined by a Data Store Memory.
#[test]
fn data_store_read_without_memory_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Signal Routing/Data Store Read','m/R','DataStoreName','nowhere');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','R/1','Out1/1');",
    );
    assert_contains(
        &sim_error(&mut e),
        "no Data Store Memory block defines data store 'nowhere'",
    );
}

// Data Store Write page: the input must have the size of the store.
#[test]
fn data_store_write_width_mismatch_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Signal Routing/Data Store Memory','m/M','InitialValue','[0 0]');
         add_block('simulink/Signal Routing/Data Store Write','m/W');
         add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
         add_line('m','C/1','W/1');",
    );
    let err = sim_error(&mut e);
    assert_contains(&err, "Error in 'm/W'");
    assert_contains(&err, "the input has 3 elements but the data store holds 2");
}

// ---- IC ----

// IC page: the output is the initial value at the start time and the input
// afterwards: Clock through IC(5) gives 5, then t.
#[test]
fn ic_outputs_the_initial_value_then_the_input() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Clock','m/Clk');
         add_block('simulink/Signal Attributes/IC','m/IC','Value','5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clk/1','IC/1'); add_line('m','IC/1','Out1/1');",
    );
    sim(&mut e, "0.5", "2");
    holds(&mut e, "max(abs(y' - [5 0.5 1 1.5 2])) < 1e-12");
}

// IC page: the initial value must expand to the input width; it must be a
// finite number.
#[test]
fn ic_value_width_mismatch_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','[1 2]');
         add_block('simulink/Signal Attributes/IC','m/IC','Value','[1 2 3]');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','IC/1'); add_line('m','IC/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "Error in 'm/IC'");
    run(&mut e, "set_param('m/IC','Value','nan');");
    assert_contains(&sim_error(&mut e), "must be finite");
}

// ---- Signal Specification ----

// Signal Specification page: the block passes its input unchanged when it
// matches the specified attributes.
#[test]
fn signal_specification_passes_a_matching_signal() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
         add_block('simulink/Signal Attributes/Signal Specification','m/SS','Dimensions','3');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','SS/1'); add_line('m','SS/1','Out1/1');",
    );
    sim(&mut e, "0.5", "1");
    holds(&mut e, "isequal(y, repmat([1 2 3], 3, 1))");
}

// Signal Specification page: a signal whose dimensions or sample time
// differ from the specified ones is an error.
#[test]
fn signal_specification_mismatch_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
         add_block('simulink/Signal Attributes/Signal Specification','m/SS','Dimensions','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','SS/1'); add_line('m','SS/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "'Dimensions' specifies");
    run(
        &mut e,
        "delete_line('m','C/1','SS/1'); delete_block('m/C');
         add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.1');
         add_line('m','D/1','SS/1');
         set_param('m/SS','Dimensions','-1','SampleTime','0.2');",
    );
    assert_contains(
        &sim_error(&mut e),
        "does not match the specified sample time",
    );
}

// ---- Width / Probe ----

// Width page: the output is the number of elements of the input: 2x3 -> 6.
#[test]
fn width_counts_the_elements_of_a_matrix() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','[1 2 3; 4 5 6]');
         add_block('simulink/Signal Attributes/Width','m/W');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','W/1'); add_line('m','W/1','Out1/1');",
    );
    sim(&mut e, "0.5", "1");
    holds(&mut e, "isequal(y, [6; 6; 6])");
    // Other output data type modes come with the data-type piece.
    run(
        &mut e,
        "set_param('m/W','OutputDataTypeScalingMode','Inherit via back propagation');",
    );
    assert_contains(&sim_error(&mut e), "is not supported yet");
}

// Probe page: outputs the width, the sample time [period offset] and 0 for
// a real signal: Digital Clock at 0.5 -> 1, [0.5 0], 0.
#[test]
fn probe_reports_width_sample_time_and_complexity() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.5');
         add_block('simulink/Signal Attributes/Probe','m/P');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_block('simulink/Sinks/Out1','m/Out2');
         add_block('simulink/Sinks/Out1','m/Out3');
         add_line('m','D/1','P/1'); add_line('m','P/1','Out1/1');
         add_line('m','P/2','Out2/1'); add_line('m','P/3','Out3/1');",
    );
    sim(&mut e, "0.5", "1");
    holds(&mut e, "isequal(y, repmat([1 0.5 0 0], 3, 1))");
    // Only the default outputs are supported (port counts are fixed).
    run(&mut e, "set_param('m/P','ProbeSignalDimensions','on');");
    assert_contains(&sim_error(&mut e), "is not supported yet");
}

// ---- Rate Transition ----

// Rate Transition page, fast to slow with deterministic transfer: Zero-Order
// Hold behaviour, y = input at the latest slow hit = floor(t / 0.5) * 0.5.
#[test]
fn rate_transition_fast_to_slow_holds() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.1');
         add_block('simulink/Signal Attributes/Rate Transition','m/RT','OutPortSampleTime','0.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','D/1','RT/1'); add_line('m','RT/1','Out1/1');",
    );
    sim(&mut e, "0.1", "2");
    holds(&mut e, "numel(t) == 21");
    holds(
        &mut e,
        "max(abs(y - floor(round(t * 10) / 5) * 0.5)) < 1e-12",
    );
}

// Rate Transition page, slow to fast with deterministic transfer: Unit Delay
// behaviour at the slow rate, y = X0 = -1 during the first slow period, then
// the input of the previous slow hit: floor(t / 0.5) * 0.5 - 0.5.
#[test]
fn rate_transition_slow_to_fast_delays_one_slow_period() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.5');
         add_block('simulink/Signal Attributes/Rate Transition','m/RT','OutPortSampleTime','0.1','X0','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','D/1','RT/1'); add_line('m','RT/1','Out1/1');",
    );
    sim(&mut e, "0.1", "2");
    holds(&mut e, "numel(t) == 21");
    run(
        &mut e,
        "k = floor(round(t * 10) / 5); want = k * 0.5 - 0.5; want(k == 0) = -1;",
    );
    holds(&mut e, "max(abs(y - want)) < 1e-12");
}

// Rate Transition page: deterministic transfer needs whole-multiple rates;
// 'Multiple of input port sample time' is not supported (Deterministic
// 'off' is tested in blocksim_s2_q2.rs).
#[test]
fn rate_transition_rates_that_are_not_multiples_are_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.3');
         add_block('simulink/Signal Attributes/Rate Transition','m/RT','OutPortSampleTime','0.2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','D/1','RT/1'); add_line('m','RT/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "whole multiple");
    run(
        &mut e,
        "set_param('m/RT','OutPortSampleTimeOpt','Multiple of input port sample time');",
    );
    assert_contains(
        &sim_error(&mut e),
        "'Multiple of input port sample time' is not supported yet",
    );
}
