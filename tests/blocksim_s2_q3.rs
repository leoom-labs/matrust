//! Block simulation stage 2, piece `q3`: subsystem semantics through the
//! model API (new_system, add_block, set_param, add_line, sim): Atomic
//! Subsystem sorted as one unit, block Priority, Enable / Trigger ports in
//! PortHandles, Merge driven by enabled subsystems, For Iterator external
//! limit and Function-Call Generator numberOfIterations > 1. Behaviour
//! follows the public reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html and the
//! "Control and Display the Execution Order" page); expected values are the
//! closed forms named in each test's comment.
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

fn assert_contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{part}' not in: {text}");
}

/// A fresh model `m` saving its outputs as an array, then `code`.
fn model(e: &mut Engine, code: &str) {
    run(
        e,
        &format!("bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array'); {code}"),
    );
}

/// Runs `m` with ode1 at fixed step `step` from 0 to `stop`.
fn sim(e: &mut Engine, step: &str, stop: &str) {
    run(
        e,
        &format!(
            "out = sim('m','Solver','ode1','FixedStep','{step}','StopTime','{stop}'); t = out.tout; y = out.yout;"
        ),
    );
}

fn sim_error(e: &mut Engine) -> String {
    error(
        e,
        "sim('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
    )
}

// ------------------------------------------------------ Atomic Subsystem
//
// The execution order is observed through the first block that fails: a
// block whose output is not finite stops the run with an error naming it
// (stage 2 e1), so of two overflowing Gains (1e308 * 10 = Inf) the one that
// runs first is named.

/// Subsystem `m/A` (library row `row`, added first) holding an overflowing
/// chain CA -> GA -> TA and In1 -> P -> Out1; outside an overflowing chain
/// C -> G -> T, then Constant `m/K` -> A/1 (added last) and A/1 -> Out1.
fn unit_model(e: &mut Engine, row: &str) {
    model(
        e,
        &format!(
            "add_block('simulink/Ports & Subsystems/{row}','m/A');
             delete_line('m/A','In1/1','Out1/1');
             add_block('simulink/Sources/Constant','m/A/CA','Value','1e308','SampleTime','1');
             add_block('simulink/Math Operations/Gain','m/A/GA','Gain','10');
             add_block('simulink/Sinks/Terminator','m/A/TA');
             add_block('simulink/Math Operations/Gain','m/A/P','Gain','1');
             add_line('m/A','CA/1','GA/1'); add_line('m/A','GA/1','TA/1');
             add_line('m/A','In1/1','P/1'); add_line('m/A','P/1','Out1/1');
             add_block('simulink/Sources/Constant','m/C','Value','1e308','SampleTime','1');
             add_block('simulink/Math Operations/Gain','m/G','Gain','10');
             add_block('simulink/Sinks/Terminator','m/T');
             add_block('simulink/Sources/Constant','m/K','Value','0','SampleTime','1');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','G/1'); add_line('m','G/1','T/1');
             add_line('m','K/1','A/1'); add_line('m','A/1','Out1/1');"
        ),
    );
}

// Execution order page: an atomic subsystem runs as one unit once its
// inputs are ready, so its blocks wait for K (added after G) and m/G fails
// first; flattened (virtual) GA has no outside input, comes first in
// diagram order and fails first.
#[test]
fn atomic_subsystem_runs_its_blocks_as_one_unit() {
    let mut e = Engine::default();
    unit_model(&mut e, "Atomic Subsystem");
    holds(&mut e, "strcmp(get_param('m/A','TreatAsAtomicUnit'),'on')");
    let err = sim_error(&mut e);
    assert_contains(&err, "in 'm/G'");
    assert_contains(&err, "not finite");
    run(&mut e, "set_param('m/A','TreatAsAtomicUnit','off');");
    assert_contains(&sim_error(&mut e), "in 'm/A/GA'");
    // Without the overflow both run: Out1 = K = 0.
    run(
        &mut e,
        "set_param('m/A','TreatAsAtomicUnit','on'); set_param('m/C','Value','1'); set_param('m/A/CA','Value','1');",
    );
    sim(&mut e, "1", "2");
    holds(&mut e, "isequal(y', [0 0 0])");
}

