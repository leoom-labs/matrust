//! Clean-room expected values: tool/refs/image/gabor_histmatch.py (NumPy,
//! SciPy PCHIP/direct convolution; skimage histogram cross-check only).
use matrust::{Array, Engine, Matrix, engine::Limits};

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}
fn close(a: &[f64], b: &[f64], tol: f64) {
    assert_eq!(a.len(), b.len());
    for (i, (&a, &b)) in a.iter().zip(b).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "element {i}: {a} != {b}, tolerance {tol}"
        );
    }
}
fn pairs(f: &str) -> (Vec<f64>, Vec<f64>) {
    let mut a = Vec::new();
    let mut b = Vec::new();
    let numbers: Vec<f64> = f.split_whitespace().map(|v| v.parse().unwrap()).collect();
    for p in numbers.as_chunks::<2>().0 {
        a.push(p[0]);
        b.push(p[1]);
    }
    (a, b)
}
fn phase_close(a: &[f64], b: &[f64], tol: f64) {
    assert_eq!(a.len(), b.len());
    for (&a, &b) in a.iter().zip(b) {
        // Branch cuts at +/-pi represent the same documented phase angle.
        let delta = (a - b).sin().atan2((a - b).cos()).abs();
        assert!(delta <= tol, "phase {a} != {b}: {delta}");
    }
}

#[test]
fn gabor_daugman_jain_numpy_properties_kernels_order_and_value_objects() {
    let mut e = Engine::default();
    run(
        &mut e,
        "g=gabor([4 8],[0 45]); C=class(g); S=size(g); q=g(1); B=q.SpatialFrequencyBandwidth; A=q.SpatialAspectRatio;",
    );
    assert_eq!(e.variables["S"].data(), &[1., 4.]);
    assert_eq!(e.variables["B"].data(), &[1.]);
    assert_eq!(e.variables["A"].data(), &[0.5]);
    let mut fixture = include_str!("fixtures/image/gabor_kernels.txt").split_whitespace();
    for (i, (w, o)) in [(4., 0.), (8., 0.), (4., 45.), (8., 45.), (3., 60.)]
        .into_iter()
        .enumerate()
    {
        if i == 4 {
            run(
                &mut e,
                "q=gabor(3,60,'SpatialFrequencyBandwidth',2,'SpatialAspectRatio',0.8);",
            );
        } else {
            run(&mut e, &format!("q=g({});", i + 1));
        }
        run(
            &mut e,
            "W=q.Wavelength; O=q.Orientation; K=q.SpatialKernel; KR=real(K); KI=imag(K); KS=size(K);",
        );
        assert_eq!(e.variables["W"].data(), &[w]);
        assert_eq!(e.variables["O"].data(), &[o]);
        let n: usize = fixture.next().unwrap().parse().unwrap();
        assert_eq!(e.variables["KS"].data(), &[n as f64, n as f64]);
        let mut real = Vec::new();
        let mut imag = Vec::new();
        for _ in 0..n * n {
            real.push(fixture.next().unwrap().parse().unwrap());
            imag.push(fixture.next().unwrap().parse().unwrap());
        }
        close(e.variables["KR"].data(), &real, 1e-12);
        close(e.variables["KI"].data(), &imag, 1e-12);
        assert_eq!(e.variables["KR"].data()[n * n / 2], 1.);
    }
    assert!(fixture.next().is_none());
    run(&mut e, "alias=g; q=alias(2); K2=q.SpatialKernel;");
    for prop in [
        "Wavelength",
        "Orientation",
        "SpatialFrequencyBandwidth",
        "SpatialAspectRatio",
        "SpatialKernel",
    ] {
        let err = e.execute(&format!("q.{prop}=2;")).unwrap_err();
        assert!(err.contains("read-only"), "{err}");
    }
    let scalar = e.execute("disp(q)").unwrap().output.join("\n");
    let bank = e.execute("disp(g)").unwrap().output.join("\n");
    assert!(scalar.contains("gabor with properties"), "{scalar}");
    assert!(bank.contains("1x4 gabor array with properties"), "{bank}");
    assert!(bank.contains("SpatialKernel") && !bank.contains("MatRustObjectKind"));
    run(
        &mut e,
        "T=isa(g,'gabor'); nv=gabor(4,0,'SpatialFrequencyBandwidth',[1 2],'SpatialAspectRatio',[0.5 1]); q=nv(3); BW=q.SpatialFrequencyBandwidth; AR=q.SpatialAspectRatio;",
    );
    assert_eq!(e.variables["BW"].data(), &[1.]);
    assert_eq!(e.variables["AR"].data(), &[1.]);
    assert_eq!(e.logical_variables["T"].data(), &[1]);
}

