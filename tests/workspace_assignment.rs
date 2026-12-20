use matrust::engine::{Limits, ws_bytes_hint_reset_stats, ws_bytes_hint_stats};
use matrust::{Array, Engine, LogicalMatrix, Matrix};
use std::sync::atomic::Ordering;

#[test]
fn single_assignments_account_exact_typed_bytes_and_preserve_rejected_targets() {
    let mut e = Engine::default();
    let payload = LogicalMatrix::filled(1, 16 * 1024 * 1024, false, &e.cancellation()).unwrap();
    e.merge_workspace(
        (0..16)
            .map(|i| (format!("L{i}"), Array::Logical(payload.clone())))
            .collect(),
    )
    .unwrap();
    assert_eq!(e.workspace_bytes(), 256 * 1024 * 1024);
    let original = e.logical_variables["L0"].data().as_ptr();
    assert!(e.execute("X=1;").unwrap_err().contains("256 MiB"));
    assert!(!e.variables.contains_key("X"));
    assert_eq!(e.logical_variables["L0"].data().as_ptr(), original);

    e.execute("L0=false;").unwrap();
    assert!(
        e.execute("X=ones(1,2097152);")
            .unwrap_err()
            .contains("256 MiB")
    );
    assert!(!e.variables.contains_key("X"));
    e.execute("X=zeros(1,2097151);").unwrap();
    let pointer = e.variables["X"].data().as_ptr();
    e.execute("X=X;L0=1;").unwrap();
    assert_eq!(e.variables["X"].data().as_ptr(), pointer);
    assert!(!e.logical_variables.contains_key("L0"));
    assert_eq!(e.workspace_bytes(), 256 * 1024 * 1024);
    assert!(e.execute("7").unwrap_err().contains("256 MiB"));
    assert!(!e.variables.contains_key("ans"));
    assert!(e.failed_output.output.is_empty());
    e.execute("L0=true;").unwrap();
    assert!(e.execute("ans=7;").unwrap_err().contains("256 MiB"));
    let output = e.execute("L0=[];7").unwrap();
    assert_eq!(e.workspace_bytes(), 256 * 1024 * 1024);
    assert_eq!(e.variables["ans"].data(), &[7.]);
    assert!(output.output[0].starts_with("\nans ="));
}

#[test]
fn direct_workspace_changes_are_counted_and_type_replacement_preserves_aliases() {
    let mut e = Engine::default();
    e.execute("A=[1 2];B=A;").unwrap();
    let snapshot = e.variables["A"].clone();
    e.execute("A=true;A=A;A=[3 4];").unwrap();
    assert_eq!(snapshot.data(), &[1., 2.]);
    assert_eq!(e.variables["B"].data().as_ptr(), snapshot.data().as_ptr());
    assert_eq!(e.variables["A"].data(), &[3., 4.]);
    assert!(!e.logical_variables.contains_key("A"));

    // Library callers can change either public map between execute calls.
    let empty = Matrix::filled(0, 0, 0.).unwrap();
    for i in 0..9998 {
        e.variables.insert(format!("v{i}"), empty.clone());
    }
    assert!(e.execute("extra=1;").unwrap_err().contains("10000"));
    e.execute("A=false;").unwrap();
    assert_eq!(e.variables.len() + e.logical_variables.len(), 10000);
    e.variables.remove("v0");
    e.execute("extra=1;").unwrap();
    e.cancellation().store(true, Ordering::Relaxed);
    assert!(e.execute("A=42;").unwrap_err().contains("cancelled"));
    assert_eq!(e.logical_variables["A"].data(), &[0]);
}

#[test]
fn single_output_failures_and_output_budget_keep_prior_assignment_semantics() {
    let mut e = Engine::default();
    e.execute("A=7;").unwrap();
    e.execute("A=\"text\";").unwrap();
    assert_eq!(e.array("A").unwrap().class(), "string");
    assert_eq!(e.array("A").unwrap().preview(1), "\"text\"");
    e.execute("A=7;").unwrap();
    assert!(
        e.execute("A=disp(3);")
            .unwrap_err()
            .contains("does not return")
    );
    assert_eq!(e.variables["A"].data(), &[7.]);
    assert_eq!(e.failed_output.output.len(), 1);
    let error = e.execute("for k=1:2001;A=k\nend").unwrap_err();
    assert!(error.contains("output"));
    assert_eq!(e.failed_output.output.len(), 2000);
    assert_eq!(e.variables["A"].data(), &[2001.]);
}

#[test]
fn scalar_loop_10000_writes_into_20_variables_matches_exact_workspace() {
    let mut e = Engine::default();
    let mut script = String::new();
    for i in 0..20 {
        script.push_str(&format!("v{i}=0;\n"));
    }
    script.push_str("for k=1:500\n");
    for i in 0..20 {
        script.push_str(&format!("  v{i}=k+{i};\n"));
    }
    script.push_str("end\n");
    e.execute(&script).unwrap();
    assert_eq!(e.workspace_count(), 21);
    assert_eq!(e.workspace_bytes(), 21 * 8);
    assert_eq!(e.variables["k"].data(), &[500.]);
    for i in 0..20 {
        assert_eq!(e.variables[&format!("v{i}")].data(), &[(500 + i) as f64]);
    }
}

