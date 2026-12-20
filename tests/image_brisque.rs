//! References: tool/ref-python.sh tool/refs/image/image_brisque.py.
//! NumPy/SciPy implementation of Mittal et al. (2012), OpenCV LIVE model
//! data, and scikit-learn/libsvm epsilon-SVR. Never MATLAB outputs.
use matrust::{Engine, Matrix};
use serde_json::Value as Json;
use std::time::Instant;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_brisque/reference.json")).unwrap()
}
fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn vals(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("br__ = double({expr});"));
    e.variables["br__"].data().to_vec()
}
fn close(a: &[f64], b: &[f64], tol: f64) {
    assert_eq!(a.len(), b.len());
    for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
        assert!((x - y).abs() <= tol, "{i}: {x:.16} != {y:.16} (tol {tol})");
    }
}
fn numbers(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn input(e: &mut Engine, h: usize, w: usize, factor: usize) {
    let data = (0..h * w)
        .map(|k| {
            let (r, c) = (k % h, k / h);
            (125.
                + 45. * (c as f64 * (0.1 + factor as f64 * 0.07)).sin()
                + 35. * (r as f64 * 0.13).cos()
                + ((k * 37 % 31) as f64 - 15.) * (factor as f64 * 0.12))
                / 255.
        })
        .collect();
    e.variables
        .insert("I".into(), Matrix::from_column_vec(h, w, data).unwrap());
}

#[test]
fn numpy_paper_features_at_two_scales_three_images() {
    let data = fixture();
    let mut e = Engine::default();
    for case in data["cases"].as_array().unwrap() {
        input(
            &mut e,
            case["h"].as_u64().unwrap() as usize,
            case["w"].as_u64().unwrap() as usize,
            case["factor"].as_u64().unwrap() as usize,
        );
        // Probe Gaussian kernels to recover all 36 features through the public
        // four-argument constructor, independently of range scaling/default data.
        run(
            &mut e,
            "Z=zeros(1,36); M=brisqueModel(1,0,Z,10); base=brisque(I,M);",
        );
        let base = vals(&mut e, "base")[0];
        let mut actual = Vec::new();
        for p in 1..=36 {
            run(
                &mut e,
                &format!("Z=zeros(1,36); Z({p})=1; M=brisqueModel(1,0,Z,10); score=brisque(I,M);"),
            );
            let score = vals(&mut e, "score")[0];
            actual.push((100. * (score / base).ln() + 1.) / 2.);
        }
        close(&actual, &numbers(&case["features"]), 3e-8);
    }
}

#[test]
fn live_model_scores_against_numpy_and_optional_opencv_quality() {
    let data = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        "M=brisqueModel; C=brisqueModel(M.Alpha,M.Bias,M.SupportVectors,M.Scale,M.FeatureRanges);",
    );
    close(&vals(&mut e, "size(M.SupportVectors)"), &[774., 36.], 0.);
    close(&vals(&mut e, "M.Bias"), &[149.63506109127357], 1e-12);
    close(&vals(&mut e, "M.Scale"), &[20f64.sqrt()], 1e-12);
    for case in data["cases"].as_array().unwrap() {
        input(
            &mut e,
            case["h"].as_u64().unwrap() as usize,
            case["w"].as_u64().unwrap() as usize,
            case["factor"].as_u64().unwrap() as usize,
        );
        close(
            &vals(&mut e, "brisque(I)"),
            &[case["score"].as_f64().unwrap()],
            2e-6,
        );
        close(&vals(&mut e, "brisque(I,C)-brisque(I,M)"), &[0.], 1e-12);
        if let Some(cv) = case["opencv_quality_score"].as_f64() {
            close(&vals(&mut e, "brisque(I)"), &[cv], 0.15);
        }
    }
}

#[test]
fn model_constructor_properties_copy_and_nested_assignment() {
    let mut e = Engine::default();
    run(
        &mut e,
        "M=brisqueModel([1;-2],7,zeros(2,36),2); N=M; N.Bias=9; N.Alpha(1)=3; S={M}; T=S; T{1}.Scale=4;",
    );
    close(
        &vals(
            &mut e,
            "[M.Bias N.Bias M.Alpha(1) N.Alpha(1) M.Scale T{1}.Scale S{1}.Scale]",
        ),
        &[7., 9., 1., 3., 2., 4., 2.],
        0.,
    );
    close(
        &vals(
            &mut e,
            "[isa(M,'brisqueModel') isobject(M) isstruct(M) isprop(M,'Kernel') isprop(M,'FeatureRanges')]",
        ),
        &[1., 1., 0., 1., 1.],
        0.,
    );
    close(&vals(&mut e, "strcmp(M.Kernel,'gaussian')"), &[1.], 0.);
    close(
        &vals(
            &mut e,
            "[numel(properties(M)) numel(methods(M)) ismethod(M,'uifigure')]",
        ),
        &[6., 0., 0.],
        0.,
    );
    close(
        &vals(&mut e, "isequal(M,brisqueModel([1;-2],7,zeros(2,36),2))"),
        &[1.],
        0.,
    );
    run(
        &mut e,
        "M=brisqueModel(0,47,zeros(1,36),.25); score=brisque(ones(4)/2,M);",
    );
    close(&vals(&mut e, "score"), &[47.], 0.);
    run(&mut e, "M=brisqueModel(0,-10,zeros(1,36),1);");
    close(&vals(&mut e, "brisque(zeros(4),M)"), &[0.], 0.);
}

