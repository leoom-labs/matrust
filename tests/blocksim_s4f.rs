//! Block simulation stage 4, piece `s4f`: `From File` (Sources) and `To File`
//! (Sinks) blocks reading and writing `.mat` files (`Array` and `Timeseries`
//! formats).
//!
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/fromfile.html
//! - https://www.mathworks.com/help/simulink/slref/tofile.html
//!
//! Expected values are closed-form analytic expressions (`sin(t)`, `t^2 + t`,
//! exact piecewise linear/ZOH/extrapolated/cyclic formulas) and exact
//! round-trip identities.
use matrust::{Array, Engine};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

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

// Analytic reference: y(t) = sin(t) at fixed steps t = 0:0.1:2.
// To File (SaveFormat='Array', MatrixName='sig') writes a 2 x N double matrix
// where row 1 is time t and row 2 is sin(t).
#[test]
fn blocksim_s4f_to_file_array_format_row1_time_matches_analytic() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave', 'm/Src', 'Amplitude', '1', 'Frequency', '1', 'Phase', '0');
         add_block('simulink/Sinks/To File', 'm/Sink', ...
             'Filename', 'sine_out.mat', 'MatrixName', 'sig', 'SaveFormat', 'Array');
         add_line('m', 'Src/1', 'Sink/1');
         set_param('m', 'Solver', 'ode1', 'FixedStep', '0.1', 'StopTime', '2');
         out = sim('m');
         load('sine_out.mat');",
    );
    assert!(dir.path().join("sine_out.mat").is_file());
    holds(&mut e, "isequal(size(sig), [2, numel(out.tout)])");
    holds(&mut e, "max(abs(sig(1, :) - out.tout')) <= 1e-12");
    holds(&mut e, "max(abs(sig(2, :) - sin(out.tout'))) <= 1e-12");

    // Bare filename without .mat extension appends .mat and overwrites existing file.
    run(
        &mut e,
        "set_param('m/Src', 'Amplitude', '3');
         set_param('m/Sink', 'FileName', 'sine_out');
         out2 = sim('m');
         clear sig;
         load('sine_out.mat');",
    );
    holds(&mut e, "max(abs(sig(2, :) - 3*sin(out2.tout'))) <= 1e-12");
}

// Analytic reference: 3-wide signal [t; 2*t; -3*t] at t = 0:0.25:2 (N = 9)
// with Decimation = 2 keeps samples k = 0, 2, 4, 6, 8 -> ceil(9/2) = 5 columns,
// yielding a 4 x 5 matrix.
#[test]
fn blocksim_s4f_to_file_vector_array_and_decimation() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock', 'm/Clk');
         add_block('simulink/Math Operations/Gain', 'm/G', 'Gain', '[1 2 -3]');
         add_block('simulink/Sinks/To File', 'm/Sink', ...
             'Filename', 'vec_dec.mat', 'MatrixName', 'vmat', ...
             'SaveFormat', 'Array', 'Decimation', '2');
         add_line('m', 'Clk/1', 'G/1');
         add_line('m', 'G/1', 'Sink/1');
         set_param('m', 'Solver', 'ode1', 'FixedStep', '0.25', 'StopTime', '2');
         out = sim('m');
         load('vec_dec.mat');",
    );
    holds(&mut e, "numel(out.tout) == 9");
    holds(&mut e, "isequal(size(vmat), [4, 5])");
    holds(&mut e, "max(abs(vmat(1, :) - [0 0.5 1 1.5 2])) <= 1e-12");
    holds(&mut e, "max(abs(vmat(2, :) - [0 0.5 1 1.5 2])) <= 1e-12");
    holds(&mut e, "max(abs(vmat(3, :) - 2*[0 0.5 1 1.5 2])) <= 1e-12");
    holds(
        &mut e,
        "max(abs(vmat(4, :) - (-3)*[0 0.5 1 1.5 2])) <= 1e-12",
    );
}

