//! Threaded `parfor`: bodies with sliced inputs/outputs, broadcasts, temporaries
//! and reductions run on worker clones with the normal statement executor and
//! give the `for` loop's bits. A reduction records only the other operand; the
//! client replays the assignment in `k` order.
use matrust::{
    Array, Engine,
    engine::{
        Limits, ParforCutoffOverride, ParforPath, parfor_last_path,
        parfor_max_retained_record_bytes, parfor_test_cutoff_override, parfor_test_panic_at,
        parfor_test_started_mask, reset_parfor_test_stats,
    },
};

/// Temporary `w` computed per iteration; threaded path is selected via
/// `parfor_test_cutoff_override` rather than wall-clock timing.
const HEAVY: &str = "w = norm(ones(8) + k);";

fn run_in_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
        .install(f)
}

fn bits(e: &Engine, name: &str) -> Vec<u64> {
    let array = e.array(name).unwrap_or_else(|| panic!("{name} undefined"));
    let shape = array.dims().into_owned();
    let mut out: Vec<u64> = shape.iter().map(|&d| d as u64).collect();
    out.extend(
        e.variables
            .get(name)
            .unwrap_or_else(|| panic!("{name} is not a double array"))
            .data()
            .iter()
            .map(|v| v.to_bits()),
    );
    out
}

fn message(err: &str) -> String {
    err.split_once(": ")
        .map_or(err.to_string(), |(_, m)| m.to_string())
}

/// Class, size and element bits. Doubles compare with `to_bits` (num2hex);
/// logicals compare the stored bytes.
fn equal_values(par: &Engine, fer: &Engine, name: &str) {
    let left = par.array(name).unwrap_or_else(|| panic!("parfor {name}"));
    let right = fer.array(name).unwrap_or_else(|| panic!("for {name}"));
    assert_eq!(left.class(), right.class(), "{name} class");
    assert_eq!(left.dims().as_ref(), right.dims().as_ref(), "{name} size");
    match (&left, &right) {
        (Array::Numeric(a), Array::Numeric(b)) => {
            let ab: Vec<u64> = a.data().iter().map(|v| v.to_bits()).collect();
            let bb: Vec<u64> = b.data().iter().map(|v| v.to_bits()).collect();
            assert_eq!(ab, bb, "{name}");
        }
        (Array::Logical(a), Array::Logical(b)) => assert_eq!(a.data(), b.data(), "{name}"),
        _ => panic!("{name} class {} has no bitwise compare", left.class()),
    }
}

/// Same body as `for`, on the threaded path, bitwise.
fn threaded_matches_for(setup: &str, range: &str, body: &str, names: &[&str]) {
    let mut e_for = Engine::default();
    e_for
        .execute(&format!("{setup} for k = {range}, {body} end"))
        .unwrap();
    let e_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(&format!("{setup} parfor k = {range}, {body} end"))
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded), "{body}");
        e
    });
    for name in names {
        equal_values(&e_par, &e_for, name);
    }
}

/// Runs `setup; for ...` and `setup; parfor ...` (same body, then `after`),
/// asserts the parfor path is Threaded and the named doubles are bitwise equal.
fn same_as_for(setup: &str, range: &str, body: &str, after: &str, compare: &[&str]) {
    let mut e_for = Engine::default();
    e_for
        .execute(&format!("{setup} for k = {range}, {body} end; {after}"))
        .unwrap();
    let e_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(&format!("{setup} parfor k = {range}, {body} end; {after}"))
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded), "{body}");
        e
    });
    for name in compare {
        assert_eq!(bits(&e_par, name), bits(&e_for, name), "{name} in {body}");
    }
}

#[test]
fn sliced_row_output_matches_for() {
    same_as_for(
        "A = zeros(64, 4);",
        "1:64",
        &format!("{HEAVY} A(k,:) = k*(1:4);"),
        "",
        &["A"],
    );
}

#[test]
fn sliced_cell_output_matches_for() {
    same_as_for(
        "C = cell(1, 64);",
        "1:64",
        &format!("{HEAVY} C{{k}} = k^2;"),
        "c = [C{:}]; n = size(C);",
        &["c", "n"],
    );
}

#[test]
fn sliced_input_column_matches_for() {
    same_as_for(
        "B = reshape(1:256, 4, 64); A = zeros(4, 64);",
        "1:64",
        &format!("{HEAVY} A(:,k) = B(:,k)*2;"),
        "",
        &["A"],
    );
}

#[test]
fn temporary_with_if_else_and_nested_for_matches_for() {
    same_as_for(
        "r = zeros(1, 64);",
        "1:64",
        &format!(
            "{HEAVY} if mod(k, 2) == 0, t = w; elseif k == 3, t = 1; else, t = -w; end; \
             for j = 1:3, t = t + j*k; end; r(k) = t;"
        ),
        "",
        &["r"],
    );
}

#[test]
fn temporary_struct_matches_for() {
    same_as_for(
        "r = zeros(1, 64);",
        "1:64",
        &format!("{HEAVY} s = struct(); s.v = k + w; r(k) = s.v;"),
        "",
        &["r"],
    );
}

#[test]
fn eig_rand_temporary_body_stays_threaded_and_repeatable() {
    let body = "e = eig(rand(400)); r(k) = max(abs(e));";
    let e4 = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(&format!(
            "rng(7); r = zeros(1, 64); parfor k = 1:64, {body} end"
        ))
        .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        e
    });
    // Iteration k's stream depends only on (client state, k): one thread over a
    // prefix of the range gives the same bits.
    let e1 = run_in_pool(1, || {
        let mut e = Engine::default();
        e.execute(&format!(
            "rng(7); r = zeros(1, 4); parfor k = 1:4, {body} end"
        ))
        .unwrap();
        e
    });
    let r4 = e4.variables["r"].data();
    assert!(r4.iter().all(|v| v.is_finite() && *v > 0.));
    let prefix: Vec<u64> = r4[..4].iter().map(|v| v.to_bits()).collect();
    let r1: Vec<u64> = e1.variables["r"]
        .data()
        .iter()
        .map(|v| v.to_bits())
        .collect();
    assert_eq!(prefix, r1);
    assert!(!e4.contains_array("e"));
}

#[test]
fn temporaries_keep_pre_loop_value_or_stay_undefined() {
    let code = format!(
        "t = 5; r = zeros(1, 64); parfor k = 1:64, {HEAVY} t = k + w; u = t * 2; r(k) = u; end; \
         had_u = exist('u', 'var'); had_w = exist('w', 'var');"
    );
    let e = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(&code).unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        e
    });
    assert_eq!(e.variables["t"].data(), &[5.]);
    assert_eq!(e.variables["had_u"].data(), &[0.]);
    assert_eq!(e.variables["had_w"].data(), &[0.]);
    let mut e_for = Engine::default();
    e_for
        .execute(&format!(
            "r = zeros(1, 64); for k = 1:64, {HEAVY} t = k + w; u = t * 2; r(k) = u; end"
        ))
        .unwrap();
    assert_eq!(bits(&e, "r"), bits(&e_for, "r"));
}

