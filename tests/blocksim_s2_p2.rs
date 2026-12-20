//! Block simulation stage 2, piece `p2`: Function-Call Subsystem +
//! Function-Call Generator, If + If Action Subsystem, Switch Case + Switch
//! Case Action Subsystem, For Iterator Subsystem and While Iterator
//! Subsystem, through the model API (new_system, add_block, set_param,
//! add_line, sim). Behaviour follows the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/if.html, switchcase.html,
//! functioncallgenerator.html, foriteratorsubsystem.html,
//! whileiteratorsubsystem.html); expected values are the closed forms named
//! in each test's comment.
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

/// A new model `m` saving its outputs as an array.
fn base(e: &mut Engine) {
    run(
        e,
        "bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array');",
    );
}

/// Runs `m` at a fixed step of 0.5 from 0 to `stop`.
fn sim(e: &mut Engine, stop: &str) {
    run(
        e,
        &format!(
            "out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','{stop}'); t = out.tout; y = out.yout;"
        ),
    );
}

fn sim_error(e: &mut Engine) -> String {
    error(
        e,
        "sim('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
    )
}

/// Subsystem `m/<name>` copied from library row `row`, with `body` (MATLAB
/// code, '%s' standing for the subsystem path) replacing In1 -> Out1.
fn subsystem(e: &mut Engine, row: &str, name: &str, body: &str) {
    run(
        e,
        &format!(
            "add_block('simulink/Ports & Subsystems/{row}','m/{name}');
             delete_line('m/{name}','In1/1','Out1/1');
             {}",
            body.replace("%s", &format!("m/{name}"))
        ),
    );
}

/// Counter inside `%s`: In1 + (Unit Delay of the sum) -> Out1.
const COUNTER: &str = "add_block('simulink/Math Operations/Sum','%s/S','Inputs','++');
     add_block('simulink/Discrete/Unit Delay','%s/D');
     add_line('%s','In1/1','S/1'); add_line('%s','D/1','S/2');
     add_line('%s','S/1','D/1'); add_line('%s','S/1','Out1/1');";

/// Function-call subsystem `m/F` (a COUNTER) fed by Constant 1 and called
/// by generator `m/G` with sample time `ts`.
fn function_call_model(e: &mut Engine, ts: &str) {
    base(e);
    subsystem(
        e,
        "Function-Call Subsystem",
        "F",
        &format!(
            "{COUNTER} add_block('simulink/Ports & Subsystems/Trigger','%s/T','TriggerType','function-call');"
        ),
    );
    run(
        e,
        &format!(
            "add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Ports & Subsystems/Function-Call Generator','m/G','sample_time','{ts}');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','F/1'); add_line('m','G/1','F/Trigger'); add_line('m','F/1','Out1/1');"
        ),
    );
}

#[test]
fn function_call_subsystem_counts_its_calls() {
    // Called at t = 0, 1, 2, 3 (sample time 1): the counter reads k + 1
    // after call k and holds between calls (closed form).
    let mut e = Engine::default();
    function_call_model(&mut e, "1");
    // Stage 2 q3: the call input is listed under .Trigger, not .Inport.
    holds(&mut e, "numel(get_param('m/F','PortHandles').Inport) == 1");
    holds(&mut e, "numel(get_param('m/F','PortHandles').Trigger) == 1");
    sim(&mut e, "3");
    holds(&mut e, "abs(y(:,1)' - [1 1 2 2 3 3 4]) < 1e-12");
}

#[test]
fn function_call_generator_sample_time_sets_the_call_rate() {
    // Sample time 2: calls at t = 0, 2, 4 -> counter 1, 2, 3 (closed form).
    let mut e = Engine::default();
    function_call_model(&mut e, "2");
    sim(&mut e, "4");
    holds(&mut e, "abs(y(:,1)' - [1 1 1 1 2 2 2 2 3]) < 1e-12");
}

#[test]
fn function_call_subsystem_driver_and_rate_errors() {
    let mut e = Engine::default();
    function_call_model(&mut e, "1");
    // A block inside must inherit its sample time.
    run(&mut e, "set_param('m/F/D','SampleTime','0.5');");
    assert_contains(&sim_error(&mut e), "must inherit its sample time");
    run(&mut e, "set_param('m/F/D','SampleTime','-1');");
    // Stage 2 q3: N calls per hit run (tests/blocksim_s2_q3.rs).
    run(&mut e, "set_param('m/G','numberOfIterations','2');");
    sim(&mut e, "1");
    run(&mut e, "set_param('m/G','numberOfIterations','0');");
    assert_contains(&sim_error(&mut e), "positive whole number");
    // The call must come from a Function-Call Generator.
    run(
        &mut e,
        "delete_line('m','G/1','F/Trigger'); add_block('simulink/Sources/Constant','m/K');
         add_line('m','K/1','F/Trigger');",
    );
    assert_contains(&sim_error(&mut e), "driven by a Function-Call Generator");
}

