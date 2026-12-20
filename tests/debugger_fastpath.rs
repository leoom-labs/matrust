//! Per-function debugger arming and slot-loop fast path tests.
//! Uses `Engine::slot_loop_runs` and `Engine::slot_loop_last_reject` to prove
//! whether the slot fast path was taken or rejected with `"eligible:debugger"`.
use crate::support::{Fixture, scalar};

#[test]
fn no_breakpoints_takes_slot_path() {
    let mut f = Fixture::new(
        &[(
            "fast_sum.m",
            "function s = fast_sum(n)\ns = 0;\nfor k = 1:n\n s = s + k;\nend\nend\n",
        )],
        &[],
    );
    let before = f.engine.slot_loop_runs();
    f.run("res = fast_sum(10);");
    assert_eq!(scalar(&f.engine, "res"), 55.);
    assert!(
        f.engine.slot_loop_runs() > before,
        "expected slot loop fast path with no breakpoints"
    );
    assert_eq!(f.engine.slot_loop_last_reject(), None);
    assert_eq!(f.prompts(), 0);
}

#[test]
fn unrelated_file_breakpoint_keeps_slot_path_and_stops_when_called() {
    let mut f = Fixture::new(
        &[
            (
                "fast_sum.m",
                "function s = fast_sum(n)\ns = 0;\nfor k = 1:n\n s = s + k;\nend\nend\n",
            ),
            (
                "unrelated.m",
                "function y = unrelated(x)\ny = x + 1;\nend\n",
            ),
        ],
        &["dbcont"],
    );
    f.run("dbstop in unrelated at 2");
    let before = f.engine.slot_loop_runs();
    f.run("res = fast_sum(10);");
    assert_eq!(scalar(&f.engine, "res"), 55.);
    assert!(
        f.engine.slot_loop_runs() > before,
        "expected fast_sum to take slot path despite breakpoint in unrelated.m"
    );
    assert_eq!(f.prompts(), 0);

    f.run("u = unrelated(41);");
    assert_eq!(scalar(&f.engine, "u"), 42.);
    assert_eq!(f.prompts(), 1);
    assert!(f.stops()[0].starts_with("In unrelated "), "{:?}", f.stops());
    assert!(f.stops()[0].ends_with("at line 2"), "{:?}", f.stops());
}

#[test]
fn local_function_breakpoint_keeps_primary_on_slot_path() {
    let mut f = Fixture::new(
        &[(
            "combo.m",
            "function s = combo(n)\ns = 0;\nfor k = 1:n\n s = s + k;\nend\nend\nfunction y = helper(x)\ny = x * 2;\nend\n",
        )],
        &[],
    );
    f.run("dbstop in combo>helper at 8");
    let before = f.engine.slot_loop_runs();
    f.run("res = combo(5);");
    assert_eq!(scalar(&f.engine, "res"), 15.);
    assert!(
        f.engine.slot_loop_runs() > before,
        "expected primary function without breakpoints to take slot path"
    );
    assert_eq!(f.prompts(), 0);
}

#[test]
fn own_function_breakpoint_uses_general_path_and_dbclear_all_restores_slot_path() {
    let mut f = Fixture::new(
        &[(
            "fast_sum.m",
            "function s = fast_sum(n)\ns = 0;\nfor k = 1:n\n s = s + k;\nend\nend\n",
        )],
        &["dbcont", "dbcont", "dbcont"],
    );
    f.run("dbstop in fast_sum at 4");
    let before = f.engine.slot_loop_runs();
    f.run("res = fast_sum(3);");
    assert_eq!(scalar(&f.engine, "res"), 6.);
    assert_eq!(
        f.engine.slot_loop_runs(),
        before,
        "expected general path when breakpoint is in loop's own function"
    );
    assert_eq!(f.engine.slot_loop_last_reject(), Some("eligible:debugger"));
    assert_eq!(f.prompts(), 3);

    f.run("dbclear all");
    let before_cleared = f.engine.slot_loop_runs();
    f.run("res2 = fast_sum(4);");
    assert_eq!(scalar(&f.engine, "res2"), 10.);
    assert!(
        f.engine.slot_loop_runs() > before_cleared,
        "expected slot path again after dbclear all"
    );
    assert_eq!(f.prompts(), 3);
}

#[test]
fn conditional_breakpoint_in_loop_body_stops_on_matching_iteration() {
    let mut f = Fixture::new(
        &[(
            "loop_cond.m",
            "function s = loop_cond(n)\ns = 0;\nfor k = 1:n\n s = s + k;\nend\nend\n",
        )],
        &["k", "dbcont"],
    );
    f.run("dbstop in loop_cond at 4 if k==3");
    let before = f.engine.slot_loop_runs();
    f.run("res = loop_cond(5);");
    assert_eq!(scalar(&f.engine, "res"), 15.);
    assert_eq!(f.engine.slot_loop_runs(), before);
    assert_eq!(f.engine.slot_loop_last_reject(), Some("eligible:debugger"));
    assert_eq!(f.prompts(), 2);
    assert!(f.text().lines().any(|l| l.trim() == "3"), "{}", f.text());
}

