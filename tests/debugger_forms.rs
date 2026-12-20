//! References: public documentation only; never MATLAB execution.
//! MathWorks dbstop: https://www.mathworks.com/help/matlab/ref/dbstop.html
//! MathWorks dbclear: https://www.mathworks.com/help/matlab/ref/dbclear.html
//! MathWorks dbstatus: https://www.mathworks.com/help/matlab/ref/dbstatus.html
//! Octave breakpoints: https://docs.octave.org/latest/Breakpoints.html
//! Lexer and unwind regressions also follow docs/steps/debugger.md Decisions.
use crate::support::{Fixture, scalar};
use matrust::{Array, Engine};

const SCRIPT: (&str, &str) = ("script.m", "% header\nx = 1;\ny = x + 1;\nz = y + 1;\n");
const LOCAL: (&str, &str) = (
    "outer.m",
    "function y = outer(x)\ny = local(x);\nend\nfunction y = local(x)\n% local header\ny = x + 1;\ny = y + 1;\nend\n",
);

#[test]
fn mathworks_dbstop_first_line_command_and_function_forms_hit() {
    for command in [
        "dbstop in script",
        "dbstop('in','script')",
        "dbstop('script')",
    ] {
        let mut f = Fixture::new(&[SCRIPT], &["dbcont"]);
        f.run(command);
        f.run("script");
        assert_eq!(f.prompts(), 1, "{command}: {}", f.text());
        assert!(f.stops()[0].ends_with("at line 2"));
        assert!(f.text().contains("2   x = 1;"));
    }
}

#[test]
fn mathworks_dbstop_explicit_line_forms_and_function_scalar_hit() {
    for command in [
        "dbstop in script at 3",
        "dbstop('in','script','at','3')",
        "dbstop('script',3)",
        "dbstop script 3",
    ] {
        let mut f = Fixture::new(&[SCRIPT], &["dbcont"]);
        f.run(command);
        f.run("script");
        assert_eq!(f.prompts(), 1, "{command}");
        assert!(f.stops()[0].ends_with("at line 3"));
    }
}

#[test]
fn mathworks_dbstop_file_names_paths_and_extensions_hit() {
    for file in ["script", "script.m", "./script", "./script.m"] {
        let mut f = Fixture::new(&[SCRIPT], &["dbcont"]);
        f.run(&format!("dbstop('in','{file}','at',3)"));
        f.run("script");
        assert_eq!(f.prompts(), 1, "{file}");
    }
    let mut f = Fixture::new(&[SCRIPT], &["dbcont"]);
    let path = f.directory.path().join("script");
    f.run(&format!("dbstop('in','{}')", path.display()));
    f.run("script");
    assert_eq!(f.prompts(), 1);
}

#[test]
fn mathworks_dbstop_resolves_a_name_on_the_search_path() {
    let mut f = Fixture::new(&[SCRIPT], &["dbcont"]);
    let folder = f.directory.path().join("onpath");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(
        folder.join("helper.m"),
        "function y = helper()\ny = 42;\nend\n",
    )
    .unwrap();
    f.run(&format!(
        "addpath('{}'); dbstop in helper; answer = helper();",
        folder.display()
    ));
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "answer"), 42.);
}

#[test]
fn mathworks_conditional_true_false_evaluates_each_hit_in_the_function_frame() {
    for command in [
        "dbstop in helper at 4 if k >= 3",
        "dbstop('in','helper','at',4,'if','k >= 3')",
    ] {
        let mut f = Fixture::new(
            &[(
                "helper.m",
                "function y = helper()\ny = 0;\nfor k = 1:4\ny = y + k;\nend\nend\n",
            )],
            &["disp(k); dbcont", "disp(k); dbcont"],
        );
        f.run("k = 99;");
        f.run(command);
        f.run("answer = helper();");
        assert_eq!(f.prompts(), 2, "{}", f.text());
        assert_eq!(scalar(&f.engine, "k"), 99.);
        assert_eq!(scalar(&f.engine, "answer"), 10.);
    }
}

