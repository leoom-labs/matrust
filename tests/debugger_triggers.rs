//! References: MathWorks dbstop/dbclear documentation:
//! https://www.mathworks.com/help/matlab/ref/dbstop.html
//! https://www.mathworks.com/help/matlab/ref/dbclear.html
//! GNU Octave breakpoints: https://docs.octave.org/latest/Breakpoints.html
use crate::support::{Fixture, scalar};
use matrust::{Engine, HostIo};

#[test]
fn mathworks_uncaught_error_stops_in_raising_frame_with_locals() {
    let mut f = Fixture::new(
        &[
            ("outer.m", "function y=outer()\ny=inner();\nend\n"),
            (
                "inner.m",
                "function y=inner()\nx=41;\nerror('Example:boom','bad');\ny=0;\nend\n",
            ),
        ],
        &["disp(x)", "dbcont"],
    );
    f.run("dbstop if error");
    let error = f.engine.execute("outer()").unwrap_err();
    assert!(error.contains("bad"), "{error}");
    assert_eq!(f.prompts(), 2);
    assert!(f.stops()[0].starts_with("In inner "), "{}", f.text());
    assert!(f.stops()[0].ends_with("line 3"));
    assert!(f.text().lines().any(|line| line.trim() == "41"));
    assert!(f.text().contains("Error: bad"));
}

#[test]
fn mathworks_caught_error_continues_to_catch_and_error_alone_does_not_stop() {
    let source = "try\n error('Example:boom','bad');\ncatch\n x=42;\nend\n";
    let mut f = Fixture::new(&[], &["dbcont"]);
    f.run("dbstop if caught error");
    f.run(source);
    assert_eq!(f.prompts(), 1);
    assert_eq!(scalar(&f.engine, "x"), 42.);
    let mut f = Fixture::new(&[], &[]);
    f.run("dbstop if error");
    f.run(source);
    assert_eq!(f.prompts(), 0);
    assert_eq!(scalar(&f.engine, "x"), 42.);
}

#[test]
fn mathworks_identifier_filters_and_dbclear() {
    let mut f = Fixture::new(&[], &["dbcont"]);
    f.run("dbstop if caught error Example:yes");
    f.run("try; error('Example:no','bad'); catch; end");
    assert_eq!(f.prompts(), 0);
    f.run("try; error('Example:yes','bad'); catch; end");
    assert_eq!(f.prompts(), 1);
    f.run("dbclear if caught error Example:yes");
    f.run("try; error('Example:yes','bad'); catch; end");
    assert_eq!(f.prompts(), 1);
}

#[test]
fn mathworks_displayed_warning_only_and_identifier() {
    let mut f = Fixture::new(&[], &["dbcont"]);
    f.run("dbstop if warning Example:yes");
    f.run("warning('Example:no','no'); warning('off','Example:yes'); warning('Example:yes','hidden');");
    assert_eq!(f.prompts(), 0);
    f.run("warning('on','Example:yes'); warning('Example:yes','shown');");
    assert_eq!(f.prompts(), 1);
    assert!(f.text().contains("Warning: shown"));
}

#[test]
fn mathworks_naninf_binary_arithmetic_and_clean_statement() {
    let mut f = Fixture::new(&[], &["dbcont", "dbcont"]);
    f.run("dbstop if naninf");
    f.run("x=1/0;\ny=0/0;\nz=1+2;");
    assert_eq!(f.prompts(), 2, "{}", f.text());
    assert_eq!(scalar(&f.engine, "z"), 3.);
}

#[test]
fn mathworks_dbquit_from_trigger_and_batch_host() {
    let mut f = Fixture::new(&[], &["dbquit"]);
    f.run("dbstop if warning");
    f.run("warning('hello'); x=1;");
    assert!(!f.engine.variables.contains_key("x"));
    struct Batch;
    impl HostIo for Batch {
        fn read_line(&mut self, _: &str) -> Option<String> {
            panic!("unexpected read")
        }
    }
    let mut engine = Engine::default();
    engine.set_host_io(Some(Box::new(Batch)));
    let out = engine
        .execute("dbstop if warning; warning('one'); warning('two');")
        .unwrap();
    assert_eq!(
        out.output
            .iter()
            .filter(|line| line.contains("non-interactive runs do not pause"))
            .count(),
        1
    );
}

#[test]
fn regression_no_events_keeps_original_error_text() {
    let mut a = Engine::default();
    let mut b = Engine::default();
    b.execute("dbstop if error; dbclear if error").unwrap();
    assert_eq!(
        a.execute("error('Example:boom','bad')").unwrap_err(),
        b.execute("error('Example:boom','bad')").unwrap_err()
    );
}

#[test]
fn mathworks_uncaught_error_identifier_matching_and_quit() {
    let mut f = Fixture::new(&[], &["dbquit"]);
    f.run("dbstop if error Example:yes");
    assert!(
        f.engine
            .execute("error('Example:no','no')")
            .unwrap_err()
            .contains("no")
    );
    assert_eq!(f.prompts(), 0);
    // The message appears at the stop; quitting returns to the prompt.
    f.run("error('Example:yes','yes'); x=1;");
    assert_eq!(f.prompts(), 1);
    assert_eq!(f.text().matches("Error: yes").count(), 1, "{}", f.text());
    assert!(!f.engine.variables.contains_key("x"));
}

#[test]
fn mathworks_quit_from_caught_error_aborts_before_catch() {
    let mut f = Fixture::new(&[], &["dbquit"]);
    f.run("dbstop if caught error");
    f.run("try; error('bad'); catch; x=42; end");
    assert_eq!(f.prompts(), 1);
    assert!(!f.engine.variables.contains_key("x"));
}

#[test]
fn dbstop_if_error_survives_k_prompt_try_catch() {
    let mut f = Fixture::new(
        &[(
            "caller_err.m",
            "function y = caller_err()\ny = inner_err();\nend\nfunction y = inner_err()\nerror('Test:boom', 'boom');\nend\n",
        )],
        &["try; error('x'); catch; end", "dbcont"],
    );
    f.run("dbstop if error");
    let err = f.engine.execute("caller_err()").unwrap_err();
    assert!(err.contains("boom"), "{err}");
    assert_eq!(f.prompts(), 2);
    assert_eq!(
        f.stops().len(),
        1,
        "must not stop again in caller after K>> try/catch: {:?}",
        f.stops()
    );
}
