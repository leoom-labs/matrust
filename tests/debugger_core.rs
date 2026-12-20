//! Pause-core references (public documentation only; no MATLAB execution):
//! MathWorks dbstop: https://www.mathworks.com/help/matlab/ref/dbstop.html
//! MathWorks dbstep: https://www.mathworks.com/help/matlab/ref/dbstep.html
//! MathWorks dbquit: https://www.mathworks.com/help/matlab/ref/dbquit.html
//! MathWorks keyboard: https://www.mathworks.com/help/matlab/ref/keyboard.html
//! Octave: https://docs.octave.org/latest/Debug-Mode.html
//! Non-interactive and cancellation cases implement docs/steps/debugger.md Decisions.
use matrust::{Engine, HostIo};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::support::{Fixture, scalar};

#[test]
fn mathworks_dbstop_script_snaps_comment_and_preserves_output_order() {
    let mut f = Fixture::new(
        &[(
            "script.m",
            "disp('before');\n% comment\n\nx = 4;\ndisp('after');\n",
        )],
        &["dbcont"],
    );
    f.run("dbstop in script at 2; script");
    assert_eq!(scalar(&f.engine, "x"), 4.);
    assert_eq!(f.prompts(), 1);
    assert!(f.stops()[0].contains("In script"));
    assert!(f.text().contains("4   x = 4;"));
    let text = f.text();
    assert!(text.find("before").unwrap() < text.find("In script").unwrap());
    assert!(text.find("4   x").unwrap() < text.rfind("after").unwrap());
}

#[test]
fn octave_for_body_breakpoint_hits_every_iteration() {
    let mut f = Fixture::new(
        &[("loop.m", "x = 0;\nfor k = 1:3\n x = x + k;\nend\ny = x;\n")],
        &["dbcont", "dbcont", "dbcont"],
    );
    f.run("dbstop loop 3; loop");
    assert_eq!(scalar(&f.engine, "y"), 6.);
    assert_eq!(f.stops().len(), 3);
    assert_eq!(f.prompts(), 3);
}

#[test]
fn octave_slot_eligible_for_loop_still_stops_on_each_body_line() {
    let mut f = Fixture::new(
        &[("fast.m", "x = 0;\nfor k = 1:8\n x = x + k;\nend\n")],
        &["dbcont"; 8],
    );
    // The same scalar loop first runs with the slot path available.
    f.run("fast");
    assert_eq!(scalar(&f.engine, "x"), 36.);
    assert_eq!(f.prompts(), 0);
    f.run("dbstop fast 3; fast");
    assert_eq!(scalar(&f.engine, "x"), 36.);
    assert_eq!(f.stops().len(), 8);
    assert_eq!(f.prompts(), 8);
}

#[test]
fn octave_slot_eligible_while_loop_still_stops_in_the_body() {
    let mut f = Fixture::new(
        &[("fast.m", "x = 0;\nwhile x < 3\n x = x + 1;\nend\n")],
        &["dbcont"; 3],
    );
    f.run("dbstop fast 3; fast");
    assert_eq!(scalar(&f.engine, "x"), 3.);
    assert_eq!(f.prompts(), 3);
}

#[test]
fn mathworks_pause_reads_and_assigns_the_function_workspace() {
    let mut f = Fixture::new(
        &[
            (
                "script.m",
                "base = 99;\nresult = change(3);\nseen = base;\n",
            ),
            (
                "change.m",
                "function y = change(x)\nbase = x;\ny = base + 1;\nend\n",
            ),
        ],
        &["base", "base = 40;", "dbcont"],
    );
    f.run("dbstop in change at 3; script");
    assert_eq!(scalar(&f.engine, "result"), 41.);
    assert_eq!(scalar(&f.engine, "seen"), 99.);
    assert!(f.text().contains("base ="));
    assert!(f.text().lines().any(|s| s.trim() == "3"));
    assert_eq!(f.prompts(), 3);
    assert!(f.engine.diagnostic.is_none());
}

#[test]
fn mathworks_dbstep_twice_reaches_successive_lines() {
    let mut f = Fixture::new(
        &[("script.m", "x = 1;\nx = x + 1;\nx = x + 2;\ny = x;\n")],
        &["dbstep", "dbstep", "dbcont"],
    );
    f.run("dbstop script 2; script");
    let stops = f.stops();
    assert_eq!(stops.len(), 3);
    for (stop, line) in stops.iter().zip([2, 3, 4]) {
        assert!(stop.ends_with(&format!("at line {line}")), "{stop}");
    }
    assert_eq!(scalar(&f.engine, "y"), 4.);
}