#[test]
fn mathworks_first_line_conditional_forms_hit_only_for_logical_true() {
    for command in [
        "dbstop in helper if x > 0",
        "dbstop('in','helper','if','x > 0')",
    ] {
        let mut f = Fixture::new(
            &[("helper.m", "function y = helper(x)\ny = x + 1;\nend\n")],
            &["dbcont"],
        );
        f.run(command);
        f.run("a = helper(-1); b = helper(1);");
        assert_eq!(f.prompts(), 1);
        assert_eq!(scalar(&f.engine, "a"), 0.);
        assert_eq!(scalar(&f.engine, "b"), 2.);
    }
}

#[test]
fn octave_erroring_condition_reports_error_at_hit_time_without_running_the_line() {
    let mut f = Fixture::new(&[SCRIPT], &[]);
    f.run("dbstop in script at 3 if missing_name > 0");
    let error = f.engine.execute("script").unwrap_err();
    assert!(
        error.contains("Error evaluating breakpoint condition"),
        "{error}"
    );
    assert!(error.contains("missing_name"), "{error}");
    assert_eq!(scalar(&f.engine, "x"), 1.);
    assert!(!f.engine.variables.contains_key("y"));
    assert_eq!(f.prompts(), 0);
    f.run("dbclear all; script");
    assert_eq!(scalar(&f.engine, "y"), 2.);
}

#[test]
fn mathworks_nonlogical_or_nonscalar_conditions_are_rejected_at_hit_time() {
    for condition in ["1", "[true true]", "[]", "'true'"] {
        let mut f = Fixture::new(&[SCRIPT], &[]);
        f.run(&format!(
            "dbstop('in','script','at',3,'if',\"{condition}\")"
        ));
        let error = f.engine.execute("script").unwrap_err();
        assert!(error.contains("logical scalar"), "{condition}: {error}");
        assert_eq!(f.prompts(), 0);
        assert!(!f.engine.variables.contains_key("y"));
    }
}

#[test]
fn mathworks_condition_function_call_preserves_the_stopped_location_and_suppresses_nested_pause() {
    let mut f = Fixture::new(
        &[
            SCRIPT,
            (
                "positive.m",
                "function y = positive(x)\nkeyboard\ny = x > 0;\nend\n",
            ),
        ],
        &["dbcont"],
    );
    f.run("dbstop in positive at 3; dbstop in script at 3 if positive(x); script");
    assert_eq!(f.prompts(), 1, "{}", f.text());
    assert!(f.stops()[0].ends_with("at line 3"));
    assert!(f.stops()[0].starts_with("In script"));
    assert_eq!(scalar(&f.engine, "z"), 3.);
}

#[test]
fn octave_local_function_marker_forms_and_absolute_line_extension_hit() {
    // MathWorks currently forbids marker + at; this requested extension uses
    // file-relative lines, restricted to the named function (Octave convention).
    for command in [
        "dbstop in outer>local",
        "dbstop('in','outer>local')",
        "dbstop in outer>local at 7",
        "dbstop('in','outer>local','at',7)",
    ] {
        let mut f = Fixture::new(&[LOCAL], &["x = 40; dbcont"]);
        f.run(command);
        f.run("answer = outer(3);");
        assert_eq!(f.prompts(), 1, "{command}: {}", f.text());
        let expected = if command.contains('7') { 5. } else { 42. };
        assert_eq!(scalar(&f.engine, "answer"), expected);
        assert!(f.stops()[0].contains("local"));
    }
}

#[test]
fn octave_local_function_line_snapping_does_not_escape_its_body() {
    let mut f = Fixture::new(&[LOCAL], &["dbcont"]);
    f.run("dbstop in outer>local at 5; answer = outer(3)");
    assert!(f.stops()[0].ends_with("at line 6"));
    assert!(f.engine.execute("dbstop in outer>local at 8").is_err());
    assert!(f.engine.execute("dbstop in outer>uifigure").is_err());
}

#[test]
fn mathworks_anonymous_invocation_locations_are_explicitly_unsupported() {
    let mut f = Fixture::new(&[SCRIPT], &[]);
    for command in [
        "dbstop in script at 2@1",
        "dbstop('in','script','at','2@2')",
        "dbclear in script at 2@1",
    ] {
        let error = f.engine.execute(command).unwrap_err();
        assert!(
            error.contains("Anonymous-function breakpoints (LINE@N) are not supported"),
            "{command}: {error}"
        );
    }
}

