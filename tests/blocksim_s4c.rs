//! Block simulation stage 4, piece `s4c`: `.slx` import of continuous and
//! Stage 1–2 models, solvers, config, callbacks, model workspace, bare-name
//! path search (`load_system`, `open_system`, `sim`), and Demos 1–5 `.slx`
//! round-trips verified with `tool/slx-opc-check.py`.
//!
//! Expected values come from analytic solutions, the existing SciPy demo
//! fixtures (`tests/fixtures/blocksim/demos_ref.txt` and Demo 5 `lfilter`),
//! and the existing authored `.slx` fixtures (`tests/fixtures/slx/`).
use matrust::blocksim::diagram::Handles;
use matrust::blocksim::slx::{self, opc};
use matrust::{Array, Engine};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

const FIXTURE: &str = include_str!("fixtures/blocksim/demos_ref.txt");
const DEMO1: &str = include_str!("../examples/blocksim/demo1_bouncing_ball.m");
const DEMO2: &str = include_str!("../examples/blocksim/demo2_mass_spring_damper.m");
const DEMO3: &str = include_str!("../examples/blocksim/demo3_pid_loop.m");
const DEMO4: &str = include_str!("../examples/blocksim/demo4_van_der_pol.m");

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

fn reference(name: &str) -> f64 {
    FIXTURE
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(' ')?;
            (key == name).then(|| value.trim().parse::<f64>().unwrap())
        })
        .unwrap_or_else(|| panic!("{name} is not in demos_ref.txt"))
}

fn quoted(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

fn assert_opc_valid(path: &Path) {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tool/slx-opc-check.py");
    assert!(
        script.is_file(),
        "missing validator at {}",
        script.display()
    );
    let python = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(python)
        .arg(&script)
        .arg(path)
        .output()
        .unwrap_or_else(|e| panic!("failed to invoke {python} {}: {e}", script.display()));
    assert!(
        out.status.success(),
        "slx-opc-check failed on {}:\nstdout:\n{}\nstderr:\n{}",
        path.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_vec_close(got: &[f64], want: &[f64], tol: f64, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}: length mismatch");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(
            (g - w).abs() <= tol,
            "{label}[{i}]: got {g}, want {w} (diff {:.3e} > {tol:.3e})",
            (g - w).abs()
        );
    }
}

fn index_of(t: &[f64], time: f64) -> usize {
    t.iter()
        .position(|x| (x - time).abs() <= 1e-12)
        .unwrap_or_else(|| panic!("t = {time} is not an output time"))
}

