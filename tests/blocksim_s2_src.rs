//! Block simulation stage 2, piece `src`: the stage-2 Sources and Sinks
//! through the model API (new_system, add_block, set_param, add_line, sim).
//! Expected values come from the closed form named in each test's comment
//! (behaviour from the public block reference pages,
//! https://www.mathworks.com/help/simulink/slref/<block>.html). The random
//! sources use our own seeded generator, so they are checked by statistics
//! (4 sigma over 10 000 samples) and same-seed equality, not exact numbers.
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

/// Model `m` with one source block `m/S` (extra dialog values in `args`)
/// wired to Out1, logged as an array.
fn source(e: &mut Engine, path: &str, args: &str) {
    let args = if args.is_empty() {
        String::new()
    } else {
        format!(",{args}")
    };
    run(
        e,
        &format!(
            "bdclose('all'); new_system('m');
             add_block('{path}','m/S'{args});
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','S/1','Out1/1');
             set_param('m','SaveFormat','Array');"
        ),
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

// ---- Digital Clock ----

// Digital Clock page: the output is the time of the latest sample hit,
// held between hits: floor(t / Ts) * Ts.
#[test]
fn digital_clock_holds_the_latest_hit_time() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Digital Clock",
        "'SampleTime','0.25'",
    );
    sim(&mut e, "0.05", "1");
    holds(&mut e, "numel(y) == 21");
    holds(&mut e, "abs(y - floor(round(t/0.05)/5)*0.25) <= 1e-12");
}

#[test]
fn digital_clock_rejects_a_continuous_sample_time() {
    let mut e = Engine::default();
    source(&mut e, "simulink/Sources/Digital Clock", "'SampleTime','0'");
    assert_contains(
        &sim_error(&mut e),
        "'SampleTime' must be a positive discrete sample time",
    );
}

// ---- Signal Generator ----

// Analytic: sine A sin(w t) with w in rad/s (default units); sawtooth with
// f in Hz rises from -A to A once per period: A (2 mod(f t, 1) - 1).
#[test]
fn signal_generator_sine_and_sawtooth() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Signal Generator','m/G1','Amplitude','2','Frequency','3');
         add_block('simulink/Sources/Signal Generator','m/G2','WaveForm','sawtooth','Amplitude','2','Frequency','0.5','Units','Hertz');
         add_block('simulink/Sinks/Out1','m/Out1'); add_block('simulink/Sinks/Out1','m/Out2');
         add_line('m','G1/1','Out1/1'); add_line('m','G2/1','Out2/1');
         set_param('m','SaveFormat','Array');",
    );
    sim(&mut e, "0.1", "5");
    holds(&mut e, "abs(y(:,1) - 2*sin(3*t)) <= 1e-12");
    holds(&mut e, "abs(y(:,2) - 2*(2*mod(0.5*t,1) - 1)) <= 1e-9");
}

// Analytic: square A sgn(sin(2 pi f t)), checked away from the zeros.
#[test]
fn signal_generator_square_wave() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Signal Generator",
        "'WaveForm','square','Amplitude','1.5','Frequency','0.3','Units','Hertz'",
    );
    sim(&mut e, "0.1", "10");
    holds(&mut e, "abs(y) == 1.5");
    run(&mut e, "s = sin(2*pi*0.3*t); k = abs(s) > 1e-9;");
    holds(&mut e, "y(k) == 1.5*sign(s(k))");
}

#[test]
fn signal_generator_rejects_an_unknown_waveform() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Signal Generator",
        "'WaveForm','triangle'",
    );
    assert_contains(
        &sim_error(&mut e),
        "invalid setting 'triangle' for parameter 'WaveForm'",
    );
}

// ---- Chirp Signal ----

// Analytic linear chirp: frequency f1 + (f2 - f1) t / T, so the phase is
// 2 pi (f1 t + (f2 - f1) t^2 / (2 T)); the same as
// scipy.signal.chirp(t, f0=f1, t1=T, f1=f2, method='linear', phi=-90).
#[test]
fn chirp_signal_follows_the_linear_chirp_formula() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Chirp Signal",
        "'f1','0.5','T','4','f2','2'",
    );
    sim(&mut e, "0.01", "6");
    holds(
        &mut e,
        "abs(y - sin(2*pi*(0.5*t + (2-0.5)*t.^2/(2*4)))) <= 1e-11",
    );
}

#[test]
fn chirp_signal_rejects_a_zero_target_time() {
    let mut e = Engine::default();
    source(&mut e, "simulink/Sources/Chirp Signal", "'T','0'");
    assert_contains(&sim_error(&mut e), "'T' (target time) must be positive");
}

// ---- Random Number ----