#[test]
fn mathworks_event_forms_are_silent_persistent_and_trigger() {
    let mut f = Fixture::new(&[], &["dbcont", "dbcont", "dbcont"]);
    f.run("dbstop if error; dbstop if caught error; dbstop if warning; dbstop if naninf;");
    assert_eq!(f.text(), "");
    f.run("try; error('Test:failure','expected'); catch; end; warning('Test:warn','expected'); x = 1/0;");
    assert_eq!(f.prompts(), 3);
    f.run("s = dbstatus;");
    f.run("assert(numel(s) == 4); assert(isequal({s.cond}, {'caught error','error','naninf','warning'}));");
    let error = f
        .engine
        .execute("dbstop if naninf Test:invalid")
        .unwrap_err();
    assert!(
        error.contains("accept a single message identifier"),
        "{error}"
    );
    f.run("assert(numel(dbstatus) == 4);");
}

#[test]
fn mathworks_event_identifier_forms_function_and_command_round_trip() {
    let mut f = Fixture::new(&[], &[]);
    f.run("dbstop if error Test:first; dbstop('if','error','Test:second'); dbstop if caught error Test:caught; dbstop('if','caught error','Test:other'); dbstop if warning Test:warn; dbstop('if','naninf');");
    f.run("s = dbstatus; dbclear all; dbstop(s); t = dbstatus; assert(isequal(s,t));");
    f.run("assert(isequal(s(2).identifier, {'Test:first','Test:second'}));");
    assert_eq!(f.prompts(), 0);
}

#[test]
fn mathworks_dbclear_all_clears_files_and_events() {
    let mut f = Fixture::new(&[SCRIPT, LOCAL], &[]);
    f.run("dbstop in script; dbstop in outer>local; dbstop if error; dbclear all; s = dbstatus; assert(isempty(s)); script; answer = outer(2);");
    assert_eq!(f.prompts(), 0);
}

#[test]
fn mathworks_dbclear_in_file_and_optional_keyword_forms_leave_other_files() {
    for clear in [
        "dbclear in script",
        "dbclear('in','script')",
        "dbclear('script')",
    ] {
        let mut f = Fixture::new(&[SCRIPT, LOCAL], &["dbcont"]);
        f.run("dbstop in script; dbstop in script at 3; dbstop in outer>local;");
        f.run(clear);
        f.run("assert(isempty(dbstatus('script'))); script; answer = outer(2);");
        assert_eq!(f.prompts(), 1);
        assert!(f.stops()[0].contains("local"));
    }
}

#[test]
fn mathworks_dbclear_line_removes_only_the_exact_line_and_does_not_snap() {
    for clear in [
        "dbclear in script at 3",
        "dbclear('in','script','at',3)",
        "dbclear script 3",
    ] {
        let mut f = Fixture::new(&[SCRIPT], &["dbcont"]);
        f.run("dbstop in script; dbstop in script at 3; dbclear in script at 1;");
        f.run(clear);
        f.run("script");
        assert_eq!(f.prompts(), 1);
        assert!(f.stops()[0].ends_with("at line 2"));
    }
}

#[test]
fn mathworks_dbclear_local_function_keeps_primary_breakpoints() {
    let mut f = Fixture::new(&[LOCAL], &["dbcont"]);
    f.run("dbstop in outer; dbstop in outer>local; dbstop in outer>local at 7; dbclear in outer>local; answer = outer(2);");
    assert_eq!(f.prompts(), 1);
    assert!(f.stops()[0].ends_with("at line 2"));
    f.run("s = dbstatus('outer'); assert(numel(s) == 1); assert(strcmp(s.name,'outer'));");
}

#[test]
fn mathworks_dbclear_event_forms_and_identifier_removal() {
    let mut f = Fixture::new(&[], &[]);
    f.run("dbstop if error Test:a; dbstop if error Test:b; dbstop if caught error Test:c; dbstop if warning Test:w; dbstop if naninf;");
    f.run("dbclear if error Test:a; s = dbstatus; assert(isequal(s(2).identifier,{'Test:b'}));");
    f.run("dbclear('if','caught error','Test:c'); dbclear if warning; dbclear('if','naninf'); dbclear if error; assert(isempty(dbstatus));");
}

