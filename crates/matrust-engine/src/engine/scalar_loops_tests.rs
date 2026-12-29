//! The scalar fast path must give the general path's bits, class and errors
//! (NaN results compare as NaN: their payload bits are not specified).
//! The general path is forced with `GENERAL_ONLY` (test builds only).
use super::super::{Engine, Limits};
use super::GENERAL_ONLY;

/// Run `f` with the scalar fast path switched off.
fn general<R>(f: impl FnOnce() -> R) -> R {
    GENERAL_ONLY.set(true);
    let result = f();
    GENERAL_ONLY.set(false);
    result
}

/// Operands as MATLAB statements; each is assigned on the general path.
const OPERANDS: &[&str] = &[
    "0", "-0", "1", "-1", "2.5", "-7.25", "NaN", "-NaN", "Inf", "-Inf", "2^53", "2^53 - 1",
    "-(2^53)", "1e308", "realmin", "5e-324", "true", "false",
];

const BINARY: &[&str] = &[
    "+", "-", "*", ".*", "/", "./", "\\", "==", "~=", "<", "<=", ">", ">=", "&", "|", "&&", "||",
];

#[derive(Debug, PartialEq)]
enum Outcome {
    Double(u64),
    Logical(bool),
    Error(String),
}

fn outcome(engine: &mut Engine, statement: &str, name: &str) -> Outcome {
    match engine.execute(statement) {
        Err(message) => Outcome::Error(message),
        Ok(_) => {
            if let Some(m) = engine.logical_variables.get(name) {
                assert_eq!((m.rows(), m.cols()), (1, 1), "{statement}");
                Outcome::Logical(m.data()[0] != 0)
            } else {
                let m = &engine.variables[name];
                assert_eq!((m.rows(), m.cols()), (1, 1), "{statement}");
                let v = m.data()[0];
                // Rust leaves the sign and payload of an arithmetic NaN
                // unspecified (LLVM may commute `a + b`), on both paths.
                Outcome::Double(if v.is_nan() { u64::MAX } else { v.to_bits() })
            }
        }
    }
}

fn engine_with(a: &str, b: &str) -> Engine {
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute(&format!("a = {a}; b = {b};")).unwrap();
    engine
}

#[test]
fn binary_operators_match_the_general_path_bit_for_bit() {
    let mut checked = 0;
    for a in OPERANDS {
        for b in OPERANDS {
            for op in BINARY {
                let mut engine = engine_with(a, b);
                let fast = outcome(&mut engine, &format!("f = a {op} b;"), "f");
                let mut engine = engine_with(a, b);
                let general = general(|| outcome(&mut engine, &format!("f = a {op} b;"), "f"));
                assert_eq!(fast, general, "a = {a}; b = {b}; a {op} b");
                checked += 1;
            }
        }
    }
    assert_eq!(checked, OPERANDS.len() * OPERANDS.len() * BINARY.len());
}

#[test]
fn unary_operators_and_nesting_match_the_general_path() {
    for a in OPERANDS {
        for (fast, indexed) in [
            ("-a", "-a(1)"),
            ("+a", "+a(1)"),
            ("~a", "~a(1)"),
            ("-(-a)", "-(-a(1))"),
            ("~~a", "~~a(1)"),
            ("2*a+1", "2*a(1)+1"),
            ("(a - 3) / (a + 3) * a", "(a(1) - 3) / (a(1) + 3) * a(1)"),
            (
                "a > 0 & a < 3 | a == -1",
                "a(1) > 0 & a(1) < 3 | a(1) == -1",
            ),
            ("(a > 0) + (a ~= a) * 2", "(a(1) > 0) + (a(1) ~= a(1)) * 2"),
            ("a + -0", "a(1) + -0"),
            ("-0 * a", "-0 * a(1)"),
        ] {
            let mut engine = engine_with(a, "0");
            let f = outcome(&mut engine, &format!("f = {fast};"), "f");
            let mut engine = engine_with(a, "0");
            let g = general(|| outcome(&mut engine, &format!("f = {fast};"), "f"));
            assert_eq!(f, g, "a = {a}; {fast}");
            // The same expression with indexed leaves, fast and general.
            let mut engine = engine_with(a, "0");
            let fi = outcome(&mut engine, &format!("f = {indexed};"), "f");
            let mut engine = engine_with(a, "0");
            let gi = general(|| outcome(&mut engine, &format!("f = {indexed};"), "f"));
            assert_eq!((&fi, &gi), (&f, &f), "a = {a}; {indexed}");
        }
    }
}

