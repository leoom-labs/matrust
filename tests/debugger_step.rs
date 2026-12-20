//! Public references, never MATLAB execution:
//! MathWorks dbstep: https://www.mathworks.com/help/matlab/ref/dbstep.html
//! MathWorks dbstop: https://www.mathworks.com/help/matlab/ref/dbstop.html
//! GNU Octave: https://docs.octave.org/latest/Debug-Mode.html
//! `decisions_` cases cover docs/steps/debugger.md and this piece's policies.
use matrust::Engine;

use crate::support::{Fixture, scalar};

fn stops(f: &Fixture, expected: &[(&str, usize)]) {
    let actual = f.stops();
    assert_eq!(actual.len(), expected.len(), "{}", f.text());
    for (stop, (name, line)) in actual.iter().zip(expected) {
        assert!(stop.starts_with(&format!("In {name} ")), "{actual:?}");
        assert!(stop.ends_with(&format!("at line {line}")), "{actual:?}");
    }
}

const LOOP: &str = "x=0;\nfor k=1:2\n x=x+k;\n y=x;\nend\nz=x;\n";

#[test]
fn octave_dbstep_counts_for_header_and_body_visits() {
    let mut f = Fixture::new(
        &[("loop.m", LOOP)],
        &[
            "dbstep", "dbstep", "dbstep", "dbstep", "dbstep", "dbstep", "dbcont",
        ],
    );
    f.run("dbstop loop 2; loop");
    stops(
        &f,
        &[
            ("loop", 2),
            ("loop", 3),
            ("loop", 4),
            ("loop", 2),
            ("loop", 3),
            ("loop", 4),
            ("loop", 6),
        ],
    );
    assert_eq!(f.prompts(), 7);
    assert_eq!(scalar(&f.engine, "z"), 3.);
}

#[test]
fn mathworks_dbstep_three_counts_executable_lines_and_both_syntaxes() {
    for command in ["dbstep 3", "dbstep(3)", "dbstep('3')", "dbstep(uint8(3))"] {
        let mut f = Fixture::new(
            &[("script.m", "x=1;\n% not executable\nx=x+1;\nx=x+1;\ny=x;\n")],
            &[command, "dbcont"],
        );
        f.run("dbstop script 1; script");
        stops(&f, &[("script", 1), ("script", 5)]);
        assert_eq!(f.prompts(), 2);
        assert_eq!(scalar(&f.engine, "y"), 3.);
    }
}

#[test]
fn octave_dbstep_three_matches_three_single_steps_across_a_loop_iteration() {
    let mut f = Fixture::new(&[("loop.m", LOOP)], &["dbstep 3", "dbclear loop; dbcont"]);
    f.run("dbstop loop 3; loop");
    stops(&f, &[("loop", 3), ("loop", 3)]);
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "z"), 3.);
}

#[test]
fn octave_step_in_and_out_across_three_frames_in_command_and_function_syntax() {
    let mut f = Fixture::new(
        &[
            ("script.m", "x=1;\nr=first(x);\nafter=r;\n"),
            (
                "first.m",
                "function y=first(x)\ny=second(x);\ny=y+2;\nend\n",
            ),
            ("second.m", "function y=second(x)\ny=x+10;\ny=y+1;\nend\n"),
        ],
        &[
            "dbstep in",
            "dbstep('in')",
            "dbstep out",
            "dbstep('out')",
            "dbcont",
        ],
    );
    f.run("dbstop script 2; script");
    stops(
        &f,
        &[
            ("script", 2),
            ("first", 2),
            ("second", 2),
            ("first", 3),
            ("script", 3),
        ],
    );
    assert_eq!(f.prompts(), 5);
    assert_eq!(scalar(&f.engine, "after"), 14.);
}

#[test]
fn octave_step_out_at_top_frame_is_continue() {
    let mut f = Fixture::new(
        &[("script.m", "keyboard\nx=1;\ny=x+1;\n")],
        &["dbstep out", "dbstep('out')"],
    );
    f.run("script");
    stops(&f, &[("script", 1)]);
    f.run("keyboard\nx=40;\ny=x+2;");
    stops(&f, &[("script", 1), ("Command Window", 1)]);
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "y"), 42.);
}

