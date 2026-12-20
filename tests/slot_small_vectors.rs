//! Slot-loop small column vectors: `x(:, j) = v` with R <= 4 rows, vector
//! +/-, scalar * vector, vector * or / scalar and `M * v` give every printed
//! bit the general path (`MATRUST_SLOT_LOOPS=0`) gives, and
//! `MATRUST_SLOT_TRACE=1` shows the statements stayed in the slot form.
use std::path::{Path, PathBuf};

struct Folder(PathBuf);
impl Folder {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("matrust-slotvec-{tag}-{}", std::process::id()));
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
fn all_slot(trace: &[String], what: &str) {
    assert_eq!(
        kind(trace, "general") + kind(trace, "guard") + kind(trace, "reject"),
        0,
        "{what}: {trace:?}"
    );
}

#[test]
fn slot_small_vector_em_step_matches_general() {
    let dir = Folder::new("em");
    let source = "A=[0 1; -1 -1]; B=[0;1]; db=0.1; x=zeros(2,1001); x(:,1)=[1;0]; t=0:0.01:10;\n\
                  for k=2:numel(t), dt=t(k)-t(k-1); x(:,k)=x(:,k-1)+(A*x(:,k-1))*dt+B*db; end\n\
                  disp(num2hex(x(:)));";
    let trace = same(&dir.0, source);
    all_slot(&trace, "em step");
}

#[test]
fn slot_small_vector_guard_falls_back() {
    let dir = Folder::new("guard");
    // x gains a third row mid-loop: the 2-row shape guard fires, the general
    // path runs the 3-row statements.
    let grow_rows = "A=[0 1; -1 -1]; B=[0;1]; db=0.1; x=zeros(2,200); x(:,1)=[1;0];\n\
                     for k=2:200, if k==60, x=[x; ones(1,200)]; A=[A [0;0]; 0 0 0.5]; B=[B; 1]; end;\n\
                     x(:,k)=x(:,k-1)+(A*x(:,k-1))*0.01+B*db; end\n\
                     disp(num2hex(x(:)));";
    let trace = same(&dir.0, grow_rows);
    assert!(
        trace.iter().any(|l| l.contains("vector-shape")),
        "{trace:?}"
    );
    // Five rows: outside the small forms, the statement stays General (a
    // body of only General statements rejects the whole loop).
    let five = "M=0.1*magic(5); x=zeros(5,100); x(:,1)=(1:5)';\n\
                for k=2:100, x(:,k)=x(:,k-1)-(M*x(:,k-1))*0.01; end\n\
                disp(num2hex(x(:)));";
    let trace = same(&dir.0, five);
    assert!(trace.iter().any(|l| l.contains("colon-index")), "{trace:?}");
    // The column runs past the end: the store grows x on the general path,
    // later stores write the grown matrix.
    let grow_cols = "B=[0.5;-0.25]; x=zeros(2,10); x(:,1)=[1;2];\n\
                     for k=2:40, x(:,k)=x(:,k-1)/3+B*k; end\n\
                     disp(num2hex(x(:))); disp(size(x));";
    let trace = same(&dir.0, grow_cols);
    assert!(kind(&trace, "guard") > 0, "{trace:?}");
    // Shared storage (`y = x` before the loop): y keeps its values.
    let shared = "x=zeros(2,50); y=x; for k=2:50, x(:,k)=x(:,k-1)+[1;-k]; end\n\
                  disp(num2hex([x(:); y(:)]));";
    let trace = same(&dir.0, shared);
    assert_eq!(kind(&trace, "general"), 0, "{trace:?}");
    // One draw for the whole vector: never repeated per row.
    let draw = "rng(3); B=[1;2]; x=zeros(2,60); for k=2:60, x(:,k)=x(:,k-1)+B*randn; end; y=rand;\n\
                disp(num2hex([x(:); y]));";
    same(&dir.0, draw);
    // A wrong-sized right side errors the same way on both paths.
    let (ok_off, _, err_off) = cli(
        &dir.0,
        "x=zeros(2,5); v=[1;2;3]; for k=2:5, x(:,k)=v+v; end",
        "0",
    );
    let (ok_on, _, err_on) = cli(
        &dir.0,
        "x=zeros(2,5); v=[1;2;3]; for k=2:5, x(:,k)=v+v; end",
        "1",
    );
    assert!(!ok_off && !ok_on, "{err_off} / {err_on}");
    // Same diagnostic text on both paths (trace lines aside).
    let text = |e: &str| {
        e.lines()
            .filter(|l| !l.starts_with("slot-trace:"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(text(&err_on), text(&err_off));
    assert!(
        text(&err_off).contains("matching element counts"),
        "{err_off}"
    );
}

#[test]
fn slot_small_vector_three_and_four_rows_match_general() {
    let dir = Folder::new("rows34");
    // Products whose rounding depends on the summation order of `M * v`.
    let three = "M=[0.31 -0.47 0.113; 0.29 1/3 -0.61; -0.73 0.37 pi/50]; h=1/7;\n\
                 x=zeros(3,400); x(:,1)=[1/3; -2/7; 1e-3];\n\
                 for k=2:400, x(:,k)=x(:,k-1)-h*(M*x(:,k-1))+[h; -h; 2*h]/k; end\n\
                 disp(num2hex(x(:)));";
    let trace = same(&dir.0, three);
    all_slot(&trace, "three rows");
    let four = "M=[0.11 -0.4 1e-8 0.3; 0.2 1/3 -0.6 1e5; -0.7 0.37 0.05 -1/9; 0.9 -0.1 1/11 0.2];\n\
                x=zeros(4,300); x(:,1)=[1/3; -2/7; 1e-3; 5]; d=0.003;\n\
                for k=2:300, x(:,k)=-(M*x(:,k-1))*d+x(:,k-1)-[d 0 0 d; 0 d 0 0; 0 0 d 0; 0 0 0 d]*x(:,k-1); end\n\
                disp(num2hex(x(:)));";
    let trace = same(&dir.0, four);
    all_slot(&trace, "four rows");
}

#[test]
fn slot_small_vector_literal_names_are_rechecked_on_reuse() {
    // The inner loop is compiled once and reused; `pi` becomes a variable in
    // between, so the reused `[pi; k]` must read the variable (7), not the
    // built-in.
    let dir = Folder::new("shadow");
    let source = "r = zeros(1, 2); \
        for t = 1:2, if t == 2, pi = 7; end; x = zeros(2, 3); \
        for k = 1:3, x(:, k) = [pi; k]; end; r(t) = x(1, 3); end; \
        fprintf('%.17g\\n', r); disp(r(2) == 7)";
    let (ok, out, err) = cli(&dir.0, source, "1");
    assert!(ok, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "3.1415926535897931", "{out}");
    assert_eq!(lines[1], "7", "{out}");
    assert_eq!(lines[2].trim(), "1", "{out}");
    same(&dir.0, source);
}

#[test]
fn slot_small_vector_nested_products_stay_bounded() {
    // Twelve nested 4x4 products would copy operand trees 4^12 times per
    // element; the lowering must give up (or stay small) and still match.
    let dir = Folder::new("nested");
    let mut product = "v".to_string();
    for _ in 0..12 {
        product = format!("M*({product})");
    }
    let source = format!(
        "M = eye(4); v = [1; 2; 3; 4]; x = zeros(4, 3); \
        for k = 1:3, x(:, k) = {product}; end; fprintf('%.17g\\n', x(:, 3));"
    );
    let started = std::time::Instant::now();
    same(&dir.0, &source);
    assert!(
        started.elapsed().as_secs() < 30,
        "lowering took {:?}",
        started.elapsed()
    );
}
