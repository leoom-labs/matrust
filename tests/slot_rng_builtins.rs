//! Slot-loop `randn` and `size(v, d)`: every printed bit and the generator
//! stream after the loop equal the general path (`MATRUST_SLOT_LOOPS=0`), and
//! `MATRUST_SLOT_TRACE=1` shows the statements stayed in the slot form.
use std::path::{Path, PathBuf};

struct Folder(PathBuf);
impl Folder {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("matrust-slotrng-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// (exit ok, stdout, stderr) of `source` run by the CLI in `dir`.
fn cli(dir: &Path, source: &str, slots: &str) -> (bool, String, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_matrust"))
        .current_dir(dir)
        .arg("--eval")
        .arg(source)
        .env("MATRUST_SLOT_LOOPS", slots)
        .env("MATRUST_SLOT_TRACE", "1")
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// Same stdout on both paths (both succeed); returns the slot trace lines.
fn same(dir: &Path, source: &str) -> Vec<String> {
    let (ok_off, off, err_off) = cli(dir, source, "0");
    let (ok_on, on, err_on) = cli(dir, source, "1");
    assert!(ok_off && ok_on, "exit: {err_off} / {err_on}");
    assert!(off.lines().count() > 2, "too little output: {off}");
    assert_eq!(on, off, "stdout differs\ntrace:\n{err_on}");
    err_on
        .lines()
        .filter(|l| l.starts_with("slot-trace:"))
        .map(str::to_string)
        .collect()
}
fn kind(trace: &[String], kind: &str) -> usize {
    trace
        .iter()
        .filter(|l| l.starts_with(&format!("slot-trace: {kind} ")))
        .count()
}

#[test]
fn slot_randn_matches_general_stream() {
    let dir = Folder::new("stream");
    for draw in ["randn(1)", "randn", "randn(1,1)", "randn(size(Q,1),1)"] {
        // 500 draws cross a twister refill while the statement holds its mark.
        let source = format!(
            "rng(7); Q=1; x=zeros(1,500); for k=2:500, x(k)=x(k-1)+0.1*{draw}; end; y=rand;\n\
             s=0; for k=1:300, d=0.5*{draw}; s=s+d*d; end; z=rand;\n\
             disp(num2hex([x y s z]'));"
        );
        let trace = same(&dir.0, &source);
        assert!(
            !trace
                .iter()
                .any(|l| l.contains("call:randn") || l.contains("call:size")),
            "{draw}: {trace:?}"
        );
        assert_eq!(
            kind(&trace, "general") + kind(&trace, "guard"),
            0,
            "{draw}: {trace:?}"
        );
        assert_eq!(kind(&trace, "reject"), 0, "{draw}: {trace:?}");
    }
}

#[test]
fn slot_randn_guard_rollback_keeps_stream() {
    let dir = Folder::new("rollback");
    // `randn(n,1)` with n = 2 fails its guard after the statement drew: the
    // first statement after `rng` also refills the twister while marked.
    let first = "rng(5); n=2; t=zeros(1,40); for k=1:40, r=randn(1)+randn(n,1); n=1+(mod(k,3)==0); t(k)=r(1); end; y=rand;\n\
                 disp(num2hex([t y]'));";
    let trace = same(&dir.0, first);
    assert!(kind(&trace, "guard") > 0, "{trace:?}");
    // Many rolled-back draws per statement (more than one refill overall), then
    // a non-scalar operand after the draws (`w` becomes 1x2).
    let many = "rng(11); w=0; t=zeros(1,120); for k=1:120, r=randn+randn+randn+randn+randn+randn+randn(1,1)*w; \
                if mod(k,4)==0, w=[1 2]; else, w=0.5; end; t(k)=r(1); end; y=rand; z=randn;\n\
                disp(num2hex([t y z]'));";
    let trace = same(&dir.0, many);
    assert!(kind(&trace, "guard") > 0, "{trace:?}");
}

#[test]
fn slot_size_of_slot_stays_in_slot_form() {
    let dir = Folder::new("size");
    let source = "Q=eye(3); A=zeros(2,5); q=4; s=0; for k=1:50, s=s+k*size(Q,1)+size(A,2)/k-size(q,1)*size(A,1); end;\n\
                  disp(num2hex([s 0 1]'));";
    let trace = same(&dir.0, source);
    assert!(!trace.iter().any(|l| l.contains("call:size")), "{trace:?}");
    assert_eq!(
        kind(&trace, "general") + kind(&trace, "guard") + kind(&trace, "reject"),
        0,
        "{trace:?}"
    );
}
