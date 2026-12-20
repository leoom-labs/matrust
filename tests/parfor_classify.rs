//! Tests for static `parfor` variable classification, transparency, and range rules.
//!
//! Error texts follow MathWorks published diagnostics:
//! - E1: https://www.mathworks.com/matlabcentral/answers/732388
//! - E2: https://www.mathworks.com/matlabcentral/answers/40881
//! - E3: MathWorks "Transparency" documentation ("Transparency violation error.")

use matrust::Engine;

fn assert_matches_for(setup: &str, loop_body: &str, range: &str, check_var: &str) {
    let mut e_for = Engine::default();
    e_for
        .execute(&format!("{setup} for k = {range}, {loop_body} end"))
        .unwrap();
    let mut e_par = Engine::default();
    e_par
        .execute(&format!("{setup} parfor k = {range}, {loop_body} end"))
        .unwrap();
    assert_eq!(
        format!("{:?}", e_par.array(check_var).unwrap()),
        format!("{:?}", e_for.array(check_var).unwrap()),
        "mismatch for {check_var} with body: {loop_body}"
    );
}

#[test]
fn passing_loop_var_and_sliced_output() {
    assert_matches_for("r = zeros(1, 6);", "r(k) = k * 3;", "1:6", "r");
    assert_matches_for("r = zeros(1, 8); c = 2;", "r(k + c) = k;", "1:6", "r");
    assert_matches_for("r = zeros(1, 8); c = 2;", "r(c + k) = k;", "1:6", "r");
    assert_matches_for("r = zeros(1, 6); c = 1;", "r(k - c) = k;", "2:6", "r");
    assert_matches_for("r = zeros(1, 6);", "r(1, k) = k^2;", "1:6", "r");
    assert_matches_for("r = cell(1, 4);", "r{k} = k * 10;", "1:4", "r");
}

#[test]
fn passing_sliced_input() {
    assert_matches_for(
        "A = (1:6) * 10; r = zeros(1, 6);",
        "r(k) = A(k) + A(k);",
        "1:6",
        "r",
    );
    assert_matches_for(
        "A = reshape(1:12, 3, 4); r = zeros(1, 4);",
        "r(k) = sum(A(:, k));",
        "1:4",
        "r",
    );
    assert_matches_for(
        "A = reshape(1:12, 3, 4); r = zeros(1, 4);",
        "r(k) = A(end, k);",
        "1:4",
        "r",
    );
}

#[test]
fn passing_broadcast_and_temporary() {
    assert_matches_for(
        "scale = 7; offset = 3; r = zeros(1, 5);",
        "t = k * scale; u = t + offset; r(k) = u;",
        "1:5",
        "r",
    );
    // Multi-output temporary assignment + nested control flow
    assert_matches_for(
        "r = zeros(1, 5);",
        "if k > 2, t = k; else, t = -k; end; [m, idx] = min([t, 0]); r(k) = m + idx;",
        "1:5",
        "r",
    );
    // Nested function handle capturing broadcast and loop var
    assert_matches_for(
        "c = 5; r = zeros(1, 4);",
        "f = @(x) x + c + k; r(k) = f(1);",
        "1:4",
        "r",
    );
}

#[test]
fn passing_reductions_all_ops_concat_minmax() {
    // +
    assert_matches_for("s = 0;", "s = s + k;", "1:6", "s");
    assert_matches_for("s = 0;", "s = k + s;", "1:6", "s");
    // *
    assert_matches_for("p = 1;", "p = p * k;", "1:5", "p");
    // .*
    assert_matches_for("p = ones(1, 2);", "p = p .* [k, k+1];", "1:4", "p");
    // &
    assert_matches_for("a = true;", "a = a & (k < 10);", "1:5", "a");
    // |
    assert_matches_for("b = false;", "b = b | (k == 3);", "1:5", "b");
    // [X, expr] and [expr, X]
    assert_matches_for("v = [];", "v = [v, k];", "1:4", "v");
    assert_matches_for("v = [];", "v = [k, v];", "1:4", "v");
    // [X; expr] and [expr; X]
    assert_matches_for("v = [];", "v = [v; k];", "1:4", "v");
    assert_matches_for("v = [];", "v = [k; v];", "1:4", "v");
    // min / max
    assert_matches_for("mn = inf;", "mn = min(mn, k^2 - 5*k);", "1:6", "mn");
    assert_matches_for("mx = -inf;", "mx = max(k * 3, mx);", "1:6", "mx");
    // union / intersect
    assert_matches_for("u = [];", "u = union(u, [k, k+1]);", "1:3", "u");
    assert_matches_for("w = 1:6;", "w = intersect(w, k:6);", "1:4", "w");
}