// Same model from the virtual Subsystem row: 'off' is flattened, turning
// TreatAsAtomicUnit on gives the unit order; a bad Priority on the atomic
// subsystem is an error naming it.
#[test]
fn atomic_subsystem_switch_and_priority_errors() {
    let mut e = Engine::default();
    unit_model(&mut e, "Subsystem");
    assert_contains(&sim_error(&mut e), "in 'm/A/GA'");
    run(&mut e, "set_param('m/A','TreatAsAtomicUnit','on');");
    assert_contains(&sim_error(&mut e), "in 'm/G'");
    run(&mut e, "set_param('m/A','Priority','1.5');");
    let err = sim_error(&mut e);
    assert_contains(&err, "Priority must be an integer");
    assert_contains(&err, "m/A");
}

// ------------------------------------------------------- execution order

/// Two overflowing chains without a data dependency between them:
/// C1 -> G1 -> T1 (added first) and C2 -> G2 -> T2.
fn priority_model(e: &mut Engine) {
    model(
        e,
        "add_block('simulink/Sources/Constant','m/C1','Value','1e308','SampleTime','1');
         add_block('simulink/Math Operations/Gain','m/G1','Gain','10');
         add_block('simulink/Sinks/Terminator','m/T1');
         add_block('simulink/Sources/Constant','m/C2','Value','1e308','SampleTime','1');
         add_block('simulink/Math Operations/Gain','m/G2','Gain','10');
         add_block('simulink/Sinks/Terminator','m/T2');
         add_line('m','C1/1','G1/1'); add_line('m','G1/1','T1/1');
         add_line('m','C2/1','G2/1'); add_line('m','G2/1','T2/1');",
    );
}

// Execution order page: among blocks without a data dependency the lower
// Priority runs first. Unset: diagram order, G1 fails first; C2 and G2 at
// Priority 1, C1 and G1 at 2: G2 fails first. Priority never overrides a
// data dependency: G2 at -3 still waits for C2 (Priority 9), so G1's chain
// (Priority 2) runs first.
#[test]
fn execution_order_priority_runs_lower_first() {
    let mut e = Engine::default();
    priority_model(&mut e);
    assert_contains(&sim_error(&mut e), "in 'm/G1'");
    run(
        &mut e,
        "set_param('m/C2','Priority','1'); set_param('m/G2','Priority','1');
         set_param('m/C1','Priority','2'); set_param('m/G1','Priority','2');",
    );
    holds(&mut e, "strcmp(get_param('m/G2','Priority'),'1')");
    assert_contains(&sim_error(&mut e), "in 'm/G2'");
    run(
        &mut e,
        "set_param('m/G2','Priority','-3'); set_param('m/C2','Priority','9');",
    );
    assert_contains(&sim_error(&mut e), "in 'm/G1'");
}

// A Priority that is not an integer is refused with the block named; ''
// clears it.
#[test]
fn execution_order_priority_must_be_an_integer() {
    let mut e = Engine::default();
    priority_model(&mut e);
    run(&mut e, "set_param('m/G2','Priority','abc');");
    let err = sim_error(&mut e);
    assert_contains(&err, "Priority must be an integer");
    assert_contains(&err, "m/G2");
    run(&mut e, "set_param('m/G2','Priority','');");
    assert_contains(&sim_error(&mut e), "in 'm/G1'");
}

// ------------------------------------------------ Enable / Trigger ports

// PortHandles page: the Enable and Trigger ports of a subsystem are listed
// under .Enable / .Trigger, not .Inport; add_line('m','P/1','E/Enable')
// connects to that handle; Ports counts them in columns 3 and 4.
#[test]
fn enable_port_handles_are_listed_under_enable() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Enabled Subsystem','m/E');
         add_block('simulink/Sources/Constant','m/P','Value','1');
         add_block('simulink/Sources/Constant','m/C','Value','3');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','P/1','E/Enable'); add_line('m','C/1','E/1'); add_line('m','E/1','Out1/1');",
    );
    run(
        &mut e,
        "ph = get_param('m/E','PortHandles'); lh = get_param('m/E','LineHandles');",
    );
    holds(&mut e, "numel(ph.Inport) == 1 && numel(ph.Enable) == 1");
    holds(&mut e, "isempty(ph.Trigger) && isempty(ph.Ifaction)");
    holds(&mut e, "ph.Enable ~= ph.Inport(1)");
    holds(&mut e, "lh.Enable ~= -1 && lh.Inport(1) ~= -1");
    holds(
        &mut e,
        "isequal(get_param('m/E','Ports'), [1 1 1 0 0 0 0 0 0])",
    );
    sim(&mut e, "1", "1");
    holds(&mut e, "isequal(y', [3 3])");
}

