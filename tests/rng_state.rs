use matrust::{
    Engine,
    engine::random::{mrg32k3a_step, philox4x32_10},
};

fn is_true(engine: &mut Engine, code: &str) -> bool {
    engine.execute(code).unwrap();
    engine.logical_variables["ans"].data() == [1]
}

#[test]
fn rng_state_save_restore_and_previous_settings() {
    let mut e = Engine::default();

    // Default state: s = rng
    e.execute("s = rng;").unwrap();
    assert!(is_true(&mut e, "strcmp(s.Type, 'twister')"));
    assert!(is_true(
        &mut e,
        "isa(s.Seed, 'uint32') && isscalar(s.Seed) && s.Seed == 0"
    ));
    assert!(is_true(
        &mut e,
        "isa(s.State, 'uint32') && isequal(size(s.State), [625 1])"
    ));

    // Round-trip rand, randn, randi, randperm from default
    assert!(is_true(
        &mut e,
        "s = rng; a = rand(1, 3); rng(s); b = rand(1, 3); isequal(a, b)"
    ));
    assert!(is_true(
        &mut e,
        "s = rng; a = randn(1, 4); rng(s); b = randn(1, 4); isequal(a, b)"
    ));
    assert!(is_true(
        &mut e,
        "s = rng; a = randi(100, 1, 5); rng(s); b = randi(100, 1, 5); isequal(a, b)"
    ));
    assert!(is_true(
        &mut e,
        "s = rng; a = randperm(12); rng(s); b = randperm(12); isequal(a, b)"
    ));

    // Across rng(42) and rng('default')
    assert!(is_true(
        &mut e,
        "rng(42); s = rng; a = rand(1, 3); rng('default'); b = rand(1, 3); rng(s); c = rand(1, 3); isequal(a, c) && ~isequal(a, b)"
    ));
    assert!(is_true(
        &mut e,
        "rng('default'); s = rng; a = randn(1, 3); rng(s); b = randn(1, 3); isequal(a, b)"
    ));
    assert!(is_true(
        &mut e,
        "rng(42); s = rng; a = randi([10 20], 2, 3); rng(s); b = randi([10 20], 2, 3); isequal(a, b)"
    ));

    // s = rng(...) returns PREVIOUS settings
    assert!(is_true(
        &mut e,
        "rng(17); s1 = rng; s2 = rng(99); s3 = rng; isequal(s1.Seed, uint32(17)) && isequal(s2, s1) && isequal(s3.Seed, uint32(99))"
    ));
    assert!(is_true(
        &mut e,
        "rng(123, 'philox'); s_prev = rng('default'); s_now = rng; strcmp(s_prev.Type, 'philox') && s_prev.Seed == 123 && strcmp(s_now.Type, 'twister') && s_now.Seed == 0"
    ));
    assert!(is_true(
        &mut e,
        "rng('shuffle'); s = rng; isa(s.Seed, 'uint32') && isscalar(s.Seed)"
    ));
}

#[test]
fn generators_round_trip_and_unknown_name_errors() {
    let mut e = Engine::default();

    for generator in ["twister", "philox", "combRecursive"] {
        let script = format!(
            "rng(7, '{generator}'); discard = rand(1, 5); s = rng; \
             a1 = rand(1, 4); a2 = randn(1, 4); a3 = randi(50, 1, 4); a4 = randperm(10); \
             rng('default'); rng(s); \
             b1 = rand(1, 4); b2 = randn(1, 4); b3 = randi(50, 1, 4); b4 = randperm(10); \
             strcmp(s.Type, '{generator}') && s.Seed == 7 && isequal(a1, b1) && isequal(a2, b2) && isequal(a3, b3) && isequal(a4, b4)"
        );
        assert!(
            is_true(&mut e, &script),
            "round-trip failed for {generator}"
        );

        // rng(gen) seeds with 0
        let gen_only =
            format!("rng('{generator}'); s = rng; strcmp(s.Type, '{generator}') && s.Seed == 0");
        assert!(is_true(&mut e, &gen_only), "rng('{generator}') failed");
    }

    for call in ["rng(0, 'futureGenerator');", "rng('futureGenerator');"] {
        let err = e.execute(call).unwrap_err();
        assert!(err.contains("unrecognized generator"), "{call}: {err}");
    }

    // 'mrg32k3a' (case-insensitive) produces the same stream as 'combRecursive'.
    assert!(is_true(
        &mut e,
        "rng(42, 'combRecursive'); a = rand(1, 5); \
         rng(42, 'mrg32k3a'); b = rand(1, 5); \
         rng(42, 'MRG32k3a'); c = rand(1, 5); \
         isequal(a, b) && isequal(a, c)"
    ));
}

