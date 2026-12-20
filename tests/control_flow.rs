use matrust::{Engine, syntax};
use std::sync::atomic::Ordering;

fn scalar(e: &Engine, name: &str) -> f64 {
    e.array(name)
        .unwrap()
        .scalar(0, 0)
        .unwrap()
        .into_real()
        .unwrap()
}

#[test]
fn nested_conditionals_choose_one_branch_and_skip_unneeded_expressions() {
    let mut e = Engine::default();
    e.execute("x=0; if false; uifigure; elseif [1 2;3 4]; if 2>1; x=7; else; x=8; end; elseif uifigure; x=9; else; x=10; end").unwrap();
    assert_eq!(scalar(&e, "x"), 7.);
    for (condition, expected) in [
        ("[]", 0.),
        ("[1 0]", 0.),
        ("[1 -1]", 1.),
        ("false & uifigure", 0.),
        ("true | uifigure", 1.),
        ("~(false & uifigure)", 1.),
        ("[true false] | [false true]", 1.),
        ("false && uifigure", 0.),
    ] {
        e.execute(&format!("x=0;if {condition}, x=1;end")).unwrap();
        assert_eq!(scalar(&e, "x"), expected, "{condition}");
    }
    e.execute("if false, x=1; else if true, x=2; end; end")
        .unwrap();
    assert_eq!(scalar(&e, "x"), 2.);
}

#[test]
fn for_ranges_nested_loops_and_matrix_columns_follow_fixed_inputs() {
    let mut e = Engine::default();
    e.execute("A=zeros(4,6);for c=1:6;for r=1:4;if r==c;A(r,c)=2;elseif abs(r-c)==1;A(r,c)=-1;end;end;end").unwrap();
    for c in 0..6 {
        for r in 0..4 {
            assert_eq!(
                e.variables["A"].get(r, c),
                if r == c {
                    2.
                } else if r.abs_diff(c) == 1 {
                    -1.
                } else {
                    0.
                }
            );
        }
    }
    e.execute("sumv=0;for v=5:-2:1;sumv=sumv+v;end").unwrap();
    assert_eq!(scalar(&e, "sumv"), 9.);
    assert_eq!(scalar(&e, "v"), 1.);
    e.execute("A=[1 2 3;4 5 6];snapshot=A;count=0;total=0;for v=A;count=count+1;total=total+sum(v);A(:)=0;end").unwrap();
    assert_eq!(scalar(&e, "count"), 3.);
    assert_eq!(scalar(&e, "total"), 21.);
    assert_eq!(e.variables["v"].data(), &[3., 6.]);
    assert_eq!(e.variables["snapshot"].data(), &[1., 4., 2., 5., 3., 6.]);
    e.execute("count=0;for v=[1;2;3];count=count+1;end")
        .unwrap();
    assert_eq!(scalar(&e, "count"), 1.);
    assert_eq!((e.variables["v"].rows(), e.variables["v"].cols()), (3, 1));
}

#[test]
fn loop_values_are_typed_and_zero_iterations_replace_the_index_with_empty() {
    let mut e = Engine::default();
    e.execute("s=0;for flag=[true false true];s=s+flag;end")
        .unwrap();
    assert_eq!(scalar(&e, "s"), 2.);
    assert!(e.array("flag").unwrap().is_logical());
    e.execute("k=9;for k=3:1;uifigure;end").unwrap();
    assert!(e.variables["k"].is_empty());
    e.execute("for flag=false(1,0);uifigure;end").unwrap();
    assert!(e.array("flag").unwrap().is_logical());
    assert!(e.array("flag").unwrap().is_empty());
    e.execute("n=0;for k=1:3;n=n+1;k=99;end").unwrap();
    assert_eq!(scalar(&e, "n"), 3.);
    assert_eq!(scalar(&e, "k"), 99.);
    e.execute("k=99;snapshot=k;for k=1:3;if k==2;saved=k;end;end")
        .unwrap();
    assert_eq!(scalar(&e, "snapshot"), 99.);
    assert_eq!(scalar(&e, "saved"), 2.);
    assert_eq!(scalar(&e, "k"), 3.);
}

#[test]
fn empty_variables_and_names_cannot_bypass_workspace_metadata_limits() {
    let mut e = Engine::default();
    let empty = matrust::Matrix::filled(0, 0, 0.).unwrap();
    let updates = (0..10000)
        .map(|i| (format!("v{i}"), matrust::Array::Numeric(empty.clone())))
        .collect();
    e.merge_workspace(updates).unwrap();
    assert!(e.execute("extra=[];").unwrap_err().contains("10000"));
    assert_eq!(e.variables.len(), 10000);
    e.execute("v0=7;").unwrap();
    assert_eq!(scalar(&e, "v0"), 7.);
    e.execute("clear;").unwrap();
    assert!(
        e.execute(&format!("{}=1;", "a".repeat(64)))
            .unwrap_err()
            .contains("63")
    );
    assert!(e.execute("_invalid=1;").is_err());
    assert!(e.variables.is_empty());
    let updates =
        std::collections::BTreeMap::from([("while".into(), matrust::Array::Numeric(empty))]);
    assert!(e.merge_workspace(updates).is_err());
    // Class-block section names are not reserved MATLAB keywords globally.
    e.execute(
        "methods=1;properties=2;events=3;enumeration=4;R=methods+properties+events+enumeration;",
    )
    .unwrap();
    assert_eq!(scalar(&e, "R"), 10.);
}

#[test]
fn break_continue_and_return_unwind_the_correct_scope() {
    let mut e = Engine::default();
    e.execute("s=0;for k=1:10;if k==2;continue;end;if k==5;break;end;s=s+k;end;after=1;")
        .unwrap();
    assert_eq!(scalar(&e, "s"), 8.);
    assert_eq!(scalar(&e, "k"), 5.);
    e.execute("n=0;for a=1:3;for b=1:10;n=n+1;break;end;end")
        .unwrap();
    assert_eq!(scalar(&e, "n"), 3.);
    e.execute("n=0;while n<5;n=n+1;if n<3;continue;end;break;end")
        .unwrap();
    assert_eq!(scalar(&e, "n"), 3.);
    let out = e
        .execute("n=0;for k=1:9;while true;n=n+1;disp(n);return;end;end;unreachable=1;")
        .unwrap();
    assert_eq!(scalar(&e, "n"), 1.);
    assert!(!e.variables.contains_key("unreachable"));
    assert_eq!(out.output.len(), 1);
    e.execute("after_return=7;").unwrap();
    assert_eq!(scalar(&e, "after_return"), 7.);
}

#[test]
fn malformed_blocks_and_unsupported_keywords_fail_before_any_execution() {
    for source in [
        "if true;x=1;",
        "else;x=1;",
        "end",
        "elseif true;x=1;end",
        "if true;else;elseif true;end",
        "for k 1:3;end",
        "for [a,b]=1:3;end",
        "while;end",
        "break",
        "if true;continue;end",
        "return 7",
        "if true;function f();end;end",
        "switch 1;x=1;end",
        "switch 1;case 1;x=1;",
        "parfor k 1:3;end",
        "spmd (;end",
        "if true x=1;end",
        "for if=1:3;end",
        "[for,x]=size(1);",
        "x=for;",
    ] {
        let mut e = Engine::default();
        assert!(
            e.execute(&format!("before=7;{source}")).is_err(),
            "{source}"
        );
        assert!(e.variables.is_empty(), "{source}");
    }
    let deep = format!("{}{}", "if true;".repeat(65), "end;".repeat(65));
    assert!(syntax::parse(&deep).unwrap_err().contains("64"));
    let allowed = format!("{}x=1;{}", "if true;".repeat(64), "end;".repeat(64));
    assert!(Engine::default().execute(&allowed).is_ok());
}

#[test]
fn nested_errors_retain_precise_locations_and_completed_results() {
    let mut e = Engine::default();
    let source = "% α\nfor k=1:3\n  x=k;\n  if k==2\n    uifigure(1);\n  end\nend\nafter=1;";
    assert!(e.execute(source).is_err());
    let d = e.diagnostic.as_ref().unwrap();
    assert_eq!((d.line, d.column), (5, 5));
    assert_eq!(scalar(&e, "x"), 2.);
    assert!(!e.variables.contains_key("after"));
    assert!(
        e.execute("if false\n x=1;\nelseif uifigure\n x=2;\nend")
            .is_err()
    );
    assert_eq!(e.diagnostic.as_ref().unwrap().line, 3);
}

#[test]
fn empty_infinite_loops_and_nested_iteration_are_bounded() {
    let mut e = Engine::default();
    let err = e.execute("kept=7;while true;end").unwrap_err();
    assert!(err.contains("1000000"), "{err}");
    assert_eq!(scalar(&e, "kept"), 7.);
    assert_eq!(e.diagnostic.as_ref().unwrap().column, 8);
    e.execute("after=1;").unwrap();
    let err = e
        .execute("for a=1:10000;for b=1:10000;end;end")
        .unwrap_err();
    assert!(err.contains("1000000"));
}

#[test]
fn loop_output_is_bounded_even_across_clc_and_partial_state_is_retained() {
    let mut e = Engine::default();
    let err = e.execute("for k=1:3000;disp(k);end").unwrap_err();
    assert!(err.contains("2000"));
    assert_eq!(e.failed_output.output.len(), 2000);
    assert_eq!(scalar(&e, "k"), 2001.);
    let err = e.execute("while true;disp('x');clc;end").unwrap_err();
    assert!(err.contains("output"));
    assert!(e.failed_output.output.is_empty());
    let large = "x".repeat(800_000);
    let err = e
        .execute(&format!("for k=1:4;disp('{large}');end"))
        .unwrap_err();
    assert!(err.contains("2 MiB"));
    assert_eq!(e.failed_output.output.len(), 2);
}

#[test]
fn active_loop_inputs_have_a_separate_memory_budget_and_release_on_failure() {
    let mut e = Engine::default();
    e.execute("A=true(1,16777216);").unwrap();
    let source = format!(
        "{}{}",
        (0..17).map(|i| format!("for k{i}=A;")).collect::<String>(),
        "end;".repeat(17)
    );
    let err = e.execute(&source).unwrap_err();
    assert!(err.contains("Active for-loop inputs"), "{err}");
    e.execute("for k=[1 2];x=k;end").unwrap();
    assert_eq!(scalar(&e, "x"), 2.);
}

