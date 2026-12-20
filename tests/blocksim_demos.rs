//! The stage-1 demo models (examples/blocksim/demo1..demo4) run as scripts in
//! a fresh engine and compared with the SciPy references in
//! tests/fixtures/blocksim/demos_ref.txt (tool/refs/blocksim/demos_ref.py):
//! bouncing ball (zero crossing + Integrator reset), mass-spring-damper, PID
//! loop on a second-order plant and van der Pol (mu = 1000, ode15s). Demos 5
//! and 6 (stage 2) are scripts in this file: a discrete filter chain with a
//! Rate Transition (SciPy lfilter, tool/ref-blocksim-demo5.py) and an enabled
//! subsystem integrating a constant (closed-form piecewise ramps). Each test
//! names its reference in a `# scipy:` or `# closed form:` comment.
use matrust::{Array, Engine};

const FIXTURE: &str = include_str!("fixtures/blocksim/demos_ref.txt");
const DEMO1: &str = include_str!("../examples/blocksim/demo1_bouncing_ball.m");
const DEMO2: &str = include_str!("../examples/blocksim/demo2_mass_spring_damper.m");
const DEMO3: &str = include_str!("../examples/blocksim/demo3_pid_loop.m");
const DEMO4: &str = include_str!("../examples/blocksim/demo4_van_der_pol.m");

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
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

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expression} is not numeric ({other:?})"),
    }
}

/// The fixture value `name`.
fn reference(name: &str) -> f64 {
    FIXTURE
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(' ')?;
            (key == name).then(|| value.trim().parse::<f64>().unwrap())
        })
        .unwrap_or_else(|| panic!("{name} is not in demos_ref.txt"))
}

/// A fresh engine that ran the demo script `script` (it leaves `out`).
fn demo(script: &str) -> Engine {
    let mut e = Engine::default();
    run(&mut e, script);
    holds(&mut e, "exist('out', 'var') == 1");
    e
}

/// The times where `y` crosses `level` (linear interpolation between the
/// samples); `rising` picks the direction.
fn crossings(t: &[f64], y: &[f64], level: f64, rising: bool) -> Vec<f64> {
    let mut found = Vec::new();
    for k in 1..t.len() {
        let (a, b) = (y[k - 1] - level, y[k] - level);
        let crosses = if rising {
            a < 0. && b >= 0.
        } else {
            a > 0. && b <= 0.
        };
        if crosses {
            found.push(t[k - 1] + a * (t[k] - t[k - 1]) / (a - b));
        }
    }
    found
}

/// The index of `time` in `t` (the solver must have landed on it).
fn index_of(t: &[f64], time: f64) -> usize {
    t.iter()
        .position(|x| (x - time).abs() <= 1e-12)
        .unwrap_or_else(|| panic!("t = {time} is not an output time"))
}