// Analytic reference: 2x2 matrix signal t * [1 3; 2 4] logged via To File
// (SaveFormat='Timeseries') yields struct with Time (N x 1) and Data (2 x 2 x N),
// and preserves complex signals and typed (int16) signals in Timeseries format.
#[test]
fn blocksim_s4f_to_file_timeseries_format_matrix_and_load() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock', 'm/Clk');
         add_block('simulink/Math Operations/Gain', 'm/G', 'Gain', '[1 3; 2 4]');
         add_block('simulink/Sinks/To File', 'm/Sink', ...
             'Filename', 'mat_ts.mat', 'MatrixName', 'ts_mat', 'SaveFormat', 'Timeseries');
         add_line('m', 'Clk/1', 'G/1');
         add_line('m', 'G/1', 'Sink/1');
         set_param('m', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '1.5');
         out = sim('m');
         load('mat_ts.mat');",
    );
    holds(&mut e, "isstruct(ts_mat)");
    holds(&mut e, "strcmp(ts_mat.Name, 'ts_mat')");
    holds(&mut e, "isequal(size(ts_mat.Time), [4, 1])");
    holds(&mut e, "max(abs(ts_mat.Time - [0; 0.5; 1; 1.5])) <= 1e-12");
    holds(&mut e, "isequal(size(ts_mat.Data), [2, 2, 4])");
    holds(
        &mut e,
        "max(abs(ts_mat.Data(:, :, 1) - zeros(2, 2)), [], 'all') <= 1e-12",
    );
    holds(
        &mut e,
        "max(abs(ts_mat.Data(:, :, 3) - [1 3; 2 4]), [], 'all') <= 1e-12",
    );
    holds(
        &mut e,
        "max(abs(ts_mat.Data(:, :, 4) - 1.5*[1 3; 2 4]), [], 'all') <= 1e-12",
    );

    // Complex signal in Timeseries format preserves imaginary part.
    run(
        &mut e,
        "new_system('mc');
         add_block('simulink/Sources/Constant', 'mc/C', 'Value', '2 + 5i');
         add_block('simulink/Sinks/To File', 'mc/Sink', ...
             'Filename', 'cplx_ts.mat', 'MatrixName', 'zc', 'SaveFormat', 'Timeseries');
         add_line('mc', 'C/1', 'Sink/1');
         set_param('mc', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '1');
         sim('mc');
         load('cplx_ts.mat');",
    );
    holds(&mut e, "isequal(size(zc.Data), [3, 1])");
    holds(&mut e, "max(abs(zc.Data - (2 + 5i))) <= 1e-12");

    // Typed signal (int16) in Timeseries format preserves integer class.
    run(
        &mut e,
        "new_system('mt');
         add_block('simulink/Sources/Constant', 'mt/C', 'Value', 'int16(7)');
         add_block('simulink/Sinks/To File', 'mt/Sink', ...
             'Filename', 'typed_ts.mat', 'MatrixName', 'ti', 'SaveFormat', 'Timeseries');
         add_line('mt', 'C/1', 'Sink/1');
         set_param('mt', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '1');
         sim('mt');
         load('typed_ts.mat');",
    );
    holds(&mut e, "isa(ti.Data, 'int16')");
    holds(&mut e, "isequal(ti.Data, int16([7; 7; 7]))");
}

