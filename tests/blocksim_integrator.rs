//! The Integrator options through `sim`: external reset (rising, falling,
//! either, level, level hold), external initial condition, output limits
//! with the saturation port, wrapped state, state port, and the Integrator
//! Limited preset. Each test builds its model with the model-building API
//! and compares with an analytic solution named in its comment. Block
//! behaviour follows the public reference page
//! https://www.mathworks.com/help/simulink/slref/integrator.html.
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
        other => {
            let _ = e.execute(&format!("disp({condition})"));
            panic!("{condition} is false ({other:?})")
        }
    }
}

/// Constant 1 -> Integrator `Int` (with `options`) -> Out1 in model `m`,
/// saved as an array. `reset` (a library path with its settings, named
/// `m/R`) drives the reset port when given.
fn integrating_one(e: &mut Engine, options: &str, reset: Option<&str>) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/One');
             add_block('simulink/Continuous/Integrator','m/Int'{options});
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','One/1','Int/1'); add_line('m','Int/1','Out1/1');
             set_param('m','SaveFormat','Array');"
        ),
    );
    if let Some(reset) = reset {
        run(
            e,
            &format!("add_block({reset}); add_line('m','R/1','Int/2');"),
        );
    }
}

/// Position `P` (initial height 10) and velocity `V` integrators under
/// gravity 9.81; root outputs: position, velocity.
fn falling_ball(e: &mut Engine, velocity_options: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/G','Value','-9.81');
             add_block('simulink/Continuous/Integrator','m/V'{velocity_options});
             add_block('simulink/Continuous/Integrator','m/P','InitialCondition','10','ShowStatePort','on');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_block('simulink/Sinks/Out1','m/Out2');
             add_line('m','G/1','V/1'); add_line('m','V/1','P/1');
             add_line('m','P/1','Out1/1'); add_line('m','V/1','Out2/1');
             set_param('m','SaveFormat','Array','Solver','ode45','RelTol','1e-8','AbsTol','1e-10');"
        ),
    );
}

// Bouncing ball, analytic: free fall from h0 = 10 with g = 9.81 lands at
// t1 = sqrt(2 h0 / g) with speed v1 = g t1; with a coefficient of
// restitution 0.8 the flight after impact k lasts 2 * 0.8^k * v1 / g.
// The velocity integrator resets when the position (state port of P) falls
// to zero, to -0.8 times its own state before the reset (state port of V
// through a Gain into x0). The loop V -> Gain -> V closes through a state
// port, which is not algebraic (Integrator page, "About the State Port").
#[test]
fn blocksim_integrator_bouncing_ball_impact_times() {
    let mut e = Engine::default();
    falling_ball(
        &mut e,
        ",'ExternalReset','falling','InitialConditionSource','external','ShowStatePort','on'",
    );
    run(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/Bounce','Gain','-0.8');
         add_line('m','P/State','V/2');
         add_line('m','V/State','Bounce/1'); add_line('m','Bounce/1','V/3');
         out = sim('m','StopTime','6.5');
         p = out.yout(:,1); v = out.yout(:,2);
         hit = find(v(2:end) > 0 & v(1:end-1) < 0) + 1;
         t1 = sqrt(2*10/9.81); v1 = 9.81*t1;
         expected = t1 + [0; 2*0.8*v1/9.81; 2*0.8*v1/9.81 + 2*0.64*v1/9.81];",
    );
    holds(&mut e, "numel(hit) == 3");
    holds(&mut e, "abs(out.tout(hit) - expected) <= 1e-6");
    // At an impact the output already shows the new velocity: -0.8 times the
    // speed of arrival, which is v1 * 0.8^(k-1) downward.
    holds(&mut e, "abs(v(hit) - 0.8*v1*[1; 0.8; 0.64]) <= 1e-6");
    holds(&mut e, "abs(p(hit)) <= 1e-9");
    holds(&mut e, "p >= -1e-9");
    // Before the first impact: free fall.
    holds(
        &mut e,
        "abs(p(1:hit(1)-1) - (10 - 9.81/2*out.tout(1:hit(1)-1).^2)) <= 1e-6",
    );
}