#[test]
fn imgaborfilt_numpy_fft_32x32_sinusoid_magnitude_phase() {
    let mut e = Engine::default();
    run(
        &mut e,
        "[X,Y]=meshgrid(0:31,0:31); I=cos(2*pi*X/4); [M,P]=imgaborfilt(I,4,0); [N,Q]=imgaborfilt(I,gabor(4,0));",
    );
    let (mag, phase) = pairs(include_str!("fixtures/image/gabor_sinusoid.txt"));
    close(e.variables["M"].data(), &mag, 1e-9);
    phase_close(e.variables["P"].data(), &phase, 1e-9);
    close(e.variables["N"].data(), &mag, 1e-9);
    phase_close(e.variables["Q"].data(), &phase, 1e-9);
    run(
        &mut e,
        "[S,T]=imgaborfilt(single(I),4,0); SD=double(S); TD=double(T); SC=isa(S,'single'); TC=isa(T,'single');",
    );
    close(e.variables["SD"].data(), &mag, 1e-5);
    phase_close(e.variables["TD"].data(), &phase, 1e-6);
    assert_eq!(e.logical_variables["SC"].data(), &[1]);
    assert_eq!(e.logical_variables["TC"].data(), &[1]);
}

#[test]
fn imgaborfilt_numpy_bank_shape_order_symmetric_padding_and_classes() {
    let mut e = Engine::default();
    run(
        &mut e,
        "I=reshape(0:14,3,5)/14; g=gabor([4 8],[0 45]); [M,P]=imgaborfilt(I,g); S=size(M); [F,Q]=imgaborfilt(single(I),g); FS=size(F); FD=double(F);",
    );
    let (mag, phase) = pairs(include_str!("fixtures/image/gabor_bank.txt"));
    assert_eq!(e.variables["S"].data(), &[3., 5., 4.]);
    assert_eq!(e.variables["FS"].data(), &[3., 5., 4.]);
    close(e.variables["M"].data(), &mag, 1e-9);
    phase_close(e.variables["P"].data(), &phase, 1e-9);
    close(e.variables["FD"].data(), &mag, 1e-5);
    for cls in ["uint8", "uint16", "int16", "double"] {
        run(
            &mut e,
            &format!(
                "A={cls}([0 1;2 3]); [M,P]=imgaborfilt(A,3,60,'SpatialFrequencyBandwidth',2,'SpatialAspectRatio',0.8); D=imgaborfilt(double(A),gabor(3,60,'SpatialFrequencyBandwidth',2,'SpatialAspectRatio',0.8)); E=isa(M,'double');"
            ),
        );
        close(e.variables["M"].data(), e.variables["D"].data(), 1e-10);
        assert_eq!(e.logical_variables["E"].data(), &[1]);
    }
}

fn json_numbers(v: &serde_json::Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn fixture_matrix(e: &mut Engine, key: &str, data: &serde_json::Value, dims: &serde_json::Value) {
    let dims: Vec<usize> = dims
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_u64().unwrap() as usize)
        .collect();
    e.variables.insert(
        key.into(),
        Matrix::from_column_vec(dims[0], dims[1..].iter().product(), json_numbers(data))
            .unwrap()
            .with_dims(&dims)
            .unwrap(),
    );
}

#[test]
fn imhistmatch_numpy_scipy_pchip_full_class_rgb_bins_methods_and_hgram() {
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/histmatch.json")).unwrap();
    for c in cases.as_array().unwrap() {
        let mut e = Engine::default();
        fixture_matrix(&mut e, "A0", &c["a"], &c["dims"]);
        fixture_matrix(&mut e, "R0", &c["ref"], &c["refdims"]);
        let cls = c["cls"].as_str().unwrap();
        let refcls = c["refcls"].as_str().unwrap();
        let method = c["method"].as_str().unwrap();
        let n = c["n"].as_u64().unwrap();
        run(
            &mut e,
            &format!(
                "A={cls}(A0); R={refcls}(R0); [B,H]=imhistmatch(A,R,{n},'Method','{method}'); BD=double(B); BS=size(B); HS=size(H); C=isa(B,'{cls}');"
            ),
        );
        close(
            e.variables["BD"].data(),
            &json_numbers(&c["b"]),
            if cls == "single" { 1e-7 } else { 1e-12 },
        );
        close(e.variables["H"].data(), &json_numbers(&c["h"]), 0.);
        close(e.variables["BS"].data(), &json_numbers(&c["dims"]), 0.);
        close(e.variables["HS"].data(), &json_numbers(&c["hdims"]), 0.);
        assert_eq!(e.logical_variables["C"].data(), &[1]);
        if n == 64 {
            run(
                &mut e,
                &format!("[D,HD]=imhistmatch(A,R,'Method','{method}'); DD=double(D);"),
            );
            close(e.variables["DD"].data(), e.variables["BD"].data(), 0.);
            if method == "uniform" {
                run(&mut e, "E=imhistmatch(A,R); ED=double(E);");
                close(e.variables["ED"].data(), e.variables["BD"].data(), 0.);
            }
        }
    }
}