/// Action subsystem `m/<name>`: In1 -> Gain `k` -> Out1, with an Action
/// Port.
fn action_subsystem(e: &mut Engine, row: &str, name: &str, k: &str) {
    subsystem(
        e,
        row,
        name,
        &format!(
            "add_block('simulink/Math Operations/Gain','%s/K','Gain','{k}');
             add_line('%s','In1/1','K/1'); add_line('%s','K/1','Out1/1');
             add_block('simulink/Ports & Subsystems/Action Port','%s/A');"
        ),
    );
}

#[test]
fn if_action_subsystems_follow_the_condition() {
    // Clock t into If (u1 > 1, else): A = 2t runs while t > 1 (output 0
    // before it first runs), B = -t runs while t <= 1 and then holds -1
    // (closed form).
    let mut e = Engine::default();
    base(&mut e);
    action_subsystem(&mut e, "If Action Subsystem", "A", "2");
    action_subsystem(&mut e, "If Action Subsystem", "B", "-1");
    run(
        &mut e,
        "add_block('simulink/Sources/Clock','m/T');
         add_block('simulink/Ports & Subsystems/If','m/If','IfExpression','u1 > 1');
         add_block('simulink/Sinks/Out1','m/Out1'); add_block('simulink/Sinks/Out1','m/Out2');
         add_line('m','T/1','If/1'); add_line('m','T/1','A/1'); add_line('m','T/1','B/1');
         add_line('m','If/1','A/2'); add_line('m','If/2','B/2');
         add_line('m','A/1','Out1/1'); add_line('m','B/1','Out2/1');",
    );
    holds(
        &mut e,
        "numel(get_param('m/If','PortHandles').Outport) == 2",
    );
    sim(&mut e, "3");
    holds(&mut e, "abs(y(:,1)' - [0 0 0 3 4 5 6]) < 1e-12");
    holds(&mut e, "abs(y(:,2)' - [0 -0.5 -1 -1 -1 -1 -1]) < 1e-12");
}

#[test]
fn if_elseif_ports_and_condition_errors() {
    // u1 > 2 | elseif u1 < -1, u2(2) == 7 | else: three conditions plus
    // else = 4 outputs; the first condition that holds wins (closed form).
    let mut e = Engine::default();
    base(&mut e);
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','-3');
         add_block('simulink/Sources/Constant','m/V','Value','[1 7]');
         add_block('simulink/Ports & Subsystems/If','m/If','NumInputs','2', 'IfExpression','u1 > 2','ElseIfExpressions','u1 < -1, u2(2) == 7');
         add_line('m','C/1','If/1'); add_line('m','V/1','If/2');
         for k = 1:4, add_block('simulink/Sinks/Out1',sprintf('m/O%d',k)); add_line('m',sprintf('If/%d',k),sprintf('O%d/1',k)); end",
    );
    holds(
        &mut e,
        "numel(get_param('m/If','PortHandles').Outport) == 4",
    );
    sim(&mut e, "1");
    holds(&mut e, "isequal(y(1,:), [0 1 0 0])");
    // A condition that reads a missing input, a bad index, bad text.
    run(&mut e, "set_param('m/If','IfExpression','u3 > 0');");
    assert_contains(&sim_error(&mut e), "uses u3");
    run(&mut e, "set_param('m/If','IfExpression','u2(5) > 0');");
    assert_contains(&sim_error(&mut e), "input 2 has 2 element(s)");
    run(&mut e, "set_param('m/If','IfExpression','u1 >');");
    assert_contains(&sim_error(&mut e), "cannot parse the condition");
    // An Action port driven by something else than If / Switch Case.
    base(&mut e);
    action_subsystem(&mut e, "If Action Subsystem", "A", "2");
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C');
         add_line('m','C/1','A/1'); add_line('m','C/1','A/2');",
    );
    assert_contains(
        &sim_error(&mut e),
        "must be driven by an output of an If or Switch Case block",
    );
}