// A floor that sends the ball back up at a fixed 5 m/s (internal initial
// condition of V), the ball starting at h0 = 10 with that speed. Analytic:
// p = 10 + 5 t - g t^2 / 2 until t1 = (5 + sqrt(25 + 20 g)) / g; each later
// flight lasts 10 / g. The reset signal is the state port of P; its zero
// crossing is located, so the impact times are exact to the solver's
// tolerance.
#[test]
fn blocksim_integrator_falling_reset_at_the_located_crossing() {
    let mut e = Engine::default();
    falling_ball(&mut e, ",'ExternalReset','falling','InitialCondition','5'");
    run(
        &mut e,
        "add_line('m','P/State','V/2');
         out = sim('m','StopTime','5');
         p = out.yout(:,1); v = out.yout(:,2);
         hit = find(v(2:end) > 0 & v(1:end-1) < 0) + 1;
         t1 = (5 + sqrt(25 + 20*9.81))/9.81;
         expected = t1 + (0:2)'*10/9.81;",
    );
    holds(&mut e, "numel(hit) == 3");
    holds(&mut e, "abs(out.tout(hit) - expected) <= 1e-6");
    // The output of the reset step is the initial condition.
    holds(&mut e, "v(hit) == 5");
    holds(&mut e, "abs(p(hit)) <= 1e-9");
    holds(
        &mut e,
        "abs(p(1:hit(1)-1) - (10 + 5*out.tout(1:hit(1)-1) - 9.81/2*out.tout(1:hit(1)-1).^2)) <= 1e-6",
    );
    // Without located crossings the reset comes at the first step after the
    // impact: later than the analytic time, by less than a step (MaxStep 0.1).
    run(
        &mut e,
        "out = sim('m','StopTime','5','ZeroCrossControl','DisableAll');
         v = out.yout(:,2); hit = find(v(2:end) > 0 & v(1:end-1) < 0) + 1;",
    );
    holds(
        &mut e,
        "out.tout(hit(1)) > t1 + 1e-6 & out.tout(hit(1)) < t1 + 0.1",
    );
}

// Analytic: y' = 1, y(0) = 0 with the upper limit 2 is y = min(t, 2). The
// solver locates the time the limit is reached (2 is in tout), where the
// saturation port goes from 0 to 1.
#[test]
fn blocksim_integrator_upper_limit_and_saturation_port() {
    let mut e = Engine::default();
    integrating_one(
        &mut e,
        ",'LimitOutput','on','UpperSaturationLimit','2','ShowSaturationPort','on'",
        None,
    );
    run(
        &mut e,
        "add_block('simulink/Sinks/Out1','m/Out2'); add_line('m','Int/2','Out2/1');
         out = sim('m','Solver','ode45','StopTime','4');
         t = out.tout; y = out.yout(:,1); s = out.yout(:,2);",
    );
    holds(&mut e, "t(1) == 0 & t(end) == 4 & all(diff(t) > 0)");
    // Exact up to the rounding of the step sums.
    holds(&mut e, "abs(y - min(t, 2)) <= 1e-12");
    holds(&mut e, "y(t >= 2) == 2");
    holds(&mut e, "y <= 2");
    holds(&mut e, "sum(abs(t - 2) <= 1e-12) == 1");
    holds(&mut e, "isequal(s, double(t >= 2 - 1e-12))");
    // Fixed step: the step that passes the limit ends on it.
    run(
        &mut e,
        "out = sim('m','Solver','ode4','FixedStep','0.3','StopTime','3');",
    );
    holds(
        &mut e,
        "abs(out.yout(:,1) - min(out.tout, 2)) <= 1e-12 & isequal(out.yout(:,2), double(out.tout > 2))",
    );
    // The input turning inward releases the state: y' = cos t from 0 with
    // the limits +-0.5 follows sin t, rests on 0.5 while cos t > 0, and
    // leaves at t = pi/2 (located): y = 0.5 + sin t - 1 until it reaches
    // -0.5 at t = pi, where it rests until cos t turns positive at 3 pi/2.
    run(
        &mut e,
        "new_system('n');
         add_block('simulink/Sources/Sine Wave','n/Cos','Phase','pi/2');
         add_block('simulink/Continuous/Integrator','n/Int','LimitOutput','on','UpperSaturationLimit','0.5','LowerSaturationLimit','-0.5','ShowSaturationPort','on');
         add_block('simulink/Sinks/Out1','n/Out1'); add_block('simulink/Sinks/Out1','n/Out2');
         add_line('n','Cos/1','Int/1'); add_line('n','Int/1','Out1/1'); add_line('n','Int/2','Out2/1');
         out = sim('n','SaveFormat','Array','Solver','ode45','RelTol','1e-8','AbsTol','1e-10','StopTime','6');
         t = out.tout; y = out.yout(:,1); s = out.yout(:,2);
         ref = sin(t);
         ref(t >= pi/6 & t <= pi/2) = 0.5;
         k = t > pi/2 & t < pi; ref(k) = sin(t(k)) - 0.5;
         ref(t >= pi & t <= 3*pi/2) = -0.5;
         k = t > 3*pi/2; ref(k) = sin(t(k)) + 0.5;",
    );
    holds(&mut e, "abs(y - ref) <= 1e-6");
    holds(&mut e, "abs(y) <= 0.5");
    for at in ["pi/6", "pi/2", "pi", "3*pi/2"] {
        holds(&mut e, &format!("any(abs(t - {at}) <= 1e-6)"));
    }
    holds(
        &mut e,
        "isequal(s(abs(t - 1) < 0.4), ones(nnz(abs(t - 1) < 0.4), 1)) & isequal(s(abs(t - 4) < 0.6), -ones(nnz(abs(t - 4) < 0.6), 1)) & s(abs(t - 2.4) < 0.5) == 0",
    );
    // The initial condition must be within the limits.
    run(&mut e, "set_param('m/Int','InitialCondition','3');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Int'") && err.contains("within the saturation limits"),
        "{err}"
    );
}