#[test]
fn invalid_rng_structs_return_expected_error() {
    let mut e = Engine::default();
    for bad in [
        "rng(struct('Type', 'twister'))",
        "rng(struct('Type', 'twister', 'Seed', uint32(0), 'State', uint32(1:10)'))",
        "s = rng; s.State(625) = uint32(999); rng(s)",
        "s = rng; s.State = zeros(625, 1, 'uint32'); s.State(625) = uint32(624); rng(s)",
        "s = rng; s.Type = 'unknown'; rng(s)",
        "rng(struct('Type', 'combRecursive', 'Seed', uint32(0), 'State', zeros(6, 1, 'uint32')))",
    ] {
        let err = e.execute(bad).unwrap_err();
        assert!(
            err.contains("valid generator settings structure"),
            "{bad}: {err}"
        );
    }
}

#[test]
fn philox_and_mrg32k3a_kat_vectors() {
    // Random123 Philox4x32-10 KAT vectors
    assert_eq!(
        philox4x32_10([0, 0, 0, 0], [0, 0]),
        [0x6627_e8d5, 0xe169_c58d, 0xbc57_ac4c, 0x9b00_dbd8]
    );
    assert_eq!(
        philox4x32_10([0xffff_ffff; 4], [0xffff_ffff; 2]),
        [0x408f_276d, 0x41c8_3b0e, 0xa20b_c7c6, 0x6d54_51fd]
    );
    assert_eq!(
        philox4x32_10(
            [0x243f_6a88, 0x85a3_08d3, 0x1319_8a2e, 0x0370_7344],
            [0xa409_3822, 0x299f_31d0]
        ),
        [0xd16c_fe09, 0x94fd_cceb, 0x5001_e420, 0x2412_6ea1]
    );

    // L'Ecuyer MRG32k3a raw outputs from seed state [12345; 3], [12345; 3]
    let mut s1 = [12345, 12345, 12345];
    let mut s2 = [12345, 12345, 12345];
    let raw: Vec<u32> = (0..5).map(|_| mrg32k3a_step(&mut s1, &mut s2)).collect();
    assert_eq!(
        raw,
        [
            545_508_589,
            1_368_065_410,
            1_327_943_761,
            3_546_985_096,
            951_893_194
        ]
    );
}

#[test]
fn rng_full_uint32_seed_range() {
    let mut e = Engine::default();
    // NumPy RandomState(4000000000).random_sample(3).
    assert!(is_true(
        &mut e,
        "rng(4000000000,'twister'); a=rand(1,3); max(abs(a-[0.8765553184532914 0.6821796673494792 0.05381642659326213]))<1e-15"
    ));
    assert!(is_true(
        &mut e,
        "rng(4000000000,'mt19937ar'); b=rand(1,3); isequal(a,b)"
    ));
    assert!(is_true(
        &mut e,
        "rng(4294967295); s=rng; s.Seed==uint32(4294967295)"
    ));
    for seed in ["-1", "0.5", "4294967296"] {
        assert!(e.execute(&format!("rng({seed})")).is_err());
    }
}