#[test]
fn loops_give_exact_sums_and_keep_their_variable() {
    let mut engine = Engine::with_limits(Limits::local());
    engine
        .execute("s = 0; for k = 1:1000; s = s + (2*k + 1); end")
        .unwrap();
    assert_eq!(engine.variables["s"].data()[0], 1_002_000.);
    assert_eq!(engine.variables["k"].data()[0], 1000.);

    // Integers near 2^53 round exactly as on the general path.
    let mut engine = Engine::with_limits(Limits::local());
    engine
        .execute("s = 2^53 - 4; t = s; for k = 1:9; s = s + 1; t = t(1) + 1; end")
        .unwrap();
    let (s, t) = (
        engine.variables["s"].data()[0],
        engine.variables["t"].data()[0],
    );
    assert_eq!(s.to_bits(), t.to_bits());
    // 2^53 + 1 rounds to even, back to 2^53.
    assert_eq!(s, 9_007_199_254_740_992.);

    // Signed zero, NaN and Inf propagate through the in-place store.
    let mut engine = Engine::with_limits(Limits::local());
    engine
        .execute("z = 0; for k = 1:3; z = -z * 0; end; n = 0; for k = 1:2; n = n + NaN; end; i = 1; for k = 1:3; i = i * 1e308; end")
        .unwrap();
    assert_eq!(engine.variables["z"].data()[0].to_bits(), (-0f64).to_bits());
    assert!(engine.variables["n"].data()[0].is_nan());
    assert_eq!(engine.variables["i"].data()[0], f64::INFINITY);

    // while and if conditions on scalars.
    let mut engine = Engine::with_limits(Limits::local());
    engine
        .execute("n = 0; c = 0; while n < 100; n = n + 1; if n > 90 && n ~= 95, c = c + 1; elseif n == 1, c = c + 100; end; end")
        .unwrap();
    assert_eq!(engine.variables["n"].data()[0], 100.);
    assert_eq!(engine.variables["c"].data()[0], 109.);
    // NaN is a true condition, as on the general path.
    engine.execute("r = 0; if NaN + 0, r = 1; end").unwrap();
    assert_eq!(engine.variables["r"].data()[0], 1.);
}

#[test]
fn other_classes_keep_their_class_and_saturation() {
    let mut engine = Engine::with_limits(Limits::local());
    engine
        .execute(concat!(
            "x = int8(100); for k = 1:10; x = x + k; end; ",
            "okInt = isa(x, 'int8') && x == 127; ",
            "u = uint8(3); for k = 1:5; u = u - 1; end; ",
            "okUint = isa(u, 'uint8') && u == 0; ",
            "y = single(1); for k = 1:3; y = y + 0.1; end; ",
            "okSingle = isa(y, 'single') && y == single(1) + single(0.1) + single(0.1) + single(0.1); ",
            "c = 'a'; d = c + 1; okChar = isa(d, 'double') && d == 98; ",
            "t = true; v = t + t; w = t & false; okLogical = isa(v, 'double') && v == 2 && islogical(w) && ~w; ",
            "m = -true; okNeg = isa(m, 'double') && m == -1; ",
            "q = 1 < 2; okCompare = islogical(q) && q; ",
            "p = 3; p = p > 2; okRetype = islogical(p) && p; ",
            "e = 2; e = e + 1i; okComplex = ~isreal(e);"
        ))
        .unwrap();
    for name in [
        "okInt",
        "okUint",
        "okSingle",
        "okChar",
        "okLogical",
        "okNeg",
        "okCompare",
        "okRetype",
        "okComplex",
    ] {
        let value = &engine.logical_variables[name];
        assert!(value.data()[0] != 0, "{name}");
    }
}

#[test]
fn shared_values_are_not_written_through() {
    let mut engine = Engine::with_limits(Limits::local());
    engine
        .execute("a = 1; b = a; f = @() a; for k = 1:3; a = a + 1; end; r = f();")
        .unwrap();
    assert_eq!(engine.variables["a"].data()[0], 4.);
    assert_eq!(engine.variables["b"].data()[0], 1.);
    assert_eq!(engine.variables["r"].data()[0], 1.);
    // A workspace snapshot (as the desktop takes one) keeps its value.
    let snapshot = engine.variables.clone();
    engine.execute("a = a * 10;").unwrap();
    assert_eq!(snapshot["a"].data()[0], 4.);
    assert_eq!(engine.variables["a"].data()[0], 40.);
}

#[test]
fn errors_and_budgets_are_unchanged() {
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute("a = NaN; b = 1;").unwrap();
    let fast = engine.execute("c = a && b;").unwrap_err();
    let general = general(|| engine.execute("c = a && b;").unwrap_err());
    assert_eq!(fast, general);
    assert!(!engine.variables.contains_key("c"));

    // One evaluation unit per node, as Engine::eval charges.
    let mut limits = Limits::local();
    limits.evaluation_units = Some(5);
    let mut engine = Engine::with_limits(limits);
    engine.execute("a = 1; b = a + a + a;").unwrap();
    let error = engine.execute("b = a + a + a + a;").unwrap_err();
    assert!(error.contains("evaluation budget"), "{error}");
    assert_eq!(engine.variables["b"].data()[0], 3.);

    // Undefined names still fail on the general path.
    let error = engine.execute("z = a + undefinedThing;").unwrap_err();
    assert!(error.contains("undefinedThing"), "{error}");
}