/// Mean and variance of `y(:,col)` within 4 sigma of `mean` and `var`
/// (`var_sd` = standard deviation of the sample variance).
fn moments_within_4_sigma(e: &mut Engine, col: usize, mean: f64, var: f64, var_sd: f64) {
    holds(e, "size(y,1) == 10000");
    holds(
        e,
        &format!("abs(mean(y(:,{col})) - {mean}) <= 4*sqrt({var}/10000)"),
    );
    holds(e, &format!("abs(var(y(:,{col})) - {var}) <= 4*{var_sd}"));
}

// Statistics: Gaussian mean 2, variance 4 over 10 000 hits; the sample
// variance has standard deviation sigma^2 sqrt(2/(N-1)).
#[test]
fn random_number_mean_and_variance_over_10000_samples() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Random Number",
        "'Mean','2','Variance','4','Seed','5','SampleTime','0.1'",
    );
    sim(&mut e, "0.1", "999.9");
    moments_within_4_sigma(&mut e, 1, 2., 4., 4. * (2f64 / 9999.).sqrt());
}

// The same seed gives the same sequence, run after run; another seed a
// different one.
#[test]
fn random_number_same_seed_same_sequence() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Random Number','m/A','Seed','7');
         add_block('simulink/Sources/Random Number','m/B','Seed','7');
         add_block('simulink/Sources/Random Number','m/C','Seed','8');
         add_block('simulink/Sinks/Out1','m/Out1'); add_block('simulink/Sinks/Out1','m/Out2');
         add_block('simulink/Sinks/Out1','m/Out3');
         add_line('m','A/1','Out1/1'); add_line('m','B/1','Out2/1'); add_line('m','C/1','Out3/1');
         set_param('m','SaveFormat','Array');",
    );
    sim(&mut e, "0.1", "5");
    holds(&mut e, "isequal(y(:,1), y(:,2))");
    holds(&mut e, "any(y(:,1) ~= y(:,3))");
    run(&mut e, "first = y;");
    sim(&mut e, "0.1", "5");
    holds(&mut e, "isequal(first, y)");
    // Held between hits: Ts 0.1 sampled every 0.05 repeats each draw twice.
    sim(&mut e, "0.05", "5");
    holds(&mut e, "isequal(y(1:2:end-1,1), y(2:2:end,1))");
    holds(&mut e, "isequal(y(1:2:end,1), first(:,1))");
}

#[test]
fn random_number_rejects_a_negative_variance() {
    let mut e = Engine::default();
    source(&mut e, "simulink/Sources/Random Number", "'Variance','-1'");
    assert_contains(&sim_error(&mut e), "'Variance' must not be negative");
    source(&mut e, "simulink/Sources/Random Number", "'Seed','-3'");
    assert_contains(&sim_error(&mut e), "'Seed' must hold whole numbers");
}

// ---- Uniform Random Number ----

// Statistics: uniform on [-1, 3]: mean 1, variance 16/12; the sample
// variance has variance (mu4 - sigma^4)/N with mu4 = (b-a)^4/80.
#[test]
fn uniform_random_number_mean_variance_and_range() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Uniform Random Number",
        "'Minimum','-1','Maximum','3','Seed','1'",
    );
    sim(&mut e, "0.1", "999.9");
    let var_sd = (256f64 * (1. / 80. - 1. / 144.) / 10000.).sqrt();
    moments_within_4_sigma(&mut e, 1, 1., 16. / 12., var_sd);
    holds(&mut e, "y >= -1 & y <= 3");
}

#[test]
fn uniform_random_number_same_seed_same_sequence() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Uniform Random Number",
        "'Seed','42'",
    );
    sim(&mut e, "0.1", "3");
    run(&mut e, "first = y;");
    sim(&mut e, "0.1", "3");
    holds(&mut e, "isequal(first, y)");
    holds(&mut e, "numel(unique(y)) > 25");
}

#[test]
fn uniform_random_number_rejects_maximum_below_minimum() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Uniform Random Number",
        "'Minimum','2','Maximum','1'",
    );
    assert_contains(
        &sim_error(&mut e),
        "'Maximum' must not be less than 'Minimum'",
    );
}

// ---- Band-Limited White Noise ----

// Band-Limited White Noise page: zero-mean Gaussian samples with variance
// noise power / Ts (0.1 / 0.1 = 1 with the defaults) held for Ts.
#[test]
fn band_limited_white_noise_variance_is_power_over_ts() {
    let mut e = Engine::default();
    source(&mut e, "simulink/Sources/Band-Limited White Noise", "");
    sim(&mut e, "0.1", "999.9");
    moments_within_4_sigma(&mut e, 1, 0., 1., (2f64 / 9999.).sqrt());
    // Power 0.2 at Ts 0.05: variance 4.
    source(
        &mut e,
        "simulink/Sources/Band-Limited White Noise",
        "'Cov','0.2','Ts','0.05','seed','11'",
    );
    sim(&mut e, "0.05", "499.95");
    moments_within_4_sigma(&mut e, 1, 0., 4., 4. * (2f64 / 9999.).sqrt());
}

