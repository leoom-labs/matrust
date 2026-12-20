//! References: independent NumPy evaluation of the explicit 5x5 kernels in
//! Malvar, He, Cutler, ICASSP 2004 Fig. 2. Never MATLAB. Regenerate with:
//! bash tool/ref-python.sh tool/refs/image/image_demosaic.py
//! Whole-sample reflected borders (numpy.pad 'reflect', no repeated edge).
use matrust::{Engine, engine::Limits};
use serde_json::Value as Json;
use std::sync::atomic::Ordering;

fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|error| panic!("{source}\n{error}"));
}

fn numbers(value: &Json) -> Vec<f64> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

fn fixtures(group: &str, named_syntax: bool) -> usize {
    let fixture: Json =
        serde_json::from_str(include_str!("fixtures/image/image_demosaic.json")).unwrap();
    assert!(
        fixture["source"]
            .as_str()
            .unwrap()
            .contains("Malvar-He-Cutler")
    );
    assert!(fixture["border"].as_str().unwrap().contains("reflect"));
    let mut count = 0;
    for case in fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["group"] == group)
    {
        assert!(case["source"].as_str().unwrap().contains("NumPy"));
        let kind = case["kind"].as_str().unwrap();
        let alignment = case["alignment"].as_str().unwrap();
        let h = case["dims"][0].as_u64().unwrap() as usize;
        let w = case["dims"][1].as_u64().unwrap() as usize;
        let input = numbers(&case["mosaic"]);
        let literal = case["mosaic"]
            .as_array()
            .unwrap()
            .iter()
            .map(Json::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let options = match case["bps"].as_u64() {
            Some(bps) if named_syntax => format!(",BitsPerSample={bps}"),
            Some(bps) => format!(",'BitsPerSample',{bps}"),
            None => String::new(),
        };
        let context = format!("NumPy/MHC Fig. 2: {group} {kind} {alignment} {options}");
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "I=reshape({kind}([{literal}]),{h},{w}); RGB=demosaic(I,\"{alignment}\"{options}); D=double(RGB); A=double(I); correct_class=double(isa(RGB,'{kind}'));"
            ),
        );
        assert_eq!(e.variables["D"].dims().as_ref(), [h, w, 3], "{context}");
        assert_eq!(e.variables["correct_class"].data(), &[1.], "{context}");
        assert_eq!(e.variables["A"].data(), input, "{context}: input changed");
        let want = numbers(&case["rgb"]);
        let got = e.variables["D"].data();
        assert_eq!(got.len(), want.len(), "{context}");
        for (i, (&actual, &expected)) in got.iter().zip(&want).enumerate() {
            let (r, c, channel) = (i % h, (i / h) % w, i / (h * w));
            let area = if (2..h - 2).contains(&r) && (2..w - 2).contains(&c) {
                "interior"
            } else {
                "reflected border"
            };
            assert_eq!(actual, expected, "{context}: {area} at ({r},{c},{channel})");
        }
        if group == "ramp" {
            let original = numbers(&case["original"]);
            for (i, (&actual, &expected)) in got.iter().zip(&original).enumerate() {
                let (r, c) = (i % h, (i / h) % w);
                let interior = (2..h - 2).contains(&r) && (2..w - 2).contains(&c);
                let tolerance = case[if interior {
                    "interior_tolerance"
                } else {
                    "border_tolerance"
                }]
                .as_f64()
                .unwrap();
                assert!(
                    (actual - expected).abs() <= tolerance,
                    "{context}: ramp error {} at {i} exceeds {tolerance}",
                    actual - expected
                );
            }
        }
        count += 1;
    }
    count
}

#[test]
fn malvar_2004_numpy_random_all_alignments_uint8_uint16_uint32() {
    // NumPy oracle: random 8x10 uint8, 7x9 uint16, 7x8 full-range uint32.
    // Every interior pixel is exact, as is every explicitly reflected border.
    assert_eq!(fixtures("random", false), 12);
}

#[test]
fn malvar_2004_numpy_rounding_saturation_and_minimum_size() {
    // NumPy floor(clip(x)+0.5), all integer classes and all four patterns.
    // Fixtures include exact half ties and both underflow and overflow.
    assert_eq!(fixtures("round_clip", false), 12);
}

#[test]
fn malvar_2004_numpy_smooth_rgb_ramp_roundtrip() {
    // NumPy sampled affine RGB ramp: exact inside the two-pixel border;
    // at most six uint8 intensity levels of error including all borders.
    assert_eq!(fixtures("ramp", false), 4);
}

#[test]
fn malvar_2004_numpy_bits_per_sample_both_name_value_forms() {
    // NumPy MHC kernels followed by saturation to 2^bps-1 (no rescaling),
    // including the original sensor samples, all classes and all alignments.
    assert_eq!(fixtures("bits", false), 16);
    assert_eq!(fixtures("bits", true), 16);
}