// Analytic reference: u(t) = 2*t + 1 saved as [t; 2*t + 1] in in.mat,
// linearly interpolated by From File and integrated from x(0) = 0 under ode45:
// x(t) = integral_0^t (2*s + 1) ds = t^2 + t.
#[test]
fn blocksim_s4f_from_file_array_linear_interpolation_ode45() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "t = [0 0.5 1 2 3];
         u = [t; 2*t + 1];
         save('in.mat', 'u');
         new_system('m');
         add_block('simulink/Sources/From File', 'm/Src', 'FileName', 'in.mat', 'Interpolate', 'on');
         add_block('simulink/Continuous/Integrator', 'm/Int', 'InitialCondition', '0');
         add_block('simulink/Sinks/Out1', 'm/Out1');
         add_line('m', 'Src/1', 'Int/1');
         add_line('m', 'Int/1', 'Out1/1');
         set_param('m', 'Solver', 'ode45', 'StopTime', '3', 'RelTol', '1e-8', 'AbsTol', '1e-10', 'SaveFormat', 'Array');
         out = sim('m');",
    );
    holds(
        &mut e,
        "max(abs(out.yout - (out.tout.^2 + out.tout))) <= 1e-6",
    );
}

// Exact piecewise formulas for (0,0), (1,1), (2,4) sampled at t = 0:0.5:3.5:
// - Interpolate='on' + Extrapolation: [0, 0.5, 1, 2.5, 4, 5.5, 7, 8.5]
// - Interpolate='on' + Holding final value: [0, 0.5, 1, 2.5, 4, 4, 4, 4]
// - Interpolate='on' + Setting to zero: [0, 0.5, 1, 2.5, 4, 0, 0, 0]
// - Interpolate='on' + Cyclic repetition (period 2): [0, 0.5, 1, 2.5, 4, 0.5, 1, 2.5]
// - Interpolate='off' + Holding final value: [0, 0, 1, 1, 4, 4, 4, 4]
// - Interpolate='off' + Setting to zero: [0, 0, 1, 1, 4, 0, 0, 0]
// - Interpolate='off' + Extrapolation (ZOH holds final): [0, 0, 1, 1, 4, 4, 4, 4]
// - Interpolate='off' + Cyclic repetition (period 2): [0, 0, 1, 1, 4, 0, 1, 1]
// Plus ode45 integral of ZOH steps on (0,1), (0.33,2), (1.27,3) over [0, 2]:
// 0.33*1 + 0.94*2 + 0.73*3 = 4.4.
#[test]
fn blocksim_s4f_from_file_zero_order_hold_and_after_final_modes() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "u = [0 1 2; 0 1 4];
         save('pw.mat', 'u');
         new_system('m');
         add_block('simulink/Sources/From File', 'm/Src', 'FileName', 'pw.mat');
         add_block('simulink/Sinks/Out1', 'm/Out1');
         add_line('m', 'Src/1', 'Out1/1');
         set_param('m', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '3.5', 'SaveFormat', 'Array');",
    );
    // Interpolate = 'on' across all 4 OutputAfterFinalValue modes.
    run(
        &mut e,
        "set_param('m/Src', 'Interpolate', 'on', 'OutputAfterFinalValue', 'Extrapolation');
         out = sim('m');",
    );
    holds(
        &mut e,
        "max(abs(out.yout' - [0 0.5 1 2.5 4 5.5 7 8.5])) <= 1e-12",
    );
    run(
        &mut e,
        "set_param('m/Src', 'OutputAfterFinalValue', 'Holding final value');
         out = sim('m');",
    );
    holds(
        &mut e,
        "max(abs(out.yout' - [0 0.5 1 2.5 4 4 4 4])) <= 1e-12",
    );
    run(
        &mut e,
        "set_param('m/Src', 'OutputAfterFinalValue', 'Setting to zero');
         out = sim('m');",
    );
    holds(
        &mut e,
        "max(abs(out.yout' - [0 0.5 1 2.5 4 0 0 0])) <= 1e-12",
    );
    run(
        &mut e,
        "set_param('m/Src', 'OutputAfterFinalValue', 'Cyclic repetition');
         out = sim('m');",
    );
    holds(
        &mut e,
        "max(abs(out.yout' - [0 0.5 1 2.5 4 0.5 1 2.5])) <= 1e-12",
    );

    // Interpolate = 'off' (zero-order hold) across all 4 OutputAfterFinalValue modes.
    run(
        &mut e,
        "set_param('m/Src', 'Interpolate', 'off', 'OutputAfterFinalValue', 'Holding final value');
         out = sim('m');",
    );
    holds(&mut e, "max(abs(out.yout' - [0 0 1 1 4 4 4 4])) <= 1e-12");
    run(
        &mut e,
        "set_param('m/Src', 'OutputAfterFinalValue', 'Setting to zero');
         out = sim('m');",
    );
    holds(&mut e, "max(abs(out.yout' - [0 0 1 1 4 0 0 0])) <= 1e-12");
    run(
        &mut e,
        "set_param('m/Src', 'OutputAfterFinalValue', 'Extrapolation');
         out = sim('m');",
    );
    holds(&mut e, "max(abs(out.yout' - [0 0 1 1 4 4 4 4])) <= 1e-12");
    run(
        &mut e,
        "set_param('m/Src', 'OutputAfterFinalValue', 'Cyclic repetition');
         out = sim('m');",
    );
    holds(&mut e, "max(abs(out.yout' - [0 0 1 1 4 0 1 1])) <= 1e-12");

    // Variable-step ode45 lands on ZOH discontinuities via time_hits (ZeroCross='on').
    run(
        &mut e,
        "u = [0 0.33 1.27; 1 2 3];
         save('steps.mat', 'u');
         new_system('mv');
         add_block('simulink/Sources/From File', 'mv/Src', 'FileName', 'steps.mat', ...
             'Interpolate', 'off', 'ZeroCross', 'on', 'OutputAfterFinalValue', 'Holding final value');
         add_block('simulink/Continuous/Integrator', 'mv/Int');
         add_block('simulink/Sinks/Out1', 'mv/Out1');
         add_line('mv', 'Src/1', 'Int/1');
         add_line('mv', 'Int/1', 'Out1/1');
         set_param('mv', 'Solver', 'ode45', 'StopTime', '2', 'SaveFormat', 'Array');
         outv = sim('mv');",
    );
    holds(
        &mut e,
        "any(abs(outv.tout - 0.33) <= 1e-12) && any(abs(outv.tout - 1.27) <= 1e-12)",
    );
    holds(&mut e, "abs(outv.yout(end) - 4.4) <= 1e-9");
}