#[test]
fn step_limits_and_cancellation_stop_fast_loops() {
    let mut limits = Limits::local();
    limits.steps = Some(10_000);
    let mut engine = Engine::with_limits(limits);
    let error = engine
        .execute("s = 0; for k = 1:1e6; s = s + (2*k + 1); end")
        .unwrap_err();
    assert!(error.contains("10000 statement/loop steps"), "{error}");

    let mut engine = Engine::with_limits(Limits::local());
    let cancel = engine.cancel.clone();
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let error = engine.execute("s = 0; s = s + 1;").unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
}

/// Loops whose bodies stay in the slot form, with every kind of step it has.
const QUICK_LOOPS: &[&str] = &[
    "for k=1:6; s=s+mod(k,4); end;",
    "for k=1:6; s=s+f(k); end;",
    "for k=1:4; s=f(f(s)-k)/f(k); t=-s; end;",
    "for k=1:4; s=f(k)+k+k+k+k+k; end;",
    "for k=1:6; if k>2 && s<20, s=s+k; elseif k==1, s=s-1; else, t=k; end; end;",
    "k=0; while k<6, k=k+1; if k==2, continue; end; if k==5, break; end; s=s+k; end;",
    "for k=1:3; for j=k:-1:1; s=s+j*k; end; t=s; end;",
    "for k=[3 1 2]; s=s+k; end;",
    "for k=1:4; s=s+sqrt(2-k); end;",
    "for k=1:5; t=s; s=k; k=t*2; s=s+k; end;",
    "for k=1:5; s=s+k; t=sqrt(3-k); s=s+1; end;",
    "for k=1:6; s=s+v(k); t=v(k)*2; end;",
];

#[test]
fn quick_loops_match_general_limits_at_every_step() {
    for code in QUICK_LOOPS {
        let run = |steps, units| {
            let mut engine = Engine::with_limits(Limits::local());
            engine
                .execute("s=0; t=0; v=[4 3 2 1]; f=@(v) v*v+1;")
                .unwrap();
            engine.limits.steps = steps;
            engine.limits.evaluation_units = units;
            let error = engine.execute(code).err();
            let value = |n: &str| {
                engine
                    .variables
                    .get(n)
                    .map(|m| m.data().iter().map(|v| v.to_bits()).collect::<Vec<_>>())
            };
            (error, engine.control_steps, ["s", "t", "k", "j"].map(value))
        };
        for limit in (1..60).map(Some).chain([None]) {
            assert_eq!(
                run(limit, None),
                general(|| run(limit, None)),
                "{code} steps {limit:?}"
            );
            assert_eq!(
                run(None, limit),
                general(|| run(None, limit)),
                "{code} units {limit:?}"
            );
        }
    }
}

/// `for` bodies of assignments only run as one program, and give what the
/// general path gives when the slots change class or a guard fires in it.
#[test]
fn assignment_bodies_run_as_one_program() {
    use super::super::slot_loops::BODY_ITERATIONS;
    let setup = "s=0; t=1; u=true; x=[1 2;3 4]; w=[7]; f=@(v) v*v+1; a=2; g=@(v) a*v;";
    // (loop, complete iterations before a guard); the first one may run by
    // statement, to replace the 1x1 matrices the slots were loaded with.
    for (code, expected) in [
        ("for k=1:50; s=s+mod(k,7); end;", 50usize),
        ("for k=1:50; s=s+f(k); end;", 50),
        ("for k=1:50; s=s+g(f(k)-t); t=k; end;", 50),
        ("for k=1:9; s=f(f(s/1e3)-k)/f(k); t=-s; end;", 9),
        ("for k=1:0; s=s+k; end;", 0),
        ("for k=1:20; s=k; t=s; end;", 20),
        ("for k=5:-0.5:1; s=min(s,k)-max(k,2)^2; end;", 9),
        ("for i=1:4; for k=1:10; s=s+i*k; end; end;", 40),
        (
            "for i=1:2; for k=1:2; s=s+x(i,k); t=x(k+0)-x(3); end; end;",
            4,
        ),
        // The class of the first read is not that of the later ones.
        ("for k=1:9; u=u+k; end;", 9),
        ("for k=1:9; s=u; end;", 0),
        ("for k=1:9; u=k>4; end;", 0),
        // A 1x1 matrix is replaced by the first statement.
        ("for k=1:9; w=w+k; end;", 9),
        ("for k=1:9; k=k*2; s=s+k; end;", 9),
        // Guards in the first, a middle and the last statement.
        ("for k=1:9; s=sqrt(5-k); t=t+1; end;", 5),
        ("for k=1:9; t=t+1; s=s+log(5-k); t=t*2; end;", 5),
        ("for k=1:9; t=t+1; s=x(k); end;", 4),
        ("for k=1:9; s=nosuchname+k; end;", 0),
        ("for k=1:9; s=s+k/0; t=mod(k,s); end;", 9),
    ] {
        BODY_ITERATIONS.set(0);
        same_both_ways(setup, code, &["s", "t", "u", "w", "k"]);
        let done = BODY_ITERATIONS.get();
        assert!(
            done <= expected && (expected == 0 || done > 0),
            "{code}: {} of {expected}",
            done
        );
    }
}