#[test]
fn mathworks_dbstep_over_skips_breakpoints_in_called_functions() {
    // MathWorks: "skipping any breakpoints set in functions called by the current line."
    let mut f = Fixture::new(
        &[
            ("script.m", "x = 1;\ny = helper(x);\nz = y + 1;\n"),
            ("helper.m", "function y = helper(x)\ny = x + 10;\nend\n"),
        ],
        &["dbstep", "dbcont"],
    );
    f.run("dbstop script 2; dbstop helper 2; script");
    assert_eq!(f.stops().len(), 2);
    assert!(f.stops()[0].starts_with("In script"));
    assert!(f.stops()[1].starts_with("In script"));
    assert_eq!(scalar(&f.engine, "z"), 12.);
}

#[test]
fn mathworks_dbstep_two_stops_at_a_called_function_breakpoint() {
    let mut f = Fixture::new(
        &[
            ("script.m", "x = 1;\ny = helper(x);\nz = y + 1;\n"),
            ("helper.m", "function y = helper(x)\ny = x + 10;\nend\n"),
        ],
        &["dbstep 2", "dbcont"],
    );
    f.run("dbstop script 2; dbstop helper 2; script");
    assert_eq!(f.stops().len(), 2);
    assert!(f.stops()[0].starts_with("In script"));
    assert!(f.stops()[1].starts_with("In helper"));
    assert_eq!(scalar(&f.engine, "z"), 12.);
}

#[test]
fn octave_dbstep_returns_to_the_caller_when_a_function_ends() {
    let mut f = Fixture::new(
        &[
            (
                "script.m",
                "x = 1;\ny = helper(x);\nz = y + 1;\nafter = z;\n",
            ),
            ("helper.m", "function y = helper(x)\ny = x + 10;\nend\n"),
        ],
        &["dbstep", "dbstep", "dbcont"],
    );
    f.run("dbstop helper 2; script");
    let stops = f.stops();
    assert_eq!(stops.len(), 3);
    assert!(stops[0].starts_with("In helper"));
    assert!(stops[1].starts_with("In script") && stops[1].ends_with("at line 3"));
    assert!(stops[2].ends_with("at line 4"));
    assert_eq!(scalar(&f.engine, "after"), 12.);
}

#[test]
fn mathworks_dbquit_unwinds_three_functions_and_bypasses_catch_without_error() {
    let mut f = Fixture::new(
        &[
            (
                "script.m",
                "before = 7;\ntry\n result = first();\ncatch\n caught = 1;\nend\nlater = 1;\n",
            ),
            (
                "first.m",
                "function y = first()\ny = second();\ndisp('first continued');\nend\n",
            ),
            (
                "second.m",
                "function y = second()\ny = third();\ndisp('second continued');\nend\n",
            ),
            (
                "third.m",
                "function y = third()\ntry\n y = 5;\ncatch\n disp('caught quit');\nend\ndisp('third continued');\nend\n",
            ),
        ],
        &["dbquit"],
    );
    f.run("dbstop third 3; script; top_later = 1;");
    for name in ["result", "caught", "later", "top_later"] {
        assert!(!f.engine.variables.contains_key(name), "{name}");
    }
    assert_eq!(scalar(&f.engine, "before"), 7.);
    assert!(!f.text().contains("continued"));
    assert!(!f.text().contains("Error"));
    assert!(!f.text().contains("caught quit"));
    assert!(f.engine.diagnostic.is_none());
    assert!(f.engine.file_diagnostic.is_none());
    f.run("fresh = 42; n = numel(dbstack);");
    assert_eq!(scalar(&f.engine, "fresh"), 42.);
    assert_eq!(scalar(&f.engine, "n"), 0.);
}

#[test]
fn mathworks_keyboard_pauses_at_its_own_statement_and_dbcont_runs_the_next() {
    let mut f = Fixture::new(&[], &["x = 40;", "dbcont"]);
    f.run("x = 1;\nkeyboard\ny = x + 2;\n");
    assert_eq!(scalar(&f.engine, "y"), 42.);
    assert_eq!(f.stops().len(), 1);
    assert!(f.stops()[0].ends_with("at line 2"), "{:?}", f.stops());
    assert!(f.text().contains("2   keyboard"));
    assert_eq!(f.prompts(), 2);
}

