//! Frame-navigation references (public documentation only; no MATLAB execution):
//! MathWorks dbup: https://www.mathworks.com/help/matlab/ref/dbup.html
//! MathWorks dbdown: https://www.mathworks.com/help/matlab/ref/dbdown.html
//! MathWorks dbstack: https://www.mathworks.com/help/matlab/ref/dbstack.html
//! GNU Octave: https://docs.octave.org/latest/Debug-Mode.html
use matrust::{DebugStack, DebugVariable, Engine, HostIo, debug_stack, debug_variables};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

type DebugSnapshot = (DebugStack, Vec<DebugVariable>);

use crate::support::{Fixture, scalar};

const THREE_FRAMES: &[(&str, &str)] = &[
    (
        "driver.m",
        "top_x = 10;\nres = outer_fn(5);\nafter_top = top_x;\n",
    ),
    (
        "outer_fn.m",
        concat!(
            "function y = outer_fn(a)\n",
            "mid_x = a + 100;\n",
            "y = inner_fn(mid_x) + mid_x;\n",
            "end\n",
            "function z = inner_fn(b)\n",
            "leaf_x = b + 1;\n",
            "z = leaf_x * 2;\n",
            "end\n",
        ),
    ),
];

#[test]
fn mathworks_dbup_reads_and_assigns_caller_variable_visible_after_dbcont() {
    let mut f = Fixture::new(
        THREE_FRAMES,
        &["dbup", "disp(mid_x)", "mid_x = 200;", "dbcont"],
    );
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    assert!(f.text().contains("In workspace belonging to outer_fn."));
    assert!(f.text().lines().any(|l| l.trim() == "105"));
    // inner_fn received b=105 -> leaf_x=106 -> z=212; outer_fn sees updated mid_x=200 -> res=412.
    assert_eq!(scalar(&f.engine, "res"), 412.);
}

#[test]
fn mathworks_dbup_twice_into_script_frame_lands_in_base_workspace() {
    let mut f = Fixture::new(
        THREE_FRAMES,
        &[
            "dbup",
            "dbup",
            "disp(top_x)",
            "top_x = 55;",
            "added_from_k = 7;",
            "dbcont",
        ],
    );
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    assert!(f.text().contains("In workspace belonging to driver."));
    assert!(f.text().lines().any(|l| l.trim() == "10"));
    assert_eq!(scalar(&f.engine, "after_top"), 55.);
    assert_eq!(scalar(&f.engine, "added_from_k"), 7.);
}

#[test]
fn mathworks_dbdown_returns_to_stopped_frame_and_reads_its_variable() {
    let mut f = Fixture::new(THREE_FRAMES, &["dbup", "dbdown", "disp(leaf_x)", "dbcont"]);
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    assert!(f.text().contains("In workspace belonging to outer_fn."));
    assert!(f.text().contains("In workspace belonging to inner_fn."));
    assert!(f.text().lines().any(|l| l.trim() == "106"));
    assert_eq!(scalar(&f.engine, "res"), 317.);
}

#[test]
fn mathworks_dbup_at_top_and_dbdown_at_bottom_emit_messages() {
    let mut f = Fixture::new(THREE_FRAMES, &["dbdown", "dbup", "dbup", "dbup", "dbcont"]);
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    assert!(
        f.text()
            .contains("Cannot dbdown. Already at bottom of stack.")
    );
    assert!(f.text().contains("Cannot dbup. Already at top of stack."));
    assert_eq!(scalar(&f.engine, "res"), 317.);
}

#[test]
fn mathworks_dbup_and_dbdown_with_count_in_command_and_function_syntax() {
    for (up, down) in [("dbup 2", "dbdown 2"), ("dbup(2)", "dbdown(2)")] {
        let mut f = Fixture::new(
            THREE_FRAMES,
            &[up, "disp(top_x)", down, "disp(leaf_x)", "dbcont"],
        );
        f.run("dbstop in outer_fn>inner_fn at 7; driver");
        assert!(f.text().contains("In workspace belonging to driver."));
        assert!(f.text().contains("In workspace belonging to inner_fn."));
        assert!(f.text().lines().any(|l| l.trim() == "10"));
        assert!(f.text().lines().any(|l| l.trim() == "106"));
    }
}

#[test]
fn mathworks_dbstack_marks_selected_frame_and_returns_index() {
    let mut f = Fixture::new(
        THREE_FRAMES,
        &["dbup", "dbstack", "[st, k] = dbstack; disp(k);", "dbcont"],
    );
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    let text = f.text();
    assert!(text.contains("  In inner_fn (line 7)"), "{text}");
    assert!(text.contains("> In outer_fn (line 3)"), "{text}");
    assert!(text.contains("  In driver (line 2)"), "{text}");
    assert!(text.lines().any(|l| l.trim() == "2"), "{text}");
}