#[test]
fn a_running_body_can_be_cancelled() {
    let mut engine = Engine::with_limits(Limits::local());
    engine.limits.steps = None;
    let cancel = engine.cancel.clone();
    let stop = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let error = engine
        .execute("s = 0; t = 0; for j = 1:1e6; for k = 1:1e6; s = s + 1; t = t + 1; end; end")
        .unwrap_err();
    stop.join().unwrap();
    assert!(error.contains("cancelled"), "{error}");
    // Whole iterations only, and the slots went back to the workspace.
    let value = |n: &str| engine.variables[n].data()[0];
    assert!(value("s") > 0.);
    assert_eq!(value("s"), value("t"));
}

#[test]
fn a_running_quick_loop_can_be_cancelled() {
    let mut engine = Engine::with_limits(Limits::local());
    engine.limits.steps = None;
    let cancel = engine.cancel.clone();
    let stop = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let error = engine
        .execute("s = 0; while s >= 0, s = s + 1; end")
        .unwrap_err();
    stop.join().unwrap();
    assert!(error.contains("cancelled"), "{error}");
    // The slots went back to the workspace.
    assert!(engine.variables["s"].data()[0] > 0.);
}

#[test]
fn loop_remainders_match_the_general_path_bit_for_bit() {
    same_both_ways(
        "x = [0 -0 1 -1 6 7 -7 14 -14 2.5 -7.25 0.3 5e-324 1e308 NaN Inf -Inf \
         2^52-1 1-2^52 2^52 2^53-1 -(2^53) 2^51+1 4503599627370493 3002399751580331]; \
         y = [x 3 -3 0.1 0.7 10 2^26+1 67108859]; \
         m = zeros(numel(x), numel(y)); r = m;",
        "for i=1:numel(x); for j=1:numel(y); \
         m(i,j)=mod(x(i),y(j)); r(i,j)=rem(x(i),y(j)); end; end;",
        &["m", "r"],
    );
}

#[test]
fn workspace_queries_see_fast_assignments() {
    let mut engine = Engine::with_limits(Limits::local());
    engine
        .execute("x = 1; for k = 1:3; x = x * 2; end; e = exist('x'); clear x; g = exist('x');")
        .unwrap();
    assert_eq!(engine.variables["e"].data()[0], 1.);
    assert_eq!(engine.variables["g"].data()[0], 0.);
    let before = engine.workspace_bytes();
    engine.execute("y = 1; y = y + 1;").unwrap();
    let after = engine.workspace_bytes();
    engine.execute("z = 2;").unwrap();
    assert_eq!(after - before, engine.workspace_bytes() - after);
}

/// `statement` on the fast path and on the general path from the same setup:
/// same error text, or the same bits for every variable in `names`.
fn same_both_ways(setup: &str, statement: &str, names: &[&str]) {
    let run = |general_only: bool| {
        let mut engine = Engine::with_limits(Limits::local());
        engine.execute(setup).unwrap();
        let result = if general_only {
            general(|| engine.execute(statement))
        } else {
            engine.execute(statement)
        };
        let values: Vec<_> = names
            .iter()
            .map(|n| {
                engine.variables.get(*n).map(|m| {
                    let bits: Vec<u64> = m
                        .data()
                        .iter()
                        .map(|v| if v.is_nan() { u64::MAX } else { v.to_bits() })
                        .collect();
                    (m.rows(), m.cols(), bits)
                })
            })
            .collect();
        (result.err(), values)
    };
    let (fast, slow) = (run(false), run(true));
    assert_eq!(fast, slow, "{setup} {statement}");
}

const MATRICES: &str = "a = [1 2 3; 4 5 6]; v = [10 20 30 40]; i = 2; j = 3; \
    n = [NaN Inf -Inf -0]; L = logical([1 0; 0 1]); C = [1+2i 3]; c = {1, 2}; \
    s = struct('x', 1); f = @(x) x + 1; h = 0.5; z = 0; q = NaN;";

