use matrust::Engine;

fn assert_pair(engine: &Engine, first: f64, second: f64) {
    assert_eq!(engine.variables["x"].data(), &[first]);
    assert_eq!(engine.variables["y"].data(), &[second]);
}

#[test]
fn calls_a_zero_argument_function_on_the_search_path() {
    let dir = tempfile::tempdir().unwrap();
    let functions = dir.path().join("functions");
    std::fs::create_dir(&functions).unwrap();
    std::fs::write(functions.join("two.m"), "function [a,b]=two, a=1; b=2; end").unwrap();
    let mut engine = Engine::default();
    engine.set_function_directory(dir.path()).unwrap();
    engine.set_file_directory(dir.path()).unwrap();
    engine
        .execute("addpath('functions'); [x,y] = two;")
        .unwrap();
    assert_pair(&engine, 1., 2.);

    engine
        .execute("slots = cell(1,2); [slots{:}] = two; clear x y; [x,y] = slots{:};")
        .unwrap();
    assert_pair(&engine, 1., 2.);
}

#[test]
fn calls_a_local_function_of_a_script_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("run_local.m"),
        "[x,y] = two;\nfunction [a,b] = two\na = 3; b = 4;\nend\n",
    )
    .unwrap();
    let mut engine = Engine::default();
    engine.set_function_directory(dir.path()).unwrap();
    engine.execute("run_local;").unwrap();
    assert_pair(&engine, 3., 4.);
}

#[test]
fn nargout_counts_ignored_targets() {
    let mut engine = Engine::default();
    let result = engine
        .execute(
            "[x,~] = two3;\nfunction [a,b,c] = two3\n\
             fprintf('nargout=%d\\n', nargout);\na = 1; b = 2; c = 3;\nend",
        )
        .unwrap();
    assert_eq!(result.output, ["nargout=2"]);
    assert_eq!(engine.variables["x"].data(), &[1.]);
}

#[test]
fn dispatches_builtins_with_zero_arguments() {
    let mut engine = Engine::default();
    engine
        .execute("lastwarn('sample','Test:sample'); [msg,id] = lastwarn;")
        .unwrap();
    assert_eq!(engine.array("msg").unwrap().preview(32), "'sample'");
    assert_eq!(engine.array("id").unwrap().preview(32), "'Test:sample'");

    let error = engine.execute("[x,y] = deal;").unwrap_err();
    assert!(error.contains("Not enough input arguments."), "{error}");
}

#[test]
fn bare_variables_shadow_functions_and_reject_multiple_outputs() {
    let mut engine = Engine::default();
    engine
        .execute("two = 3; h = @() error('Handle must not run'); [x] = two; [copy] = h; y = 4;")
        .unwrap();
    assert!(
        engine
            .array("copy")
            .unwrap()
            .same_snapshot(&engine.array("h").unwrap())
    );
    for source in [
        "[x,y] = two;\nfunction [a,b] = two\na = 1; b = 2;\nend",
        "[x,y] = h;",
    ] {
        let error = engine.execute(source).unwrap_err();
        assert!(error.contains("Too many output arguments."), "{error}");
        assert_pair(&engine, 3., 4.);
    }
}

#[test]
fn assigns_cell_and_struct_lists_in_order() {
    let mut engine = Engine::default();
    engine
        .execute("c = {1,2}; s = struct('f',{3,4}); many = {5,6,7};")
        .unwrap();
    for (source, first, second) in [
        ("[x,y] = c{:};", 1., 2.),
        ("[x,y] = c{1:2};", 1., 2.),
        ("[x,y] = s.f;", 3., 4.),
        ("[x,y] = many{:};", 5., 6.),
        ("[x,~,y] = many{:};", 5., 7.),
        ("[x,y] = many{[3 1]};", 7., 5.),
    ] {
        engine.execute(source).unwrap();
        assert_pair(&engine, first, second);
    }
}

