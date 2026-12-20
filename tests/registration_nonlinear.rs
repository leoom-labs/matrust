//! References: NumPy lstsq in documented IPT order; scipy.spatial.Delaunay
//! plus per-triangle affine (cross-checked with skimage estimate(fixed,moving));
//! independent NumPy Goshtasby (1988) LWM; GNU Octave image cp2tform polynomial;
//! scipy.ndimage.map_coordinates(order=1). Never MATLAB.
//! Regenerate: bash tool/ref-python.sh tool/refs/image/registration_nonlinear.py.
use matrust::{Array, Engine};
use serde_json::Value as Json;
fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/registration_nonlinear.json")).unwrap()
}
fn run(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|err| panic!("{s}: {err}"));
}
fn get(e: &mut Engine, s: &str) -> Vec<f64> {
    run(e, &format!("got__={s};"));
    match e.array("got__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{s}: {other:?}"),
    }
}
fn text(e: &mut Engine, s: &str) -> String {
    run(e, &format!("txt__=char({s});"));
    match e.array("txt__") {
        Some(Array::Character(c)) => String::from_utf16_lossy(c.units()),
        other => panic!("{s}: {other:?}"),
    }
}
fn m(v: &Json) -> &str {
    v["m"].as_str().unwrap()
}
fn close(got: &[f64], want: &Json, tol: f64) {
    let vals = want.as_array().unwrap();
    assert_eq!(got.len(), vals.len());
    for (i, (a, b)) in got.iter().zip(vals).enumerate() {
        if b.is_null() {
            assert!(a.is_nan(), "{i}: expected NaN, got {a}");
        } else {
            let b = b.as_f64().unwrap();
            assert!(
                (a - b).abs() <= tol * b.abs().max(1.),
                "{i}: {a} != {b} (tol {tol})"
            );
        }
    }
}
fn load(e: &mut Engine, f: &Json) {
    run(
        e,
        &format!(
            "f={};u={};q={};",
            m(&f["fixed"]),
            m(&f["moving"]),
            m(&f["query"])
        ),
    );
}
const POLY: &str = "images.geotrans.PolynomialTransformation2D";
const PWL: &str = "images.geotrans.PiecewiseLinearTransformation2D";
const LWM: &str = "images.geotrans.LocalWeightedMeanTransformation2D";