#[test]
fn scalar_format_lengths_charge_text_and_preserve_step_limits() {
    let code = "n=0; for k=1:8; n=n+numel(num2str(0.1*k,20))+length(int2str(k)); end;";
    let execute = |limit| {
        let mut limits = Limits::local();
        limits.evaluation_units = limit;
        let mut engine = Engine::with_limits(limits);
        let error = engine.execute(code).err();
        (
            error,
            engine.control_steps,
            engine.variables.get("n").map(|m| m.data()[0]),
        )
    };
    for limit in [
        None,
        Some(7),
        Some(12),
        Some(13),
        Some(14),
        Some(15),
        Some(16),
    ] {
        assert_eq!(execute(limit), general(|| execute(limit)), "{limit:?}");
    }
    same_both_ways(
        "a=2; f=@(x) a*x; a=9;",
        "n=0; for k=1:6; n=n+numel(num2str(f(k),k)); end;",
        &["n", "k"],
    );
}

#[test]
fn indexed_loads_match_the_general_path() {
    for statement in [
        "r = a(2,3) + 1;",
        "r = a(i,j) * 2 - a(1,1);",
        "r = a(i-1,j-1) + a(5) + v(4) + v(i+1);",
        "r = 2 * a(1, i+1) / v(j);",
        "r = a(i, j) > 5 & v(1) == 10;",
        "r = -a(6);",
        "r = n(1) + 1; s1 = n(2) - n(3); s2 = -n(4) * 1; s3 = n(4) + 0;",
        "r = a(a(1,1), a(1,2)) + 0;",
        "r = sin(a(1)) + 1;",
        // Each of these falls back and must give the general path's error.
        "r = a(3,1) + 1;",
        "r = a(1,4) + 1;",
        "r = a(7) + 1;",
        "r = a(h) + 1;",
        "r = a(z) + 1;",
        "r = a(q) + 1;",
        "r = a(-1) + 1;",
        "r = a(1.5, 1) + 1;",
        "r = a(Inf) + 1;",
        "r = v(true) + 1;",
        "r = L(1,1) + 1;",
        "r = L(2) + a(1);",
        "r = C(1) + 1;",
        "r = C(2) + 1;",
        "r = c(1) + 1;",
        "r = s(1) + 1;",
        "r = f(1) + 1;",
        "r = notAVariableOrFunction(1) + 1;",
        "r = a(end) + 1;",
        "r = a(end, 1) + 1;",
        "r = a(:) + 1;",
        "r = a(1:1) + 1;",
        "r = a(1,1,1) + 1;",
        "r = a() + 1;",
    ] {
        same_both_ways(MATRICES, statement, &["r", "s1", "s2", "s3"]);
    }
    // A variable shadows a function of the same name.
    same_both_ways("sin = [5 6 7];", "r = sin(2) + 1;", &["r"]);
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute("sin = [5 6 7]; r = sin(2) + 1;").unwrap();
    assert_eq!(engine.variables["r"].data()[0], 7.);
}

#[test]
fn scalar_struct_updates_reuse_storage_and_preserve_aliases() {
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute("s.a=0; s.b=2;").unwrap();
    let ptr = |engine: &Engine| {
        let crate::Array::Struct(s) = &engine.container_variables["s"] else {
            unreachable!()
        };
        let crate::Array::Numeric(m) = s.get(0, 0).unwrap().as_ref() else {
            unreachable!()
        };
        m.data().as_ptr()
    };
    let before = ptr(&engine);
    let body = "t=0; for k=1:100; s.a=s.a+k; t=t+s.b; end; v=s.a;";
    engine.execute(body).unwrap();
    assert_eq!(before, ptr(&engine));
    assert_eq!(engine.variables["v"].data(), &[5050.]);
    assert_eq!(engine.variables["t"].data(), &[200.]);

    same_both_ways(
        "s.a=0; s.b=2; copy=s; old=s.a;",
        &format!("{body} saved=copy.a;"),
        &["v", "t", "old", "saved"],
    );
    same_both_ways("s.a=1; old=s.a;", "s.a=s.a+1; v=s.a;", &["old", "v"]);
    same_both_ways("s.a=[1 2];", "s.a=s.a+1; v=s.a;", &["v"]);
    same_both_ways("s(1).a=1; s(2).a=2;", "v=s.a+1;", &["v"]);
    same_both_ways("s.a=1;", "v=s.missing+1;", &["v"]);
}

#[test]
fn scalar_struct_updates_match_general_evaluation_budget() {
    for alias in ["", "copy=s;"] {
        let threshold = |general_only: bool| {
            (1..40)
                .find(|units| {
                    let mut engine = Engine::with_limits(Limits::local());
                    engine.execute(&format!("s.a=0; s.b=2; {alias}")).unwrap();
                    engine.limits.evaluation_units = Some(*units);
                    let statement = "s.a=s.a+1; t=s.a+s.b;";
                    if general_only {
                        general(|| engine.execute(statement)).is_ok()
                    } else {
                        engine.execute(statement).is_ok()
                    }
                })
                .unwrap()
        };
        assert_eq!(threshold(false), threshold(true));
    }
}