#[test]
fn mathworks_keyboard_as_the_last_line_of_a_function_pauses_in_its_workspace() {
    let mut f = Fixture::new(
        &[
            ("script.m", "x = 100;\nr = tail(5);\n"),
            (
                "tail.m",
                "function y = tail(x)\ny = x * 2;\nkeyboard\nend\n",
            ),
        ],
        &["disp(x + y)", "y = 40;", "dbcont"],
    );
    f.run("script");
    let stops = f.stops();
    assert_eq!(stops.len(), 1);
    assert!(
        stops[0].starts_with("In tail") && stops[0].ends_with("at line 3"),
        "{stops:?}"
    );
    assert!(f.text().contains("3   keyboard"));
    // The function's x (5) and y (10), not the script's x (100).
    assert!(f.text().lines().any(|line| line.trim() == "15"));
    assert_eq!(f.prompts(), 3);
    assert_eq!(scalar(&f.engine, "r"), 40.);
    assert_eq!(scalar(&f.engine, "x"), 100.);
    assert!(!f.text().contains("Error"));
}

#[test]
fn mathworks_keyboard_as_the_last_line_of_a_script_pauses() {
    let mut f = Fixture::new(
        &[("script.m", "x = 1;\nkeyboard\n")],
        &["x = 7;", "dbcont", "w = 4;", "dbcont"],
    );
    f.run("script");
    assert_eq!(f.prompts(), 2);
    assert_eq!(f.stops().len(), 1);
    assert!(
        f.stops()[0].starts_with("In script") && f.stops()[0].ends_with("at line 2"),
        "{:?}",
        f.stops()
    );
    assert_eq!(scalar(&f.engine, "x"), 7.);
    // The same for unnamed Command Window text.
    f.run("w = 3;\nkeyboard");
    assert_eq!(f.prompts(), 4);
    assert_eq!(f.stops().len(), 2);
    assert!(f.stops()[1].ends_with("at line 2"), "{:?}", f.stops());
    assert_eq!(scalar(&f.engine, "w"), 4.);
}

#[test]
fn review_keyboard_in_a_slot_eligible_loop_pauses_every_iteration_without_error() {
    let mut f = Fixture::new(&[], &["dbcont"; 3]);
    f.run("for k=1:3; keyboard; end");
    assert_eq!(f.prompts(), 3);
    assert_eq!(f.stops().len(), 3);
    assert!(!f.text().contains("Error"), "{}", f.text());
    assert!(!f.text().contains("debugger:"), "{}", f.text());
    assert_eq!(scalar(&f.engine, "k"), 3.);
}

#[test]
fn review_dbstep_at_keyboard_arms_inside_a_running_slot_loop_and_stops_on_the_next_line() {
    let mut f = Fixture::new(
        &[(
            "loop.m",
            "x = 0;\nfor k = 1:3\n keyboard;\n x = x + k;\nend\n",
        )],
        &["dbstep", "x = 100;", "dbcont", "dbcont", "dbcont"],
    );
    f.run("loop");
    let stops = f.stops();
    assert_eq!(stops.len(), 4, "{stops:?}");
    for (stop, line) in stops.iter().zip([3, 4, 3, 3]) {
        assert!(stop.ends_with(&format!("at line {line}")), "{stops:?}");
    }
    assert_eq!(f.prompts(), 5);
    // The K>> assignment is the value the loop continues with: 100 + 1 + 2 + 3.
    assert_eq!(scalar(&f.engine, "x"), 106.);
    assert!(!f.text().contains("Error"), "{}", f.text());
}

#[test]
fn review_dbstep_in_a_callee_stops_at_the_next_line_of_the_callers_slot_loop() {
    let mut f = Fixture::new(
        &[
            (
                "script.m",
                "x = 0;\nfor k = 1:3\n x = x + helper(k);\n y = x;\nend\n",
            ),
            (
                "helper.m",
                "function r = helper(k)\nr = k;\nif k == 2\n keyboard\nend\nend\n",
            ),
        ],
        &["dbstep", "dbcont"],
    );
    f.run("script");
    let stops = f.stops();
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(
        stops[0].starts_with("In helper") && stops[0].ends_with("at line 4"),
        "{stops:?}"
    );
    assert!(
        stops[1].starts_with("In script") && stops[1].ends_with("at line 4"),
        "{stops:?}"
    );
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "y"), 6.);
    assert!(!f.text().contains("Error"), "{}", f.text());
}

