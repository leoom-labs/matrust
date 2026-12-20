//! Stage 2 piece r1, Signal Routing through `sim`: Multiport Switch, Mux,
//! Demux, Selector, Assignment, Index Vector and Merge. Each test builds its
//! model with the model-building API and compares with the value worked out
//! by hand in its comment (routing blocks copy elements; there is no
//! arithmetic). Behaviour follows the public block reference pages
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

/// A model `m` with Constant blocks C1, C2, ... of the given values, the
/// block `B` (add_block arguments after the path) and Out1, Out2, ... for
/// `outs` outputs, wired C_i -> B/i and B/i -> Out_i.
fn model(e: &mut Engine, values: &[&str], block: &str, outs: usize) {
    let mut code =
        String::from("bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array');");
    code += &format!("add_block({block});");
    for (i, v) in values.iter().enumerate() {
        let k = i + 1;
        code += &format!(
            "add_block('simulink/Sources/Constant','m/C{k}','Value','{v}');
             add_line('m','C{k}/1','B/{k}');"
        );
    }
    for k in 1..=outs {
        code += &format!(
            "add_block('simulink/Sinks/Out1','m/Out{k}'); add_line('m','B/{k}','Out{k}/1');"
        );
    }
    run(e, &code);
}

fn simulate(e: &mut Engine) {
    run(
        e,
        "out = sim('m','Solver','ode4','FixedStep','0.1','StopTime','1');",
    );
}

// ---------------------------------------------------------------- Mux ----

// By hand: Mux concatenates a width-3 and a width-1 input into [1 2 3 7].
#[test]
fn mux_widths_one_and_three_concatenate() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[1 2 3]", "7"],
        "'simulink/Signal Routing/Mux','m/B','Inputs','[3 1]'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "isequal(size(out.yout), [11 4])");
    holds(&mut e, "out.yout == repmat([1 2 3 7], 11, 1)");
    // Three scalar inputs from a count.
    model(
        &mut e,
        &["4", "5", "6"],
        "'simulink/Commonly Used Blocks/Mux','m/B','Inputs','3'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "out.yout(end,:) == [4 5 6]");
}

// Edge: the width list says 2 for an input of width 3.
#[test]
fn mux_width_mismatch_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[1 2 3]", "7"],
        "'simulink/Signal Routing/Mux','m/B','Inputs','[2 1]'",
        1,
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'m/B'") && err.contains("input 1 has width 3"),
        "{err}"
    );
    let err = error(&mut e, "set_param('m/B','Inputs','[2 x]');");
    assert!(err.contains("'Inputs'"), "{err}");
}

// -------------------------------------------------------------- Demux ----

// By hand: 5 elements in 2 outputs give widths 3 and 2 (the first mod(5,2)
// outputs one wider); [1 -1] gives 1 and the remaining 4.
#[test]
fn demux_splits_by_count_and_by_widths() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[1 2 3 4 5]"],
        "'simulink/Signal Routing/Demux','m/B','Outputs','2'",
        2,
    );
    simulate(&mut e);
    holds(&mut e, "isequal(size(out.yout), [11 5])");
    holds(&mut e, "out.yout(end,:) == [1 2 3 4 5]");
    run(&mut e, "s = sim('m','SaveFormat','Structure');");
    holds(&mut e, "s.yout.signals(1).dimensions == 3");
    holds(&mut e, "s.yout.signals(2).values(end,:) == [4 5]");
    run(&mut e, "set_param('m/B','Outputs','[1 -1]');");
    run(&mut e, "s = sim('m','SaveFormat','Structure');");
    holds(&mut e, "s.yout.signals(1).values(end,:) == 1");
    holds(&mut e, "s.yout.signals(2).values(end,:) == [2 3 4 5]");
    // A width-1 input into one output.
    model(
        &mut e,
        &["9"],
        "'simulink/Signal Routing/Demux','m/B','Outputs','1'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "out.yout == 9");
}

// Edge: widths that do not add up, and more outputs than elements.
#[test]
fn demux_width_mismatch_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[1 2 3 4 5]"],
        "'simulink/Signal Routing/Demux','m/B','Outputs','[2 2]'",
        2,
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'m/B'") && err.contains("input width 5 cannot be split"),
        "{err}"
    );
    model(
        &mut e,
        &["[1 2]"],
        "'simulink/Signal Routing/Demux','m/B','Outputs','3'",
        3,
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("input width 2 cannot be split"), "{err}");
}

// ----------------------------------------------------------- Selector ----