#[test]
fn indexed_load_errors_and_budget_are_unchanged() {
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute("a = [1 2 3; 4 5 6];").unwrap();
    let error = engine.execute("r = a(3,1) + 1;").unwrap_err();
    assert!(error.contains("Index"), "{error}");
    assert!(!engine.variables.contains_key("r"));

    // a(i,j) charges i, j and the 1x1 result, as `Engine::eval` does: the
    // smallest budget that passes is the same on both paths.
    let threshold = |general_only: bool| {
        (1..40)
            .find(|units| {
                let mut engine = Engine::with_limits(Limits::local());
                engine.execute("a = [1 2 3; 4 5 6]; i = 2; j = 3;").unwrap();
                engine.limits.evaluation_units = Some(*units);
                let statement = "r = a(i,j) + a(i-1,j-1) * 2;";
                if general_only {
                    general(|| engine.execute(statement)).is_ok()
                } else {
                    engine.execute(statement).is_ok()
                }
            })
            .unwrap()
    };
    assert_eq!(threshold(false), threshold(true));
}

#[test]
fn sor_loop_matches_the_general_path_bit_for_bit() {
    let setup = "n = 25; p = zeros(n, n); w = reshape(sin(1:n*n), n, n); h = 1/24; beta = 1.5;";
    let sweeps = "for it = 1:3; for i = 2:n-1; for j = 2:n-1; \
        p(i,j) = beta*0.25*(p(i+1,j)+p(i-1,j)+p(i,j+1)+p(i,j-1)+h*h*w(i,j))+(1-beta)*p(i,j); \
        end; end; end; s = 0; for k = 1:n*n; s = s + p(k) * w(k); end";
    same_both_ways(setup, sweeps, &["p", "s"]);
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute(setup).unwrap();
    engine.execute(sweeps).unwrap();
    assert!(engine.variables["p"].data().iter().any(|v| *v != 0.));
}

/// Like `same_both_ways`, for any class: the workspace values (class, shape,
/// data) and the error text must match, and returns how many fast in-place
/// stores the fast run made.
fn same_arrays(setup: &str, statement: &str, names: &[&str]) -> usize {
    let run = |general_only: bool| {
        let mut engine = Engine::with_limits(Limits::local());
        engine.execute(setup).unwrap();
        let stores = super::FAST_STORES.get();
        let result = if general_only {
            general(|| engine.execute(statement))
        } else {
            engine.execute(statement)
        };
        let values: Vec<_> = names
            .iter()
            .map(|n| format!("{:?}", engine.array(n)))
            .collect();
        (result.err(), values, super::FAST_STORES.get() - stores)
    };
    let ((fast, fast_values, stores), (slow, slow_values, none)) = (run(false), run(true));
    assert_eq!(none, 0, "{statement}");
    assert_eq!(
        (fast, fast_values),
        (slow, slow_values),
        "{setup} {statement}"
    );
    stores
}

const STORES: &str = "a = [1 2 3; 4 5 6]; v = [10 20 30 40]; i = 2; j = 3; t = true; \
    L = logical([1 0; 0 1]); C = [1+2i 3]; I = int32([1 2 3]); c = {1, 2}; \
    s = struct('x', 1); f = @(x) x + 1; h = 0.5; z = 0; q = NaN; w = Inf; \
    N = zeros(2, 2, 2); S = 'abc'; e = [];";