#[test]
fn band_limited_white_noise_rejects_a_zero_ts() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Band-Limited White Noise",
        "'Ts','0'",
    );
    assert_contains(
        &sim_error(&mut e),
        "'Ts' must be a positive discrete sample time",
    );
}

// ---- Repeating Sequence ----

// Repeating Sequence page: the line through the (time, value) points,
// repeated with the period of the last time; the default [0 2], [0 2] is a
// sawtooth mod(t, 2), and [0 1 2], [0 1 0] a triangle.
#[test]
fn repeating_sequence_sawtooth_and_triangle() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Repeating Sequence','m/A');
         add_block('simulink/Sources/Repeating Sequence','m/B','rep_seq_t','[0 1 2]','rep_seq_y','[0 1 0]');
         add_block('simulink/Sinks/Out1','m/Out1'); add_block('simulink/Sinks/Out1','m/Out2');
         add_line('m','A/1','Out1/1'); add_line('m','B/1','Out2/1');
         set_param('m','SaveFormat','Array');",
    );
    sim(&mut e, "0.1", "5");
    run(&mut e, "tau = mod(round(t/0.1), 20)*0.1;");
    holds(&mut e, "abs(y(:,1) - tau) <= 1e-9");
    holds(&mut e, "abs(y(:,2) - (1 - abs(tau - 1))) <= 1e-9");
}

#[test]
fn repeating_sequence_rejects_decreasing_times() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence",
        "'rep_seq_t','[0 2 1]','rep_seq_y','[0 1 2]'",
    );
    assert_contains(&sim_error(&mut e), "must be monotonically increasing");
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence",
        "'rep_seq_t','[0 1 2]','rep_seq_y','[0 1]'",
    );
    assert_contains(&sim_error(&mut e), "the same number of elements");
}

// ---- Repeating Sequence Stair ----

// Repeating Sequence Stair page: one value per sample hit, from the first
// again after the last; inherited (-1) takes the fixed step.
#[test]
fn repeating_sequence_stair_cycles_the_values() {
    let mut e = Engine::default();
    source(&mut e, "simulink/Sources/Repeating Sequence Stair", "");
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, [3 1 4 2 1 3 1 4 2 1 3]')");
}

// A discrete sample time twice the step holds each value for two steps.
#[test]
fn repeating_sequence_stair_holds_between_slower_hits() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence Stair",
        "'OutValues','[5 -1 2]','tsamp','0.2'",
    );
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, [5 5 -1 -1 2 2 5 5 -1 -1 2]')");
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence Stair",
        "'tsamp','0'",
    );
    assert_contains(
        &sim_error(&mut e),
        "'tsamp' must be a discrete sample time or -1",
    );
}

// ---- Repeating Sequence Interpolated ----

// Repeating Sequence Interpolated page: the table interpolated at each hit
// (Ts 0.01) and repeated with the period of the last time; expected values
// from interp1 on the default table.
#[test]
fn repeating_sequence_interpolated_default_table() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence Interpolated",
        "",
    );
    sim(&mut e, "0.01", "2.5");
    run(
        &mut e,
        "tau = mod(round(t/0.01), 100)*0.01;
         want = interp1([0 0.1 0.5 0.6 1], [3 1 4 2 1], tau);",
    );
    holds(&mut e, "abs(y - want) <= 1e-9");
}

// 'Use Input Below' holds the value at the latest table time.
#[test]
fn repeating_sequence_interpolated_use_input_below() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence Interpolated",
        "'LookUpMeth','Use Input Below','tsamp','0.1'",
    );
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, [3 1 1 1 1 4 2 2 2 2 3]')");
}

#[test]
fn repeating_sequence_interpolated_rejects_bad_tables() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence Interpolated",
        "'TimeValues','[0 1]'",
    );
    assert_contains(&sim_error(&mut e), "the same number of elements");
    source(
        &mut e,
        "simulink/Sources/Repeating Sequence Interpolated",
        "'tsamp','-1'",
    );
    assert_contains(
        &sim_error(&mut e),
        "'tsamp' must be a positive discrete sample time",
    );
}

// ---- Counter Free-Running ----

// Counter Free-Running page: counts 0 .. 2^NumBits - 1 one per hit, then
// wraps to 0.
#[test]
fn counter_free_running_wraps_after_2_to_the_numbits() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Counter Free-Running",
        "'NumBits','2'",
    );
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, [0 1 2 3 0 1 2 3 0 1 2]')");
    // The default 16 bits does not wrap within 11 hits.
    source(&mut e, "simulink/Sources/Counter Free-Running", "");
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, (0:10)')");
}