#[test]
fn mathworks_dbstep_after_dbup_steps_in_stopped_frame_and_resets_selection() {
    let mut f = Fixture::new(
        &[
            ("driver.m", "res = outer_fn(5);\n"),
            (
                "outer_fn.m",
                "function y = outer_fn(a)\nmid_x = a;\ny = inner_fn(mid_x);\nend\nfunction z = inner_fn(b)\nz = b + 1;\nz = z + 2;\nend\n",
            ),
        ],
        &[
            "dbup",
            "dbstep",
            "disp(z)",
            "[st, k] = dbstack; disp(k);",
            "dbcont",
        ],
    );
    f.run("dbstop in outer_fn>inner_fn at 6; driver");
    let stops: Vec<_> = f
        .stops()
        .into_iter()
        .filter(|s| s.contains(" at line "))
        .collect();
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(stops[0].starts_with("In inner_fn") && stops[0].ends_with("at line 6"));
    assert!(stops[1].starts_with("In inner_fn") && stops[1].ends_with("at line 7"));
    assert!(f.text().lines().any(|l| l.trim() == "6"));
    // Selection reset to inner_fn (index 1) on the new pause.
    assert!(f.text().lines().any(|l| l.trim() == "1"));
    assert_eq!(scalar(&f.engine, "res"), 8.);
}

#[test]
fn octave_nested_function_frame_sees_and_updates_parent_variable() {
    let mut f = Fixture::new(
        &[(
            "parent_fn.m",
            concat!(
                "function y = parent_fn(x)\n",
                "shared = x * 10;\n",
                "y = nested_child() + shared;\n",
                "    function r = nested_child()\n",
                "    r = leaf(shared);\n",
                "    end\n",
                "end\n",
                "function out = leaf(v)\n",
                "out = v + 1;\n",
                "end\n",
            ),
        )],
        &["dbup", "disp(shared)", "shared = 99;", "dbcont"],
    );
    f.run("dbstop in parent_fn>leaf at 9; result = parent_fn(2);");
    assert!(f.text().contains("In workspace belonging to nested_child."));
    assert!(f.text().lines().any(|l| l.trim() == "20"));
    // leaf returned 21; shared was updated to 99 in parent/nested frame -> 21 + 99 = 120.
    assert_eq!(scalar(&f.engine, "result"), 120.);
}

#[test]
fn mathworks_global_variable_assigned_from_caller_frame_reaches_stopped_frame() {
    let mut f = Fixture::new(
        &[
            (
                "caller_g.m",
                "function y = caller_g()\nglobal GVAL;\nGVAL = 10;\ny = callee_g();\nend\n",
            ),
            (
                "callee_g.m",
                "function y = callee_g()\nglobal GVAL;\ny = GVAL + 5;\nend\n",
            ),
        ],
        &["dbup", "GVAL = 40;", "dbdown", "disp(GVAL)", "dbcont"],
    );
    f.run("dbstop in callee_g at 3; result = caller_g();");
    assert!(f.text().lines().any(|l| l.trim() == "40"));
    assert_eq!(scalar(&f.engine, "result"), 45.);
}

#[test]
fn mathworks_dbquit_from_depth_three_after_dbup_leaves_clean_stack() {
    let mut f = Fixture::new(THREE_FRAMES, &["dbup", "dbquit"]);
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    assert!(!f.engine.variables.contains_key("res"));
    assert!(f.engine.diagnostic.is_none());
    f.run("fresh = 42; n = numel(dbstack);");
    assert_eq!(scalar(&f.engine, "fresh"), 42.);
    assert_eq!(scalar(&f.engine, "n"), 0.);
}

#[test]
fn mathworks_whos_exist_and_clear_in_caller_frame_act_on_selected_workspace() {
    let mut f = Fixture::new(
        THREE_FRAMES,
        &[
            "dbup",
            "whos",
            "disp(exist('mid_x', 'var'))",
            "disp(exist('leaf_x', 'var'))",
            "clear a",
            "disp(exist('a', 'var'))",
            "dbcont",
        ],
    );
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    let text = f.text();
    assert!(text.lines().any(|l| l.starts_with("  mid_x ")), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("  leaf_x ")), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("  top_x ")), "{text}");
    assert!(text.lines().any(|l| l.trim() == "1"), "{text}");
    assert!(text.lines().any(|l| l.trim() == "0"), "{text}");
}

