//! Numerical source: the NumPy oracle tool/refs/image/image_esfr.py. It redraws
//! the eSFR chart from the layout table (measured on the public Imatest chart
//! renderings), adds Gaussian noise of known sigma to the gray patches under a
//! perspective warp, and computes the ROI rectangles, the noise table (sample
//! standard deviation, ITU-R BT.601 Y'CbCr) and the illuminant from the
//! written uint8 pixels. Reference Lab values: Imatest eSFR ISO documentation
//! tables (densities, CIELAB D50). Never MATLAB.
use matrust::Engine;
use serde_json::Value as Json;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}
fn values(e: &mut Engine, code: &str) -> Vec<f64> {
    run(e, &format!("zz__=double({code});"));
    e.variables["zz__"].data().to_vec()
}
fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}
fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_esfr/reference.json")).unwrap()
}
/// Column-major numbers; JSON null (an excluded edge ROI) reads as NaN.
fn numbers(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap_or(f64::NAN))
        .collect()
}
fn expected(case: &str, key: &str) -> Vec<f64> {
    numbers(&fixture()[case][key])
}
fn close(got: &[f64], want: &[f64], tolerance: f64, source: &str) {
    assert_eq!(got.len(), want.len(), "{source}");
    for (i, (a, b)) in got.iter().zip(want).enumerate() {
        assert!(
            (a - b).abs() <= tolerance * b.abs().max(1.) || a.is_nan() && b.is_nan(),
            "{source}[{i}]: {a} != {b}"
        );
    }
}
fn load(e: &mut Engine, variable: &str, case: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/image/image_esfr")
        .join(format!("{case}.png"));
    run(e, &format!("{variable}=imread('{}');", path.display()));
}
/// The rendered registration marks as a 4-by-2 literal (TL, TR, BR, BL).
fn points(case: &str) -> String {
    let p = expected(case, "points");
    format!(
        "[{} {};{} {};{} {};{} {}]",
        p[0], p[4], p[1], p[5], p[2], p[6], p[3], p[7]
    )
}
fn chart(e: &mut Engine) {
    load(e, "I", "extended");
    run(
        e,
        &format!(
            "P={}; c=esfrChart(I,'RegistrationPoints',P,'Style','Extended');",
            points("extended")
        ),
    );
}
fn point_error(got: &[f64], want: &[f64]) -> f64 {
    (0..4)
        .map(|i| (got[i] - want[i]).hypot(got[i + 4] - want[i + 4]))
        .fold(0., f64::max)
}

