//! Stage 2 piece b1, virtual bus signals through `sim`: Bus Creator, Bus
//! Selector and buses as signals (nested buses, buses through a subsystem,
//! a loop closed through a bus). Each test builds its model with the
//! model-building API; expected values are worked out by hand (buses only
//! route values) or analytic (the loop), named in each test's comment.
//! Behaviour follows the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/buscreator.html,
//! https://www.mathworks.com/help/simulink/slref/busselector.html).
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

const NEW: &str = "bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array');";
const SIM: &str = "out = sim('m','Solver','ode4','FixedStep','0.1','StopTime','1');";

/// Constant blocks `m/<name>` with the given values; the line leaving each
/// is named after the block (the bus element name).
fn named_constants(values: &[(&str, &str)]) -> String {
    values
        .iter()
        .map(|(name, v)| {
            format!("add_block('simulink/Sources/Constant','m/{name}','Value','{v}');")
        })
        .collect()
}

/// `add_line` from `src` to `dst` in `m`, naming the signal `name`.
fn named_line(src: &str, dst: &str, name: &str) -> String {
    format!("h__ = add_line('m','{src}','{dst}'); set_param(h__,'Name','{name}');")
}

// ------------------------------------------------------- Bus Creator ----

// By hand: a virtual bus of [1 2] and 5 read by an Outport is its elements
// one after the other, [1 2 5]; int8 and double elements read as double.
#[test]
fn bus_creator_outport_reads_the_elements_in_order() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{NEW}{}
             add_block('simulink/Signal Routing/Bus Creator','m/BC');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','A/1','BC/1'); add_line('m','B/1','BC/2');
             add_line('m','BC/1','Out1/1'); {SIM}",
            named_constants(&[("A", "[1 2]"), ("B", "5")])
        ),
    );
    holds(&mut e, "isequal(size(out.yout), [11 3])");
    holds(&mut e, "out.yout == repmat([1 2 5], 11, 1)");
    holds(&mut e, "strcmp(class(out.yout), 'double')");
    run(
        &mut e,
        &format!("set_param('m/B','Value','int8(-7)'); {SIM}"),
    );
    holds(
        &mut e,
        "strcmp(class(out.yout), 'double') && all(out.yout(end,:) == [1 2 -7])",
    );
}

// Edge: a nonvirtual bus, a bus object type, an unconnected input, two
// inputs with one signal name and a zero input count are refused.
#[test]
fn bus_creator_nonvirtual_unconnected_and_duplicate_names_are_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{NEW}{}
             add_block('simulink/Commonly Used Blocks/Bus Creator','m/BC');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','A/1','BC/1'); add_line('m','BC/1','Out1/1');",
            named_constants(&[("A", "1"), ("B", "2")])
        ),
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Input 2 of Bus Creator 'm/BC' is not connected"),
        "{err}"
    );
    run(&mut e, "add_line('m','B/1','BC/2');");
    run(&mut e, "set_param('m/BC','NonVirtualBus','on');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'m/BC'") && err.contains("nonvirtual bus") && err.contains("not supported"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/BC','NonVirtualBus','off','OutDataTypeStr','Bus: Pose');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("bus objects"), "{err}");
    run(
        &mut e,
        "set_param('m/BC','OutDataTypeStr','Inherit: auto');",
    );
    run(
        &mut e,
        "la = get_param('m/A','LineHandles'); set_param(la.Outport,'Name','x');
         lb = get_param('m/B','LineHandles'); set_param(lb.Outport,'Name','x');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("two inputs named 'x'") && err.contains("unique"),
        "{err}"
    );
    let err = error(&mut e, "set_param('m/BC','Inputs','0');");
    assert!(err.contains("'Inputs'"), "{err}");
}

// ------------------------------------------------------ Bus Selector ----