#[test]
fn rejects_short_lists_before_assigning_any_targets() {
    let mut engine = Engine::default();
    engine
        .execute("x = 5; y = 6; c = {1}; s = struct('f',2); empty = {};")
        .unwrap();
    for source in ["[x,y] = c{1};", "[x,y] = s.f;", "[x,y] = empty{:};"] {
        let error = engine.execute(source).unwrap_err();
        assert!(
            error.contains("Insufficient number of outputs from right hand side of equal sign to satisfy assignment."),
            "{source}: {error}"
        );
        assert_pair(&engine, 5., 6.);
    }
}

/// `[r.a, r.b] = f()` creates or extends a scalar struct r (Octave 10.3); a non-struct r errors.
#[test]
fn corpus_r3_field_outputs_create_an_undefined_struct() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("two.m"),
        "function [a,b]=two(), a=1; b=2; end",
    )
    .unwrap();
    let mut engine = Engine::default();
    engine.set_function_directory(dir.path()).unwrap();
    engine.set_file_directory(dir.path()).unwrap();
    engine
        .execute("clear r; [r.tri, r.bc] = two(); x = r.tri; y = r.bc; n = numel(r);")
        .unwrap();
    assert_pair(&engine, 1., 2.);
    assert_eq!(engine.variables["n"].data(), &[1.]);
    engine
        .execute("r = struct('z', 0); [r.tri, r.bc] = two(); x = r.z; y = r.bc; n = numel(fieldnames(r));")
        .unwrap();
    assert_pair(&engine, 0., 2.);
    assert_eq!(engine.variables["n"].data(), &[3.]);
    let error = engine.execute("r = 5; [r.tri, r.bc] = two();").unwrap_err();
    assert!(error.contains("non-structure"), "{error}");
    assert_eq!(engine.variables["r"].data(), &[5.]);
}

fn foo_cpu_workspace() -> (tempfile::TempDir, Engine, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Foo_CPU.m");
    std::fs::write(&file, "function y = Foo_CPU(x)\ny = x + 1;\nend\n").unwrap();
    let mut engine = Engine::default();
    engine.set_function_directory(dir.path()).unwrap();
    engine.set_file_directory(dir.path()).unwrap();
    let canonical_file = file.canonicalize().unwrap();
    (dir, engine, canonical_file)
}

#[test]
fn case_mismatch_reports_closest_match_for_2d_call() {
    let (_dir, mut engine, file) = foo_cpu_workspace();
    let error = engine.execute("foo_cpu(1);").unwrap_err();
    assert_eq!(
        error,
        format!(
            "Line 1, column 1: Cannot find an exact (case-sensitive) match for 'foo_cpu'. The closest match is: Foo_CPU in {}.",
            file.display()
        )
    );
}

#[test]
fn case_mismatch_beats_nd_guard_text() {
    let (_dir, mut engine, file) = foo_cpu_workspace();
    let error = engine.execute("foo_cpu(ones(1,2,3));").unwrap_err();
    assert_eq!(
        error,
        format!(
            "Line 1, column 1: Cannot find an exact (case-sensitive) match for 'foo_cpu'. The closest match is: Foo_CPU in {}.",
            file.display()
        )
    );
    assert!(
        !error.contains("does not support N-D arrays yet"),
        "{error}"
    );
}

#[test]
fn exact_case_function_still_runs() {
    let (_dir, mut engine, _file) = foo_cpu_workspace();
    engine.execute("y = Foo_CPU(1);").unwrap();
    assert_eq!(engine.variables["y"].data(), &[2.]);
}

#[test]
fn truly_missing_name_keeps_undefined_error() {
    let (_dir, mut engine, _file) = foo_cpu_workspace();
    let error = engine.execute("missingName(1);").unwrap_err();
    assert_eq!(
        error,
        "Line 1, column 1: Undefined function or variable 'missingName'."
    );
}

#[test]
fn exact_case_builtin_ignores_case_mismatched_file() {
    let (dir, mut engine, _file) = foo_cpu_workspace();
    std::fs::write(
        dir.path().join("Zeros.m"),
        "function y = Zeros(n)\ny = ones(n) * 99;\nend\n",
    )
    .unwrap();
    engine.execute("z = zeros(2);").unwrap();
    assert_eq!(engine.variables["z"].data(), &[0., 0., 0., 0.]);
}