#[test]
fn mathworks_dbstatus_display_groups_lines_conditions_events_and_file_filters() {
    let mut f = Fixture::new(&[SCRIPT], &[]);
    f.run("dbstop in script; dbstop in script at 3; dbstop in script at 4 if y == 2; dbstop if error; dbstop if warning Test:warn; dbstatus");
    assert_eq!(
        f.text(),
        "Breakpoints for script are on lines 2, 3.\nBreakpoint for script is on line 4 if y == 2.\nStop if error.\nStop if warning Test:warn."
    );
    f.capture.lock().unwrap().lines.clear();
    f.run("dbstatus script -completenames");
    assert!(f.text().contains(&format!(
        "{}>script",
        f.directory.path().join("script.m").display()
    )));
    assert!(!f.text().contains("Stop if"));
}

#[test]
fn mathworks_dbstatus_struct_fields_grouped_vectors_and_exact_restore_round_trip_hit() {
    let mut f = Fixture::new(&[SCRIPT, LOCAL], &["dbcont"; 4]);
    f.run("dbstop in script; dbstop in script at 3 if x == 1; dbstop in outer>local; dbstop if error Test:id; dbstop if caught error; dbstop if warning Test:w; dbstop if naninf; s = dbstatus;");
    let Some(Array::Struct(s)) = f.engine.array("s") else {
        panic!("expected struct")
    };
    assert_eq!(s.rows(), 6);
    assert_eq!(s.cols(), 1);
    assert_eq!(
        s.field_names(),
        [
            "name",
            "file",
            "line",
            "anonymous",
            "expression",
            "cond",
            "identifier"
        ]
    );
    f.run("p = dbstatus('script'); assert(isequal(p.line,[2 3])); assert(isequal(p.anonymous,[0 0])); assert(isequal(p.expression,{'','x == 1'})); assert(isempty(p.cond)); assert(isempty(p.identifier)); assert(strcmp(p.name,'script'));");
    f.run("dbclear all; dbstop(s); t = dbstatus; assert(isequal(s,t)); script; answer = outer(2);");
    assert_eq!(f.prompts(), 3, "{}", f.text());
    assert_eq!(scalar(&f.engine, "answer"), 4.);
    f.run("full = dbstatus('-completenames'); dbclear all; dbstop(full); assert(isequal(full,dbstatus('-completenames')));");
}

#[test]
fn mathworks_dbstatus_empty_retains_the_documented_field_schema_and_is_silent() {
    let mut f = Fixture::new(&[], &[]);
    f.run("dbstatus; s = dbstatus; dbstop(s);");
    assert_eq!(f.text(), "");
    let Some(Array::Struct(s)) = f.engine.array("s") else {
        panic!("expected struct")
    };
    assert_eq!((s.rows(), s.cols(), s.field_count()), (0, 1, 7));
}

#[test]
fn mathworks_invalid_restore_is_transactional_and_bad_syntax_is_rejected() {
    let mut f = Fixture::new(&[SCRIPT], &[]);
    f.run("dbstop in script; s = dbstatus; bad = s; bad.anonymous = 2;");
    let error = f.engine.execute("dbstop(bad)").unwrap_err();
    assert!(error.contains("Anonymous-function breakpoints"));
    f.run("assert(isequal(s,dbstatus));");
    for command in [
        "dbstop",
        "dbstop in",
        "dbstop in script at",
        "dbstop in script if",
        "dbstop in script at 2 if '1 +'",
        "dbstop if uifigure",
        "dbclear in script if true",
        "dbstatus('script','extra')",
    ] {
        assert!(f.engine.execute(command).is_err(), "accepted {command}");
    }
    f.run("assert(isequal(s,dbstatus));");
}

#[test]
fn lexer_reference_cr_lf_crlf_set_and_pause_source_lines_match() {
    for ending in ["\r", "\n", "\r\n"] {
        let source = ["% header", "", "x = 1;", "y = x + 1;", ""].join(ending);
        let mut f = Fixture::new(&[("script.m", &source)], &["dbcont"]);
        f.run("dbstop in script at 2; s = dbstatus; assert(s.line == 3); script");
        assert_eq!(f.prompts(), 1);
        assert!(f.stops()[0].ends_with("at line 3"), "{}", f.text());
        assert!(
            f.capture
                .lock()
                .unwrap()
                .lines
                .iter()
                .any(|s| s == "3   x = 1;"),
            "{}",
            f.text()
        );
    }
}

