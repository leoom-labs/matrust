//! References: SciPy ndimage correlate / correlate1d (mode nearest) with the
//! documented 3-D Sobel and Prewitt kernels, and NumPy hypot / arctan2.
//! scipy.ndimage.sobel is not the Sobel reference. Generate with
//! tool/ref-python.sh tool/refs/image/image_volume_gradient.py.
use matrust::Engine;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}

fn close(got: &[f64], want: &[f64], tol: f64, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}");
    for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
        assert!((a - b).abs() <= tol, "{label}[{i}]: {a} != {b} (tol {tol})");
    }
}

fn nums(v: &serde_json::Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

fn fixture() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/image/image_volume_gradient.json")).unwrap()
}

fn radius(i: usize, shape: [usize; 3], center: [f64; 3]) -> f64 {
    let y = (i % shape[0]) as f64;
    let x = ((i / shape[0]) % shape[1]) as f64;
    let z = (i / (shape[0] * shape[1])) as f64;
    let (dy, dx, dz) = (y - center[0], x - center[1], z - center[2]);
    (dy * dy + dx * dx + dz * dz).sqrt()
}

#[test]
fn gradients_scipy_mixed_volume_all_methods() {
    let json = fixture();
    let source = json["source"].as_str().unwrap();
    let mut e = Engine::default();
    run(&mut e, json["mixed_setup"].as_str().unwrap());
    for case in json["gradients"].as_array().unwrap() {
        let method = case["method"].as_str().unwrap();
        run(
            &mut e,
            &format!(
                "[Gx,Gy,Gz]=imgradientxyz(V,'{method}'); [Gmag,Gaz,Gelev]=imgradient3(V,'{method}');"
            ),
        );
        for (var, key, tol) in [
            ("Gx", "gx", 1e-12),
            ("Gy", "gy", 1e-12),
            ("Gz", "gz", 1e-12),
            ("Gmag", "mag", 1e-9),
            ("Gaz", "az", 1e-9),
            ("Gelev", "el", 1e-9),
        ] {
            let want = nums(&case[key]);
            assert_eq!(
                e.variables[var].dims().as_ref(),
                &[5, 4, 3],
                "{method} {var} size"
            );
            close(
                e.variables[var].data(),
                &want,
                tol,
                &format!("{method}/{var}: {source}"),
            );
        }
    }
    // uint8 uses the raw codes (not scaled). single stores the f64 result as float32.
    run(
        &mut e,
        "U=uint8(V); [Ux,Uy,Uz]=imgradientxyz(U,'sobel'); [Dx,Dy,Dz]=imgradientxyz(V,'sobel'); E=[Ux(:)-Dx(:);Uy(:)-Dy(:);Uz(:)-Dz(:)]; Cu=double(strcmp(class(Ux),'double'));",
    );
    close(
        e.variables["E"].data(),
        &vec![0.0; 5 * 4 * 3 * 3],
        0.0,
        "uint8 raw codes match double",
    );
    assert_eq!(e.variables["Cu"].data(), &[1.0]);
    let central = json["gradients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["method"] == "central")
        .unwrap();
    run(
        &mut e,
        "S=single(V); [Sx,Sy,Sz]=imgradientxyz(S,'central'); [Sm,Sa,Se]=imgradient3(S,'central'); Cs=double(strcmp(class(Sx),'single')&&strcmp(class(Sm),'single'));",
    );
    assert_eq!(e.variables["Cs"].data(), &[1.0], "single stays single");
    for (var, key) in [
        ("Sx", "gx"),
        ("Sy", "gy"),
        ("Sz", "gz"),
        ("Sm", "mag"),
        ("Sa", "az"),
        ("Se", "el"),
    ] {
        run(&mut e, &format!("R=double({var});"));
        let want: Vec<f64> = nums(&central[key])
            .into_iter()
            .map(|v| v as f32 as f64)
            .collect();
        close(
            e.variables["R"].data(),
            &want,
            2e-5,
            &format!("single {var} float32 of {source}"),
        );
    }
    run(
        &mut e,
        "L=V>20; [Lx,Ly,Lz]=imgradientxyz(L,'intermediate'); [Dx,Dy,Dz]=imgradientxyz(double(L),'intermediate'); E=max(abs([Lx(:)-Dx(:);Ly(:)-Dy(:);Lz(:)-Dz(:)])); Cl=double(strcmp(class(Lx),'double'));",
    );
    close(
        e.variables["E"].data(),
        &[0.0],
        0.0,
        "logical input matches double(logical)",
    );
    assert_eq!(e.variables["Cl"].data(), &[1.0]);
}

#[test]
fn gradients_numpy_ramp_signs_borders_and_component_form() {
    let mut e = Engine::default();
    // Unit ramps. Interior of a length>=3 axis is constant; replicate borders are half for Sobel.
    run(&mut e, "[Y,X,Z]=ndgrid(1:5,1:6,1:4);");
    let samples = [
        ("sobel", 44.0, 22.0, 22.0),
        ("prewitt", 18.0, 9.0, 9.0),
        ("central", 1.0, 0.5, 0.5),
        ("intermediate", 1.0, 1.0, 0.0),
    ];
    for (method, interior, first, last) in samples {
        run(
            &mut e,
            &format!(
                "[Gx,Gy,Gz]=imgradientxyz(X,'{method}'); [M,A,El]=imgradient3(X,'{method}'); R=[Gx(3,3,2) Gx(3,1,2) Gx(3,6,2) Gy(3,3,2) Gz(3,3,2) M(3,3,2) A(3,3,2) El(3,3,2)]; Zg=max(abs([Gy(:);Gz(:)]));"
            ),
        );
        close(
            e.variables["R"].data(),
            &[interior, first, last, 0.0, 0.0, interior.abs(), 0.0, 0.0],
            1e-12,
            &format!("NumPy x-ramp {method}"),
        );
        close(
            e.variables["Zg"].data(),
            &[0.0],
            0.0,
            &format!("{method} other axes"),
        );
    }
    for (method, interior) in [
        ("sobel", 44.0),
        ("prewitt", 18.0),
        ("central", 1.0),
        ("intermediate", 1.0),
    ] {
        run(
            &mut e,
            &format!(
                "[Gx,Gy,Gz]=imgradientxyz(Y,'{method}'); [M,A,El]=imgradient3(Y,'{method}'); R=[Gy(3,3,2) Gx(3,3,2) Gz(3,3,2) A(3,3,2) El(3,3,2)];"
            ),
        );
        close(
            e.variables["R"].data(),
            &[interior, 0.0, 0.0, -90.0, 0.0],
            1e-12,
            &format!("NumPy y-ramp {method} azimuth -90"),
        );
        run(
            &mut e,
            &format!(
                "[Gx,Gy,Gz]=imgradientxyz(Z,'{method}'); [M,A,El]=imgradient3(Z,'{method}'); R=[Gz(3,3,2) Gx(3,3,2) Gy(3,3,2) A(3,3,2) El(3,3,2)];"
            ),
        );
        close(
            e.variables["R"].data(),
            &[interior, 0.0, 0.0, 0.0, 90.0],
            1e-12,
            &format!("NumPy z-ramp {method} elevation +90"),
        );
    }
    run(
        &mut e,
        "[Gx,Gy,Gz]=imgradientxyz(-X,'sobel'); [M,A,El]=imgradient3(-X,'sobel'); R=[Gx(3,3,2) A(3,3,2) El(3,3,2)];",
    );
    close(
        e.variables["R"].data(),
        &[-44.0, -180.0, 0.0],
        1e-12,
        "negative x ramp azimuth is -180",
    );
    run(
        &mut e,
        "[A,B]=imgradientxyz(X,'prewitt'); Gx=imgradientxyz(X,'prewitt'); [C,D,E]=imgradientxyz(X,'Prewitt'); R=[max(abs(A(:)-C(:))) max(abs(B(:)-D(:))) max(abs(Gx(:)-C(:)))];",
    );
    close(
        e.variables["R"].data(),
        &[0.0, 0.0, 0.0],
        0.0,
        "nargout and default case",
    );
    run(
        &mut e,
        "[Gx,Gy,Gz]=imgradientxyz(X); [A,B,C]=imgradientxyz(X,'sobel'); [M,Az,El]=imgradient3(X); [M2,Az2,El2]=imgradient3(X,'SoBel'); [M3,Az3,El3]=imgradient3(Gx,Gy,Gz); R=max(abs([Gx(:)-A(:);Gy(:)-B(:);Gz(:)-C(:);M(:)-M2(:);Az(:)-Az2(:);El(:)-El2(:);M(:)-M3(:);Az(:)-Az3(:);El(:)-El3(:)]));",
    );
    close(
        e.variables["R"].data(),
        &[0.0],
        1e-12,
        "default sobel matches component form",
    );
    // Gx, Gy, Gz -> (mag, azimuth, elevation). Gy = +0 with Gx < 0 stays at -180.
    run(
        &mut e,
        "Gx=reshape([1 0 -1 0 0],[1 1 5]); Gy=reshape([0 1 0 0 -1],[1 1 5]); Gz=reshape([0 0 1 -1 0],[1 1 5]); [M,A,El]=imgradient3(Gx,Gy,Gz); R=[M(:);A(:);El(:)];",
    );
    let root2 = 2.0_f64.sqrt();
    close(
        e.variables["R"].data(),
        &[
            1.0, 1.0, root2, 1.0, 1.0, 0.0, -90.0, -180.0, 0.0, 90.0, 0.0, 0.0, 45.0, -90.0, 0.0,
        ],
        1e-12,
        "NumPy component-form signs",
    );
    run(&mut e, "[Y,X,Z]=ndgrid(1:3,1:2,1:3);");
    run(&mut e, "[Gx,Gy,Gz]=imgradientxyz(X,'central'); Rc=Gx(:);");
    close(
        e.variables["Rc"].data(),
        &[0.5; 3 * 2 * 3],
        1e-12,
        "central length-2 axis is half the step",
    );
    run(
        &mut e,
        "[Gx,Gy,Gz]=imgradientxyz(X,'intermediate'); A=Gx(:,1,:); B=Gx(:,2,:);",
    );
    close(
        e.variables["A"].data(),
        &[1.0; 9],
        0.0,
        "intermediate first plane",
    );
    close(
        e.variables["B"].data(),
        &[0.0; 9],
        0.0,
        "intermediate last plane",
    );
    run(
        &mut e,
        "V=ones(3,1,3); [Gx,Gy,Gz]=imgradientxyz(V,'central'); Rc=max(abs([Gx(:);Gy(:);Gz(:)])); [Gx,Gy,Gz]=imgradientxyz(V,'intermediate'); Ri=max(abs([Gx(:);Gy(:);Gz(:)]));",
    );
    close(
        e.variables["Rc"].data(),
        &[0.0],
        0.0,
        "central singleton axis",
    );
    close(
        e.variables["Ri"].data(),
        &[0.0],
        0.0,
        "intermediate singleton axis",
    );
    run(
        &mut e,
        "[Gx,Gy,Gz]=imgradientxyz(zeros(0,2,3)); S=size(Gx); N=double(numel(Gx)+numel(Gy)+numel(Gz)); C=double(strcmp(class(Gx),'double')); [Gs,Gs2,Gs3]=imgradientxyz(single(zeros(0,2,3))); Cs=double(strcmp(class(Gs),'single'));",
    );
    assert_eq!(e.variables["S"].data(), &[0.0, 2.0, 3.0]);
    assert_eq!(e.variables["N"].data(), &[0.0]);
    assert_eq!(e.variables["C"].data(), &[1.0]);
    assert_eq!(e.variables["Cs"].data(), &[1.0]);
    run(
        &mut e,
        "[Gx,Gy,Gz]=imgradientxyz(int64(ones(2,2,2))); R=max(abs([Gx(:);Gy(:);Gz(:)])); C=double(strcmp(class(Gx),'double'));",
    );
    close(e.variables["R"].data(), &[0.0], 0.0, "int64 constant");
    assert_eq!(e.variables["C"].data(), &[1.0]);
}

#[test]
fn gradients_scipy_sphere_all_methods() {
    let json = fixture();
    let mut e = Engine::default();
    run(&mut e, json["sphere_setup"].as_str().unwrap());
    for case in json["sphere_gradients"].as_array().unwrap() {
        let method = case["method"].as_str().unwrap();
        run(&mut e, &format!("[Gx,Gy,Gz]=imgradientxyz(V,'{method}');"));
        for (var, key) in [("Gx", "gx"), ("Gy", "gy"), ("Gz", "gz")] {
            close(
                e.variables[var].data(),
                &nums(&case[key]),
                1e-12,
                &format!("SciPy sphere {method} {var}"),
            );
        }
    }
}

#[test]
fn edge3_scipy_sphere_shell_counts_and_classes() {
    let json = fixture();
    let source = json["source"].as_str().unwrap();
    let mut e = Engine::default();
    run(&mut e, json["sphere_setup"].as_str().unwrap());
    let shape = [11usize, 11, 11];
    for case in json["edges"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        run(&mut e, case["call"].as_str().unwrap());
        run(
            &mut e,
            "R=double(BW); C=double(strcmp(class(BW),'logical')); S=size(BW);",
        );
        assert_eq!(e.variables["C"].data(), &[1.0], "{name} logical");
        assert_eq!(e.variables["S"].data(), &[11.0, 11.0, 11.0], "{name} size");
        let want: Vec<f64> = case["mask"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap() as f64)
            .collect();
        close(
            e.variables["R"].data(),
            &want,
            0.0,
            &format!("{name}: {source}"),
        );
        let center: [f64; 3] = [0, 1, 2].map(|i| case["center"][i].as_f64().unwrap());
        let r_min = case["r_min"].as_f64().unwrap();
        let r_max = case["r_max"].as_f64().unwrap();
        let interior = case["interior"].as_f64().unwrap();
        let count = case["count"].as_u64().unwrap() as usize;
        let mut n_true = 0usize;
        for (i, &v) in e.variables["R"].data().iter().enumerate() {
            let r = radius(i, shape, center);
            if v != 0.0 {
                n_true += 1;
                assert!(
                    r + 1e-8 >= r_min && r - 1e-8 <= r_max,
                    "{name} voxel {i} radius {r} outside {r_min}..{r_max}"
                );
            }
            if r < interior {
                assert_eq!(v, 0.0, "{name} interior voxel {i} r={r}");
            }
        }
        assert_eq!(n_true, count, "{name} shell count");
        assert!(count > 0 && count < shape.iter().product(), "{name}");
    }
    run(
        &mut e,
        "U=uint8(V*255); Bu=edge3(U,'sobel',0.1); Bd=edge3(V,'sobel',0.1); E=max(abs(double(Bu(:))-double(Bd(:)))); Cu=double(strcmp(class(Bu),'logical')); Bs=edge3(single(V),'approxcanny',0.4); Bc=edge3(V,'approxcanny',0.4); Es=max(abs(double(Bs(:))-double(Bc(:))));",
    );
    close(
        e.variables["E"].data(),
        &[0.0],
        0.0,
        "uint8 0/255 matches double 0/1 after scaling",
    );
    close(
        e.variables["Es"].data(),
        &[0.0],
        0.0,
        "single 0/1 approxcanny matches double",
    );
    assert_eq!(e.variables["Cu"].data(), &[1.0]);
    run(
        &mut e,
        "BW=edge3(zeros(0,2,3),'sobel',0.1); S=size(BW); N=double(numel(BW)); C=double(strcmp(class(BW),'logical'));",
    );
    assert_eq!(e.variables["S"].data(), &[0.0, 2.0, 3.0]);
    assert_eq!(e.variables["N"].data(), &[0.0]);
    assert_eq!(e.variables["C"].data(), &[1.0]);
    run(
        &mut e,
        "BW=edge3(ones(2,2,2),'approxcanny',[0 0.5]); R=max(double(BW(:)));",
    );
    close(
        e.variables["R"].data(),
        &[0.0],
        0.0,
        "low threshold 0 is allowed",
    );
    run(
        &mut e,
        "BW=edge3(ones(2,2,2),'SoBel',0.1,'Thinning'); R=double(nnz(BW(:)));",
    );
    close(
        e.variables["R"].data(),
        &[0.0],
        0.0,
        "constant volume has no Sobel edge",
    );
}

#[test]
fn error_texts() {
    let cases = [
        ("imgradientxyz()", "not enough input arguments"),
        ("imgradient3()", "not enough input arguments"),
        ("edge3(ones(2,2,2))", "not enough input arguments"),
        ("edge3(ones(2,2,2),'sobel')", "not enough input arguments"),
        (
            "imgradientxyz(ones(2,2,2),'sobel',1)",
            "too many input arguments",
        ),
        (
            "imgradient3(ones(2,2,2),'sobel',1,2)",
            "too many input arguments",
        ),
        (
            "edge3(ones(2,2,2),'sobel',0.1,'nothinning',1)",
            "too many input arguments",
        ),
        (
            "[A,B,C,D]=imgradientxyz(ones(2,2,2))",
            "at most three outputs",
        ),
        (
            "[A,B,C,D]=imgradient3(ones(2,2,2))",
            "at most three outputs",
        ),
        ("[A,B]=edge3(ones(2,2,2),'sobel',0.1)", "at most one output"),
        ("imgradientxyz(ones(3,3))", "expected a 3-D volume"),
        (
            "imgradientxyz(reshape(1:16,[2 2 2 2]))",
            "expected a 3-D volume",
        ),
        ("edge3(ones(4,4),'sobel',0.1)", "expected a 3-D volume"),
        (
            "imgradientxyz(complex(ones(2,2,2),ones(2,2,2)))",
            "complex volumes are not supported",
        ),
        (
            "edge3(complex(ones(2,2,2),zeros(2,2,2)),'sobel',0.1)",
            "complex volumes are not supported",
        ),
        ("imgradientxyz(ones(2,2,2),1)", "method must be text"),
        ("edge3(ones(2,2,2),1,0.1)", "method must be text"),
        (
            "imgradientxyz(ones(2,2,2),'roberts')",
            "unknown gradient method",
        ),
        (
            "imgradient3(ones(2,2,2),'roberts')",
            "unknown gradient method",
        ),
        ("edge3(ones(2,2,2),'canny',0.1)", "unknown method"),
        ("edge3(ones(2,2,2),'prewitt',0.1)", "unknown method"),
        (
            "edge3(ones(2,2,2),'sobel',-0.1)",
            "threshold must be a nonnegative scalar",
        ),
        (
            "edge3(ones(2,2,2),'sobel',[0.1 0.2])",
            "threshold must be a nonnegative scalar",
        ),
        (
            "edge3(ones(2,2,2),'approxcanny',0)",
            "threshold must be a scalar or [low high]",
        ),
        (
            "edge3(ones(2,2,2),'approxcanny',1)",
            "threshold must be a scalar or [low high]",
        ),
        (
            "edge3(ones(2,2,2),'approxcanny',[0.5 0.2])",
            "threshold must be a scalar or [low high]",
        ),
        (
            "edge3(ones(2,2,2),'approxcanny',0.4,0)",
            "sigma must be positive and at most 64",
        ),
        (
            "edge3(ones(2,2,2),'approxcanny',0.4,65)",
            "sigma must be positive and at most 64",
        ),
        (
            "edge3(ones(2,2,2),'approxcanny',0.4,[0.5 0.5 0])",
            "sigma must be positive and at most 64",
        ),
        (
            "edge3(ones(2,2,2),'approxcanny',0.4,[1 2; 3 4])",
            "sigma must be a scalar or 1-by-3 vector",
        ),
        (
            "edge3(ones(2,2,2),'sobel',0.1,'both')",
            "unsupported option",
        ),
        (
            "imgradient3(ones(2,2,2),ones(2,2,2),ones(2,3,2))",
            "same size",
        ),
        (
            "imgradient3(true(2,2,2),true(2,2,2),true(2,2,2))",
            "must be numeric",
        ),
        (
            "imgradient3(ones(2,2),ones(2,2),ones(2,2))",
            "expected a 3-D volume",
        ),
        (
            "V=ones(2,2,2); V(1)=NaN; edge3(V,'sobel',0.1)",
            "must not contain NaN or Inf",
        ),
        (
            "V=ones(2,2,2); V(1)=Inf; edge3(V,'approxcanny',0.4)",
            "must not contain NaN or Inf",
        ),
        ("imgradientxyz(zeros(160,160,160))", "work limit exceeded"),
        (
            "edge3(zeros(160,160,160),'sobel',0.1)",
            "work limit exceeded",
        ),
    ];
    for (code, msg) in cases {
        let mut e = Engine::default();
        let err = e.execute(code).unwrap_err();
        assert!(err.contains(msg), "{code}: {err} (missing {msg})");
    }
}