#[test]
fn counter_free_running_rejects_zero_bits() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Counter Free-Running",
        "'NumBits','0'",
    );
    assert_contains(
        &sim_error(&mut e),
        "'NumBits' must be a whole number from 1 to 52",
    );
}

// ---- Counter Limited ----

// Counter Limited page: counts 0 .. uplimit one per hit, then wraps; a
// sample time of two steps holds each count for two steps.
#[test]
fn counter_limited_counts_to_the_limit_and_wraps() {
    let mut e = Engine::default();
    source(
        &mut e,
        "simulink/Sources/Counter Limited",
        "'uplimit','3','tsamp','0.2'",
    );
    sim(&mut e, "0.1", "1.9");
    holds(
        &mut e,
        "isequal(y, [0 0 1 1 2 2 3 3 0 0 1 1 2 2 3 3 0 0 1 1]')",
    );
}

#[test]
fn counter_limited_rejects_a_negative_limit() {
    let mut e = Engine::default();
    source(&mut e, "simulink/Sources/Counter Limited", "'uplimit','-1'");
    assert_contains(
        &sim_error(&mut e),
        "'uplimit' must be a nonnegative whole number",
    );
}

// ---- Ground ----

// Ground page: the output is zero.
#[test]
fn ground_outputs_zero() {
    let mut e = Engine::default();
    source(&mut e, "simulink/Sources/Ground", "");
    sim(&mut e, "0.1", "1");
    holds(&mut e, "numel(y) == 11 & y == 0");
}

// A scalar zero expands against a vector at a Sum: [1 2 3] + 0.
#[test]
fn ground_expands_into_a_vector_sum() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Ground','m/G');
         add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
         add_block('simulink/Math Operations/Sum','m/Sum');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','G/1','Sum/1'); add_line('m','C/1','Sum/2'); add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array');",
    );
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, repmat([1 2 3], 11, 1))");
}

// ---- Terminator ----

// Terminator page: it ends a signal and changes nothing else; the clock
// still reaches Out1 exactly.
#[test]
fn terminator_ends_an_unused_signal() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Sine Wave','m/Sine');
         add_block('simulink/Sinks/Terminator','m/T');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sine/1','T/1'); add_line('m','Clock/1','Out1/1');
         set_param('m','SaveFormat','Array');",
    );
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, t)");
}

// A vector input of width 3 is accepted.
#[test]
fn terminator_accepts_a_vector_input() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
         add_block('simulink/Sinks/Terminator','m/T');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','T/1'); add_line('m','Clock/1','Out1/1');
         set_param('m','SaveFormat','Array');",
    );
    sim(&mut e, "0.1", "1");
    holds(&mut e, "numel(t) == 11 && isequal(y, t)");
}

// ---- Display ----

// Display page: shows its input; without a window here it only takes the
// value, so the run and the parallel Out1 are unchanged.
#[test]
fn display_runs_beside_an_outport() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Ramp','m/R','slope','2');
         add_block('simulink/Sinks/Display','m/D','Decimation','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','R/1','D/1'); add_line('m','R/1','Out1/1');
         set_param('m','SaveFormat','Array');",
    );
    sim(&mut e, "0.1", "1");
    holds(&mut e, "abs(y - 2*t) <= 1e-12");
}

#[test]
fn display_rejects_a_bad_format_and_decimation() {
    let mut e = Engine::default();
    let build = |e: &mut Engine, args: &str| {
        run(
            e,
            &format!(
                "bdclose('all'); new_system('m');
                 add_block('simulink/Sources/Constant','m/C');
                 add_block('simulink/Sinks/Display','m/D',{args});
                 add_line('m','C/1','D/1');"
            ),
        );
    };
    build(&mut e, "'Format','fancy'");
    assert_contains(
        &sim_error(&mut e),
        "invalid setting 'fancy' for parameter 'Format'",
    );
    build(&mut e, "'Decimation','0'");
    assert_contains(
        &sim_error(&mut e),
        "'Decimation' must be a positive whole number",
    );
}

// ---- Floating Scope ----

// Floating Scope page: a Scope with Floating 'on'; no window here, the run
// goes on beside it.
#[test]
fn floating_scope_is_a_floating_scope_block() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sinks/Floating Scope','m/FS');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Out1/1');
         set_param('m','SaveFormat','Array');
         bt = get_param('m/FS','BlockType'); fl = get_param('m/FS','Floating');",
    );
    holds(&mut e, "strcmp(bt, 'Scope') && strcmp(fl, 'on')");
    sim(&mut e, "0.1", "1");
    holds(&mut e, "isequal(y, t)");
}

#[test]
fn floating_scope_rejects_a_bad_sample_time() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sinks/Floating Scope','m/FS','SampleTime','[1 2]');",
    );
    assert_contains(&sim_error(&mut e), "invalid sample time [1, 2]");
}