#[test]
fn mathworks_explicit_m_and_mr_bind_only_that_extension() {
    let mut f = Fixture::new(
        &[
            ("helper.m", "function y = helper()\ny = 1;\nend\n"),
            ("helper.mr", "function y = helper()\ny = 2;\nend\n"),
        ],
        &["dbcont"],
    );
    f.run("dbstop in helper.m; a = helper(); s = dbstatus; assert(~isempty(strfind(s.file,'helper.m')));");
    assert_eq!(f.prompts(), 0);
    assert_eq!(scalar(&f.engine, "a"), 2.);
    f.run("dbclear all; dbstop in helper.mr; b = helper();");
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "b"), 2.);
    std::fs::remove_file(f.directory.path().join("helper.m")).unwrap();
    assert!(f.engine.execute("dbstop in helper.m").is_err());
}

#[test]
fn octave_classdef_method_lines_are_valid_breakpoint_locations() {
    let mut f = Fixture::new(
        &[(
            "Example.m",
            "classdef Example\nmethods (Static)\nfunction y = answer()\n% method header\ny = 42;\nend\nend\nend\n",
        )],
        &["dbcont"],
    );
    f.run("dbstop in Example at 3; s = dbstatus; assert(s.line == 5); result = Example.answer();");
    assert_eq!(f.prompts(), 1, "{}", f.text());
    assert!(f.stops()[0].ends_with("at line 5"));
    assert_eq!(scalar(&f.engine, "result"), 42.);
}

#[test]
fn mathworks_dbquit_oncleanup_finishes_all_callback_lines_with_or_without_breakpoints() {
    for breakpoints in [false, true] {
        let mut f = Fixture::new(
            &[(
                "helper.m",
                "function helper()\nc = onCleanup(@cleanup);\nkeyboard\ndisp('continued');\nend\nfunction cleanup()\ndisp('cleanup first');\ndisp('cleanup last');\nend\n",
            )],
            &["dbquit"],
        );
        if breakpoints {
            f.run("dbstop in helper at 3; dbstop in helper>cleanup;");
        }
        f.run("helper(); disp('top continued');");
        assert_eq!(f.prompts(), 1, "{}", f.text());
        assert!(f.text().contains("cleanup first"), "{}", f.text());
        assert!(f.text().contains("cleanup last"), "{}", f.text());
        assert!(!f.text().contains("continued"), "{}", f.text());
        assert!(!f.text().contains("Error:"), "{}", f.text());
    }
}

#[test]
fn octave_k_prompt_errors_have_exactly_one_error_prefix() {
    let mut f = Fixture::new(&[], &["1 +", "error('Test:id','broken')", "dbcont"]);
    f.run("keyboard; answer = 42;");
    assert_eq!(f.prompts(), 3);
    assert!(!f.text().contains("Error: Error:"), "{}", f.text());
    assert_eq!(
        f.text()
            .lines()
            .filter(|line| line.starts_with("Error:"))
            .count(),
        2
    );
    assert_eq!(scalar(&f.engine, "answer"), 42.);
}

#[test]
fn octave_empty_file_frame_has_no_empty_parentheses() {
    let mut f = Fixture::new(&[], &["dbcont"]);
    f.run("answer = helper();\nfunction y = helper()\nkeyboard\ny = 42;\nend\n");
    assert_eq!(f.stops(), ["In helper at line 3"]);
    assert_eq!(scalar(&f.engine, "answer"), 42.);
}

#[test]
fn mathworks_debugger_form_help_examples_run_and_dbstatus_is_registered() {
    assert!(matrust::session::FUNCTIONS.contains(&"dbstatus"));
    for name in ["dbstop", "dbclear", "dbstatus"] {
        let page = matrust::help::page(name).unwrap();
        for example in page
            .lines()
            .filter_map(|line| line.strip_prefix("Example:"))
        {
            Engine::default().execute(example.trim()).unwrap();
        }
    }
}
