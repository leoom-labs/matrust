//! camresponse, makehdr and blendexposure against NumPy oracles.
//! Reference: NumPy lstsq of the Debevec-Malik system and a NumPy Mertens
//! exposure-fusion pyramid; regenerate with
//! bash tool/ref-python.sh tool/refs/image/image_hdr.py.
use matrust::Engine;
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_hdr.json")).unwrap()
}
fn list(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}
fn literal(v: &[f64]) -> String {
    format!(
        "[{}]",
        v.iter()
            .map(|x| format!("{x:.17}"))
            .collect::<Vec<_>>()
            .join(" ")
    )
}
fn exec(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn values(e: &mut Engine, source: &str) -> Vec<f64> {
    exec(e, &format!("zz__=double({source});"));
    e.variables["zz__"].data().to_vec()
}
fn error(e: &mut Engine, source: &str) -> String {
    match e.execute(source) {
        Ok(_) => panic!("{source}: expected an error"),
        Err(err) => err.to_string(),
    }
}
fn close(actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len());
    for (i, (&x, &y)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tolerance * y.abs().max(1.),
            "at {i}: {x:.17} != {y:.17} (tol {tolerance})"
        );
    }
}
fn fixture_path(name: &str) -> String {
    format!("{}/tests/fixtures/image/{name}", env!("CARGO_MANIFEST_DIR"))
}
/// Engine with I1..I3 (uint8 16x16x3 exposures), L1..L3 (linear camera),
/// crf (oracle response) and files (EXIF PNG copies of I1..I3).
fn setup(data: &Json) -> Engine {
    let mut e = Engine::default();
    for (k, img) in data["images"].as_array().unwrap().iter().enumerate() {
        exec(
            &mut e,
            &format!(
                "I{}=uint8(reshape({},16,16,3));",
                k + 1,
                literal(&list(img))
            ),
        );
    }
    for (k, img) in data["lin_images"].as_array().unwrap().iter().enumerate() {
        exec(
            &mut e,
            &format!(
                "L{}=uint8(reshape({},16,16,3));",
                k + 1,
                literal(&list(img))
            ),
        );
    }
    exec(
        &mut e,
        &format!("crf=reshape({},256,3);", literal(&list(&data["crf"]))),
    );
    exec(
        &mut e,
        &format!(
            "files={{'{}','{}','{}'}};",
            fixture_path("hdr_exif_1.png"),
            fixture_path("hdr_exif_2.png"),
            fixture_path("hdr_exif_3.png")
        ),
    );
    e
}

#[test]
fn camresponse_debevec_matches_numpy_lstsq_rgb_and_gray() {
    // NumPy np.linalg.lstsq of the same system: lambda 10, hat weights, g(128)=0.
    let data = fixture();
    let mut e = setup(&data);
    let crf = values(&mut e, "camresponse({I1,I2,I3},'ExposureTimes',[0.25 1 4])");
    close(&crf, &list(&data["crf"]), 1e-8);
    assert_eq!(
        values(
            &mut e,
            "size(camresponse({I1,I2,I3},'ExposureTimes',[0.25 1 4]))"
        ),
        [256., 3.]
    );
    // Order of the exposures does not matter; g(128) is pinned to zero.
    let swapped = values(&mut e, "camresponse({I3,I1,I2},'exposuretimes',[4 0.25 1])");
    close(&swapped, &list(&data["crf"]), 1e-8);
    assert!(crf[128].abs() < 1e-10 && crf[256 + 128].abs() < 1e-10);
    let gray = values(
        &mut e,
        "camresponse({I1(:,:,2),I2(:,:,2),I3(:,:,2)},'ExposureTimes',[0.25;1;4])",
    );
    close(&gray, &list(&data["crf_gray"]), 1e-8);
    assert_eq!(gray.len(), 256);
}

#[test]
fn camresponse_reads_files_with_exif_or_explicit_times() {
    // Same NumPy oracle; the PNG fixtures carry EXIF ExposureTime 1/4, 1, 4 (Pillow).
    let data = fixture();
    let mut e = setup(&data);
    close(
        &values(&mut e, "camresponse(files)"),
        &list(&data["crf"]),
        1e-8,
    );
    close(
        &values(
            &mut e,
            "camresponse(string(files),'ExposureTimes',[0.25 1 4])",
        ),
        &list(&data["crf"]),
        1e-8,
    );
}