// Demo 1, bouncing ball (g = 9.81, h0 = 10, restitution 0.8, ode45 RelTol
// 1e-8, stop 8).
// # scipy: solve_ivp(ball, ..., method='RK45', rtol=1e-12, atol=1e-12) with a
// terminal event per bounce, restart with v = -0.8 v (ball_impact_1..5);
// analytic t1 = sqrt(2 h0/g), t_{k+1} = t_k + 2*0.8^k*v1/g as cross-check
// (ball_impact_analytic_1..5). Impacts 1..4 fall within the run, the 5th at
// 8.17 s after it.
#[test]
fn blocksim_demos_bouncing_ball_impact_times() {
    let mut e = demo(DEMO1);
    let t = values(&mut e, "out.tout");
    let p = values(&mut e, "out.yout(:,1)");
    let v = values(&mut e, "out.yout(:,2)");
    assert_eq!(t.last().copied(), Some(8.));
    // An impact: the velocity jumps from falling to rising; its time is the
    // zero crossing of the position between those two samples.
    let mut impacts = Vec::new();
    for k in 1..t.len() {
        if v[k - 1] < 0. && v[k] > 0. {
            let (a, b) = (p[k - 1], p[k]);
            impacts.push(if a == b {
                t[k]
            } else {
                t[k - 1] + a * (t[k] - t[k - 1]) / (a - b)
            });
        }
    }
    let expected: Vec<f64> = (1..=5)
        .map(|k| reference(&format!("ball_impact_{k}")))
        .filter(|&time| time <= 8.)
        .collect();
    assert_eq!(impacts.len(), expected.len(), "impacts {impacts:?}");
    assert_eq!(expected.len(), 4);
    let mut worst = 0f64;
    for (k, (got, want)) in impacts.iter().zip(&expected).enumerate() {
        let analytic = reference(&format!("ball_impact_analytic_{}", k + 1));
        assert!(
            (want - analytic).abs() <= 1e-9,
            "fixture {want} vs {analytic}"
        );
        assert!(
            (got - want).abs() <= 1e-6,
            "impact {}: {got} vs {want}",
            k + 1
        );
        worst = worst.max((got - want).abs());
    }
    let lowest = p.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(lowest >= -1e-6, "position went to {lowest}");
    // The To Workspace logs hold the same samples as the root outputs.
    holds(&mut e, "isa(out.position, 'timeseries')");
    holds(&mut e, "isequal(out.position.Time(:), out.tout)");
    holds(&mut e, "isequal(out.position.Data(:), out.yout(:,1))");
    holds(&mut e, "isequal(out.velocity.Data(:), out.yout(:,2))");
    eprintln!(
        "demo 1: max impact-time error {worst:.3e}, lowest position {lowest:.3e}, {} steps",
        t.len() - 1
    );
}

// Demo 2, mass-spring-damper (m = 1, c = 0.5, k = 4, unit step force at t = 1,
// ode45 RelTol 1e-8 AbsTol 1e-10, stop 20). The To Workspace block with sample
// time 2 makes the solver land on t = 2, 4, ..., 20, so x is read there
// without interpolation.
// # scipy: closed-form step response shifted by 1 s, cross-checked with
// solve_ivp(..., method='DOP853', rtol=1e-12, atol=1e-14) (msd_x_2..20).
#[test]
fn blocksim_demos_mass_spring_damper_matches_closed_form() {
    let mut e = demo(DEMO2);
    let t = values(&mut e, "out.tout");
    let x = values(&mut e, "out.yout(:,1)");
    let sampled = values(&mut e, "out.x_sampled.Data(:)");
    holds(&mut e, "isequal(out.x_sampled.Time(:), (0:2:20)')");
    let mut worst = 0f64;
    for (n, time) in (2..=20).step_by(2).enumerate() {
        let want = reference(&format!("msd_x_{time}"));
        let got = x[index_of(&t, time as f64)];
        assert!((got - want).abs() <= 1e-6, "x({time}) = {got}, want {want}");
        assert_eq!(sampled[n + 1], got, "x_sampled at {time}");
        worst = worst.max((got - want).abs());
    }
    // At rest until the force steps in at t = 1.
    holds(&mut e, "all(out.yout(out.tout <= 1, :) == 0)");
    eprintln!("demo 2: max |x error| {worst:.3e}, {} steps", t.len() - 1);
}

