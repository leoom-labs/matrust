//! References: MathWorks dbstop, dbstep, dbquit and keyboard documentation:
//! https://www.mathworks.com/help/matlab/ref/dbstop.html
//! https://www.mathworks.com/help/matlab/ref/dbstep.html
//! https://www.mathworks.com/help/matlab/ref/dbquit.html
//! https://www.mathworks.com/help/matlab/ref/keyboard.html
use std::{
    io::Write,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

fn run(files: &[(&str, &str)], args: &[&str], input: &str) -> Output {
    let dir = tempfile::Builder::new()
        .prefix(".debugger-repl-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_matrust"))
        .current_dir(dir.path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let out = child.wait_with_output().unwrap();
            panic!("timed out: {out:?}");
        }
        thread::sleep(Duration::from_millis(20));
    }
}
fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}
fn success(out: &Output) {
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
}
const F: &str = "function y = f(x)\ny = x + 1;\ny = y + 2;\nend\n";

#[test]
fn mathworks_dbstop_step_continue_and_errors_keep_output_order() {
    let out = run(
        &[("f.m", F)],
        &[],
        "disp('before');\ndbstop in f\nf(2)\ndisp(x)\nerror('bad debug command')\ndbstep\ndbcont\ndisp('after');\n",
    );
    success(&out);
    let s = text(&out);
    let locations = [
        "before",
        "In f",
        "2   y = x + 1;",
        "2\n",
        "Error:",
        "3   y = y + 2;",
        "5",
        "after",
    ];
    let mut pos = 0;
    for needle in locations {
        let next = s[pos..]
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle:?} in {s:?}"));
        pos += next + needle.len();
    }
    assert!(!s.contains("K>>"), "piped prompts must be silent: {s:?}");
}
#[test]
fn mathworks_keyboard_script_continues() {
    let out = run(
        &[("driver.m", "disp('before');\nkeyboard\ndisp('after');\n")],
        &[],
        "driver\ndbcont\n",
    );
    success(&out);
    let s = text(&out);
    assert!(s.find("before").unwrap() < s.find("In driver").unwrap());
    assert!(s.find("In driver").unwrap() < s.rfind("after").unwrap());
}
#[test]
fn mathworks_dbquit_unwinds_nested_calls_and_repl_survives() {
    let out = run(
        &[
            ("outer.m", "function y = outer()\ny = inner();\nend\n"),
            ("inner.m", "function y = inner()\ny = 4;\nend\n"),
        ],
        &[],
        "dbstop in inner\nouter()\ndbquit\ndisp('alive');\n",
    );
    success(&out);
    let s = text(&out);
    assert!(s.contains("In inner"), "{s:?}");
    assert!(s.contains("alive"), "{s:?}");
}
#[test]
fn mathworks_keyboard_eof_finishes_without_hanging() {
    let out = run(
        &[("driver.m", "keyboard\ndisp('continued');\n")],
        &[],
        "driver\n",
    );
    success(&out);
    assert!(text(&out).contains("continued"));
}
#[test]
fn mathworks_keyboard_noninteractive_warns_once_for_script_and_batch() {
    let files = [("driver.m", "keyboard\nkeyboard\ndisp('done');\n")];
    for args in [
        &["driver.m"][..],
        &["-batch", "driver"][..],
        &["--eval", "driver"][..],
    ] {
        let out = run(&files, args, "disp('must not read');\n");
        success(&out);
        let s = text(&out);
        assert_eq!(
            s.matches("Warning: non-interactive runs do not pause.")
                .count(),
            1,
            "{s:?}"
        );
        assert!(s.contains("done"));
        assert!(!s.contains("must not read"));
    }
}
#[test]
fn mathworks_exit_at_debug_prompt_ends_process_with_status() {
    for command in ["exit(7)", "quit(7)"] {
        let out = run(
            &[("driver.m", "keyboard\ndisp('unreachable');\n")],
            &[],
            &format!("driver\n{command}\ndisp('also unreachable');\n"),
        );
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        assert!(!text(&out).contains("unreachable"));
    }
}

#[cfg(unix)]
#[test]
fn piped_stdin_sigint_at_k_prompt_returns_to_repl_prompt() {
    use std::io::Read;

    let dir = tempfile::Builder::new()
        .prefix(".debugger-repl-sigint-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    std::fs::write(
        dir.path().join("kwait.m"),
        "keyboard\ndisp('after_keyboard');\n",
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_matrust"))
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (line_tx, line_rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut buf = [0u8; 256];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let _ = line_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
        }
    });

    stdin.write_all(b"kwait\n").unwrap();
    stdin.flush().unwrap();

    let mut collected = String::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !collected.contains("In kwait") {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let chunk = line_rx
            .recv_timeout(remaining)
            .expect("timed out waiting for K>> pause output");
        collected.push_str(&chunk);
    }

    // SAFETY: child.id() is a live child PID owned by this test.
    let rc = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    assert_eq!(rc, 0, "kill(SIGINT) failed");

    thread::sleep(Duration::from_millis(150));
    stdin.write_all(b"disp('back_at_repl');\n").unwrap();
    stdin.flush().unwrap();
    drop(stdin);

    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            panic!("timed out waiting for child after SIGINT; stdout={collected:?}");
        }
        while let Ok(chunk) = line_rx.try_recv() {
            collected.push_str(&chunk);
        }
        thread::sleep(Duration::from_millis(20));
    };
    while let Ok(chunk) = line_rx.try_recv() {
        collected.push_str(&chunk);
    }
    assert!(status.success(), "status={status:?}, stdout={collected:?}");
    assert!(
        collected.contains("back_at_repl"),
        "expected process to return to >> and run disp('back_at_repl'): {collected:?}"
    );
    assert!(
        !collected.contains("after_keyboard"),
        "expected SIGINT at K>> to quit debugging instead of continuing kwait: {collected:?}"
    );
}