#[test]
fn manual_registration_rois_and_properties_numpy_layout() {
    let mut e = Engine::default();
    chart(&mut e);
    run(
        &mut e,
        "E=c.SlantedEdgeROIs; G=c.GrayROIs; K=c.ColorROIs; eb=vertcat(E.ROI); gb=vertcat(G.ROI); kb=vertcat(K.ROI);",
    );
    close(
        &values(&mut e, "eb"),
        &expected("extended", "edges"),
        0.,
        "NumPy projective slanted-edge ROIs",
    );
    close(
        &values(&mut e, "gb"),
        &expected("extended", "gray"),
        0.,
        "NumPy projective gray ROIs",
    );
    close(
        &values(&mut e, "kb"),
        &expected("extended", "color"),
        0.,
        "NumPy projective colour ROIs",
    );
    close(
        &values(&mut e, "c.RegistrationPoints"),
        &expected("extended", "points"),
        0.,
        "generator registration marks",
    );
    close(
        &values(&mut e, "c.ReferenceGrayLab"),
        &numbers(&fixture()["gray_lab"]),
        1e-12,
        "NumPy CIE L* of the Imatest patch densities",
    );
    close(
        &values(&mut e, "c.ReferenceColorLab"),
        &numbers(&fixture()["color_lab"]),
        0.,
        "Imatest CIELAB D50 table",
    );
    assert_eq!(
        values(&mut e, "[size(E) size(G) size(K)]"),
        [60., 1., 20., 1., 16., 1.]
    );
    assert_eq!(values(&mut e, "size(c.ReferenceGrayLab)"), [20., 3.]);
    // ROIIntensity is the image block of the ROI, in the image class.
    // Chained property indexing reads one element without a temporary.
    let gray = expected("extended", "gray");
    close(
        &values(&mut e, "c.GrayROIs(3).ROI"),
        &[gray[2], gray[22], gray[42], gray[62]],
        0.,
        "NumPy gray ROI 3 through chained indexing",
    );
    assert_eq!(
        values(&mut e, "c.RegistrationPoints(2,1)"),
        [expected("extended", "points")[1]]
    );
    run(&mut e, "r=G(7).ROI; q=E(30).ROI;");
    assert_eq!(
        values(
            &mut e,
            "isequal(G(7).ROIIntensity, I(r(2):r(2)+r(4)-1, r(1):r(1)+r(3)-1, :))"
        ),
        [1.]
    );
    assert_eq!(
        values(
            &mut e,
            "isequal(size(E(30).ROIIntensity),[q(4) q(3) 3]) && isa(E(30).ROIIntensity,'uint8')"
        ),
        [1.]
    );
    // Vertical edges (odd) are taller than wide, horizontal ones (even) wider.
    assert_eq!(
        values(
            &mut e,
            "all(eb(1:2:end,4)>eb(1:2:end,3)) && all(eb(2:2:end,3)>eb(2:2:end,4))"
        ),
        [1.]
    );
    assert_eq!(values(&mut e, "isequal(c.Image,I)"), [1.]);
    assert_eq!(values(&mut e, "strcmp(c.Style,'Extended')"), [1.]);
    assert_eq!(
        values(
            &mut e,
            "strcmp(class(c),'esfrChart') && isa(c,'esfrChart') && isobject(c) && ~isstruct(c)"
        ),
        [1.]
    );
    assert_eq!(
        values(
            &mut e,
            "isprop(c,'GrayROIs') && ismethod(c,'measureNoise') && ~isprop(c,'Nope')"
        ),
        [1.]
    );
    assert_eq!(values(&mut e, "numel(properties(c))"), [8.]);
    assert_eq!(values(&mut e, "numel(methods(c))"), [3.]);
    // Style is found from the outer squares when it is not given; name=value form.
    run(&mut e, "d=esfrChart(I,RegistrationPoints=P);");
    assert_eq!(
        values(&mut e, "strcmp(d.Style,'Extended') && isequal(d,c)"),
        [1.]
    );
    let shown = e.execute("c").unwrap().output.join("\n");
    assert!(shown.contains("esfrChart with properties"), "{shown}");
    assert!(shown.contains("Image: [470x820x3 uint8]"), "{shown}");
    assert!(shown.contains("Style: 'Extended'"), "{shown}");
}