#[test]
fn error_at_k37_writes_lower_rows_and_matches_for_text() {
    let body = format!("{HEAVY} t = ones(1, 2 + (k == 37)); r(k) = t * ones(2, 1) + w;");
    let mut e_for = Engine::default();
    let err_for = e_for
        .execute(&format!("r = zeros(1, 64); for k = 1:64, {body} end"))
        .unwrap_err();
    let (e_par, err_par) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let err = e
            .execute(&format!("r = zeros(1, 64); parfor k = 1:64, {body} end"))
            .unwrap_err();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        (e, err)
    });
    assert_eq!(message(&err_par), message(&err_for));
    let r = e_par.variables["r"].data();
    assert!(r[..36].iter().all(|&v| v != 0.));
    assert!(r[36..].iter().all(|&v| v == 0.));
    assert_eq!(bits(&e_par, "r"), bits(&e_for, "r"));
    assert!(!e_par.contains_array("t"));
}

/// `1/k^3` added in `k` order. The heavy temporary only clears the serial cutoff;
/// it does not touch `s`.
#[test]
fn reduction_sum_of_reciprocal_cubes_matches_for_bitwise() {
    threaded_matches_for(
        "s = 0;",
        "1:200",
        &format!("{HEAVY} s = s + 1/k^3;"),
        &["s"],
    );
}

/// Every operator the classifier accepts, including both horizontal-concat sides.
#[test]
fn reduction_ops_match_for_bitwise() {
    let cases = [
        ("p = 1;", "p = p * (1 + 1/k);", &["p"][..]),
        ("p = ones(1, 2);", "p = p .* [k, k + 1];", &["p"]),
        ("a = true;", "a = a & (k < 40);", &["a"]),
        ("b = false;", "b = b | (k == 3);", &["b"]),
        ("v = [];", "v = [v, k];", &["v"]),
        ("v = [];", "v = [k, v];", &["v"]),
        ("v = [];", "v = [v; k];", &["v"]),
        ("v = [];", "v = [k; v];", &["v"]),
        ("mn = inf;", "mn = min(mn, k^2 - 5*k);", &["mn"]),
        ("mx = -inf;", "mx = max(mx, k * 3);", &["mx"]),
        ("mx = -inf;", "mx = max(k * 3, mx);", &["mx"]),
        ("u = [];", "u = union(u, [k, k + 1]);", &["u"]),
        // not `w`: HEAVY assigns the temporary `w`
        ("iv = 1:80;", "iv = intersect(iv, k:80);", &["iv"]),
    ];
    for (setup, expr, names) in cases {
        threaded_matches_for(setup, "1:64", &format!("{HEAVY} {expr}"), names);
    }
}

#[test]
fn reduction_inside_if_and_second_statement_match_for() {
    threaded_matches_for(
        "s = 0;",
        "1:64",
        &format!("{HEAVY} if mod(k, 3) == 0, s = s + k; end; s = s + 1;"),
        &["s"],
    );
}

#[test]
fn reduction_with_slice_and_temporary_matches_for() {
    threaded_matches_for(
        "r = zeros(1, 64); s = 0; c = 2;",
        "1:64",
        &format!("{HEAVY} t = c * k + w; s = s + t; r(k) = t;"),
        &["s", "r"],
    );
    let e = run_in_pool(4, || {
        let mut e = Engine::default();
        e.execute(&format!(
            "r = zeros(1, 64); s = 0; c = 2; parfor k = 1:64, {HEAVY} t = c * k + w; s = s + t; r(k) = t; end"
        ))
        .unwrap();
        e
    });
    assert!(!e.contains_array("t"));
    assert!(!e.contains_array("w"));
    assert_eq!(e.variables["c"].data(), &[2.]);
}

/// `A(:,k)` is a sliced input. `e` is the outer product, not a scalar.
#[test]
fn matrix_reduction_matches_for_bitwise() {
    threaded_matches_for(
        "rng(1); A = rand(64); S = zeros(64);",
        "1:64",
        &format!("{HEAVY} S = S + A(:,k) * A(:,k)';"),
        &["S"],
    );
}

/// The operand errors at k = 5, after earlier reductions have been applied.
/// One `eig` on iteration 0 is past the 1 ms pilot cutoff, so the pilot stops
/// there and k = 5 runs on the threaded path. `inv` is on the pure allowlist;
/// an unknown function name is not, and that body stays serial.
#[test]
fn reduction_error_in_operand_at_k5_matches_for() {
    let body = "if k == 1, w = max(abs(eig(reshape(1:32400, 180, 180)))); end; s = s + k; if k == 5, s = s + inv([1 2]); end;";
    let mut e_for = Engine::default();
    let err_for = e_for
        .execute(&format!("s = 0; for k = 1:64, {body} end"))
        .unwrap_err();
    let (err_par, e_par) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let err = e
            .execute(&format!("s = 0; parfor k = 1:64, {body} end"))
            .unwrap_err();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        (err, e)
    });
    assert_eq!(message(&err_par), message(&err_for));
    equal_values(&e_par, &e_for, "s");
    // k = 1..5 each add k before the error: 1+2+3+4+5.
    assert_eq!(e_par.variables["s"].data(), &[15.]);
}

#[test]
fn temporary_from_earlier_iteration_is_undefined_on_both_paths() {
    // Threaded: t is set only while k <= 40, so k = 41 reads a cleared temporary.
    let body = format!("{HEAVY} if k <= 40, t = k; end; r(k) = t + 0*w;");
    let (threaded, r_threaded) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let err = e
            .execute(&format!("r = zeros(1, 64); parfor k = 1:64, {body} end"))
            .unwrap_err();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        (err, e.variables["r"].data().to_vec())
    });
    // Serial parfor: `while` is not a threaded statement, so this body stays off
    // the threaded path and still clears temporaries each iteration.
    let (serial, r_serial) = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let err = e
            .execute(&format!(
                "r = zeros(1, 64); parfor k = 1:64, while false, end; {body} end"
            ))
            .unwrap_err();
        assert_eq!(parfor_last_path(), Some(ParforPath::Ineligible));
        (err, e.variables["r"].data().to_vec())
    });
    assert_eq!(message(&threaded), message(&serial));
    assert!(message(&threaded).contains("'t'"), "{threaded}");
    assert!(
        message(&threaded).to_lowercase().contains("undefined"),
        "{threaded}"
    );
    assert_eq!(r_threaded, r_serial);
    assert!(r_threaded[..40].iter().all(|&v| v != 0.));
    assert!(r_threaded[40..].iter().all(|&v| v == 0.));

    // The review example (p1b F2): MATLAB errors at k = 2.
    let mut e = Engine::default();
    let err = e
        .execute("r=zeros(1,2); parfor k=1:2, if k==1, t=k; end, r(k)=t; end")
        .unwrap_err();
    assert_eq!(message(&err), message(&threaded));
    assert!(!e.contains_array("t"));

    // Plain `for` keeps today's result: t persists across iterations.
    let mut e_for = Engine::default();
    e_for
        .execute(&format!("r = zeros(1, 64); for k = 1:64, {body} end"))
        .unwrap();
    assert!(e_for.variables["r"].data()[40..].iter().all(|&v| v == 40.));
    let mut e_small = Engine::default();
    e_small
        .execute("r=zeros(1,2); for k=1:2, if k==1, t=k; end, r(k)=t; end")
        .unwrap();
    assert_eq!(e_small.variables["r"].data(), &[1., 1.]);
}