// Demo 3, PID loop (parallel P = 10, I = 5, D = 1, N = 100; plant
// 1/(s^2 + 3 s + 2); unity negative feedback; ode45 RelTol 1e-8, stop 10).
// The To Workspace block with sample time 0.5 makes the solver land on the
// listed times.
// # scipy: signal.residue / signal.step of the closed-loop TF
// (110 s^2 + 1005 s + 500)/(s^4 + 103 s^3 + 412 s^2 + 1205 s + 500)
// (pid_y_*, pid_overshoot_percent, pid_settling_time_2pct).
#[test]
fn blocksim_demos_pid_loop_matches_closed_loop_tf() {
    let mut e = demo(DEMO3);
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout(:,1)");
    let sampled_t = values(&mut e, "out.y_sampled.Time(:)");
    let sampled = values(&mut e, "out.y_sampled.Data(:)");
    let mut worst = 0f64;
    for (time, name) in [
        (0.5, "pid_y_0p5"),
        (1., "pid_y_1"),
        (2., "pid_y_2"),
        (5., "pid_y_5"),
        (10., "pid_y_10"),
    ] {
        let want = reference(name);
        let got = y[index_of(&t, time)];
        assert!((got - want).abs() <= 1e-6, "y({time}) = {got}, want {want}");
        assert_eq!(
            sampled[index_of(&sampled_t, time)],
            got,
            "y_sampled at {time}"
        );
        worst = worst.max((got - want).abs());
    }
    // Peak: the vertex of the parabola through the largest sample and its
    // neighbours.
    let k = (0..y.len()).fold(0, |best, i| if y[i] > y[best] { i } else { best });
    assert!(k > 0 && k + 1 < y.len());
    let (t0, t1, t2) = (t[k - 1], t[k], t[k + 1]);
    let (y0, y1, y2) = (y[k - 1], y[k], y[k + 1]);
    let d01 = (y1 - y0) / (t1 - t0);
    let d12 = (y2 - y1) / (t2 - t1);
    let a = (d12 - d01) / (t2 - t0);
    let b = d01 - a * (t0 + t1);
    let c = y0 - a * t0 * t0 - b * t0;
    let peak_time = -b / (2. * a);
    let peak = a * peak_time * peak_time + b * peak_time + c;
    let overshoot = (peak - 1.) * 100.;
    let want_overshoot = reference("pid_overshoot_percent");
    assert!(
        (overshoot - want_overshoot).abs() <= 0.01,
        "overshoot {overshoot} %, want {want_overshoot} %"
    );
    // 2 % settling time: the last crossing of the 1 +- 0.02 band.
    let last_out = (0..y.len())
        .rev()
        .find(|&i| (y[i] - 1.).abs() > 0.02)
        .unwrap();
    assert!(last_out + 1 < y.len());
    let level = 1. + 0.02 * (y[last_out] - 1.).signum();
    let settling = crossings(
        &t[last_out..last_out + 2],
        &y[last_out..last_out + 2],
        level,
        y[last_out] < level,
    );
    let want_settling = reference("pid_settling_time_2pct");
    assert_eq!(settling.len(), 1);
    assert!(
        (settling[0] - want_settling).abs() <= 1e-3,
        "settling time {}, want {want_settling}",
        settling[0]
    );
    eprintln!(
        "demo 3: max |y error| {worst:.3e}, overshoot error {:.3e} points, settling error {:.3e} s, {} steps",
        (overshoot - want_overshoot).abs(),
        (settling[0] - want_settling).abs(),
        t.len() - 1
    );
}

// Demo 4, van der Pol mu = 1000 (x(0) = [2; 0], ode15s RelTol 1e-6 AbsTol
// 1e-8, stop 3000).
// # scipy: solve_ivp(vdp, ..., method='Radau', rtol=1e-10, atol=1e-12,
// jac=jac) with event functions on x1, cross-checked with LSODA
// (vdp_down_1..4, vdp_up_1..2, vdp_x1_3000). Within the run x1 crosses zero
// downward at about 807 and 2421 s and upward at about 1614 s; the 3rd and 4th
// downward crossings (4036, 5650 s) are after the stop time.
#[test]
fn blocksim_demos_van_der_pol_stiff_ode15s() {
    let mut e = demo(DEMO4);
    let t = values(&mut e, "out.tout");
    let x1 = values(&mut e, "out.yout(:,1)");
    assert_eq!(t.last().copied(), Some(3000.));
    let mut worst = 0f64;
    for (rising, name, count) in [(false, "vdp_down", 4), (true, "vdp_up", 2)] {
        let got = crossings(&t, &x1, 0., rising);
        let want: Vec<f64> = (1..=count)
            .map(|k| reference(&format!("{name}_{k}")))
            .filter(|&time| time <= 3000.)
            .collect();
        assert_eq!(got.len(), want.len(), "{name}: {got:?} vs {want:?}");
        for (g, w) in got.iter().zip(&want) {
            assert!((g - w).abs() <= 1e-3 * w, "{name}: {g} vs {w}");
            worst = worst.max((g - w).abs() / w);
        }
    }
    let end = *x1.last().unwrap();
    let want_end = reference("vdp_x1_3000");
    assert!(
        (end - want_end).abs() <= 1e-3,
        "x1(3000) = {end}, want {want_end}"
    );
    // The stiff solver crosses the run in few steps (an explicit solver needs
    // millions here).
    let steps = t.len() - 1;
    assert!(steps < 2000, "{steps} steps");
    eprintln!(
        "demo 4: max crossing-time rel error {worst:.3e}, x1(3000) error {:.3e}, {steps} ode15s steps",
        (end - want_end).abs()
    );
}