#[test]
fn indexed_stores_match_the_general_path() {
    // In range, real double target and right side: stored in place.
    for statement in [
        "a(2,3) = 7;",
        "a(i,j) = a(1,1) + v(2);",
        "a(5) = -0;",
        "v(i+1) = q;",
        "a(1,1) = w;",
        "a(2) = -w;",
        "a(i) = h*2;",
        "a(1) = z;",
        "a(1) = 3;",
        "a(a(1,1), a(1,3)) = a(2,1) / 0;",
        "v(4) = -q;",
    ] {
        assert_eq!(
            same_arrays(STORES, statement, &["a", "v"]),
            1,
            "{statement}"
        );
    }
    // Everything else takes, or finishes on, the general path with the same
    // result or error text.
    for statement in [
        // growth
        "a(3,1) = 1;",
        "a(2,5) = h;",
        "a(7) = 1;",
        "v(6) = 1;",
        "v(5) = i + 1;",
        // bad subscripts (right side evaluated first, as before)
        "a(0) = 1;",
        "a(z) = 1 + 1;",
        "a(1.5) = 1;",
        "a(h, 1) = 1;",
        "a(1, h) = 1 + 0;",
        "a(q) = 1;",
        "a(w) = 1;",
        "a(-1) = 1;",
        "a(1, 0) = 2;",
        "a(t) = 9;",
        "a(1 > 0) = 9;",
        "a(end) = 1;",
        "a(1, end) = 1;",
        "a(:, 1) = 1;",
        "a(1:2) = 1;",
        "a(1, 1, 1) = 1;",
        "a(0) = undefinedThing + 1;",
        "a(1) = undefinedThing + 1;",
        "a(0) = q && 1;",
        "a(undefinedThing) = 1 + 1;",
        // right sides that are not real doubles
        "a(1) = 1i;",
        "a(1) = 2 + 1i;",
        "a(1) = C(1);",
        "a(1) = i > 1;",
        "a(2, 2) = t;",
        "a(1) = true;",
        "a(1) = L(2);",
        "a(1) = I(1);",
        "a(1) = 'x';",
        "a(1) = [];",
        "a(1) = f(1);",
        "a(1) = sin(1) + 1;",
        // targets that are not real double matrices
        "L(1, 2) = 1;",
        "L(1) = 2;",
        "L(2) = i - 1;",
        "C(2) = 5;",
        "C(1) = h + 1;",
        "I(2) = 2.7;",
        "I(3) = h * 3;",
        "c(1) = 5;",
        "s(1) = 5;",
        "f(1) = 2;",
        "N(1, 1) = 5;",
        "N(3) = 1;",
        "S(2) = 65;",
        "e(1) = 1;",
        "undefinedTarget(2) = 1;",
    ] {
        same_arrays(
            STORES,
            statement,
            &[
                "a",
                "v",
                "L",
                "C",
                "I",
                "c",
                "s",
                "f",
                "N",
                "S",
                "e",
                "undefinedTarget",
            ],
        );
    }
}

#[test]
fn store_loops_match_the_general_path_and_store_in_place() {
    let setup = "n = 25; p = zeros(n, n); w = reshape(sin(1:n*n), n, n); h = 1/24; beta = 1.5;";
    let sweeps = "for it = 1:3; for i = 2:n-1; for j = 2:n-1; \
        p(i,j) = beta*0.25*(p(i+1,j)+p(i-1,j)+p(i,j+1)+p(i,j-1)+h*h*w(i,j))+(1-beta)*p(i,j); \
        end; end; end";
    assert_eq!(same_arrays(setup, sweeps, &["p"]), 3 * 23 * 23);
    let linear = "x = zeros(1, 50); x(1) = 1; x(2) = 1; for k = 3:50; x(k) = x(k-1) + x(k-2); end";
    assert_eq!(same_arrays("", linear, &["x"]), 48 + 2);
    let nan = "y = ones(3); for k = 1:9; y(k) = y(k) / (k - 5); end; y(2, 2) = -y(2, 2) * 0;";
    same_arrays("", nan, &["y"]);
}

#[test]
fn stores_into_shared_values_copy_on_write() {
    let setup = "a = [1 2; 3 4]; b = a; g = @() a; global G; G = [1 2 3];";
    let statement = "a(1, 1) = 5; a(2, 2) = a(1, 1) + 1; r = g(); G(2) = 7; G(3) = G(2) * 2; \
        clear G; global G; u = G;";
    same_arrays(setup, statement, &["a", "b", "r", "G", "u"]);
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute(setup).unwrap();
    engine.execute(statement).unwrap();
    assert_eq!(engine.variables["a"].data(), &[5., 3., 2., 6.]);
    assert_eq!(engine.variables["b"].data(), &[1., 3., 2., 4.]);
    assert_eq!(engine.variables["r"].data(), &[1., 3., 2., 4.]);
    assert_eq!(engine.variables["u"].data(), &[1., 7., 14.]);
    // A workspace snapshot (as the desktop takes one) keeps its values, and
    // the store after the copy is in place again.
    let snapshot = engine.variables.clone();
    let stores = super::FAST_STORES.get();
    engine.execute("a(2, 1) = 9; a(1, 2) = 8;").unwrap();
    assert_eq!(super::FAST_STORES.get() - stores, 1);
    assert_eq!(snapshot["a"].data(), &[5., 3., 2., 6.]);
    assert_eq!(engine.variables["a"].data(), &[5., 9., 8., 6.]);
}

#[test]
fn store_budget_and_cancellation_are_unchanged() {
    // The right side, the subscripts and the write budget (one unit per
    // element of the target) are charged as on the general path.
    let threshold = |statement: &str, general_only: bool| {
        (1..200)
            .find(|units| {
                let mut engine = Engine::with_limits(Limits::local());
                engine.execute("a = zeros(4, 5); i = 2; j = 3;").unwrap();
                engine.limits.evaluation_units = Some(*units);
                let result = if general_only {
                    general(|| engine.execute(statement))
                } else {
                    engine.execute(statement)
                };
                result.is_ok()
            })
            .unwrap()
    };
    for statement in [
        "a(i,j) = a(i-1,j-1) * 2 + 1;",
        "a(i+1) = 3;",
        "a(1, j) = i;",
        "a(i, j) = i > 1;",
    ] {
        assert_eq!(
            threshold(statement, false),
            threshold(statement, true),
            "{statement}"
        );
    }
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute("a = zeros(3); i = 2;").unwrap();
    engine
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let error = engine.execute("a(i, i) = i + 1;").unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
    engine
        .cancel
        .store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(engine.variables["a"].data().iter().all(|v| *v == 0.));
}