#[test]
fn dbstep_in_from_slot_eligible_loop_stops_in_callee() {
    let mut f = Fixture::new(
        &[
            (
                "caller_loop.m",
                "function s = caller_loop()\ns = 0;\nfor k = 1:2\n s = s + callee(k);\nend\nend\n",
            ),
            ("callee.m", "function y = callee(x)\ny = x + 10;\nend\n"),
        ],
        &["dbstep in", "dbclear all; dbcont"],
    );
    f.run("dbstop in caller_loop at 4");
    f.run("res = caller_loop();");
    assert_eq!(scalar(&f.engine, "res"), 23.);
    assert_eq!(f.prompts(), 2);
    let stops = f.stops();
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(stops[0].starts_with("In caller_loop ") && stops[0].ends_with("at line 4"));
    assert!(stops[1].starts_with("In callee ") && stops[1].ends_with("at line 2"));
}

#[test]
fn dbstop_if_naninf_rejects_slot_path_and_stops_on_nan_line() {
    let mut f = Fixture::new(
        &[(
            "nan_loop.m",
            "function s = nan_loop()\ns = 0;\nfor k = 1:3\n if k == 2\n  x = 0 / 0;\n else\n  x = k;\n end\n s = s + 1;\nend\nend\n",
        )],
        &["k", "dbclear if naninf; dbcont"],
    );
    f.run("dbstop if naninf");
    let before = f.engine.slot_loop_runs();
    f.run("res = nan_loop();");
    assert_eq!(scalar(&f.engine, "res"), 3.);
    assert_eq!(f.engine.slot_loop_runs(), before);
    assert_eq!(f.engine.slot_loop_last_reject(), Some("eligible:debugger"));
    assert_eq!(f.prompts(), 2);
    assert!(f.stops()[0].ends_with("at line 5"), "{:?}", f.stops());
    assert!(f.text().lines().any(|l| l.trim() == "2"), "{}", f.text());
}

#[test]
fn dbstop_if_error_inside_slot_loop_stops_on_error_line() {
    let mut f = Fixture::new(
        &[(
            "err_loop.m",
            "function s = err_loop()\ns = 0;\nfor k = 1:3\n s = s + k;\n if k == 2\n  error('Test:boom', 'boom');\n end\nend\nend\n",
        )],
        &["k", "dbcont"],
    );
    f.run("dbstop if error");
    let before = f.engine.slot_loop_runs();
    let err = f.engine.execute("err_loop()").unwrap_err();
    assert!(err.contains("boom"), "{err}");
    assert!(
        f.engine.slot_loop_runs() > before,
        "dbstop if error should still allow slot path"
    );
    assert_eq!(f.prompts(), 2);
    assert!(f.stops()[0].starts_with("In err_loop "), "{:?}", f.stops());
    assert!(f.stops()[0].ends_with("at line 6"), "{:?}", f.stops());
    assert!(f.text().lines().any(|l| l.trim() == "2"), "{}", f.text());
}

#[test]
fn breakpoint_set_at_k_prompt_for_current_frame_later_line_stops_there() {
    let mut f = Fixture::new(
        &[(
            "live_bp.m",
            "function y = live_bp(n)\nx = 1;\ns = 0;\nfor k = 1:n\n s = s + k;\nend\ny = x + s;\nend\n",
        )],
        &["dbstop in live_bp at 7", "dbcont", "dbcont"],
    );
    f.run("dbstop in live_bp at 2");
    f.run("res = live_bp(4);");
    assert_eq!(scalar(&f.engine, "res"), 11.);
    assert_eq!(f.prompts(), 3);
    let stops = f.stops();
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(stops[0].ends_with("at line 2"), "{stops:?}");
    assert!(stops[1].ends_with("at line 7"), "{stops:?}");
}

#[test]
fn nested_and_local_function_breakpoints_stop_and_reject_slot_path() {
    let mut f = Fixture::new(
        &[(
            "p.m",
            "function y = p()\ns = 0;\nfunction c()\nfor k = 1:3\ns = s + k;\nend\nend\nc();\ny = s + loc(2);\nend\nfunction z = loc(a)\nz = a * 10;\nend\n",
        )],
        &["dbcont", "dbcont", "dbcont", "dbcont"],
    );
    f.run("dbstop in p>c at 4");
    let before = f.engine.slot_loop_runs();
    f.run("res = p();");
    assert_eq!(scalar(&f.engine, "res"), 26.);
    assert_eq!(
        f.engine.slot_loop_runs(),
        before,
        "nested function with breakpoint must not take slot fast path"
    );
    assert_eq!(f.engine.slot_loop_last_reject(), Some("eligible:debugger"));
    assert_eq!(f.prompts(), 3);
    let stops = f.stops();
    assert!(stops.iter().all(|s| s.ends_with("at line 4")), "{stops:?}");

    f.run("dbclear all");
    f.run("dbstop in p>loc at 12");
    f.run("res2 = p();");
    assert_eq!(scalar(&f.engine, "res2"), 26.);
    assert_eq!(f.prompts(), 4);
    assert!(f.stops().last().is_some_and(|s| s.ends_with("at line 12")));
}