#[test]
fn mathworks_dbstep_from_the_last_line_of_a_callee_never_stops_in_a_sibling_callee() {
    let a = ("a.m", "function r = a()\nr = 1;\nend\n");
    let b = ("b.m", "function r = b()\nr = 2;\nend\n");
    let mut f = Fixture::new(
        &[("script.m", "x = 1;\ny = a() + b();\nz = y + 1;\n"), a, b],
        &["dbstep", "dbcont"],
    );
    f.run("dbstop a 2; script");
    let stops = f.stops();
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(
        stops[0].starts_with("In a ") && stops[0].ends_with("at line 2"),
        "{stops:?}"
    );
    assert!(
        stops[1].starts_with("In script") && stops[1].ends_with("at line 3"),
        "{stops:?}"
    );
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "z"), 4.);
    // A second call of the same function on that line is a sibling too.
    let mut f = Fixture::new(
        &[("script.m", "y = a() + a();\nz = y + 1;\n"), a],
        &["dbstep", "dbcont"],
    );
    f.run("dbstop a 2; script");
    let stops = f.stops();
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(stops[0].starts_with("In a "), "{stops:?}");
    assert!(
        stops[1].starts_with("In script") && stops[1].ends_with("at line 2"),
        "{stops:?}"
    );
    assert_eq!(scalar(&f.engine, "z"), 3.);
}

#[test]
fn octave_bad_debug_command_keeps_the_pause_and_assignment_persists() {
    let mut f = Fixture::new(
        &[("script.m", "x = 2;\ny = x + 1;\n")],
        &["missing_name + 1", "1 +", "x = 41", "dbcont"],
    );
    f.run("dbstop script 2; script");
    assert_eq!(f.prompts(), 4);
    assert_eq!(scalar(&f.engine, "y"), 42.);
    assert_eq!(
        f.text()
            .lines()
            .filter(|line| line.starts_with("Error:"))
            .count(),
        2
    );
    assert!(f.text().contains("x ="));
    assert!(f.engine.diagnostic.is_none());
    assert!(f.engine.file_diagnostic.is_none());
}

#[test]
fn decisions_default_debug_read_does_not_use_normal_input_and_warns_once_per_run() {
    struct Batch;
    impl HostIo for Batch {
        fn read_line(&mut self, _: &str) -> Option<String> {
            panic!("batch must never block")
        }
    }
    let mut f = Fixture::new(
        &[(
            "script.m",
            "x = 0;\nfor k = 1:4\n x = x + 1;\n keyboard;\nend\n",
        )],
        &[],
    );
    f.engine.set_host_io(Some(Box::new(Batch)));
    f.run("dbstop script 3; script");
    // No pause location or source line: the warning is the only output.
    assert_eq!(f.text(), "Warning: non-interactive runs do not pause.");
    assert_eq!(scalar(&f.engine, "x"), 4.);
    f.run("script");
    assert_eq!(
        f.capture.lock().unwrap().lines,
        ["Warning: non-interactive runs do not pause."; 2]
    );
}

#[test]
fn review_end_of_input_after_k_commands_continues_without_the_non_interactive_warning() {
    let mut f = Fixture::new(
        &[("script.m", "x = 1;\ny = x + 1;\nz = y + 1;\n")],
        &["x = 41;"],
    );
    f.run("dbstop script 2; dbstop script 3; script");
    // One real command, then the end of input: the run continues and the
    // line 3 breakpoint does not stop it again.
    assert_eq!(f.prompts(), 2);
    assert_eq!(f.stops().len(), 1);
    assert_eq!(scalar(&f.engine, "y"), 42.);
    assert_eq!(scalar(&f.engine, "z"), 43.);
    assert!(!f.text().contains("Warning"), "{}", f.text());
    // A host that pauses but has no input left is still not "non-interactive".
    f.run("script");
    assert_eq!(f.prompts(), 3);
    assert_eq!(f.stops().len(), 2);
    assert!(!f.text().contains("Warning"), "{}", f.text());
}