// Analytic reference: 3-row array [t; 10*t; -5*t + 2] played back as a 2-wide
// vector at discrete SampleTime = 0.1 (with bare filename without .mat extension
// and search-path lookup via addpath).
#[test]
fn blocksim_s4f_from_file_vector_signal_and_discrete_sample_time() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("data_lib");
    std::fs::create_dir_all(&sub).unwrap();
    let mut e = Engine::default();
    e.set_file_directory(&sub).unwrap();
    run(
        &mut e,
        "t = [0 0.5 1.0];
         u = [t; 10*t; -5*t + 2];
         save('vec_in.mat', 'u');",
    );
    // Switch file directory to parent and resolve bare 'vec_in' from search path.
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        &format!(
            "addpath('{}');
             new_system('m');
             add_block('simulink/Sources/From File', 'm/Src', ...
                 'FileName', 'vec_in', 'SampleTime', '0.1', 'Interpolate', 'on');
             add_block('simulink/Sinks/Out1', 'm/Out1');
             add_line('m', 'Src/1', 'Out1/1');
             set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.5', 'SaveFormat', 'Array');
             out = sim('m');",
            quoted(&sub)
        ),
    );
    holds(&mut e, "isequal(size(out.yout), [6, 2])");
    holds(&mut e, "max(abs(out.yout(:, 1) - 10*out.tout)) <= 1e-12");
    holds(
        &mut e,
        "max(abs(out.yout(:, 2) - (-5*out.tout + 2))) <= 1e-12",
    );
}

