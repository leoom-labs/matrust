//! Inlined handle calls in slot loops: every result bit equals the general
//! path (`MATRUST_SLOT_LOOPS=0`), and `MATRUST_SLOT_TRACE=1` shows the inline
//! path was taken (or rejected with the expected `inline:` reason).
use std::path::{Path, PathBuf};

/// A fresh temporary folder holding `files` (name, text); the CLI runs there.
struct Folder(PathBuf);
impl Folder {
    fn new(tag: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("matrust-inline-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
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
    cli_args(dir, source, slots, &[])
}
fn cli_args(dir: &Path, source: &str, slots: &str, extra: &[&str]) -> (bool, String, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_matrust"))
        .current_dir(dir)
        .args(extra)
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

/// Runs `source` on the general path and with slot loops; the printed output
/// (num2hex of every element) and the exit status must be equal. Returns
/// (slot stdout, slot trace lines).
fn same(dir: &Path, source: &str) -> (String, Vec<String>) {
    let (ok_off, off, err_off) = cli(dir, source, "0");
    let (ok_on, on, err_on) = cli(dir, source, "1");
    assert_eq!(ok_off, ok_on, "exit status: {err_off} / {err_on}");
    assert_eq!(on, off, "stdout differs\ntrace:\n{err_on}");
    if !ok_on {
        // The error text (last stderr line) must be the general path's.
        let last = |e: &str| {
            e.lines()
                .filter(|l| !l.starts_with("slot-trace:"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(last(&err_on), last(&err_off));
    }
    let trace = err_on
        .lines()
        .filter(|l| l.starts_with("slot-trace:"))
        .map(str::to_string)
        .collect();
    (on, trace)
}
fn has(trace: &[String], kind: &str, reason: &str) -> bool {
    trace
        .iter()
        .any(|l| l.starts_with(&format!("slot-trace: {kind} ")) && l.ends_with(reason))
}
fn count(trace: &[String], kind: &str, reason: &str) -> usize {
    trace
        .iter()
        .filter(|l| l.starts_with(&format!("slot-trace: {kind} ")) && l.ends_with(reason))
        .count()
}

const AIYAGARI: &str = "function F=Aiyagari1994_ReturnFn(aprime, a, z,alpha,delta,mu,r)\n% The return function is essentially the combination of the utility function and the constraints.\n\nF=-Inf;\n\nw=(1-alpha)*((r+delta)/alpha)^(alpha/(alpha-1));\n\nc=w*z+(1+r)*a-aprime; % Budget Constraint\n% c=w l_t+(1+r)a_t-a_{t+1}\n\nif c>0\n    if mu==1\n        F=log(c);\n    else\n        F=(c^(1-mu) -1)/(1-mu);\n    end\nend\n\nend";

fn aiyagari_script(mu: &str) -> String {
    format!(
        "n=9; a_grid=4*linspace(0,1,n)'.^3; z_gridvals=[0.4;1;1.7];\n\
         Params=[0.36 0.08 {mu} 0.03];\n\
         ReturnFn=@(aprime,a,z,alpha,delta,mu,r) Aiyagari1994_ReturnFn(aprime,a,z,alpha,delta,mu,r);\n\
         ReturnFnParamsCell=num2cell(Params)';\n\
         N_a=n; N_z=3; Fmatrix=zeros(N_a,N_a,N_z);\n\
         for i3=1:N_z\n\
          Fmatrix_z=zeros(N_a,N_a);\n\
          for i2=1:N_a\n\
           for i1=1:N_a\n\
            Fmatrix_z(i1,i2)=ReturnFn(a_grid(i1),a_grid(i2),z_gridvals(i3),ReturnFnParamsCell{{:}});\n\
           end\n\
          end\n\
          Fmatrix(:,:,i3)=Fmatrix_z;\n\
         end\n\
         disp(num2hex(Fmatrix(:)));\n"
    )
}

#[test]
fn inline_aiyagari_shape_matches_general_bits() {
    let dir = Folder::new("aiyagari", &[("Aiyagari1994_ReturnFn.m", AIYAGARI)]);
    for mu in ["1", "2", "0.5"] {
        let (out, trace) = same(&dir.0, &aiyagari_script(mu));
        // c<=0 (-Inf) and c>0 (finite) both occur.
        assert!(out.lines().any(|l| l == "fff0000000000000"), "{out}");
        assert!(out.lines().any(|l| l != "fff0000000000000"), "{out}");
        assert_eq!(out.lines().count(), 9 * 9 * 3);
        assert!(has(&trace, "inline", "inline"), "mu={mu}: {trace:?}");
        assert!(!trace.iter().any(|l| l.contains(" guard ")), "{trace:?}");
    }
}

#[test]
fn inline_named_handle_and_captured_scalars() {
    let dir = Folder::new(
        "named",
        &[(
            "lin2.m",
            "function y=lin2(x,k)\n y=k*x+1;\n if y<0\n  y=-y;\n elseif y==0\n  y=NaN;\n end\nend\n",
        )],
    );
    let source = "f=@lin2; a=2.5; b=-0.125; g=@(x,y) a*x+b*y^2-pi;\n\
        x=linspace(-3,3,13); y=zeros(1,13); w=zeros(1,13);\n\
        for k=1:13\n y(k)=f(x(k),-0.5);\n w(k)=g(x(k),k);\nend\n\
        disp(num2hex([y w]'));";
    let (out, trace) = same(&dir.0, source);
    assert_eq!(out.lines().count(), 26);
    assert_eq!(count(&trace, "inline", "inline"), 2, "{trace:?}");
}

#[test]
fn inline_cell_expansion_and_scalar_assignment() {
    let dir = Folder::new(
        "cell",
        &[(
            "sum3.m",
            "function s=sum3(a,b,c)\n t=a*b;\n s=t-c/3;\nend\n",
        )],
    );
    let source = "C=num2cell([1.5 -2])'; h=@(x,p,q) sum3(x,p,q); s=0;\n\
        for k=1:20\n v=h(k/7,C{:}); s=s+v;\nend\n\
        disp(num2hex([s v]'));";
    let (_, trace) = same(&dir.0, source);
    assert!(has(&trace, "inline", "inline"), "{trace:?}");
}

#[test]
fn inline_log_of_negative_gives_the_general_complex_result() {
    let dir = Folder::new(
        "log",
        &[("logf.m", "function y=logf(x)\ny=log(x)+1;\nend\n")],
    );
    let source = "f=@(x) logf(x); x=[3 2 1 -1 -2 0.5]; y=zeros(1,6);\n\
        for k=1:6\n y(k)=f(x(k));\nend\n\
        disp(isreal(y)); disp(num2hex(real(y)')); disp(num2hex(imag(y)'));";
    let (out, trace) = same(&dir.0, source);
    assert_eq!(out.lines().next().map(str::trim), Some("0"), "{out}");
    assert!(has(&trace, "inline", "inline"), "{trace:?}");
    // The statement fell back to the general call at the first negative.
    assert!(trace.iter().any(|l| l.contains(" guard ")), "{trace:?}");
}

#[test]
fn inline_callee_error_is_the_general_error() {
    let dir = Folder::new("error", &[("sq.m", "function y=sq(x)\ny=x^2+1;\nend\n")]);
    // k==3 passes a 1x3 matrix: the slot form guards (non-scalar), the
    // general call raises the callee's error.
    let source = "f=@sq; y=zeros(1,3); z=0;\nfor k=1:3\n z=k; if k==3; z=[1 2 3]; end\n y(k)=f(z);\nend\ndisp(y);";
    let (ok, _, _) = cli(&dir.0, source, "1");
    assert!(!ok);
    let (_, trace) = same(&dir.0, source);
    assert!(has(&trace, "inline", "inline"), "{trace:?}");
}

#[test]
fn inline_edited_function_file_is_not_reused_after_rehash() {
    for refresh in ["rehash", "clear functions"] {
        let dir = Folder::new(
            "edit",
            &[("edit_me.m", "function y=edit_me(x)\ny=x+1;\nend\n")],
        );
        // `refresh` is a name observer: the outer loop runs on the general
        // path and the inner loop is entered (cache checked) twice.
        let source = format!(
            "f=@(x) edit_me(x); y=zeros(2,4);\n\
             for pass=1:2\n\
              if pass==2\n\
               fid=fopen('edit_me.m','w'); fprintf(fid,'function y=edit_me(x)\\ny=x+20;\\nend\\n'); fclose(fid);\n\
               {refresh};\n\
              end\n\
              for k=1:4\n\
               y(pass,k)=f(k);\n\
              end\n\
             end\n\
             disp(num2hex(y(:)));\n\
             fid=fopen('edit_me.m','w'); fprintf(fid,'function y=edit_me(x)\\ny=x+1;\\nend\\n'); fclose(fid);"
        );
        std::fs::write(
            dir.0.join("edit_me.m"),
            "function y=edit_me(x)\ny=x+1;\nend\n",
        )
        .unwrap();
        let (out, trace) = same(&dir.0, &source);
        // Pass 2 sees the edited file (21 = 1 + 20).
        assert!(
            out.lines().any(|l| l == "4035000000000000"),
            "{refresh}: {out}"
        );
        assert_eq!(count(&trace, "inline", "inline"), 2, "{refresh}: {trace:?}");
    }
}

#[test]
fn inline_reassigned_handle_compiles_again() {
    let dir = Folder::new(
        "reassign",
        &[(
            "setf.m",
            "function setf()\nassignin('caller','f',@(x) x+100);\nend\n",
        )],
    );
    // Outer loop on the general path (dead `eval`): the inner loop's cached
    // plan or rejection must follow the handle value.
    let source = "f=@(x) x*2; y=zeros(4,3);\n\
        for pass=1:4\n\
         if false; eval(''); end\n\
         if pass==2; f=@(x) x*3; end\n\
         if pass==3; f=@(varargin) varargin{1}*5; end\n\
         if pass==4; f=@(x) x-1; end\n\
         for k=1:3\n\
          y(pass,k)=f(k);\n\
         end\n\
        end\n\
        disp(num2hex(y(:)));";
    let (_, trace) = same(&dir.0, source);
    assert_eq!(count(&trace, "inline", "inline"), 3, "{trace:?}");
    assert!(has(&trace, "reject", "inline:varargin"), "{trace:?}");
    // In one slot plan: a General statement's callee replaces the handle;
    // the inlined statement must not keep the old one.
    let source = "f=@(x) x*2; y=zeros(1,6);\n\
        for k=1:6\n\
         if k==4; setf(); end\n\
         y(k)=f(k);\n\
        end\n\
        disp(num2hex(y'));";
    let (_, trace) = same(&dir.0, source);
    assert!(has(&trace, "inline", "inline"), "{trace:?}");
    assert!(
        trace.iter().any(|l| l.contains("resume-inline-dep:f")),
        "{trace:?}"
    );
}

#[test]
fn inline_reject_reasons() {
    let dir = Folder::new(
        "reasons",
        &[
            ("vin.m", "function y=vin(varargin)\ny=varargin{1}+1;\nend\n"),
            ("disp1.m", "function y=disp1(x)\ny=x+1\nend\n"),
            ("glob1.m", "function y=glob1(x)\nglobal G\ny=x+G;\nend\n"),
        ],
    );
    for (callee, reason) in [
        ("vin", "inline:varargin"),
        ("disp1", "inline:display"),
        ("glob1", "inline:global"),
    ] {
        let source = format!(
            "global G; G=3; f=@{callee}; y=zeros(1,3);\nfor k=1:3\n y(k)=f(k);\nend\ndisp(num2hex(y'));"
        );
        let (_, trace) = same(&dir.0, &source);
        assert!(has(&trace, "reject", reason), "{callee}: {trace:?}");
        assert!(!has(&trace, "inline", "inline"), "{callee}: {trace:?}");
    }
}

#[test]
fn inline_step_accounting_matches_general_max_steps() {
    let dir = Folder::new(
        "steps",
        &[
            (
                "f4.m",
                "function y=f4(x)\n a=x+1;\n b=a*2;\n c=b-3;\n y=c/4;\nend\n",
            ),
            (
                "lin2.m",
                "function y=lin2(x,k)\n y=k*x+1;\n if y<0\n  y=-y;\n elseif y==0\n  y=NaN;\n end\nend\n",
            ),
        ],
    );

    // Straight-line leaf file: 600 calls * 4 callee steps = 2400 extra steps.
    // Top-level: f=@f4 (1) + y=zeros (1) + for entry (1) + 600*(iter (1) + assign (1) + callee (4)) = 3603.
    let straight = "f=@f4; y=zeros(1,600); for k=1:600; y(k)=f(k); end;";
    let check_boundary = |source: &str, exact: usize| {
        let limit = exact.to_string();
        let under = (exact - 1).to_string();
        for slots in ["0", "1"] {
            let (ok, _, err) = cli_args(&dir.0, source, slots, &["--max-steps", &limit]);
            assert!(ok, "slots={slots} at {limit} failed: {err}");
            if slots == "1" {
                assert!(
                    err.lines()
                        .any(|l| l.starts_with("slot-trace: inline ") && l.ends_with("inline")),
                    "{err}"
                );
            }
            let (ok, _, err) = cli_args(&dir.0, source, slots, &["--max-steps", &under]);
            assert!(!ok, "slots={slots} at {under} should stop");
            assert!(err.contains("statement/loop steps"), "slots={slots}: {err}");
        }
    };
    check_boundary(straight, 3603);

    // Anonymous wrapper around straight-line leaf: anonymous adds 0, leaf adds 4.
    let anon_wrap = "f=@(x) f4(x); y=zeros(1,600); for k=1:600; y(k)=f(k); end;";
    check_boundary(anon_wrap, 3603);

    // Branching leaf file (`if` / `elseif` / `else`):
    // k=1..4 -> x = 1, 2, 3, 4; y = -0.5*x+1 = 0.5, 0, -0.5, -1.
    // Callee steps: k=1 -> 4 (neither), k=2 -> 5 (elseif), k=3 -> 4 (if), k=4 -> 4 (if) => 17.
    // Top-level: 2 (f, y) + 1 (for entry) + 4*(1 (iter) + 1 (assign)) + 17 (callee) = 28.
    let branching = "f=@lin2; y=zeros(1,4); for k=1:4; y(k)=f(k,-0.5); end;";
    check_boundary(branching, 28);
}

#[test]
fn inline_short_circuit_step_accounting_matches_general() {
    let dir = Folder::new(
        "short_circuit_steps",
        &[("f1.m", "function y=f1(x)\n y=x+2;\nend\n")],
    );
    let check_boundary = |source: &str, exact: usize| {
        let limit = exact.to_string();
        let under = (exact - 1).to_string();
        for slots in ["0", "1"] {
            let (ok, _, err) = cli_args(&dir.0, source, slots, &["--max-steps", &limit]);
            assert!(ok, "slots={slots} at {limit} failed: {err}");
            if slots == "1" {
                assert!(
                    err.lines()
                        .any(|l| l.starts_with("slot-trace: inline ") && l.ends_with("inline")),
                    "{err}"
                );
            }
            let (ok, _, err) = cli_args(&dir.0, source, slots, &["--max-steps", &under]);
            assert!(!ok, "slots={slots} at {under} should stop");
            assert!(err.contains("statement/loop steps"), "slots={slots}: {err}");
        }
    };
    // Top-level: f=@f1 (1) + y=0 (1) + for entry (1) + 4*(iter (1) + assign (1)) = 11.
    // Skipped by `&&` / `||`: 0 callee steps -> exact 11.
    check_boundary("f=@f1; y=0; for k=1:4; y=0 && f(k); end;", 11);
    check_boundary("f=@f1; y=0; for k=1:4; y=1 || f(k); end;", 11);
    // Taken on every iteration: +4 callee steps -> exact 15.
    check_boundary("f=@f1; y=0; for k=1:4; y=1 && f(k); end;", 15);
    // Taken on half the iterations (k=3, 4): +2 callee steps -> exact 13.
    check_boundary("f=@f1; y=0; for k=1:4; y=(k>2) && f(k); end;", 13);
    check_boundary("f=@f1; y=0; for k=1:4; y=(k<=2) || f(k); end;", 13);
}

#[test]
fn inline_block_depth_matches_general() {
    let dir = Folder::new(
        "block_depth",
        &[
            ("f1.m", "function y=f1(x)\n y=x+2;\nend\n"),
            (
                "f_if.m",
                "function y=f_if(x)\n if x>0\n  y=x+2;\n else\n  y=0;\n end\nend\n",
            ),
        ],
    );
    let make_script = |n: usize, callee: &str| {
        let leaf_block = format!("f = @{callee};\nfor k = 1:1\n y = f(k);\nend\ndisp(y);\n");
        format!(
            "driver({n});\n\
             function driver(n)\n\
              if 1\n\
               if 1\n\
                if 1\n\
                 if 1\n\
                  if n > 0\n\
                   driver(n-1);\n\
                  else\n\
                   {leaf_block}\
                  end\n\
                 end\n\
                end\n\
               end\n\
              end\n\
             end\n"
        )
    };
    // n=20 reaches statement_depth=127 at `for k=1:1`, 128 inside `for`, 129 in `f1` (> 128).
    let deep = make_script(20, "f1");
    for slots in ["0", "1"] {
        let (ok, _, err) = cli_args(&dir.0, &deep, slots, &[]);
        assert!(!ok, "slots={slots} should fail depth check");
        assert!(
            err.contains("Combined block/function execution exceeds 128 levels"),
            "slots={slots}: {err}"
        );
        if slots == "1" {
            assert!(
                err.lines()
                    .any(|l| l.starts_with("slot-trace: reject ")
                        && l.ends_with("inline:block-depth")),
                "expected inline:block-depth reject trace: {err}"
            );
        }
    }
    // n=19 reaches statement_depth=121 at `for k=1:1`, 123 in `f1` (<= 128): succeeds and inlines.
    let ok_src = make_script(19, "f1");
    let (out, trace) = same(&dir.0, &ok_src);
    assert_eq!(out.trim(), "3");
    assert!(has(&trace, "inline", "inline"), "{trace:?}");

    // Leaf with internal `if` needs 2 block levels (body + if-branch): at depth 126 + for(1) + 2 = 129 > 128.
    let deep_if = "driver(19);\n\
        function driver(n)\n\
         if 1; if 1; if 1; if 1\n\
          if n > 0\n\
           driver(n-1);\n\
          else\n\
           if 1; if 1; if 1; if 1; if 1\n\
            f = @f_if;\n\
            for k = 1:1\n\
             y = f(k);\n\
            end\n\
            disp(y);\n\
           end; end; end; end; end\n\
          end\n\
         end; end; end; end\n\
        end\n";
    for slots in ["0", "1"] {
        let (ok, _, err) = cli_args(&dir.0, deep_if, slots, &[]);
        assert!(!ok, "slots={slots} with f_if should fail depth check");
        assert!(
            err.contains("Combined block/function execution exceeds 128 levels"),
            "slots={slots}: {err}"
        );
    }
}

#[test]
fn inline_eval_units_matches_general() {
    use matrust::{Engine, engine::Limits};

    if let Some(dir) = std::env::var_os("MATRUST_INLINE_EVAL_UNITS_CHILD") {
        let dir = PathBuf::from(dir);
        let run_case = |setup: &str, body: &str, units: usize| -> Result<f64, String> {
            let mut engine = Engine::with_limits(Limits::local());
            engine.set_file_directory(&dir).unwrap();
            engine.execute(setup).unwrap();
            engine.limits_set(Limits {
                evaluation_units: Some(units),
                ..Limits::local()
            });
            match engine.execute(body) {
                Ok(_) => Ok(engine.variables["y"].data()[0]),
                Err(_) => Err(engine.diagnostic.as_ref().unwrap().message.clone()),
            }
        };

        // 1. Exact repro: f=@(x) x+x+x+x; evaluation_units=Some(4) -> error; boundary 7 err / 8 ok.
        let e4 = run_case("f=@(x) x+x+x+x;", "for k=1:1; y=f(k); end;", 4).unwrap_err();
        let e7 = run_case("f=@(x) x+x+x+x;", "for k=1:1; y=f(k); end;", 7).unwrap_err();
        let v8 = run_case("f=@(x) x+x+x+x;", "for k=1:1; y=f(k); end;", 8).unwrap();
        assert_eq!(v8, 4.0);

        // 2. Anonymous handle with caller prefix nodes: k+k (3) + arg k (1) + x+x (3) = 7.
        let ep6 = run_case("f=@(x) x+x;", "for k=1:1; y=k+k+f(k); end;", 6).unwrap_err();
        let vp7 = run_case("f=@(x) x+x;", "for k=1:1; y=k+k+f(k); end;", 7).unwrap();
        assert_eq!(vp7, 4.0);

        // 3. Leaf function file: y=x+x+x+x (7 nodes).
        let el4 = run_case("f=@big4;", "for k=1:1; y=f(k); end;", 4).unwrap_err();
        let el6 = run_case("f=@big4;", "for k=1:1; y=f(k); end;", 6).unwrap_err();
        let vl7 = run_case("f=@big4;", "for k=1:1; y=f(k); end;", 7).unwrap();
        assert_eq!(vl7, 4.0);

        // 4. Cached plan re-entered after limits_set lowers evaluation_units.
        let mut cached = Engine::with_limits(Limits::local());
        cached.set_file_directory(&dir).unwrap();
        cached.execute("f=@(x) x+x+x+x; y=run_cached(f);").unwrap();
        assert_eq!(cached.variables["y"].data()[0], 4.0);
        cached.limits_set(Limits {
            evaluation_units: Some(4),
            ..Limits::local()
        });
        cached.execute("y=run_cached(f);").unwrap_err();
        let ec4 = cached.diagnostic.as_ref().unwrap().message.clone();

        println!("RESULT:e4={e4}");
        println!("RESULT:e7={e7}");
        println!("RESULT:ep6={ep6}");
        println!("RESULT:el4={el4}");
        println!("RESULT:el6={el6}");
        println!("RESULT:ec4={ec4}");
        return;
    }

    let dir = Folder::new(
        "eval_units",
        &[
            ("big4.m", "function y=big4(x)\ny=x+x+x+x;\nend\n"),
            (
                "run_cached.m",
                "function y=run_cached(f)\ny=0;\nfor k=1:1\n y=f(k);\nend\nend\n",
            ),
        ],
    );
    let exe = std::env::current_exe().unwrap();
    let run_mode = |slots: &str| {
        let out = std::process::Command::new(&exe)
            .arg("inline_eval_units_matches_general")
            .arg("--nocapture")
            .env("MATRUST_INLINE_EVAL_UNITS_CHILD", &dir.0)
            .env("MATRUST_SLOT_LOOPS", slots)
            .env("MATRUST_SLOT_TRACE", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            out.status.success(),
            "slots={slots} child failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        let results: Vec<String> = stdout
            .lines()
            .filter(|l| l.starts_with("RESULT:"))
            .map(str::to_string)
            .collect();
        let trace: Vec<String> = stderr
            .lines()
            .filter(|l| l.starts_with("slot-trace:"))
            .map(str::to_string)
            .collect();
        (results, trace)
    };

    let (off_results, _) = run_mode("0");
    let (on_results, on_trace) = run_mode("1");
    assert_eq!(off_results.len(), 6, "{off_results:?}");
    assert_eq!(on_results, off_results, "errors differ between modes");
    assert!(
        has(&on_trace, "reject", "inline:eval-units"),
        "expected inline:eval-units reject trace: {on_trace:?}"
    );
    assert!(
        has(&on_trace, "inline", "inline"),
        "expected inline trace for within-limit cases: {on_trace:?}"
    );
}

#[test]
fn inline_step_budget_error_matches_general_file_and_line() {
    let dir = Folder::new(
        "step_error_line",
        &[(
            "leaf4.m",
            "function y=leaf4(x)\n a=x+1;\n b=a*2;\n c=b-3;\n y=c+4;\nend\n",
        )],
    );
    let strip_trace = |stderr: &str| -> String {
        stderr
            .lines()
            .filter(|l| !l.starts_with("slot-trace:"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let source = "f=@leaf4; y=zeros(1,4); for k=1:4; y(k)=f(k); end;";
    // Some limits run out at the caller line, others inside the callee; both paths must agree
    // on every limit, and at least one limit must stop inside leaf4.m.
    let mut in_callee = 0;
    for limit in ["6", "7", "8", "9"] {
        let (ok_off, _, err_off) = cli_args(&dir.0, source, "0", &["--max-steps", limit]);
        let (ok_on, _, err_on) = cli_args(&dir.0, source, "1", &["--max-steps", limit]);
        assert!(!ok_off && !ok_on, "limit={limit} should fail");
        let msg_off = strip_trace(&err_off);
        let msg_on = strip_trace(&err_on);
        in_callee += usize::from(msg_off.contains("leaf4.m): Line "));
        assert_eq!(
            msg_on, msg_off,
            "limit={limit} error differs between slots=1 and slots=0"
        );
    }
    assert!(in_callee > 0, "no limit stopped inside leaf4.m");
}

/// The `emfull` kernel of docs/corpus/fix-1209-speed-plan.md (Euler-Maruyama
/// with handles over 2x1 vectors), as a function file.
const EMFULL: &str = "function x = k_emfull(x, tspan)\n\
    g=1; eta=1; f=@(x,t) [0 1; -g -eta]*x; L=@(x,t) [0; 1]; Q=1; cQ=chol(Q,'lower');\n\
    for k=2:numel(tspan)\n\
      dt=tspan(k)-tspan(k-1);\n\
      db=sqrt(dt)*cQ*randn(size(Q,1),1); x(:,k)=x(:,k-1)+f(x(:,k-1),tspan(k-1))*dt+L(x(:,k-1),tspan(k-1))*db;\n\
    end\n\
    end\n";

#[test]
fn slot_inline_vector_handles_em_matches_general() {
    let dir = Folder::new("emfull", &[("k_emfull.m", EMFULL)]);
    let source = "rng(7); tspan=0:0.01:10; x=zeros(2,1001); x(:,1)=[1;0];\n\
        x=k_emfull(x, tspan);\n\
        disp(num2hex(x(:))); disp(num2hex(rand));";
    let (out, trace) = same(&dir.0, source);
    assert_eq!(out.lines().count(), 2 * 1001 + 1);
    assert!(
        !trace
            .iter()
            .any(|l| l.contains(" general ") || l.contains(" guard ") || l.contains(" reject ")),
        "{trace:?}"
    );
}

#[test]
fn slot_inline_vector_handle_shape_change_falls_back() {
    let dir = Folder::new(
        "vecshape",
        &[(
            "setf3.m",
            "function setf3()\nassignin('caller','f',@(x,t) [1 0; 0 1; 1 1]*x+t);\nend\n",
        )],
    );
    // A General statement replaces the handle by one returning 3x1: the
    // store must then fail exactly as on the general path.
    let source = "f=@(x,t) [0 1; -2 -0.5]*x+t; x=zeros(2,8); x(:,1)=[1;-1];\n\
        try\n\
         for k=2:8\n\
          if k==5; setf3(); end\n\
          x(:,k)=x(:,k-1)+f(x(:,k-1),k)*0.1;\n\
         end\n\
        catch err\n\
         disp(err.message);\n\
        end\n\
        disp(num2hex(x(:)));";
    let (out, trace) = same(&dir.0, source);
    assert_eq!(out.lines().count(), 17, "{out}");
    assert!(
        trace.iter().any(|l| l.contains("resume-inline-dep:f")),
        "{trace:?}"
    );
    // Reassigned in the loop (to a 3x1 result, then back to 2x1 with a
    // captured matrix of another size), and a 3-row argument.
    let source = "A=[0 1; -1 0]; f=@(x,t) A*x; x=zeros(2,9); x(:,1)=[1;2]; y=zeros(3,9);\n\
        for k=2:9\n\
         if k==4; f=@(x,t) [x; t]; end\n\
         if k==6; A=[1 2 3; 4 5 6]; f=@(x,t) A*[x; t]; end\n\
         if k<4 || k>=6\n\
          x(:,k)=x(:,k-1)+f(x(:,k-1),k)*0.5;\n\
         else\n\
          y(:,k)=f(x(:,k-1),k);\n\
         end\n\
        end\n\
        disp(num2hex([x(:); y(:)]));";
    let (out, _) = same(&dir.0, source);
    assert_eq!(out.lines().count(), 18 + 27, "{out}");
    let source = "B=[1 2; 3 4]; f=@(x) B*x; x=zeros(3,4); x(:,1)=[1;2;3];\n\
        try\n\
         for k=2:4\n\
          x(:,k)=f(x(:,k-1));\n\
         end\n\
        catch err\n\
         disp(err.message);\n\
        end\n\
        disp(num2hex(x(:)));";
    let (out, _) = same(&dir.0, source);
    assert_eq!(out.lines().count(), 13, "{out}");
}

#[test]
fn slot_inline_vector_handle_3x3_times_column_plus_scalar() {
    let dir = Folder::new("vec3", &[]);
    let source = "a=0.3; b=-1.7; c=1/3;\n\
        f=@(v,s) [1 a 0; -a 2 b; c -b pi]*v + s*c - 0.25;\n\
        h=@(v) -v.*c + [1e-3; -2e-3; 3e-3];\n\
        x=zeros(3,201); x(:,1)=[1;-0.5;0.25];\n\
        for k=2:201\n\
         x(:,k)=x(:,k-1)+f(x(:,k-1),k/100)*0.01+h(x(:,k-1))*0.001;\n\
        end\n\
        disp(num2hex(x(:)));";
    let (out, trace) = same(&dir.0, source);
    assert_eq!(out.lines().count(), 3 * 201);
    assert!(
        !trace
            .iter()
            .any(|l| l.contains(" general ") || l.contains(" guard ") || l.contains(" reject ")),
        "{trace:?}"
    );
}

#[test]
fn slot_inline_vector_handle_eval_depth_matches_general() {
    // Nested anonymous calls push evaluation_depth up to the 128 limit; the
    // vector-handle path must fail (or succeed) exactly where General does.
    let dir = Folder::new("vec_depth", &[]);
    let bodies = ["[1;2]", "[1;2]+1", "[1;2]+1+1", "[1;2]+1+1+1"];
    let mut failed = 0;
    for j in 56..=62 {
        for body in bodies {
            let chain: String = (0..j).map(|i| format!("a{}=@() a{i}();", i + 1)).collect();
            let source = format!(
                "a0=@() tst();{chain}disp(num2hex(a{j}()));\n\
                 function x=tst()\n x=zeros(2,1); f=@() {body};\n for k=1:1\n  x(:,k)=f();\n end\nend\n"
            );
            let (ok, _, _) = cli(&dir.0, &source, "0");
            failed += usize::from(!ok);
            same(&dir.0, &source);
        }
    }
    // The range must straddle the limit: some runs fail, some succeed.
    assert!(failed > 0 && failed < 7 * bodies.len(), "failed {failed}");
}

#[test]
fn slot_inline_short_circuit_still_evaluates_args() {
    // The general path (and Octave 10.3) evaluates `a(3)` before entering the
    // handle, so `true || z` in the body must not hide the index error.
    let dir = Folder::new("shortarg", &[]);
    let bad =
        "a=[1 2]; f=@(z) [1+(true||z);2]; x=zeros(2,1); for k=1:1; x(:,k)=f(a(3)); end; disp(x)";
    let (ok_off, _, err_off) = cli(&dir.0, bad, "0");
    assert!(!ok_off && err_off.contains("Index"), "{err_off}");
    same(&dir.0, bad);
    let (ok_on, _, _) = cli(&dir.0, bad, "1");
    assert!(!ok_on);
    // A valid argument still runs (and gives the general path's bits).
    let good = "a=[1 2 3]; f=@(z) [1+(true||z);2]; x=zeros(2,1); for k=1:1; x(:,k)=f(a(3)); end; disp(num2hex(x))";
    same(&dir.0, good);
    let g =
        "a=[1 2]; f=@(z) [1+(false&&z);2]; x=zeros(2,1); for k=1:1; x(:,k)=f(a(3)); end; disp(x)";
    let (ok, _, err) = cli(&dir.0, g, "1");
    assert!(!ok && err.contains("Index"), "{err}");
    same(&dir.0, g);
}

#[test]
fn slot_vector_handle_depth_limit_matches_general() {
    // 62 nested handles put the loop in `t` near the 128-level limit; the
    // vector names (and `size` arguments) must count like `Engine::eval`.
    let dir = Folder::new(
        "vdepth",
        &[
            (
                "t1211.m",
                "function x=t1211()\nx=zeros(2,1); v=[1;2];\nfor k=1:1, x(:,k)=v+v+v; end\nend\n",
            ),
            (
                "s1211.m",
                "function x=s1211()\nx=0; v=[1;2];\nfor k=1:1, x=size(v,1)+1; end\nend\n",
            ),
        ],
    );
    for f in ["t1211", "s1211"] {
        let source = format!("a=@() {f}(); for j=1:61, b=a; a=@() b(); end; disp(a());");
        let (ok_off, _, err_off) = cli(&dir.0, &source, "0");
        assert!(
            !ok_off && err_off.contains("exceeds 128 levels"),
            "{f}: {err_off}"
        );
        let (ok_on, out_on, err_on) = cli(&dir.0, &source, "1");
        assert!(
            !ok_on && err_on.contains("exceeds 128 levels"),
            "{f}: {out_on} {err_on}"
        );
        same(&dir.0, &source);
        // Shallower nesting still runs on both paths with equal output.
        let shallow = format!("a=@() {f}(); for j=1:20, b=a; a=@() b(); end; disp(num2hex(a()));");
        same(&dir.0, &shallow);
    }
}