#[test]
fn imhistmatch_numpy_uniform_original_fixture_and_scipy_degenerate_cdf() {
    let mut e = Engine::default();
    run(
        &mut e,
        "[B,H]=imhistmatch(uint8([0 40;100 200]),uint8([0 0;180 255]),4); BD=double(B);",
    );
    close(e.variables["BD"].data(), &[0., 170., 0., 255.], 0.);
    close(e.variables["H"].data(), &[2., 0., 1., 1.], 0.);
    // A constant source has a single PCHIP knot; a single reference bin maps
    // to its only class level. NaNs in a partially populated source survive.
    run(
        &mut e,
        "B=imhistmatch(ones(2),zeros(3),4,'Method','polynomial'); [C,H]=imhistmatch(int16([0 1]),int16([-4 9]),1); CD=double(C); N=imhistmatch([NaN 0],0,4,'Method','polynomial');",
    );
    close(e.variables["B"].data(), &[0.; 4], 0.);
    close(e.variables["CD"].data(), &[-32768.; 2], 0.);
    close(e.variables["H"].data(), &[2.], 0.);
    assert!(e.variables["N"].data()[0].is_nan());
}

#[test]
fn gabor_histmatch_documented_validation_and_bounds() {
    let mut e = Engine::default();
    for (code, needle) in [
        ("gabor(1,0)", "Wavelength"),
        ("gabor(4,361)", "Orientation"),
        ("gabor(4,NaN)", "Orientation"),
        ("gabor([2 3;4 5],0)", "vector"),
        (
            "gabor(4,0,'SpatialFrequencyBandwidth',0)",
            "SpatialFrequencyBandwidth",
        ),
        ("gabor(4,0,'SpatialAspectRatio',-1)", "SpatialAspectRatio"),
        ("gabor(4,0,'Unknown',1)", "unknown option"),
        ("gabor(4,0,'SpatialAspectRatio')", "Name-Value"),
        ("gabor(1e20,0)", "memory limit"),
        (
            "gabor(4,0,'SpatialFrequencyBandwidth',1e-20)",
            "memory limit",
        ),
        ("[a,b]=gabor(4,0)", "too many output"),
        ("imgaborfilt(ones(2))", "expected"),
        ("imgaborfilt(ones(2),1)", "gabor"),
        ("imgaborfilt(ones(2),[4 8],0)", "scalar"),
        ("imgaborfilt(ones(2,2,3),4,0)", "grayscale"),
        ("imgaborfilt([NaN 0],4,0)", "finite"),
        ("imgaborfilt([1i 0],4,0)", "complex"),
        ("imgaborfilt([],4,0)", "nonempty"),
        ("[a,b,c]=imgaborfilt(1,4,0)", "too many output"),
        ("imhistmatch(1)", "expected"),
        ("imhistmatch(1,1,0)", "nbins"),
        ("imhistmatch(1,1,1.5)", "nbins"),
        ("imhistmatch(1,1,65537)", "nbins"),
        ("imhistmatch(1,1,'Method','bad')", "uniform or polynomial"),
        ("imhistmatch(1,1,'Method')", "Method value"),
        ("imhistmatch(1,1,'Unknown','uniform')", "unknown option"),
        ("imhistmatch(1,ones(2,2,3))", "grayscale reference"),
        ("imhistmatch(ones(2,2,2),1)", "grayscale or RGB"),
        ("imhistmatch(uint32(1),1)", "class"),
        ("imhistmatch(true,1)", "class"),
        ("imhistmatch([],1)", "nonempty"),
        ("imhistmatch(1i,1)", "complex"),
        ("imhistmatch(1,NaN)", "histogram value"),
        (
            "imhistmatch(NaN,0,'Method','polynomial')",
            "histogram value",
        ),
        ("[a,b,c]=imhistmatch(1,1)", "too many output"),
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(err.contains(needle), "{code}: expected {needle}, got {err}");
    }
    let mut limits = Limits::browser();
    limits.memory_bytes = 64 * 1024;
    let mut small = Engine::with_limits(limits);
    let err = small.execute("imgaborfilt(ones(8),4,0)").unwrap_err();
    assert!(err.contains("memory limit"), "{err}");
    // Struct-backed assignment keeps immutable kernel payloads shared.
    run(&mut e, "g=gabor(4,0); copy=g;");
    let Some(Array::Struct(g)) = e.array("g") else {
        panic!()
    };
    let Some(Array::Struct(copy)) = e.array("copy") else {
        panic!()
    };
    let f = g.field_index("SpatialKernel").unwrap();
    assert!(std::sync::Arc::ptr_eq(
        g.get(f, 0).unwrap(),
        copy.get(f, 0).unwrap()
    ));
}

#[test]
fn gabor_histmatch_help_examples_execute() {
    for name in ["gabor", "imgaborfilt", "imhistmatch"] {
        let page = matrust::help::page(name).unwrap();
        assert!(page.contains("Differences from MATLAB:"));
        let mut count = 0;
        for example in page.lines().filter_map(|s| s.strip_prefix("Example: ")) {
            run(&mut Engine::default(), example);
            count += 1;
        }
        assert!(count > 0, "{name}");
    }
}