// Exact round-trip identity: Model A writes via To File (both Array and
// Timeseries formats, including 2-wide vector and 2x2 matrix signals), Model B
// reads back via From File and reproduces Model A's output identically.
#[test]
fn blocksim_s4f_to_file_then_from_file_roundtrip_array_and_timeseries() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "new_system('ma');
         add_block('simulink/Sources/Sine Wave', 'ma/Src', 'Amplitude', '[2; -1.5]', 'Frequency', '[1; 3]');
         add_block('simulink/Sinks/To File', 'ma/ToArr', ...
             'Filename', 'rt_arr.mat', 'MatrixName', 'arr_sig', 'SaveFormat', 'Array');
         add_block('simulink/Sinks/To File', 'ma/ToTs', ...
             'Filename', 'rt_ts.mat', 'MatrixName', 'ts_sig', 'SaveFormat', 'Timeseries');
         add_block('simulink/Sinks/Out1', 'ma/Out1');
         add_line('ma', 'Src/1', 'ToArr/1');
         add_line('ma', 'Src/1', 'ToTs/1');
         add_line('ma', 'Src/1', 'Out1/1');
         set_param('ma', 'Solver', 'ode1', 'FixedStep', '0.05', 'StopTime', '1', 'SaveFormat', 'Array');
         outA = sim('ma');

         new_system('mb');
         add_block('simulink/Sources/From File', 'mb/FromArr', 'FileName', 'rt_arr.mat');
         add_block('simulink/Sources/From File', 'mb/FromTs', 'FileName', 'rt_ts.mat');
         add_block('simulink/Sinks/Out1', 'mb/OutArr');
         add_block('simulink/Sinks/Out1', 'mb/OutTs');
         add_line('mb', 'FromArr/1', 'OutArr/1');
         add_line('mb', 'FromTs/1', 'OutTs/1');
         set_param('mb', 'Solver', 'ode1', 'FixedStep', '0.05', 'StopTime', '1', 'SaveFormat', 'Array');
         outB = sim('mb');",
    );
    holds(
        &mut e,
        "max(abs(outB.yout(:, 1:2) - outA.yout), [], 'all') <= 1e-12",
    );
    holds(
        &mut e,
        "max(abs(outB.yout(:, 3:4) - outA.yout), [], 'all') <= 1e-12",
    );

    // 2x2 matrix round-trip through Timeseries format.
    run(
        &mut e,
        "new_system('mmA');
         add_block('simulink/Sources/Clock', 'mmA/Clk');
         add_block('simulink/Math Operations/Gain', 'mmA/G', 'Gain', '[1 2; 3 4]');
         add_block('simulink/Sinks/To File', 'mmA/ToTs', ...
             'Filename', 'rt_mat.mat', 'MatrixName', 'm_ts', 'SaveFormat', 'Timeseries');
         add_line('mmA', 'Clk/1', 'G/1');
         add_line('mmA', 'G/1', 'ToTs/1');
         set_param('mmA', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '1');
         sim('mmA');

         new_system('mmB');
         add_block('simulink/Sources/From File', 'mmB/FromTs', 'FileName', 'rt_mat.mat');
         add_block('simulink/Sinks/To Workspace', 'mmB/TW', 'VariableName', 'mat_out', 'SaveFormat', 'Array');
         add_line('mmB', 'FromTs/1', 'TW/1');
         set_param('mmB', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '1');
         outM = sim('mmB');",
    );
    holds(&mut e, "isequal(size(outM.mat_out), [2, 2, 3])");
    holds(
        &mut e,
        "max(abs(outM.mat_out(:, :, 2) - 0.5*[1 2; 3 4]), [], 'all') <= 1e-12",
    );
    holds(
        &mut e,
        "max(abs(outM.mat_out(:, :, 3) - [1 2; 3 4]), [], 'all') <= 1e-12",
    );
}