#[test]
fn makehdr_matches_numpy_merge_and_recovers_radiance() {
    // NumPy oracle of the documented merge (hat weights inside the 2 %/98 % limits);
    // radiance: the synthetic scene of tool/refs/image/image_hdr.py.
    let data = fixture();
    let mut e = setup(&data);
    let radiance = list(&data["radiance"]);
    let hdr = values(
        &mut e,
        "makehdr({I1,I2,I3},'RelativeExposure',[0.25 1 4],'CameraResponse',crf)",
    );
    close(&hdr, &list(&data["hdr_crf"]), 1e-6);
    assert_eq!(
        values(
            &mut e,
            "size(makehdr({I1,I2,I3},'RelativeExposure',[0.25 1 4]))"
        ),
        [16., 16., 3.]
    );
    assert_eq!(
        values(
            &mut e,
            "isa(makehdr({I1,I2,I3},'RelativeExposure',[0.25 1 4]),'single')"
        ),
        [1.]
    );
    // Chain camresponse -> makehdr: radiance up to one scale (Debevec fixes g(128)=0).
    let mut ratios: Vec<f64> = hdr.iter().zip(&radiance).map(|(h, r)| h / r).collect();
    ratios.sort_by(f64::total_cmp);
    let scale = ratios[ratios.len() / 2];
    let chain = hdr
        .iter()
        .zip(&radiance)
        .map(|(h, r)| (h / r / scale - 1.).abs())
        .fold(0., f64::max);
    assert!(chain <= 0.03, "camresponse+makehdr worst error {chain}");
    // Known response g(z) = 2.2 ln(z/255): radiance within 2 % at the true scale.
    exec(
        &mut e,
        &format!("tcrf=reshape({},256,3);", literal(&list(&data["true_crf"]))),
    );
    let truth = values(
        &mut e,
        "makehdr({I1,I2,I3},'RelativeExposure',[0.25 1 4],'CameraResponse',tcrf)",
    );
    close(&truth, &list(&data["hdr_true"]), 1e-6);
    let worst = truth
        .iter()
        .zip(&radiance)
        .map(|(h, r)| (h / r - 1.).abs())
        .fold(0., f64::max);
    assert!(worst <= 0.02, "true-response radiance error {worst}");
    // Linear camera, linear merge: radiance within 2 % at the documented scale.
    let linear = values(&mut e, "makehdr({L1,L2,L3},'RelativeExposure',[0.25 1 4])");
    let worst = linear
        .iter()
        .zip(&radiance)
        .map(|(h, r)| (h / r - 1.).abs())
        .fold(0., f64::max);
    assert!(worst <= 0.02, "linear radiance error {worst}");
    close(
        &values(&mut e, "makehdr({I1,I2,I3},'RelativeExposure',[0.25 1 4])"),
        &list(&data["hdr_lin"]),
        1e-6,
    );
    close(
        &values(
            &mut e,
            "makehdr({I1,I2,I3},'RelativeExposure',[0.25 1 4],'MinimumLimit',30,'MaximumLimit',220)",
        ),
        &list(&data["hdr_lim"]),
        1e-6,
    );
    close(
        &values(
            &mut e,
            "makehdr({I1,I2,I3},'ExposureValues',[2 0 -2],'CameraResponse',crf)",
        ),
        &list(&data["hdr_ev"]),
        1e-6,
    );
}

#[test]
fn makehdr_files_use_exif_times_and_base_file() {
    // EXIF times 1/4, 1, 4: the middle exposure is the default base (NumPy hdr_crf);
    // BaseFile = first file divides every relative exposure by 1/4 -> radiance / 4.
    let data = fixture();
    let mut e = setup(&data);
    let expected = list(&data["hdr_crf"]);
    close(
        &values(&mut e, "makehdr(files,'CameraResponse',crf)"),
        &expected,
        1e-6,
    );
    let quarter: Vec<f64> = expected.iter().map(|x| x / 4.).collect();
    close(
        &values(
            &mut e,
            "makehdr(files,'BaseFile',files{1},'CameraResponse',crf)",
        ),
        &quarter,
        1e-6,
    );
    close(
        &values(
            &mut e,
            "makehdr(files,'BaseFile','hdr_exif_1.png','CameraResponse',crf)",
        ),
        &quarter,
        1e-6,
    );
}