// By hand: elements a = t (Clock) and b = 4 selected as 'b,a' give
// Out1 = 4 and Out2 = t at every step; unnamed inputs are signal1 and
// signal2, which the default Bus Selector selects in order.
#[test]
fn bus_selector_outputs_the_named_elements() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{NEW}add_block('simulink/Sources/Clock','m/T');
             add_block('simulink/Sources/Constant','m/K','Value','4');
             add_block('simulink/Signal Routing/Bus Creator','m/BC');
             add_block('simulink/Signal Routing/Bus Selector','m/BS','OutputSignals','b,a');
             add_block('simulink/Sinks/Out1','m/Out1'); add_block('simulink/Sinks/Out1','m/Out2');
             {} {}
             add_line('m','BC/1','BS/1');
             add_line('m','BS/1','Out1/1'); add_line('m','BS/2','Out2/1'); {SIM}",
            named_line("T/1", "BC/1", "a"),
            named_line("K/1", "BC/2", "b"),
        ),
    );
    holds(&mut e, "isequal(size(out.yout), [11 2])");
    holds(&mut e, "all(out.yout(:,1) == 4)");
    holds(&mut e, "max(abs(out.yout(:,2) - out.tout)) < 1e-12");
    // Unnamed elements: signal1 = t, signal2 = 4 (the default selection).
    run(
        &mut e,
        &format!(
            "lt = get_param('m/T','LineHandles'); set_param(lt.Outport,'Name','');
             lk = get_param('m/K','LineHandles'); set_param(lk.Outport,'Name','');
             set_param('m/BS','OutputSignals','signal1,signal2'); {SIM}"
        ),
    );
    holds(&mut e, "max(abs(out.yout(:,1) - out.tout)) < 1e-12");
    holds(&mut e, "all(out.yout(:,2) == 4)");
}

// Edge: a name the bus does not have (the message lists the bus), an input
// that is not a bus, an unconnected input and a malformed OutputSignals.
#[test]
fn bus_selector_unknown_name_and_non_bus_input_are_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{NEW}{}
             add_block('simulink/Signal Routing/Bus Creator','m/BC');
             add_block('simulink/Signal Routing/Bus Selector','m/BS','OutputSignals','c');
             add_block('simulink/Sinks/Out1','m/Out1');
             {} {}
             add_line('m','BC/1','BS/1'); add_line('m','BS/1','Out1/1');",
            named_constants(&[("A", "1"), ("B", "2")]),
            named_line("A/1", "BC/1", "a"),
            named_line("B/1", "BC/2", "b"),
        ),
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Bus Selector 'm/BS' selects 'c'") && err.contains("it has a, b"),
        "{err}"
    );
    run(&mut e, "set_param('m/BS','OutputSignals','a.x');");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("'a' is not a bus"), "{err}");
    run(
        &mut e,
        "set_param('m/BS','OutputSignals','a'); delete_line('m','BC/1','BS/1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("is not connected"), "{err}");
    run(&mut e, "add_line('m','A/1','BS/1');");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("is not a bus signal"), "{err}");
    let err = error(&mut e, "set_param('m/BS','OutputSignals','a,,b');");
    assert!(err.contains("'OutputSignals'"), "{err}");
}

// By hand: elements keep their data type through a Bus Selector: an int8
// element selected alone logs as int8 (-7), unlike the whole bus.
#[test]
fn bus_selector_keeps_the_element_data_type() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{NEW}{}
             add_block('simulink/Signal Routing/Bus Creator','m/BC');
             add_block('simulink/Signal Routing/Bus Selector','m/BS','OutputSignals','q');
             add_block('simulink/Sinks/Out1','m/Out1');
             {} {}
             add_line('m','BC/1','BS/1'); add_line('m','BS/1','Out1/1'); {SIM}",
            named_constants(&[("A", "int8(-7)"), ("B", "2.5")]),
            named_line("A/1", "BC/1", "q"),
            named_line("B/1", "BC/2", "r"),
        ),
    );
    holds(
        &mut e,
        "strcmp(class(out.yout), 'int8') && all(out.yout == -7)",
    );
}

// ------------------------------------------------------- bus signals ----

/// Inner bus (x = [1 2], y = 3) named 'inner' nested with z = 10 in the
/// outer bus, read by Bus Selector `m/BS`.
fn nested(select: &str, as_bus: &str, outs: usize) -> String {
    let mut code = format!(
        "{NEW}{}
         add_block('simulink/Signal Routing/Bus Creator','m/Inner');
         add_block('simulink/Signal Routing/Bus Creator','m/Outer');
         add_block('simulink/Signal Routing/Bus Selector','m/BS','OutputSignals','{select}','OutputAsBus','{as_bus}');
         {} {} {} {}
         add_line('m','Outer/1','BS/1');",
        named_constants(&[("X", "[1 2]"), ("Y", "3"), ("Z", "10")]),
        named_line("X/1", "Inner/1", "x"),
        named_line("Y/1", "Inner/2", "y"),
        named_line("Inner/1", "Outer/1", "inner"),
        named_line("Z/1", "Outer/2", "z"),
    );
    for k in 1..=outs {
        code += &format!(
            "add_block('simulink/Sinks/Out1','m/Out{k}'); add_line('m','BS/{k}','Out{k}/1');"
        );
    }
    code
}