// Error validation for To File: bad SaveFormat, invalid MatrixName, empty
// Filename, bad Decimation, complex signal in Array mode, 2x2 matrix signal in
// Array mode, and aborted run (NaN output) writes no file.
#[test]
fn blocksim_s4f_to_file_error_cases_and_no_write_on_sim_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant', 'm/C', 'Value', '1');
         add_block('simulink/Sinks/To File', 'm/Sink', 'Filename', 'err_out.mat');
         add_line('m', 'C/1', 'Sink/1');
         set_param('m', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '1');",
    );
    // Bad SaveFormat
    run(&mut e, "set_param('m/Sink', 'SaveFormat', 'Structure');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Sink") && err.contains("SaveFormat"),
        "unexpected error: {err}"
    );
    // Invalid MatrixName
    run(
        &mut e,
        "set_param('m/Sink', 'SaveFormat', 'Array', 'MatrixName', '1bad');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Sink") && err.contains("MatrixName"),
        "unexpected error: {err}"
    );
    // Empty Filename
    run(
        &mut e,
        "set_param('m/Sink', 'MatrixName', 'ok', 'Filename', '');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Sink") && err.contains("Filename"),
        "unexpected error: {err}"
    );
    // Bad Decimation
    run(
        &mut e,
        "set_param('m/Sink', 'Filename', 'err_out.mat', 'Decimation', '0');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Sink") && err.contains("Decimation"),
        "unexpected error: {err}"
    );
    // 2x2 matrix signal in Array mode
    run(
        &mut e,
        "set_param('m/Sink', 'Decimation', '1', 'SaveFormat', 'Array');
         set_param('m/C', 'Value', '[1 2; 3 4]');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Sink") && err.contains("Array"),
        "unexpected error: {err}"
    );
    // Complex signal in Array mode
    run(&mut e, "set_param('m/C', 'Value', '1 + 2i');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Sink") && err.contains("real"),
        "unexpected error: {err}"
    );
    assert!(!dir.path().join("err_out.mat").exists());

    // Aborted run (0 / 0 -> NaN error) must not write the output file.
    run(
        &mut e,
        "new_system('mnan');
         add_block('simulink/Sources/Step', 'mnan/Num', 'Time', '0.5', 'Before', '1', 'After', '0');
         add_block('simulink/Sources/Step', 'mnan/Den', 'Time', '0.5', 'Before', '1', 'After', '0');
         add_block('simulink/Math Operations/Divide', 'mnan/Div');
         add_block('simulink/Sinks/To File', 'mnan/Sink', 'Filename', 'aborted.mat', 'SaveFormat', 'Array');
         add_line('mnan', 'Num/1', 'Div/1');
         add_line('mnan', 'Den/1', 'Div/2');
         add_line('mnan', 'Div/1', 'Sink/1');
         set_param('mnan', 'Solver', 'ode1', 'FixedStep', '0.25', 'StopTime', '1');",
    );
    let err = error(&mut e, "sim('mnan');");
    assert!(
        err.contains("mnan/Div") || err.contains("NaN") || err.contains("finite"),
        "unexpected error: {err}"
    );
    assert!(
        !dir.path().join("aborted.mat").exists(),
        "To File must not write output file when simulation fails"
    );
}

