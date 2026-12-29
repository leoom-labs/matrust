//! `dbtype` and `echo` tests (public documentation only; no MATLAB execution):
//! MathWorks dbtype: https://www.mathworks.com/help/matlab/ref/dbtype.html
//! MathWorks echo: https://www.mathworks.com/help/matlab/ref/echo.html
//! MathWorks keyboard: https://www.mathworks.com/help/matlab/ref/keyboard.html
//! Octave: https://docs.octave.org/latest/Debug-Mode.html
//! Non-interactive and fast-path cases implement docs/steps/debugger.md Decisions.
use matrust::{Engine, HostIo};

use crate::support::{Fixture, scalar};

#[test]
fn mathworks_dbtype_whole_file_single_line_and_range() {
    let mut f = Fixture::new(
        &[("sample.m", "x = 1;\n% comment\ny = x + 2;\ndisp(y);\n")],
        &[],
    );
    f.run("dbtype sample");
    assert_eq!(
        f.text(),
        "1     x = 1;\n2     % comment\n3     y = x + 2;\n4     disp(y);"
    );

    f.capture.lock().unwrap().lines.clear();
    f.run("dbtype('sample.m', '3')");
    assert_eq!(f.text(), "3     y = x + 2;");

    f.capture.lock().unwrap().lines.clear();
    f.run("dbtype sample 2:4");
    assert_eq!(
        f.text(),
        "2     % comment\n3     y = x + 2;\n4     disp(y);"
    );
}