// Demo 2 saved with save_system, closed, loaded with load_system and run
// again gives the identical tout and yout.
// # scipy: none needed (the reference is the first run; demo 2 itself is
// checked against msd_x_* above).
#[test]
fn blocksim_demos_mass_spring_damper_save_load_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("demo2_mass_spring_damper");
    let quoted = base.to_string_lossy().replace('\'', "''");
    let mut e = demo(DEMO2);
    run(
        &mut e,
        &format!(
            "before = out; file = save_system(m, '{quoted}'); close_system(m);
             loaded = load_system(file); after = sim(m);"
        ),
    );
    holds(&mut e, "any(strcmp(find_system('SearchDepth', 0), m))");
    holds(&mut e, "loaded == get_param(m, 'Handle')");
    holds(&mut e, "endsWith(file, '.mrsim')");
    holds(&mut e, "isequal(after.tout, before.tout)");
    holds(&mut e, "isequal(after.yout, before.yout)");
    holds(
        &mut e,
        "isequal(after.x_sampled.Data, before.x_sampled.Data)",
    );
    holds(
        &mut e,
        "isequal(get_param([m '/Forces'], 'Position'), [110 90 140 130])",
    );
}

/// Demo 5: a discrete filter chain with a rate transition. A Sine Wave
/// sampled at 0.01 s feeds a Discrete Transfer Fcn at 0.01 s; a Rate
/// Transition hands its output to a Discrete Filter at 0.05 s. Two root
/// Outports log the slow filter output (y) and the fast one (fast).
const DEMO5: &str = "
m = 'demo5_filter_chain';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);
add_block('simulink/Sources/Sine Wave', [m '/Sine'], 'Amplitude', '1.5', ...
    'Bias', '0.5', 'Frequency', '3*pi', 'Phase', '0.3', 'SampleTime', '0.01');
add_block('simulink/Discrete/Discrete Transfer Fcn', [m '/Fast filter'], ...
    'Numerator', '[0.1 0.05]', 'Denominator', '[1 -1.2 0.5]', 'SampleTime', '0.01');
add_block('simulink/Signal Attributes/Rate Transition', [m '/RT'], ...
    'OutPortSampleTime', '0.05');
add_block('simulink/Discrete/Discrete Filter', [m '/Slow filter'], ...
    'Numerator', '[0.4 0.3]', 'Denominator', '[1 -0.3]', 'SampleTime', '0.05');
add_block('simulink/Sinks/Out1', [m '/y']);
add_block('simulink/Sinks/Out1', [m '/fast']);
add_line(m, 'Sine/1', 'Fast filter/1');
add_line(m, 'Fast filter/1', 'RT/1');
add_line(m, 'RT/1', 'Slow filter/1');
add_line(m, 'Slow filter/1', 'y/1');
add_line(m, 'Fast filter/1', 'fast/1');
set_param(m, 'StopTime', '2', 'SaveFormat', 'Array');
out = sim(m);
";