// Error cases for From File: missing .mat, 1-row matrix, non-monotonic time,
// non-finite time, empty .mat (0 variables), corrupt .mat, complex array, and
// struct missing Time/Data — all errors name the block path.
#[test]
fn blocksim_s4f_from_file_error_cases() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/From File', 'm/Src', 'FileName', 'does_not_exist.mat');
         add_block('simulink/Sinks/Out1', 'm/Out1');
         add_line('m', 'Src/1', 'Out1/1');
         set_param('m', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '1');",
    );
    // Missing file
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("does_not_exist.mat"),
        "unexpected error: {err}"
    );
    // 1-row matrix (no data rows)
    run(
        &mut e,
        "one_row = [0 1 2]; save('one_row.mat', 'one_row');
         set_param('m/Src', 'FileName', 'one_row.mat');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("at least 2 rows"),
        "unexpected error: {err}"
    );
    // Non-monotonic time vector
    run(
        &mut e,
        "bad_t = [0 2 1; 10 20 30]; save('bad_t.mat', 'bad_t');
         set_param('m/Src', 'FileName', 'bad_t.mat');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("must not decrease"),
        "unexpected error: {err}"
    );
    // Non-finite time
    run(
        &mut e,
        "nan_t = [0 NaN 2; 1 2 3]; save('nan_t.mat', 'nan_t');
         set_param('m/Src', 'FileName', 'nan_t.mat');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("finite"),
        "unexpected error: {err}"
    );
    // Empty MAT file (0 variables)
    let empty_mat = dir.path().join("empty.mat");
    matrust::files::save_array_workspace(&empty_mat, &BTreeMap::new(), &AtomicBool::new(false))
        .unwrap();
    run(&mut e, "set_param('m/Src', 'FileName', 'empty.mat');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("no variables"),
        "unexpected error: {err}"
    );
    // Corrupt MAT file
    let corrupt_mat = dir.path().join("corrupt.mat");
    std::fs::write(&corrupt_mat, b"not a valid mat file at all").unwrap();
    run(&mut e, "set_param('m/Src', 'FileName', 'corrupt.mat');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("corrupt.mat"),
        "unexpected error: {err}"
    );
    // Complex array
    run(
        &mut e,
        "c_arr = [0 1; 1+2i 3+4i]; save('cplx_arr.mat', 'c_arr');
         set_param('m/Src', 'FileName', 'cplx_arr.mat');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("complex"),
        "unexpected error: {err}"
    );
    // Struct missing Time/Data fields
    run(
        &mut e,
        "bad_s = struct('foo', 1); save('bad_s.mat', 'bad_s');
         set_param('m/Src', 'FileName', 'bad_s.mat');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/Src") && err.contains("Time"),
        "unexpected error: {err}"
    );
}

// SLX round-trip: From File -> Gain -> To File saves to .slx, passes
// tool/slx-opc-check.py, reloads, and produces identical output .mat data.
#[test]
fn blocksim_s4f_slx_roundtrip_with_from_file_and_to_file() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("file_chain.slx");
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        &format!(
            "t = [0 0.5 1 2];
             u = [t; 3*t + 1];
             save('chain_in.mat', 'u');
             new_system('file_chain');
             add_block('simulink/Sources/From File', 'file_chain/InFile', ...
                 'FileName', 'chain_in.mat', 'Interpolate', 'on', 'OutputAfterFinalValue', 'Holding final value');
             add_block('simulink/Math Operations/Gain', 'file_chain/G', 'Gain', '2.5');
             add_block('simulink/Sinks/To File', 'file_chain/OutFile', ...
                 'Filename', 'chain_out_before.mat', 'MatrixName', 'y_logged', 'SaveFormat', 'Array');
             add_line('file_chain', 'InFile/1', 'G/1');
             add_line('file_chain', 'G/1', 'OutFile/1');
             set_param('file_chain', 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '2.5');
             sim('file_chain');
             load('chain_out_before.mat');
             before_y = y_logged;
             set_param('file_chain/OutFile', 'Filename', 'chain_out_after.mat');
             save_system('file_chain', '{}');
             bdclose('file_chain');",
            quoted(&slx_path)
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             sim('file_chain');
             clear y_logged;
             load('chain_out_after.mat');
             after_y = y_logged;",
            quoted(&slx_path)
        ),
    );
    holds(&mut e, "isequal(size(before_y), size(after_y))");
    holds(&mut e, "max(abs(before_y - after_y), [], 'all') <= 1e-12");
    // Analytic check: 2.5 * [1, 2.5, 4, 5.5, 7, 7] at t = 0:0.5:2.5 (holding final value 7 after t = 2).
    holds(
        &mut e,
        "max(abs(after_y(2, :) - 2.5*[1 2.5 4 5.5 7 7])) <= 1e-12",
    );
}