#[test]
fn mathworks_step_in_without_a_user_call_is_step_over() {
    let mut f = Fixture::new(
        &[("script.m", "x=sin(0);\ny=x+2;\nz=y+1;\n")],
        &["dbstep('in')", "dbstep in", "dbcont"],
    );
    f.run("dbstop script 1; script");
    stops(&f, &[("script", 1), ("script", 2), ("script", 3)]);
    assert_eq!(f.prompts(), 3);
    assert_eq!(scalar(&f.engine, "z"), 3.);
}

#[test]
fn octave_step_in_enters_a_called_script() {
    let mut f = Fixture::new(
        &[
            ("script.m", "child;\ny=x+1;\n"),
            ("child.m", "% header\nx=41;\n"),
        ],
        &["dbstep in", "dbstep out", "dbcont"],
    );
    f.run("dbstop script 1; script");
    stops(&f, &[("script", 1), ("child", 2), ("script", 2)]);
    assert_eq!(scalar(&f.engine, "y"), 42.);
}

#[test]
fn mathworks_count_honors_conditional_callee_breakpoints_and_ends_the_step() {
    for command in ["dbstep 1", "dbstep 2", "dbstep 3", "dbstep(1)"] {
        let mut f = Fixture::new(
            &[
                ("script.m", "r=helper(1);\nafter=r;\nlast=after;\n"),
                ("helper.m", "function y=helper(x)\ny=x;\ny=y+1;\nend\n"),
            ],
            &[command, "dbcont"],
        );
        f.run("dbstop script 1; dbstop helper 2 if x == 0; dbstop helper 3 if x == 1; script");
        stops(&f, &[("script", 1), ("helper", 3)]);
        assert_eq!(f.prompts(), 2);
        assert_eq!(scalar(&f.engine, "last"), 2.);
    }
}

#[test]
fn mathworks_step_out_honors_a_deeper_conditional_breakpoint() {
    let mut f = Fixture::new(
        &[
            ("script.m", "r=first();\nafter=r;\n"),
            ("first.m", "function y=first()\ny=second(1);\ny=y+2;\nend\n"),
            ("second.m", "function y=second(x)\ny=x;\ny=y+1;\nend\n"),
        ],
        &["dbstep out", "dbcont"],
    );
    f.run("dbstop first 2; dbstop second 2 if x == 0; dbstop second 3 if x == 1; script");
    stops(&f, &[("first", 2), ("second", 3)]);
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "after"), 4.);
}

#[test]
fn mathworks_count_stops_early_at_a_breakpoint_in_its_own_frame() {
    let mut f = Fixture::new(
        &[("script.m", "x=1;\nx=x+1;\nx=x+1;\ny=x;\n")],
        &["dbstep 3", "dbcont"],
    );
    f.run("dbstop script 1; dbstop script 2 if x == 0; dbstop script 3 if x == 2; script");
    stops(&f, &[("script", 1), ("script", 3)]);
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "y"), 3.);
}

#[test]
fn octave_count_skips_called_lines_and_follows_returns_without_entering_siblings() {
    let mut f = Fixture::new(
        &[
            ("script.m", "r=a()+a();\nx=r;\ny=x;\nz=y;\n"),
            ("a.m", "function y=a()\ny=1;\nend\n"),
        ],
        &["dbclear a; dbstep(3)", "dbcont"],
    );
    f.run("dbstop a 2; script");
    stops(&f, &[("a", 2), ("script", 4)]);
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "z"), 2.);
}

#[test]
fn mathworks_invalid_counts_and_modes_keep_the_debug_pause() {
    let bad = [
        "dbstep 0",
        "dbstep -1",
        "dbstep('x')",
        "dbstep(1.5)",
        "dbstep(NaN)",
        "dbstep(Inf)",
        "dbstep([])",
        "dbstep([1 2])",
        "dbstep('in',2)",
    ];
    let mut commands = bad.to_vec();
    commands.extend(["dbstep", "dbcont"]);
    let mut f = Fixture::new(&[("script.m", "x=1;\ny=x+1;\n")], &commands);
    f.run("dbstop script 1; script");
    stops(&f, &[("script", 1), ("script", 2)]);
    assert_eq!(f.prompts(), bad.len() + 2);
    assert_eq!(
        f.text()
            .lines()
            .filter(|line| line.starts_with("Error:"))
            .count(),
        bad.len()
    );
    assert!(
        f.text().contains("positive integer line count"),
        "{}",
        f.text()
    );
    assert!(f.text().contains("at most one argument"), "{}", f.text());
    assert_eq!(scalar(&f.engine, "y"), 2.);
}