#[test]
fn heavy_vector_slice_retains_only_recorded_scalars() {
    let body = format!("{HEAVY} r(k) = w;");
    let mut e_for = Engine::default();
    e_for
        .execute(&format!("r = zeros(1, 1000000); for k = 1:64, {body} end"))
        .unwrap();
    let e_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(&format!(
            "r = zeros(1, 1000000); parfor k = 1:64, {body} end"
        ))
        .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        let bytes = parfor_max_retained_record_bytes();
        assert!(bytes <= 65_536, "retained record bytes {bytes}");
        e
    });
    assert_eq!(bits(&e_par, "r"), bits(&e_for, "r"));
}

#[test]
fn heavy_column_slice_retains_only_recorded_columns() {
    let body = format!("{HEAVY} A(:,k) = k * (1:500)';");
    let mut e_for = Engine::default();
    e_for
        .execute(&format!("A = zeros(500, 2000); for k = 1:64, {body} end"))
        .unwrap();
    let e_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(&format!(
            "A = zeros(500, 2000); parfor k = 1:64, {body} end"
        ))
        .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        let bytes = parfor_max_retained_record_bytes();
        assert!(bytes <= 524_288, "retained record bytes {bytes}");
        e
    });
    assert_eq!(bits(&e_par, "A"), bits(&e_for, "A"));
}

#[test]
fn cheap_large_vector_slice_finishes_under_2s() {
    let mut e_for = Engine::default();
    e_for
        .execute("r = zeros(1, 1000000); for k = 1:2000, r(k) = k * 2; end")
        .unwrap();
    let (e_par, elapsed) = run_in_pool(4, || {
        let mut e = Engine::default();
        e.execute("r = zeros(1, 1000000);").unwrap();
        let started = std::time::Instant::now();
        e.execute("parfor k = 1:2000, r(k) = k * 2; end").unwrap();
        (e, started.elapsed())
    });
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "parfor took {elapsed:?}"
    );
    assert_eq!(bits(&e_par, "r"), bits(&e_for, "r"));
}

/// `parfor k=1:1e6, t=k*2; u=t+1; end` matches `for` on the slot path.
/// Temporaries born in the loop are undefined afterwards; one defined before
/// keeps its pre-loop value. `r(k)=u` is the visible `for` result.
#[test]
fn cheap_temporary_body_uses_slot_path_and_matches_for() {
    let mut e_for = Engine::with_limits(Limits::local());
    e_for.execute("for k=1:1e6, t=k*2; u=t+1; end").unwrap();
    let e_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Serial);
        reset_parfor_test_stats();
        let mut e = Engine::with_limits(Limits::local());
        e.execute("t=4; parfor k=1:1e6, t=k*2; u=t+1; end").unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::SerialSlot));
        e
    });
    assert_eq!(e_par.variables["k"].data(), e_for.variables["k"].data());
    assert_eq!(e_par.variables["t"].data(), &[4.]);
    assert!(!e_par.contains_array("u"));

    let mut e_for = Engine::with_limits(Limits::local());
    e_for
        .execute("r=zeros(1, 1e6); for k=1:1e6, t=k*2; u=t+1; r(k)=u; end")
        .unwrap();
    let e_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Serial);
        reset_parfor_test_stats();
        let mut e = Engine::with_limits(Limits::local());
        e.execute("t=4; r=zeros(1, 1e6); parfor k=1:1e6, t=k*2; u=t+1; r(k)=u; end")
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::SerialSlot));
        e
    });
    assert_eq!(bits(&e_par, "r"), bits(&e_for, "r"));
    assert_eq!(e_par.variables["r"].data()[0], 3.);
    assert_eq!(e_par.variables["r"].data()[999_999], 2_000_001.);
    assert_eq!(e_par.variables["t"].data(), &[4.]);
    assert!(!e_par.contains_array("u"));
}

#[test]
fn sliced_output_read_in_the_body_is_ineligible() {
    let body = "A(k,:) = A(k,:) + k;";
    let mut e_for = Engine::default();
    e_for
        .execute(&format!("A = zeros(32, 4); for k = 1:32, {body} end"))
        .unwrap();
    let e_par = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(&format!("A = zeros(32, 4); parfor k = 1:32, {body} end"))
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Ineligible));
        e
    });
    assert_eq!(bits(&e_par, "A"), bits(&e_for, "A"));
}

/// 64 reductions of `eig` on a broadcast 400-by-400 matrix, 4 workers versus `for`.
// opt-in benchmark: cargo test -- --ignored
#[test]
#[ignore = "opt-in benchmark: cargo test -- --ignored"]
fn reduction_eig_speed_vs_for() {
    let setup = "rng(1); A = rand(400); s = 0;";
    let body = "s = s + max(abs(eig(A + k * eye(400))));";
    let mut e_for = Engine::default();
    e_for.execute(setup).unwrap();
    let for_started = std::time::Instant::now();
    e_for.execute(&format!("for k = 1:64, {body} end")).unwrap();
    let for_time = for_started.elapsed();
    let (e_par, par_time) = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute(setup).unwrap();
        let started = std::time::Instant::now();
        e.execute(&format!("parfor k = 1:64, {body} end")).unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        (e, started.elapsed())
    });
    let speedup = for_time.as_secs_f64() / par_time.as_secs_f64();
    let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    eprintln!(
        "reduction eig for={for_time:?} parfor={par_time:?} speedup={speedup:.2} loadavg={load}"
    );
    equal_values(&e_par, &e_for, "s");
    assert!(
        speedup >= 2.0,
        "speedup {speedup:.2} (for={for_time:?}, parfor={par_time:?}, loadavg={load})"
    );
}
#[test]
fn random_body_matches_across_threads_m0_and_repeats_with_rng() {
    let body = "x = norm(ones(60)+k); r(k) = rand + x*0;";
    let run = |threads: usize, m_limit: Option<usize>| {
        run_in_pool(threads, || {
            let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
            reset_parfor_test_stats();
            let mut e = Engine::default();
            let loop_hdr = match m_limit {
                Some(m) => format!("parfor (k=1:64, {m})"),
                None => "parfor k=1:64".to_string(),
            };
            e.execute(&format!(
                "rng(7); r = zeros(1,64); {loop_hdr}, {body} end; nxt = rand;"
            ))
            .unwrap();
            let path = parfor_last_path();
            let mut e2 = Engine::default();
            e2.execute(&format!(
                "rng(7); r = zeros(1,64); {loop_hdr}, {body} end; nxt = rand;"
            ))
            .unwrap();
            equal_values(&e, &e2, "r");
            equal_values(&e, &e2, "nxt");
            (e, path)
        })
    };

    let (e4, p4) = run(4, None);
    assert_eq!(p4, Some(ParforPath::Threaded));
    let (e2, p2) = run(2, None);
    assert_eq!(p2, Some(ParforPath::Threaded));
    let (e1, p1) = run(1, None);
    assert_eq!(p1, Some(ParforPath::SingleThreadSeeded));
    let (em0, _) = run(4, Some(0));

    for other in [&e2, &e1, &em0] {
        equal_values(&e4, other, "r");
        equal_values(&e4, other, "nxt");
    }
}