#[test]
fn mathworks_documented_validation_errors() {
    // Reference: public demosaic input documentation (uint8/16/32, 2-D,
    // minimum 5x5, four alignments, positive integer BitsPerSample).
    let mut e = Engine::default();
    run(&mut e, "I=uint8(ones(5,6));");
    for (source, message) in [
        ("demosaic()", "not enough input"),
        ("demosaic(I)", "not enough input"),
        ("demosaic(I,'rgbg')", "sensorAlignment"),
        ("demosaic(I,'')", "sensorAlignment"),
        ("demosaic(I,3)", "expected text"),
        ("demosaic(I,[\"rggb\" \"bggr\"])", "expected text"),
        ("demosaic(uint8(ones(4,6)),'rggb')", "at least 5"),
        ("demosaic(uint8(ones(5,4)),'rggb')", "at least 5"),
        ("demosaic(uint8(zeros(0,5)),'rggb')", "at least 5"),
        ("demosaic(uint8(ones(5,6,3)),'rggb')", "2-D"),
        ("demosaic(uint8(ones(5,6,2,2)),'rggb')", "2-D"),
        ("demosaic(I,'rggb','BitsPerSample')", "name-value pairs"),
        ("demosaic(I,'rggb','unknown',4)", "unknown option"),
        (
            "demosaic(I,'rggb','BitsPerSample',4,'unknown',1)",
            "too many input",
        ),
        ("demosaic(I,'rggb',BitsPerSample=0)", "BitsPerSample"),
        ("demosaic(I,'rggb',BitsPerSample=-1)", "BitsPerSample"),
        ("demosaic(I,'rggb',BitsPerSample=1.5)", "BitsPerSample"),
        ("demosaic(I,'rggb',BitsPerSample=9)", "BitsPerSample"),
        ("demosaic(I,'rggb',BitsPerSample='4')", "numeric scalar"),
        ("demosaic(I,'rggb',BitsPerSample=true)", "numeric scalar"),
        ("demosaic(I,'rggb',BitsPerSample=NaN)", "finite scalar"),
        ("demosaic(I,'rggb',BitsPerSample=Inf)", "finite scalar"),
        ("demosaic(I,'rggb',BitsPerSample=[2 4])", "finite scalar"),
        ("demosaic(I,'rggb',BitsPerSample=2+1i)", "numeric scalar"),
        ("[A,B]=demosaic(I,'rggb');", "too many output"),
    ] {
        let error = e.execute(source).unwrap_err();
        assert!(
            error.contains(message),
            "{source}: expected {message}, got {error}"
        );
    }
    for class in [
        "double", "single", "logical", "int8", "int16", "int32", "int64", "uint64",
    ] {
        let source = format!("demosaic({class}(I),'rggb')");
        let error = e.execute(&source).unwrap_err();
        assert!(
            error.contains("input class must be uint8, uint16 or uint32"),
            "{source}: {error}"
        );
    }
    let error = e.execute("demosaic(ones(5)+1i,'rggb')").unwrap_err();
    assert!(error.contains("input class"), "{error}");
}

#[test]
fn numpy_uniform_kernel_identity_handles_and_one_bit_depth() {
    // NumPy: all Fig. 2 filters sum to one, so a uniform mosaic is fixed
    // by every pattern (including all reflected border pixels).
    let mut e = Engine::default();
    run(
        &mut e,
        "I=uint8(ones(5)); f=@demosaic; R=f(I,'rggb',BitsPerSample=1); D=double(R); C=double(isa(R,'uint8'));",
    );
    assert_eq!(e.variables["D"].data(), &[1.; 75]);
    assert_eq!(e.variables["C"].data(), &[1.]);
    assert!(matrust::session::FUNCTIONS.contains(&"demosaic"));
}

#[test]
fn bounded_workspace_and_cancellation_preserve_result() {
    // Resource invariant, alongside the NumPy reference-value tests above.
    let mut e = Engine::default();
    run(&mut e, "I=uint8(ones(5)); R=17;");
    let limits = Limits {
        memory_bytes: 1024,
        ..Limits::default()
    };
    e.limits_set(limits);
    let error = e.execute("R=demosaic(I,'rggb');").unwrap_err();
    assert!(error.contains("workspace exceeds"), "{error}");
    assert_eq!(e.variables["R"].data(), &[17.]);
    e.limits_set(Limits::default());
    e.cancellation().store(true, Ordering::Relaxed);
    let error = e.execute("R=demosaic(I,'rggb');").unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
    e.cancellation().store(false, Ordering::Relaxed);
    assert_eq!(e.variables["R"].data(), &[17.]);
}