#[test]
fn mathworks_all_dbstep_forms_outside_debug_mode_keep_the_existing_error() {
    for command in [
        "dbstep",
        "dbstep 3",
        "dbstep in",
        "dbstep out",
        "dbstep('in')",
        "dbstep('out')",
    ] {
        let error = Engine::default().execute(command).unwrap_err();
        assert!(
            error.contains("The DBSTEP command can only be used in debug mode."),
            "{error}"
        );
    }
}

#[test]
fn decisions_serial_parfor_suppresses_body_breakpoints_steps_and_keyboard() {
    // keyboard makes the ordinary form ineligible for workers; the explicit
    // zero-worker form also exercises the serial-only path without a pool.
    for header in ["parfor k=1:2", "parfor (k=1:2,0)"] {
        let source = format!("s=0;\n{header}\n s=s+k;\n keyboard\nend\nafter=s;\n");
        let mut f = Fixture::new(&[("script.m", &source)], &["dbstep", "dbcont"]);
        f.run("dbstop script 2; dbstop script 3; dbstop script 4; script");
        stops(&f, &[("script", 2), ("script", 6)]);
        assert_eq!(f.prompts(), 2);
        assert_eq!(scalar(&f.engine, "after"), 3.);
        assert!(!f.text().contains("non-interactive"), "{}", f.text());
    }
}

#[test]
fn decisions_serial_parfor_suppresses_callees_and_restores_on_error() {
    let mut f = Fixture::new(
        &[("helper.m", "function y=helper(x)\nkeyboard\ny=x;\nend\n")],
        &["dbcont"],
    );
    f.run("dbstop helper 3; parfor (k=1:2,0); a(k)=helper(k); end");
    assert_eq!(f.prompts(), 0);
    f.run("try\n parfor (k=1:2,0)\n  error('stop');\n end\ncatch\nend\nkeyboard\nafter=42;");
    stops(&f, &[("Command Window", 7)]);
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "after"), 42.);
}

#[test]
fn decisions_evalc_never_captures_a_debugger_location_or_prompt() {
    let mut f = Fixture::new(
        &[(
            "helper.m",
            "function y=helper()\ndisp('inside');\nkeyboard\ny=42;\nend\n",
        )],
        &["dbcont"],
    );
    f.run("dbstop helper 2; text=evalc('helper();');\nkeyboard\nsafe=isempty(strfind(text,'K>>')) && isempty(strfind(text,'In helper'));\nkept=~isempty(strfind(text,'inside'));\n");
    stops(&f, &[("Command Window", 2)]);
    assert_eq!(f.prompts(), 1);
    assert!(
        f.engine
            .array("safe")
            .unwrap()
            .scalar(0, 0)
            .unwrap()
            .into_real()
            .unwrap()
            != 0.
    );
    assert!(
        f.engine
            .array("kept")
            .unwrap()
            .scalar(0, 0)
            .unwrap()
            .into_real()
            .unwrap()
            != 0.
    );
}

#[test]
fn decisions_evalc_suppression_nests_and_restores_after_errors() {
    let mut f = Fixture::new(&[], &["dbcont"]);
    f.run("text=evalc('inner=evalc(''keyboard''); keyboard');\ntry\n evalc('error(''bad'')');\ncatch\nend\nkeyboard\nafter=42;");
    stops(&f, &[("Command Window", 6)]);
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "after"), 42.);
}

#[test]
fn decisions_evalc_suppresses_enabled_events_in_called_functions() {
    let mut f = Fixture::new(
        &[(
            "helper.m",
            "function y=helper()\nwarning('Example:capture','inside');\ny=1/0;\ntry\n error('Example:capture','caught');\ncatch\n y=42;\nend\nend\n",
        )],
        &["dbcont"],
    );
    f.run("dbstop if warning; dbstop if naninf; dbstop if caught error; text=evalc('helper();');\nkeyboard\nafter=42;");
    stops(&f, &[("Command Window", 2)]);
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "after"), 42.);
}