#[test]
fn random_body_matches_across_serial_paths() {
    let (e_threaded, _) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute("rng(7); r = zeros(1,64); parfor k=1:64, x = norm(ones(60)+k); r(k) = rand + x*0; end; nxt = rand;")
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        (e, parfor_last_path())
    });

    // M = 0
    let e_m0 = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute("rng(7); r = zeros(1,64); parfor (k=1:64, 0), x = norm(ones(60)+k); r(k) = rand + x*0; end; nxt = rand;")
            .unwrap();
        e
    });
    equal_values(&e_threaded, &e_m0, "r");
    equal_values(&e_threaded, &e_m0, "nxt");

    // Cheap body hitting SerialCutoff
    let e_cutoff = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Serial);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute("rng(7); r = zeros(1,64); parfor k=1:64, r(k) = rand; end; nxt = rand;")
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::SerialCutoff));
        e
    });
    equal_values(&e_threaded, &e_cutoff, "r");
    equal_values(&e_threaded, &e_cutoff, "nxt");

    // Ineligible body (reads sliced output r(k))
    let e_inelig = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute("rng(7); r = zeros(1,64); parfor k=1:64, x = norm(ones(60)+k); r(k) = rand + x*0 + r(k)*0; end; nxt = rand;")
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Ineligible));
        e
    });
    equal_values(&e_threaded, &e_inelig, "r");
    equal_values(&e_threaded, &e_inelig, "nxt");

    // M = 0 with a temporary (must NOT use SerialSlot; must clear & reseed per iteration)
    let e_temps = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.execute("rng(7); r = zeros(1,64); parfor (k=1:64, 0), t = 1; x = norm(ones(60)+k); r(k) = rand + x*0*t; end; nxt = rand;")
            .unwrap();
        assert_ne!(parfor_last_path(), Some(ParforPath::SerialSlot));
        e
    });
    equal_values(&e_threaded, &e_temps, "r");
    equal_values(&e_threaded, &e_temps, "nxt");
}

#[test]
fn random_body_failure_at_j_matches_serial_and_client_rng() {
    let body = "x = norm(ones(60)+k); t = rand; if k == 40, error('stop'); end, r(k) = t + x*0;";
    let (e_par, err_par) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let err = e
            .execute(&format!(
                "rng(7); r = zeros(1,64); parfor k=1:64, {body} end"
            ))
            .unwrap_err();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        e.execute("nxt = rand;").unwrap();
        (e, err)
    });

    let (e_ser, err_ser) = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let err = e
            .execute(&format!(
                "rng(7); r = zeros(1,64); parfor (k=1:64, 0), {body} end"
            ))
            .unwrap_err();
        e.execute("nxt = rand;").unwrap();
        (e, err)
    });

    assert_eq!(message(&err_par), message(&err_ser));
    equal_values(&e_par, &e_ser, "r");
    equal_values(&e_par, &e_ser, "nxt");
    let r_data = e_par.variables["r"].data();
    assert!(r_data[..39].iter().all(|&v| v > 0.0));
    assert!(r_data[39..].iter().all(|&v| v == 0.0));
}

#[test]
fn threaded_printing_and_diary_match_for_in_k_order() {
    let dir_for = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let dir_par = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();

    let mut e_for = Engine::default();
    e_for.set_file_directory(dir_for.path()).unwrap();
    e_for.execute("diary('out.txt');").unwrap();
    let out_for = e_for
        .execute("for k = 1:40, x = norm(ones(60)+k); y = k, fprintf('%d\\n', k); end")
        .unwrap()
        .output;
    e_for.execute("diary off;").unwrap();

    let out_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.set_file_directory(dir_par.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        let out = e
            .execute("parfor k = 1:40, x = norm(ones(60)+k); y = k, fprintf('%d\\n', k); end")
            .unwrap()
            .output;
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        e.execute("diary off;").unwrap();
        out
    });

    assert_eq!(out_par, out_for);
    let diary_for = std::fs::read_to_string(dir_for.path().join("out.txt")).unwrap();
    let diary_par = std::fs::read_to_string(dir_par.path().join("out.txt")).unwrap();
    assert_eq!(diary_par, diary_for);
}

#[test]
fn iter0_fallback_rolls_back_diary_to_match_serial() {
    let dir_for = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let dir_par = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();

    let mut e_for = Engine::default();
    e_for.set_file_directory(dir_for.path()).unwrap();
    e_for.execute("diary('d.txt'); r = zeros(1,4);").unwrap();
    let err_for = e_for
        .execute("for k = 1:4, fprintf('iter %d\\n', k); fprintf('part '); r(k) = ones(2); end")
        .unwrap_err();
    e_for.execute("disp('after'); diary off;").unwrap();

    let err_par = run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e = Engine::default();
        e.set_file_directory(dir_par.path()).unwrap();
        e.execute("diary('d.txt'); r = zeros(1,4);").unwrap();
        let err = e
            .execute(
                "parfor k = 1:4, fprintf('iter %d\\n', k); fprintf('part '); r(k) = ones(2); end",
            )
            .unwrap_err();
        e.execute("disp('after'); diary off;").unwrap();
        err
    });

    assert_eq!(message(&err_par), message(&err_for));
    let diary_for = std::fs::read_to_string(dir_for.path().join("d.txt")).unwrap();
    let diary_par = std::fs::read_to_string(dir_par.path().join("d.txt")).unwrap();
    assert_eq!(diary_par, diary_for);
    assert_eq!(diary_par, "iter 1\npart \nafter\n");
}

#[test]
fn replay_assignment_failure_matches_for_output_and_error() {
    let run = |kind: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_matrust"))
            .args([
                "--threads",
                "4",
                "--eval",
                &format!(
                    "r=zeros(1,3); {kind} k=1:3, r(k)=ones(1,k); fprintf('done %d\\n',k); end"
                ),
            ])
            .output()
            .unwrap()
    };
    let serial = run("for");
    let parallel = run("parfor");
    assert!(!parallel.status.success());
    assert_eq!(parallel.stdout, serial.stdout);
    assert_eq!(
        String::from_utf8_lossy(&parallel.stderr)
            .rsplit_once(": ")
            .unwrap()
            .1,
        String::from_utf8_lossy(&serial.stderr)
            .rsplit_once(": ")
            .unwrap()
            .1
    );
    assert_eq!(String::from_utf8_lossy(&parallel.stdout), "done 1\n");
}

#[test]
fn replay_failure_retries_after_prior_slice_and_reduction() {
    let run = |kind: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_matrust"))
            .args(["--threads", "4", "--eval", &format!("r=zeros(1,3); t=zeros(1,3); s=0; try, {kind} k=1:3, t(k)=k; s=s+k; r(k)=ones(1,k); fprintf('done %d\\n',k); end; catch, end; disp(s); disp(t);")])
            .output().unwrap()
    };
    let serial = run("for");
    let parallel = run("parfor");
    assert!(parallel.status.success());
    assert_eq!(parallel.stdout, serial.stdout);
    assert_eq!(parallel.stderr, serial.stderr);
}

#[test]
fn cli_iter0_fallback_streams_output_once() {
    let run = |kind: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_matrust"))
            .args(["--threads", "4", "--eval", &format!("r=zeros(1,4); {kind} k=1:4, fprintf('iter %d\\n',k); fprintf('part '); r(k)=ones(2); end")])
            .output().unwrap()
    };
    let serial = run("for");
    let parallel = run("parfor");
    assert!(!parallel.status.success());
    assert_eq!(parallel.stdout, serial.stdout);
    assert_eq!(
        String::from_utf8_lossy(&parallel.stderr)
            .rsplit_once(": ")
            .unwrap()
            .1,
        String::from_utf8_lossy(&serial.stderr)
            .rsplit_once(": ")
            .unwrap()
            .1
    );
    assert_eq!(
        String::from_utf8_lossy(&parallel.stdout)
            .matches("iter 1")
            .count(),
        1
    );
}