#[test]
fn blendexposure_matches_numpy_mertens_pyramid() {
    // NumPy Mertens fusion: weights C*S*E (sigma 0.2), 4 pyramid levels for 16x16,
    // 3 for 9x13; strong-light rule gray > 0.9.
    let data = fixture();
    let mut e = setup(&data);
    exec(
        &mut e,
        "D1=double(I1)/255; D2=double(I2)/255; D3=double(I3)/255;",
    );
    close(
        &values(&mut e, "blendexposure(D1,D2,D3)"),
        &list(&data["fused"]),
        1e-6,
    );
    close(
        &values(&mut e, "blendexposure(D1,D2,D3,'ReduceStrongLight',false)"),
        &list(&data["fused_plain"]),
        1e-6,
    );
    close(
        &values(
            &mut e,
            "blendexposure(D1,D2,D3,'Contrast',0.5,'Saturation',2,'WellExposedness',1.5,'ReduceStrongLight',0)",
        ),
        &list(&data["fused_weights"]),
        1e-6,
    );
    close(
        &values(&mut e, "blendexposure(D1(:,:,2),D2(:,:,2),D3(:,:,2))"),
        &list(&data["fused_gray"]),
        1e-6,
    );
    // Integer inputs: same fusion, output rounded back to uint8.
    exec(&mut e, "U=blendexposure(I1,I2,I3); cu=class(U);");
    let u8 = values(&mut e, "U");
    let expected = list(&data["fused_u8"]);
    assert!(u8.iter().zip(&expected).all(|(x, y)| (x - y).abs() <= 1.));
    assert_eq!(values(&mut e, "double(strcmp(cu,'uint8'))"), [1.]);
    let single = values(&mut e, "blendexposure(single(D1),single(D2),single(D3))");
    close(&single, &list(&data["fused"]), 1e-6);
    assert_eq!(
        values(
            &mut e,
            "double(isa(blendexposure(single(D1),single(D2)),'single'))"
        ),
        [1.]
    );
    let odd = data["odd"].as_array().unwrap();
    for (k, o) in odd.iter().enumerate() {
        exec(
            &mut e,
            &format!("O{}=reshape({},9,13,3);", k + 1, literal(&list(o))),
        );
    }
    close(
        &values(&mut e, "blendexposure(O1,O2,O3)"),
        &list(&data["fused_odd"]),
        1e-6,
    );
}

#[test]
fn hdr_functions_reject_mismatched_and_unsupported_inputs() {
    let data = fixture();
    let mut e = setup(&data);
    let cases = [
        ("blendexposure(I1,I2(1:8,:,:))", "same size"),
        ("blendexposure(I1,double(I2))", "same class"),
        ("blendexposure(I1)", "at least two"),
        ("blendexposure(I1,I2,'Contrast',-1)", "nonnegative"),
        ("blendexposure(I1,I2,'Gamma',1)", "unknown parameter"),
        (
            "blendexposure(int8(I1),int8(I2))",
            "uint8, uint16, single or double",
        ),
        (
            "camresponse({I1,I2(1:8,:,:)},'ExposureTimes',[1 2])",
            "same size",
        ),
        (
            "camresponse({I1,single(I2)},'ExposureTimes',[1 2])",
            "same class",
        ),
        ("camresponse({I1},'ExposureTimes',1)", "at least two"),
        (
            "camresponse({I1,I2},'ExposureTimes',[1 2 3])",
            "one value per image",
        ),
        ("camresponse({I1,I2},'ExposureTimes',[1 -2])", "positive"),
        ("camresponse({I1,I2})", "specify them explicitly"),
        (
            "camresponse({double(I1),double(I2)},'ExposureTimes',[1 2])",
            "must be uint8",
        ),
        (
            "camresponse({I1,I2},'ExposureTimes',[1 1])",
            "not all be equal",
        ),
        ("makehdr({I1,I2})", "specify them explicitly"),
        (
            "makehdr({I1,I2},'RelativeExposure',[1 2],'ExposureValues',[0 1])",
            "only one of",
        ),
        (
            "makehdr({I1,I2},'RelativeExposure',[1 2],'CameraResponse',crf(1:10,:))",
            "256-by-3",
        ),
        (
            "makehdr({I1,I2},'RelativeExposure',[1 2],'MinimumLimit',200,'MaximumLimit',100)",
            "must not exceed",
        ),
        ("makehdr({I1,I2},'BaseFile','a.png')", "file names"),
        (
            "makehdr({I1,uint16(I2)},'RelativeExposure',[1 2])",
            "same class",
        ),
        (
            "[a,b]=makehdr({I1,I2},'RelativeExposure',[1 2])",
            "too many output",
        ),
    ];
    for (source, needle) in cases {
        let message = error(&mut e, source);
        assert!(
            message.contains(needle),
            "{source}: {message:?} lacks {needle:?}"
        );
    }
}

#[test]
fn exposure_stack_is_charged_incrementally() {
    let mut e = Engine::default();
    exec(&mut e, "a=uint8(ones(32,32)); stack={a,a,a,a};");
    let mut limits = e.limits_active();
    limits.memory_bytes = 24_000;
    e.limits_set(limits);
    let err = error(&mut e, "makehdr(stack,'RelativeExposure',[1 1 1 1])");
    assert!(err.contains("limit"), "{err}");
}
