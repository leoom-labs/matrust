//! Algebraic loops in `sim`: loops of direct-feedthrough blocks are solved
//! in every step by Newton's method, the Algebraic Constraint block, and the
//! AlgebraicLoopMsg diagnostic. Each test compares with the closed-form
//! solution of its loop equation, named in its comment. Behaviour follows
//! the public pages "Algebraic Loop Concepts"
//! (https://www.mathworks.com/help/simulink/ug/algebraic-loops.html) and
//! the Algebraic Constraint and Trigonometric Function block pages
//! (https://www.mathworks.com/help/simulink/slref/algebraicconstraint.html).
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

fn printed(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(done) => done.output.join("\n"),
        Err(err) => panic!("{code}: {err}"),
    }
}

/// Asserts that a MATLAB condition holds.
fn holds(e: &mut Engine, condition: &str) {
    run(e, &format!("ok__ = double(all(all({condition})));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

/// Model `m`: y = u - 0.5 y with u the Clock (Sum and Gain in a loop without
/// a delay), y on Out1.
fn clock_feedback(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','+-');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','0.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Sum/1'); add_line('m','Sum/1','Gain/1');
         add_line('m','Gain/1','Sum/2'); add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array');",
    );
}

// y = u - 0.5 y has the solution y = u / 1.5; with u = t that is t / 1.5 at
// every step.
#[test]
fn blocksim_algloop_linear_feedback_is_solved_in_every_step() {
    let mut e = Engine::default();
    clock_feedback(&mut e);
    let shown = printed(
        &mut e,
        "lastwarn(''); out = sim('m'); [msg, id] = lastwarn;",
    );
    holds(&mut e, "numel(out.tout) == 51 & out.tout(end) == 10");
    holds(&mut e, "abs(out.yout - out.tout/1.5) <= 1e-12");
    // One warning, naming the blocks of the loop and its unknown.
    holds(
        &mut e,
        "strcmp(strrep(msg, newline, ' '), ['Block diagram ''m'' contains 1 algebraic loop(s). Found algebraic loop containing: ''m/Sum'' (algebraic variable) and ''m/Gain''. In such a loop the blocks need each other''s outputs in the same step. To open it, put a block with a state or a delay into the loop, for example a Transfer Fcn, a Unit Delay or a Memory block. As it is, the loop is solved by Newton''s method in every step; if that is intended, set the model parameter AlgebraicLoopMsg to ''none''.'])",
    );
    assert_eq!(shown.matches("algebraic loop(s)").count(), 1, "{shown}");
    // Fault 336: it was one line of 460 characters.
    assert!(shown.lines().all(|l| l.len() <= 100), "{shown}");
    // 'none': the same numbers and no warning.
    let shown = printed(
        &mut e,
        "lastwarn(''); quiet = sim('m','AlgebraicLoopMsg','none'); none = lastwarn;",
    );
    holds(&mut e, "isempty(none) & isequal(quiet.yout, out.yout)");
    assert!(!shown.contains("lgebraic"), "{shown}");
    // 'error': the loop stops the run, named block by block.
    let err = error(&mut e, "sim('m','AlgebraicLoopMsg','error');");
    assert!(
        err.contains("Algebraic loop in 'm': 'm/Sum' -> 'm/Gain' -> 'm/Sum'")
            && err.contains("AlgebraicLoopMsg is 'error'"),
        "{err}"
    );
    let err = error(&mut e, "sim('m','AlgebraicLoopMsg','loud');");
    assert!(
        err.contains("'AlgebraicLoopMsg'") && err.contains("'none', 'warning' or 'error'"),
        "{err}"
    );
    // The model setting works like the run's.
    run(
        &mut e,
        "set_param('m','AlgebraicLoopMsg','none'); lastwarn(''); again = sim('m'); none = lastwarn;",
    );
    holds(&mut e, "isempty(none) & isequal(again.yout, out.yout)");
    // A variable-step and a fixed-step discrete run give the same loop.
    run(
        &mut e,
        "f = sim('m','Solver','FixedStepDiscrete','FixedStep','0.25','StopTime','2');",
    );
    holds(
        &mut e,
        "numel(f.tout) == 9 & abs(f.yout - f.tout/1.5) <= 1e-12",
    );
}

// Algebraic Constraint with f(z) = z^2 - 2 (Product z*z, Constant -2, Sum):
// z = sqrt(2) from the initial guess 1, -sqrt(2) from -1.
#[test]
fn blocksim_algloop_algebraic_constraint_finds_the_square_root_of_two() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Math Operations/Algebraic Constraint','m/AC','InitialGuess','1');
         add_block('simulink/Math Operations/Product','m/Sq');
         add_block('simulink/Sources/Constant','m/C','Value','-2');
         add_block('simulink/Math Operations/Sum','m/Sum');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','AC/1','Sq/1'); add_line('m','AC/1','Sq/2');
         add_line('m','Sq/1','Sum/1'); add_line('m','C/1','Sum/2');
         add_line('m','Sum/1','AC/1'); add_line('m','AC/1','Out1/1');
         set_param('m','SaveFormat','Array','AlgebraicLoopMsg','none');
         out = sim('m');",
    );
    holds(
        &mut e,
        "numel(out.tout) == 51 & abs(out.yout - sqrt(2)) <= 1e-10",
    );
    run(
        &mut e,
        "set_param('m/AC','InitialGuess','-1'); neg = sim('m');",
    );
    holds(&mut e, "abs(neg.yout + sqrt(2)) <= 1e-10");
    // One unknown per element of the initial guess.
    run(
        &mut e,
        "set_param('m/AC','InitialGuess','[1 -1 3]'); both = sim('m','StopTime','1');",
    );
    holds(&mut e, "isequal(size(both.yout), [51 3])");
    holds(&mut e, "abs(both.yout - sqrt(2)*[1 -1 1]) <= 1e-10");
    // Constraint 'f(z) = z': z^2 - 2 = z has the roots 2 and -1.
    run(
        &mut e,
        "set_param('m/AC','InitialGuess','3','Constraint','f(z) = z'); two = sim('m','StopTime','1');
         set_param('m/AC','InitialGuess','-3'); one = sim('m','StopTime','1');",
    );
    holds(
        &mut e,
        "abs(two.yout - 2) <= 1e-10 & abs(one.yout + 1) <= 1e-10",
    );
    // The block counts as an algebraic loop for the diagnostic.
    run(
        &mut e,
        "set_param('m','AlgebraicLoopMsg','warning'); lastwarn(''); sim('m'); msg = lastwarn;",
    );
    holds(
        &mut e,
        "contains(msg, 'contains 1 algebraic loop(s)') & contains(msg, '''m/AC'' (algebraic variable)')",
    );
    let err = error(&mut e, "sim('m','AlgebraicLoopMsg','error');");
    assert!(err.contains("Algebraic loop in 'm'"), "{err}");
}