// Output of tool/ref-blocksim-demo5.py: the Discrete Transfer Fcn output at
// t = 0.05 k (what the Rate Transition holds for the slow rate) and the
// Discrete Filter output there, k = 0..40.
const DEMO5_FAST: [f64; 41] = [
    0.0,
    0.7024426326531652,
    0.9050641804898374,
    1.0052275810663573,
    0.9399194768949634,
    0.7232365790742978,
    0.4037460807380141,
    0.050654925515077595,
    -0.25896406805211114,
    -0.4576386644165201,
    -0.5020567758376531,
    -0.3825363878839761,
    -0.12513131480679757,
    0.21404749002765577,
    0.561063472727646,
    0.8402716773087575,
    0.9908083583089257,
    0.9798584835472745,
    0.8098089828402507,
    0.5177284284726409,
    0.16728657011938308,
    -0.16512483979589396,
    -0.40704445134096817,
    -0.5057369458572444,
    -0.4396886473170242,
    -0.22329722297899332,
    0.09626682020798531,
    0.44934269062117604,
    0.7589644555774773,
    0.9576386103778491,
    1.0020567816510315,
    0.8825363876445029,
    0.6251313147045572,
    0.2859525100137372,
    -0.06106347273818006,
    -0.340271677306557,
    -0.49080835830932645,
    -0.4798584835472104,
    -0.30980898284025893,
    -0.017728428472640487,
    0.3327134298806165,
];
const DEMO5_SLOW: [f64; 41] = [
    0.0,
    0.2809770530612661,
    0.6570515779102644,
    0.8707257599465735,
    0.9387537930618646,
    0.8528966126167674,
    0.6343383898025252,
    0.33168731136819285,
    0.01111704384413667,
    -0.25740957302900036,
    -0.41533718156871735,
    -0.4282327423755016,
    -0.29328326500056234,
    -0.03990537793114565,
    0.27666802272001145,
    0.5874281195578003,
    0.8246332823835376,
    0.9365758856266487,
    0.8988539038882772,
    0.7196902374076146,
    0.4381402278118299,
    0.1155781034610063,
    -0.17768180143685358,
    -0.3777126541762443,
    -0.44091033893685627,
    -0.35349858506776144,
    -0.13453201433083228,
    0.16825751801161634,
    0.4888658448208286,
    0.7574045342706315,
    0.9153356560549568,
    0.9282322863695978,
    0.7932831280860531,
    0.5399053368426779,
    0.2233319649616525,
    -0.08742812325558108,
    -0.32463328349237197,
    -0.4365758859593937,
    -0.3988539039880848,
    -0.2196902374375593,
    0.06185977217918666,
];

// Demo 5, discrete filter chain with a rate transition (stop 2, solver auto =
// VariableStepDiscrete): u = 1.5 sin(3 pi t + 0.3) + 0.5 at t = 0.01 n ->
// (0.1 z + 0.05)/(z^2 - 1.2 z + 0.5) at 0.01 -> Rate Transition to 0.05
// (fast to slow, deterministic: a hold without delay) -> Discrete Filter
// (0.4 + 0.3 z^-1)/(1 - 0.3 z^-1) at 0.05.
// # scipy: signal.lfilter on the sampled sine, every 5th fast output held for
// the slow rate by hand, then lfilter again, cross-checked with dlsim
// (tool/ref-blocksim-demo5.py -> DEMO5_FAST, DEMO5_SLOW).
#[test]
fn blocksim_demos_discrete_filter_chain_matches_lfilter() {
    let mut e = demo(DEMO5);
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout(:,1)");
    let fast = values(&mut e, "out.yout(:,2)");
    // The output times are the fast hits 0:0.01:2.
    assert_eq!(t.len(), 201, "tout {t:?}");
    for (n, time) in t.iter().enumerate() {
        assert!((time - n as f64 * 0.01).abs() <= 1e-12, "t({n}) = {time}");
    }
    let mut worst = 0f64;
    for (k, (want_fast, want_slow)) in DEMO5_FAST.iter().zip(&DEMO5_SLOW).enumerate() {
        let i = index_of(&t, k as f64 * 0.05);
        assert!(
            (fast[i] - want_fast).abs() <= 1e-10,
            "fast({}) = {}, want {want_fast}",
            t[i],
            fast[i]
        );
        // The slow output holds between its hits: y on every fast time of
        // [0.05 k, 0.05 (k + 1)) is the k-th slow value.
        let span = if k < 40 { 5 } else { 1 };
        for j in i..i + span {
            assert!(
                (y[j] - want_slow).abs() <= 1e-10,
                "y({}) = {}, want {want_slow} (slow hit {k})",
                t[j],
                y[j]
            );
            worst = worst.max((y[j] - want_slow).abs());
        }
        worst = worst.max((fast[i] - want_fast).abs());
    }
    eprintln!(
        "demo 5: max |error| {worst:.3e} over {} fast and {} slow hits",
        t.len(),
        DEMO5_SLOW.len()
    );
}