#[test]
fn polynomial_numpy_lstsq_degrees_coefficients_and_all_fit_forms() {
    let f = fixture();
    for c in f["polynomials"].as_array().unwrap() {
        let d = c["degree"].as_u64().unwrap();
        let mut e = Engine::default();
        load(&mut e, &f);
        run(
            &mut e,
            &format!("u={}; C={};", m(&c["noisy"]), m(&c["fit_coeff"])),
        );
        for call in [
            format!("{POLY}(u,f,{d})"),
            format!("{POLY}(C(:,1),C(:,2))"),
            format!("fitgeotform2d(u,f,'polynomial',{d})"),
            format!("fitgeotrans(u,f,'polynomial',{d})"),
        ] {
            run(&mut e, &format!("t={call};"));
            assert_eq!(text(&mut e, "class(t)"), POLY);
            close(&get(&mut e, "[t.A(:);t.B(:)]"), &c["fit_coeff"]["v"], 2e-9);
            close(
                &get(&mut e, "transformPointsInverse(t,q)"),
                &c["inverse"]["v"],
                2e-9,
            );
            assert_eq!(get(&mut e, "[t.Degree t.Dimensionality]"), [d as f64, 2.]);
        }
        run(&mut e, &format!("t={POLY}({},f,{d});", m(&c["moving"])));
        close(&get(&mut e, "[t.A(:);t.B(:)]"), &c["coeff"]["v"], 2e-9);
        let n = (d + 1) * (d + 2) / 2;
        run(
            &mut e,
            &format!(
                "u={}; t={POLY}(u(1:{n},:),f(1:{n},:),{d});",
                m(&c["moving"])
            ),
        );
        close(&get(&mut e, "[t.A(:);t.B(:)]"), &c["coeff"]["v"], 2e-8);
    }
}
#[test]
fn polynomial_numpy_value_semantics_points_shapes_single_and_properties() {
    let f = fixture();
    let c = &f["polynomials"][0];
    let mut e = Engine::default();
    load(&mut e, &f);
    run(
        &mut e,
        &format!(
            "C={};t={POLY}(C(:,1)',C(:,2)');s=t; a=t.A; a(1)=a(1)+1; t.A=a;",
            m(&c["fit_coeff"])
        ),
    );
    close(&get(&mut e, "[s.A(:);s.B(:)]"), &c["fit_coeff"]["v"], 1e-12);
    let a = get(&mut e, "transformPointsInverse(t,q)");
    let b = get(&mut e, "transformPointsInverse(s,q)");
    let n = a.len() / 2;
    for i in 0..n {
        assert!((a[i] - b[i] - 1.).abs() < 1e-10);
        assert!((a[n + i] - b[n + i]).abs() < 1e-10);
    }
    run(
        &mut e,
        "[x,y]=transformPointsInverse(s,reshape(q(1:4,1),2,2),reshape(q(1:4,2),2,2)); xy=transformPointsInverse(s,q(1:4,:));",
    );
    assert_eq!(get(&mut e, "size(x)"), [2., 2.]);
    assert_eq!(get(&mut e, "[x(:);y(:)]"), get(&mut e, "xy(:)"));
    run(&mut e, "r=transformPointsInverse(s,single(q));");
    assert_eq!(text(&mut e, "class(r)"), "single");
    assert_eq!(
        get(&mut e, "double(ismethod(s,'transformPointsForward'))"),
        [0.]
    );
    assert_eq!(get(&mut e, "double(ismethod(s,'invert'))"), [0.]);
    assert!(e.execute("s.Degree=3;").is_err());
    assert!(e.execute("transformPointsForward(s,q);").is_err());
    assert!(e.execute("invert(s);").is_err());
}
#[test]
fn pwl_scipy_delaunay_skimage_affine_vertices_hull_and_fit_forms() {
    let f = fixture();
    let mut e = Engine::default();
    load(&mut e, &f);
    for call in [
        format!("{PWL}(u,f)"),
        "fitgeotform2d(u,f,'pwl')".into(),
        "fitgeotrans(u,f,'pwl')".into(),
    ] {
        run(&mut e, &format!("t={call};"));
        assert_eq!(text(&mut e, "class(t)"), PWL);
        close(
            &get(&mut e, "transformPointsInverse(t,q)"),
            &f["pwl"]["v"],
            2e-11,
        );
        close(
            &get(&mut e, "transformPointsInverse(t,f)"),
            &f["moving"]["v"],
            2e-11,
        );
        assert_eq!(get(&mut e, "t.Dimensionality"), [2.]);
    }
    // A uniform reflection preserves orientation consistently and is valid.
    run(&mut e, &format!("r={PWL}([-f(:,1) f(:,2)],f);"));
    assert_eq!(get(&mut e, "transformPointsInverse(r,[2 3])"), [-2., 3.]);
}
#[test]
fn lwm_numpy_goshtasby_neighborhoods_compact_support_and_fit_forms() {
    let f = fixture();
    let mut e = Engine::default();
    load(&mut e, &f);
    for c in f["locals"].as_array().unwrap() {
        let n = c["n"].as_u64().unwrap();
        for call in [
            format!("{LWM}(u,f,{n})"),
            format!("fitgeotform2d(u,f,'lwm',{n})"),
            format!("fitgeotrans(u,f,'lwm',{n})"),
        ] {
            run(&mut e, &format!("t={call};"));
            assert_eq!(text(&mut e, "class(t)"), LWM);
            close(
                &get(&mut e, "transformPointsInverse(t,q)"),
                &c["inverse"]["v"],
                2e-9,
            );
            assert_eq!(get(&mut e, "t.Dimensionality"), [2.]);
            assert_eq!(
                get(
                    &mut e,
                    "double(all(isnan(transformPointsInverse(t,[1000 1000]))))"
                ),
                [1.]
            );
        }
    }
    // NumPy global quadratic: six points recover exactly, all local models agree.
    run(
        &mut e,
        &format!(
            "C={};fg=f(1:6,:); ug=[ones(6,1) fg(:,1) fg(:,2) fg(:,1).*fg(:,2) fg(:,1).^2 fg(:,2).^2]*C; t={LWM}(ug,fg,6);",
            m(&f["polynomials"][0]["coeff"])
        ),
    );
    let got = get(&mut e, "transformPointsInverse(t,fg)");
    let expected = get(&mut e, "ug");
    for (a, b) in got.iter().zip(expected) {
        assert!((a - b).abs() < 1e-9);
    }
}
#[test]
fn cp2tform_octave_polynomial_and_numpy_pwl_lwm_custom_inverse_structs() {
    let f = fixture();
    let mut e = Engine::default();
    load(&mut e, &f);
    assert!(f["octave"]["forward_empty"].as_bool().unwrap());
    assert!(
        f["octave"]["piecewise_linear"]
            .as_str()
            .unwrap()
            .contains("expect")
    );
    assert!(f["octave"]["lwm"].as_str().unwrap().contains("expect"));
    for c in f["polynomials"].as_array().unwrap() {
        let d = c["degree"].as_u64().unwrap();
        run(
            &mut e,
            &format!("up={};t=cp2tform(up,f,'polynomial',{d});", m(&c["noisy"])),
        );
        close(&get(&mut e, "t.tdata"), &c["fit_coeff"]["v"], 2e-9);
        close(&get(&mut e, "tforminv(t,q)"), &c["inverse"]["v"], 2e-9);
        assert_eq!(get(&mut e, "[t.ndims_in t.ndims_out]"), [2., 2.]);
        assert!(e.execute("tformfwd(t,q);").is_err());
    }
    run(
        &mut e,
        "[t,usedm,usedf,badm,badf]=cp2tform(u,f,'piecewise linear');",
    );
    close(&get(&mut e, "tforminv(t,q)"), &f["pwl"]["v"], 2e-11);
    assert_eq!(get(&mut e, "[size(badm) size(badf)]"), [0., 2., 0., 2.]);
    close(&get(&mut e, "usedm"), &f["moving"]["v"], 0.);
    run(&mut e, "[t,usedm,usedf]=cp2tform(u,f,'lwm');");
    close(
        &get(&mut e, "tforminv(t,q)"),
        &f["locals"][2]["inverse"]["v"],
        2e-9,
    );
    // cpstruct variant uses the same reduction path as the existing linear fits.
    run(
        &mut e,
        "ids=(1:size(f,1))';s=struct('inputPoints',u,'basePoints',f,'inputBasePairs',[ids ids],'ids',ids,'inputIdPairs',[ids ids],'baseIdPairs',[ids ids],'isInputPredicted',zeros(size(ids)),'isBasePredicted',zeros(size(ids)));t=cp2tform(s,'lwm',8);",
    );
    close(
        &get(&mut e, "tforminv(t,q)"),
        &f["locals"][1]["inverse"]["v"],
        2e-9,
    );
    run(
        &mut e,
        &format!(
            "up={}; t=cp2tform(up,f,'polynomial');",
            m(&f["polynomials"][1]["noisy"])
        ),
    );
    close(
        &get(&mut e, "tforminv(t,q)"),
        &f["polynomials"][1]["inverse"]["v"],
        2e-9,
    );
}
#[test]
fn pwl_foldover_scipy_affine_middle_vertex_and_five_cp2tform_outputs() {
    // Independent affine identity expected after deleting the displaced middle
    // vertex; remaining corner map is x'=x,y'=y (NumPy affine reference).
    let mut e = Engine::default();
    let fixture = fixture();
    let f = &fixture["foldover"];
    run(
        &mut e,
        "f=[0 0;4 0;4 4;0 4;2 2];u=[0 0;4 0;4 4;0 4;7 2];[t,m,b,badm,badf]=cp2tform(u,f,'piecewise linear');",
    );
    assert_eq!(get(&mut e, "badm"), [7., 2.]);
    assert_eq!(get(&mut e, "badf"), [2., 2.]);
    assert_eq!(get(&mut e, "size(m)"), [4., 2.]);
    close(
        &get(&mut e, "tforminv(t,[1 3;2 2])"),
        &f["inverse"]["v"],
        1e-12,
    );
}
#[test]
fn imwarp_scipy_order1_inverse_grid_all_classes_and_legacy_imtransform() {
    let f = fixture();
    let mut e = Engine::default();
    load(&mut e, &f);
    run(
        &mut e,
        &format!("I=reshape(1:64,8,8); C={};", m(&f["warp_coeff"])),
    );
    for (kind, call, legacy) in [
        (
            "polynomial",
            format!("{POLY}(C(:,1),C(:,2))"),
            "cp2tform([ones(size(f,1),1) f(:,1) f(:,2) f(:,1).*f(:,2) f(:,1).^2 f(:,2).^2]*C,f,'polynomial',2)",
        ),
        (
            "pwl",
            format!("{PWL}(u,f)"),
            "cp2tform(u,f,'piecewise linear')",
        ),
        ("lwm", format!("{LWM}(u,f,12)"), "cp2tform(u,f,'lwm',12)"),
    ] {
        run(
            &mut e,
            &format!(
                "t={call};[B,R]=imwarp(I,t,'linear','OutputView',imref2d([8 8]),'FillValues',-17);"
            ),
        );
        close(&get(&mut e, "B"), &f["warps"][kind]["v"], 2e-8);
        run(
            &mut e,
            "Br=imwarp(I,imref2d([8 8]),t,'OutputView',R,'FillValues',-17);",
        );
        close(&get(&mut e, "Br"), &f["warps"][kind]["v"], 2e-8);
        run(
            &mut e,
            &format!(
                "tl={legacy}; L=imtransform(I,tl,'bilinear','XData',[1 8],'YData',[1 8],'Size',[8 8],'FillValues',-17);"
            ),
        );
        close(&get(&mut e, "L"), &f["warps"][kind]["v"], 2e-8);
    }
    // Undefined inverse locations use FillValues through the existing sampler.
    run(
        &mut e,
        &format!(
            "t={PWL}(u,f); B=imwarp(I,t,'OutputView',imref2d([2 2],[100 102],[100 102]),'FillValues',-17);"
        ),
    );
    assert_eq!(get(&mut e, "B"), [-17.; 4]);
}
#[test]
fn nonlinear_output_limits_and_automatic_view_identity() {
    // SciPy order-1 sampling of the identity inverse grid.
    let fixture = fixture();
    let mut e = Engine::default();
    for call in [
        format!("{POLY}([0 1 0 0 0 0],[0 0 1 0 0 0])"),
        format!("{PWL}([0 0;10 0;10 10;0 10],[0 0;10 0;10 10;0 10])"),
        format!("{LWM}([0 0;10 0;10 10;0 10;3 2;8 6],[0 0;10 0;10 10;0 10;3 2;8 6],6)"),
    ] {
        run(
            &mut e,
            &format!(
                "t={call};[x,y]=outputLimits(t,[.5 8.5],[.5 8.5]);I=reshape(1:64,8,8);B=imwarp(I,t);"
            ),
        );
        for (a, b) in get(&mut e, "[x y]").iter().zip([0.5, 8.5, 0.5, 8.5]) {
            assert!((a - b).abs() < 1e-7);
        }
        close(&get(&mut e, "B"), &fixture["identity_warp"]["v"], 1e-7);
    }
}
#[test]
fn nonlinear_documented_errors_and_bounds() {
    let f = fixture();
    let mut e = Engine::default();
    load(&mut e, &f);
    let calls = [
        format!("{POLY}()"),
        format!("{POLY}([1 2],[1 2])"),
        format!("{POLY}([1 2 3 4 5 NaN],[1 2 3 4 5 6])"),
        format!("{POLY}(u,f,1)"),
        format!("{POLY}(u,f,5)"),
        format!("{POLY}(u,f,2.5)"),
        format!("{POLY}(u(1:5,:),f(1:5,:),2)"),
        format!("{POLY}(u,[f(:,1) f(:,1)],2)"),
        format!("{PWL}(u(1:3,:),f(1:3,:))"),
        format!("{PWL}(u,[f(:,1) f(:,1)])"),
        format!("{PWL}(u,[f(1,:);f(1,:);f(3:end,:)])"),
        format!("{LWM}(u,f,5)"),
        format!("{LWM}(u,f,31)"),
        format!("{LWM}(u,f,6.5)"),
        format!("{LWM}(u,f,NaN)"),
        format!("{LWM}(u,f(1:3,:),6)"),
        "fitgeotform2d(u,f,'polynomial')".into(),
        "fitgeotrans(u,f,'lwm')".into(),
        "fitgeotrans(u,f,'pwl',2)".into(),
        "[a,b]=fitgeotform2d(u,f,'pwl')".into(),
        format!("{LWM}(zeros(1000,2),[(1:1000)' ((1:1000)').^2],1000)"),
    ];
    for s in calls {
        assert!(e.execute(&s).is_err(), "expected error: {s}");
    }
}
#[test]
fn nonlinear_help_examples_execute() {
    let md = include_str!("../assets/help/functions.md");
    for name in [POLY, PWL, LWM] {
        let header = format!("## {name}\n");
        let section = md
            .split_once(&header)
            .unwrap()
            .1
            .split("\n## ")
            .next()
            .unwrap();
        let mut count = 0;
        for line in section.lines() {
            if let Some(example) = line.strip_prefix("Example: ") {
                run(&mut Engine::default(), example);
                count += 1;
            }
        }
        assert!(count > 0, "{name}");
    }
}

