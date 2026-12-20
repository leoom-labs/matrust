//! Numerical references: NumPy 2.5.4, tool/refs/image/image_deblur.py.
//! Optional Octave image padarray comparison is part of the reference generator.
use matrust::Engine;
use serde_json::Value as Json;
fn run(code: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
    e
}
fn close(actual: &[f64], expected: &[f64], tol: f64) {
    assert_eq!(actual.len(), expected.len());
    for (i, (&x, &y)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tol,
            "element {i}: {x:.17} != {y:.17}, tolerance {tol}"
        );
    }
}
fn floats(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn fixtures(group: &str, tol: f64) {
    let data: Json =
        serde_json::from_str(include_str!("fixtures/image/image_deblur.json")).unwrap();
    for (i, case) in data[group].as_array().unwrap().iter().enumerate() {
        let mut e = Engine::default();
        let expr = case["expr"].as_str().unwrap();
        e.execute(&format!(
            "x={expr}; rr=double(real(x)); ii=double(imag(x)); dd=size(x);"
        ))
        .unwrap_or_else(|err| panic!("{group} fixture {i}: {err}"));
        close(e.variables["rr"].data(), &floats(&case["real"]), tol);
        close(e.variables["ii"].data(), &floats(&case["imag"]), tol);
        close(e.variables["dd"].data(), &floats(&case["dims"]), 0.);
    }
}
#[test]
fn padarray_numpy_all_methods_directions_2d_3d() {
    fixtures("pad", 0.);
}
#[test]
fn psf_otf_numpy_fftn_outsize_and_roundtrip() {
    fixtures("fft", 3e-13);
}
#[test]
fn edgetaper_numpy_documented_autocorrelation_blend() {
    fixtures("taper", 2e-10);
}
#[test]
fn deconvwnr_numpy_wiener_scalar_array_and_correlations() {
    fixtures("wnr", 2e-10);
}
#[test]
fn deconvwnr_numpy_recovery_error() {
    // Reference: independent NumPy convolution and Wiener fixture, not imfilter.
    let data: Json =
        serde_json::from_str(include_str!("fixtures/image/image_deblur.json")).unwrap();
    let mut e = run(&format!(
        "x={}; r=double(x);",
        data["wnr"][0]["expr"].as_str().unwrap()
    ));
    let original = floats(&data["original"]);
    let blur = floats(&data["blurred"]);
    let mse = |a: &[f64]| {
        a.iter()
            .zip(&original)
            .map(|(x, y)| (x - y).powi(2))
            .sum::<f64>()
            / 256.
    };
    assert!(mse(e.variables["r"].data()) < 1e-26);
    assert!(mse(&blur) > 1e-5);
    e.execute("q=double(isreal(x));").unwrap();
    assert_eq!(e.variables["q"].data(), &[1.]);
}
#[test]
fn padarray_numpy_classes_padval_cast_and_char_units() {
    // Reference: NumPy edge/constant padding; class conversion is half-away and
    // saturating per public class rules. Exact 64-bit constants stay in integers.
    for cls in [
        "int8", "uint8", "int16", "uint16", "int32", "uint32", "int64", "uint64", "single",
        "double", "logical",
    ] {
        let e = run(&format!(
            "a={cls}([1 2;3 4]); x=padarray(a,[1 2],'symmetric','post'); ok=double(isa(x(:),'{cls}')); eq=double(isequal(x,{cls}([1 2 2 1;3 4 4 3;3 4 4 3])));"
        ));
        assert_eq!(e.variables["ok"].data(), &[1.], "{cls}");
        assert_eq!(e.variables["eq"].data(), &[1.], "{cls}");
    }
    for code in [
        "x=padarray(uint8(5),[1 0],300,'pre'); ok=double(isequal(x,uint8([255;5])));",
        "x=padarray(int8(5),[1 0],-2.5,'pre'); ok=double(isequal(x,int8([-3;5])));",
        "x=padarray(false,[1 0],3,'pre'); ok=double(isequal(x,logical([1;0])));",
        "x=padarray('ab',[1 2],'x','both'); ok=double(isequal(x,['xxxxxx';'xxabxx';'xxxxxx']));",
        "x=padarray('ab',[0 1]); ok=double(isequal(double(x),[0 97 98 0]));",
        "a=uint64(9007199254740992)+uint64(1); x=padarray(a,[1 1],'replicate'); ok=double(isequal(x,repmat(a,3,3)));",
        "a=int64(-9007199254740992)-int64(1); x=padarray(a,[1 1],a); ok=double(isequal(x,repmat(a,3,3)));",
        "a=[1+2i 3-4i]; x=padarray(a,[0 1],'circular','pre'); ok=double(isequal(x,[3-4i 1+2i 3-4i]));",
        "x=padarray(1,[1 0],2+3i,'pre'); ok=double(isequal(x,[2+3i;1]));",
        "a=reshape(1:4,2,2); x=padarray(a,[0 0 1 2],'replicate','post'); ok=double(isequal(size(x),[2 2 2 3]));",
        "x=padarray(zeros(0,2),[1 0],7); ok=double(isequal(x,7*ones(2,2)));",
    ] {
        let e = run(code);
        assert_eq!(e.variables["ok"].data(), &[1.], "{code}");
    }
}
#[test]
fn restoration_numpy_classes_and_tiny_imaginary_cleanup() {
    // Reference: NumPy class-independent identity response and FFT symmetry.
    for cls in ["double", "single", "uint8", "uint16", "int16"] {
        let e = run(&format!(
            "a={cls}(reshape(1:64,8,8)); b=edgetaper(a,1); c=deconvwnr(a,1); ok=double(max(abs(double(a(:))-double(b(:))))<1e-10 & max(abs(double(a(:))-double(c(:))))<1e-10 & isa(b(:),'{cls}') & isa(c(:),'{cls}'));"
        ));
        assert_eq!(e.variables["ok"].data(), &[1.], "{cls}");
    }
    for code in [
        "x=psf2otf([0 1 0;1 4 1;0 1 0],[8 8]); ok=double(isreal(x));",
        "x=otf2psf(psf2otf([1 2;3 4],[7 8]),[2 2]); ok=double(isreal(x));",
        "x=psf2otf(single([0 1 0])); ok=double(isa(x,'double')&isreal(x));",
        "x=psf2otf([0 1 0]*(1+1e-16i)); ok=double(isreal(x));",
        "x=psf2otf([0 1 0]*(1+1e-6i)); ok=double(~isreal(x));",
        "x=psf2otf([0 1 0]*1e-100*(1+1e-6i)); ok=double(~isreal(x));",
        "x=psf2otf(zeros(3),[6 7]); ok=double(isreal(x)&isequal(x,zeros(6,7)));",
        "x=psf2otf([0 1 0],[3 4 2]); y=otf2psf(x,[1 3]); ok=double(max(abs(y-[0 1 0]))<1e-13);",
    ] {
        let e = run(code);
        assert_eq!(e.variables["ok"].data(), &[1.], "{code}");
    }
}
#[test]
fn errors_follow_public_documentation() {
    // Reference: public MathWorks argument constraints for these five functions.
    for (code, message) in [
        ("padarray(1)", "not enough input"),
        ("padarray(1,[-1 0])", "nonnegative"),
        ("padarray(1,[.5 0])", "nonnegative"),
        ("padarray(1,ones(2))", "vector"),
        ("padarray(1,[1 1],'reflect')", "invalid padding"),
        ("padarray(1,[1 1],0,'back')", "direction"),
        ("padarray(1,[1 1],[1 2])", "scalar"),
        ("padarray(1,[10000 10000])", "limit"),
        ("padarray(zeros(0,2),[1 1],'replicate')", "empty"),
        ("psf2otf(ones(3),[2 2])", "incompatible"),
        ("otf2psf(ones(3),[4 4])", "incompatible"),
        ("psf2otf(ones(3),[3 0])", "positive"),
        ("psf2otf([NaN 1])", "finite"),
        ("psf2otf(true)", "numeric"),
        ("edgetaper(ones(4),ones(3))", "half"),
        ("edgetaper(ones(8),zeros(3))", "positive"),
        ("edgetaper(int32(ones(8)),1)", "class"),
        ("deconvwnr(ones(8),1,-1)", "nonnegative"),
        ("deconvwnr(ones(8),1,ones(3))", "same size"),
        ("deconvwnr(ones(8),1,single(.01))", "double"),
        ("deconvwnr(ones(8),single(1))", "double"),
        ("deconvwnr(ones(8),[-1 2])", "nonnegative"),
        ("deconvwnr(ones(8),ones(9))", "incompatible"),
        ("deconvwnr(ones(8),1,1,-1)", "nonnegative"),
        ("deconvwnr(ones(8),1,ones(9),1)", "size"),
        ("[x,y]=deconvwnr(ones(8),1)", "too many output"),
    ] {
        let err = Engine::default().execute(code).unwrap_err();
        assert!(err.contains(message), "{code}: {err}; expected {message}");
    }
}
#[test]
fn bounded_workspace_and_cancellation() {
    // Reference: engine resource contract, independent of numerical formulas.
    let mut e = Engine::default();
    let mut limits = e.limits_active();
    limits.memory_bytes = 4096;
    e.limits_set(limits);
    assert!(
        e.execute("x=padarray(1,[100 100]);")
            .unwrap_err()
            .contains("memory")
    );
    assert!(
        e.execute("x=psf2otf(1,[100 100]);")
            .unwrap_err()
            .contains("memory")
    );
    let mut e = Engine::default();
    e.cancellation()
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        e.execute("x=deconvwnr(ones(8),1);")
            .unwrap_err()
            .to_ascii_lowercase()
            .contains("cancel")
    );
}