#[test]
fn serial_random_detection_walks_control_flow_and_anonymous_functions() {
    let mut serial = Engine::default();
    serial
        .execute("rng(7); for k=1:3, while false, end; end; after=rand;")
        .unwrap();
    let mut parallel = Engine::default();
    parallel
        .execute("rng(7); parfor k=1:3, while false, end; end; after=rand;")
        .unwrap();
    equal_values(&parallel, &serial, "after");

    let mut direct = Engine::default();
    direct
        .execute("rng(7); r=zeros(1,3); parfor (k=1:3,0), r(k)=rand; end; after=rand;")
        .unwrap();
    let mut anonymous = Engine::default();
    anonymous
        .execute("rng(7); r=zeros(1,3); parfor (k=1:3,0), f=@() rand; r(k)=f(); end; after=rand;")
        .unwrap();
    equal_values(&anonymous, &direct, "r");
    equal_values(&anonymous, &direct, "after");
}

#[test]
fn threaded_parfor_stops_on_cancel_with_for_message() {
    let mut e_for = Engine::with_limits(Limits::local());
    let cancel_for = e_for.cancellation();
    let handle_for = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cancel_for.store(true, std::sync::atomic::Ordering::Release);
    });
    let err_for = e_for
        .execute("r = zeros(1, 10000); for k = 1:10000, r(k) = norm(ones(120) + k); end")
        .unwrap_err();
    handle_for.join().unwrap();

    let started = std::time::Instant::now();
    let err_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::with_limits(Limits::local());
        let cancel_par = e.cancellation();
        let handle_par = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            cancel_par.store(true, std::sync::atomic::Ordering::Release);
        });
        let err = e
            .execute("r = zeros(1, 10000); parfor k = 1:10000, r(k) = norm(ones(120) + k); end")
            .unwrap_err();
        handle_par.join().unwrap();
        err
    });
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "cancel took {:?}",
        started.elapsed()
    );
    assert_eq!(message(&err_par), message(&err_for));
}

#[test]
fn threaded_parfor_hits_step_limit_with_for_message() {
    let limits = Limits {
        steps: Some(150),
        ..Limits::local()
    };
    let mut e_for = Engine::with_limits(limits);
    let err_for = e_for
        .execute("r = zeros(1, 100); for k = 1:100, w = norm(ones(60)+k); r(k) = k; end")
        .unwrap_err();

    let err_par = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::with_limits(limits);
        let err = e
            .execute("r = zeros(1, 100); parfor k = 1:100, w = norm(ones(60)+k); r(k) = k; end")
            .unwrap_err();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        err
    });
    assert_eq!(message(&err_par), message(&err_for));
}

#[test]
fn serial_slot_skipped_when_clearing_is_observable() {
    for body in [
        "if exist('t','var'), c = 1; end, t = k;",
        "if feval('exist','t','var'), c = 1; end, t = k;",
    ] {
        let e = run_in_pool(4, || {
            reset_parfor_test_stats();
            let mut e = Engine::default();
            e.execute(&format!("t = 99; parfor k = 1:3, {body} end"))
                .unwrap();
            assert_ne!(parfor_last_path(), Some(ParforPath::SerialSlot), "{body}");
            e
        });
        assert!(!e.contains_array("c"), "{body}");
        assert_eq!(e.variables["t"].data(), &[99.0], "{body}");
    }
}

#[test]
fn step_limit_inside_iteration_matches_for_workspace_output_and_location() {
    let dir_for = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let dir_par = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    // 4 pre-loop steps + 44 full iterations * 7 steps + 4 steps into k = 45 (chunk 1) = 316.
    // Worker 1 finishes k = 45 without hitting 316, so client replay hits mid-iteration.
    let limits = Limits {
        steps: Some(316),
        ..Limits::local()
    };
    let make_code = |kw: &str| {
        format!(
            "r = zeros(1, 64); r2 = zeros(1, 64); s = 0;\n\
             {kw} k = 1:64\n\
                 w = norm(ones(120) + k);\n\
                 r(k) = k;\n\
                 fprintf('before %d\\n', k);\n\
                 s = s + k;\n\
                 r2(k) = k;\n\
                 fprintf('after %d\\n', k);\n\
             end"
        )
    };

    let mut e_for = Engine::with_limits(limits);
    e_for.set_file_directory(dir_for.path()).unwrap();
    e_for.execute("diary('out.txt');").unwrap();
    let err_for = e_for.execute(&make_code("for")).unwrap_err();
    e_for.execute("diary off;").unwrap();

    let (e_par, err_par) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::with_limits(limits);
        e.set_file_directory(dir_par.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        let err = e.execute(&make_code("parfor")).unwrap_err();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        e.execute("diary off;").unwrap();
        (e, err)
    });

    assert_eq!(err_par, err_for);
    equal_values(&e_par, &e_for, "r");
    equal_values(&e_par, &e_for, "r2");
    equal_values(&e_par, &e_for, "s");
    // Verify it actually hit mid-iteration 45 (r(45) written, r2(45) not written).
    assert_eq!(e_par.variables["r"].data()[44], 45.0);
    assert_eq!(e_par.variables["r2"].data()[44], 0.0);
    let diary_for = std::fs::read_to_string(dir_for.path().join("out.txt")).unwrap();
    let diary_par = std::fs::read_to_string(dir_par.path().join("out.txt")).unwrap();
    assert_eq!(diary_par, diary_for);
}

#[test]
fn output_limit_inside_iteration_matches_for_workspace_output_and_location() {
    // Hit mid-iteration at k = 45 (chunk 1 of threaded window):
    // 44 iterations emit 88 entries / 642 bytes; 'before 45' is entry 89 (+9 = 651 bytes),
    // and 'mid 45' is entry 90 (+6 = 657 bytes).
    for limits in [
        Limits {
            output_entries: Some(89),
            ..Limits::local()
        },
        Limits {
            output_bytes: Some(654),
            ..Limits::local()
        },
    ] {
        let dir_for = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let dir_par = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let make_code = |kw: &str| {
            format!(
                "r = zeros(1, 64); r2 = zeros(1, 64); s = 0;\n\
                 {kw} k = 1:64\n\
                     w = norm(ones(120) + k);\n\
                     r(k) = k;\n\
                     fprintf('before %d\\n', k);\n\
                     fprintf('mid %d\\n', k);\n\
                     r2(k) = k;\n\
                     s = s + k;\n\
                 end"
            )
        };

        let mut e_for = Engine::with_limits(limits);
        e_for.set_file_directory(dir_for.path()).unwrap();
        e_for.execute("diary('out.txt');").unwrap();
        let err_for = e_for.execute(&make_code("for")).unwrap_err();
        e_for.execute("diary off;").unwrap();

        let (e_par, err_par) = run_in_pool(4, || {
            let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
            reset_parfor_test_stats();
            let mut e = Engine::with_limits(limits);
            e.set_file_directory(dir_par.path()).unwrap();
            e.execute("diary('out.txt');").unwrap();
            let err = e.execute(&make_code("parfor")).unwrap_err();
            assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
            e.execute("diary off;").unwrap();
            (e, err)
        });

        assert_eq!(err_par, err_for, "limits={limits:?}");
        equal_values(&e_par, &e_for, "r");
        equal_values(&e_par, &e_for, "r2");
        equal_values(&e_par, &e_for, "s");
        assert_eq!(e_par.variables["r"].data()[44], 45.0, "limits={limits:?}");
        assert_eq!(e_par.variables["r2"].data()[44], 0.0, "limits={limits:?}");
        let diary_for = std::fs::read_to_string(dir_for.path().join("out.txt")).unwrap();
        let diary_par = std::fs::read_to_string(dir_par.path().join("out.txt")).unwrap();
        assert_eq!(diary_par, diary_for, "limits={limits:?}");
    }
}