#[test]
fn polynomial_numpy_lstsq_large_offsets_keep_stable_inverse_and_legacy_wrapper() {
    let f = fixture();
    let c = &f["polynomials"][2];
    let mut e = Engine::default();
    load(&mut e, &f);
    run(
        &mut e,
        &format!(
            "u={}; fl=f+[1e6 -2e6]; ql=q+[1e6 -2e6]; t={POLY}(u,fl,4); tl=cp2tform(u,fl,'polynomial',4);",
            m(&c["noisy"])
        ),
    );
    close(
        &get(&mut e, "transformPointsInverse(t,ql)"),
        &c["inverse"]["v"],
        2e-8,
    );
    close(&get(&mut e, "tforminv(tl,ql)"), &c["inverse"]["v"], 2e-8);
}
#[test]
fn nonlinear_initial_transformation_is_rejected_not_a_panic() {
    let f = fixture();
    let mut e = Engine::default();
    load(&mut e, &f);
    run(&mut e, "[opt,met]=imregconfig('monomodal');");
    let s = format!(
        "t0={LWM}(u,f,6); imregtform(magic(16),magic(16),'affine',opt,met,'InitialTransformation',t0);"
    );
    let err = e
        .execute(&s)
        .expect_err("nonlinear InitialTransformation must error")
        .to_string();
    assert!(err.contains("InitialTransformation must be a 2-D"), "{err}");
}