#[test]
fn running_loops_observe_cooperative_cancellation() {
    let mut e = Engine::default();
    e.execute("kept=7;").unwrap();
    let cancel = e.cancellation();
    let stop = cancel.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(10));
        stop.store(true, Ordering::Relaxed);
    });
    let err = e
        .execute("while true;A=sin(ones(1,65536));end")
        .unwrap_err();
    thread.join().unwrap();
    assert!(err.contains("cancelled"), "{err}");
    assert_eq!(scalar(&e, "kept"), 7.);
    cancel.store(false, Ordering::Relaxed);
    e.execute("x=1;").unwrap();
}

#[test]
fn control_flow_filter_example_matches_continuous_filtering_and_plots_all_orders() {
    let mut e = Engine::default();
    e.execute(include_str!("../examples/control_flow_filtering.m"))
        .unwrap();
    assert_eq!(scalar(&e, "filters_run"), 3.);
    assert_eq!(scalar(&e, "chunks_run"), 24.);
    assert_eq!(e.figure.as_ref().unwrap().series.len(), 4);
    e.execute("whole=filter(b,1,signal);difference=norm(whole-clean);")
        .unwrap();
    assert!(scalar(&e, "difference") < 1e-13);
}

mod slot_loops {
    // Public-workspace differential checks for the slot CFG.
    use matrust::{Array, Engine, engine::Limits};
    use std::sync::atomic::Ordering;