#[test]
fn parfor_warnings_update_lastwarn_and_match_for() {
    let char_text = |e: &Engine, name: &str| match e.array(name).unwrap() {
        Array::Character(c) => String::from_utf16(c.units()).unwrap(),
        other => panic!("{name} is {}, expected char", other.class()),
    };

    // Single-iteration pilot-only case from review item 8.
    let mut e_for = Engine::default();
    let out_for = e_for
        .execute("lastwarn(''); for k = 1:1, x = inv(zeros(2)); end; [msg, id] = lastwarn;")
        .unwrap()
        .output;
    let mut e_par = Engine::default();
    let out_par = e_par
        .execute("lastwarn(''); parfor k = 1:1, x = inv(zeros(2)); end; [msg, id] = lastwarn;")
        .unwrap()
        .output;
    assert_eq!(out_par, out_for);
    assert_eq!(
        char_text(&e_par, "msg"),
        "Matrix is singular to working precision."
    );
    assert_eq!(char_text(&e_par, "id"), "MATLAB:singularMatrix");
    assert_eq!(char_text(&e_par, "msg"), char_text(&e_for, "msg"));
    assert_eq!(char_text(&e_par, "id"), char_text(&e_for, "id"));

    // Threaded case with non-warning trailing iterations and multiple warning types.
    let body = "w = norm(ones(120) + k); \
                if k == 10, x = inv(zeros(2)); \
                elseif k == 40, x = [1 0; 0 1e-18] \\ [1; 1]; end; \
                r(k) = w;";
    let mut e_for = Engine::default();
    let out_for = e_for
        .execute(&format!(
            "lastwarn('prev', 'test:prev'); r = zeros(1, 64); \
             for k = 1:64, {body} end; [msg, id] = lastwarn;"
        ))
        .unwrap()
        .output;
    let (e_par, out_par) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let out = e
            .execute(&format!(
                "lastwarn('prev', 'test:prev'); r = zeros(1, 64); \
                 parfor k = 1:64, {body} end; [msg, id] = lastwarn;"
            ))
            .unwrap()
            .output;
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
        (e, out)
    });
    assert_eq!(out_par, out_for);
    assert_eq!(char_text(&e_par, "msg"), char_text(&e_for, "msg"));
    assert_eq!(char_text(&e_par, "id"), "MATLAB:nearlySingularMatrix");
    assert_eq!(char_text(&e_par, "id"), char_text(&e_for, "id"));

    // Suppressed warnings: warning('off', id) and warning('off', 'all').
    for off_cmd in [
        "warning('off', 'MATLAB:singularMatrix');",
        "warning('off', 'all');",
    ] {
        let mut e_for = Engine::default();
        let out_for = e_for
            .execute(&format!(
                "{off_cmd} lastwarn(''); r = zeros(1, 64); \
                 for k = 1:64, w = norm(ones(120) + k); if k == 20, x = inv(zeros(2)); end; r(k) = w; end; \
                 [msg, id] = lastwarn; st = warning('query', 'MATLAB:singularMatrix'); state = st.state;"
            ))
            .unwrap()
            .output;
        let (e_par, out_par) = run_in_pool(4, || {
            let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
            reset_parfor_test_stats();
            let mut e = Engine::default();
            let out = e
                .execute(&format!(
                    "{off_cmd} lastwarn(''); r = zeros(1, 64); \
                     parfor k = 1:64, w = norm(ones(120) + k); if k == 20, x = inv(zeros(2)); end; r(k) = w; end; \
                     [msg, id] = lastwarn; st = warning('query', 'MATLAB:singularMatrix'); state = st.state;"
                ))
                .unwrap()
                .output;
            assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
            (e, out)
        });
        assert!(out_par.is_empty(), "{off_cmd}: {out_par:?}");
        assert_eq!(out_par, out_for, "{off_cmd}");
        assert_eq!(
            char_text(&e_par, "msg"),
            "Matrix is singular to working precision.",
            "{off_cmd}"
        );
        assert_eq!(
            char_text(&e_par, "id"),
            "MATLAB:singularMatrix",
            "{off_cmd}"
        );
        assert_eq!(char_text(&e_par, "state"), "off", "{off_cmd}");
        assert_eq!(
            char_text(&e_par, "state"),
            char_text(&e_for, "state"),
            "{off_cmd}"
        );
    }
}

/// A cell or struct field that holds a function handle, then a temporary call,
/// must stay on the serial path: file bytes and order match `for`.
#[test]
fn indirect_handle_io_matches_for_bytes_and_order() {
    let write = "fid=fopen('io.bin','w'); H={@fprintf}; n=zeros(1,4); LOOP k=1:4, f=H{1}; n(k)=f(fid,'%d',k); end; fclose(fid);";
    let (for_bytes, for_n) = io_script("for", write);
    let (par_bytes, par_n, path) = io_script_par(write);
    assert_eq!(par_bytes, for_bytes, "fprintf bytes");
    assert_eq!(par_n, for_n, "fprintf count");
    assert!(
        matches!(
            path,
            Some(ParforPath::Ineligible) | Some(ParforPath::SerialSlot)
        ),
        "indirect fprintf must be serial before the pilot, got {path:?}"
    );

    let read = "fid=fopen('io.bin','r'); H={@fread}; r=zeros(1,4); LOOP k=1:4, f=H{1}; r(k)=f(fid,1); end; fclose(fid);";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("io.bin"), b"1234").unwrap();
    let fer = io_in(dir.path(), "for", read);
    let (par, path) = io_in_par(dir.path(), read);
    equal_values(&par, &fer, "r");
    assert!(
        matches!(
            path,
            Some(ParforPath::Ineligible) | Some(ParforPath::SerialSlot)
        ),
        "indirect fread must be serial before the pilot, got {path:?}"
    );

    let field = "fid=fopen('io.bin','w'); H={@fprintf}; n=zeros(1,4); LOOP k=1:4, s=struct('fh',H{1}); n(k)=s.fh(fid,'%d',k); end; fclose(fid);";
    let (for_bytes, for_n) = io_script("for", field);
    let (par_bytes, par_n, path) = io_script_par(field);
    assert_eq!(par_bytes, for_bytes, "struct-field fprintf bytes");
    assert_eq!(par_n, for_n, "struct-field fprintf count");
    assert!(
        matches!(
            path,
            Some(ParforPath::Ineligible) | Some(ParforPath::SerialSlot)
        ),
        "struct-field handle call must be serial before the pilot, got {path:?}"
    );
}

fn io_script(kind: &str, script: &str) -> (Vec<u8>, Vec<u64>) {
    let dir = tempfile::tempdir().unwrap();
    let engine = io_in(dir.path(), kind, script);
    let bytes = std::fs::read(dir.path().join("io.bin")).unwrap();
    (bytes, bits(&engine, "n"))
}

fn io_script_par(script: &str) -> (Vec<u8>, Vec<u64>, Option<ParforPath>) {
    let dir = tempfile::tempdir().unwrap();
    let (engine, path) = io_in_par(dir.path(), script);
    let bytes = std::fs::read(dir.path().join("io.bin")).unwrap();
    (bytes, bits(&engine, "n"), path)
}