#[test]
fn decisions_selection_stops_show_the_full_document_line_with_crlf_and_unicode() {
    let source = "% αβ\r\nnever=missing_selection_sentinel;\r\nx=1;\r\nkeyboard\r\ny=x+1;\r\n";
    let start = source.find("x=1;").unwrap();
    let mut f = Fixture::new(&[], &["dbstep", "dbcont", "dbcont"]);
    let result = f
        .engine
        .execute_selection(source, start..source.len())
        .unwrap();
    f.capture.lock().unwrap().lines.extend(result.output);
    stops(&f, &[("Command Window", 4), ("Command Window", 5)]);
    assert!(f.text().contains("4   keyboard"), "{}", f.text());
    assert!(f.text().contains("5   y=x+1;"), "{}", f.text());
    assert!(!f.engine.variables.contains_key("never"));
    assert_eq!(scalar(&f.engine, "y"), 2.);
    f.run("x=2;\nkeyboard");
    assert!(f.text().contains("2   keyboard"), "{}", f.text());
    assert_eq!(f.prompts(), 3);
}

#[test]
fn decisions_selection_local_function_source_does_not_add_the_selection_offset() {
    let source = "% prefix\nnever=missing_selection_sentinel;\nr=helper();\nfunction y=helper()\nkeyboard\ny=42;\nend\n";
    let start = source.find("r=helper();").unwrap();
    let mut f = Fixture::new(&[], &["dbstep", "dbcont"]);
    let result = f
        .engine
        .execute_selection(source, start..start + "r=helper();".len())
        .unwrap();
    f.capture.lock().unwrap().lines.extend(result.output);
    stops(&f, &[("helper", 5), ("helper", 6)]);
    assert!(f.text().contains("5   keyboard"), "{}", f.text());
    assert!(f.text().contains("6   y=42;"), "{}", f.text());
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "r"), 42.);
}

#[test]
fn mathworks_warning_and_naninf_events_interrupt_steps_and_dbstep_starts_there() {
    for (event, statement) in [
        ("warning", "warning('Example:step','hello');"),
        ("naninf", "y=1/0;"),
    ] {
        for command in ["dbstep", "dbstep 3"] {
            let helper = format!("function y=helper()\ny=1;\n{statement}\ny=42;\nend\n");
            let mut f = Fixture::new(
                &[
                    ("script.m", "r=helper();\nafter=r;\n"),
                    ("helper.m", &helper),
                ],
                &[command, "dbstep", "dbcont"],
            );
            f.run(&format!("dbstop script 1; dbstop if {event}; script"));
            stops(&f, &[("script", 1), ("helper", 3), ("helper", 4)]);
            assert_eq!(f.prompts(), 3);
            assert_eq!(scalar(&f.engine, "after"), 42.);
        }
    }
}

#[test]
fn mathworks_caught_error_interrupts_step_out_and_dbstep_reaches_the_handler() {
    let mut f = Fixture::new(
        &[
            ("script.m", "r=helper();\nafter=r;\n"),
            (
                "helper.m",
                "function y=helper()\ntry\n error('Example:step','bad');\ncatch\n y=42;\nend\nend\n",
            ),
        ],
        &["dbstep out", "dbstep", "dbcont"],
    );
    f.run("dbstop helper 2; dbstop if caught error; script");
    stops(&f, &[("helper", 2), ("helper", 3), ("helper", 5)]);
    assert_eq!(f.prompts(), 3);
    assert_eq!(scalar(&f.engine, "after"), 42.);
}

#[test]
fn mathworks_uncaught_error_during_a_step_keeps_its_original_failure() {
    let mut f = Fixture::new(
        &[
            ("script.m", "r=helper();\nafter=r;\n"),
            (
                "helper.m",
                "function y=helper()\nerror('Example:step','bad');\ny=0;\nend\n",
            ),
        ],
        &["dbstep", "dbstep"],
    );
    f.run("dbstop script 1; dbstop if error");
    let error = f.engine.execute("script").unwrap_err();
    assert!(error.contains("bad"), "{error}");
    stops(&f, &[("script", 1), ("helper", 2)]);
    assert_eq!(f.prompts(), 2);
    assert!(!f.engine.variables.contains_key("after"));
}

#[test]
fn mathworks_dbstep_help_lists_every_supported_form_and_breakpoint_policy() {
    let page = matrust::help::page("dbstep").unwrap();
    for form in [
        "dbstep N",
        "dbstep in",
        "dbstep out",
        "dbstep(N)",
        "dbstep('in')",
        "dbstep('out')",
    ] {
        assert!(page.contains(form), "{page}");
    }
    assert!(page.contains("Plain dbstep skips breakpoints in called functions"));
    assert!(page.contains("including explicit dbstep 1"));
}