#[test]
fn supported_image_classes_rgb_conversion_and_degenerate_images() {
    let mut e = Engine::default();
    run(&mut e, "I=reshape(mod((0:839)*37,256),14,20,3)/255;");
    for expr in ["I", "single(I)", "uint8(I*255)", "uint16(I*65535)"] {
        run(&mut e, &format!("A={expr}; S=brisque(A); G=rgb2gray(A);"));
        close(&vals(&mut e, "S-brisque(G)"), &[0.], 1e-12);
    }
    run(
        &mut e,
        "A=int16(reshape(-32000:400:31600,10,16)); B=(double(A)+32768)/65535;",
    );
    close(&vals(&mut e, "brisque(A)-brisque(B)"), &[0.], 1e-8);
    // Near-constant midgray stresses E[x^2]-mean^2: two equivalent
    // class-normalization orders differ by roundoff in the resulting score
    // (Windows libm: 8.4e-5, 2026-12-06).
    run(
        &mut e,
        "A=int16(reshape(-80:79,10,16)); B=(double(A)+32768)/65535;",
    );
    close(&vals(&mut e, "brisque(A)-brisque(B)"), &[0.], 5e-4);
    for expr in [
        "zeros(2)",
        "ones(8)",
        "single(ones(8)/2)",
        "uint8(ones(5)*99)",
    ] {
        let score = vals(&mut e, &format!("brisque({expr})"))[0];
        assert!(score.is_finite() && score >= 0., "{expr}: {score}");
    }
}

fn training(e: &mut Engine) -> Vec<f64> {
    // Twelve 40-by-44 uint8 images stored side by side in one PGM strip.
    let path = format!(
        "{}/tests/fixtures/image/image_brisque/training.pgm",
        env!("CARGO_MANIFEST_DIR").replace('\\', "/")
    );
    run(
        e,
        &format!(
            "T=imread('{path}'); images=cell(1,12); for j=1:12; images{{j}}=T(:,(j-1)*44+(1:44)); end"
        ),
    );
    run(
        e,
        "M=fitbrisque(images,0:8:88,'UseParallel',false); predictions=zeros(1,12); for j=1:12; predictions(j)=brisque(images{j},M); end",
    );
    vals(e, "predictions")
}

#[test]
fn fit_twelve_blur_levels_monotone_and_libsvm_reference() {
    let mut e = Engine::default();
    let predicted = training(&mut e);
    let expected = numbers(&fixture()["training"]["predictions"]);
    close(&predicted, &expected, 0.006);
    assert!(predicted.windows(2).all(|x| x[0] < x[1]));
    close(&vals(&mut e, "sum(M.Alpha)"), &[0.], 1e-7);
    run(
        &mut e,
        "N=fitbrisque(images,(0:8:88)','UseParallel',true); p=brisque(images{6},N)-brisque(images{6},M);",
    );
    close(&vals(&mut e, "p"), &[0.], 1e-12);
    run(
        &mut e,
        "C=brisqueModel(M.Alpha,M.Bias,M.SupportVectors,M.Scale,M.FeatureRanges);",
    );
    close(
        &vals(&mut e, "brisque(images{9},C)-brisque(images{9},M)"),
        &[0.],
        1e-12,
    );
    run(
        &mut e,
        "D=fitbrisque({zeros(4),zeros(4),ones(4)},[30 30 30]);",
    );
    close(&vals(&mut e, "brisque(zeros(4),D)"), &[30.], 1e-10);
    // Incompatible labels on identical features exercise zero curvature and C bounds.
    run(&mut e, "D=fitbrisque({zeros(4),zeros(4)},[0 100]);");
    close(&vals(&mut e, "brisque(zeros(4),D)"), &[50.], 1e-10);
    run(&mut e, "D=fitbrisque({zeros(4)},31);");
    close(&vals(&mut e, "brisque(zeros(4),D)"), &[31.], 1e-10);
}