fn io_in(dir: &std::path::Path, kind: &str, script: &str) -> Engine {
    let mut engine = Engine::default();
    engine.set_file_directory(dir).unwrap();
    engine
        .execute(&script.replace("LOOP", kind))
        .unwrap_or_else(|err| panic!("{kind}: {err}"));
    engine
}

fn io_in_par(dir: &std::path::Path, script: &str) -> (Engine, Option<ParforPath>) {
    let dir = dir.to_path_buf();
    let script = script.to_string();
    run_in_pool(4, move || {
        reset_parfor_test_stats();
        let engine = io_in(&dir, "parfor", &script);
        (engine, parfor_last_path())
    })
}

/// `rand = 5` is a variable. The client generator must not advance.
#[test]
fn shadowed_rand_reads_the_variable_and_does_not_advance_rng() {
    let compare = |script: &str, names: &[&str]| {
        let mut fer = Engine::default();
        fer.execute(&script.replace("LOOP", "for")).unwrap();
        let mut par = Engine::default();
        par.execute(&script.replace("LOOP", "parfor")).unwrap();
        for name in names {
            equal_values(&par, &fer, name);
        }
    };
    compare(
        "rng(7); rand=5; r=zeros(1,2); LOOP k=1:2, r(k)=rand; end; clear rand; after=rand;",
        &["r", "after"],
    );
    compare(
        "rng(7); rand=[8 9]; r=zeros(1,2); LOOP k=1:2, r(k)=rand(k); end; clear rand; after=rand;",
        &["r", "after"],
    );
    compare(
        "rng(7); r=zeros(1,2); LOOP rand=1:2, r(rand)=rand; end; clear rand; after=rand;",
        &["r", "after"],
    );
    compare(
        "rng(7); rand=5; r=zeros(1,2); LOOP k=1:2, while false, end; r(k)=rand; end; clear rand; after=rand;",
        &["r", "after"],
    );
}

/// A worker panic is an engine error, and the next iteration of that chunk does not start.
#[test]
fn worker_panic_becomes_engine_error_and_stops() {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            parfor_test_panic_at(None);
        }
    }
    let (err, mask, path, r_data) = run_in_pool(4, || {
        let _guard = Guard;
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        parfor_test_panic_at(Some(1));
        let mut engine = Engine::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            engine.execute(
                "r=zeros(1,6); parfor k=1:6, w=max(abs(eig(reshape(1:32400,180,180)))); r(k)=k+0*w; end",
            )
        }));
        let err = match result {
            Err(_) => panic!("worker panic unwound into the caller"),
            Ok(Err(err)) => err,
            Ok(Ok(_)) => panic!("expected an engine error"),
        };
        (
            err,
            parfor_test_started_mask(),
            parfor_last_path(),
            engine.variables["r"].data().to_vec(),
        )
    });
    assert!(
        err.contains("parfor worker panicked"),
        "engine error was {err}"
    );
    assert!(
        err.contains("parfor worker panic"),
        "engine error missing panic payload: {err}"
    );
    assert_ne!(
        mask & (1 << 1),
        0,
        "panicking iteration never started: {mask:#x}"
    );
    assert_eq!(
        mask & (1 << 2),
        0,
        "same-chunk iteration 2 started after the panic: {mask:#x}"
    );
    assert!(
        matches!(
            path,
            Some(ParforPath::Threaded) | Some(ParforPath::SingleThreadSeeded)
        ),
        "panic must happen on a worker after the pilot, got {path:?}"
    );
    assert_eq!(r_data[0], 1.0, "pilot iteration 0 must replay: {r_data:?}");
    assert!(
        r_data[1..].iter().all(|&v| v == 0.0),
        "panicked and later iterations must not replay: {r_data:?}"
    );

    // Panic at iteration 0 (the pilot, on the calling thread) is also an engine error
    // and never reruns iteration 0 serially.
    let (pilot_err, pilot_mask, pilot_r) = run_in_pool(4, || {
        let _guard = Guard;
        reset_parfor_test_stats();
        parfor_test_panic_at(Some(0));
        let mut engine = Engine::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            engine.execute(
                "r=zeros(1,6); parfor k=1:6, w=max(abs(eig(reshape(1:32400,180,180)))); r(k)=k+0*w; end",
            )
        }));
        let err = match result {
            Err(_) => panic!("pilot panic unwound into the caller"),
            Ok(Err(err)) => err,
            Ok(Ok(_)) => panic!("expected an engine error"),
        };
        (
            err,
            parfor_test_started_mask(),
            engine.variables["r"].data().to_vec(),
        )
    });
    assert!(
        pilot_err.contains("parfor worker panicked"),
        "pilot error was {pilot_err}"
    );
    assert!(
        pilot_err.contains("parfor worker panic"),
        "pilot error missing panic payload: {pilot_err}"
    );
    assert_eq!(
        pilot_mask,
        1 << 0,
        "only pilot iteration 0 should start: {pilot_mask:#x}"
    );
    assert!(
        pilot_r.iter().all(|&v| v == 0.0),
        "panicked pilot must not write r: {pilot_r:?}"
    );
}

/// Checks the real timing cutoff (no override) with bodies far on either side
/// of the 50 us/iter threshold: a trivial assignment stays serial and a 200x200
/// eigendecomposition runs threaded.
#[test]
fn real_cutoff_selects_serial_for_trivial_body_and_threaded_for_heavy_body() {
    run_in_pool(4, || {
        reset_parfor_test_stats();
        let mut e_cheap = Engine::default();
        e_cheap
            .execute("r = zeros(1, 64); parfor k = 1:64, r(k) = k; end")
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::SerialCutoff));

        reset_parfor_test_stats();
        let mut e_heavy = Engine::default();
        e_heavy
            .execute(
                "r = zeros(1, 4); parfor k = 1:4, r(k) = max(abs(eig(reshape(1:40000, 200, 200) + k * eye(200)))); end",
            )
            .unwrap();
        assert_eq!(parfor_last_path(), Some(ParforPath::Threaded));
    });
}

/// `fer` and the same script with `parfor` in place of `for k`: the path the
/// parfor took and both engines, after comparing `names` bit by bit.
fn functions_match_for(folder: &std::path::Path, script: &str, names: &[&str]) -> ParforPath {
    let engine = || {
        let mut e = Engine::default();
        e.set_function_directory(folder).unwrap();
        e
    };
    let mut e_for = engine();
    e_for
        .execute(&script.replace("PAR", "for"))
        .unwrap_or_else(|err| panic!("{script}: {err}"));
    let (e_par, path) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = engine();
        e.execute(&script.replace("PAR", "parfor"))
            .unwrap_or_else(|err| panic!("{script}: {err}"));
        (e, parfor_last_path().unwrap())
    });
    for name in names {
        equal_values(&e_par, &e_for, name);
    }
    path
}