// Integrator Limited page section: the Integrator with Limit output on and
// the limits 1 and 0. Analytic: y' = 1 from 0 is min(t, 1).
#[test]
fn blocksim_integrator_limited_preset() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Continuous/Integrator Limited','m/Int');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','One/1','Int/1'); add_line('m','Int/1','Out1/1');
         out = sim('m','SaveFormat','Array','StopTime','2');",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Int','BlockType'), 'Integrator') & isequal(get_param('m/Int','LimitOutput'), 'on')",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Int','UpperSaturationLimit'), '1') & isequal(get_param('m/Int','LowerSaturationLimit'), '0')",
    );
    holds(&mut e, "abs(out.yout - min(out.tout, 1)) <= 1e-12");
    holds(&mut e, "any(abs(out.tout - 1) <= 1e-12)");
}

// Analytic: y' = 1 reset to 0 at every rising edge of a pulse train of
// period 1 (50 % wide, so it rises at 0, 1, 2, ...) is the sawtooth
// y = t - floor(t); the output of an edge step is already the initial
// condition.
#[test]
fn blocksim_integrator_rising_reset_on_a_pulse_train() {
    let mut e = Engine::default();
    integrating_one(
        &mut e,
        ",'ExternalReset','rising','ShowStatePort','on'",
        Some("'simulink/Sources/Pulse Generator','m/R','Period','1','PulseWidth','50'"),
    );
    run(
        &mut e,
        "add_block('simulink/Sinks/Out1','m/Out2'); add_line('m','Int/State','Out2/1');
         out = sim('m','Solver','ode45','StopTime','3.5');
         t = out.tout; y = out.yout(:,1); x = out.yout(:,2);",
    );
    holds(&mut e, "abs(y - (t - floor(t))) <= 1e-9");
    holds(
        &mut e,
        "all(ismember([1; 2; 3], t)) & y(ismember(t, [1; 2; 3])) == 0",
    );
    // The state port shows the state from before the reset in an edge step
    // and equals the output in every other step.
    holds(&mut e, "abs(x(ismember(t, [1; 2; 3])) - 1) <= 1e-9");
    holds(
        &mut e,
        "isequal(x(~ismember(t, [1; 2; 3])), y(~ismember(t, [1; 2; 3])))",
    );
    // 'falling' resets at 0.5, 1.5, ...: y = t until 0.5, then the sawtooth
    // shifted by half a period. 'either' resets at every edge.
    run(
        &mut e,
        "set_param('m/Int','ExternalReset','falling'); out = sim('m','Solver','ode45','StopTime','3.5');
         t = out.tout; y = out.yout(:,1);
         ref = t; ref(t >= 0.5) = t(t >= 0.5) - 0.5 - floor(t(t >= 0.5) - 0.5);",
    );
    holds(&mut e, "abs(y - ref) <= 1e-9");
    run(
        &mut e,
        "set_param('m/Int','ExternalReset','either'); out = sim('m','Solver','ode45','StopTime','3.5');
         t = out.tout; y = out.yout(:,1);",
    );
    holds(&mut e, "abs(y - (2*t - floor(2*t))/2) <= 1e-9");
}