#[test]
fn switch_case_action_subsystem_picks_the_case() {
    // Clock t truncated: 0 0 1 1 2 2 3. Cases {1, [2 3]} + default:
    // output 1 is on at t = 1, 1.5; the case-2 subsystem (10 t) runs from
    // t = 2 on, 0 before (closed form).
    let mut e = Engine::default();
    base(&mut e);
    action_subsystem(&mut e, "Switch Case Action Subsystem", "A", "10");
    run(
        &mut e,
        "add_block('simulink/Sources/Clock','m/T');
         add_block('simulink/Ports & Subsystems/Switch Case','m/SC','CaseConditions','{1, [2 3]}');
         add_block('simulink/Sinks/Out1','m/Out1'); add_block('simulink/Sinks/Out1','m/Out2');
         add_block('simulink/Sinks/Out1','m/Out3');
         add_line('m','T/1','SC/1'); add_line('m','T/1','A/1'); add_line('m','SC/2','A/2');
         add_line('m','A/1','Out1/1'); add_line('m','SC/1','Out2/1'); add_line('m','SC/3','Out3/1');",
    );
    holds(
        &mut e,
        "numel(get_param('m/SC','PortHandles').Outport) == 3",
    );
    sim(&mut e, "3");
    holds(&mut e, "abs(y(:,1)' - [0 0 0 0 20 25 30]) < 1e-12");
    holds(&mut e, "isequal(y(:,2)', [0 0 1 1 0 0 0])");
    holds(&mut e, "isequal(y(:,3)', [1 1 0 0 0 0 0])");
}

#[test]
fn switch_case_bad_cases_and_vector_input_are_refused() {
    let mut e = Engine::default();
    base(&mut e);
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','2');
         add_block('simulink/Ports & Subsystems/Switch Case','m/SC','ShowDefaultCase','off');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','SC/1'); add_line('m','SC/1','Out1/1');",
    );
    // No default port: one output only; input 2 matches no case -> 0.
    holds(
        &mut e,
        "numel(get_param('m/SC','PortHandles').Outport) == 1",
    );
    sim(&mut e, "1");
    holds(&mut e, "all(y == 0)");
    run(&mut e, "set_param('m/SC','CaseConditions','{1.5}');");
    assert_contains(&sim_error(&mut e), "must hold whole numbers");
    run(
        &mut e,
        "set_param('m/SC','CaseConditions','{2}'); set_param('m/C','Value','[2 3]');",
    );
    assert_contains(&sim_error(&mut e), "must be a scalar");
}

/// For Iterator Subsystem `m/F`: In1 times the iteration number, summed over
/// the iterations by a Sum / Unit Delay accumulator -> Out1.
fn for_model(e: &mut Engine, source: &str) {
    base(e);
    subsystem(
        e,
        "For Iterator Subsystem",
        "F",
        "add_block('simulink/Ports & Subsystems/For Iterator','%s/It');
         add_block('simulink/Math Operations/Product','%s/P');
         add_block('simulink/Math Operations/Sum','%s/S','Inputs','++');
         add_block('simulink/Discrete/Unit Delay','%s/D');
         add_line('%s','In1/1','P/1'); add_line('%s','It/1','P/2');
         add_line('%s','P/1','S/1'); add_line('%s','D/1','S/2');
         add_line('%s','S/1','D/1'); add_line('%s','S/1','Out1/1');",
    );
    run(
        e,
        &format!(
            "add_block({source}); add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','F/1'); add_line('m','F/1','Out1/1');"
        ),
    );
}

#[test]
fn for_iterator_subsystem_sums_the_index() {
    // 2 * (1 + 2 + 3 + 4 + 5) = 30 per step with states reset each step;
    // zero-based: 2 * (0 + ... + 4) = 20; states held across steps: the
    // n-th step (Constant at sample time 0.5) gives 30 n (closed form).
    let mut e = Engine::default();
    for_model(
        &mut e,
        "'simulink/Sources/Constant','m/C','Value','2','SampleTime','0.5'",
    );
    run(&mut e, "set_param('m/F/It','ResetStates','reset');");
    sim(&mut e, "1");
    holds(&mut e, "abs(y' - [30 30 30]) < 1e-12");
    run(&mut e, "set_param('m/F/It','IndexMode','Zero-based');");
    sim(&mut e, "1");
    holds(&mut e, "abs(y' - [20 20 20]) < 1e-12");
    run(
        &mut e,
        "set_param('m/F/It','IndexMode','One-based','ResetStates','held');",
    );
    sim(&mut e, "1");
    holds(&mut e, "abs(y' - [30 60 90]) < 1e-12");
}