// y = cos(y) + 0 t: the fixed point of the cosine, the Dottie number
// 0.7390851332151607 (OEIS A003957), at every step.
#[test]
fn blocksim_algloop_nonlinear_loop_reaches_the_dottie_number() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Zero','Gain','0');
         add_block('simulink/Math Operations/Trigonometric Function','m/Cos','Operator','cos');
         add_block('simulink/Math Operations/Sum','m/Sum');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Zero/1'); add_line('m','Cos/1','Sum/1');
         add_line('m','Zero/1','Sum/2'); add_line('m','Sum/1','Cos/1');
         add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array','AlgebraicLoopMsg','none');
         out = sim('m');",
    );
    holds(
        &mut e,
        "numel(out.tout) == 51 & abs(out.yout - 0.7390851332151607) <= 1e-12",
    );
}

// x' = -y with y = x - 0.2 y, so y = x / 1.2 and x(t) = exp(-t / 1.2) from
// x(0) = 1: the loop is solved in every minor step of the solver.
#[test]
fn blocksim_algloop_loop_inside_a_continuous_model() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','+-');
         add_block('simulink/Math Operations/Gain','m/Fifth','Gain','0.2');
         add_block('simulink/Math Operations/Gain','m/Minus','Gain','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_block('simulink/Sinks/Out1','m/Out2');
         add_line('m','X/1','Sum/1'); add_line('m','Sum/1','Fifth/1');
         add_line('m','Fifth/1','Sum/2'); add_line('m','Sum/1','Minus/1');
         add_line('m','Minus/1','X/1');
         add_line('m','X/1','Out1/1'); add_line('m','Sum/1','Out2/1');
         set_param('m','SaveFormat','Array','AlgebraicLoopMsg','none','Solver','ode45');
         out = sim('m'); x = out.yout(:,1); y = out.yout(:,2);",
    );
    // Within 10 * RelTol (1e-3).
    holds(&mut e, "out.tout(end) == 10 & numel(out.tout) > 20");
    holds(
        &mut e,
        "abs(x - exp(-out.tout/1.2)) <= 1e-2*exp(-out.tout/1.2)",
    );
    // The loop itself is exact at every row: y = x / 1.2.
    holds(&mut e, "abs(y - x/1.2) <= 1e-12");
    // A tight tolerance shows the loop does not limit the accuracy.
    run(
        &mut e,
        "tight = sim('m','RelTol','1e-9','AbsTol','1e-12'); xt = tight.yout(:,1);",
    );
    holds(
        &mut e,
        "abs(xt - exp(-tight.tout/1.2)) <= 1e-8*exp(-tight.tout/1.2)",
    );
    // Fixed step: ode4 with h = 0.01 is accurate to about h^4.
    run(
        &mut e,
        "fixed = sim('m','Solver','ode4','FixedStep','0.01','StopTime','2'); xf = fixed.yout(:,1);",
    );
    holds(
        &mut e,
        "numel(fixed.tout) == 201 & abs(xf - exp(-fixed.tout/1.2)) <= 1e-9",
    );
    // A stiff solver evaluates the loop inside its own Newton iteration.
    run(
        &mut e,
        "stiff = sim('m','Solver','ode15s'); xs = stiff.yout(:,1);",
    );
    holds(
        &mut e,
        "abs(xs - exp(-stiff.tout/1.2)) <= 1e-2*exp(-stiff.tout/1.2)",
    );
}