// By hand: [10 20 30 40]([4 1 2]) = [40 10 20]; zero-based [3 0 1] is the
// same selection.
#[test]
fn selector_index_vector_one_and_zero_based() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[10 20 30 40]"],
        "'simulink/Signal Routing/Selector','m/B','Indices','[4 1 2]','InputPortWidth','4'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "out.yout(end,:) == [40 10 20]");
    run(
        &mut e,
        "set_param('m/B','IndexMode','Zero-based','Indices','[3 0 1]'); out = sim('m');",
    );
    holds(&mut e, "out.yout(end,:) == [40 10 20]");
    // Width 1 out of a width-1 input.
    model(
        &mut e,
        &["5"],
        "'simulink/Signal Routing/Selector','m/B'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "out.yout == 5");
}

// By hand: magic(4) = [16 2 3 13; 5 11 10 8; 9 7 6 12; 4 14 15 1]; rows
// [1 3], columns 2:3 (start 2, size 2) give [2 3; 7 6].
#[test]
fn selector_two_dimensions_starting_index() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["magic(4)"],
        "'simulink/Signal Routing/Selector','m/B','NumberOfDimensions','2',\
         'IndexOptions','Index vector (dialog),Starting index (dialog)',\
         'Indices','[1 3],2','OutputSizes','1,2'",
        1,
    );
    run(
        &mut e,
        "s = sim('m','FixedStep','0.5','StopTime','1','SaveFormat','StructureWithTime');",
    );
    holds(
        &mut e,
        "isequal(s.yout.signals(1).values(:,:,end), [2 3; 7 6])",
    );
}

// Edge: an index past the end (one- and zero-based), and an index input.
#[test]
fn selector_out_of_range_index_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[10 20 30 40]"],
        "'simulink/Signal Routing/Selector','m/B','Indices','[2 5]'",
        1,
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'m/B'") && err.contains("index 5 is out of range"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/B','IndexMode','Zero-based','Indices','[0 4]');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("index 4 is out of range") && err.contains("0 to 3"),
        "{err}"
    );
    // Index vector (port): the second input picks the elements at run time.
    model(
        &mut e,
        &["[10 20 30 40]", "[3 3]"],
        "'simulink/Signal Routing/Selector','m/B','IndexOptions','Index vector (port)'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "out.yout(end,:) == [30 30]");
    run(&mut e, "set_param('m/C2','Value','[1 9]');");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("index 9 is out of range"), "{err}");
}

// --------------------------------------------------------- Assignment ----

// By hand: Y0 = [1 2 3 4] with elements [2 4] set to [9 8] is [1 9 3 8];
// zero-based [1 3] names the same elements.
#[test]
fn assignment_index_vector_one_and_zero_based() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[1 2 3 4]", "[9 8]"],
        "'simulink/Signal Routing/Assignment','m/B','Indices','[2 4]'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "out.yout(end,:) == [1 9 3 8]");
    run(
        &mut e,
        "set_param('m/B','IndexMode','Zero-based','Indices','[1 3]'); out = sim('m');",
    );
    holds(&mut e, "out.yout(end,:) == [1 9 3 8]");
}

// By hand: zeros(2,3) with every row of columns 1 and 3 set to the scalar 5
// is [5 0 5; 5 0 5].
#[test]
fn assignment_two_dimensions_scalar_fill() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["zeros(2,3)", "5"],
        "'simulink/Signal Routing/Assignment','m/B','NumberOfDimensions','2',\
         'IndexOptions','Assign all,Index vector (dialog)','Indices','1,[1 3]'",
        1,
    );
    run(
        &mut e,
        "s = sim('m','FixedStep','0.5','StopTime','1','SaveFormat','StructureWithTime');",
    );
    holds(
        &mut e,
        "isequal(s.yout.signals(1).values(:,:,end), [5 0 5; 5 0 5])",
    );
}

// Edge: U has 3 elements for 2 indices; an unsupported OutputInitialize.
#[test]
fn assignment_size_mismatch_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[1 2 3 4]", "[9 8 7]"],
        "'simulink/Signal Routing/Assignment','m/B','Indices','[2 4]'",
        1,
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'m/B'") && err.contains("U has 3 elements") && err.contains("select 2"),
        "{err}"
    );
    run(&mut e, "set_param('m/B','Indices','[2 5 1]');");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("index 5 is out of range"), "{err}");
}

// --------------------------------------------------- Multiport Switch ----