// ------------------------------------------------- deconvreg/lucy/blind (B14)
// Reference: tool/refs/image/image_deconv.py (NumPy 2.5.4; equations stated there,
// scikit-image 0.26 richardson_lucy cross-check for the first LR steps).
fn deconv_fixtures(group: &str, tol: f64) {
    let data: Json =
        serde_json::from_str(include_str!("fixtures/image/image_deconv.json")).unwrap();
    for (i, case) in data[group].as_array().unwrap().iter().enumerate() {
        let mut e = Engine::default();
        let expr = case["expr"].as_str().unwrap();
        let code = if expr.contains("x=") {
            expr.to_owned()
        } else {
            format!("x={expr};")
        };
        e.execute(&format!("{code}; rr=double(x); dd=size(x);"))
            .unwrap_or_else(|err| panic!("{group} fixture {i}: {err}"));
        let (actual, expected) = (e.variables["rr"].data(), floats(&case["real"]));
        let worst = actual
            .iter()
            .zip(&expected)
            .map(|(x, y)| (x - y).abs())
            .fold(0., f64::max);
        assert!(
            actual.len() == expected.len() && worst <= tol,
            "{group} fixture {i}: max error {worst}, tolerance {tol}"
        );
        close(e.variables["dd"].data(), &floats(&case["dims"]), 0.);
    }
}
#[test]
fn deconvreg_numpy_cls_fixed_and_lrange_search() {
    // NumPy frequency-domain CLS formula; LAGRA from scipy.optimize.brentq on the
    // residual-power equation, clamped at the LRANGE ends.
    deconv_fixtures("reg", 1e-9);
    let data: Json =
        serde_json::from_str(include_str!("fixtures/image/image_deconv.json")).unwrap();
    for case in data["lagra"].as_array().unwrap() {
        let e = run(case["expr"].as_str().unwrap());
        let l = e.variables["ll"].data()[0];
        let want = case["lagra"].as_f64().unwrap();
        assert!((l - want).abs() <= 1e-8 * want, "{l} != {want}");
        assert!(l >= case["lo"].as_f64().unwrap() && l <= case["hi"].as_f64().unwrap());
    }
    let e = run(
        "[j,l]=deconvreg(magic(4),[0 .2 0;.2 .2 .2;0 .2 0],1e-3); ok=double(l>=1e-9 & l<=1e9 & isequal(size(j),[4 4]));",
    );
    assert_eq!(e.variables["ok"].data(), &[1.]);
}
#[test]
fn deconvlucy_numpy_biggs_andrews_and_skimage_first_steps() {
    // NUMIT 1, 2 (plain LR) and 10 (accelerated), weights, readout, damping,
    // SUBSMPL, N-D and uint8 against the NumPy equations; skimage
    // richardson_lucy (periodic tiling, 0.5 start via the cell form) for NUMIT 1-2.
    deconv_fixtures("lucy", 1e-9);
}
#[test]
fn deconvblind_numpy_joint_lr_fun_and_properties() {
    // Regression values of the NumPy statement of the joint LR / Biggs-Andrews
    // update (no external blind-deconvolution oracle exists for these choices).
    deconv_fixtures("blind", 1e-9);
}
#[test]
fn deconvblind_convergence_nonnegative_normalized_and_resume() {
    // Properties of maximum-likelihood blind deconvolution on a noise-free
    // 32x32 circular blur (reference blur built in-engine with psf2otf/fft2).
    let setup = "[r,c]=ndgrid(0:31,0:31); o=.2+.3*(r>=8&r<22&c>=6&c<25)+.1*cos(2*pi*r/32).*sin(4*pi*c/32); \
        p=[1 2 1;2 4 2;1 2 1]/16; b=real(ifft2(fft2(o).*psf2otf(p,[32 32]))); \
        res=@(x,q) sqrt(mean(mean((real(ifft2(fft2(x).*psf2otf(q,[32 32])))-b).^2)));";
    let mut e = run(setup);
    e.execute("init=[1 1 1;1 4 1;1 1 1]; r=zeros(1,3); k=[1 5 20]; for i=1:3, [x,q]=deconvblind(b,init,k(i)); r(i)=res(x,q); end; \
        r0=res(b,init/sum(init(:))); err=mean(abs(x(:)-o(:))); err0=mean(abs(b(:)-o(:))); \
        okq=double(all(q(:)>=0) & abs(sum(q(:))-1)<1e-12 & isequal(size(q),[3 3]));")
        .unwrap();
    let r = e.variables["r"].data().to_vec();
    let r0 = e.variables["r0"].data()[0];
    assert!(
        r[0] < r0 && r[1] < r[0] && r[2] < r[1],
        "residuals {r0} {r:?}"
    );
    assert!(e.variables["err"].data()[0] < e.variables["err0"].data()[0]);
    assert_eq!(e.variables["okq"].data(), &[1.]);
    // Cell resume: 3 + 4 iterations equal one 7-iteration run (J and PSF).
    e.execute("[x7,q7]=deconvblind(b,ones(3),7); [jc,pc]=deconvblind({b},{ones(3)},3); [jc,pc]=deconvblind(jc,pc,4); \
        d1=max(abs(jc{2}(:)-x7(:))); d2=max(abs(pc{2}(:)-q7(:))); \
        okc=double(iscell(jc) & isequal(size(jc),[1 4]) & isequal(jc{1},b) & isequal(size(jc{4}),[1024 2]) & isequal(pc{1},ones(3)));")
        .unwrap();
    assert_eq!(e.variables["d1"].data(), &[0.]);
    assert_eq!(e.variables["d2"].data(), &[0.]);
    assert_eq!(e.variables["okc"].data(), &[1.]);
    // FUN with extra parameters runs every iteration and its PSF is used.
    e.execute(
        "[x,q]=deconvblind(b,ones(3),2,@(q,s) q*s,1); okf=double(abs(sum(q(:))-1)<1e-12); \
        [x,q]=deconvblind(b,ones(3),2,[],[],[],@(q) ones(3)/9); okg=double(isequal(q,ones(3)/9));",
    )
    .unwrap();
    assert_eq!(e.variables["okf"].data(), &[1.]);
    assert_eq!(e.variables["okg"].data(), &[1.]);
}
#[test]
fn deconvlucy_cell_resume_classes_and_identity() {
    // Reference: resume semantics per documentation (J{1}=I, J{2}=last, J{3}=
    // previous, J{4}=internal); a delta PSF is a fixed point of LR.
    let mut e = run(
        "b=0.2+rand(12)*0;b(3:8,4:9)=.7; p=[0 .1 0;.1 .6 .1;0 .1 0]; \
        x=deconvlucy(b,p,9); j=deconvlucy({b},p,4); j=deconvlucy(j,p,5); d=max(abs(j{2}(:)-x(:)));",
    );
    assert_eq!(e.variables["d"].data(), &[0.]);
    for cls in ["double", "single", "uint8", "uint16", "int16"] {
        e.execute(&format!(
            "a={cls}(reshape(1:64,8,8)); l=deconvlucy(a,1,4); g=deconvreg(a,1,0,.5); [bj,bp]=deconvblind(a,1,3); \
             ok=double(isa(l,'{cls}') & isa(g,'{cls}') & isa(bj,'{cls}') & isa(bp,'double') & max(abs(double(l(:))-double(a(:))))<1e-4*max(double(a(:))) & isequal(size(g),[8 8]));"
        ))
        .unwrap();
        assert_eq!(e.variables["ok"].data(), &[1.], "{cls}");
    }
    e.execute("j=deconvlucy(ones(4,6),1,2,0,1,0,3); okd=double(isequal(size(j),[12 18]));")
        .unwrap();
    assert_eq!(e.variables["okd"].data(), &[1.]);
}
#[test]
fn deconv_errors_follow_public_documentation() {
    // Reference: public MathWorks argument constraints for the three functions.
    for (code, message) in [
        ("deconvreg(ones(8))", "not enough input"),
        ("deconvreg(ones(8),1,-1)", "nonnegative"),
        ("deconvreg(ones(8),1,0,[2 1])", "LRANGE"),
        ("deconvreg(ones(8),1,0,[1 2 3])", "LRANGE"),
        ("deconvreg(ones(8),[1 1 1],0,1,ones(3))", "REGOP"),
        ("deconvreg(ones(8),1,0,1,ones(9))", "incompatible"),
        ("deconvreg(ones(8),single(1))", "double"),
        ("deconvreg(int32(ones(8)),1)", "class"),
        ("[a,b,c]=deconvreg(ones(8),1)", "too many output"),
        ("deconvlucy(ones(8),1,0)", "NUMIT"),
        ("deconvlucy(ones(8),1,2.5)", "NUMIT"),
        ("deconvlucy(ones(8),1,2,-1)", "DAMPAR"),
        ("deconvlucy(ones(8),1,2,0,-ones(8))", "WEIGHT"),
        ("deconvlucy(ones(8),1,2,0,ones(3))", "WEIGHT"),
        ("deconvlucy(ones(8),1,2,0,1,ones(3))", "READOUT"),
        ("deconvlucy(ones(8),1,2,0,1,0,0)", "SUBSMPL"),
        ("deconvlucy(ones(8),-ones(3))", "nonnegative"),
        ("deconvlucy({ones(8),1},1)", "cell"),
        (
            "deconvlucy({ones(8),ones(8),ones(8),ones(3)},1)",
            "internal",
        ),
        ("deconvlucy({ones(8),ones(7),ones(8),[]},1)", "resumed"),
        ("deconvlucy(ones(8),1,1,0,1,0,1,1)", "too many input"),
        ("[a,b]=deconvlucy(ones(8),1)", "too many output"),
        ("deconvblind(ones(8),ones(9))", "incompatible"),
        ("deconvblind(ones(8),zeros(3))", "positive"),
        ("deconvblind(ones(8),ones(3),2,0,1,0,1)", "too many input"),
        ("deconvblind(ones(8),{ones(3),1})", "INITPSF"),
        ("deconvblind(ones(8),ones(3),2,@(q) ones(2))", "FUN"),
        ("[a,b,c]=deconvblind(ones(8),ones(3))", "too many output"),
    ] {
        let err = Engine::default().execute(code).unwrap_err();
        assert!(err.contains(message), "{code}: {err}; expected {message}");
    }
    let mut e = Engine::default();
    e.cancellation()
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        e.execute("x=deconvlucy(ones(8),1);")
            .unwrap_err()
            .to_ascii_lowercase()
            .contains("cancel")
    );
}

#[test]
fn deconvreg_default_regularizer_is_bounded() {
    let err = Engine::default()
        .execute("deconvreg(ones(2*ones(1,18)),1,0,1)")
        .expect_err("large regularizer must be rejected");
    assert!(err.contains("limit") || err.contains("budget"), "{err}");
}
#[test]
fn deconvreg_wrapped_laplacian_preserves_constants() {
    // Independent NumPy circular Laplacian in tool/refs/image/image_deconv.py.
    let e = run("a=deconvreg(ones(1,2),1,0,1); b=deconvreg(ones(2,2),1,0,1);");
    close(e.variables["a"].data(), &[1., 1.], 1e-12);
    close(e.variables["b"].data(), &[1., 1., 1., 1.], 1e-12);
}