#[test]
fn noise_table_and_illuminant_numpy_bt601() {
    let mut e = Engine::default();
    chart(&mut e);
    run(&mut e, "T=measureNoise(c); illum=measureIlluminant(c);");
    assert_eq!(values(&mut e, "size(T)"), [20., 22.]);
    let names = [
        "ROI",
        "MeanIntensity_R",
        "MeanIntensity_G",
        "MeanIntensity_B",
        "RMSNoise_R",
        "RMSNoise_G",
        "RMSNoise_B",
        "PercentNoise_R",
        "PercentNoise_G",
        "PercentNoise_B",
        "SignalToNoiseRatio_R",
        "SignalToNoiseRatio_G",
        "SignalToNoiseRatio_B",
        "SNR_R",
        "SNR_G",
        "SNR_B",
        "PSNR_R",
        "PSNR_G",
        "PSNR_B",
        "RMSNoise_Y",
        "RMSNoise_Cb",
        "RMSNoise_Cr",
    ];
    assert_eq!(
        values(
            &mut e,
            &format!(
                "isequal(T.Properties.VariableNames,{{{}}})",
                names.map(|n| format!("'{n}'")).join(",")
            )
        ),
        [1.]
    );
    let want = expected("extended", "noise");
    for (k, name) in names.iter().enumerate() {
        close(
            &values(&mut e, &format!("T.{name}")),
            &want[20 * k..20 * (k + 1)],
            1e-11,
            &format!("NumPy sample std / BT.601 noise table, {name}"),
        );
    }
    close(
        &values(&mut e, "illum"),
        &expected("extended", "illuminant"),
        1e-12,
        "NumPy mean of the gray patch means",
    );
    assert_eq!(values(&mut e, "size(illum)"), [1., 3.]);
    assert_eq!(
        values(
            &mut e,
            "isequal(measureIlluminance(c),illum) && isequal(c.measureIlluminant(),illum) && isequal(c.measureNoise(),T)"
        ),
        [1.]
    );
    // Known Gaussian noise of the generator: sigma plus uint8 rounding (1/12).
    let sigma = expected("extended", "sigma");
    let rms = values(&mut e, "[T.RMSNoise_R T.RMSNoise_G T.RMSNoise_B]");
    for (i, (got, s)) in rms.iter().zip(&sigma).enumerate() {
        let want = (s * s + 1. / 12.).sqrt();
        assert!(
            (got - want).abs() < 0.25 * want,
            "sigma[{i}]: {got} vs {want}"
        );
    }
    // Patch values of the generator: (30 + 10 (k-1)) x tint [1 0.95 0.85].
    let mean = values(
        &mut e,
        "[T.MeanIntensity_R T.MeanIntensity_G T.MeanIntensity_B]",
    );
    for k in 0..20 {
        for (channel, tint) in [1., 0.95, 0.85].into_iter().enumerate() {
            let want = (30. + 10. * k as f64) * tint;
            let got = mean[channel * 20 + k];
            assert!(
                (got - want).abs() < 1.,
                "patch {k} channel {channel}: {got} vs {want}"
            );
        }
    }
    // Other classes: same statistics in the units of the class.
    run(
        &mut e,
        "D=double(I)/255; cd_=esfrChart(D,'RegistrationPoints',P); Td=measureNoise(cd_); U=uint16(I)*257; cu=esfrChart(U,'RegistrationPoints',P); Tu=measureNoise(cu);",
    );
    close(
        &values(
            &mut e,
            "[Td.MeanIntensity_G*255 Td.RMSNoise_B*255 Td.PercentNoise_R Td.SNR_G Td.PSNR_B]",
        ),
        &[
            &want[40..60],
            &want[120..140],
            &want[140..160],
            &want[280..300],
            &want[360..380],
        ]
        .concat(),
        1e-9,
        "NumPy table, double image in [0,1]",
    );
    close(
        &values(
            &mut e,
            "[Tu.MeanIntensity_G/257 Tu.RMSNoise_B/257 Tu.PercentNoise_R Tu.SNR_G Tu.PSNR_B]",
        ),
        &[
            &want[40..60],
            &want[120..140],
            &want[140..160],
            &want[280..300],
            &want[360..380],
        ]
        .concat(),
        1e-9,
        "NumPy table, uint16 image",
    );
    close(
        &values(&mut e, "measureIlluminant(cd_)*255"),
        &expected("extended", "illuminant"),
        1e-9,
        "NumPy illuminant, double image",
    );
    // Grayscale input is replicated to three channels.
    run(
        &mut e,
        "g=esfrChart(I(:,:,2),'RegistrationPoints',P); Tg=measureNoise(g);",
    );
    assert_eq!(values(&mut e, "size(g.Image)"), [470., 820., 3.]);
    close(
        &values(
            &mut e,
            "[Tg.MeanIntensity_R Tg.MeanIntensity_B Tg.RMSNoise_R]",
        ),
        &[&want[40..60], &want[40..60], &want[100..120]].concat(),
        1e-11,
        "NumPy green channel statistics on a grayscale chart",
    );
    assert_eq!(values(&mut e, "max(Tg.RMSNoise_Cb)"), [0.]);
}