#[test]
fn mathworks_dbup_and_dbdown_errors_outside_debug_mode_and_bad_counts() {
    for cmd in ["dbup", "dbup 2", "dbup(1)"] {
        let err = Engine::default().execute(cmd).unwrap_err();
        assert!(
            err.contains("The DBUP command can only be used in debug mode."),
            "{err}"
        );
    }
    for cmd in ["dbdown", "dbdown 2", "dbdown(1)"] {
        let err = Engine::default().execute(cmd).unwrap_err();
        assert!(
            err.contains("The DBDOWN command can only be used in debug mode."),
            "{err}"
        );
    }

    let bad = [
        "dbup 0",
        "dbup -1",
        "dbup('x')",
        "dbup(1.5)",
        "dbup(NaN)",
        "dbup(Inf)",
        "dbup([])",
        "dbup([1 2])",
        "dbup(1, 2)",
        "dbdown 0",
        "dbdown(1, 2)",
    ];
    let mut commands = bad.to_vec();
    commands.push("dbcont");
    let mut f = Fixture::new(THREE_FRAMES, &commands);
    f.run("dbstop in outer_fn>inner_fn at 7; driver");
    assert_eq!(
        f.text()
            .lines()
            .filter(|line| line.starts_with("Error:"))
            .count(),
        bad.len()
    );
    assert!(f.text().contains("positive integer frame count"));
    assert!(f.text().contains("at most one argument"));
    assert_eq!(scalar(&f.engine, "res"), 317.);
}

#[test]
fn item4_readonly_accessors_report_frames_selection_and_variables() {
    struct StateHost {
        commands: VecDeque<String>,
        snapshots: Arc<Mutex<Vec<DebugSnapshot>>>,
    }
    impl HostIo for StateHost {
        fn read_line(&mut self, _: &str) -> Option<String> {
            None
        }
        fn supports_debug_pause(&self) -> bool {
            true
        }
        fn debug_state(&mut self, stack: &DebugStack, variables: &[DebugVariable]) {
            self.snapshots
                .lock()
                .unwrap()
                .push((stack.clone(), variables.to_vec()));
        }
        fn debug_read(&mut self, _: &str) -> Option<String> {
            self.commands.pop_front()
        }
    }

    let dir = tempfile::Builder::new()
        .prefix(".debugger-frames-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    for (file, source) in THREE_FRAMES {
        std::fs::write(dir.path().join(file), source).unwrap();
    }
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::default();
    engine.set_current_folder(dir.path()).unwrap();
    engine.set_host_io(Some(Box::new(StateHost {
        commands: ["dbup", "dbup", "dbcont"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        snapshots: snapshots.clone(),
    })));

    // Outside pause: stack is empty and selected is None.
    assert_eq!(
        debug_stack(&engine),
        DebugStack {
            frames: Vec::new(),
            selected: None,
        }
    );
    assert!(debug_variables(&engine).is_empty());

    engine
        .execute("dbstop in outer_fn>inner_fn at 7; driver")
        .unwrap();

    let snaps = snapshots.lock().unwrap();
    assert_eq!(snaps.len(), 3);

    // 1. Stopped at inner_fn (index 0)
    assert_eq!(snaps[0].0.selected, Some(0));
    let names: Vec<_> = snaps[0].0.frames.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, vec!["inner_fn", "outer_fn", "driver"]);
    assert_eq!(snaps[0].0.frames[0].line, 7);
    assert!(snaps[0].0.frames[0].file.ends_with("outer_fn.m"));
    assert!(
        snaps[0]
            .1
            .iter()
            .any(|v| v.name == "leaf_x" && v.size == [1, 1] && v.class == "double")
    );

    // 2. After first dbup -> outer_fn (index 1)
    assert_eq!(snaps[1].0.selected, Some(1));
    assert!(
        snaps[1]
            .1
            .iter()
            .any(|v| v.name == "mid_x" && v.size == [1, 1] && v.class == "double")
    );
    assert!(!snaps[1].1.iter().any(|v| v.name == "leaf_x"));

    // 3. After second dbup -> driver (index 2, base workspace)
    assert_eq!(snaps[2].0.selected, Some(2));
    assert!(
        snaps[2]
            .1
            .iter()
            .any(|v| v.name == "top_x" && v.size == [1, 1] && v.class == "double")
    );
}

#[test]
fn dbup_and_dbdown_have_session_names_and_help_pages() {
    for name in ["dbup", "dbdown", "dbstack"] {
        assert!(matrust::session::FUNCTIONS.contains(&name), "{name}");
        assert!(matrust::help::page(name).is_some(), "{name}");
    }
}