#[test]
fn scalar_fast_stream_matches_pre_change_mixed_draws() {
    // Same script twice: the scalar forms (fast path) and the same draws
    // spelled with a trailing 'double' (general random_call path). Both run on
    // this platform, so randn's libm-dependent transform cancels out.
    let script = |fast: bool| {
        let d = if fast { "" } else { ", 'double'" };
        let one = if fast { "" } else { "1, 1" };
        let sep = if fast { "" } else { ", " };
        format!(
            "rng(42);
             out = zeros(1, 1000);
             idx = 0;
             for k = 1:50
                 v1 = rand({one}{d});
                 v2 = rand(1{d});
                 v3 = rand(1, 1{d});
                 v4 = randn({one}{d});
                 v5 = randn(1{d});
                 v6 = randn(1, 1{d});
                 v7 = randi(100{sep}{one}{d});
                 v8 = randi([-5 15]{sep}{one}{d});
                 v9 = randi(50, 1, 1{d});
                 m1 = rand(2, 2);
                 m2 = randn(1, 4);
                 m3 = randi(20, 3, 1);
                 chunk = [v1 v2 v3 v4 v5 v6 v7 v8 v9 reshape(m1, 1, 4) m2 reshape(m3, 1, 3)];
                 out(idx+1:idx+20) = chunk;
                 idx = idx + 20;
             end"
        )
    };
    let mut fast = Engine::default();
    fast.execute(&script(true)).unwrap();
    let mut general = Engine::default();
    general.execute(&script(false)).unwrap();
    let a = fast.variables["out"].data();
    let b = general.variables["out"].data();
    assert_eq!(a.len(), 1000);
    assert_eq!(b.len(), 1000);
    for i in 0..1000 {
        assert_eq!(
            a[i].to_bits(),
            b[i].to_bits(),
            "mismatch at index {i}: fast {:.17}, general {:.17}",
            a[i],
            b[i]
        );
    }
    // Uniform draws are exact integer arithmetic: Linux-captured values hold
    // on every platform (pre-change capture from /build/crew/r7-p1-matrust).
    let expected_uniform = [
        0.374_540_118_847_362_5_f64,
        0.950_714_306_409_916_2_f64,
        0.731_993_941_811_405_1_f64,
    ];
    for (i, &want) in expected_uniform.iter().enumerate() {
        assert_eq!(a[i].to_bits(), want.to_bits(), "uniform index {i}");
    }
}

#[test]
fn scalar_fast_respects_script_folder_and_variable_shadowing() {
    // Variable named `rand` still reads its value.
    let mut e = Engine::default();
    e.execute("rand = 3; r = rand;").unwrap();
    assert_eq!(e.variables["r"].data(), [3.0]);

    // Script-folder rand.m shadowing builtin rand (returns 7) is still called.
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("rand.m"),
        "function y = rand(varargin)\ny = 7;\nend\n",
    )
    .unwrap();
    let mut e2 = Engine::default();
    e2.set_current_folder(dir.path()).unwrap();
    e2.execute_document(
        "a = rand; b = rand(1); c = rand(1, 1);",
        &dir.path().join("caller.m"),
    )
    .unwrap();
    assert_eq!(e2.variables["a"].data(), [7.0]);
    assert_eq!(e2.variables["b"].data(), [7.0]);
    assert_eq!(e2.variables["c"].data(), [7.0]);

    // Local function named `rand` still shadows builtin rand.
    let mut e3 = Engine::default();
    e3.execute_document(
        "a = rand; b = rand(1);\nfunction y = rand(varargin)\ny = 11;\nend\n",
        &dir.path().join("local_shadow.m"),
    )
    .unwrap();
    assert_eq!(e3.variables["a"].data(), [11.0]);
    assert_eq!(e3.variables["b"].data(), [11.0]);
}

#[test]
#[ignore]
fn scalar_random_timing_report() {
    let mut e = Engine::default();
    e.execute("K = 100000; s = 0; c = {0.3};").unwrap();
    for (label, stmt) in [
        ("rand", "s = s + rand;"),
        ("rand(1)", "s = s + rand(1);"),
        ("rand(1,1)", "s = s + rand(1, 1);"),
        ("randn", "s = s + randn;"),
        ("randn(1)", "s = s + randn(1);"),
        ("randi(10)", "s = s + randi(10);"),
        ("abs(0.3) [slot]", "s = s + abs(0.3);"),
        ("abs(c{1}) [interp]", "s = s + abs(c{1});"),
    ] {
        let code = format!("tic; for k = 1:K, {stmt} end; t = toc;");
        e.execute(&code).unwrap();
        let us = e.variables["t"].data()[0] / 100_000.0 * 1e6;
        println!("{label:<20} {us:.2} us/call");
    }
}

#[test]
fn column_size_vector_errors_without_drawing() {
    for code in ["rand([1;1])", "randn([1;1])", "randi(5, [1;1])"] {
        let mut e = Engine::default();
        e.execute("rng(7); s0 = rng;").unwrap();
        let err = e.execute(&format!("r = {code};")).unwrap_err();
        assert!(!err.is_empty(), "{code}");
        assert!(!e.variables.contains_key("r"), "{code}");
        assert!(
            is_true(&mut e, "s1 = rng; isequal(s0, s1)"),
            "{code}: rng state changed"
        );
    }
    // The row form still draws one value from the stream.
    let mut e = Engine::default();
    e.execute("rng(7); a = rand([1 1]); rng(7); b = rand;")
        .unwrap();
    assert_eq!(e.variables["a"].data(), e.variables["b"].data());
}