// Trigger and Enabled and Triggered rows: .Trigger holds the trigger port;
// a plain subsystem has empty .Enable / .Trigger; deleting the Enable block
// moves the handle back out.
#[test]
fn trigger_port_handles_are_listed_under_trigger() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Triggered Subsystem','m/T');
         add_block('simulink/Ports & Subsystems/Enabled and Triggered Subsystem','m/B');
         add_block('simulink/Ports & Subsystems/Subsystem','m/S');",
    );
    run(
        &mut e,
        "pt = get_param('m/T','PortHandles'); pb = get_param('m/B','PortHandles'); ps = get_param('m/S','PortHandles');",
    );
    holds(
        &mut e,
        "numel(pt.Inport) == 1 && numel(pt.Trigger) == 1 && isempty(pt.Enable)",
    );
    holds(
        &mut e,
        "numel(pb.Inport) == 1 && numel(pb.Enable) == 1 && numel(pb.Trigger) == 1",
    );
    holds(&mut e, "pb.Enable ~= pb.Trigger");
    holds(
        &mut e,
        "numel(ps.Inport) == 1 && isempty(ps.Enable) && isempty(ps.Trigger)",
    );
    holds(
        &mut e,
        "isequal(get_param('m/B','Ports'), [1 1 1 1 0 0 0 0 0])",
    );
    run(
        &mut e,
        "delete_block('m/B/Enable'); pb = get_param('m/B','PortHandles');",
    );
    holds(
        &mut e,
        "isempty(pb.Enable) && numel(pb.Trigger) == 1 && numel(pb.Inport) == 1",
    );
}

// ------------------------------------------------------------------ Merge

/// Enabled subsystems `m/E1` (passes 10) and `m/E2` (passes 20) into Merge
/// `m/G` -> Out1; E1 is enabled by pulse `m/P` (period 2, width 50 %,
/// delay `delay`), E2 by `m/N` (enable 2).
fn merge_model(e: &mut Engine, delay: &str) {
    model(
        e,
        &format!(
            "add_block('simulink/Ports & Subsystems/Enabled Subsystem','m/E1');
             add_block('simulink/Ports & Subsystems/Enabled Subsystem','m/E2');
             add_block('simulink/Sources/Constant','m/A','Value','10');
             add_block('simulink/Sources/Constant','m/B','Value','20');
             add_block('simulink/Sources/Pulse Generator','m/P','Period','2','PulseWidth','50','PhaseDelay','{delay}');
             add_block('simulink/Sources/Constant','m/One','Value','1');
             add_block('simulink/Math Operations/Sum','m/N','Inputs','+-');
             add_block('simulink/Signal Routing/Merge','m/G');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','A/1','E1/1'); add_line('m','B/1','E2/1');
             add_line('m','P/1','E1/Enable'); add_line('m','One/1','N/1'); add_line('m','P/1','N/2');
             add_line('m','N/1','E2/Enable');
             add_line('m','E1/1','G/1'); add_line('m','E2/1','G/2'); add_line('m','G/1','Out1/1');"
        ),
    );
}

// Merge page: the output is the input of the subsystem that ran last.
// Complementary enables (pulse 1 0 1 0 at t = 0 1 2 3): 10 20 10 20 -
// at t = 2 E1's held output did not change, yet E1 ran.
#[test]
fn merge_follows_the_enabled_subsystem_that_ran() {
    let mut e = Engine::default();
    merge_model(&mut e, "0");
    sim(&mut e, "1", "3");
    holds(&mut e, "isequal(y', [10 20 10 20])");
}

// Merge page: before any driving subsystem ran the output is
// InitialOutput; a subsystem that is never enabled never takes over.
#[test]
fn merge_initial_output_until_a_subsystem_runs() {
    let mut e = Engine::default();
    merge_model(&mut e, "1");
    // E2 never enabled: enable 2 = 0.
    run(
        &mut e,
        "set_param('m/One','Value','0'); set_param('m/N','Inputs','++'); set_param('m/G','InitialOutput','7');",
    );
    run(
        &mut e,
        "delete_line('m','P/1','N/2'); add_line('m','One/1','N/2');",
    );
    sim(&mut e, "1", "3");
    holds(&mut e, "isequal(y', [7 10 10 10])");
}

// --------------------------------------------- For Iterator Subsystem