// y = y + 1 has no solution: the run stops at the first step with an error
// naming the blocks of the loop and the time.
#[test]
fn blocksim_algloop_loop_without_a_solution_names_its_blocks() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Math Operations/Sum','m/Sum');
         add_block('simulink/Math Operations/Gain','m/Gain');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','One/1','Sum/1'); add_line('m','Gain/1','Sum/2');
         add_line('m','Sum/1','Gain/1'); add_line('m','Sum/1','Out1/1');
         set_param('m','AlgebraicLoopMsg','none');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains(
            "The algebraic loop of 'm/Sum' and 'm/Gain' in 'm' cannot be solved at time 0"
        ),
        "{err}"
    );
    // The error can be caught; the model still runs once the loop has a
    // solution (y = 1 + 0.5 y, y = 2).
    run(
        &mut e,
        "try, sim('m'); caught = ''; catch err, caught = err.message; end
         set_param('m/Gain','Gain','0.5'); out = sim('m','SaveFormat','Array','StopTime','1');",
    );
    holds(&mut e, "contains(caught, 'cannot be solved at time 0')");
    holds(&mut e, "abs(out.yout - 2) <= 1e-12");
    // A block that feeds itself is a loop of one: y = 1 + y.
    run(
        &mut e,
        "new_system('s');
         add_block('simulink/Sources/Constant','s/One');
         add_block('simulink/Math Operations/Sum','s/Sum');
         add_line('s','One/1','Sum/1'); add_line('s','Sum/1','Sum/2');
         set_param('s','AlgebraicLoopMsg','none');",
    );
    let err = error(&mut e, "sim('s');");
    assert!(
        err.contains("The algebraic loop of 's/Sum' in 's' cannot be solved at time 0"),
        "{err}"
    );
    // y = 1 - y feeds itself too and has the solution 0.5.
    run(
        &mut e,
        "set_param('s/Sum','Inputs','+-'); add_block('simulink/Sinks/Out1','s/Out1');
         add_line('s','Sum/1','Out1/1'); half = sim('s','SaveFormat','Array','StopTime','1');",
    );
    holds(&mut e, "abs(half.yout - 0.5) <= 1e-12");
}

