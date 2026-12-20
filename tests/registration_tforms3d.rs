//! Reference: NumPy homogeneous 4x4 multiplication/solve and spatial-reference
//! formula replica, SciPy Rotation.from_euler("xyz", degrees=True).
//! Regenerate: tool/ref-python.sh tool/refs/image/registration3d.py
use matrust::{Array, Engine, Matrix};
use serde_json::Value;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn matrix(e: &Engine, name: &str) -> Matrix {
    match e.array(name) {
        Some(Array::Numeric(m)) => m.clone(),
        other => panic!("missing numeric {name}: {other:?}"),
    }
}
fn truth(e: &mut Engine, expr: &str) {
    run(e, &format!("check=double({expr});"));
    assert_eq!(matrix(e, "check").data(), &[1.], "{expr}");
}
fn fixtures(prefix: &str) {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/image/registration3d.json")).unwrap();
    assert!(fixture["source"].as_str().unwrap().contains("NumPy"));
    let mut count = 0;
    for case in fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let name = case["name"].as_str().unwrap();
        let code = format!(
            "{} actual=double({});",
            case["setup"].as_str().unwrap(),
            case["expr"].as_str().unwrap()
        );
        let mut e = Engine::default();
        e.execute(&code)
            .unwrap_or_else(|err| panic!("NumPy/SciPy fixture {name}: {code}: {err}"));
        let got = matrix(&e, "actual");
        let dims: Vec<_> = case["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(got.dims(), dims, "{name}");
        let expected = case["data"].as_array().unwrap();
        assert_eq!(got.len(), expected.len(), "{name}");
        for (i, (got, want)) in got.data().iter().zip(expected).enumerate() {
            if want.is_null() {
                assert!(got.is_nan(), "{name} at {i}: {got} should be NaN");
            } else {
                let want = want.as_f64().unwrap();
                assert!(
                    (got - want).abs() <= 2e-12 * want.abs().max(1.),
                    "{name} at {i}: {got} != {want}"
                );
            }
        }
        count += 1;
    }
    assert!(count > 0, "no cases for {prefix}");
}
#[test]
fn affinetform3d_numpy_homogeneous() {
    fixtures("affinetform3d_");
}
#[test]
fn rigidtform3d_numpy_homogeneous() {
    fixtures("rigidtform3d_");
}
#[test]
fn simtform3d_numpy_homogeneous() {
    fixtures("simtform3d_");
}
#[test]
fn transltform3d_numpy_homogeneous() {
    fixtures("transltform3d_");
}
#[test]
fn rotation_conventions_scipy_extrinsic_xyz() {
    fixtures("rotation_");
}
#[test]
fn imref3d_numpy_doc_formula_replica() {
    fixtures("imref3d_");
}
#[test]
fn value_properties_numpy() {
    fixtures("properties_");
}

#[test]
fn validation_numpy_rotation_and_doc_domains() {
    // Reference: NumPy orthogonality/determinant definition and documented
    // finite real domains, positive scale, 4x4/3x4 matrices, 3-element sizes.
    let mut e = Engine::default();
    for (code, message) in [
        (
            "rigidtform3d([1 .1 0;0 1 0;0 0 1],[0 0 0])",
            "rotation matrix",
        ),
        ("rigidtform3d(diag([1 1 -1]),[0 0 0])", "rotation matrix"),
        ("rigidtform3d(2*eye(3),[0 0 0])", "rotation matrix"),
        ("rigidtform3d(diag([2 1 1 1]))", "rotation matrix"),
        ("simtform3d(diag([1 2 1 1]))", "rotation matrix"),
        ("simtform3d(diag([1 1 -1 1]))", "rotation matrix"),
        ("simtform3d(0,eye(3),[0 0 0])", "positive"),
        ("simtform3d(-1,eye(3),[0 0 0])", "positive"),
        ("simtform3d(Inf,eye(3),[0 0 0])", "finite"),
        ("rigidtform3d([NaN 0 0],[0 0 0])", "finite"),
        ("transltform3d([1 2 NaN])", "finite"),
        ("transltform3d(diag([1 2 1 1]))", "identity"),
        ("affinetform3d(zeros(4))", "last row"),
        ("affinetform3d(diag([1 1 0 1]))", "nonsingular"),
        ("affinetform3d(eye(3))", "4-by-4"),
        ("rigidtform3d([0 0],[1 2 3])", "3-element"),
        ("transltform3d(1,2)", "constructor"),
        ("affinetform3d(affinetform2d)", "3-D"),
        ("affinetform2d(affinetform3d)", "cannot make"),
        ("imref3d([2 3])", "3-element"),
        ("imref3d([2 3 0])", "positive integers"),
        ("imref3d([2 3 1.5])", "positive integers"),
        ("imref3d([2 3 Inf])", "positive integers"),
        ("imref3d([2 3 1e20])", "positive integers"),
        ("imref3d([2 3 4],0,1,1)", "positive"),
        ("imref3d([2 3 4],1,Inf,1)", "finite"),
        ("imref3d([2 3 4],[1 1],[0 1],[0 1])", "increasing"),
        ("imref3d([2 3 4],[0 1],[2 1],[0 1])", "increasing"),
        ("imref3d([2 3 4],[0 1],[0 1],[0 Inf])", "finite"),
        ("imref3d([2 3 4],realmax,1,1)", "finite"),
    ] {
        let err = e
            .execute(code)
            .err()
            .unwrap_or_else(|| panic!("accepted invalid {code}"));
        assert!(err.contains(message), "{code}: {err} missing {message}");
    }
    run(&mut e, "t=rigidtform3d; R=imref3d([2 3 4]); s=simtform3d;");
    for (code, message) in [
        ("t.R=2*eye(3)", "rotation matrix"),
        ("t.Dimensionality=2", "read-only"),
        ("t.A=eye(3)", "4-by-4"),
        ("t.Translation=[1 2]", "3-element"),
        ("s.Scale=-2", "positive"),
        ("R.ZWorldLimits=[2 1]", "increasing"),
        ("R.ImageSize=[1 2 -3]", "positive integers"),
        ("R.PixelExtentInWorldZ=4", "read-only"),
        ("transformPointsForward(t,[1 2])", "n-by-3"),
        ("transformPointsForward(t,[1 2],[3 4],5)", "same size"),
        (
            "transformPointsInverse(t,int32([1 2 3]))",
            "single or double",
        ),
        ("worldToIntrinsic(R,1,2)", "three coordinate"),
        ("contains(R,[1 2],3,4)", "same size"),
        (
            "[a,b,c,d]=transformPointsForward(t,1,2,3)",
            "Too many output",
        ),
        ("[a,b]=transformPointsForward(t,[1 2 3])", "Too many output"),
        (
            "[a,b,c,d]=outputLimits(t,[0 1],[0 1],[0 1])",
            "Too many output",
        ),
        ("[a,b]=contains(R,1,2,3)", "does not support 2 outputs"),
    ] {
        let err = e
            .execute(code)
            .err()
            .unwrap_or_else(|| panic!("accepted invalid {code}"));
        assert!(err.contains(message), "{code}: {err} missing {message}");
    }
    // Failed assignments leave their value intact.
    truth(
        &mut e,
        "isequal(t.A,eye(4)) && s.Scale==1 && isequal(R.ImageSize,[2 3 4])",
    );
}