// Level resets on the same pulse train (high on [k, k + 0.5)).
// 'level': the state rests on the initial condition while the signal is
// nonzero and is reset once more in the step where it returns to zero, so
// y = t - k - 0.5 on [k + 0.5, k + 1) and 0 elsewhere.
// 'level hold': no reset in the step where the signal returns to zero, so
// in a fixed-step run (step 0.1, ode1) the integral of the step before it
// stays: y(k + 0.5) = 0.1.
#[test]
fn blocksim_integrator_level_resets() {
    let mut e = Engine::default();
    integrating_one(
        &mut e,
        ",'ExternalReset','level'",
        Some("'simulink/Sources/Pulse Generator','m/R','Period','1','PulseWidth','50'"),
    );
    run(
        &mut e,
        "out = sim('m','Solver','ode45','StopTime','3'); t = out.tout; y = out.yout;
         phase = t - floor(t); ref = max(phase - 0.5, 0);",
    );
    holds(&mut e, "abs(y - ref) <= 1e-9");
    holds(&mut e, "all(ismember([0.5; 1; 1.5; 2; 2.5; 3], t))");
    run(
        &mut e,
        "out = sim('m','Solver','ode1','FixedStep','0.1','StopTime','1.2');",
    );
    holds(
        &mut e,
        "abs(out.yout' - [0 0 0 0 0 0 0.1 0.2 0.3 0.4 0 0 0]) <= 1e-12",
    );
    run(
        &mut e,
        "set_param('m/Int','ExternalReset','level hold');
         out = sim('m','Solver','ode1','FixedStep','0.1','StopTime','1.2');",
    );
    holds(
        &mut e,
        "abs(out.yout' - [0 0 0 0 0 0.1 0.2 0.3 0.4 0.5 0 0 0]) <= 1e-12",
    );
}

// Analytic: y' = 1 from the external initial condition 3 (a Constant on
// the x0 port, read in the first step) is y = 3 + t. With a rising reset on
// the pulse train the state returns to x0 at every edge: y = 3 + t - floor(t).
#[test]
fn blocksim_integrator_external_initial_condition() {
    let mut e = Engine::default();
    integrating_one(&mut e, ",'InitialConditionSource','external'", None);
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/X0','Value','3'); add_line('m','X0/1','Int/2');
         out = sim('m','Solver','ode45','StopTime','2');",
    );
    holds(
        &mut e,
        "out.yout(1) == 3 & abs(out.yout - (3 + out.tout)) <= 1e-9",
    );
    run(
        &mut e,
        "out = sim('m','Solver','ode4','FixedStep','0.25','StopTime','2');",
    );
    holds(&mut e, "abs(out.yout - (3 + out.tout)) <= 1e-12");
    // Port order: u, reset, x0.
    run(
        &mut e,
        "delete_line('m','X0/1','Int/2'); set_param('m/Int','ExternalReset','rising');
         add_block('simulink/Sources/Pulse Generator','m/R','Period','1','PulseWidth','50');
         add_line('m','R/1','Int/2'); add_line('m','X0/1','Int/3');
         out = sim('m','Solver','ode45','StopTime','2.5');",
    );
    holds(
        &mut e,
        "abs(out.yout - (3 + out.tout - floor(out.tout))) <= 1e-9",
    );
    // A vector x0 sets the width of the state.
    run(
        &mut e,
        "set_param('m/X0','Value','[3 -1]'); out = sim('m','Solver','ode45','StopTime','0.5');",
    );
    holds(&mut e, "isequal(size(out.yout), [numel(out.tout) 2])");
    holds(
        &mut e,
        "abs(out.yout(:,1) - (3 + out.tout)) <= 1e-9 & abs(out.yout(:,2) - (out.tout - 1)) <= 1e-9",
    );
}