#[test]
fn mathworks_dbtype_relative_absolute_and_search_path() {
    let sub = tempfile::Builder::new()
        .prefix(".dbtype-sub-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    let sub_file = sub.path().join("on_path.m");
    std::fs::write(&sub_file, "a = 10;\nb = 20;\n").unwrap();

    let mut f = Fixture::new(&[], &[]);
    let rel = f.directory.path().join("rel_dir");
    std::fs::create_dir(&rel).unwrap();
    std::fs::write(rel.join("inner.m"), "c = 30;\n").unwrap();

    f.run(&format!("addpath('{}')", sub.path().display()));
    f.run("dbtype on_path");
    assert_eq!(f.text(), "1     a = 10;\n2     b = 20;");

    f.capture.lock().unwrap().lines.clear();
    f.run("dbtype rel_dir/inner");
    assert_eq!(f.text(), "1     c = 30;");

    f.capture.lock().unwrap().lines.clear();
    f.run(&format!("dbtype '{}'", sub_file.display()));
    assert_eq!(f.text(), "1     a = 10;\n2     b = 20;");
}

#[test]
fn mathworks_dbtype_errors_missing_bad_range_and_past_end() {
    let mut f = Fixture::new(&[("tiny.m", "a = 1;\nb = 2;\n")], &[]);
    let err = f.engine.execute("dbtype nonexistent_file_xyz").unwrap_err();
    assert!(
        err.contains("File 'nonexistent_file_xyz' not found."),
        "{err}"
    );
    assert!(!err.contains("File file "), "{err}");

    let err = f.engine.execute("dbtype('')").unwrap_err();
    assert!(err.contains("Invalid file."), "{err}");
    assert!(!err.contains("Invalid file file"), "{err}");

    let err = f.engine.execute("dbtype tiny 3:2").unwrap_err();
    assert!(
        err.contains("exceeds end line") || err.contains("Invalid line range"),
        "{err}"
    );

    let err = f.engine.execute("dbtype tiny 0").unwrap_err();
    assert!(err.contains("positive integer"), "{err}");

    let err = f.engine.execute("dbtype tiny 2:5").unwrap_err();
    assert!(err.contains("past the end"), "{err}");

    let err = f.engine.execute("dbtype tiny 3").unwrap_err();
    assert!(err.contains("past the end"), "{err}");
}

#[test]
fn mathworks_dbtype_crlf_file_prints_clean_lines() {
    let mut f = Fixture::new(&[("crlf.m", "x = 1;\r\ny = 2;\r\nz = x + y;\r\n")], &[]);
    f.run("dbtype crlf");
    let text = f.text();
    assert!(!text.contains('\r'), "unexpected CR in output: {text:?}");
    assert_eq!(text, "1     x = 1;\n2     y = 2;\n3     z = x + y;");
}

#[test]
fn mathworks_dbtype_local_function_and_class_method_forms() {
    let mut f = Fixture::new(
        &[
            (
                "combo.m",
                "function y = combo(x)\ny = helper(x);\nend\n\nfunction z = helper(w)\nz = w * 2;\nend\n",
            ),
            (
                "Box.m",
                "classdef Box\nmethods\nfunction v = val(obj)\nv = 7;\nend\nend\nend\n",
            ),
        ],
        &[],
    );
    f.run("dbtype combo>helper");
    assert_eq!(
        f.text(),
        "5     function z = helper(w)\n6     z = w * 2;\n7     end"
    );

    f.capture.lock().unwrap().lines.clear();
    f.run("dbtype Box>val");
    assert_eq!(
        f.text(),
        "3     function v = val(obj)\n4     v = 7;\n5     end"
    );
}

#[test]
fn mathworks_dbtype_at_k_prompt() {
    let mut f = Fixture::new(
        &[("script.m", "x = 1;\ny = 2;\nz = x + y;\n")],
        &["dbtype script 1:2", "dbcont"],
    );
    f.run("dbstop in script at 2; script");
    assert_eq!(f.prompts(), 2);
    let text = f.text();
    assert!(text.contains("1     x = 1;\n2     y = 2;"), "{text}");
    assert_eq!(scalar(&f.engine, "z"), 3.);
}

#[test]
fn mathworks_echo_script_for_loop_off_and_toggle() {
    let mut f = Fixture::new(
        &[(
            "loop_script.m",
            "% header comment\ns = 0;\n\nfor k = 1:3\ns = s + k;\nend\ndisp(s);\n",
        )],
        &[],
    );
    f.run("echo on; loop_script");
    let text = f.text();
    // Comments and blank lines are not echoed.
    assert!(!text.contains("% header comment"), "{text}");
    // Loop body line is echoed once per iteration (3 times).
    assert_eq!(
        text.lines().filter(|l| *l == "s = s + k;").count(),
        3,
        "{text}"
    );
    // Output of disp(s) follows its echo.
    let echo_pos = text.rfind("disp(s);").unwrap();
    let out_pos = text.rfind("6").unwrap();
    assert!(echo_pos < out_pos, "{text}");

    // echo off stops echoing.
    f.capture.lock().unwrap().lines.clear();
    f.run("echo off; loop_script");
    let text = f.text();
    assert!(!text.contains("s = s + k;"), "{text}");
    assert!(text.contains("6"), "{text}");

    // Bare `echo` toggles script echoing back on, then off.
    f.capture.lock().unwrap().lines.clear();
    f.run("echo; loop_script");
    assert!(f.text().contains("s = s + k;"), "{}", f.text());

    f.capture.lock().unwrap().lines.clear();
    f.run("echo; loop_script");
    assert!(!f.text().contains("s = s + k;"), "{}", f.text());
}

#[test]
fn mathworks_echo_function_named_and_all() {
    let mut f = Fixture::new(
        &[
            (
                "outer_fn.m",
                "function y = outer_fn(x)\na = inner_fn(x);\ny = a + 1;\nend\n",
            ),
            ("inner_fn.m", "function r = inner_fn(v)\nr = v * 2;\nend\n"),
        ],
        &[],
    );
    // `echo on` only affects scripts, not functions.
    f.run("echo on; res = outer_fn(3);");
    assert_eq!(scalar(&f.engine, "res"), 7.);
    assert!(!f.text().contains("a = inner_fn(x);"));
    assert!(!f.text().contains("r = v * 2;"));

    // `echo outer_fn on` echoes outer_fn but not inner_fn.
    f.capture.lock().unwrap().lines.clear();
    f.run("echo outer_fn on; res = outer_fn(4);");
    assert_eq!(scalar(&f.engine, "res"), 9.);
    let text = f.text();
    assert!(text.contains("a = inner_fn(x);"), "{text}");
    assert!(text.contains("y = a + 1;"), "{text}");
    assert!(!text.contains("r = v * 2;"), "{text}");

    // `echo on all` echoes all functions; `echo off all` disables them.
    f.capture.lock().unwrap().lines.clear();
    f.run("echo('on', 'all'); res = outer_fn(5);");
    let text = f.text();
    assert!(text.contains("a = inner_fn(x);"), "{text}");
    assert!(text.contains("r = v * 2;"), "{text}");

    f.capture.lock().unwrap().lines.clear();
    f.run("echo off all; res = outer_fn(5);");
    let text = f.text();
    assert!(!text.contains("a = inner_fn(x);"), "{text}");
    assert!(!text.contains("r = v * 2;"), "{text}");
}

#[test]
fn slot_fastpath_echoing_loop_opts_out_while_non_echoing_stays_fast() {
    let mut f = Fixture::new(
        &[
            (
                "echo_sum.m",
                "function s = echo_sum(n)\ns = 0;\nfor k = 1:n\n s = s + k;\nend\nend\n",
            ),
            (
                "quiet_sum.m",
                "function s = quiet_sum(n)\ns = 0;\nfor k = 1:n\n s = s + k;\nend\nend\n",
            ),
        ],
        &[],
    );
    f.run("echo echo_sum on");
    let before_echo = f.engine.slot_loop_runs();
    f.run("r1 = echo_sum(4);");
    assert_eq!(scalar(&f.engine, "r1"), 10.);
    assert_eq!(f.engine.slot_loop_runs(), before_echo);
    assert_eq!(f.engine.slot_loop_last_reject(), Some("eligible:echo"));
    assert_eq!(
        f.text()
            .lines()
            .filter(|l| l.trim() == "s = s + k;")
            .count(),
        4
    );

    // Non-echoing function still takes the slot fast path, even with `echo on` for scripts.
    f.run("echo on");
    let before_quiet = f.engine.slot_loop_runs();
    f.run("r2 = quiet_sum(5);");
    assert_eq!(scalar(&f.engine, "r2"), 15.);
    assert!(
        f.engine.slot_loop_runs() > before_quiet,
        "expected non-echoing function to take slot fast path"
    );
}

#[test]
fn mathworks_echo_with_breakpoint_and_toggle_at_k_prompt() {
    let mut f = Fixture::new(
        &[("script.m", "x = 1;\ny = x + 1;\nz = y + 1;\n")],
        &["echo off", "dbcont"],
    );
    f.run("echo on; dbstop in script at 2; script");
    assert_eq!(f.prompts(), 2);
    assert_eq!(scalar(&f.engine, "z"), 3.);
    let text = f.text();
    assert!(text.contains("x = 1;"), "{text}");
    assert!(text.contains("y = x + 1;"), "{text}");
    assert!(text.contains("In script"), "{text}");
    // Line 3 was not echoed because `echo off` ran at K>> on line 2.
    assert!(!text.contains("z = y + 1;"), "{text}");
}

#[test]
fn decisions_echo_still_prints_and_keyboard_warns_once_in_batch() {
    struct BatchHost;
    impl HostIo for BatchHost {
        fn read_line(&mut self, _: &str) -> Option<String> {
            None
        }
        fn supports_debug_pause(&self) -> bool {
            false
        }
    }

    let directory = tempfile::Builder::new()
        .prefix(".debugger-batch-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    std::fs::write(
        directory.path().join("batch_script.m"),
        "x = 1;\nkeyboard;\ny = x + 1;\nkeyboard;\nz = y + 1;\n",
    )
    .unwrap();

    let mut engine = Engine::default();
    engine.set_current_folder(directory.path()).unwrap();
    engine.set_host_io(Some(Box::new(BatchHost)));
    let result = engine.execute("echo on; batch_script").unwrap();
    let warnings = result
        .output
        .iter()
        .filter(|l| l.as_str() == "Warning: non-interactive runs do not pause.")
        .count();
    assert_eq!(warnings, 1, "{:?}", result.output);
    assert!(
        result.output.iter().any(|l| l == "x = 1;"),
        "{:?}",
        result.output
    );
    assert!(
        result.output.iter().any(|l| l == "y = x + 1;"),
        "{:?}",
        result.output
    );
    assert!(
        result.output.iter().any(|l| l == "z = y + 1;"),
        "{:?}",
        result.output
    );
    assert_eq!(scalar(&engine, "z"), 3.);
}

#[test]
fn dbtype_and_echo_have_session_names_and_help_pages() {
    for name in ["dbtype", "echo"] {
        assert!(matrust::session::FUNCTIONS.contains(&name), "{name}");
        assert!(matrust::help::page(name).is_some(), "{name}");
    }
    Engine::default().execute("echo on; echo off").unwrap();
}