#[test]
fn shape_single_empty_and_object_queries_doc_contract() {
    // Reference: documented shape/type preservation; NumPy identity+translation.
    let mut e = Engine::default();
    run(
        &mut e,
        "t=transltform3d(1,2,3); [x,y,z]=transformPointsForward(t,single([1 2]),[3 4],[5 6]);",
    );
    truth(
        &mut e,
        "isa(x,'single') && isa(y,'single') && isa(z,'single') && isequal(double(x),[2 3]) && isequal(double(z),[8 9])",
    );
    run(
        &mut e,
        "p=reshape(1:8,[2 2 2]); [x,y,z]=transformPointsForward(t,p,p,p); R=imref3d([3 4 2]); [a,b,c]=intrinsicToWorld(R,p,p,p); tf=contains(R,p,p,p);",
    );
    truth(
        &mut e,
        "isequal(size(x),[2 2 2]) && isequal(x,p+1) && isequal(z,p+3) && isequal(a,p) && isequal(c,p) && isequal(size(tf),[2 2 2])",
    );
    run(
        &mut e,
        "p=transformPointsForward(t,zeros(0,3)); [x,y,z]=worldToIntrinsic(R,zeros(0,2),zeros(0,2),zeros(0,2));",
    );
    truth(&mut e, "isequal(size(p),[0 3]) && isequal(size(z),[0 2])");
    run(
        &mut e,
        "[x,y,z]=worldToSubscript(R,single(1),single(1),single(1));",
    );
    truth(
        &mut e,
        "isa(x,'double') && isa(y,'double') && isa(z,'double')",
    );
    for cls in [
        "affinetform3d",
        "rigidtform3d",
        "simtform3d",
        "transltform3d",
        "imref3d",
    ] {
        run(&mut e, &format!("obj={cls};"));
        truth(
            &mut e,
            &format!(
                "strcmp(class(obj),'{cls}') && isa(obj,'{cls}') && ~isa(obj,'affinetform2d') && isobject(obj)"
            ),
        );
        let text = e.execute("disp(obj)").unwrap().output.join("\n");
        assert!(text.contains(&format!("{cls} with properties:")), "{text}");
        if cls != "imref3d" {
            assert!(
                text.contains("Dimensionality: 3") && text.contains("[4x4 double]"),
                "{text}"
            );
            truth(
                &mut e,
                "isequal(methods(obj),{'invert';'outputLimits';'transformPointsForward';'transformPointsInverse'}) && ~isprop(obj,'RotationAngles') && ~ismethod(obj,'isRigid')",
            );
        } else {
            truth(
                &mut e,
                "isprop(obj,'ZWorldLimits') && isprop(obj,'ZIntrinsicLimits') && ismethod(obj,'contains')",
            );
        }
    }
    // Dot-method routing also uses the 3-D adapters.
    run(
        &mut e,
        "t=transltform3d(1,2,3); q=t.transformPointsForward([1 2 3]); u=t.invert(); R=imref3d([3 4 2]); tf=R.contains(1,2,1);",
    );
    truth(
        &mut e,
        "isequal(q,[2 4 6]) && isequal(u.Translation,[-1 -2 -3]) && tf",
    );
}