#[test]
fn for_iterator_subsystem_limits_and_contents_edges() {
    let mut e = Engine::default();
    for_model(
        &mut e,
        "'simulink/Sources/Constant','m/C','Value','2','SampleTime','0.5'",
    );
    // Zero iterations: the output keeps its initial 0.
    run(&mut e, "set_param('m/F/It','IterationLimit','0');");
    sim(&mut e, "1");
    holds(&mut e, "all(y == 0)");
    run(&mut e, "set_param('m/F/It','IterationLimit','-1');");
    assert_contains(&sim_error(&mut e), "must be a whole number");
    run(&mut e, "set_param('m/F/It','IterationLimit','5');");
    run(&mut e, "set_param('m/F/D','SampleTime','1');");
    assert_contains(&sim_error(&mut e), "must inherit its sample time");
    run(&mut e, "set_param('m/F/D','SampleTime','-1');");
    // Continuous states and a second iterator block are refused.
    run(
        &mut e,
        "add_block('simulink/Continuous/Integrator','m/F/I'); add_line('m/F','P/1','I/1');
         add_block('simulink/Sinks/Terminator','m/F/X'); add_line('m/F','I/1','X/1');",
    );
    assert_contains(&sim_error(&mut e), "continuous states");
    run(
        &mut e,
        "add_block('simulink/Ports & Subsystems/For Iterator','m/F/It2');",
    );
    assert_contains(
        &sim_error(&mut e),
        "exactly one For Iterator or While Iterator",
    );
}

/// While Iterator Subsystem `m/W` showing its iteration number k:
/// cond = saturate(u - k^2, 0, 1), output k (the iterations it ran).
fn while_model(e: &mut Engine, u: &str) {
    base(e);
    subsystem(
        e,
        "While Iterator Subsystem",
        "W",
        "add_block('simulink/Ports & Subsystems/While Iterator','%s/It','ShowIterationPort','on');
         add_block('simulink/Math Operations/Product','%s/P');
         add_block('simulink/Math Operations/Sum','%s/S','Inputs','+-');
         add_block('simulink/Discontinuities/Saturation','%s/Sat','UpperLimit','1','LowerLimit','0');
         add_line('%s','It/1','P/1'); add_line('%s','It/1','P/2');
         add_line('%s','In1/1','S/1'); add_line('%s','P/1','S/2');
         add_line('%s','S/1','Sat/1'); add_line('%s','Sat/1','It/1');
         add_line('%s','It/1','Out1/1');",
    );
    run(
        e,
        &format!(
            "add_block('simulink/Sources/Constant','m/C','Value','{u}');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','W/1'); add_line('m','W/1','Out1/1');"
        ),
    );
}

#[test]
fn while_iterator_subsystem_runs_until_the_condition_fails() {
    // do-while: iterations go on while k^2 < u, so the count is the least
    // k with k^2 >= u: ceil(sqrt(10)) = 4, ceil(sqrt(30)) = 6 (closed form);
    // MaxIters 3 stops at 3.
    let mut e = Engine::default();
    while_model(&mut e, "10");
    run(&mut e, "set_param('m/W/It','MaxIters','100');");
    sim(&mut e, "1");
    holds(&mut e, "all(y == 4)");
    run(&mut e, "set_param('m/C','Value','30');");
    sim(&mut e, "1");
    holds(&mut e, "all(y == 6)");
    run(&mut e, "set_param('m/W/It','MaxIters','3');");
    sim(&mut e, "1");
    holds(&mut e, "all(y == 3)");
}

#[test]
fn while_iterator_subsystem_initial_condition_and_errors() {
    let mut e = Engine::default();
    while_model(&mut e, "10");
    // 'while' with IC false: no iteration, the output stays 0; IC true:
    // the same count as do-while (closed form).
    run(
        &mut e,
        "set_param('m/W/It','WhileBlockType','while');
         add_block('simulink/Ports & Subsystems/In1','m/W/IC');
         add_line('m/W','IC/1','It/2');
         add_block('simulink/Sources/Constant','m/IC','Value','0');
         add_line('m','IC/1','W/2');",
    );
    holds(&mut e, "numel(get_param('m/W','PortHandles').Inport) == 2");
    sim(&mut e, "1");
    holds(&mut e, "all(y == 0)");
    run(&mut e, "set_param('m/IC','Value','1');");
    sim(&mut e, "1");
    holds(&mut e, "all(y == 4)");
    run(&mut e, "set_param('m/W/It','MaxIters','0');");
    assert_contains(&sim_error(&mut e), "or -1 for no limit");
    // No limit and a condition that never turns false.
    run(
        &mut e,
        "set_param('m/W/It','MaxIters','-1'); set_param('m/C','Value','1e15');
         set_param('m/W/Sat','LowerLimit','0.5');",
    );
    assert_contains(&sim_error(&mut e), "without its condition turning false");
}