// Analytic: y' = 1 from 0 wrapped into [0, 2 pi) is mod(t, 2 pi)
// (Integrator page, "Wrapping Cyclic States").
#[test]
fn blocksim_integrator_wrapped_state() {
    let mut e = Engine::default();
    integrating_one(
        &mut e,
        ",'WrapState','on','WrappedStateUpperValue','2*pi','WrappedStateLowerValue','0'",
        None,
    );
    run(&mut e, "out = sim('m','Solver','ode45','StopTime','20');");
    holds(&mut e, "abs(out.yout - mod(out.tout, 2*pi)) <= 1e-9");
    holds(
        &mut e,
        "out.yout >= 0 & out.yout < 2*pi & out.tout(end) == 20",
    );
    // The default range is [-pi, pi).
    run(
        &mut e,
        "set_param('m/Int','WrappedStateUpperValue','pi','WrappedStateLowerValue','-pi');
         out = sim('m','Solver','ode4','FixedStep','0.5','StopTime','20');",
    );
    holds(
        &mut e,
        "abs(out.yout - (mod(out.tout + pi, 2*pi) - pi)) <= 1e-9",
    );
    run(&mut e, "set_param('m/Int','LimitOutput','on');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Int'") && err.contains("WrapState"),
        "{err}"
    );
}

// A fixed-step solver locates no crossing: a reset signal r = t - 0.25
// (Ramp) rising through zero between the steps 0.2 and 0.3 resets the state
// in the step after the edge, t = 0.3. ode4 integrates y' = 1 exactly, so
// y = t before 0.3 and t - 0.3 from there. A variable-step run locates the
// crossing and resets at 0.25.
#[test]
fn blocksim_integrator_fixed_step_resets_on_the_step_after_the_edge() {
    let mut e = Engine::default();
    integrating_one(
        &mut e,
        ",'ExternalReset','rising'",
        Some("'simulink/Sources/Ramp','m/R','InitialOutput','-0.25'"),
    );
    run(
        &mut e,
        "out = sim('m','Solver','ode4','FixedStep','0.1','StopTime','0.6');",
    );
    holds(
        &mut e,
        "abs(out.yout' - [0 0.1 0.2 0 0.1 0.2 0.3]) <= 1e-12",
    );
    run(
        &mut e,
        "out = sim('m','Solver','ode45','StopTime','0.6'); t = out.tout; y = out.yout;",
    );
    holds(&mut e, "sum(abs(t - 0.25) <= 1e-9) == 1");
    run(&mut e, "before = t < 0.25 - 1e-9;");
    holds(&mut e, "abs(y(before) - t(before)) <= 1e-9");
    holds(&mut e, "abs(y(~before) - (t(~before) - 0.25)) <= 1e-9");
}