#[test]
fn automatic_registration_within_one_pixel_and_style_numpy() {
    let mut e = Engine::default();
    load(&mut e, "I", "extended");
    run(
        &mut e,
        "c=esfrChart(I); p=c.RegistrationPoints; T=measureNoise(c);",
    );
    let want = expected("extended", "points");
    let miss = point_error(&values(&mut e, "p"), &want);
    assert!(miss < 0.5, "registration error {miss} px (limit 1 px)");
    assert_eq!(values(&mut e, "strcmp(c.Style,'Extended')"), [1.]);
    // The detected chart measures the same patches as the rendered one.
    let table = expected("extended", "noise");
    close(
        &values(&mut e, "T.MeanIntensity_G"),
        &table[40..60],
        0.01,
        "NumPy gray patch means through detected registration",
    );
    close(
        &values(&mut e, "measureIlluminant(c)"),
        &expected("extended", "illuminant"),
        0.005,
        "NumPy illuminant through detected registration",
    );
    // Sensor-like noise on the whole frame, and both ends of Sensitivity.
    run(
        &mut e,
        "rng(7); J=uint8(double(I)+6*randn(size(I))); n=esfrChart(J); hi=esfrChart(I,'Sensitivity',1); lo=esfrChart(I,'Sensitivity',0);",
    );
    for name in ["n", "hi", "lo"] {
        let miss = point_error(
            &values(&mut e, &format!("{name}.RegistrationPoints")),
            &want,
        );
        assert!(miss < 1., "{name}: registration error {miss} px");
    }
    // An upside-down chart keeps its own top-left mark in row 1.
    run(
        &mut e,
        "r=esfrChart(I(end:-1:1,end:-1:1,:)); q=r.RegistrationPoints;",
    );
    let turned: Vec<f64> = (0..8)
        .map(|i| {
            if i < 4 {
                821. - want[i]
            } else {
                471. - want[i]
            }
        })
        .collect();
    let miss = point_error(&values(&mut e, "q"), &turned);
    assert!(miss < 0.5, "turned chart: registration error {miss} px");
    close(
        &values(&mut e, "measureIlluminant(r)"),
        &expected("extended", "illuminant"),
        0.005,
        "NumPy illuminant of the turned chart",
    );
    // The 3:2 chart: style from the outer squares, clipped corner edges excluded.
    load(&mut e, "A", "enhanced");
    run(
        &mut e,
        "a=esfrChart(A); E=a.SlantedEdgeROIs; eb=vertcat(E.ROI);",
    );
    let miss = point_error(
        &values(&mut e, "a.RegistrationPoints"),
        &expected("enhanced", "points"),
    );
    assert!(miss < 0.5, "enhanced: registration error {miss} px");
    assert_eq!(values(&mut e, "strcmp(a.Style,'Enhanced')"), [1.]);
    assert_eq!(
        values(&mut e, "find(any(isnan(eb),2))'"),
        [1., 19., 41., 59.]
    );
    assert_eq!(
        values(
            &mut e,
            "all(isnan(E(19).ROI)) && isempty(E(19).ROIIntensity) && isequal(size(E),[60 1])"
        ),
        [1.]
    );
    let got = values(&mut e, "eb");
    for (i, (a, b)) in got.iter().zip(expected("enhanced", "edges")).enumerate() {
        assert!(
            a.is_nan() && b.is_nan() || (a - b).abs() <= 1.,
            "NumPy enhanced edge ROIs[{i}]: {a} != {b}"
        );
    }
    run(
        &mut e,
        &format!(
            "b=esfrChart(A,'RegistrationPoints',{},'Style','Enhanced'); Eb=b.SlantedEdgeROIs; bb=vertcat(Eb.ROI); Gb=b.GrayROIs; gg=vertcat(Gb.ROI);",
            points("enhanced")
        ),
    );
    close(
        &values(&mut e, "bb"),
        &expected("enhanced", "edges"),
        0.,
        "NumPy enhanced edge ROIs, exact points",
    );
    close(
        &values(&mut e, "gg"),
        &expected("enhanced", "gray"),
        0.,
        "NumPy enhanced gray ROIs, exact points",
    );
}