// Demo 5 edge: with deterministic transfer the Rate Transition output period
// must be a whole multiple of the input period; 0.025 s after a 0.01 s filter
// (the slow filter inheriting it) is refused.
// # scipy: none needed (error text from the Rate Transition reference page
// rule: deterministic transfer needs rates that are whole multiples).
#[test]
fn blocksim_demos_discrete_filter_chain_rate_transition_needs_multiples() {
    let mut e = demo(DEMO5);
    let err = e
        .execute(
            "set_param([m '/RT'], 'OutPortSampleTime', '0.025');
             set_param([m '/Slow filter'], 'SampleTime', '-1');
             sim(m);",
        )
        .expect_err("0.025 is not a whole multiple of 0.01");
    assert!(err.to_string().contains("whole multiple"), "error: {err}");
}

/// Demo 6: an enabled subsystem. A Pulse Generator (period 2, width 50 %,
/// delay 0.5) enables a subsystem whose Integrator (initial condition 1)
/// integrates a Constant 2; its Outport starts at InitialOutput -1. The
/// variable `variant` ('held' or 'reset') sets both StatesWhenEnabling and
/// OutputWhenDisabled; ode45 at default tolerances.
const DEMO6: &str = "
m = 'demo6_enabled_subsystem';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);
add_block('simulink/Sources/Constant', [m '/Rate'], 'Value', '2');
add_block('simulink/Sources/Pulse Generator', [m '/Enable'], 'Period', '2', ...
    'PulseWidth', '50', 'PhaseDelay', '0.5');
add_block('simulink/Ports & Subsystems/Enabled Subsystem', [m '/Sub']);
delete_line([m '/Sub'], 'In1/1', 'Out1/1');
add_block('simulink/Continuous/Integrator', [m '/Sub/Integrator'], ...
    'InitialCondition', '1');
add_line([m '/Sub'], 'In1/1', 'Integrator/1');
add_line([m '/Sub'], 'Integrator/1', 'Out1/1');
set_param([m '/Sub/Enable'], 'StatesWhenEnabling', variant);
set_param([m '/Sub/Out1'], 'OutputWhenDisabled', variant, 'InitialOutput', '-1');
add_block('simulink/Sinks/Out1', [m '/y']);
add_block('simulink/Sinks/Out1', [m '/enable']);
add_line(m, 'Rate/1', 'Sub/1');
add_line(m, 'Enable/1', 'Sub/Enable');
add_line(m, 'Sub/1', 'y/1');
add_line(m, 'Enable/1', 'enable/1');
set_param(m, 'Solver', 'ode45', 'StopTime', '6', 'SaveFormat', 'Array');
out = sim(m);
";

/// The enabled intervals of demo 6 (the pulse is high on [0.5 + 2 j, 1.5 + 2 j)).
const DEMO6_ON: [(f64, f64); 3] = [(0.5, 1.5), (2.5, 3.5), (4.5, 5.5)];