// Analytic piecewise integration: reset at t=1, then integrate the constant input.
#[test]
fn blocksim_integrator_reset_edges_touching_zero() {
    for (direction, before, after, input, expected) in [
        ("rising", "-1", "0", "R/1", "0"),
        ("falling", "0", "-1", "One/1", "0.5"),
    ] {
        let mut e = Engine::default();
        run(&mut e, &format!("new_system('m');
            add_block('simulink/Sources/Step','m/R','Time','1','Before','{before}','After','{after}');
            add_block('simulink/Sources/Constant','m/One','Value','1');
            add_block('simulink/Continuous/Integrator','m/Int','ExternalReset','{direction}');
            add_block('simulink/Sinks/Out1','m/Out');
            add_line('m','{input}','Int/1'); add_line('m','R/1','Int/2');
            add_line('m','Int/1','Out/1');
            set_param('m','Solver','ode4','FixedStep','0.5','StopTime','1.5','SaveFormat','Array');
            out = sim('m');"));
        holds(
            &mut e,
            &format!("abs(out.yout(3)) <= 1e-12 & abs(out.yout(4) - {expected}) <= 1e-12"),
        );
    }
}

// Analytic: y' = 1, reset once at t=0.5 even though a major step sees r=0.
// Thus y(0.75) = 0.25, and continuing to r>0 does not reset again.
#[test]
fn blocksim_integrator_fixed_step_ramp_resets_once_through_zero() {
    let mut e = Engine::default();
    integrating_one(
        &mut e,
        ",'ExternalReset','rising'",
        Some("'simulink/Sources/Ramp','m/R','InitialOutput','-0.5'"),
    );
    run(
        &mut e,
        "out = sim('m','Solver','ode4','FixedStep','0.25','StopTime','1.25');",
    );
    holds(&mut e, "abs(out.yout(4) - 0.25) <= 1e-12");
    holds(&mut e, "abs(out.yout' - [0 0.25 0 0.25 0.5 0.75]) <= 1e-12");
}

// Analytic: reset signals -1 -> 0 -> 1 (or its falling mirror) reach zero
// at t=1 and leave it at t=1.5. With y'=1, one reset gives y=t-1 after t=1.
#[test]
fn blocksim_integrator_step_reset_plateau_consumes_one_edge() {
    for (direction, before, after) in [("rising", "-1", "1"), ("falling", "1", "-1")] {
        let mut e = Engine::default();
        integrating_one(
            &mut e,
            &format!(",'ExternalReset','{direction}'"),
            Some("'simulink/Math Operations/Sum','m/R','Inputs','++'"),
        );
        run(
            &mut e,
            &format!(
                "add_block('simulink/Sources/Step','m/First','Time','1','Before','{before}','After','0');
                 add_block('simulink/Sources/Step','m/Second','Time','1.5','Before','0','After','{after}');
                 add_line('m','First/1','R/1'); add_line('m','Second/1','R/2');"
            ),
        );
        for solver in ["ode4", "ode45"] {
            run(
                &mut e,
                &format!(
                    "out = sim('m','Solver','{solver}','FixedStep','0.25','StopTime','2');
                     t = out.tout; y = out.yout;"
                ),
            );
            holds(&mut e, "sum(abs(t - 1) <= 1e-9) == 1");
            holds(&mut e, "sum(abs(t - 1.5) <= 1e-9) == 1");
            holds(&mut e, "abs(y(t < 1) - t(t < 1)) <= 1e-12");
            holds(&mut e, "abs(y(t >= 1) - (t(t >= 1) - 1)) <= 1e-12");
        }
    }
}

// Analytic: a saturated ramp reaches or leaves zero at t=1. One reset of
// y'=1 gives y(10)=9. Saturation's crossings are disabled, so the Integrator
// must locate both arrival at zero and departure from an initial zero plateau.
#[test]
fn blocksim_integrator_locates_reset_at_zero_plateau() {
    for (direction, initial, slope, lower, upper) in [
        ("rising", "-1", "1", "-inf", "0"),
        ("falling", "1", "-1", "0", "inf"),
        ("rising", "-1", "1", "0", "inf"),
        ("falling", "1", "-1", "-inf", "0"),
    ] {
        let mut e = Engine::default();
        integrating_one(
            &mut e,
            &format!(",'ExternalReset','{direction}'"),
            Some(&format!(
                "'simulink/Discontinuities/Saturation','m/R','LowerLimit','{lower}','UpperLimit','{upper}','ZeroCross','off'"
            )),
        );
        run(
            &mut e,
            &format!(
                "add_block('simulink/Sources/Ramp','m/Ramp','InitialOutput','{initial}','Slope','{slope}');
                 add_line('m','Ramp/1','R/1');
                 out = sim('m','Solver','ode45','StopTime','10');
                 t = out.tout; y = out.yout;"
            ),
        );
        holds(&mut e, "abs(y(end) - 9) <= 1e-6");
        holds(&mut e, "sum(abs(t - 1) <= 1e-6) == 1");
        holds(&mut e, "abs(y(t < 1 - 1e-6) - t(t < 1 - 1e-6)) <= 1e-6");
        holds(
            &mut e,
            "abs(y(t >= 1 - 1e-6) - (t(t >= 1 - 1e-6) - 1)) <= 1e-6",
        );
    }
}