// Vector loops. Element by element: y = c - 0.5 y gives y = c / 1.5.
// Coupled through a matrix gain: y = c - K y gives (I + K) y = c.
#[test]
fn blocksim_algloop_vector_loops() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','[3 6 9]');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','+-');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','0.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','Sum/1'); add_line('m','Sum/1','Gain/1');
         add_line('m','Gain/1','Sum/2'); add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array','AlgebraicLoopMsg','none','StopTime','1');
         out = sim('m');",
    );
    holds(&mut e, "isequal(size(out.yout), [51 3])");
    holds(&mut e, "abs(out.yout - [2 4 6]) <= 1e-12");
    run(
        &mut e,
        "K = [0 0.5 1; 0.25 0 -2; 3 1 0.5]; c = [1; -2; 4];
         set_param('m/C','Value','c'); set_param('m/Gain','Gain','K','Multiplication','Matrix(K*u)');
         coupled = sim('m'); expected = ((eye(3) + K) \\ c)';",
    );
    holds(&mut e, "abs(coupled.yout - expected) <= 1e-12");
    // The unknowns of one loop are bounded (its Jacobian is dense).
    run(
        &mut e,
        "set_param('m/C','Value','ones(1,1001)'); set_param('m/Gain','Gain','0.5','Multiplication','Element-wise(K.*u)');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("The algebraic loop of 'm/Sum' and 'm/Gain' has 1001 unknowns")
            && err.contains("the limit is 1000"),
        "{err}"
    );
}

// The loop is broken where the fewest values become unknowns: y = sum(k y)
// + 1 with k = [0.1 0.2 0.3] is one scalar equation, y = 1 / 0.4, although
// the Gain output is a vector.
#[test]
fn blocksim_algloop_breaks_the_loop_at_the_narrowest_signal() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','[0.1 0.2 0.3]');
         add_block('simulink/Math Operations/Sum','m/Total','Inputs','+');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Math Operations/Sum','m/Sum');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Gain/1','Total/1'); add_line('m','Total/1','Sum/1');
         add_line('m','One/1','Sum/2'); add_line('m','Sum/1','Gain/1');
         add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','1');
         lastwarn(''); out = sim('m'); msg = lastwarn;",
    );
    holds(&mut e, "abs(out.yout - 2.5) <= 1e-12");
    holds(
        &mut e,
        "contains(msg, '''m/Gain'', ''m/Total'' (algebraic variable) and ''m/Sum''')",
    );
}

// Two loops that share a block need one unknown; two loops that do not
// touch are solved one after the other.
// Shared: a = 1 + b, c = 0.5 b, b = 0.25 a - c  =>  b = 0.25 / 1.25 = 0.2.
// Chained: y1 = 1 - 0.5 y1 = 2/3 feeds y2 = y1 - 0.25 y2 = y1 / 1.25.
#[test]
fn blocksim_algloop_several_loops() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Math Operations/Sum','m/A');
         add_block('simulink/Math Operations/Gain','m/Quarter','Gain','0.25');
         add_block('simulink/Math Operations/Sum','m/B','Inputs','+-');
         add_block('simulink/Math Operations/Gain','m/C','Gain','0.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','One/1','A/1'); add_line('m','B/1','A/2');
         add_line('m','A/1','Quarter/1'); add_line('m','Quarter/1','B/1');
         add_line('m','C/1','B/2'); add_line('m','B/1','C/1');
         add_line('m','B/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','1');
         lastwarn(''); out = sim('m'); msg = lastwarn;",
    );
    holds(&mut e, "abs(out.yout - 0.2) <= 1e-12");
    // One loop (the blocks are strongly connected) with one unknown.
    holds(
        &mut e,
        "contains(msg, 'contains 1 algebraic loop(s)') & numel(strfind(msg, '(algebraic variable)')) == 1 & contains(msg, '''m/B'' (algebraic variable)')",
    );
    run(
        &mut e,
        "new_system('n');
         add_block('simulink/Sources/Constant','n/One');
         add_block('simulink/Math Operations/Sum','n/S1','Inputs','+-');
         add_block('simulink/Math Operations/Gain','n/G1','Gain','0.5');
         add_block('simulink/Math Operations/Sum','n/S2','Inputs','+-');
         add_block('simulink/Math Operations/Gain','n/G2','Gain','0.25');
         add_block('simulink/Sinks/Out1','n/Out1');
         add_block('simulink/Sinks/Out1','n/Out2');
         add_line('n','One/1','S1/1'); add_line('n','S1/1','G1/1'); add_line('n','G1/1','S1/2');
         add_line('n','S1/1','S2/1'); add_line('n','S2/1','G2/1'); add_line('n','G2/1','S2/2');
         add_line('n','S1/1','Out1/1'); add_line('n','S2/1','Out2/1');
         set_param('n','SaveFormat','Array','StopTime','1');
         lastwarn(''); two = sim('n'); msg = lastwarn;",
    );
    holds(&mut e, "abs(two.yout(:,1) - 2/3) <= 1e-12");
    holds(&mut e, "abs(two.yout(:,2) - 2/3/1.25) <= 1e-12");
    holds(
        &mut e,
        "contains(msg, 'contains 2 algebraic loop(s)') & numel(strfind(msg, 'Found algebraic loop containing')) == 2",
    );
}