/// For Iterator Subsystem `m/F` with an external limit: In1 -> It (limit),
/// index -> running sum (states reset each step) -> Out1; In1 is Constant
/// `n` at sample time 0.5.
fn external_model(e: &mut Engine, n: &str) {
    model(
        e,
        &format!(
            "add_block('simulink/Ports & Subsystems/For Iterator Subsystem','m/F');
             delete_line('m/F','In1/1','Out1/1');
             add_block('simulink/Ports & Subsystems/For Iterator','m/F/It','IterationSource','external','ResetStates','reset');
             add_block('simulink/Math Operations/Sum','m/F/S','Inputs','++');
             add_block('simulink/Discrete/Unit Delay','m/F/D');
             add_line('m/F','In1/1','It/1'); add_line('m/F','It/1','S/1'); add_line('m/F','D/1','S/2');
             add_line('m/F','S/1','D/1'); add_line('m/F','S/1','Out1/1');
             add_block('simulink/Sources/Constant','m/C','Value','{n}','SampleTime','0.5');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','F/1'); add_line('m','F/1','Out1/1');"
        ),
    );
}

// For Iterator page: IterationSource 'external' runs N (the input) times
// per step: sum 1..4 = 10, sum 1..7 = 28 (closed form n (n + 1) / 2).
#[test]
fn for_iterator_subsystem_external_limit() {
    let mut e = Engine::default();
    external_model(&mut e, "4");
    sim(&mut e, "0.5", "1");
    holds(&mut e, "isequal(y', [10 10 10])");
    run(&mut e, "set_param('m/C','Value','7');");
    sim(&mut e, "0.5", "1");
    holds(&mut e, "isequal(y', [28 28 28])");
}

// N = 0 runs nothing (output stays 0); a negative or fractional N is an
// error; an external increment stays refused.
#[test]
fn for_iterator_subsystem_external_limit_edges() {
    let mut e = Engine::default();
    external_model(&mut e, "0");
    sim(&mut e, "0.5", "1");
    holds(&mut e, "all(y == 0)");
    run(&mut e, "set_param('m/C','Value','-1');");
    assert_contains(&sim_error(&mut e), "whole number >= 0");
    run(&mut e, "set_param('m/C','Value','2.5');");
    assert_contains(&sim_error(&mut e), "whole number >= 0");
    run(
        &mut e,
        "set_param('m/C','Value','3'); set_param('m/F/It','ExternalIncrement','on');",
    );
    assert_contains(
        &sim_error(&mut e),
        "external increment is not supported yet",
    );
}

// ---------------------------------------------- Function-Call Generator

/// Function-call subsystem `m/F` counting its calls (In1 + delayed sum)
/// fed by Constant 1, called by generator `m/G` (sample time 1,
/// numberOfIterations `n`).
fn call_model(e: &mut Engine, n: &str) {
    model(
        e,
        &format!(
            "add_block('simulink/Ports & Subsystems/Function-Call Subsystem','m/F');
             delete_line('m/F','In1/1','Out1/1');
             add_block('simulink/Math Operations/Sum','m/F/S','Inputs','++');
             add_block('simulink/Discrete/Unit Delay','m/F/D');
             add_line('m/F','In1/1','S/1'); add_line('m/F','D/1','S/2');
             add_line('m/F','S/1','D/1'); add_line('m/F','S/1','Out1/1');
             add_block('simulink/Ports & Subsystems/Trigger','m/F/T','TriggerType','function-call');
             add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Ports & Subsystems/Function-Call Generator','m/G','sample_time','1','numberOfIterations','{n}');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','F/1'); add_line('m','G/1','F/Trigger'); add_line('m','F/1','Out1/1');"
        ),
    );
}

// Function-Call Generator page: numberOfIterations N calls the subsystem N
// times per hit: the counter adds 3 per hit at t = 0, 1, 2 and holds
// between hits (closed form 3 (k + 1) after hit k).
#[test]
fn function_call_generator_calls_n_times_per_hit() {
    let mut e = Engine::default();
    call_model(&mut e, "3");
    sim(&mut e, "0.5", "2");
    holds(&mut e, "isequal(y', [3 3 6 6 9])");
    run(&mut e, "set_param('m/G','numberOfIterations','1');");
    sim(&mut e, "0.5", "2");
    holds(&mut e, "isequal(y', [1 1 2 2 3])");
}

// numberOfIterations must be a positive whole number.
#[test]
fn function_call_generator_bad_number_of_iterations() {
    let mut e = Engine::default();
    call_model(&mut e, "2.5");
    assert_contains(&sim_error(&mut e), "positive whole number");
    run(&mut e, "set_param('m/G','numberOfIterations','0');");
    assert_contains(&sim_error(&mut e), "positive whole number");
    run(&mut e, "set_param('m/G','numberOfIterations','2');");
    sim(&mut e, "1", "1");
    holds(&mut e, "isequal(y', [2 4])");
}