/// Demo 6 closed form on the j-th enabled interval: a ramp of slope 2 from
/// 1 + 2 j (held states keep the 2 per enabled second gained before) or from
/// the initial condition 1 (reset states).
fn demo6_ramp(t: f64, j: usize, reset: bool) -> f64 {
    let from = if reset { 1. } else { 1. + 2. * j as f64 };
    from + 2. * (t - DEMO6_ON[j].0)
}

/// Runs demo 6 as `variant` and checks every logged sample against the
/// closed form; returns the largest error.
fn demo6_check(variant: &str) -> f64 {
    let mut e = Engine::default();
    run(&mut e, &format!("variant = '{variant}';"));
    run(&mut e, DEMO6);
    let reset = variant == "reset";
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout(:,1)");
    let enable = values(&mut e, "out.yout(:,2)");
    assert_eq!(t.last().copied(), Some(6.));
    // The solver lands on every pulse edge.
    for edge in DEMO6_ON.iter().flat_map(|&(a, b)| [a, b]) {
        index_of(&t, edge);
    }
    let mut worst = 0f64;
    // The last output time inside an enabled interval and its interval.
    let mut last_on: Option<(f64, usize)> = None;
    for (i, (&time, &got)) in t.iter().zip(&y).enumerate() {
        let on = DEMO6_ON
            .iter()
            .position(|&(a, b)| time >= a - 1e-12 && time < b - 1e-12);
        let at_edge = DEMO6_ON
            .iter()
            .any(|&(a, b)| (a - time).abs() <= 1e-12 || (b - time).abs() <= 1e-12);
        if !at_edge {
            assert_eq!(
                enable[i],
                f64::from(u8::from(on.is_some())),
                "enable({time})"
            );
        }
        // With reset states the sample at a re-enable instant already shows
        // the initial condition (the states reset before that output).
        let want = match on {
            Some(j) => demo6_ramp(time, j, reset),
            // InitialOutput before the first enable and, with reset
            // output, while disabled.
            None if time < DEMO6_ON[0].0 || reset => -1.,
            // Held output: the value shown at the last output time while
            // enabled (the solver step before the disable edge).
            None => {
                let (before, j) = last_on.expect("an enabled sample before");
                demo6_ramp(before, j, false)
            }
        };
        let err = (got - want).abs();
        assert!(
            err <= 1e-6,
            "{variant}: y({time}) = {got}, want {want} (sample {i})"
        );
        worst = worst.max(err);
        if let Some(j) = on {
            last_on = Some((time, j));
        }
    }
    eprintln!(
        "demo 6 ({variant}): max |y error| {worst:.3e}, {} ode45 steps",
        t.len() - 1
    );
    worst
}

// Demo 6, enabled subsystem, StatesWhenEnabling and OutputWhenDisabled
// 'held': -1 (InitialOutput) until 0.5, then ramps 1 -> 3 on [0.5, 1.5),
// 3 -> 5 on [2.5, 3.5), 5 -> 7 on [4.5, 5.5); while disabled the output holds
// the last value it showed (the step before the edge), the state keeps
// 3, 5, 7.
// # closed form: y = 1 + 2 (integrated enabled time) (Enable and Outport
// reference pages: held states and outputs, InitialOutput before the first
// enable).
#[test]
fn blocksim_demos_enabled_subsystem_held_states_ramps_on() {
    demo6_check("held");
}

// Demo 6, StatesWhenEnabling and OutputWhenDisabled 'reset': each enabled
// interval ramps 1 -> 3 again; -1 (InitialOutput) while disabled.
// # closed form: y = 1 + 2 (t - last enable time) while enabled, -1 otherwise
// (Enable page: reset states to their initial conditions on enabling;
// Outport page: reset output to InitialOutput when disabled).
#[test]
fn blocksim_demos_enabled_subsystem_reset_states_restart() {
    demo6_check("reset");
}