// By hand: 'inner.y,z' selects 3 and 10; 'inner,z' gives the nested bus as
// [1 2 3] and 10; OutputAsBus 'on' over 'z,inner.x' is the bus [10 1 2],
// which a second Bus Selector reads back by element name ('x' = [1 2]).
#[test]
fn bus_signals_nest_and_select_by_path() {
    let mut e = Engine::default();
    run(&mut e, &(nested("inner.y,z", "off", 2) + SIM));
    holds(&mut e, "out.yout == repmat([3 10], 11, 1)");
    run(&mut e, &(nested("inner,z", "off", 2) + SIM));
    holds(&mut e, "out.yout == repmat([1 2 3 10], 11, 1)");
    run(&mut e, &(nested("z,inner.x", "on", 1) + SIM));
    holds(&mut e, "out.yout == repmat([10 1 2], 11, 1)");
    run(
        &mut e,
        &format!(
            "add_block('simulink/Signal Routing/Bus Selector','m/BS2','OutputSignals','x');
             add_block('simulink/Sinks/Out1','m/Out2');
             add_line('m','BS/1','BS2/1'); add_line('m','BS2/1','Out2/1'); {SIM}"
        ),
    );
    holds(&mut e, "out.yout == repmat([10 1 2 1 2], 11, 1)");
}

// Analytic: x' = -x, x(0) = 1 closed through a bus (Integrator -> Bus
// Creator -> Bus Selector -> Gain -1) is exp(-t); ode4 with h = 0.1 is
// within 1e-6 of it. The loop is not algebraic (the Integrator breaks it).
#[test]
fn bus_signals_carry_a_loop_through_a_bus() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{NEW}add_block('simulink/Continuous/Integrator','m/I','InitialCondition','1');
             add_block('simulink/Sources/Constant','m/K','Value','2');
             add_block('simulink/Signal Routing/Bus Creator','m/BC');
             add_block('simulink/Signal Routing/Bus Selector','m/BS','OutputSignals','x');
             add_block('simulink/Math Operations/Gain','m/G','Gain','-1');
             add_block('simulink/Sinks/Out1','m/Out1');
             {} {}
             add_line('m','BC/1','BS/1'); add_line('m','BS/1','G/1');
             add_line('m','G/1','I/1'); add_line('m','I/1','Out1/1'); {SIM}",
            named_line("I/1", "BC/1", "x"),
            named_line("K/1", "BC/2", "k"),
        ),
    );
    holds(&mut e, "max(abs(out.yout - exp(-out.tout))) < 1e-6");
}

// Edge: a bus crosses a virtual subsystem boundary (the Bus Selector sits
// inside the subsystem: 'b' = 2), and a bus that contains itself (a Bus
// Creator fed by a selector of its own output) is refused.
#[test]
fn bus_signals_cross_a_subsystem_and_a_self_loop_is_an_error() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{NEW}{}
             add_block('simulink/Signal Routing/Bus Creator','m/BC');
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub');
             delete_line('m/Sub','In1/1','Out1/1');
             add_block('simulink/Signal Routing/Bus Selector','m/Sub/BS','OutputSignals','b');
             add_line('m/Sub','In1/1','BS/1'); add_line('m/Sub','BS/1','Out1/1');
             add_block('simulink/Sinks/Out1','m/Out1');
             {} {}
             add_line('m','BC/1','Sub/1'); add_line('m','Sub/1','Out1/1'); {SIM}",
            named_constants(&[("A", "1"), ("B", "2")]),
            named_line("A/1", "BC/1", "a"),
            named_line("B/1", "BC/2", "b"),
        ),
    );
    holds(&mut e, "all(out.yout == 2)");
    run(
        &mut e,
        &format!(
            "{NEW}add_block('simulink/Sources/Constant','m/A');
             add_block('simulink/Signal Routing/Bus Creator','m/BC');
             add_block('simulink/Signal Routing/Bus Selector','m/BS','OutputSignals','signal2');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','BS/1','BC/1'); add_line('m','A/1','BC/2');
             add_line('m','BC/1','BS/1'); add_line('m','BC/1','Out1/1');"
        ),
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("contains itself"), "{err}");
}