#[test]
fn large_image_block_mean_detection_numpy_scaled_marks() {
    // Longer side above 1600 pixels: marks are found on 2-by-2 block means and
    // refined at full resolution. Expected marks: the generator's, scaled by
    // the imresize pixel-centre convention (x' = 2.5 (x - 0.5) + 0.5).
    let mut e = Engine::default();
    load(&mut e, "I", "extended");
    run(&mut e, "B=imresize(I,2.5); b=esfrChart(B);");
    let want: Vec<f64> = expected("extended", "points")
        .iter()
        .map(|v| 2.5 * (v - 0.5) + 0.5)
        .collect();
    let miss = point_error(&values(&mut e, "b.RegistrationPoints"), &want);
    assert!(
        miss < 1.,
        "registration error {miss} px on the enlarged chart"
    );
    assert_eq!(values(&mut e, "size(b.Image)"), [1175., 2050., 3.]);
    assert_eq!(values(&mut e, "strcmp(b.Style,'Extended')"), [1.]);
    close(
        &values(&mut e, "measureIlluminant(b)"),
        &expected("extended", "illuminant"),
        0.005,
        "NumPy illuminant on the enlarged chart",
    );
}

#[test]
fn display_chart_headless_graphics_match_numpy_roi_counts() {
    // Reference counts: the NumPy layout has 60 + 20 + 16 ROIs and four marks.
    let mut e = Engine::default();
    chart(&mut e);
    run(&mut e, "displayChart(c);");
    let f = e.figure.as_ref().unwrap();
    assert_eq!(f.axes.extras.images.len(), 1);
    assert_eq!(f.axes.extras.rectangles.len(), 96);
    assert_eq!(f.axes.extras.texts.len(), 96);
    assert_eq!(f.axes.series.len(), 1);
    assert_eq!(f.axes.series[0].points.len(), 4);
    assert!(!f.hold);
    let labels: Vec<_> = f
        .axes
        .extras
        .texts
        .iter()
        .map(|t| t.string.clone())
        .collect();
    assert_eq!(labels[0], "1");
    assert_eq!(labels[59], "60");
    assert_eq!(labels[60], "1");
    assert_eq!(labels[79], "20");
    assert_eq!(labels[95], "16");
    run(
        &mut e,
        "close all; displayChart(c,'displayEdgeROIs',false,'displayColorROIs',false,'displayRegistrationPoints',false);",
    );
    let f = e.figure.as_ref().unwrap();
    assert_eq!(f.axes.extras.rectangles.len(), 20);
    assert_eq!(f.axes.series.len(), 0);
    run(&mut e, "close all; c.displayChart(displayGrayROIs=false);");
    assert_eq!(e.figure.as_ref().unwrap().axes.extras.rectangles.len(), 76);
    // The excluded edges of the 3:2 chart are not drawn.
    load(&mut e, "A", "enhanced");
    run(
        &mut e,
        &format!(
            "close all; a=esfrChart(A,'RegistrationPoints',{}); displayChart(a,'displayGrayROIs',false,'displayColorROIs',false);",
            points("enhanced")
        ),
    );
    assert_eq!(e.figure.as_ref().unwrap().axes.extras.rectangles.len(), 56);
    assert!(error(&mut e, "displayChart(a,'Parent',gca)").contains("not supported yet"));
    assert!(error(&mut e, "displayChart(a,'displayGrayROIs',2)").contains("0 or 1"));
    run(&mut e, "close all;");
}