#[test]
fn passing_typed_integer_range() {
    assert_matches_for(
        "r = zeros(1, 4);",
        "r(k) = double(k)^2;",
        "int32(1):int32(4)",
        "r",
    );
    assert_matches_for("r = zeros(1, 4);", "r(k) = k;", "1:1:4", "r");
}

#[test]
fn failing_classification_e1_and_nothing_printed() {
    let cases = [
        // Loop variable assigned
        (
            "r = zeros(1, 4);",
            "parfor k = 1:4, fprintf('ITER1\\n'); k = k + 1; r(k) = k; end",
            "Unable to classify the variable 'k' in the body of the parfor-loop.",
        ),
        // Written variable with two different subscript lists
        (
            "A = 1:10;",
            "parfor k = 1:4, fprintf('ITER1\\n'); A(k) = A(k+1); end",
            "Unable to classify the variable 'A' in the body of the parfor-loop.",
        ),
        // A(k, k)
        (
            "A = zeros(4, 4);",
            "parfor k = 1:4, fprintf('ITER1\\n'); A(k, k) = k; end",
            "Unable to classify the variable 'A' in the body of the parfor-loop.",
        ),
        // Struct field s.f(k) = ...
        (
            "s = struct('f', zeros(1, 4));",
            "parfor k = 1:4, fprintf('ITER1\\n'); s.f(k) = k; end",
            "Unable to classify the variable 's' in the body of the parfor-loop.",
        ),
        // Reduction mixed ops
        (
            "X = 0;",
            "parfor k = 1:4, fprintf('ITER1\\n'); X = X + 1; X = X * 2; end",
            "Unable to classify the variable 'X' in the body of the parfor-loop.",
        ),
        // X = X - 1 (not a reduction)
        (
            "X = 10;",
            "parfor k = 1:4, fprintf('ITER1\\n'); X = X - 1; end",
            "Unable to classify the variable 'X' in the body of the parfor-loop.",
        ),
        // Reduction read elsewhere
        (
            "X = 0; r = zeros(1, 4);",
            "parfor k = 1:4, fprintf('ITER1\\n'); X = X + k; r(k) = X; end",
            "Unable to classify the variable 'X' in the body of the parfor-loop.",
        ),
    ];

    for (setup, code, expected) in cases {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut e = Engine::default();
        e.set_file_directory(dir.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        if !setup.is_empty() {
            e.execute(setup).unwrap();
        }
        let err = e.execute(code).unwrap_err();
        e.execute("diary off;").unwrap();
        assert!(err.contains(expected), "got `{err}`, expected `{expected}`");
        let printed = std::fs::read_to_string(dir.path().join("out.txt")).unwrap_or_default();
        assert!(
            printed.is_empty(),
            "iteration 1 printed `{printed}` before error `{expected}`"
        );
    }
}

#[test]
fn failing_range_e2_and_nothing_printed() {
    let e2 = "The range of a parfor statement must be increasing consecutive integers.";
    let cases = [
        (
            "",
            "r = zeros(1, 9); parfor k = 1:2:9, fprintf('ITER1\\n'); r(k) = k; end",
        ),
        (
            "",
            "r = zeros(1, 20); parfor k = [5 10 15], fprintf('ITER1\\n'); r(k) = k; end",
        ),
        (
            "s = 0;",
            "parfor k = 0:0.5:2, fprintf('ITER1\\n'); s = s + k; end",
        ),
        (
            "",
            "r = zeros(1, 4); parfor k = 4:-1:1, fprintf('ITER1\\n'); r(k) = k; end",
        ),
        (
            "v = [1 2 3];",
            "r = zeros(1, 3); parfor k = v, fprintf('ITER1\\n'); r(k) = k; end",
        ),
        (
            "s = 0;",
            "parfor k = 1.5:3.5, fprintf('ITER1\\n'); s = s + k; end",
        ),
    ];

    for (setup, code) in cases {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut e = Engine::default();
        e.set_file_directory(dir.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        if !setup.is_empty() {
            e.execute(setup).unwrap();
        }
        let err = e.execute(code).unwrap_err();
        e.execute("diary off;").unwrap();
        assert!(err.contains(e2), "got `{err}`, expected `{e2}` for {code}");
        let printed = std::fs::read_to_string(dir.path().join("out.txt")).unwrap_or_default();
        assert!(
            printed.is_empty(),
            "iteration 1 printed `{printed}` before E2 for {code}"
        );
    }
}

#[test]
fn failing_transparency_e3_and_nothing_printed() {
    let e3 = "Transparency violation error.";
    let cases = [
        "parfor k = 1:4, fprintf('ITER1\\n'); eval('x = 1;'); end",
        "parfor k = 1:4, fprintf('ITER1\\n'); evalin('base', 'x = 1;'); end",
        "parfor k = 1:4, fprintf('ITER1\\n'); assignin('base', 'x', k); end",
        "parfor k = 1:4, fprintf('ITER1\\n'); load('missing.mat'); end",
        "parfor k = 1:4, fprintf('ITER1\\n'); save('out.mat'); end",
    ];
    for code in cases {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut e = Engine::default();
        e.set_file_directory(dir.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        let err = e.execute(code).unwrap_err();
        e.execute("diary off;").unwrap();
        assert!(err.contains(e3), "got `{err}`, expected `{e3}` for {code}");
        let printed = std::fs::read_to_string(dir.path().join("out.txt")).unwrap_or_default();
        assert!(
            printed.is_empty(),
            "iteration 1 printed `{printed}` before E3 for {code}"
        );
    }
    // Also check workers M specified: still errors before iteration 1.
    let mut e = Engine::default();
    let err = e
        .execute("parfor (k = 1:4, 2), eval('x = 1;'); end")
        .unwrap_err();
    assert!(err.contains(e3), "{err}");
}

#[test]
fn review_valid_temporaries_control_flow_and_handles() {
    let setup = "r=zeros(1,2);";
    for body in [
        "t=k; t=t+1; r(k)=t;",
        "[t,u]=min([k,3]); t=t+1; r(k)=t+u;",
        "try, t=k; catch, t=0; end; r(k)=t;",
        "if k>1, t=k; else, t=0; end; r(k)=t;",
        "switch k, case 1, t=k; otherwise, t=0; end; r(k)=t;",
        "t=zeros(1,3); t(2)=k; r(k)=sum(t);",
    ] {
        assert_matches_for(setup, body, "1:2", "r");
    }
    assert_matches_for("f=@(x) x*x; r=zeros(1,2);", "r(k)=f(k)+f(k+1);", "1:2", "r");
    assert_matches_for(
        "v=[1,3]; A=zeros(2,3);",
        "for j=v, A(k,j)=k*j; end;",
        "1:2",
        "A",
    );
    assert_matches_for("A=zeros(2,3);", "for j=[1,3], A(k,j)=k*j; end;", "1:2", "A");
    assert_matches_for(
        "n=3; A=zeros(2,3);",
        "for j=1:n, A(k,j)=k*j; end;",
        "1:2",
        "A",
    );
}

#[test]
fn review_errors_before_body_and_in_order() {
    let cases = [
        (
            "",
            "for j=1:1, parfor k=1:2, fprintf('B\\n'); k=3; end, end",
            "k",
        ),
        (
            "",
            "j=0; while j<1, parfor k=1:2, fprintf('B\\n'); k=3; end; j=j+1; end",
            "k",
        ),
        (
            "A=1:2;",
            "parfor k=1:2, fprintf('B\\n'); f=@() A(k); A(k)=f(); end",
            "A",
        ),
        (
            "A=zeros(2,2);",
            "parfor k=1:2, fprintf('B\\n'); A(k,k)=k; k=9; end",
            "A",
        ),
        (
            "A=zeros(2,2); B=A;",
            "parfor k=1:2, fprintf('B\\n'); A(k,k)=B(k,k); end",
            "A",
        ),
        (
            "r=zeros(1,2); A=zeros(2,2);",
            "parfor k=1:2, fprintf('B\\n'); r(k)=k; A(k,k)=k; k=9; end",
            "k",
        ),
        (
            "A=zeros(2,3);",
            "parfor k=1:2, fprintf('B\\n'); for j=1:3, j=2; A(k,j)=k; end; end",
            "A",
        ),
        (
            "r=zeros(1,2);",
            "parfor k=1:2, fprintf('B\\n'); t(1)=k; t=zeros(1,3); r(k)=sum(t); end",
            "t",
        ),
    ];
    for (setup, code, name) in cases {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut e = Engine::default();
        e.set_file_directory(dir.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        if !setup.is_empty() {
            e.execute(setup).unwrap();
        }
        let err = e.execute(code).unwrap_err();
        e.execute("diary off;").unwrap();
        assert!(
            err.contains(&format!(
                "Unable to classify the variable '{name}' in the body of the parfor-loop."
            )),
            "{err}"
        );
        assert!(
            std::fs::read_to_string(dir.path().join("out.txt"))
                .unwrap_or_default()
                .is_empty()
        );
    }
}

fn assert_e1(setup: &str, code: &str, name: &str) {
    let mut e = Engine::default();
    if !setup.is_empty() {
        e.execute(setup).unwrap();
    }
    let err = e.execute(code).unwrap_err();
    let expected =
        format!("Unable to classify the variable '{name}' in the body of the parfor-loop.");
    assert!(
        err.contains(&expected),
        "got `{err}`, expected `{expected}` for {code}"
    );
}

#[test]
fn p1b_temporary_field_assignment_after_whole_assignment() {
    assert_matches_for(
        "r = zeros(1, 4);",
        "s = struct(); s.v = k; r(k) = s.v;",
        "1:4",
        "r",
    );
    assert_matches_for(
        "r = zeros(1, 3);",
        "s = struct('a', 1); s.a = k; s.b = 2 * k; r(k) = s.a + s.b;",
        "1:3",
        "r",
    );
    // No whole assignment earlier in the iteration: still E1.
    assert_e1(
        "s = struct('v', 0); r = zeros(1, 4);",
        "parfor k = 1:4, s.v = k; r(k) = s.v; end",
        "s",
    );
    assert_e1(
        "r = zeros(1, 4);",
        "parfor k = 1:4, s.v = k; s = struct(); r(k) = k; end",
        "s",
    );
}

#[test]
fn p1b_whole_assignment_in_nested_blocks_makes_temporary() {
    let setup = "r = zeros(1, 4);";
    for body in [
        "for j = 1:2, t = j * k; end, r(k) = t;",
        "j = 0; while j < 2, j = j + 1; t = j + k; end, r(k) = t;",
        "if k > 0, t = k; end, r(k) = t;",
        "switch mod(k, 2), case {0, 1}, t = 2 * k; end, r(k) = t;",
        "t = 0; if k > 2, u = zeros(1, 2); u(2) = k; t = sum(u); end, r(k) = t;",
    ] {
        assert_matches_for(setup, body, "1:4", "r");
    }
    // Use-before-set is a runtime error, not E1.
    let mut e = Engine::default();
    let err = e
        .execute("r = zeros(1, 2); parfor k = 1:2, if k > 1, t = k; end, r(k) = t; end")
        .unwrap_err();
    assert!(!err.contains("Unable to classify"), "{err}");
}

#[test]
fn p1b_sibling_inner_loops_reuse_index() {
    assert_matches_for(
        "A = zeros(3, 3); B = zeros(3, 3);",
        "for j = 1:3, A(k, j) = j; end, for j = 1:3, B(k, j) = j * k; end;",
        "1:3",
        "A",
    );
    assert_matches_for(
        "A = zeros(3, 3); B = zeros(3, 3);",
        "for j = 1:3, A(k, j) = j; end, for j = 1:3, B(k, j) = j * k; end;",
        "1:3",
        "B",
    );
    // Any other assignment to j excludes it.
    assert_e1(
        "A = zeros(3, 3); B = zeros(3, 3);",
        "parfor k = 1:3, for j = 1:3, A(k, j) = j; end, j = 2; for j = 1:3, B(k, j) = j; end, end",
        "A",
    );
}

#[test]
fn p1b_indexed_read_of_loop_variable() {
    assert_matches_for("r = zeros(1, 4);", "r(k) = k(1);", "1:4", "r");
    assert_matches_for("r = zeros(1, 4);", "r(k) = k(end) + 1;", "1:4", "r");
    assert_e1(
        "r = zeros(1, 4);",
        "parfor k = 1:4, k(1) = 2; r(k) = k; end",
        "k",
    );
    assert_e1(
        "r = zeros(1, 4);",
        "parfor k = 1:4, k = 2; r(k) = k; end",
        "k",
    );
}

/// Review item 2: read-only arrays indexed in a non-sliceable way are broadcast
/// (MathWorks "Improve parfor Performance": such inputs are broadcast to every worker).
#[test]
fn fix_read_only_nonsliceable_input_is_broadcast() {
    let setup = "A = (1:10) * 3; idx = [2 4 6 8 10 1 3 5 7 9]; B = magic(4); r = zeros(1, 4);";
    for body in [
        "r(k) = A(k) + numel(A);",
        "r(k) = A(k) + A(k+1);",
        "r(k) = A(idx(k));",
        "r(k) = B(k, k);",
        "f = @() A(k); r(k) = A(k) + f();",
    ] {
        assert_matches_for(setup, body, "1:4", "r");
    }
}

/// Review item 3: MathWorks "Sliced Variables": one index is the loop variable,
/// the others are constants, `:`, `end` or ranges; deeper levels may be any indexing.
#[test]
fn fix_documented_sliced_output_forms() {
    assert_matches_for("A = zeros(4, 3);", "A(k, 1:3) = k;", "1:4", "A");
    assert_matches_for("A = zeros(4, 3);", "A(k, 2:end) = k;", "1:4", "A");
    assert_matches_for(
        "A = zeros(4, 5); a = 2; b = 4;",
        "A(k, a:b) = k;",
        "1:4",
        "A",
    );
    assert_matches_for(
        "A = zeros(3, 4); v = [1; 2; 3];",
        "A(:, k) = v * k;",
        "1:4",
        "A",
    );
    assert_matches_for("C = cell(1, 3);", "C{k}.x = k;", "1:3", "C");
    assert_matches_for(
        "C = {struct('x', 1), struct('x', 2), struct('x', 3)};",
        "C{k}.x = C{k}.x * 10;",
        "1:3",
        "C",
    );
    assert_matches_for(
        "S = struct('f', {1, 2, 3});",
        "S(k).f = S(k).f + k;",
        "1:3",
        "S",
    );
}

/// Review item 4: `break`/`return` leaving the parfor body fail before iteration 1
/// (MathWorks: "The body of a parfor-loop cannot contain break or return statements.").
#[test]
fn fix_break_return_rejected_before_iteration_one() {
    let msg = "BREAK and RETURN statements cannot be used inside a PARFOR loop";
    for code in [
        "parfor k = 1:2, fprintf('ITER1\\n'); break; end",
        "parfor k = 1:2, fprintf('ITER1\\n'); if k > 1, break; end; end",
        "parfor k = 1:2, fprintf('ITER1\\n'); return; end",
        "parfor k = 1:2, fprintf('ITER1\\n'); for j = 1:2, return; end; end",
        "parfor k = 1:2, fprintf('ITER1\\n'); parfor j = 1:2, break; end; end",
    ] {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut e = Engine::default();
        e.set_file_directory(dir.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        let err = e.execute(code).unwrap_err();
        e.execute("diary off;").unwrap();
        assert!(err.contains(msg), "got `{err}` for {code}");
        let printed = std::fs::read_to_string(dir.path().join("out.txt")).unwrap_or_default();
        assert!(printed.is_empty(), "printed `{printed}` for {code}");
    }
    // `break` that leaves an ordinary loop inside the body stays allowed.
    let setup = "r = zeros(1, 4);";
    for body in [
        "for j = 1:10, if j > k, break; end; r(k) = j; end;",
        "j = 0; while true, j = j + 1; if j >= k, break; end; end; r(k) = j;",
    ] {
        assert_matches_for(setup, body, "1:4", "r");
    }
}

/// Review item 5: deleting from a sliced variable (`A(k) = []`, `A(k) = ''`) breaks the
/// constant-shape rule (MathWorks "Sliced Variables"): E1 before iteration 1.
#[test]
fn fix_sliced_deletion_rejected_before_iteration_one() {
    for (setup, code) in [
        (
            "A = 1:4;",
            "parfor k = 1:4, fprintf('ITER1\\n'); A(k) = []; end",
        ),
        (
            "A = 'abcd';",
            "parfor k = 1:4, fprintf('ITER1\\n'); A(k) = ''; end",
        ),
        (
            "C = cell(1, 4);",
            "parfor k = 1:4, fprintf('ITER1\\n'); C(k) = []; end",
        ),
    ] {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut e = Engine::default();
        e.set_file_directory(dir.path()).unwrap();
        e.execute("diary('out.txt');").unwrap();
        e.execute(setup).unwrap();
        let err = e.execute(code).unwrap_err();
        e.execute("diary off;").unwrap();
        let name = if setup.starts_with('C') { "C" } else { "A" };
        let expected =
            format!("Unable to classify the variable '{name}' in the body of the parfor-loop.");
        assert!(err.contains(&expected), "got `{err}` for {code}");
        let printed = std::fs::read_to_string(dir.path().join("out.txt")).unwrap_or_default();
        assert!(printed.is_empty(), "printed `{printed}` for {code}");
    }
    // Deleting from a temporary is ordinary code.
    assert_matches_for(
        "r = zeros(1, 3);",
        "t = 1:5; t(2) = []; r(k) = sum(t) + k;",
        "1:3",
        "r",
    );
}
