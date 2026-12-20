//! Browser-mode debugger tests: blocking debugger commands fail with
//! `matrust:debugger:browser`, `dbstatus` returns an empty struct, and
//! `dbstack` continues to work.
use matrust::{Array, Engine, HostIo};

struct BrowserHost;

impl HostIo for BrowserHost {
    fn read_line(&mut self, _prompt: &str) -> Option<String> {
        None
    }

    fn is_browser(&self) -> bool {
        true
    }
}

fn browser_engine() -> Engine {
    let mut engine = Engine::default();
    engine.set_host_io(Some(Box::new(BrowserHost)));
    engine
}

#[test]
fn browser_debugger_commands_fail_with_browser_identifier() {
    let mut engine = browser_engine();
    let commands = [
        ("dbstop", "dbstop if error"),
        ("dbclear", "dbclear all"),
        ("dbcont", "dbcont"),
        ("dbstep", "dbstep"),
        ("dbquit", "dbquit"),
        ("dbup", "dbup"),
        ("dbdown", "dbdown"),
        ("keyboard", "keyboard"),
    ];
    for (name, stmt) in commands {
        let expected_msg = format!("{name} is not available in the browser");
        let err = engine
            .execute(stmt)
            .expect_err(&format!("{stmt} must error in browser mode"));
        assert!(
            err.contains(&expected_msg),
            "{stmt}: expected {expected_msg:?}, got {err:?}"
        );

        let catch_script = format!(
            "got_id = ''; got_msg = '';\ntry\n    {stmt}\ncatch err\n    got_id = err.identifier;\n    got_msg = err.message;\nend"
        );
        engine
            .execute(&catch_script)
            .unwrap_or_else(|e| panic!("try/catch for {stmt} failed: {e}"));
        let got_id = match engine.array("got_id").unwrap() {
            Array::Character(c) => c.to_utf8(&engine.cancellation()).unwrap(),
            other => panic!("expected char identifier for {stmt}, got {other:?}"),
        };
        let got_msg = match engine.array("got_msg").unwrap() {
            Array::Character(c) => c.to_utf8(&engine.cancellation()).unwrap(),
            other => panic!("expected char message for {stmt}, got {other:?}"),
        };
        assert_eq!(got_id, "matrust:debugger:browser", "identifier for {stmt}");
        assert_eq!(got_msg, expected_msg, "message for {stmt}");
    }
}

#[test]
fn browser_dbstatus_returns_empty_struct_and_statement_is_silent() {
    let mut engine = browser_engine();
    let out = engine.execute("dbstatus").unwrap();
    assert!(
        out.output.is_empty(),
        "statement dbstatus should be silent: {:?}",
        out.output
    );

    engine.execute("s = dbstatus();").unwrap();
    let s = engine.array("s").expect("s must exist");
    match s {
        Array::Struct(st) => {
            assert_eq!(st.rows(), 0);
            assert_eq!(st.cols(), 1);
            for field in [
                "name",
                "file",
                "line",
                "anonymous",
                "expression",
                "cond",
                "identifier",
            ] {
                assert!(
                    st.field_index(field).is_some(),
                    "empty dbstatus struct missing field {field}"
                );
            }
        }
        other => panic!("expected StructArray from dbstatus(), got {other:?}"),
    }
}

#[test]
fn browser_dbstack_works() {
    let mut engine = browser_engine();
    engine.execute("st = dbstack();").unwrap();
    match engine.array("st").expect("st must exist") {
        Array::Struct(st) => {
            assert_eq!(st.rows(), 0);
            assert!(st.field_index("name").is_some());
            assert!(st.field_index("file").is_some());
            assert!(st.field_index("line").is_some());
        }
        other => panic!("expected StructArray from dbstack(), got {other:?}"),
    }

    let script = "res = probe_stack();\nfunction n = probe_stack()\n    st = dbstack();\n    n = numel(st);\nend\n";
    engine.execute_script(script).unwrap();
    let res = engine.array("res").expect("res must exist");
    assert_eq!(res.scalar(0, 0).unwrap().into_real().unwrap(), 1.0);
}