#[test]
fn decisions_keyboard_without_any_host_warns_and_continues() {
    let mut engine = Engine::default();
    let out = engine
        .execute("keyboard;\nx = 42;\nkeyboard;\ny = 3;\n")
        .unwrap();
    assert_eq!(
        out.output
            .join("\n")
            .matches("Warning: non-interactive runs do not pause.")
            .count(),
        1
    );
    assert_eq!(scalar(&engine, "x"), 42.);
    assert_eq!(scalar(&engine, "y"), 3.);
}

#[test]
fn mathworks_dbclear_all_disarms_breakpoints_across_runs() {
    let mut f = Fixture::new(&[("script.m", "x = 1;\ny = x + 1;\n")], &["dbcont"]);
    f.run("dbstop script 2");
    f.run("script");
    assert_eq!(f.prompts(), 1);
    f.run("dbclear all; script");
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "y"), 2.);
}

#[test]
fn decisions_cancel_flag_during_debug_read_quits_silently_and_next_run_works() {
    struct Waiting {
        started: std::sync::mpsc::Sender<()>,
        cancel: Arc<AtomicBool>,
    }
    impl HostIo for Waiting {
        fn read_line(&mut self, _: &str) -> Option<String> {
            panic!("unexpected normal input")
        }
        fn supports_debug_pause(&self) -> bool {
            true
        }
        fn debug_read(&mut self, prompt: &str) -> Option<String> {
            assert_eq!(prompt, "K>> ");
            self.started.send(()).unwrap();
            while !self.cancel.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            None
        }
    }
    let mut f = Fixture::new(&[("script.m", "before = 1;\nafter = 2;\n")], &[]);
    let cancel = f.engine.cancellation();
    let (started, receiver) = std::sync::mpsc::channel();
    f.engine.set_host_io(Some(Box::new(Waiting {
        started,
        cancel: cancel.clone(),
    })));
    let worker = std::thread::spawn(move || {
        let result = f.engine.execute("dbstop script 2; script; later = 3;");
        (f, result)
    });
    let paused = receiver.recv_timeout(std::time::Duration::from_secs(5));
    cancel.store(true, Ordering::Relaxed);
    let (mut f, result) = worker.join().unwrap();
    paused.expect("engine must reach debug_read before cancellation");
    f.capture
        .lock()
        .unwrap()
        .lines
        .extend(result.unwrap().output);
    assert_eq!(scalar(&f.engine, "before"), 1.);
    assert!(!f.engine.variables.contains_key("after"));
    assert!(!f.engine.variables.contains_key("later"));
    assert!(!f.text().contains("Error"));
    assert!(!cancel.load(Ordering::Relaxed));
    f.run("fresh = 42;");
    assert_eq!(scalar(&f.engine, "fresh"), 42.);
}

#[test]
fn mathworks_debug_control_commands_outside_pause_report_debug_mode_error() {
    for name in ["dbcont", "dbstep", "dbquit"] {
        let error = Engine::default().execute(name).unwrap_err();
        assert!(error.contains("can only be used in debug mode"), "{error}");
    }
}

#[test]
fn mathworks_function_header_and_end_snap_forward_and_invalid_lines_are_rejected() {
    let mut f = Fixture::new(
        &[(
            "helper.m",
            "function y = helper()\n% comment\ny = 42;\nend\n",
        )],
        &["dbcont"],
    );
    f.run("dbstop helper 1; answer = helper();");
    assert_eq!(scalar(&f.engine, "answer"), 42.);
    assert!(f.text().contains("3   y = 42;"));
    for command in [
        "dbstop helper 4",
        "dbstop helper 0",
        "dbstop helper 1.5",
        "dbstep in",
    ] {
        assert!(
            f.engine.execute(command).is_err(),
            "accepted unsupported {command}"
        );
    }
}

#[test]
fn octave_if_header_is_one_stop_despite_repeated_control_hooks() {
    let mut f = Fixture::new(
        &[("script.m", "x = 1;\nif x == 1\n x = 2;\nend\ny = x;\n")],
        &["dbstep", "dbcont"],
    );
    f.run("dbstop script 2; script");
    assert_eq!(f.prompts(), 2);
    assert_eq!(f.stops().len(), 2);
    assert!(f.stops()[1].ends_with("at line 3"));
}