#[test]
fn errors_non_chart_images_options_and_read_only_properties() {
    let mut e = Engine::default();
    // Images without a chart.
    for image in [
        "uint8(128*ones(200,300,3))",
        "repmat(linspace(0,1,320),240,1)",
        "repmat(uint8(255*(mod(floor((0:319)/40)+floor((0:239)'/40),2))),[1 1 3])",
    ] {
        let message = error(&mut e, &format!("esfrChart({image});"));
        assert!(
            message.contains("could not detect an eSFR chart; specify RegistrationPoints"),
            "{image}: {message}"
        );
    }
    run(&mut e, "rng(3); N=rand(240,320,3);");
    assert!(error(&mut e, "esfrChart(N);").contains("could not detect"));
    // Inputs and options.
    for (code, part) in [
        ("esfrChart();", "not enough input"),
        (
            "esfrChart(int8(ones(64,64,3)));",
            "class single, double, uint8 or uint16",
        ),
        (
            "esfrChart(ones(64,64,2));",
            "m-by-n-by-3 RGB or m-by-n grayscale",
        ),
        (
            "esfrChart(ones(8,8,3));",
            "m-by-n-by-3 RGB or m-by-n grayscale",
        ),
        (
            "esfrChart(nan(64,64,3),'RegistrationPoints',[20 20;40 20;40 40;20 40]);",
            "finite",
        ),
        ("esfrChart(N,'RegistrationPoints',[1 2 3 4]);", "4-by-2"),
        (
            "esfrChart(N,'RegistrationPoints',[20 20;40 20;40 40;NaN 40]);",
            "finite",
        ),
        (
            "esfrChart(N,'Sensitivity',2);",
            "Sensitivity must be a numeric scalar in [0,1]",
        ),
        ("esfrChart(N,'Sensitivity','a');", "Sensitivity must be"),
        ("esfrChart(N,'Style','WedgeEnhanced');", "not supported yet"),
        ("esfrChart(N,'Style','Classic');", "Style must be"),
        ("esfrChart(N,'CameraParameters',1);", "not supported yet"),
        ("esfrChart(N,'RefinePoints',3);", "0 or 1"),
        (
            "esfrChart(N,'Downsample',true);",
            "unsupported option 'downsample'",
        ),
        ("esfrChart(N,'Style');", "name-value pairs"),
        // Counter-clockwise order, and a chart larger than the image.
        (
            "esfrChart(N,'RegistrationPoints',[100 80;100 160;220 160;220 80]);",
            "top-left, top-right, bottom-right and bottom-left",
        ),
        (
            "esfrChart(N,'RegistrationPoints',[20 20;300 20;300 220;20 220]);",
            "inside the image",
        ),
        ("[a,b]=esfrChart(N);", "too many output arguments"),
        ("measureNoise(N);", "expected an esfrChart object"),
        ("measureNoise(N,[1 1 5 5]);", "not supported yet"),
        ("measureIlluminant(N);", "expected an esfrChart object"),
        ("measureIlluminant();", "not enough input"),
    ] {
        let message = error(&mut e, code);
        assert!(message.contains(part), "{code}: {message}");
    }
    chart(&mut e);
    for (code, part) in [
        ("[a,b]=measureNoise(c);", "too many output arguments"),
        ("[a,b]=measureIlluminant(c);", "too many output arguments"),
        ("measureNoise(c,1,2);", "too many input"),
        ("c.Style='Enhanced';", "read-only"),
        ("c.RegistrationPoints(1,1)=5;", "read-only"),
        ("c.Image=I;", "read-only"),
        ("c.Nope=1;", "unrecognized property 'Nope'"),
        ("c.Nope", "unrecognized property 'Nope'"),
        (
            "s=struct('chart',c); s.chart.Style='Enhanced';",
            "read-only",
        ),
    ] {
        let message = error(&mut e, code);
        assert!(message.contains(part), "{code}: {message}");
    }
    // Value semantics and equality; RefinePoints is accepted.
    run(
        &mut e,
        "d=c; f=esfrChart(I,'RegistrationPoints',P+0.25,'RefinePoints',false);",
    );
    assert_eq!(values(&mut e, "[isequal(c,d) isequal(c,f)]"), [1., 0.]);
    // A colorChecker display is not taken over by the eSFR module.
    assert!(error(&mut e, "displayChart(N);").contains("colorChecker"));
}
