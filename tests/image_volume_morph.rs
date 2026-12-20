//! Exact voxel sets, SciPy connected components, NumPy intensity references,
//! and scikit-image skeletonize(method='lee'). Reproduce fixtures with
//! tool/ref-python.sh tool/refs/image/image_volume_morph.py (never MATLAB).
use matrust::Engine;
use serde_json::Value as Json;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_volume_morph.json")).unwrap()
}
fn list(v: &Json) -> String {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}
fn values(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn close(a: &[f64], b: &[f64], tol: f64, label: &str) {
    assert_eq!(a.len(), b.len(), "{label}");
    for (i, (&a, &b)) in a.iter().zip(b).enumerate() {
        assert!((a - b).abs() <= tol, "{label}[{i}]: {a} != {b}");
    }
}
fn setup(e: &mut Engine, case: &Json) {
    run(
        e,
        &format!(
            "V=false([{}]); V([{}])=true;",
            list(&case["shape"]),
            list(&case["on"])
        ),
    );
}
fn found(e: &mut Engine) -> Vec<f64> {
    run(e, "R=double(find(J));");
    e.variables["R"].data().to_vec()
}

#[test]
fn morphology_exact_voxel_sets() {
    let f = fixture();
    let mut e = Engine::default();
    for c in f["hand"].as_array().unwrap() {
        for class in ["logical", "uint8", "uint16", "single", "double"] {
            setup(&mut e, c);
            run(
                &mut e,
                &format!(
                    "J=bwmorph3({class}(V),'{}',{}); C=double(strcmp(class(J),'logical')); S=size(J);",
                    c["op"].as_str().unwrap(),
                    c["n"]
                ),
            );
            close(
                &found(&mut e),
                &values(&c["expected"]),
                0.,
                c["name"].as_str().unwrap(),
            );
            assert_eq!(e.variables["C"].data(), &[1.]);
            assert_eq!(
                e.variables["S"].data(),
                &c["shape"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect::<Vec<_>>()
            );
        }
    }
    // Public docs: fill/remove use six faces, even with missing corners.
    run(
        &mut e,
        "V=false(3,3,3); V(2,2,1)=1; V(2,2,3)=1; V(2,1,2)=1; V(2,3,2)=1; V(1,2,2)=1; V(3,2,2)=1; J=bwmorph3(V,'fill'); A=double(J(2,2,2)); J=bwmorph3(J,'remove'); B=double(J(2,2,2));",
    );
    assert_eq!(e.variables["A"].data(), &[1.]);
    assert_eq!(e.variables["B"].data(), &[0.]);
    run(
        &mut e,
        "V=false(3,3,3); V(1,1,1)=1; V(2,2,2)=1; J=bwmorph3(V,'clean'); N=double(nnz(J(:))); J=bwmorph3(V,'endpoints'); E=double(nnz(J(:)));",
    );
    assert_eq!(e.variables["N"].data(), &[2.]);
    assert_eq!(e.variables["E"].data(), &[2.]);
    // Center counts toward the documented 14 of 27 majority threshold.
    run(
        &mut e,
        "V=false(3,3,3); V(1:14)=1; J=bwmorph3(V,'majority'); N=double(J(2,2,2)); V(14)=0; J=bwmorph3(V,'majority'); M=double(J(2,2,2));",
    );
    assert_eq!(e.variables["N"].data(), &[1.]);
    assert_eq!(e.variables["M"].data(), &[0.]);
}

#[test]
fn lee_skeleton_matches_scikit_image() {
    let f = fixture();
    let mut e = Engine::default();
    for c in f["skeletons"].as_array().unwrap() {
        setup(&mut e, c);
        run(
            &mut e,
            "J=bwmorph3(V,'skel'); K=bwmorph3(V,'skel',Inf); D=double(nnz(J(:)~=K(:)));",
        );
        close(
            &found(&mut e),
            &values(&c["expected"]),
            0.,
            c["name"].as_str().unwrap(),
        );
        assert_eq!(e.variables["D"].data(), &[0.]);
        run(&mut e, "K=bwmorph3(J,'skel'); D=double(nnz(J(:)~=K(:)));");
        assert_eq!(e.variables["D"].data(), &[0.], "Lee fixed point");
    }
}

#[test]
fn morphology_iterations_degenerate_and_boundary() {
    let mut e = Engine::default();
    run(
        &mut e,
        "V=zeros(5,1,1); V(1:5)=-2; J=bwmorph3(V,'endpoints');",
    );
    close(
        &found(&mut e),
        &[1., 5.],
        0.,
        "nonzero input and line at boundary",
    );
    run(&mut e, "J=bwmorph3(V,'spur',2);");
    close(&found(&mut e), &[3.], 0., "two pruning iterations");
    run(&mut e, "J=bwmorph3(V,'spur',Inf);");
    close(&found(&mut e), &[3.], 0., "stable singleton");
    for op in [
        "branchpoints",
        "clean",
        "endpoints",
        "fill",
        "majority",
        "remove",
        "skel",
        "spur",
    ] {
        run(
            &mut e,
            &format!("J=bwmorph3(V,'{op}',0); D=double(nnz(J(:)~=(V(:)~=0)));"),
        );
        assert_eq!(e.variables["D"].data(), &[0.]);
    }
    run(
        &mut e,
        "V=ones(3,3,3); J=bwmorph3(V,'majority',Inf); N=double(nnz(J(:))); J=bwmorph3(zeros(3,0,2),'skel'); S=size(J);",
    );
    assert_eq!(e.variables["N"].data(), &[0.]);
    assert_eq!(e.variables["S"].data(), &[3., 0., 2.]);
}

#[test]
fn bwselect3_scipy_connectivity_and_indices() {
    let f = fixture();
    let c = &f["select"];
    let mut e = Engine::default();
    for case in c["cases"].as_array().unwrap() {
        setup(&mut e, c);
        run(
            &mut e,
            &format!("[J,I]=bwselect3(V,1,1,1,{}); R=double(I);", case["conn"]),
        );
        close(
            e.variables["R"].data(),
            &values(&case["expected"]),
            0.,
            "SciPy ndimage.label",
        );
        close(
            &found(&mut e),
            &values(&case["expected"]),
            0.,
            "selected voxel indices",
        );
    }
    for class in ["logical", "double", "single", "uint8", "uint16"] {
        setup(&mut e, c);
        run(
            &mut e,
            &format!(
                "[J,I]=bwselect3({class}(V),[1 5 1],[1 5 1],[1 5 1]); R=double(I); C=double(strcmp(class(J),'logical'));"
            ),
        );
        close(
            e.variables["R"].data(),
            &values(&c["on"]),
            0.,
            "default 26, several seeds, sorted unique indices",
        );
        assert_eq!(e.variables["C"].data(), &[1.]);
    }
    run(
        &mut e,
        "[J,I]=bwselect3(V,[],[],[]); N=double(nnz(J(:))); S=size(I); [K,B]=bwselect3(V,5,1,1); M=double(nnz(K(:)));",
    );
    assert_eq!(e.variables["N"].data(), &[0.]);
    assert_eq!(e.variables["S"].data(), &[0., 1.]);
    assert_eq!(e.variables["M"].data(), &[0.]);
}

#[test]
fn imadjustn_numpy_and_single_slice() {
    let f = fixture();
    let mut e = Engine::default();
    for c in f["adjusts"].as_array().unwrap() {
        let class = c["kind"].as_str().unwrap();
        let args = match c["mode"].as_str().unwrap() {
            "explicit" => ",[0.2 0.8],[0.9 0.2],1.7",
            "empty" => ",[],[0.9 0.2],1.7",
            _ => "",
        };
        run(
            &mut e,
            &format!(
                "V=reshape({class}([{}]),[3 4 2]); J=imadjustn(V{args}); R=double(J); C=double(strcmp(class(J),'{class}'));",
                list(&c["values"])
            ),
        );
        close(
            e.variables["R"].data(),
            &values(&c["expected"]),
            if class == "single" { 1e-7 } else { 1e-10 },
            "NumPy 3-D adjustment",
        );
        assert_eq!(e.variables["C"].data(), &[1.]);
        // A one-slice volume uses precisely the existing grayscale 2-D rules.
        for a in ["", ",[]", ",[0.2 0.8],[0.9 0.2],1.7"] {
            run(
                &mut e,
                &format!(
                    "A=reshape(V,[6 4]); J=imadjustn(reshape(A,[6 4 1]){a}); B=imadjust(A{a}); D=double(J(:))-double(B(:));"
                ),
            );
            close(
                e.variables["D"].data(),
                &[0.; 24],
                0.,
                "existing imadjust on one slice",
            );
        }
        // Default global saturation is equivalent to stretchlim(V(:)), rather
        // than per-slice or RGB limits; singleton dimensions are preserved.
        run(
            &mut e,
            "J=imadjustn(V); B=imadjustn(V,stretchlim(V(:))); D=double(J(:))-double(B(:)); A=reshape(V,[2 3 1 4]); J=imadjustn(A,[]); S=size(J);",
        );
        close(
            e.variables["D"].data(),
            &[0.; 24],
            0.,
            "global default limits",
        );
        assert_eq!(e.variables["S"].data(), &[2., 3., 1., 4.]);
    }
    run(
        &mut e,
        "J=imadjustn(ones(2,2,2)*0.4); R=J(:); K=imadjustn(reshape([NaN -Inf Inf],[1 1 3]),[]); Rn=K(:);",
    );
    close(e.variables["R"].data(), &[0.4; 8], 0., "constant fallback");
    let a = e.variables["Rn"].data();
    assert!(a[0].is_nan());
    assert_eq!(&a[1..], &[0., 1.]);
}

#[test]
fn imhistmatchn_numpy_and_single_slice() {
    let f = fixture();
    let mut e = Engine::default();
    for c in f["matches"].as_array().unwrap() {
        let class = c["kind"].as_str().unwrap();
        let bins = c["bins"].as_u64().unwrap();
        run(
            &mut e,
            &format!(
                "V=reshape({class}([{}]),[3 4 2]); F=reshape([{}],[2 3 1 2]); [J,H]=imhistmatchn(V,F,{bins}); R=double(J); C=double(strcmp(class(J),'{class}'));",
                list(&c["values"]),
                list(&c["ref"])
            ),
        );
        close(
            e.variables["R"].data(),
            &values(&c["expected"]),
            if class == "single" { 1e-7 } else { 1e-10 },
            "NumPy 3-D CDF match",
        );
        close(
            e.variables["H"].data(),
            &values(&c["hgram"]),
            0.,
            "NumPy reference histogram counts",
        );
        assert_eq!(e.variables["H"].dims().as_ref(), &[1, bins as usize]);
        assert_eq!(e.variables["C"].data(), &[1.]);
        run(
            &mut e,
            &format!(
                "A=reshape(V,[6 4]); B=reshape(F,[3 4]); [J,H]=imhistmatchn(reshape(A,[6 4 1]),B,{bins}); [K,G]=imhistmatch(A,B,{bins}); D=double(J(:))-double(K(:)); Dh=H-G;"
            ),
        );
        close(
            e.variables["D"].data(),
            &[0.; 24],
            0.,
            "existing 2-D imhistmatch",
        );
        close(
            e.variables["Dh"].data(),
            &vec![0.; bins as usize],
            0.,
            "existing hgram",
        );
        if bins == 64 {
            run(
                &mut e,
                "[J,H]=imhistmatchn(V,F); [K,G]=imhistmatchn(V,F,64); D=double(J(:))-double(K(:));",
            );
            close(e.variables["D"].data(), &[0.; 24], 0., "default 64 bins");
        }
    }
    // Mixed integer reference classes use their own full class range.
    run(
        &mut e,
        "V=uint8(reshape(0:23,[3 4 2])); F=uint16([0 32768 65535]); [J,H]=imhistmatchn(V,F,3); [K,G]=imhistmatchn(V,double(F)/65535,3); D=double(J(:))-double(K(:));",
    );
    close(
        e.variables["D"].data(),
        &[0.; 24],
        0.,
        "uint16 reference normalization",
    );
}

#[test]
fn validation_errors_and_help_examples() {
    let mut e = Engine::default();
    for (code, text) in [
        ("bwmorph3(ones(2,2,2),'bogus')", "unknown operation"),
        (
            "bwmorph3(ones(2,2,2),'clean',-1)",
            "nonnegative integer or Inf",
        ),
        (
            "bwmorph3(ones(2,2,2),'spur',1.5)",
            "nonnegative integer or Inf",
        ),
        (
            "bwmorph3(ones(2,2,2),'spur',NaN)",
            "nonnegative integer or Inf",
        ),
        ("bwmorph3(ones(2,2,2,2),'clean')", "3-D volume"),
        ("bwmorph3(1+i,'clean')", "real numeric"),
        ("bwselect3(true(2,2,2),26)", "interactive selection"),
        ("bwselect3(true(2,2,2))", "provide c, r and p"),
        (
            "bwselect3(true(2,2,2),1,1,1,8)",
            "connectivity must be 6, 18 or 26",
        ),
        ("bwselect3(true(2,2,2),[1 2],1,1)", "same length"),
        ("bwselect3(true(2,2,2),0,1,1)", "integer indices within"),
        ("bwselect3(true(2,2,2),1.5,1,1)", "integer indices within"),
        ("bwselect3(true(2,2,2),NaN,1,1)", "integer indices within"),
        (
            "bwselect3(true(2,2,2),ones(2),ones(2),ones(2))",
            "must be vectors",
        ),
        ("imadjustn(true(2,2,2))", "unsupported image class"),
        ("imadjustn(ones(2),[1 0])", "low_in must be less"),
        (
            "imadjustn(ones(2),[-0.1 1])",
            "two-element vector in [0, 1]",
        ),
        ("imadjustn(ones(2),[],[],-1)", "gamma must be"),
        ("imadjustn(ones(2),[],[],Inf)", "finite scalar"),
        ("imadjustn(ones(2),[],[],[1 2])", "finite scalar"),
        ("imhistmatchn(true(2),ones(2))", "unsupported image class"),
        ("imhistmatchn(ones(2),true(2))", "unsupported image class"),
        ("imhistmatchn([],ones(2))", "nonempty"),
        ("imhistmatchn(NaN,ones(2))", "histogram value"),
        ("imhistmatchn(ones(2),NaN)", "histogram value"),
        ("imhistmatchn(ones(2),ones(2),0)", "nbins must be"),
        ("imhistmatchn(ones(2),ones(2),2.5)", "nbins must be"),
        ("imhistmatchn(ones(2),ones(2),65537)", "nbins must be"),
        ("[A,B]=bwmorph3(true(2,2,2),'clean')", "too many output"),
        ("[A,B,C]=bwselect3(true(2,2,2),1,1,1)", "too many output"),
        ("[A,B]=imadjustn(ones(2))", "too many output"),
        ("[A,B,C]=imhistmatchn(ones(2),ones(2))", "too many output"),
        ("bwmorph3()", "not enough input"),
        ("bwselect3()", "not enough input"),
        ("imadjustn()", "not enough input"),
        ("imhistmatchn(ones(2))", "not enough input"),
    ] {
        let err = e.execute(code).expect_err(code);
        assert!(err.contains(text), "{code}: {err}, expected {text}");
    }
    // Every newly appended help example is executed here as well as by the
    // repository help-system example runner.
    let pages = include_str!("../assets/help/functions.md");
    for name in ["bwmorph3", "bwselect3", "imadjustn", "imhistmatchn"] {
        let body = pages
            .split(&format!("## {name}\n"))
            .nth(1)
            .unwrap()
            .split("\n## ")
            .next()
            .unwrap();
        for code in body
            .lines()
            .filter_map(|line| line.strip_prefix("Example: "))
        {
            run(&mut Engine::default(), code);
        }
        run(&mut e, &format!("F=exist('{name}');"));
        assert_eq!(e.variables["F"].data(), &[5.]);
    }
}

#[test]
fn workspace_admission_and_cancellation() {
    use matrust::engine::Limits;
    use std::{
        sync::atomic::Ordering,
        time::{Duration, Instant},
    };
    let mut small = Engine::with_limits(Limits {
        memory_bytes: 1024 * 1024,
        evaluation_units: None,
        ..Limits::browser()
    });
    run(&mut small, "V=zeros(30,30,30);");
    for code in [
        "bwmorph3(V,'clean')",
        "bwselect3(V,1,1,1)",
        "imadjustn(V)",
        "imhistmatchn(V,1)",
    ] {
        let err = small.execute(code).expect_err(code);
        assert!(err.contains("workspace exceeds"), "{code}: {err}");
    }
    let mut e = Engine::default();
    run(&mut e, "V=ones(150,100,200);");
    let start = Instant::now();
    run(&mut e, "J=bwmorph3(V,'majority',2);");
    assert!(
        start.elapsed() >= Duration::from_millis(100),
        "uncancelled majority filtering must exceed the cancellation delay"
    );
    let flag = e.cancellation();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        flag.store(true, Ordering::Relaxed);
    });
    let result = e.execute("K=bwmorph3(V,'majority',2);");
    thread.join().unwrap();
    assert!(result.unwrap_err().contains("cancel"));
}