// Demo 1: bouncing ball (Integrator ExternalReset='falling', InitialConditionSource='external',
// ShowStatePort='on', zero-crossing detection).
// # scipy: ball_impact_1..4 from tests/fixtures/blocksim/demos_ref.txt + exact pre-save match.
#[test]
fn blocksim_s4c_roundtrip_demo1_bouncing_ball() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("demo1_bouncing_ball.slx");
    let mut e = Engine::default();
    run(&mut e, DEMO1);
    run(
        &mut e,
        &format!(
            "before_out = out;
             before_blocks = numel(find_system(m, 'Type', 'block'));
             before_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             before_reset = get_param([m '/Velocity'], 'ExternalReset');
             before_ic_src = get_param([m '/Velocity'], 'InitialConditionSource');
             before_state = get_param([m '/Velocity'], 'ShowStatePort');
             before_pos = get_param([m '/Position'], 'Position');
             saved = save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_blocks = numel(find_system(m, 'Type', 'block'));
             after_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             after_out = sim(m);",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "after_blocks == before_blocks");
    holds(&mut e, "after_lines == before_lines");
    holds(
        &mut e,
        "strcmp(get_param([m '/Velocity'], 'ExternalReset'), before_reset)",
    );
    holds(
        &mut e,
        "strcmp(get_param([m '/Velocity'], 'InitialConditionSource'), before_ic_src)",
    );
    holds(
        &mut e,
        "strcmp(get_param([m '/Velocity'], 'ShowStatePort'), before_state)",
    );
    holds(
        &mut e,
        "isequal(get_param([m '/Position'], 'Position'), before_pos)",
    );

    let t_before = values(&mut e, "before_out.tout");
    let t_after = values(&mut e, "after_out.tout");
    let p_before = values(&mut e, "before_out.yout(:,1)");
    let p_after = values(&mut e, "after_out.yout(:,1)");
    let v_before = values(&mut e, "before_out.yout(:,2)");
    let v_after = values(&mut e, "after_out.yout(:,2)");
    assert_vec_close(&t_after, &t_before, 1e-9, "demo1 tout");
    assert_vec_close(&p_after, &p_before, 1e-9, "demo1 pos");
    assert_vec_close(&v_after, &v_before, 1e-9, "demo1 vel");

    // Verify the 4 impact times match the analytic/SciPy reference.
    let mut impacts = Vec::new();
    for k in 1..t_after.len() {
        if v_after[k - 1] < 0. && v_after[k] > 0. {
            let (a, b) = (p_after[k - 1], p_after[k]);
            impacts.push(if a == b {
                t_after[k]
            } else {
                t_after[k - 1] + a * (t_after[k] - t_after[k - 1]) / (a - b)
            });
        }
    }
    assert_eq!(impacts.len(), 4);
    for (k, got) in impacts.iter().enumerate() {
        let want = reference(&format!("ball_impact_{}", k + 1));
        assert!(
            (got - want).abs() <= 1e-6,
            "impact {}: {got} vs {want}",
            k + 1
        );
    }
}

// Demo 2: mass-spring-damper (ode45 continuous states, Orientation='left', To Workspace).
// # scipy: msd_x_2..20 from tests/fixtures/blocksim/demos_ref.txt + exact pre-save match.
#[test]
fn blocksim_s4c_roundtrip_demo2_mass_spring_damper() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("demo2_mass_spring_damper.slx");
    let mut e = Engine::default();
    run(&mut e, DEMO2);
    run(
        &mut e,
        &format!(
            "before_out = out;
             before_blocks = numel(find_system(m, 'Type', 'block'));
             before_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_blocks = numel(find_system(m, 'Type', 'block'));
             after_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             after_out = sim(m);",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "after_blocks == before_blocks");
    holds(&mut e, "after_lines == before_lines");
    holds(&mut e, "strcmp(get_param(m, 'Solver'), 'ode45')");
    holds(&mut e, "strcmp(get_param(m, 'RelTol'), '1e-8')");
    holds(&mut e, "strcmp(get_param(m, 'AbsTol'), '1e-10')");
    holds(
        &mut e,
        "strcmp(get_param([m '/Damper'], 'Orientation'), 'left')",
    );
    holds(
        &mut e,
        "isequal(get_param([m '/Forces'], 'Position'), [110 90 140 130])",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(
        &mut e,
        "isequal(after_out.x_sampled.Data, before_out.x_sampled.Data)",
    );

    let t = values(&mut e, "after_out.tout");
    let x = values(&mut e, "after_out.yout(:,1)");
    for time in (2..=20).step_by(2) {
        let want = reference(&format!("msd_x_{time}"));
        let got = x[index_of(&t, time as f64)];
        assert!((got - want).abs() <= 1e-6, "x({time}) = {got}, want {want}");
    }
}

// Demo 3: PID loop (PID Controller masked Reference + Transfer Fcn + Step + Sum).
// # scipy: pid_y_* from tests/fixtures/blocksim/demos_ref.txt + exact pre-save match.
#[test]
fn blocksim_s4c_roundtrip_demo3_pid_loop() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("demo3_pid_loop.slx");
    let mut e = Engine::default();
    run(&mut e, DEMO3);
    run(
        &mut e,
        &format!(
            "before_out = out;
             before_blocks = numel(find_system(m, 'Type', 'block'));
             before_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_blocks = numel(find_system(m, 'Type', 'block'));
             after_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             after_out = sim(m);",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "after_blocks == before_blocks");
    holds(&mut e, "after_lines == before_lines");
    holds(&mut e, "strcmp(get_param([m '/PID'], 'P'), 'Kp')");
    holds(&mut e, "strcmp(get_param([m '/PID'], 'I'), 'Ki')");
    holds(&mut e, "strcmp(get_param([m '/PID'], 'D'), 'Kd')");
    holds(&mut e, "strcmp(get_param([m '/PID'], 'N'), 'Nf')");
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");

    let t = values(&mut e, "after_out.tout");
    let y = values(&mut e, "after_out.yout(:,1)");
    for (time, key) in [
        (0.5, "pid_y_0p5"),
        (1., "pid_y_1"),
        (2., "pid_y_2"),
        (5., "pid_y_5"),
        (10., "pid_y_10"),
    ] {
        let want = reference(key);
        let got = y[index_of(&t, time)];
        assert!((got - want).abs() <= 1e-6, "y({time}) = {got}, want {want}");
    }
}

// Demo 4: van der Pol mu = 1000 (ode15s stiff solver + Product/Sum nonlinear ODE).
// # scipy: vdp_x1_3000 from tests/fixtures/blocksim/demos_ref.txt + exact pre-save match.
#[test]
fn blocksim_s4c_roundtrip_demo4_van_der_pol_ode15s() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("demo4_van_der_pol.slx");
    let mut e = Engine::default();
    run(&mut e, DEMO4);
    run(
        &mut e,
        &format!(
            "before_out = out;
             before_blocks = numel(find_system(m, 'Type', 'block'));
             before_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_blocks = numel(find_system(m, 'Type', 'block'));
             after_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             after_out = sim(m);",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "after_blocks == before_blocks");
    holds(&mut e, "after_lines == before_lines");
    holds(&mut e, "strcmp(get_param(m, 'Solver'), 'ode15s')");
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");

    let x1 = values(&mut e, "after_out.yout(:,1)");
    let want_end = reference("vdp_x1_3000");
    let got_end = *x1.last().unwrap();
    assert!(
        (got_end - want_end).abs() <= 1e-3,
        "x1(3000) = {got_end}, want {want_end}"
    );
}

// Demo 5: multi-rate Discrete Transfer Fcn (0.01 s) -> Rate Transition (0.05 s) -> Discrete Filter.
// # scipy: pre-save Demo 5 run (verified against SciPy signal.lfilter in blocksim_demos.rs).
#[test]
fn blocksim_s4c_roundtrip_demo5_discrete_filter_chain_rate_transition() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("demo5_filter_chain.slx");
    let mut e = Engine::default();
    run(&mut e, DEMO5);
    run(
        &mut e,
        &format!(
            "before_out = out;
             before_blocks = numel(find_system(m, 'Type', 'block'));
             before_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_blocks = numel(find_system(m, 'Type', 'block'));
             after_lines = numel(find_system(m, 'FindAll', 'on', 'Type', 'line'));
             after_out = sim(m);",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "after_blocks == before_blocks");
    holds(&mut e, "after_lines == before_lines");
    holds(
        &mut e,
        "strcmp(get_param([m '/RT'], 'OutPortSampleTime'), '0.05')",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
}

// Existing authored .slx fixtures (without [Content_Types].xml) load via load_system
// and reproduce exact discrete recurrences:
// - chain: y(0)=5, y(k>0)=2*(-3)=-6 -> [5, -6, -6, -6, -6]
// - feedback: y(0)=5, y(k)=y(k-1)+2 -> [5, 7, 9, 11, 13]
// - large: 512 blocks (Constant(2) -> 510 x Gain(1) -> Scope) -> [2, 2, 2, 2, 2]
#[test]
fn blocksim_s4c_existing_authored_slx_fixtures_open_and_simulate() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = [
        (
            "tests/fixtures/slx/slx-inherited-rate-admission-1526/chain.slx",
            "chain",
            4usize,
            3usize,
            "Delay",
            vec![5.0, -6.0, -6.0, -6.0, -6.0],
        ),
        (
            "tests/fixtures/slx/slx-inherited-rate-admission-1526/feedback.slx",
            "feedback",
            4usize,
            3usize,
            "Delay",
            vec![5.0, 7.0, 9.0, 11.0, 13.0],
        ),
        (
            "tests/fixtures/slx/slx-import-1512/chain.slx",
            "chain",
            4usize,
            3usize,
            "Delay",
            vec![5.0, -6.0, -6.0, -6.0, -6.0],
        ),
        (
            "tests/fixtures/slx/slx-import-1512/feedback.slx",
            "feedback",
            4usize,
            3usize,
            "Delay",
            vec![5.0, 7.0, 9.0, 11.0, 13.0],
        ),
        (
            "tests/fixtures/slx/slx-import-1512/large.slx",
            "large",
            512usize,
            511usize,
            "Gain511",
            vec![2.0, 2.0, 2.0, 2.0, 2.0],
        ),
    ];

    for (rel, model, want_blocks, want_lines, probe_blk, want_vals) in fixtures {
        let path = root.join(rel);
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "load_system('{}');
                 nb = numel(find_system('{model}', 'Type', 'block'));
                 nl = numel(find_system('{model}', 'FindAll', 'on', 'Type', 'line'));
                 ph = get_param('{model}/{probe_blk}', 'PortHandles');
                 set_param(ph.Outport(1), 'Name', 'y', 'DataLogging', 'on');
                 out = sim('{model}');",
                quoted(&path),
            ),
        );
        let nb = values(&mut e, "nb")[0] as usize;
        let nl = values(&mut e, "nl")[0] as usize;
        assert_eq!(nb, want_blocks, "{rel}: block count");
        assert_eq!(nl, want_lines, "{rel}: line count");
        let got = values(&mut e, "out.logsout.getElement('y').Values.Data(:)");
        assert_vec_close(&got, &want_vals, 1e-12, rel);
    }
}

// Stage 2 blocks: 1-D Lookup Table, Dead Zone, Rate Limiter, Relational/Logical
// Operator, Math/Trigonometric Function, Mux/Demux, Selector, Integrator state port
// (#state:1), and signal logging (logsout) round-trip cleanly through .slx.
#[test]
fn blocksim_s4c_stage2_blocks_lookup_discontinuities_logic_math_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("stage2_mix.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'stage2_mix';
             new_system(m);
             add_block('simulink/Sources/Clock', [m '/Clk']);
             add_block('simulink/Lookup Tables/1-D Lookup Table', [m '/LUT'], ...
                 'BreakpointsForDimension1', '[0 1 2]', 'Table', '[0 2 1]');
             add_block('simulink/Discontinuities/Dead Zone', [m '/DZ'], ...
                 'LowerValue', '-0.25', 'UpperValue', '0.25');
             add_block('simulink/Discontinuities/Rate Limiter', [m '/RL'], ...
                 'RisingSlewLimit', '1.5', 'FallingSlewLimit', '-1.5');
             add_block('simulink/Math Operations/Trigonometric Function', [m '/Trig'], ...
                 'Operator', 'sin');
             add_block('simulink/Math Operations/Math Function', [m '/Sq'], ...
                 'Operator', 'square');
             add_block('simulink/Logic and Bit Operations/Relational Operator', [m '/Rel'], ...
                 'Operator', '>');
             add_block('simulink/Sources/Constant', [m '/Thresh'], 'Value', '0.5');
             add_block('simulink/Logic and Bit Operations/Logical Operator', [m '/Not'], ...
                 'Operator', 'NOT');
             add_block('simulink/Continuous/Integrator', [m '/Int'], ...
                 'InitialCondition', '0.2', 'ShowStatePort', 'on');
             add_block('simulink/Signal Routing/Mux', [m '/Mux'], 'Inputs', '3');
             add_block('simulink/Signal Routing/Selector', [m '/Sel'], ...
                 'InputPortWidth', '3', 'Indices', '[1 3]');
             add_block('simulink/Signal Routing/Demux', [m '/Demux'], 'Outputs', '2');
             add_block('simulink/Sinks/Out1', [m '/OutMain']);
             add_block('simulink/Sinks/Out1', [m '/OutLogic']);
             add_block('simulink/Sinks/Out1', [m '/OutState']);

             add_line(m, 'Clk/1', 'LUT/1');
             add_line(m, 'LUT/1', 'DZ/1');
             add_line(m, 'DZ/1', 'RL/1');
             add_line(m, 'Clk/1', 'Trig/1');
             add_line(m, 'Trig/1', 'Sq/1');
             add_line(m, 'RL/1', 'Int/1');
             add_line(m, 'RL/1', 'Mux/1');
             add_line(m, 'Sq/1', 'Mux/2');
             add_line(m, 'Int/1', 'Mux/3');
             add_line(m, 'Mux/1', 'Sel/1');
             add_line(m, 'Sel/1', 'Demux/1');
             add_line(m, 'Demux/1', 'OutMain/1');
             add_line(m, 'Demux/2', 'Rel/1');
             add_line(m, 'Thresh/1', 'Rel/2');
             add_line(m, 'Rel/1', 'Not/1');
             add_line(m, 'Not/1', 'OutLogic/1');
             add_line(m, 'Int/State', 'OutState/1');

             ph_rl = get_param([m '/RL'], 'PortHandles');
             set_param(ph_rl.Outport(1), 'Name', 'limited_sig', 'DataLogging', 'on');
             ph_st = get_param([m '/Int'], 'PortHandles');
             set_param(ph_st.State(1), 'Name', 'int_state', 'DataLogging', 'on');

             set_param(m, 'Solver', 'ode4', 'FixedStep', '0.1', 'StopTime', '2', ...
                 'SaveFormat', 'Array');
             before_out = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_out = sim(m);",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(
        &mut e,
        "isequal(after_out.logsout.getElement('limited_sig').Values.Data, before_out.logsout.getElement('limited_sig').Values.Data)",
    );
    holds(
        &mut e,
        "isequal(after_out.logsout.getElement('int_state').Values.Data, before_out.logsout.getElement('int_state').Values.Data)",
    );
}

// Model callbacks (PreLoadFcn, InitFcn, StopFcn) + Simulink.ModelWorkspace
// round-trip through .slx: PreLoadFcn fires on load_system, InitFcn/StopFcn
// fire on sim, and ModelWorkspace variables feed block parameters.
// # analytic: Constant(K_ws) * Gain(G_init) = 3.5 * 4.0 = 14.0 at every step.
#[test]
fn blocksim_s4c_callbacks_and_model_workspace_roundtrip_slx() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("cb_ws_slx.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'cb_ws_slx';
             new_system(m);
             hws = get_param(m, 'ModelWorkspace');
             assignin(hws, 'K_ws', 3.5);
             assignin(hws, 'Bias_ws', [1.0; 2.0]);
             set_param(m, ...
                 'PreLoadFcn', 'preload_ran = 1;', ...
                 'InitFcn', 'G_init = 4.0;', ...
                 'StopFcn', 'stop_ran = 1;', ...
                 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', ...
                 'SaveFormat', 'Array');
             add_block('simulink/Sources/Constant', [m '/C'], 'Value', 'K_ws');
             add_block('simulink/Math Operations/Gain', [m '/G'], 'Gain', 'G_init');
             add_block('simulink/Sinks/Out1', [m '/Out1']);
             add_line(m, 'C/1', 'G/1');
             add_line(m, 'G/1', 'Out1/1');
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    // Reload in a clean engine so only callbacks & ModelWorkspace supply variables.
    let mut e2 = Engine::default();
    run(
        &mut e2,
        &format!(
            "load_system('{}');
             after_preload = preload_ran;
             out = sim('cb_ws_slx');
             after_stop = stop_ran;",
            quoted(&slx_path),
        ),
    );
    holds(&mut e2, "after_preload == 1");
    holds(&mut e2, "after_stop == 1");
    holds(&mut e2, "isequal(out.yout', [14 14 14])");
    holds(
        &mut e2,
        "isequal(getVariable(get_param('cb_ws_slx', 'ModelWorkspace'), 'Bias_ws'), [1; 2])",
    );
}

// Bare model name search: load_system('my_slx'), open_system('my_slx'), and
// sim('my_slx') find my_slx.slx on path; editing Gain and calling save_system('my_slx')
// overwrites my_slx.slx cleanly (without creating .mrsim) and passes OPC check.
#[test]
fn blocksim_s4c_bare_name_load_and_sim_finds_slx_and_resaves_slx() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("my_slx.slx");
    let mrsim_path = dir.path().join("my_slx.mrsim");

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "new_system('my_slx');
         add_block('simulink/Sources/Constant', 'my_slx/C', 'Value', '5');
         add_block('simulink/Math Operations/Gain', 'my_slx/G', 'Gain', '2');
         add_block('simulink/Sinks/Out1', 'my_slx/Out1');
         add_line('my_slx', 'C/1', 'G/1');
         add_line('my_slx', 'G/1', 'Out1/1');
         set_param('my_slx', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         save_system('my_slx', 'my_slx.slx');
         bdclose('my_slx');",
    );
    assert!(slx_path.is_file());
    assert!(!mrsim_path.exists());
    assert_opc_valid(&slx_path);

    // Bare-name sim('my_slx') finds my_slx.slx on path and runs it.
    run(&mut e, "out1 = sim('my_slx'); bdclose('my_slx');");
    holds(&mut e, "isequal(out1.yout', [10 10 10])");

    // Bare-name open_system('my_slx') and load_system('my_slx') find my_slx.slx.
    run(
        &mut e,
        "open_system('my_slx');
         bdclose('my_slx');
         load_system('my_slx');
         set_param('my_slx/G', 'Gain', '7');
         resaved = save_system('my_slx');
         bdclose('my_slx');",
    );
    holds(&mut e, "endsWith(resaved, 'my_slx.slx')");
    assert!(slx_path.is_file());
    assert!(!mrsim_path.exists());
    assert_opc_valid(&slx_path);

    // Reload via bare name and verify the updated Gain = 7 -> 5 * 7 = 35.
    run(&mut e, "out2 = sim('my_slx');");
    holds(&mut e, "isequal(out2.yout', [35 35 35])");
}

// Hand-built .slx with nested <Object ClassName="Simulink.ConfigSet">,
// <P Name="SolverName">ode23</P>, external simulink/systems/system_root.xml,
// BlockMirror="on", <Line><P Name="Name">, and masked library block stored as
// <Block BlockType="SubSystem"> with <Mask>; plus error checks for corrupt ZIP,
// DTD/XXE XML, and unknown BlockType="WarpDrive".
// # analytic: dx/dt = 3*2 = 6, x(0) = 1 -> x(2) = 13.
#[test]
fn blocksim_s4c_rejects_unknown_block_corrupt_zip_and_nested_configset_handbuilt() {
    let dir = tempfile::tempdir().unwrap();

    let ct = br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/simulink/blockdiagram.xml" ContentType="application/vnd.mathworks.simulink.blockDiagram+xml"/>
  <Override PartName="/simulink/configSetInfo.xml" ContentType="application/vnd.mathworks.simulink.configSetInfo+xml"/>
  <Override PartName="/simulink/configSet0.xml" ContentType="application/vnd.mathworks.simulink.configSet+xml"/>
</Types>"#;

    let rels = br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="blockDiagram" Target="simulink/blockdiagram.xml" Type="http://schemas.mathworks.com/simulink/2010/relationships/blockDiagram"/>
  <Relationship Id="configSetInfo" Target="simulink/configSetInfo.xml" Type="http://schemas.mathworks.com/simulink/2014/relationships/configSetInfo"/>
</Relationships>"#;

    let csi = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSetInfo>
  <ConfigSet PartName="/simulink/configSet0.xml" Active="true">Configuration</ConfigSet>
</ConfigSetInfo>"#;

    let nested_cs0 = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSet>
  <Object ClassName="Simulink.ConfigSet">
    <Array PropName="Components">
      <Object ClassName="Simulink.SolverCC">
        <P Name="StartTime">0.0</P>
        <P Name="StopTime">2.0</P>
        <P Name="SolverName">ode23</P>
        <P Name="RelTol">1e-6</P>
        <P Name="SolverMode">Auto</P>
        <P Name="ConcurrentTasks">off</P>
      </Object>
      <Object ClassName="Simulink.DataIOCC">
        <P Name="SaveFormat">Array</P>
      </Object>
      <Object ClassName="Simulink.RTWCC">
        <P Name="RTWVerbose">on</P>
        <P Name="ProdHWDeviceType">Intel->x86-64</P>
      </Object>
    </Array>
  </Object>
</ConfigSet>"#;

    let bd_ext_ref = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <BlockDefaults>
      <P Name="FontName">Helvetica</P>
    </BlockDefaults>
    <BlockParameterDefaults>
      <Block BlockType="Constant">
        <P Name="Value">2</P>
      </Block>
    </BlockParameterDefaults>
    <System Ref="system_root"/>
  </Model>
</ModelInformation>"#;

    let system_root = br#"<?xml version="1.0" encoding="utf-8"?>
<System>
  <Block BlockType="Constant" Name="Src" SID="1">
    <P Name="Position">[20, 30, 50, 60]</P>
    <P Name="ZOrder">1</P>
  </Block>
  <Block BlockType="SubSystem" Name="Scale" SID="2">
    <P Name="Position">[100, 30, 140, 60]</P>
    <P Name="BlockMirror">on</P>
    <Mask>
      <Type>Slider Gain</Type>
      <MaskParameter Name="Gain" Value="3"/>
      <MaskParameter Name="Low" Value="0"/>
      <MaskParameter Name="High" Value="10"/>
    </Mask>
  </Block>
  <Block BlockType="Integrator" Name="Int" SID="3">
    <P Name="Position">[200, 30, 230, 60]</P>
    <P Name="InitialCondition">1</P>
  </Block>
  <Block BlockType="Outport" Name="Out1" SID="4">
    <P Name="Position">[300, 35, 330, 55]</P>
    <P Name="Port">1</P>
  </Block>
  <Line>
    <P Name="Name">sig_x</P>
    <P Name="Src">1#out:1</P>
    <P Name="Dst">2#in:1</P>
  </Line>
  <Line>
    <P Name="Src">2#out:1</P>
    <P Name="Dst">3#in:1</P>
  </Line>
  <Line>
    <P Name="Src">3#out:1</P>
    <P Name="Dst">4#in:1</P>
  </Line>
</System>"#;

    let good_slx = dir.path().join("handbuilt_ext.slx");
    let good_bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", ct),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", bd_ext_ref),
        ("simulink/systems/system_root.xml", system_root),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", nested_cs0),
    ])
    .unwrap();
    std::fs::write(&good_slx, &good_bytes).unwrap();
    assert_opc_valid(&good_slx);

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "load_system('{}');
             out = sim('handbuilt_ext');",
            quoted(&good_slx),
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('handbuilt_ext', 'Solver'), 'ode23')",
    );
    holds(
        &mut e,
        "strcmp(get_param('handbuilt_ext/Scale', 'Orientation'), 'left')",
    );
    run(
        &mut e,
        "ph = get_param('handbuilt_ext/Src', 'PortHandles');",
    );
    holds(&mut e, "strcmp(get_param(ph.Outport(1), 'Name'), 'sig_x')");
    let y = values(&mut e, "out.yout");
    let final_y = *y.last().unwrap();
    assert!(
        (final_y - 13.0).abs() <= 1e-6,
        "expected x(2) = 13.0, got {final_y}"
    );

    // 1. Corrupt ZIP rejected with SLX error.
    let corrupt_path = dir.path().join("corrupt.slx");
    std::fs::write(&corrupt_path, b"not a zip archive at all").unwrap();
    let err = error(
        &mut e,
        &format!("load_system('{}');", quoted(&corrupt_path)),
    );
    assert!(err.contains("SLX"), "expected SLX error, got: {err}");

    // 2. DTD / XXE XML rejected with SLX error.
    let xxe_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE foo [<!ENTITY xxe "bad">]>
<ModelInformation><Model><System/></Model></ModelInformation>"#;
    let xxe_bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", ct),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", xxe_bd),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", nested_cs0),
    ])
    .unwrap();
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let err = slx::from_slx_bytes(&xxe_bytes, "xxe_test", &mut h, &cancel).unwrap_err();
    assert!(
        err.contains("SLX") && err.contains("DTD"),
        "expected SLX DTD error, got: {err}"
    );

    // 3. Unknown BlockType="WarpDrive" rejected explicitly naming SID, name, and type.
    let warp_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="WarpDrive" Name="EngineCore" SID="42"/>
    </System>
  </Model>
</ModelInformation>"#;
    let warp_bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", ct),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", warp_bd),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", nested_cs0),
    ])
    .unwrap();
    let err = slx::from_slx_bytes(&warp_bytes, "warp_test", &mut h, &cancel).unwrap_err();
    assert!(
        err.contains("SLX")
            && err.contains("42")
            && err.contains("EngineCore")
            && err.contains("WarpDrive"),
        "expected SID/name/BlockType in error, got: {err}"
    );
}