/// Multiport Switch `B` with a Step control (before -> after at t = 0.5)
/// and data inputs Constant 10 and Constant [1 2 3].
fn switch_model(e: &mut Engine, before: &str, after: &str, extra: &str) {
    run(
        e,
        &format!(
            "bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array');
             add_block('simulink/Sources/Step','m/Ctl','Time','0.5','Before','{before}','After','{after}');
             add_block('simulink/Signal Routing/Multiport Switch','m/B'{extra});
             add_block('simulink/Sources/Constant','m/D1','Value','10');
             add_block('simulink/Sources/Constant','m/D2','Value','[1 2 3]');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','Ctl/1','B/1'); add_line('m','D1/1','B/2');
             add_line('m','D2/1','B/3'); add_line('m','B/1','Out1/1');"
        ),
    );
}

// By hand: control 1 picks the scalar 10 (expanded to width 3), control 2
// picks [1 2 3]; zero-based, controls 0 and 1 do the same.
#[test]
fn multiport_switch_control_picks_the_data_port() {
    let mut e = Engine::default();
    switch_model(&mut e, "1", "2", "");
    simulate(&mut e);
    holds(&mut e, "out.yout(out.tout < 0.45,:) == 10");
    holds(
        &mut e,
        "out.yout(out.tout > 0.55,:) == repmat([1 2 3], 5, 1)",
    );
    switch_model(&mut e, "0", "1", ",'DataPortOrder','Zero-based contiguous'");
    simulate(&mut e);
    holds(
        &mut e,
        "out.yout(1,:) == [10 10 10] & out.yout(end,:) == [1 2 3]",
    );
}

// Edge: control 3 with two data ports stops the run (DiagnosticForDefault
// 'Error'); with 'None' it takes the last data port.
#[test]
fn multiport_switch_control_out_of_range() {
    let mut e = Engine::default();
    switch_model(&mut e, "1", "3", "");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'m/B'") && err.contains("control input 3 selects no data port"),
        "{err}"
    );
    run(&mut e, "set_param('m/B','DiagnosticForDefault','None');");
    simulate(&mut e);
    holds(&mut e, "out.yout(end,:) == [1 2 3]");
    let err = error(
        &mut e,
        "set_param('m/B','DataPortOrder','Sideways'); sim('m');",
    );
    assert!(err.contains("'DataPortOrder'"), "{err}");
}

// ------------------------------------------------------- Index Vector ----

// By hand: zero-based control 2 picks the third element of [5 6 7 8].
#[test]
fn index_vector_zero_based_element() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["2", "[5 6 7 8]"],
        "'simulink/Signal Routing/Index Vector','m/B'",
        1,
    );
    simulate(&mut e);
    holds(&mut e, "isequal(size(out.yout), [11 1]) & out.yout == 7");
    run(
        &mut e,
        "set_param('m/B','DataPortOrder','One-based contiguous'); out = sim('m');",
    );
    holds(&mut e, "out.yout == 6");
}

// Edge: control 4 is past the zero-based range 0..3; a matrix control.
#[test]
fn index_vector_out_of_range_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["4", "[5 6 7 8]"],
        "'simulink/Signal Routing/Index Vector','m/B'",
        1,
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("control input 4 selects no data element") && err.contains("0 to 3"),
        "{err}"
    );
    run(&mut e, "set_param('m/C1','Value','[1 2]');");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("control input must be a scalar"), "{err}");
}

// -------------------------------------------------------------- Merge ----

// By hand: two discrete Steps (sample time 0.1) change at 0.5 (to 1) and
// at 1 (to 5); the Merge output is InitialOutput -1 until the first
// change, then the most recently changed input.
#[test]
fn merge_follows_the_most_recent_input() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); set_param('m','SaveFormat','Array');
         add_block('simulink/Sources/Step','m/S1','Time','0.5','After','1','SampleTime','0.1');
         add_block('simulink/Sources/Step','m/S2','Time','1','After','5','SampleTime','0.1');
         add_block('simulink/Signal Routing/Merge','m/B','InitialOutput','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','S1/1','B/1'); add_line('m','S2/1','B/2'); add_line('m','B/1','Out1/1');
         out = sim('m','Solver','ode4','FixedStep','0.1','StopTime','1.5');",
    );
    holds(&mut e, "numel(out.tout) == 16");
    holds(
        &mut e,
        "out.yout' == [-1 -1 -1 -1 -1 1 1 1 1 1 5 5 5 5 5 5]",
    );
}

// Edge: inputs of widths 2 and 1, and a bad InitialOutput size.
#[test]
fn merge_unequal_widths_is_an_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        &["[1 2]", "3"],
        "'simulink/Signal Routing/Merge','m/B'",
        1,
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'m/B'") && err.contains("same dimensions"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/C2','Value','[3 4]'); set_param('m/B','InitialOutput','[1 2 3]');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("'InitialOutput' has 3 elements"), "{err}");
}