#[test]
#[ignore = "manual numerical timing under optimized gate profile"]
fn benchmark_volume_morph() {
    use std::time::Instant;
    // Each pool is created outside the timed work. Kernels are deliberately
    // serial; measure both settings before considering a size-based parallel path.
    for workers in [1, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| {
            let mut e = Engine::default();
            run(
                &mut e,
                "V=reshape(mod(1:65536,251)/250,[64 64 16]); B=V>0.4; S=ones(25,25,25);",
            );
            for code in [
                "J=bwmorph3(B,'branchpoints');",
                "J=bwmorph3(B,'majority',2);",
                "J=bwmorph3(S,'skel');",
                "[J,I]=bwselect3(B,2,60,1,26);",
                "J=imadjustn(V);",
                "[J,H]=imhistmatchn(V,V,64);",
            ] {
                let start = Instant::now();
                run(&mut e, code);
                println!(
                    "workers={workers}, {code} elapsed_ms={:.3}",
                    start.elapsed().as_secs_f64() * 1000.
                );
            }
        });
    }
}

#[test]
fn imadjustn_global_one_percent_saturation() {
    // NumPy reference: 200 voxels with two outlier tails, so 1% actually
    // saturates more than the extremum. A single global histogram spans slices.
    let f = fixture();
    let c = &f["saturation"];
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "V=reshape([{}],[5 5 8]); J=imadjustn(V); L=stretchlim(V(:));",
            list(&c["values"])
        ),
    );
    close(
        e.variables["J"].data(),
        &values(&c["expected"]),
        1e-14,
        "NumPy global 1% saturation",
    );
    close(
        e.variables["L"].data(),
        &values(&c["limits"]),
        0.,
        "NumPy histogram quantile limits",
    );
    run(&mut e, "J=imadjustn([NaN 0.5],[],[],0); R=J(:);");
    assert!(e.variables["R"].data()[0].is_nan());
    assert_eq!(e.variables["R"].data()[1], 1.);
}