#[test]
fn errors_are_explicit_and_bounded() {
    for (source, text) in [
        ("brisque()", "not enough"),
        ("brisque(ones(3),struct())", "brisqueModel object"),
        ("brisque(ones(3),brisqueModel,1)", "too many input"),
        ("[a,b]=brisque(ones(3))", "too many output"),
        ("brisque(true(3))", "image must be double"),
        ("brisque(uint32(ones(3)))", "image must be double"),
        ("brisque(ones(3)*NaN)", "finite"),
        ("brisque(ones(3)*2)", "[0,1]"),
        ("A=zeros(3,3,3); A(:,:,1)=2; brisque(A)", "[0,1]"),
        ("brisque(ones(3,3,2))", "grayscale or RGB"),
        ("brisque(ones(1,8))", "at least 2"),
        ("brisque(ones(2049))", "4194304"),
        ("brisqueModel(1)", "not enough"),
        ("brisqueModel(1,0,zeros(1,35),1)", "36 columns"),
        ("brisqueModel([1 2],0,zeros(1,36),1)", "per Alpha"),
        ("brisqueModel(1,0,zeros(1,36),0)", "positive"),
        ("brisqueModel(NaN,0,zeros(1,36),1)", "finite"),
        ("M=brisqueModel; M.Kernel='linear'", "read-only"),
        ("M=brisqueModel; M.Alpha=1", "length must match"),
        ("M=brisqueModel; M.FeatureRanges=ones(1,36)", "2-by-36"),
        (
            "M=brisqueModel; M.FeatureRanges=[ones(1,36);zeros(1,36)]",
            "minima <= maxima",
        ),
        ("fitbrisque(ones(3),[0 1])", "cell array"),
        ("fitbrisque({},[])", "1 to 512"),
        (
            "fitbrisque({zeros(3),ones(3)},[0 101])",
            "one value in [0,100]",
        ),
        (
            "fitbrisque({zeros(3),ones(3)},[0 1],'Other',1)",
            "unknown option",
        ),
        (
            "fitbrisque({zeros(3),ones(3)},[0 1],'UseParallel',2)",
            "logical scalar",
        ),
    ] {
        let err = Engine::default().execute(source).unwrap_err();
        assert!(err.contains(text), "{source}: {err}, wanted {text}");
    }
    let mut limits = matrust::engine::Limits::browser();
    limits.memory_bytes = 4096;
    let mut e = Engine::with_limits(limits);
    let err = e.execute("brisque(ones(16));").unwrap_err();
    assert!(err.contains("workspace") || err.contains("memory"), "{err}");
}

#[test]
fn feature_work_is_cancellable() {
    use std::sync::atomic::Ordering;
    let mut e = Engine::default();
    input(&mut e, 1536, 1536, 2);
    let cancel = e.cancellation();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cancel.store(true, Ordering::Relaxed);
    });
    let start = Instant::now();
    let result = e.execute("for j=1:8; score=brisque(I); end");
    thread.join().unwrap();
    let err = result.unwrap_err();
    assert!(err.contains("cancelled"), "{err}");
    assert!(start.elapsed().as_secs_f64() < 10.);
}

#[test]
fn help_examples_run() {
    let help = include_str!("../assets/help/functions.md");
    for name in ["brisque", "brisqueModel", "fitbrisque"] {
        let page = help
            .split(&format!("## {name}\n"))
            .nth(1)
            .unwrap()
            .split("\n## ")
            .next()
            .unwrap();
        let examples = page
            .lines()
            .filter_map(|l| l.strip_prefix("Example: "))
            .collect::<Vec<_>>();
        assert!(!examples.is_empty());
        for example in examples {
            run(&mut Engine::default(), example);
        }
    }
}

#[test]
fn optimized_benchmark_single_and_multiple_worker_settings() {
    // The worker count is supplied by RAYON_NUM_THREADS=1/N. No inner pool:
    // the bounded serial implementation must behave identically in both runs.
    let mut e = Engine::default();
    input(&mut e, 512, 512, 2);
    run(&mut e, "M=brisqueModel; warm=brisque(I,M);");
    let start = Instant::now();
    run(&mut e, "for j=1:3; score=brisque(I,M); end");
    eprintln!(
        "BRISQUE 512x512 prediction mean: {:?}; workers={}",
        start.elapsed() / 3,
        std::env::var("RAYON_NUM_THREADS").unwrap_or_else(|_| "default".into())
    );
    let start = Instant::now();
    training(&mut e);
    eprintln!("BRISQUE 12x40x44 fit+prediction: {:?}", start.elapsed());
    input(&mut e, 1536, 1536, 2);
    let start = Instant::now();
    run(&mut e, "for j=1:8; score=brisque(I); end");
    eprintln!(
        "BRISQUE cancellation-sized 8x1536x1536: {:?}",
        start.elapsed()
    );
}