#[test]
fn field_bodies_bind_only_unshared_plain_numeric_targets() {
    use super::super::slot_loops::BODY_ITERATIONS;
    let code =
        "for i=20:-0.5:0; p.x=p.x+i; i=-i; p.y=(p.x+p.y)/2; total=total+p.y.*i; end; a=p.x; b=p.y;";
    let setup = "p.x=-0; p.y=3; total=0;";
    let mut engine = Engine::with_limits(Limits::local());
    engine.execute(setup).unwrap();
    BODY_ITERATIONS.set(0);
    engine.execute(code).unwrap();
    assert_eq!(BODY_ITERATIONS.get(), 41);
    assert_eq!(engine.variables["a"].data(), &[410.]);
    same_both_ways(setup, code, &["i", "a", "b", "total"]);
    for extra in ["alias=p;", "alias=p.x;", "p.MatRustTag=1;", "p.x=[1 2];"] {
        let mut engine = Engine::with_limits(Limits::local());
        engine.execute(&format!("{setup} {extra}")).unwrap();
        BODY_ITERATIONS.set(0);
        let _ = engine.execute(code);
        assert_eq!(BODY_ITERATIONS.get(), 0, "{extra}");
        same_both_ways(&format!("{setup} {extra}"), code, &["i", "a", "b", "total"]);
    }
}

#[test]
fn field_bodies_preserve_budgets_and_partial_progress() {
    for (steps, units) in [
        (73, 100),
        (120, 100),
        (121, 100),
        (150, 2),
        (150, 3),
        (150, 5),
    ] {
        let run = |slow| {
            let mut engine = Engine::with_limits(Limits::local());
            engine.execute("s.x=3; t=1;").unwrap();
            engine.limits.steps = Some(steps);
            engine.limits.evaluation_units = Some(units);
            let mut exec = || engine.execute("for i=1:40; s.x=s.x+i; t=t+s.x*2; end;");
            let result = if slow { general(exec) } else { exec() };
            // Inspect the stored result directly. The ordinary evaluator may
            // retain a coordinate proof that disqualifies it from fast binding.
            let crate::Array::Struct(s) = &engine.container_variables["s"] else {
                panic!("expected scalar struct");
            };
            let crate::Array::Numeric(x) = s.get(0, 0).unwrap().as_ref() else {
                panic!("expected numeric field");
            };
            (
                result.err(),
                engine.control_steps,
                x.data()[0],
                engine.variables["t"].data()[0],
            )
        };
        assert_eq!(run(false), run(true), "{steps} {units}");
    }
}

#[test]
fn temporary_cleanup_in_range_runs_after_first_statement() {
    for target in ["total", "s.x"] {
        let mut engine = Engine::with_limits(Limits::local());
        engine.execute(&format!(
            "x=0; {target}=0; for k=1:(31+numel(onCleanup(@() assignin('base','x',100)))); {target}={target}+x; end; result={target};"
        )).unwrap();
        assert_eq!(engine.variables["result"].data(), &[3100.], "{target}");
    }
}

#[test]
fn slot_calls_and_size_match_general_evaluation_budgets() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("slot_increment.m"),
        "function y=slot_increment(x)\ny=x+1;\nend\n",
    )
    .unwrap();
    for (statement, minimum) in [
        ("x=h(h(i));", 5),
        ("x=f(h(i));", 24),
        ("x=f(f(i));", 24),
        ("x=q(q(i));", 5),
        ("x=size(A,1)+size(A,2);", 5),
        ("x=size(i,1)+size(i,2);", 7),
        ("x=f(size(A,1));", 23),
        ("A(f(i))=i+i+i+i+i;", 31),
    ] {
        let code = format!("while i<3; {statement} i=i+1; end");
        for units in [minimum - 1, minimum] {
            let run = || {
                let mut engine = Engine::with_limits(Limits::local());
                engine.set_function_directory(dir.path()).unwrap();
                engine
                    .execute(
                        "i=1; A=zeros(3,3); f=@(a)a+1-1+1-1+1-1+1-1+1-1; \
                     h=@slot_increment; q=@(a)slot_increment(a);",
                    )
                    .unwrap();
                engine.limits.evaluation_units = Some(units);
                engine.execute(&code).err()
            };
            let expected = general(run);
            assert_eq!(expected.is_none(), units == minimum, "{code} {units}");
            assert_eq!(run(), expected, "{code} {units}");
        }
    }
}