// A loop through a block that changes mode: y = u - 0.5 sat(y) with the
// Saturation limits +-0.5 and u = t. While |y| <= 0.5, y = t / 1.5 (until
// t = 0.75); after that y = t - 0.25.
#[test]
fn blocksim_algloop_loop_through_a_saturation() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','+-');
         add_block('simulink/Discontinuities/Saturation','m/Sat');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','0.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Sum/1'); add_line('m','Sum/1','Sat/1');
         add_line('m','Sat/1','Gain/1'); add_line('m','Gain/1','Sum/2');
         add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array','AlgebraicLoopMsg','none','StopTime','2');
         out = sim('m','Solver','FixedStepDiscrete','FixedStep','0.05');
         t = out.tout; expected = t - 0.25; expected(t <= 0.75) = t(t <= 0.75)/1.5;",
    );
    holds(&mut e, "numel(t) == 41 & abs(out.yout - expected) <= 1e-12");
    // Variable step: the same curve at the rows the solver chooses.
    run(
        &mut e,
        "v = sim('m'); tv = v.tout; ev = tv - 0.25; ev(tv <= 0.75) = tv(tv <= 0.75)/1.5;",
    );
    holds(&mut e, "tv(end) == 2 & abs(v.yout - ev) <= 1e-9");
}

// An Algebraic Constraint whose input does not depend on its output has
// nothing to solve; neither do unequal widths of f(z) and z.
#[test]
fn blocksim_algloop_constraint_errors_name_the_block() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C');
         add_block('simulink/Math Operations/Algebraic Constraint','m/AC');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','AC/1'); add_line('m','AC/1','Out1/1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/AC': the input f(z) does not depend on the output z"),
        "{err}"
    );
    // f(z) = sum(z) - 1 is one equation for two unknowns.
    run(
        &mut e,
        "new_system('w');
         add_block('simulink/Math Operations/Algebraic Constraint','w/AC','InitialGuess','[1 2]');
         add_block('simulink/Math Operations/Sum','w/Total','Inputs','+');
         add_block('simulink/Sources/Constant','w/C');
         add_block('simulink/Math Operations/Sum','w/Sum','Inputs','+-');
         add_line('w','AC/1','Total/1'); add_line('w','Total/1','Sum/1');
         add_line('w','C/1','Sum/2'); add_line('w','Sum/1','AC/1');
         set_param('w','AlgebraicLoopMsg','none');",
    );
    let err = error(&mut e, "sim('w');");
    assert!(
        err.contains("Error in 'w/AC': the input f(z) has dimensions [1] and the output z"),
        "{err}"
    );
    let err = error(
        &mut e,
        "set_param('w/AC','Solver','Trust region'); sim('w');",
    );
    assert!(
        err.contains("Error in 'w/AC'") && err.contains("not supported yet"),
        "{err}"
    );
    // f(z) = z^2 + 1 has no real root: the run names the loop and the time.
    run(
        &mut e,
        "new_system('r');
         add_block('simulink/Math Operations/Algebraic Constraint','r/AC','InitialGuess','3');
         add_block('simulink/Math Operations/Product','r/Sq');
         add_block('simulink/Sources/Constant','r/C');
         add_block('simulink/Math Operations/Sum','r/Sum');
         add_line('r','AC/1','Sq/1'); add_line('r','AC/1','Sq/2');
         add_line('r','Sq/1','Sum/1'); add_line('r','C/1','Sum/2'); add_line('r','Sum/1','AC/1');
         set_param('r','AlgebraicLoopMsg','none');",
    );
    let err = error(&mut e, "sim('r');");
    assert!(
        err.contains(
            "The algebraic loop of 'r/AC', 'r/Sq' and 'r/Sum' in 'r' cannot be solved at time 0"
        ),
        "{err}"
    );
}