#[test]
fn memory_limit_fires_at_same_assignment_when_filling_with_1mib_arrays() {
    let mut hinted = Engine::default();
    let mut script = String::from("chunk=zeros(1,131072);\n");
    for i in 1..=260 {
        script.push_str(&format!("a{i}=chunk;\n"));
    }
    let hinted_err = hinted.execute(&script).unwrap_err();

    let mut fresh = Engine::default();
    fresh.execute("chunk=zeros(1,131072);").unwrap();
    let mut fresh_err = None;
    for i in 1..=260 {
        if let Err(err) = fresh.execute(&format!("a{i}=chunk;")) {
            fresh_err = Some(err);
            break;
        }
    }
    let fresh_err = fresh_err.expect("expected 256 MiB workspace limit error");
    fn strip_loc(s: &str) -> &str {
        s.split_once(": ").map_or(s, |(_, msg)| msg)
    }
    assert_eq!(strip_loc(&hinted_err), strip_loc(&fresh_err));
    assert_eq!(
        hinted_err,
        "Line 257, column 1: Workspace exceeds its 256 MiB logical storage limit; use clear"
    );
    assert_eq!(hinted.workspace_count(), 256);
    assert_eq!(hinted.workspace_count(), fresh.workspace_count());
    assert_eq!(hinted.workspace_bytes(), 256 * 1024 * 1024);
    assert_eq!(hinted.workspace_bytes(), fresh.workspace_bytes());
}

#[test]
fn write_after_clear_and_after_big_local_function_return_checked_exactly() {
    let limits = Limits {
        evaluation_units: None,
        ..Limits::browser()
    };

    let mut after_clear = Engine::with_limits(limits);
    after_clear
        .execute(
            "t1=zeros(1,10485760);\n\
             t2=zeros(1,10485760);\n\
             clear;\n\
             after=zeros(1,16777216);",
        )
        .unwrap();
    assert_eq!(after_clear.workspace_count(), 1);
    assert_eq!(after_clear.workspace_bytes(), 128 * 1024 * 1024);

    let mut after_fn = Engine::with_limits(limits);
    after_fn
        .execute_script(
            "big_local();\n\
             after=zeros(1,16777216);\n\
             function big_local()\n\
               t1=zeros(1,10485760);\n\
               t2=zeros(1,10485760);\n\
             end\n",
        )
        .unwrap();
    assert_eq!(after_fn.workspace_count(), 1);
    assert_eq!(after_fn.workspace_bytes(), 128 * 1024 * 1024);
}

#[test]
fn ws_bytes_hint_1e5_loop_walk_counts() {
    let mut e1 = Engine::default();
    ws_bytes_hint_reset_stats();
    e1.execute("for k=1:1e5, a=k; b=a+1; end").unwrap();
    let (exact_scalar, skipped_scalar) = ws_bytes_hint_stats();
    assert_eq!(e1.variables["a"].data(), &[1e5]);
    assert_eq!(e1.variables["b"].data(), &[1e5 + 1.]);

    let mut e2 = Engine::default();
    ws_bytes_hint_reset_stats();
    e2.execute("for k=1:1e5, a=[k,k]; b=a+1; end").unwrap();
    let (exact_arr, skipped_arr) = ws_bytes_hint_stats();
    assert_eq!(e2.variables["a"].data(), &[1e5, 1e5]);
    assert_eq!(e2.variables["b"].data(), &[1e5 + 1., 1e5 + 1.]);
    assert!(
        skipped_arr > exact_arr * 30,
        "expected hint to skip >30x exact walks, got exact={exact_arr}, skipped={skipped_arr}"
    );
    eprintln!(
        "WS_HINT_STATS scalar_1e5=(exact={exact_scalar}, skipped={skipped_scalar}) array_1e5=(exact={exact_arr}, skipped={skipped_arr})"
    );
}

#[test]
fn in_place_linear_growth_is_recorded_for_later_admission() {
    // `a(31457280)=1` grows `a` in place to 240 MiB; a following 32 MiB
    // assignment must exceed the 256 MiB limit exactly as a fresh recount does.
    let mut hinted = Engine::default();
    let hinted_err = hinted
        .execute("a=0; a(31457280)=1; b=zeros(1,4194304);")
        .unwrap_err();
    let mut fresh = Engine::default();
    fresh.execute("a=0;").unwrap();
    fresh.execute("a(31457280)=1;").unwrap();
    let fresh_err = fresh.execute("b=zeros(1,4194304);").unwrap_err();
    fn strip_loc(s: &str) -> &str {
        s.split_once(": ").map_or(s, |(_, msg)| msg)
    }
    assert_eq!(
        strip_loc(&hinted_err),
        "Workspace exceeds its 256 MiB logical storage limit; use clear"
    );
    assert_eq!(strip_loc(&hinted_err), strip_loc(&fresh_err));
    assert!(!hinted.variables.contains_key("b"));
    assert_eq!(hinted.workspace_bytes(), 240 * 1024 * 1024);
    assert_eq!(hinted.workspace_bytes(), fresh.workspace_bytes());
}