#[test]
fn mathworks_breakpoint_path_is_canonical_for_named_documents() {
    let mut f = Fixture::new(&[("script.m", "x = 1;\ny = x + 1;\n")], &["dbcont"]);
    let path = f.directory.path().join(".").join("script.m");
    let quoted = path.to_str().unwrap().replace('\'', "''");
    f.run(&format!("dbstop('{quoted}', 2)"));
    let out = f
        .engine
        .execute_document("x = 1;\ny = x + 1;\n", Path::new(&path))
        .unwrap();
    f.capture.lock().unwrap().lines.extend(out.output);
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "y"), 2.);
}

#[test]
fn octave_breakpoint_in_local_function_uses_the_same_file_and_frame_workspace() {
    let mut f = Fixture::new(
        &[(
            "script.m",
            "base = 99;\nresult = local(3);\nfunction y = local(x)\ny = x + 1;\nend\n",
        )],
        &["x = 41;", "dbcont"],
    );
    f.run("dbstop script 4; script");
    assert_eq!(scalar(&f.engine, "result"), 42.);
    assert_eq!(scalar(&f.engine, "base"), 99.);
    assert_eq!(f.prompts(), 2);
}

#[test]
fn mathworks_dbstack_keeps_the_paused_line_during_command_evaluation() {
    let mut f = Fixture::new(
        &[(
            "helper.m",
            "function y = helper(x)\nx = x + 1;\ny = x;\nend\n",
        )],
        &["s = dbstack; disp(s(1).line);", "dbcont"],
    );
    f.run("dbstop helper 3; answer = helper(4);");
    assert!(
        f.capture
            .lock()
            .unwrap()
            .lines
            .iter()
            .any(|line| line.trim() == "3")
    );
    assert_eq!(scalar(&f.engine, "answer"), 5.);
}

#[test]
fn octave_quit_in_a_compound_pause_command_stops_its_remaining_statements() {
    let mut f = Fixture::new(&[], &["try; dbquit; catch; x = 9; end; x = 10;"]);
    f.run("x = 1;\nkeyboard\nx = 2;\n");
    assert_eq!(scalar(&f.engine, "x"), 1.);
    assert!(!f.text().contains("Error"));
}

#[test]
fn mathworks_continue_in_a_compound_pause_command_skips_its_remaining_statements() {
    let mut f = Fixture::new(&[], &["try; dbcont; catch; x = 9; end; x = 10;"]);
    f.run("x = 1;\nkeyboard\ny = x;\n");
    assert_eq!(scalar(&f.engine, "y"), 1.);
    assert!(!f.text().contains("Error"));
}

#[test]
fn octave_repeated_calls_on_one_source_line_each_hit_the_function_breakpoint() {
    let mut f = Fixture::new(
        &[("helper.m", "function y = helper(x)\ny = x;\nend\n")],
        &["dbcont", "dbcont"],
    );
    f.run("dbstop helper 2; answer = helper(1) + helper(2);");
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "answer"), 3.);
}

#[test]
fn mathworks_named_function_document_uses_the_document_path_for_breakpoints() {
    let source = "function y = helper()\ny = 42;\nend\n";
    let mut f = Fixture::new(&[("helper.m", source)], &["dbcont"]);
    f.run("dbstop helper 2");
    let out = f
        .engine
        .execute_document(source, &f.directory.path().join("helper.m"))
        .unwrap();
    f.capture.lock().unwrap().lines.extend(out.output);
    assert_eq!(f.prompts(), 1);
}

#[test]
fn octave_switch_case_breakpoint_pauses_before_testing_the_case() {
    let mut f = Fixture::new(
        &[(
            "script.m",
            "x = 2;\nswitch x\ncase 1\n y = 1;\ncase 2\n y = 42;\nend\n",
        )],
        &["dbcont"],
    );
    f.run("dbstop script 5; script");
    assert_eq!(f.prompts(), 1);
    assert!(f.text().contains("5   case 2"));
    assert_eq!(scalar(&f.engine, "y"), 42.);
}

#[test]
fn debugger_builtins_have_session_names_and_help_pages() {
    for name in [
        "dbstop", "dbclear", "dbstatus", "dbcont", "dbquit", "dbstep", "keyboard",
    ] {
        assert!(matrust::session::FUNCTIONS.contains(&name));
        assert!(matrust::help::page(name).is_some(), "{name}");
    }
    // These help examples also run in tests/help_system.rs.
    for example in ["dbclear all", "keyboard; x = 1;"] {
        Engine::default().execute(example).unwrap();
    }
}