/// Functions of the user run on the threads: local ones, files, files with
/// local functions of their own, recursion, structs as arguments.
#[test]
fn user_functions_run_on_the_threads() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("energy.m"),
        "function [e, n] = energy(speed, load)\n\
         % a local variable named like the output of the loop\n\
         r = zeros(1, 3);\n\
         for j = 1:3\n    r(j) = scaled(speed, j);\nend\n\
         e = sum(r) + load; n = nargin;\nend\n\
         function y = scaled(x, j)\nif j == 2\n    y = x; return\nend\ny = j*x^2;\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("steps.m"),
        "function n = steps(x)\nn = 0;\nwhile x > 1\n    switch mod(x, 2)\n    case 0\n        x = x/2;\n\
         otherwise\n        x = 3*x + 1;\n    end\n    n = n + 1;\nend\nend\n",
    )
    .unwrap();
    for script in [
        "r = zeros(1, 40); q = r; PAR k = 1:40, [e, n] = energy(k/7, 2); r(k) = e; q(k) = n; end",
        "r = zeros(1, 40); q = 0; PAR k = 1:40, r(k) = steps(k); q = q + steps(k); end",
        "r = zeros(1, 9); q = 1; PAR k = 1:9, r(k) = fact(k); end\n\
         function y = fact(n), if n < 2, y = 1; else, y = n*fact(n - 1); end, end",
        "p.gain = 3; p.part = struct('off', {{1, [2 5]}}); r = zeros(1, 9); q = 1;\n\
         PAR k = 1:9, r(k) = line(p, k); end\n\
         function y = line(p, x), y = p.gain*x + p.part.off{2}(2); end",
    ] {
        let path = functions_match_for(dir.path(), script, &["r", "q"]);
        assert_eq!(path, ParforPath::Threaded, "{script}");
    }
}

/// A function that keeps or shares state, or can reach another workspace,
/// keeps the loop serial.
#[test]
fn functions_with_state_stay_serial() {
    let dir = tempfile::tempdir().unwrap();
    for body in [
        "persistent n; if isempty(n), n = 0; end; n = n + x; y = n;",
        "global total; total = x; y = total;",
        "eval('y = 2*x;');",
        "f = @(t) 2*t; y = f(x);",
        "try, y = 2*x; catch, y = 0; end",
        "y = 2*evalin('caller', 'k');",
        "y = 2*x; assignin('base', 'q', 1);",
        // Without a value `path` is a function, so it must have one first.
        "if x > 100, path = 1; end; y = x + isempty(path);",
    ] {
        let script = format!(
            "r = zeros(1, 9); PAR k = 1:9, r(k) = f(k); end\nfunction y = f(x), {body}\nend"
        );
        let path = functions_match_for(dir.path(), &script, &["r"]);
        assert_ne!(path, ParforPath::Threaded, "{body}");
    }
}

/// The error of a function names the function and place as in `for`, and the
/// iterations before it are stored.
#[test]
fn function_errors_equal_those_of_for() {
    let script = "r = zeros(1, 12); PAR k = 1:12, r(k) = f(k); end\n\
                  function y = f(x)\n  if x == 7, error('my:id', 'no %d', x); end\n  y = x;\nend";
    let mut e_for = Engine::default();
    let for_error = e_for.execute(&script.replace("PAR", "for")).unwrap_err();
    let (e_par, par_error, path) = run_in_pool(4, || {
        let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
        reset_parfor_test_stats();
        let mut e = Engine::default();
        let error = e.execute(&script.replace("PAR", "parfor")).unwrap_err();
        (e, error, parfor_last_path())
    });
    assert_eq!(path, Some(ParforPath::SerialFallbackNonScalar));
    assert_eq!(par_error, for_error.replace("for k", "parfor k"));
    equal_values(&e_par, &e_for, "r");
}

/// Random numbers drawn inside a function: the same for every number of
/// workers and on the serial path, and the next number after the loop too.
#[test]
fn random_functions_repeat_for_any_number_of_workers() {
    let run = |threads: usize, header: &str| {
        run_in_pool(threads, || {
            let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Threaded);
            reset_parfor_test_stats();
            let mut e = Engine::default();
            e.execute(&format!(
                "rng(7); r = zeros(1, 40); parfor {header}, r(k) = outer(k); end; nxt = rand;\n\
                 function y = outer(k), y = k + noise(); end\n\
                 function y = noise(), y = sum(rand(1, 3)); end"
            ))
            .unwrap();
            (e, parfor_last_path())
        })
    };
    let (e4, path) = run(4, "k = 1:40");
    assert_eq!(path, Some(ParforPath::Threaded));
    let (e1, _) = run(1, "k = 1:40");
    let (e0, path) = run(4, "(k = 1:40, 0)");
    assert_eq!(path, Some(ParforPath::Ineligible));
    for other in [&e1, &e0] {
        equal_values(&e4, other, "r");
        equal_values(&e4, other, "nxt");
    }
    let r = e4.variables["r"].data();
    assert!((0..40).all(|i| r[i] - (i + 1) as f64 != r[0] - 1.0 || i == 0));
}

/// The timing alone decides between threads and the serial loop here.
#[test]
fn inner_loops_give_the_same_values_on_either_path() {
    let mut e_for = Engine::with_limits(Limits::local());
    let body = "s = 0; for j = 1:300, s = s + sqrt(k*j); end, b(k) = s; end";
    e_for
        .execute(&format!("b = zeros(1, 500); for k = 1:500, {body}"))
        .unwrap();
    run_in_pool(4, || {
        let mut e = Engine::with_limits(Limits::local());
        e.execute(&format!("b = zeros(1, 500); parfor k = 1:500, {body}"))
            .unwrap();
        equal_values(&e, &e_for, "b");
    });
    let body = "for j = 1:40, b(k, j) = k*j; end, end";
    e_for
        .execute(&format!("b = zeros(300, 40); for k = 1:300, {body}"))
        .unwrap();
    run_in_pool(4, || {
        let mut e = Engine::with_limits(Limits::local());
        e.execute(&format!("b = zeros(300, 40); parfor k = 1:300, {body}"))
            .unwrap();
        equal_values(&e, &e_for, "b");
    });
}

/// Temporaries of an inner loop or branch keep the compiled serial path, so a
/// short loop is not slower than `for`.
#[test]
fn temporaries_of_inner_blocks_keep_the_compiled_serial_path() {
    let run = |keyword: &str, body: &str| {
        run_in_pool(4, || {
            let _cutoff = parfor_test_cutoff_override(ParforCutoffOverride::Serial);
            reset_parfor_test_stats();
            let mut e = Engine::with_limits(Limits::local());
            let result = e.execute(&format!(
                "r = zeros(1, 200); {keyword} k = 1:200, {body}\nend"
            ));
            (e, result.map(|_| parfor_last_path()))
        })
    };
    for body in [
        "s = 0; for j = 1:3, u = k*j; s = s + u; end, r(k) = s;",
        "if k > 50, t = 2*k; r(k) = t; else, t = k; r(k) = t + 1; end",
    ] {
        let (e_par, path) = run("parfor", body);
        assert_eq!(path.unwrap(), Some(ParforPath::SerialSlot), "{body}");
        equal_values(&e_par, &run("for", body).0, "r");
        assert!(!e_par.contains_array("t") && !e_par.contains_array("j"));
    }
    let empty = "for j = 1:0, end, r(k) = numel(j) + k;";
    equal_values(&run("parfor", empty).0, &run("for", empty).0, "r");
    // Set in one branch or one iteration only: a later read finds no value.
    for body in [
        "if k == 1, t = 1; end, r(k) = t;",
        "for j = 1:2, if k*j == 1, t = 1; end, r(k) = t; end",
    ] {
        let error = run("parfor", body).1.unwrap_err();
        assert!(error.contains("'t'"), "{body}: {error}");
    }
}