    fn slow(source: &str) -> String {
        // An unreachable name-observer call (`eval`) rejects the whole body
        // before iteration (other unsupported statements become `General`).
        // Insert it at every loop level so nested loops also use the AST runner.
        source
            .lines()
            .map(|line| {
                if line.trim_start().starts_with("for ") || line.trim_start().starts_with("while ")
                {
                    format!("{line}\nif false; eval(''); end;\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect()
    }
    fn temp_folder(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("matrust-slot-{tag}-{}", std::process::id()))
    }
    fn equal_workspace(a: &Engine, b: &Engine) {
        let (a, b) = (a.workspace(), b.workspace());
        assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
        for (name, a) in a {
            let b = &b[&name];
            match (&a, b) {
                (Array::Numeric(a), Array::Numeric(b)) => {
                    assert_eq!(a.dims(), b.dims(), "{name}");
                    assert_eq!(
                        a.data()
                            .iter()
                            .map(|v| if v.is_nan() {
                                f64::NAN.to_bits()
                            } else {
                                v.to_bits()
                            })
                            .collect::<Vec<_>>(),
                        b.data()
                            .iter()
                            .map(|v| if v.is_nan() {
                                f64::NAN.to_bits()
                            } else {
                                v.to_bits()
                            })
                            .collect::<Vec<_>>(),
                        "{name}"
                    );
                }
                (Array::Logical(a), Array::Logical(b)) => {
                    assert_eq!(a.dims(), b.dims());
                    assert_eq!(a.data(), b.data(), "{name}");
                }
                (Array::Complex(a), Array::Complex(b)) => {
                    assert_eq!(a.dims(), b.dims());
                    assert_eq!(
                        a.data()
                            .iter()
                            .map(|v| (
                                if v.re.is_nan() {
                                    f64::NAN.to_bits()
                                } else {
                                    v.re.to_bits()
                                },
                                if v.im.is_nan() {
                                    f64::NAN.to_bits()
                                } else {
                                    v.im.to_bits()
                                }
                            ))
                            .collect::<Vec<_>>(),
                        b.data()
                            .iter()
                            .map(|v| (
                                if v.re.is_nan() {
                                    f64::NAN.to_bits()
                                } else {
                                    v.re.to_bits()
                                },
                                if v.im.is_nan() {
                                    f64::NAN.to_bits()
                                } else {
                                    v.im.to_bits()
                                }
                            ))
                            .collect::<Vec<_>>(),
                        "{name}"
                    );
                }
                (a, b) if std::mem::discriminant(a) == std::mem::discriminant(b) => {
                    assert_eq!(format!("{a:?}"), format!("{b:?}"), "{name}");
                }
                _ => panic!("different classes for {name}: {a:?} / {b:?}"),
            }
        }
    }
    fn identity(source: &str) {
        compare(source, false);
    }
    fn identity_error(source: &str) {
        compare(source, true);
    }
    fn compare(source: &str, error: bool) {
        let mut a = Engine::with_limits(Limits::local());
        let mut b = Engine::with_limits(Limits::local());
        let fast = a.execute(source);
        let slow = b.execute(&slow(source));
        assert_eq!(fast.is_ok(), slow.is_ok(), "{fast:?} / {slow:?}");
        assert_eq!(fast.is_err(), error, "{source}: {fast:?}");
        match (fast, slow) {
            (Ok(fast), Ok(slow)) => assert_eq!(fast.output, slow.output),
            _ => assert_eq!(
                a.diagnostic.as_ref().unwrap().message,
                b.diagnostic.as_ref().unwrap().message
            ),
        }
        equal_workspace(&a, &b);
    }
    #[test]
    fn slots_subset_matches_ast_bits_and_classes() {
        identity(
            "a=[1 -0 3;4 5 6]; alias=a; x=-0; t=0;\nfor k=1:3\n x=x+(2*k-1)/3;\n a(k)=a(k)+x; a(2,k)=a(2,k).*2./3;\n p=k^2; q=k.^3; neg=-k; plus=+k;\n lt=k<2; le=k<=2; gt=k>2; ge=k>=2; eq=k==2; ne=k~=2;\n yes=(k>0)&&a(1)>0; no=(k<0)||a(1)>0; nt=~lt;\n if k==1\n t=t+1;\n elseif k==2\n t=t+2;\n else\n t=t+3;\n end\nend",
        );
        for call in [
            "abs(-x)",
            "sqrt(x)",
            "exp(x)",
            "log(x)",
            "sin(x)",
            "cos(x)",
            "tan(x)",
            "floor(x)",
            "ceil(x)",
            "round(x)",
            "fix(-x)",
            "mod(x,0.1)",
            "rem(x,0.1)",
            "min(x,-0)",
            "max(x,-0)",
            "sign(-x)",
        ] {
            identity(&format!("z=0;\nfor k=1:3\n x=k/10; z={call};\nend"));
        }
        identity(
            "x=0;\nfor k=1:2\n x=NaN; y=Inf; z=-Inf; a=x+1; b=-0; c=min(b,0); d=max(b,0);\nend",
        );
    }
    #[test]
    fn slots_nested_break_continue_and_changing_while() {
        identity(
            "a=zeros(3,3); x=0; n=0;\nwhile n<4\n n=n+1;\n if n==2\n continue;\n end\n for i=1:3\n  for j=1:3\n   if j==2\n    break;\n   end\n   a(i,j)=a(i,j)+n; x=x+1;\n  end\n end\n if n==3\n break;\n end\nend",
        );
    }
    #[test]
    fn slots_fallback_resumes_once_and_publishes_prior_writes() {
        for body in ["a(n+1)=1;", "z=sqrt(-1);", "z=(-8)^(1/3);", "z=a(0);"] {
            compare(
                &format!(
                    "a=[0 0]; n=2; count=0;\nfor k=1:3\n count=count+1; a(1)=a(1)+1; {body}\n after=count;\nend"
                ),
                body == "z=a(0);",
            );
        }
        // A failure deep in a branch must retain all enclosing loop continuations.
        identity(
            "a=[0 0]; count=0; n=0;\nwhile n<3\n n=n+1;\n for j=1:2\n  count=count+1;\n  if count==2\n   a(3)=count;\n  end\n end\nend",
        );
        identity("x=0;\nwhile x<2\n x=x+1; z=sqrt(-1);\nend");
        identity_error("a=[1]; k=1; count=0;\nwhile a(k)\n count=count+1; k=k+1;\nend");
    }
    #[test]
    fn for_over_zero_row_columns_runs_once_per_column() {
        // Octave 10.3: `for c=cell(0,3)` runs 3 times and c is a 0x1 cell;
        // 0x0, 3x0 and '' run 0 times. Slot path (plain) and AST runner
        // (`slow`) must agree.
        for (header, count, rows, class) in [
            ("cell(0,3)", 3., 0., "cell"),
            ("zeros(0,3)", 3., 0., "double"),
            ("char(zeros(0,3))", 3., 0., "char"),
            ("repmat(struct('a',1),0,3)", 3., 0., "struct"),
            ("[]", 0., -1., ""),
            ("zeros(3,0)", 0., -1., ""),
            ("''", 0., -1., ""),
        ] {
            let source = format!(
                "n=0; r=-1; c=-1; s=''; q=-1;\nfor v={header}\n n=n+1; r=size(v,1); c=size(v,2); s=class(v);\nend"
            );
            for text in [source.clone(), slow(&source)] {
                let mut e = Engine::default();
                e.execute(&text).unwrap();
                let get = |name: &str| {
                    e.array(name)
                        .unwrap()
                        .scalar(0, 0)
                        .unwrap()
                        .into_real()
                        .unwrap()
                };
                assert_eq!(get("n"), count, "{header}");
                assert_eq!(get("r"), rows, "{header}");
                if count > 0. {
                    assert_eq!(get("c"), 1., "{header}");
                    e.execute(
                        "ok = strcmp(s, '__CLASS__');"
                            .replace("__CLASS__", class)
                            .as_str(),
                    )
                    .unwrap();
                    assert_eq!(
                        e.array("ok")
                            .unwrap()
                            .scalar(0, 0)
                            .unwrap()
                            .into_real()
                            .unwrap(),
                        1.,
                        "{header}"
                    );
                }
            }
        }
    }
    #[test]
    fn slots_range_empty_fractional_and_column_iteration() {
        for header in [
            "3:1",
            "1:0:9",
            "0:0.1:0.5",
            "3:-0.5:1",
            "[1 2;3 4]",
            "[1 2 3]",
        ] {
            identity(&format!("x=0; k=17;\nfor k={header}\n x=x+1;\nend"));
        }
        identity("a=[1 2;3 4]; s=0;\nfor j=1:2\n for k=a\n  s=s+k(1)+k(2);\n end\nend");
        identity("n=0;\nfor i=1:3\n for j=3:1\n n=n+1;\n end\nend");
        identity("n=0;\nfor i=1:2\n for j=true\n n=n+j;\n end\nend");
    }
    #[test]
    fn slots_shadowed_calls_use_engine_resolution() {
        identity("sin=[1 2 3]; s=0;\nfor k=1:3\n s=s+sin(2);\nend");
        let folder = temp_folder("path");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("abs.m"), "function y=abs(x)\ny=x+100;\nend\n").unwrap();
        let mut e = Engine::with_limits(Limits::local());
        e.set_current_folder(&folder).unwrap();
        e.execute("s=0; for k=1:3; s=s+abs(k); end").unwrap();
        assert_eq!(e.variables["s"].data(), &[306.]);
        std::fs::remove_file(folder.join("abs.m")).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn slots_cancel_flushes_the_workspace() {
        let mut e = Engine::with_limits(Limits::local());
        let cancel = e.cancellation();
        let run = std::thread::spawn(move || {
            let result = e.execute("n=0; a=zeros(2,2); while true; n=n+1; a(1,1)=n; end");
            (e, result)
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        let started = std::time::Instant::now();
        cancel.store(true, Ordering::Relaxed);
        let (e, result) = run.join().unwrap();
        assert!(result.unwrap_err().contains("Calculation cancelled"));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(e.variables["n"].data()[0] > 0.);
        assert!(e.variables["a"].data()[0] > 0.);
    }

    #[test]
    fn slots_preserve_limits_across_nested_fallback() {
        // The reference differs only inside the unreachable statement: there a
        // name-observer call (`exist`) rejects both loops, so it runs on the
        // AST with the same statements and budgets. (An unsupported or
        // shadowed call no longer does: it compiles as a `General` statement.)
        let source = "a=[0 0]; n=0;\nfor i=1:4\n if false; dummy=abs(0); end\n for j=1:4\n  if false; dummy=abs(0); end\n  n=n+1; a(j)=(n+1)*(n+2);\n end\nend";
        let reference = source.replace("dummy=abs(0)", "dummy=exist('n')");
        let trace = cli_stderr(source, Some("1"));
        assert!(!trace.contains("slot-trace: reject"), "{trace}");
        assert!(
            trace.contains("slot-trace: guard script:6 out-of-bounds"),
            "{trace}"
        );
        let trace = cli_stderr(&reference, Some("1"));
        let events = trace.lines().filter(|l| l.starts_with("slot-trace:"));
        assert!(
            events.clone().count() == 5
                && events
                    .clone()
                    .all(|l| l.starts_with("slot-trace: reject") && l.ends_with("names:exist")),
            "{trace}"
        );
        for limits in [
            Limits {
                steps: Some(75),
                ..Limits::local()
            },
            Limits {
                evaluation_units: Some(6),
                ..Limits::local()
            },
        ] {
            let mut fast = Engine::with_limits(limits);
            let mut ast = Engine::with_limits(limits);
            fast.execute(source).unwrap_err();
            ast.execute(&reference).unwrap_err();
            assert_eq!(
                fast.diagnostic.as_ref().unwrap().message,
                ast.diagnostic.as_ref().unwrap().message
            );
            equal_workspace(&fast, &ast);
        }
    }

    #[test]
    fn slots_nan_logic_missing_values_and_dead_stores() {
        for expr in ["~NaN", "NaN && true", "true && NaN", "false || NaN"] {
            identity_error(&format!(
                "a=[1 2]; alias=a; n=0;\nfor k=1:3\n n=n+1; z={expr}; a(1)=0;\nend"
            ));
        }
        identity(
            "a=[1 2]; alias=a; n=0;\nfor k=1:3\n z=false && NaN; y=true || NaN;\n if NaN; n=n+1; end\n if false; a(1)=9; end\nend",
        );
        identity_error("a=[1 2]; alias=a; n=0;\nfor k=1:3\n n=n+1; if false; z=1; end; q=z;\nend");
        identity("a=[1 2]; alias=a;\nfor k=3:1\n a(1)=9;\nend");
        identity("a=[1 2]; alias=a;\nwhile false\n a(1)=9;\nend");
        identity("a=[1 2];\nfor k=1:2\n a(false)=9; z=a(false);\nend");
        identity(
            "x=1;\nfor k=1:3\n if k==1; x=x+1; continue; end\n if k==2; x=-1; a(3)=x; z=sqrt(x); continue; end\n x=7; break;\nend",
        );
        identity("a=[1 2;3 4]; s=0;\nfor k=1:2\n for v=a\n  a(1,2)=99; s=s+v(1);\n end\nend");
        identity("x=0;\nfor k=1:3\n k=99; x=x+1;\nend");
    }
    #[test]
    fn slots_cache_rechecks_binding_and_restores_untouched_arrays_on_error() {
        // `exist` (a name observer) keeps the outer loop on the AST, so the
        // inner loop's cached plan is entered again after `pi`/`sin` became
        // variables. (`uifigure()` would only be a `General` statement.)
        for source in [
            "x=0;\nfor outer=1:3\n if false; exist('x'); end\n for k=1:2\n  x=x+pi;\n end\n pi=2;\nend",
            "a=[1 2]; x=0;\nfor outer=1:3\n if false; exist('x'); end\n for k=1:2\n  x=x+sin(1);\n end\n sin=3;\nend",
        ] {
            identity(source);
            // Only the outer loop is rejected: every inner entry runs in slots.
            let trace = cli_stderr(source, Some("1"));
            assert_eq!(
                trace
                    .lines()
                    .filter(|l| l.starts_with("slot-trace:"))
                    .collect::<Vec<_>>(),
                ["slot-trace: reject script:2 names:exist"],
                "{trace}"
            );
        }
        let mut e = Engine::with_limits(Limits::local());
        e.execute("x=0;\nfor outer=1:3\n if false; exist('x'); end\n for k=1:2\n  x=x+pi;\n end\n pi=2;\nend")
            .unwrap();
        assert_eq!(
            e.variables["x"].data(),
            &[0. + std::f64::consts::PI + std::f64::consts::PI + 2. + 2. + 2. + 2.]
        );
        let mut e = Engine::with_limits(Limits::local());
        let error = e
            .execute("a=[1 2]; alias=a;\nfor k=1:3\n z=a(0);\nend")
            .unwrap_err();
        assert!(error.starts_with("Line 3, column 2:"), "{error}");
        assert_eq!(e.variables["a"].data(), &[1., 2.]);
        assert_eq!(e.variables["alias"].data(), &[1., 2.]);
        assert!(!e.contains_array("z"));
        identity("global g; g=0;\nfor k=1:3\n g=g+k;\nend");
        identity("a=reshape(1:8,2,2,2);\nfor k=1:2\n a(1,1)=k;\nend");
    }

    #[test]
    fn slots_missing_constant_named_input_is_checked_only_when_executed() {
        for count in [0, 1] {
            let mut e = Engine::with_limits(Limits::local());
            let source =
                format!("r=f();\nfunction y=f(pi)\n y=0;\n for k=1:{count}\n  y=pi;\n end\nend");
            let result = e.execute(&source);
            if count == 0 {
                result.unwrap();
                assert_eq!(e.variables["r"].data(), &[0.]);
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .contains("Input argument 'pi' was not supplied")
                );
            }
        }
    }

    // Process-wide switch: MATRUST_SLOT_LOOPS=0 forces the AST path.
    fn cli(source: &str, slots: Option<&str>) -> String {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_matrust"));
        command
            .arg("--eval")
            .arg(source)
            .env_remove("MATRUST_SLOT_LOOPS");
        if let Some(v) = slots {
            command.env("MATRUST_SLOT_LOOPS", v);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
    #[test]
    fn slots_switch_off_and_on_give_the_same_workspace() {
        let source = "n=12; p=zeros(n,n); w=reshape(mod((1:n*n)*7,13),n,n)/13; h=1/11; s=0; z=0;\n\
            for it=1:5\n for i=2:n-1\n  for j=2:n-1\n   p(i,j)=1.5*0.25*(p(i+1,j)+p(i-1,j)+p(i,j+1)+p(i,j-1)+h*h*w(i,j))+(1-1.5)*p(i,j);\n  end\n end\n\
             k=0; while k<3 && it>1\n  k=k+1; s=s+k/it; if k==2; continue; end; z=z-0/k;\n end\nend\n\
            q=sqrt(-1)*s; fprintf('%.17g ', p, s, z, real(q), imag(q), 1/z); fprintf('\\n');";
        let off = cli(source, Some("0"));
        assert!(off.split_whitespace().count() > 144, "{off}");
        assert_eq!(cli(source, None), off);
        assert_eq!(cli(source, Some("1")), off);
    }
    #[test]
    fn slots_long_loop_stops_on_the_step_budget() {
        for source in [
            "n=0; a=zeros(2,2);\nwhile true\n n=n+1; a(1,1)=n;\nend",
            "n=0;\nwhile true\n for j=1:3\n  n=n+1;\n end\nend",
        ] {
            let limits = Limits {
                steps: Some(5000),
                ..Limits::local()
            };
            let mut e = Engine::with_limits(limits);
            let mut ast = Engine::with_limits(limits);
            let started = std::time::Instant::now();
            e.execute(source).unwrap_err();
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
            ast.execute(&slow(source)).unwrap_err();
            assert_eq!(
                e.diagnostic.as_ref().unwrap().message,
                ast.diagnostic.as_ref().unwrap().message
            );
            assert!(e.variables["n"].data()[0] > 0.);
        }
    }

    // CLI run with extra environment; returns (stdout, stderr).
    fn cli_env(source: &str, env: &[(&str, &str)]) -> (String, String) {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_matrust"));
        command
            .arg("--eval")
            .arg(source)
            .env_remove("MATRUST_SLOT_LOOPS")
            .env_remove("MATRUST_SLOT_TRACE");
        for (k, v) in env {
            command.env(k, v);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }
    // Exact bits (NaN payload and sign included) of every double in both workspaces.
    fn bits_identity(source: &str) {
        let mut a = Engine::with_limits(Limits::local());
        let mut b = Engine::with_limits(Limits::local());
        a.execute(source).unwrap();
        b.execute(&slow(source)).unwrap();
        equal_workspace(&a, &b);
        for (name, a) in a.workspace() {
            if let (Array::Numeric(a), Array::Numeric(b)) = (&a, &b.workspace()[&name]) {
                let bits =
                    |m: &matrust::Matrix| m.data().iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                assert_eq!(bits(a), bits(b), "{name}");
            }
        }
    }
    const SPECIAL: &str = "xs=[NaN -NaN Inf -Inf 0 -0 1 -1 0.5 -0.5 2.5 -2.5 1e-310 -1e-310 3 -7 0.1 1e300 -1e300 709.9 -745.2 8193.7 pi -pi];";
    #[test]
    fn slots_builtins_are_bitwise_equal_to_the_switch_off_path() {
        let unary = [
            "abs", "sqrt", "exp", "log", "sin", "cos", "tan", "floor", "ceil", "round", "fix",
            "sign",
        ];
        let binary = ["mod", "rem", "min", "max"];
        let mut source = format!("{SPECIAL} n=numel(xs);\n");
        for f in unary {
            // sqrt/log of negatives are complex: that guard is tested below.
            let x = if matches!(f, "sqrt" | "log") {
                "abs(xs(i))"
            } else {
                "xs(i)"
            };
            source += &format!("r_{f}=zeros(1,n);\nfor i=1:n\n r_{f}(i)={f}({x});\nend\n");
        }
        for f in binary {
            source += &format!(
                "r_{f}=zeros(n,n);\nfor i=1:n\n for j=1:n\n  r_{f}(i,j)={f}(xs(i),xs(j));\n end\nend\n"
            );
        }
        bits_identity(&source);
        let mut print = source.clone();
        for f in unary.iter().chain(&binary) {
            print += &format!("disp(num2hex(r_{f}(:)));\n");
        }
        let (off, _) = cli_env(&print, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(&print, &[("MATRUST_SLOT_TRACE", "1")]);
        assert!(off.lines().count() > 16 * 24, "{off}");
        assert_eq!(on, off);
        // Every loop stays in the slot form: no reject and no guard fallback.
        assert!(!trace.contains("slot-trace:"), "{trace}");
    }
    #[test]
    fn slots_complex_builtin_results_fall_back_to_the_general_path() {
        for body in [
            "z=sqrt(-1);",
            "z=log(-1);",
            "z=sqrt(x);",
            "z=log(x);",
            "z=sqrt(-0)+log(-0);",
        ] {
            identity(&format!(
                "a=[0 0]; x=-2.5; count=0;\nfor k=1:3\n count=count+1; a(1)=abs(a(1)-k); {body}\n after=count;\nend"
            ));
        }
        let source = "x=-4; s=0;\nfor k=1:2\n s=s+k; z=sqrt(x); w=log(x-k);\nend\nfprintf('%.17g ', s, real(z), imag(z), real(w), imag(w));";
        let (off, _) = cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(on, off);
        assert!(off.starts_with("3 0 2 "), "{off}");
        // sqrt of a negative still falls back, and the trace shows it.
        assert!(
            trace
                .lines()
                .any(|l| l == "slot-trace: guard script:3 builtin:sqrt"),
            "{trace}"
        );
    }
    #[test]
    fn slots_shared_store_copies_once_and_keeps_the_source() {
        let source = "a=zeros(5); b=a;\nfor i=1:5\n b(i,i)=i;\nend";
        identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        assert!(e.variables["a"].data().iter().all(|&v| v == 0.));
        assert_eq!(e.variables["b"].data()[6], 2.);
        identity(
            "a=reshape(1:6,2,3); b=a; c=a; s=0;\nfor k=1:3\n b(2,k)=-k; s=s+b(1,k)+abs(c(2,k));\n c(1)=s;\nend",
        );
        identity("a=[1 2 3]; s=0;\nfor v=a\n a(1)=a(1)+v; s=s+a(1);\nend");
        identity("a=ones(4); b=a; t=false;\nfor k=1:4\n t=k>2; b(k)=a(k)+t;\nend");
        // The loop resumes the slot form after the one copy (no trace) and
        // never copies per store: 200000 stores into a shared 1000x1000 copy.
        let source = "a=zeros(1000); b=a; s=0;\nfor i=1:200000\n b(1+mod(i,1000),7)=i; s=s+b(1,7);\nend\nfprintf('%.17g %.17g %.17g\\n', s, sum(a(:)), sum(b(:)));";
        let started = std::time::Instant::now();
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        assert!(!trace.contains("slot-trace:"), "{trace}");
        assert_eq!(on, cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]).0);
    }
    #[test]
    fn slots_shared_store_copy_reports_the_memory_limit() {
        // The arrays exist before the limit; the copy for the first store hits it.
        let setup = "a=zeros(300); b=a; n=0;";
        let source = "for i=1:3\n n=n+1; b(i,i)=i;\nend";
        for (reached, limits) in [
            (
                0.,
                Limits {
                    memory_bytes: 1024 * 1024,
                    ..Limits::local()
                },
            ),
            (
                1.,
                Limits {
                    evaluation_units: Some(50_000),
                    ..Limits::local()
                },
            ),
        ] {
            let mut fast = Engine::with_limits(Limits::local());
            let mut ast = Engine::with_limits(Limits::local());
            fast.execute(setup).unwrap();
            ast.execute(setup).unwrap();
            fast.limits_set(limits);
            ast.limits_set(limits);
            fast.execute(source).unwrap_err();
            ast.execute(&slow(source)).unwrap_err();
            let message = &fast.diagnostic.as_ref().unwrap().message;
            assert_eq!(message, &ast.diagnostic.as_ref().unwrap().message);
            equal_workspace(&fast, &ast);
            // Over the memory budget the loop stops before its first body;
            // under the unit budget the first store's copy is what fails.
            assert_eq!(fast.variables["n"].data(), &[reached], "{message}");
            assert!(fast.variables["a"].data().iter().all(|&v| v == 0.));
            assert!(fast.variables["b"].data().iter().all(|&v| v == 0.));
        }
    }
    // Round 4.5: statements outside the scalar subset run as `General`
    // instructions inside the slot form, bitwise equal to the AST path.
    #[test]
    fn slots_general_statements_match_the_ast_path() {
        for source in [
            // Range store and range read.
            "a=zeros(1,6); s=0; t=0;\nfor k=1:5\n s=s+k; a(1:3)=s; t=t+a(2)*2;\nend",
            // Same rng stream.
            "rng(1); s=0; r=0;\nfor k=1:50\n r=randn; s=s+r*0.5; q=s-r;\nend\nlast=randn;",
            // Struct field read/write.
            "p.x=1; s=0; q=0;\nfor k=1:5\n s=s+k; p.x=p.x+s; q=q+p.x*2;\nend",
            // Class changes of a slot variable.
            "a=1; s=0;\nfor k=1:5\n s=s+a; if k==2; a=int8(a); end\nend",
            "a=1; s=0; n=0;\nfor k=1:4\n s=s+k; a=[a 1]; n=n+k*2;\nend",
            "a=0; s=0; t=0;\nfor k=1:4\n s=s+k; if k==2; a=1i; end; t=t+k;\nend",
            // A slot named like a used builtin.
            "s=0; t=0;\nfor k=1:4\n s=s+abs(1); t=t+k; if k==2; abs=3; end\nend",
            // Break/continue around General statements.
            "s=0; w=0;\nfor k=1:10\n s=s+k; if k==3; continue; end\n v=[k s]; if k==7; break; end\n w=w+v(2);\nend",
            "s=0; n=0;\nwhile n<20\n n=n+1; v=[n n]; if v(1)>5; break; end; s=s+n;\nend",
            // Display without `;` in General statements, fast prints none.
            "s=0;\nfor k=1:3\n s=s+k; y=[s k]\n t=s; fprintf('%d %d\\n', s, t);\nend",
            // Nested slot loop inside a called function while the caller is flushed.
            "s=0; t=0;\nfor k=1:4\n s=s+k; u=inner(k); t=t+u;\nend\nfunction y=inner(n)\n y=0;\n for i=1:n\n  y=y+i*n;\n end\nend",
            // A callee that assigns a global, and one that assigns in the caller.
            "global G; G=0; s=0; t=0;\nfor k=1:5\n s=s+k; bump(k); t=t+s;\nend\nlast=G;\nfunction bump(k)\n global G; G=G+k;\nend",
            "s=0; t=0;\nfor k=1:4\n t=t+abs(1); s=s+k; if k==2; setabs(); end\nend\nfunction setabs()\n assignin('caller','abs',3);\nend",
        ] {
            identity(source);
        }
        // Error inside a General statement: same message, earlier writes visible.
        identity_error("a=[1 2]; s=0;\nfor k=1:4\n s=s+k; z=a(1:k);\nend");
        identity_error("s=0;\nfor k=1:4\n s=s+k; if k==3; error('stop at %d', s); end\nend");
    }
    #[test]
    fn slots_general_statements_keep_the_cli_output_and_rng() {
        let source = "rng(1); s=0; a=zeros(1,3);\nfor k=1:2000\n r=rand; s=s+r*r; a(1:3)=s;\n if k<3; disp([k s]); end\nend\nfprintf('%.17g %.17g %.17g\\n', s, a(2), randn);";
        let (off, _) = cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(on, off);
        assert!(!trace.contains("slot-trace: reject"), "{trace}");
        // Each General execution is traced and aggregated past 100 events.
        for line in [
            "slot-trace: general script:3 call:rand count=2000",
            "slot-trace: general script:3 range-expr count=2000",
            "slot-trace: general script:4 call:disp",
        ] {
            assert!(
                trace.lines().any(|l| l == line),
                "{line} missing in\n{trace}"
            );
        }
    }
    #[test]
    fn slots_guard_reenters_the_slot_form_at_the_next_instruction() {
        // The guard fires at k==1 and again at k==1000: the second is only
        // traced when the loop went back to the slot form after the first.
        let source = "x=1; s=0; z=0;\nfor k=1:1000\n if k==1 || k==1000; x=-1; else x=1; end\n z=abs(sqrt(x)); s=s+z;\nend\nfprintf('%.17g %.17g\\n', s, z);";
        let (off, _) = cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(on, off);
        assert_eq!(off, "1000 1\n");
        let guards = trace
            .lines()
            .filter(|l| *l == "slot-trace: guard script:4 builtin:sqrt")
            .count();
        assert_eq!(guards, 2, "{trace}");
        // A guard on every iteration stops re-entering after 64.
        let source = "s=0;\nfor k=1:1000\n z=abs(sqrt(-k)); s=s+z;\nend\nfprintf('%.17g\\n', s);";
        let (off, _) = cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(on, off);
        let guards = trace
            .lines()
            .filter(|l| *l == "slot-trace: guard script:3 builtin:sqrt")
            .count();
        assert_eq!(guards, 64, "{trace}");
        // A class change stays general for the rest of the run (one trace).
        let source = "a=1; s=0;\nfor k=1:300\n s=s+k; if k==2; a=int8(a); end; b=abs(sqrt(-1)); c=a;\nend\ndisp(s);";
        let (off, _) = cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(on, off);
        assert_eq!(
            trace
                .lines()
                .filter(|l| l.starts_with("slot-trace: guard"))
                .count(),
            2,
            "{trace}"
        );
        assert!(
            trace
                .lines()
                .any(|l| l == "slot-trace: guard script:3 resume-class:a"),
            "{trace}"
        );
    }
    #[test]
    fn slots_resume_rechecks_builtins_after_a_callee_changed_the_path() {
        let folder = temp_folder("resume-path");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("abs.m"), "function y=abs(x)\ny=x+100;\nend\n").unwrap();
        let path = folder.to_str().unwrap().replace('\'', "''");
        // The General statement's callee puts a folder holding abs.m on the
        // path: from the next statement on `abs` is that file, not the builtin
        // the plan was compiled with.
        let source = format!(
            "s=0; t=0;\nfor k=1:4\n s=s+abs(-k); t=t+k;\n if k==2; shadow(); end\nend\nfprintf('%d %d\\n', s, t);\nfunction shadow()\n addpath('{path}');\nend"
        );
        identity(&source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(&source).unwrap();
        assert_eq!(e.variables["s"].data(), &[1. + 2. + 97. + 96.]);
        assert_eq!(e.variables["t"].data(), &[10.]);
        let (off, _) = cli_env(&source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(&source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(off, "196 10\n");
        assert_eq!(on, off);
        // The loop ran in slots until the path changed, then stayed general.
        assert_eq!(
            trace
                .lines()
                .filter(
                    |l| l.starts_with("slot-trace: guard") || l.starts_with("slot-trace: reject")
                )
                .collect::<Vec<_>>(),
            ["slot-trace: guard script:4 resume-shadowed:abs"],
            "{trace}"
        );
        std::fs::remove_file(folder.join("abs.m")).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn slots_resume_keeps_the_workspace_limits() {
        let run = |fast: &mut Engine, ast: &mut Engine, source: &str| {
            fast.execute(source).unwrap_err();
            ast.execute(&slow(source)).unwrap_err();
            let message = fast.diagnostic.as_ref().unwrap().message.clone();
            assert_eq!(message, ast.diagnostic.as_ref().unwrap().message);
            equal_workspace(fast, ast);
            message
        };
        // Variable cap: 9996 variables and four new loop names fit at entry
        // (10000). The callee adds a fifth, so after the General statement
        // the loop must stay general: `x3` is the 10001st variable.
        let source = "for k=1:3\n s=s+k; mk(k); x1=k; x2=k; x3=k;\nend\nfunction mk(k)\n assignin('caller', sprintf('extra%d', k), k);\nend";
        let mut fast = Engine::with_limits(Limits::local());
        let mut ast = Engine::with_limits(Limits::local());
        for e in [&mut fast, &mut ast] {
            for i in 0..9995 {
                e.variables
                    .insert(format!("p{i}"), matrust::Matrix::scalar(0.));
            }
            e.execute("s=0;").unwrap();
        }
        let message = run(&mut fast, &mut ast, source);
        assert!(
            message.contains("Workspace exceeds 10000 variables"),
            "{message}"
        );
        assert_eq!(fast.variables["s"].data(), &[1.]);
        assert!(fast.contains_array("extra1") && fast.contains_array("x2"));
        assert!(!fast.contains_array("x3"));
        // Memory budget: after the General statement there is room for one
        // more scalar, not for the reserve of the slot form: `x2` must fail.
        let source = "for k=1:3\n s=s+k; b=zeros(1,5000); x1=k; x2=k; x3=k;\nend";
        let mut probe = Engine::with_limits(Limits::local());
        probe.execute("s=1; b=zeros(1,5000); k=1;").unwrap();
        let limits = Limits {
            memory_bytes: probe.workspace_bytes() + 12,
            ..Limits::local()
        };
        let mut fast = Engine::with_limits(Limits::local());
        let mut ast = Engine::with_limits(Limits::local());
        for e in [&mut fast, &mut ast] {
            e.execute("s=0; b=0;").unwrap();
            e.limits_set(limits);
        }
        let message = run(&mut fast, &mut ast, source);
        assert!(message.contains("storage limit"), "{message}");
        assert_eq!(fast.variables["s"].data(), &[1.]);
        assert_eq!(fast.variables["b"].len(), 5000);
        assert!(fast.contains_array("x1") && !fast.contains_array("x2"));
    }
    #[test]
    fn slots_name_observers_and_all_general_bodies_reject_the_loop() {
        for (source, line) in [
            (
                "s=0;\nfor k=1:3\n s=s+k;\n if false\n  clear s\n end\nend",
                "slot-trace: reject script:2 names:clear",
            ),
            (
                "s=0;\nfor k=1:3\n s=s+k; e=exist('s');\nend",
                "slot-trace: reject script:2 names:exist",
            ),
            (
                "a=zeros(1,3);\nfor k=1:3\n a(1:2)=k;\nend",
                "slot-trace: reject script:2 range-expr",
            ),
        ] {
            identity(source);
            let trace = cli_stderr(source, Some("1"));
            assert!(
                trace.lines().any(|l| l == line),
                "{line} missing in\n{trace}"
            );
            assert!(!trace.contains("slot-trace: general"), "{trace}");
        }
        // A variable named like an observer is just a variable.
        let source = "path=[1 2 3]; s=0;\nfor k=1:3\n s=s+path(k); q=path(1:2);\nend";
        identity(source);
        assert!(
            !cli_stderr(source, Some("1")).contains("slot-trace: reject"),
            "observer-named variable rejected"
        );
    }
    #[test]
    fn slots_mixed_loop_stops_on_the_step_budget_and_cancel() {
        let source = "n=0; a=zeros(2,2);\nwhile true\n n=n+1; a(1:2)=n;\nend";
        let limits = Limits {
            steps: Some(5000),
            ..Limits::local()
        };
        let mut e = Engine::with_limits(limits);
        let mut ast = Engine::with_limits(limits);
        e.execute(source).unwrap_err();
        ast.execute(&slow(source)).unwrap_err();
        assert_eq!(
            e.diagnostic.as_ref().unwrap().message,
            ast.diagnostic.as_ref().unwrap().message
        );
        // (The AST reference runs one extra statement per iteration.)
        assert!(e.variables["n"].data()[0] > 0.);
        let mut e = Engine::with_limits(Limits::local());
        let cancel = e.cancellation();
        let run = std::thread::spawn(move || {
            let result = e.execute(source);
            (e, result)
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        let started = std::time::Instant::now();
        cancel.store(true, Ordering::Relaxed);
        let (e, result) = run.join().unwrap();
        assert!(result.unwrap_err().contains("Calculation cancelled"));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(e.variables["n"].data()[0] > 0.);
        assert_eq!(e.variables["a"].data()[1], e.variables["a"].data()[0]);
    }
    #[test]
    fn slots_shadowed_builtins_stay_indexes() {
        identity("abs=[5 6 7]; s=0;\nfor k=1:3\n s=s+abs(k);\nend");
        identity("max=magic(3); s=0;\nfor k=1:3\n s=s+max(k,2);\nend");
        identity_error("s=0;\nfor k=1:3\n s=s+min(k,2);\n if k==2; min=[9 8;7 6]; end\nend");
        identity_error("mod=[1 2]; s=0;\nfor k=1:3\n s=s+mod(k,1);\nend");
    }

    fn cli_stderr(source: &str, trace: Option<&str>) -> String {
        match trace {
            Some(v) => cli_env(source, &[("MATRUST_SLOT_TRACE", v)]).1,
            None => cli_env(source, &[]).1,
        }
    }

    #[test]
    fn slot_trace_off_prints_nothing() {
        let source =
            "c={1,2}; s=0;\nfor i=1:2\n s=s+c{i};\nend\na=zeros(1,2);\nfor i=1:3\n a(i)=i;\nend";
        assert_eq!(cli_stderr(source, None), "");
        assert_eq!(cli_stderr(source, Some("0")), "");
    }

    #[test]
    fn slot_trace_on_reports_cell_reject_and_oob_guard() {
        let source =
            "c={1,2}; s=0;\nfor i=1:2\n s=s+c{i};\nend\na=zeros(1,2);\nfor i=1:3\n a(i)=i;\nend";
        let stderr = cli_stderr(source, Some("1"));
        assert!(
            stderr
                .lines()
                .any(|l| l == "slot-trace: reject script:2 cell"),
            "missing cell reject line in:\n{stderr}"
        );
        assert!(
            stderr
                .lines()
                .any(|l| l == "slot-trace: guard script:7 out-of-bounds"),
            "missing out-of-bounds guard line in:\n{stderr}"
        );
    }

    #[test]
    fn slot_trace_aggregates_after_100_events() {
        let source = "c={1}; s=0;\nfor outer=1:120\n if false; c{1}=1; end\n for i=1:1\n  s=s+c{1};\n end\nend";
        let stderr = cli_stderr(source, Some("1"));
        let per_event = stderr
            .lines()
            .filter(|l| *l == "slot-trace: reject script:4 cell")
            .count();
        assert_eq!(per_event, 100, "stderr:\n{stderr}");
        assert!(
            stderr
                .lines()
                .any(|l| l == "slot-trace: reject script:4 cell count=120"),
            "missing aggregated count line in:\n{stderr}"
        );
    }

    #[test]
    fn slots_rejected_loops_are_not_compiled_again_on_every_entry() {
        let count = matrust::engine::slot_loop_compile_count;
        // Rejected by the code alone (`switch`): compiled on the first call only.
        let source = "s=0;\ns=s+h(1); s=s+h(2); s=s+h(3); s=s+h(4);\nfunction r=h(k)\n r=0;\n for j=1:3\n  r=r+abs(j-k)+pi;\n  switch j\n   case 2\n    r=r+1;\n  end\n end\nend";
        identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        assert_eq!(count(&e), 1);
        // Rejected for a runtime reason (`c` is int8): cached while `c` stays
        // int8; a double `c` compiles again (and gets a plan, reused after).
        let source = "a=h(int8([1 2 3])); b=h(int8([4 5 6])); c=h([1 2 3]); d=h([4 5 6]);\nfunction r=h(c)\n r=0;\n for j=1:3\n  r=r+c(j);\n end\nend";
        identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        assert_eq!(count(&e), 2);
        // A plan is reused on every entry.
        let source = "s=0;\nfor k=1:50\n s=s+h(k);\nend\nfunction r=h(k)\n r=0;\n for j=1:3\n  r=r+abs(j-k)+pi;\n end\nend";
        identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        assert_eq!(count(&e), 2);
        // The cached rejection keeps its trace line on every entry.
        let source = "x=0;\nfor k=1:3\n x=x+g(k);\nend\nfunction r=g(k)\n r=0;\n for j=1:2\n  switch j\n   case 1\n    r=r+k;\n  end\n end\nend";
        let (off, _) = cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(on, off);
        assert_eq!(
            trace
                .lines()
                .filter(|l| *l == "slot-trace: reject script:7 switch")
                .count(),
            3,
            "{trace}"
        );
    }
    #[test]
    fn slots_stuck_for_loop_keeps_the_loop_variable_values_and_class() {
        // `~(...)` guards on every iteration: the run is stuck after 64 guards
        // and assigns the loop variable outside the slot form.
        let stuck = "w=0;\nfor k=1:200\n if ~(k<0); w=w+1; end\nend\nfprintf('%d %d\\n', w, k);";
        let (off, _) = cli_env(stuck, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(stuck, &[("MATRUST_SLOT_TRACE", "1")]);
        assert_eq!(off, "200 200\n");
        assert_eq!(on, off);
        assert_eq!(
            trace
                .lines()
                .filter(|l| l.starts_with("slot-trace: guard script:3"))
                .count(),
            64,
            "{trace}"
        );
        for source in [
            "k=5; w=0;\nfor k=1:200\n if ~(k<0); w=w+k; end\nend",
            // Reassigned in the body (char), on a middle and on the last iteration.
            "w=0; t=0;\nfor k=1:200\n if ~(k<0); w=w+1; end\n if k==100; k='a'; end\n t=t+k;\nend",
            "w=0;\nfor k=1:200\n if ~(k<0); w=w+1; end\n if k==200; k='a'; end\nend",
            "w=0;\nfor k=1:200\n if ~(k<0); w=w+1; end\n if k==199; k=true; end\nend",
            // Shared with other variables: they keep their values.
            "w=0; c=0;\nfor k=1:200\n if ~(k<0); w=w+1; end\n b=k;\n if k==100; c=b; end\nend",
            "w=0; s={};\nfor k=1:200\n if ~(k<0); w=w+1; end\n if k>197; s{end+1}=k; end\nend",
            // Fractional and descending ranges.
            "w=0; v=0;\nfor k=10:-0.25:-10\n if ~(k<-100); w=w+1; v=v+k; end\nend",
        ] {
            identity(source);
        }
        let mut e = Engine::with_limits(Limits::local());
        e.execute("w=0; c=0; t=0;\nfor k=1:200\n if ~(k<0); w=w+1; end\n b=k;\n if k==100; c=b; k='a'; end\n t=t+k;\nend")
            .unwrap();
        assert_eq!(e.variables["b"].data(), &[200.]);
        assert_eq!(e.variables["c"].data(), &[100.]);
        assert_eq!(e.variables["k"].data(), &[200.]);
        assert_eq!(
            e.variables["t"].data(),
            &[(1..=200).sum::<i32>() as f64 - 100. + 97.]
        );
    }
    #[test]
    fn slots_empty_loops_at_the_same_offset_do_not_share_a_plan() {
        let mut e = Engine::with_limits(Limits::local());
        e.execute("for k=1:2, end").unwrap();
        e.execute("while false, end").unwrap();
        e.execute("for k=1:3, end").unwrap();
        assert_eq!(e.variables["k"].data(), &[3.]);
        e.execute("n=1; while n<1, end").unwrap();
        e.execute("while false, end").unwrap();
        // Local functions: two empty loops in one owner program.
        let source = "a=f(); b=g();\nfunction r=f()\n for r=1:2, end\nend\nfunction r=g()\n r=7; while false, end\nend";
        identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        assert_eq!(e.variables["a"].data(), &[2.]);
        assert_eq!(e.variables["b"].data(), &[7.]);
        for source in [
            "for k=1:2, end\nwhile false, end\nfor j=1:0, end",
            "k=0;\nfor k=1:4\nend",
        ] {
            identity(source);
        }
        // Run Selection: the selected text has its own byte offsets, so an
        // empty loop in it and an empty loop in a local function of the
        // document can sit at the same offset under the same owner program.
        // (The selected line is inside another local function: text after
        // the definitions of a function file would not parse.)
        // The selection's `while` runs first, then the function's `for`.
        let head = "a=0;\nfunction r=f()\nfor r=1:2, end\nend\nfunction g()\n";
        let selected = format!(
            "{}while false, end; a=f();",
            " ".repeat(head.find("for r").unwrap())
        );
        let document = format!("{head}{selected}\nend\n");
        let mut e = Engine::with_limits(Limits::local());
        e.execute_selection(&document, head.len()..head.len() + selected.len())
            .unwrap();
        assert_eq!(e.variables["a"].data(), &[2.]);
        // The other order: the selection's `for`, then the function's `while`.
        let head = "a=0;\nfunction r=f()\nr=5; while false, end\nend\nfunction g()\n";
        let selected = format!(
            "{}for k=1:2, end; a=f();",
            " ".repeat(head.find("while").unwrap())
        );
        let document = format!("{head}{selected}\nend\n");
        let mut e = Engine::with_limits(Limits::local());
        e.execute_selection(&document, head.len()..head.len() + selected.len())
            .unwrap();
        assert_eq!(e.variables["a"].data(), &[5.]);
        assert_eq!(e.variables["k"].data(), &[2.]);
    }
    #[test]
    fn slots_rejected_loops_do_not_read_files_of_names_that_never_run() {
        let count = matrust::engine::slot_loop_compile_count;
        let folder = temp_folder("dead-name");
        std::fs::create_dir_all(&folder).unwrap();
        // Files that do not parse: reading one sets `file_diagnostic`.
        for name in ["bad", "abs"] {
            std::fs::write(
                folder.join(format!("{name}.m")),
                format!("function y={name}(x)\ny = = (;\nend\n"),
            )
            .unwrap();
        }
        let path = folder.to_str().unwrap().replace('\'', "''");
        for body in [
            // A name that is never assigned, only in a branch that never runs.
            " if false; x=bad; end\n a(1:2)=k;",
            " if false && bad>0; s=1; end\n s=s+k;",
            // The same with a builtin name the folder shadows.
            " if false; x=abs(k); end\n a(1:2)=k;",
            " if false && abs(k)>0; s=1; end\n s=s+k;",
        ] {
            let source = format!(
                "addpath('{path}');\na=[1 2]; s=0; k=0;\nfor j=1:3\n for k=1:3\n{body}\n end\nend\nfprintf('%d ', a, s);"
            );
            identity(&source);
            let mut e = Engine::with_limits(Limits::local());
            e.execute(&source).unwrap();
            assert!(
                e.file_diagnostic.is_none(),
                "{body}: {:?}",
                e.file_diagnostic.as_ref().map(|d| &d.path)
            );
            // The rejection is still cached: the outer loop, then the inner
            // loop once for its three entries (`k` exists before the first).
            assert_eq!(count(&e), 2, "{body}");
            let (off, _) = cli_env(&source, &[("MATRUST_SLOT_LOOPS", "0")]);
            let (on, stderr) = cli_env(&source, &[]);
            assert_eq!(on, off, "{body}");
            assert_eq!(stderr, "", "{body}");
        }
        for name in ["bad", "abs"] {
            std::fs::remove_file(folder.join(format!("{name}.m"))).unwrap();
        }
        // A loop rejected for a shadowed builtin is cached while the file
        // shadows it and compiled again (to a plan) once it no longer does.
        std::fs::write(folder.join("abs.m"), "function y=abs(x)\ny=x+100;\nend\n").unwrap();
        let source = format!(
            "addpath('{path}'); a=h(1); b=h(2); rmpath('{path}'); c=h(1); d=h(2);\nfprintf('%d %d %d %d\\n', a, b, c, d);\nfunction r=h(k)\n r=0;\n for j=1:3\n  if abs(j-k)>100; r=r+1; end\n  r=r+abs(j-k);\n end\nend"
        );
        identity(&source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(&source).unwrap();
        assert_eq!(e.variables["a"].data(), &[305.]);
        assert_eq!(e.variables["b"].data(), &[301.]);
        assert_eq!(e.variables["c"].data(), &[3.]);
        assert_eq!(e.variables["d"].data(), &[2.]);
        assert_eq!(count(&e), 2);
        let (off, _) = cli_env(&source, &[("MATRUST_SLOT_LOOPS", "0")]);
        assert_eq!(off, "305 301 3 2\n");
        assert_eq!(cli_env(&source, &[]).0, off);
        std::fs::remove_file(folder.join("abs.m")).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    // Flat register programs (p4a). Every case compares the slot form with
    // the AST path in one process and with MATRUST_SLOT_LOOPS=0 in the CLI.
    // Same stdout with the switch off and on; returns the slot trace.
    fn switch_identity(source: &str) -> String {
        let (off, _) = cli_env(source, &[("MATRUST_SLOT_LOOPS", "0")]);
        let (on, trace) = cli_env(source, &[("MATRUST_SLOT_TRACE", "1")]);
        assert!(!off.is_empty(), "{source}");
        assert_eq!(on, off, "{source}");
        trace
    }
    // Same outcome (error text included) on both paths; true when it is an error.
    fn agree(source: &str) -> bool {
        let mut a = Engine::with_limits(Limits::local());
        let mut b = Engine::with_limits(Limits::local());
        let fast = a.execute(source);
        let slow = b.execute(&slow(source));
        match (&fast, &slow) {
            (Ok(fast), Ok(slow)) => assert_eq!(fast.output, slow.output, "{source}"),
            (Err(_), Err(_)) => assert_eq!(
                a.diagnostic.as_ref().unwrap().message,
                b.diagnostic.as_ref().unwrap().message,
                "{source}"
            ),
            _ => panic!("{source}: {fast:?} / {slow:?}"),
        }
        equal_workspace(&a, &b);
        fast.is_err()
    }
    // A failing CLI run: (stdout, stderr).
    fn cli_error(source: &str, env: &[(&str, &str)]) -> (String, String) {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_matrust"));
        command
            .arg("--eval")
            .arg(source)
            .env_remove("MATRUST_SLOT_LOOPS")
            .env_remove("MATRUST_SLOT_TRACE");
        for (k, v) in env {
            command.env(k, v);
        }
        let output = command.output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }
    #[test]
    fn flat_sor_stencil_is_bitwise_equal_to_the_switch_off_path() {
        let source = "n=14; p=zeros(n,n); w=reshape(mod((1:n*n)*7,13),n,n)/13-0.4; h=1/13; beta=1.7; r=0;\n\
            for it=1:9\n for i=2:n-1\n  for j=2:n-1\n   d=p(i+1,j)+p(i-1,j)+p(i,j+1)+p(i,j-1);\n\
               p(i,j)=beta*0.25*(d+h*h*w(i,j))+(1-beta)*p(i,j);\n\
               r=r+abs(p(i,j)-0.25*(d-h^2*w(i,j)))/it-w(j+(i-1)*n)\\3;\n  end\n end\nend\n";
        bits_identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        assert!(e.variables["p"].data()[n_index(14, 7, 7)] != 0.);
        let trace = switch_identity(&format!("{source}disp(num2hex([p(:); r]));\n"));
        // The whole nest stays in the slot form.
        assert!(!trace.contains("slot-trace:"), "{trace}");
    }
    fn n_index(rows: usize, i: usize, j: usize) -> usize {
        (j - 1) * rows + i - 1
    }
    #[test]
    fn flat_logical_and_double_results_keep_their_class() {
        let source = "a=[3 1 4 1 5 9 2 6]; n=0; m=0; b=zeros(1,8);\n\
            for k=1:7\n c=a(k)<a(k+1); d=c+1; e=c*2.5-d; t=c; u=~c; f=u; g=+c; h=-c;\n\
             q=(a(k)==1)|c; r=(a(k)>2)&~c; n=n+c; m=m+(c==u)+d*(a(k)>=a(k+1)); w=a(k)~=a(k+1);\n\
             y=a(u+1); b(k)=d; b(k+1)=b(k)-c; x=k<=4; z=true; v=k;\nend\n";
        identity(source);
        bits_identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        let workspace = e.workspace();
        for name in ["c", "t", "u", "f", "q", "r", "w", "x", "z"] {
            assert!(matches!(workspace[name], Array::Logical(_)), "{name}");
        }
        for name in ["d", "e", "g", "h", "n", "m", "y", "b", "v"] {
            assert!(matches!(workspace[name], Array::Numeric(_)), "{name}");
        }
        assert_eq!(e.variables["d"].data(), &[2.]);
        assert_eq!(e.variables["n"].data(), &[4.]);
        let print = format!(
            "{source}fprintf('%s ', class(c), class(d), class(t), class(u), class(g), class(q), class(x));\n\
             disp(num2hex([d; e; g; h; n; m; y; b(:)])); disp([c t u f q r w x z]);\n"
        );
        let trace = switch_identity(&print);
        assert!(!trace.contains("slot-trace:"), "{trace}");
        // A logical value as a store, subscript or builtin argument leaves
        // the slot form for that statement: same result and class, or the
        // general path's error.
        for body in ["b(k)=c;", "y=a(u);", "y=min(u,2);", "y=abs(c);", "t(1)=d;"] {
            let source = format!(
                "a=[3 1 4 1 5 9 2 6]; b=zeros(1,8); y=0; t=false;\nfor k=1:7\n c=a(k)<a(k+1); u=~c; d=c+1; {body}\nend\n"
            );
            if agree(&source) {
                let (off, expected) = cli_error(&source, &[("MATRUST_SLOT_LOOPS", "0")]);
                assert!(expected.contains("Error"), "{expected}");
                assert_eq!(cli_error(&source, &[]), (off, expected), "{body}");
            } else {
                let print =
                    format!("{source}disp(class(t)); disp(num2hex([b(:); y(:); double(t(:))]));\n");
                assert!(
                    switch_identity(&print).contains("slot-trace: guard"),
                    "{body}"
                );
            }
        }
    }
    #[test]
    fn flat_short_circuit_skips_a_right_side_that_would_fail() {
        // a(k) is out of range for k > 3 and `later` has no value in the
        // first pass: neither is evaluated behind a deciding left side.
        let source = "a=[2 -1 3]; n=0; m=0; s=0; hits=0;\n\
            for k=1:6\n ok=(k<=3)&&(a(k)>0); no=(k>3)||(a(k)<0); n=n+ok; m=m+no;\n\
             if k<=3 && a(k)>0; s=s+a(k); end\n if k>3 || a(k)<0; hits=hits+1; end\n\
             j=k; while j<=3 && a(j)>0; j=j+1; end\n s=s+j;\n\
             lazy=(k>9)&&(later>0); eager=(k<9)||(later>0); both=(k>2)&&(k<5)||(k>4)||(a(k)>2.5); later=k;\nend\n";
        assert!(!agree(source));
        bits_identity(source);
        let mut e = Engine::with_limits(Limits::local());
        e.execute(source).unwrap();
        assert_eq!(e.variables["n"].data(), &[2.]);
        assert_eq!(e.variables["m"].data(), &[4.]);
        assert_eq!(e.variables["hits"].data(), &[4.]);
        let print = format!("{source}disp([n m s hits j lazy eager both later ok no]);\n");
        let trace = switch_identity(&print);
        assert!(!trace.contains("slot-trace:"), "{trace}");
        // Evaluated, the same right sides fail with the same message.
        for body in [
            "ok=(k<=4)&&(a(k)>0);",
            "no=(k>4)||(a(k)<0);",
            "if k<=4 && a(k)>0; n=n+1; end",
            "ok=(k>2)||(later>0); later=k;",
        ] {
            let source = format!("a=[2 1 3]; n=0;\nfor k=1:6\n n=n+1; {body}\nend\n");
            assert!(agree(&source), "{body}");
            let (off, expected) = cli_error(&source, &[("MATRUST_SLOT_LOOPS", "0")]);
            assert_eq!(cli_error(&source, &[]), (off, expected.clone()), "{body}");
            assert!(expected.contains("Error"), "{expected}");
        }
    }
    #[test]
    fn flat_power_keeps_the_real_results_and_the_complex_guard() {
        // Real results stay in the slot form, bit for bit.
        let real = "xs=[-8 -2.5 -1 -0 0 0.5 2 9 Inf -Inf NaN]; ps=[-3 -2 -1 0 1 2 3 4 Inf -Inf NaN]; qs=[0.5 1/3 2.5 -0.5 1e-3];\n\
            n=numel(xs); r=zeros(n,n); q=zeros(n,5); s=0;\n\
            for i=1:n\n for j=1:n\n  r(i,j)=xs(i)^ps(j); s=s+(xs(i).^ps(j)==r(i,j));\n end\n\
             for j=1:5\n  q(i,j)=abs(xs(i))^qs(j)+2^-qs(j)^2;\n end\nend\n";
        bits_identity(real);
        let trace = switch_identity(&format!("{real}disp(num2hex([r(:); q(:); s]));\n"));
        assert!(!trace.contains("slot-trace:"), "{trace}");
        // A negative base with a fractional exponent is complex: the
        // statement runs on the general path and gives its result.
        for (base, exponent) in [
            ("-8", "1/3"),
            ("-2.5", "0.5"),
            ("-1", "-1.5"),
            ("-0.5", "2.5"),
        ] {
            let source = format!(
                "x={base}; p={exponent}; n=0; z=0; w=0;\nfor k=1:3\n n=n+k; z=x^p; w=(x*k).^(p+k-1)+n;\nend\n"
            );
            assert!(!agree(&source), "{base}^{exponent}");
            let mut e = Engine::with_limits(Limits::local());
            e.execute(&source).unwrap();
            assert!(
                matches!(e.workspace()["z"], Array::Complex(_)),
                "{base}^{exponent}"
            );
            let print =
                format!("{source}disp(num2hex([real(z); imag(z); real(w); imag(w); n]));\n");
            let trace = switch_identity(&print);
            assert!(
                trace
                    .lines()
                    .any(|l| l == "slot-trace: guard script:3 complex"),
                "{trace}"
            );
        }
    }
    #[test]
    fn flat_subscripts_out_of_range_give_the_same_error_text() {
        for (setup, body) in [
            ("a=[1 2 3];", "s=s+a(k);"),
            ("a=[1 2 3];", "s=s+a(k-1);"),
            ("a=[1 2 3];", "s=s+a(k/2);"),
            ("a=[1 2 3];", "s=s+a(2-k);"),
            ("a=[1 2 3];", "s=s+a(k*NaN);"),
            ("a=[1 2 3];", "s=s+a(k*Inf);"),
            ("a=[1 2; 3 4];", "s=s+a(k,2);"),
            ("a=[1 2; 3 4];", "s=s+a(2,k);"),
            ("a=[1 2; 3 4];", "s=s+a(k,k-1);"),
            ("a=[1 2; 3 4];", "s=s+a(1.5,k);"),
            ("a=[1 2 3];", "a(k-1)=s;"),
            ("a=[1 2 3];", "a(k+0.5)=s;"),
            ("a=[1 2; 3 4];", "a(0,k)=s;"),
            ("a=5;", "s=s+a(k);"),
            ("a=[];", "s=s+a(k);"),
        ] {
            let source = format!("{setup} s=0; n=0;\nfor k=1:5\n n=n+1; {body}\nend\n");
            assert!(agree(&source), "{body}");
            let (off, expected) = cli_error(&source, &[("MATRUST_SLOT_LOOPS", "0")]);
            assert!(expected.contains("Error"), "{expected}");
            assert_eq!(cli_error(&source, &[]), (off, expected), "{body}");
        }
        // A store past the end grows the array on the general path.
        for body in [
            "a(k)=k;",
            "a(k,2)=k;",
            "a(2,k)=k; s=s+a(1,k);",
            "a(k+3)=a(k)+1;",
        ] {
            let source = format!("a=[1 2 3]; s=0;\nfor k=1:6\n {body}\nend\n");
            assert!(!agree(&source), "{body}");
            bits_identity(&source);
            let trace = switch_identity(&format!(
                "{source}disp(size(a)); disp(num2hex([a(:); s]));\n"
            ));
            assert!(
                trace
                    .lines()
                    .any(|l| l == "slot-trace: guard script:3 out-of-bounds"),
                "{body}: {trace}"
            );
        }
    }
    #[test]
    fn flat_nan_conditions_match_the_general_path() {
        let source = "x=NaN; n=0; m=0; a=[1 NaN 3 0 -0];\n\
            for k=1:5\n if x; n=n+1; end\n if a(k); m=m+1; else; m=m+100; end\n if a(k)>1; m=m+10; end\n\
             if x==x; n=n+100; else; n=n+1000; end\n y=a(k)*0; if y; m=m+0.5; elseif a(k)-a(k); m=m+0.25; end\n\
             c=x>0; d=x~=x; e=(a(k)==a(k))+d;\nend\n\
            j=0; while x\n j=j+1; if j>3; x=0; end\nend\n";
        assert!(!agree(source));
        bits_identity(source);
        let trace = switch_identity(&format!(
            "{source}disp(num2hex([n; m; j; e])); disp([c d]);\n"
        ));
        assert!(!trace.contains("slot-trace:"), "{trace}");
        // NaN as a logical operand: both paths agree, error or not.
        for body in [
            "if ~x; n=n+1; end",
            "if x && k>1; n=n+1; end",
            "if k>1 && x; n=n+1; end",
            "if k>5 || x; n=n+1; end",
            "if k>5 && x; n=n+1; end",
            "if x | k>1; n=n+1; end",
            "if k>1 & x; n=n+1; end",
            "z=~x;",
            "z=x&&true;",
            "z=(k>2)||x;",
            "z=(k<2)||x;",
            "z=x|(k>1);",
            "z=(k>1)&x;",
            "while x && n<3; n=n+1; end",
        ] {
            agree(&format!(
                "x=NaN; n=0; z=false;\nfor k=1:3\n n=n+0.5; {body}\nend\n"
            ));
        }
    }
    #[test]
    fn flat_builtins_nested_are_bitwise_equal_to_the_switch_off_path() {
        let source = format!(
            "{SPECIAL} n=numel(xs); r=zeros(n,n); q=zeros(1,n); t=zeros(1,n);\n\
             for i=1:n\n q(i)=sqrt(abs(xs(i)))+abs(min(xs(i),2))-max(mod(xs(i),3),-1);\n\
              t(i)=min(max(xs(i),-4),4)+mod(abs(xs(i)),7)*sqrt(abs(min(xs(i),0)))+rem(floor(xs(i)),3);\n\
              for j=1:n\n  r(i,j)=max(min(xs(i),xs(j)),mod(abs(xs(j)),abs(xs(i))+1))+sqrt(abs(xs(i)*xs(j)));\n end\nend\n"
        );
        bits_identity(&source);
        let print = format!("{source}disp(num2hex([q(:); t(:); r(:)]));\n");
        let trace = switch_identity(&print);
        assert!(!trace.contains("slot-trace:"), "{trace}");
    }
    #[test]
    fn flat_budgets_stop_at_the_same_statement_as_the_ast_path() {
        // The right side of `||` (25 nodes) is charged only from k=5 on, the
        // store charges the matrix length: every unit limit must stop both
        // paths at the same statement, with the same values written before.
        let source = "a=zeros(1,12); n=0; s=0; t=false; u=0;\n\
            for k=1:8\n if false; dummy=abs(0); end\n n=n+1;\n\
             t=(k<5)||(a(k)+a(k+1)+a(k+2)+a(k+3)+a(k+4)>-1);\n s=s+k*2;\n a(k)=s;\n\
             u=u+(k>2&&mod(k,2)==0)+min(k,3)^2;\nend\n";
        // The reference runs the same statements on the AST path.
        let reference = source.replace("dummy=abs(0)", "dummy=exist('n')");
        let trace = cli_stderr(source, Some("1"));
        assert!(!trace.contains("slot-trace:"), "{trace}");
        assert!(
            cli_stderr(&reference, Some("1")).contains("slot-trace: reject script:2 names:exist")
        );
        let mut stops = std::collections::BTreeSet::new();
        let mut run = |limits: Limits| {
            let mut fast = Engine::with_limits(limits);
            let mut ast = Engine::with_limits(limits);
            let (slot, tree) = (fast.execute(source), ast.execute(&reference));
            assert_eq!(slot.is_err(), tree.is_err(), "{limits:?}");
            if slot.is_err() {
                assert_eq!(
                    fast.diagnostic.as_ref().unwrap().message,
                    ast.diagnostic.as_ref().unwrap().message
                );
            }
            equal_workspace(&fast, &ast);
            stops.insert((
                slot.is_err(),
                fast.variables.get("n").map(|m| m.data()[0].to_bits()),
                fast.variables.get("s").map(|m| m.data()[0].to_bits()),
                fast.variables.get("u").map(|m| m.data()[0].to_bits()),
            ));
        };
        for units in 1..=48 {
            run(Limits {
                evaluation_units: Some(units),
                ..Limits::local()
            });
        }
        for steps in 1..=70 {
            run(Limits {
                steps: Some(steps),
                ..Limits::local()
            });
        }
        // The limits stopped the loop at many different statements and also let it finish.
        assert!(stops.len() > 20, "{stops:?}");
        assert!(stops.iter().any(|stop| !stop.0));
    }
}

#[test]
fn r5l1c_rotation_literal_matches_generic_path() {
    let mut e = Engine::default();
    e.execute(
        "tx = 0.37; ty = -1.15; tz = 2.41;
        X = [1 0 0; 0 cos(tx) -sin(tx); 0 sin(tx) cos(tx)];
        Y = [cos(ty) 0 sin(ty); 0 1 0; -sin(ty) 0 cos(ty)];
        Z = [cos(tz) -sin(tz) 0; sin(tz) cos(tz) 0; 0 0 1];
        R = Z * Y * X;
        X_ref = cell2mat({1, 0, 0; 0, cos(tx), -sin(tx); 0, sin(tx), cos(tx)});
        Y_ref = cell2mat({cos(ty), 0, sin(ty); 0, 1, 0; -sin(ty), 0, cos(ty)});
        Z_ref = cell2mat({cos(tz), -sin(tz), 0; sin(tz), cos(tz), 0; 0, 0, 1});
        R_ref = Z_ref * Y_ref * X_ref;
        ok = isequal(X, X_ref) && isequal(Y, Y_ref) && isequal(Z, Z_ref) && isequal(R, R_ref);
        cls = strcmp(class(X), 'double');
        sz = isequal(size(X), [3 3]);",
    )
    .unwrap();
    assert_eq!(scalar(&e, "ok"), 1.0);
    assert_eq!(scalar(&e, "cls"), 1.0);
    assert_eq!(scalar(&e, "sz"), 1.0);
    assert_eq!(e.variables["X"].data(), e.variables["X_ref"].data());
    assert_eq!(e.variables["R"].data(), e.variables["R_ref"].data());
}

#[test]
fn r5l1c_non_double_and_error_cases_match_base() {
    let mut e = Engine::default();
    e.execute(
        "a = [true 1];
        b = [true false];
        c = [int8(1) 2];
        d = ['a' 1];
        e_val = [single(1) 2];
        f = [1i 2];
        g = [[] 1];
        h = [sparse(1) 2];
        k = [1 2; 3 true];
        m = [1 2; 3 4i];
        ok_a = strcmp(class(a), 'double') && isequal(size(a), [1 2]) && isequal(a, [1 1]);
        ok_b = strcmp(class(b), 'logical') && isequal(size(b), [1 2]);
        ok_c = strcmp(class(c), 'int8') && isequal(size(c), [1 2]);
        ok_d = strcmp(class(d), 'char') && isequal(size(d), [1 2]);
        ok_e = strcmp(class(e_val), 'single') && isequal(size(e_val), [1 2]);
        ok_f = ~isreal(f) && strcmp(class(f), 'double') && isequal(size(f), [1 2]);
        ok_g = strcmp(class(g), 'double') && isequal(size(g), [1 1]) && g == 1;
        ok_h = issparse(h) && isequal(size(h), [1 2]);
        ok_k = strcmp(class(k), 'double') && isequal(size(k), [2 2]) && isequal(k, [1 2; 3 1]);
        ok_m = ~isreal(m) && isequal(size(m), [2 2]);",
    )
    .unwrap();
    for name in [
        "ok_a", "ok_b", "ok_c", "ok_d", "ok_e", "ok_f", "ok_g", "ok_h", "ok_k", "ok_m",
    ] {
        assert_eq!(scalar(&e, name), 1.0, "{name}");
    }

    let err_mismatch = e.execute("bad = [1 2; 3];").unwrap_err();
    assert_eq!(
        err_mismatch,
        "Line 1, column 1: Matrix rows must have matching widths"
    );

    let dir = std::env::temp_dir().join(format!("matrust_r5l1c_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("HorzBox.m"),
        "classdef HorzBox\nproperties\nv\nend\nmethods\nfunction obj = HorzBox(v)\nobj.v = v;\nend\nfunction out = horzcat(a, b)\nout = HorzBox(a.v + b.v);\nend\nend\nend\n",
    )
    .unwrap();
    let mut oe = Engine::default();
    let addp = format!(
        "addpath('{}');",
        dir.display().to_string().replace('\'', "''")
    );
    oe.execute(&addp).unwrap();
    let err1 = oe.execute("o = HorzBox(1); x = [o 2];").unwrap_err();
    let err2 = oe.execute("o = HorzBox(1); x = [1 o];").unwrap_err();
    assert_eq!(err1, err2);
    assert!(err1.contains("object arrays"), "{err1}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn r5l1c_slot_loops_materializes_matrix_literal() {
    let mut e = Engine::default();
    e.execute(
        "s = 0;
        for k = 1:5
            t = 0.2 * k;
            X = [1 0 0; 0 cos(t) -sin(t); 0 sin(t) cos(t)];
            s = s + X(2, 2) + X(3, 2);
        end
        s_ref = 0;
        for k = 1:5
            t = 0.2 * k;
            s_ref = s_ref + cos(t) + sin(t);
        end",
    )
    .unwrap();
    assert_eq!(
        e.variables["s"].data()[0].to_bits(),
        e.variables["s_ref"].data()[0].to_bits()
    );
    assert_eq!((e.variables["X"].rows(), e.variables["X"].cols()), (3, 3));
}

#[test]
fn for_over_cell_char_and_struct_arrays_iterates_columns() {
    let mut e = Engine::default();
    // Cell row: each c is a 1x1 cell.
    e.execute("n=0; k=''; for c = {1,2}; n=n+c{1}; k=[k class(c) sprintf('%dx%d,',size(c))]; end")
        .unwrap();
    assert_eq!(scalar(&e, "n"), 3.);
    e.execute("ok1 = strcmp(k, 'cell1x1,cell1x1,');").unwrap();
    assert_eq!(scalar(&e, "ok1"), 1.);
    // Cell matrix: each c is a 2x1 cell column.
    e.execute("s=[]; for c = {1,2;3,4}; s=[s; size(c) c{1} c{2}]; end")
        .unwrap();
    e.execute("ok2 = isequal(s, [2 1 1 3; 2 1 2 4]);").unwrap();
    assert_eq!(scalar(&e, "ok2"), 1.);
    // Empty cells: the body never runs.
    e.execute("m=0; for c = {}; m=m+1; end; for c = cell(1,0); m=m+1; end")
        .unwrap();
    assert_eq!(scalar(&e, "m"), 0.);
    // Char row and char matrix columns.
    e.execute("t=''; for ch = 'abc'; t=[ch t]; end; ok3=strcmp(t,'cba');")
        .unwrap();
    assert_eq!(scalar(&e, "ok3"), 1.);
    e.execute(
        "u={}; for ch = ['ab';'cd']; u{end+1}=ch; end; ok4=isequal(u,{['a';'c'],['b';'d']});",
    )
    .unwrap();
    assert_eq!(scalar(&e, "ok4"), 1.);
    // Struct array: each element in turn.
    e.execute("q=0; st=struct('a',{5,7}); for t = st; q=q*10+t.a; end")
        .unwrap();
    assert_eq!(scalar(&e, "q"), 57.);
}
