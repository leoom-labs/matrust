//! Numerical source: the NumPy oracle tool/refs/image/image_esfr_sharp.py, an
//! independent implementation of the slanted-edge e-SFR of ISO 12233:2017
//! Annex D (Burns, IS&T PICS 2000; Burns and Williams, Electronic Imaging
//! 2018). Checks that need neither implementation: a Gaussian-blurred edge has
//! the analytic MTF exp(-2 pi^2 sigma^2 f^2) (tolerance 0.01 in SFR up to
//! Nyquist and 1 % in MTF50: the method's own window and binning bias, see the
//! oracle header), and colour planes shifted by known sub-pixel offsets have a
//! chromatic aberration equal to the offset span (tolerance 0.005 pixel).
//! Chart cases read the esfrChart fixtures of tests/image_esfr.rs. Never MATLAB.
use matrust::Engine;
use matrust::engine::Limits;
use serde_json::Value as Json;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}
fn values(e: &mut Engine, code: &str) -> Vec<f64> {
    run(e, &format!("zz__=double({code});"));
    e.variables["zz__"].data().to_vec()
}
fn holds(e: &mut Engine, code: &str) {
    assert_eq!(values(e, code), [1.], "{code}");
}
fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}
fn fixture() -> Json {
    serde_json::from_str(include_str!(
        "fixtures/image/image_esfr_sharp/reference.json"
    ))
    .unwrap()
}
fn layout() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_esfr/reference.json")).unwrap()
}
/// Column-major numbers; JSON null reads as NaN.
fn numbers(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap_or_else(|| panic!("not a list: {v}"))
        .iter()
        .map(|v| v.as_f64().unwrap_or(f64::NAN))
        .collect()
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
fn names(list: &[&str]) -> String {
    format!(
        "{{{}}}",
        list.iter()
            .map(|n| format!("'{n}'"))
            .collect::<Vec<_>>()
            .join(",")
    )
}
/// esfrChart `variable` of a tests/image_esfr fixture with its rendered marks.
fn chart(e: &mut Engine, variable: &str, case: &str, style: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/image/image_esfr")
        .join(format!("{case}.png"));
    let p = numbers(&layout()[case]["points"]);
    run(
        e,
        &format!(
            "I=imread('{}'); P=[{} {};{} {};{} {};{} {}]; {variable}=esfrChart(I,'RegistrationPoints',P,'Style','{style}');",
            path.display(),
            p[0],
            p[4],
            p[1],
            p[5],
            p[2],
            p[6],
            p[3],
            p[7]
        ),
    );
}

// The formula images of the oracle (gaussian_edges, shifted_edges), verbatim.
const GAUSS_V: &str = "[X,Y]=meshgrid(1:120,1:160); t=5*(pi/180); d=(X-60.3)*cos(t)+(Y-80.5)*sin(t); I=cat(3,0.1+0.8*0.5*(1+erf(d/(sqrt(2)*0.9))),0.1+0.8*0.5*(1+erf(d/(sqrt(2)*1.2))),0.1+0.8*0.5*(1+erf(d/(sqrt(2)*1.6))));";
const GAUSS_H: &str = "[X,Y]=meshgrid(1:180,1:140); t=7*(pi/180); d=(Y-70.2)*cos(t)-(X-90)*sin(t); G=0.9-0.7*0.5*(1+erf(d/(sqrt(2)*1.0)));";
const SHIFT_V: &str = "[X,Y]=meshgrid(1:200,1:160); t=5*(pi/180); C=cat(3,0.1+0.8*0.5*(1+erf(((X-60.3-(-0.3))*cos(t)+(Y-80.5)*sin(t))/sqrt(2))),0.1+0.8*0.5*(1+erf(((X-60.3-0)*cos(t)+(Y-80.5)*sin(t))/sqrt(2))),0.1+0.8*0.5*(1+erf(((X-60.3-0.45)*cos(t)+(Y-80.5)*sin(t))/sqrt(2))));";
const SHIFT_H: &str = "[X,Y]=meshgrid(1:180,1:200); t=6*(pi/180); H=cat(3,0.85-0.6*0.5*(1+erf(((Y-70.2-0.25)*cos(t)-(X-90)*sin(t))/(sqrt(2)*1.3))),0.85-0.6*0.5*(1+erf(((Y-70.2-0)*cos(t)-(X-90)*sin(t))/(sqrt(2)*1.3))),0.85-0.6*0.5*(1+erf(((Y-70.2-(-0.6))*cos(t)-(X-90)*sin(t))/(sqrt(2)*1.3))));";

const SHARP_NAMES: [&str; 5] = ["ROI", "slopeAngle", "confidenceFlag", "SFR", "comment"];

#[test]
fn gaussian_edges_match_numpy_oracle_and_analytic_mtf() {
    let mut e = Engine::default();
    let reference = fixture();
    // RGB, near-vertical edge at 5 degrees, sigma 0.9 / 1.2 / 1.6 pixels.
    let want = &reference["gauss_v"];
    run(&mut e, GAUSS_V);
    run(
        &mut e,
        "T=measureSharpness(I,[31 21 59 119],'PercentResponse',[50 10]); S=T.SFR{1};",
    );
    assert_eq!(values(&mut e, "size(T)"), [1., 10.]);
    let mut all = SHARP_NAMES.to_vec();
    all.extend(["MTF50", "MTF50P", "MTF10", "MTF10P", "ROIPositions"]);
    holds(
        &mut e,
        &format!("isequal(T.Properties.VariableNames,{})", names(&all)),
    );
    holds(
        &mut e,
        &format!(
            "isequal(S.Properties.VariableNames,{})",
            names(&["F", "SFR_R", "SFR_G", "SFR_B", "SFR_Y"])
        ),
    );
    let rows = want["rows"].as_f64().unwrap();
    // Documented size: one frequency sample more than the pixels across the
    // edge (a 59-wide rectangle covers 60 columns, as imcrop reads it).
    assert_eq!(rows, 61.);
    assert_eq!(values(&mut e, "size(S)"), [rows, 5.]);
    let f = values(&mut e, "S.F");
    close(&f, &numbers(&want["f"]), 1e-12, "NumPy e-SFR frequencies");
    let sfr = values(&mut e, "[S.SFR_R S.SFR_G S.SFR_B S.SFR_Y]");
    close(&sfr, &numbers(&want["sfr"]), 1e-9, "NumPy e-SFR, RGB edge");
    close(
        &values(&mut e, "T.slopeAngle"),
        &[want["angle"].as_f64().unwrap()],
        1e-10,
        "NumPy edge fit angle",
    );
    // The edge was drawn at exactly 5 degrees.
    assert!((values(&mut e, "T.slopeAngle")[0] - 5.).abs() < 0.01);
    holds(
        &mut e,
        "islogical(T.confidenceFlag) && T.confidenceFlag && isempty(T.comment{1}) && isa(T.comment{1},'double') && iscell(T.SFR)",
    );
    holds(
        &mut e,
        "T.ROI==1 && isequal(T.ROIPositions,[31 21 59 119]) && isequal(size(T.MTF50),[1 4])",
    );
    for (column, key) in [
        ("MTF50", "mtf50"),
        ("MTF50P", "mtf50p"),
        ("MTF10", "mtf10"),
        ("MTF10P", "mtf10p"),
    ] {
        close(
            &values(&mut e, &format!("T.{column}")),
            &numbers(&want[key]),
            1e-9,
            &format!("NumPy {column}"),
        );
    }
    // Analytic Gaussian MTF, per channel and for the luminance mixture.
    let sigma = numbers(&want["sigma"]);
    let gauss = |s: f64, f: f64| (-2. * std::f64::consts::PI.powi(2) * s * s * f * f).exp();
    let n = f.len();
    for (k, &freq) in f.iter().enumerate().filter(|(_, f)| **f <= 0.5) {
        let rgb: Vec<f64> = sigma.iter().map(|&s| gauss(s, freq)).collect();
        let luminance = 0.213 * rgb[0] + 0.715 * rgb[1] + 0.072 * rgb[2];
        for (channel, analytic) in rgb.iter().chain([&luminance]).enumerate() {
            let got = sfr[channel * n + k];
            assert!(
                (got - analytic).abs() <= 1e-2,
                "analytic Gaussian MTF, channel {channel}, f = {freq}: {got} vs {analytic}"
            );
        }
    }
    let mtf50 = values(&mut e, "T.MTF50");
    let mtf10 = values(&mut e, "T.MTF10");
    for (channel, &s) in sigma.iter().enumerate() {
        // exp(-2 pi^2 s^2 f^2) = p  =>  f = sqrt(-ln p / 2) / (pi s)
        let at = |p: f64| (-p.ln() / 2.).sqrt() / (std::f64::consts::PI * s);
        assert!(
            (mtf50[channel] / at(0.5) - 1.).abs() < 1e-2,
            "analytic MTF50, sigma {s}: {} vs {}",
            mtf50[channel],
            at(0.5)
        );
        assert!(
            (mtf10[channel] / at(0.1) - 1.).abs() < 2e-2,
            "analytic MTF10, sigma {s}: {} vs {}",
            mtf10[channel],
            at(0.1)
        );
    }
    // The SFR does not depend on the intensity scale or class (quantisation only).
    run(
        &mut e,
        "U=uint16(I*65535); Tu=measureSharpness(U,[31 21 59 119]); B=uint8(I*255); Tb=measureSharpness(B,[31 21 59 119]); Ts=measureSharpness(single(I),[31 21 59 119]);",
    );
    close(
        &values(&mut e, "Tu.MTF50"),
        &mtf50,
        1e-4,
        "uint16 image against the double image",
    );
    close(
        &values(&mut e, "Tb.MTF50"),
        &mtf50,
        2e-2,
        "uint8 image against the double image",
    );
    close(
        &values(&mut e, "Ts.MTF50"),
        &mtf50,
        1e-5,
        "single image against the double image",
    );
    holds(
        &mut e,
        "isequal(Tu.Properties.VariableNames(6:8),{'MTF50','MTF50P','ROIPositions'}) && Tu.confidenceFlag",
    );
    // Several rectangles: one row each, in the order given.
    run(
        &mut e,
        "T2=measureSharpness(I,[31 21 59 119;36.4 30.2 48.7 99.9]);",
    );
    holds(
        &mut e,
        "isequal(size(T2),[2 8]) && isequal(T2.ROI,[1;2]) && isequal(T2.ROIPositions,[31 21 59 119;36.4 30.2 48.7 99.9]) && isequal(size(T2.MTF50),[2 4])",
    );
    // 36.4 .. 85.1 covers columns 36..85: 50 pixels, 51 frequency samples.
    assert_eq!(values(&mut e, "height(T2.SFR{2})"), [51.]);
    let second = values(&mut e, "T2.MTF50(2,:)");
    for (channel, &s) in sigma.iter().enumerate() {
        let analytic = (2f64.ln() / 2.).sqrt() / (std::f64::consts::PI * s);
        assert!(
            (second[channel] / analytic - 1.).abs() < 1.5e-2,
            "analytic MTF50 on a narrower rectangle, sigma {s}"
        );
    }

    // Grayscale, near-horizontal falling edge at 7 degrees, sigma 1.
    let want = &reference["gauss_h"];
    run(&mut e, GAUSS_H);
    run(
        &mut e,
        "[Tg,Ag]=measureSharpness(G,[16 41 149 59],'PercentResponse',[50 10]); Sg=Tg.SFR{1};",
    );
    assert_eq!(values(&mut e, "size(Tg)"), [1., 10.]);
    holds(
        &mut e,
        "isequal(Sg.Properties.VariableNames,{'F','SFR_I'}) && isequal(size(Tg.MTF50),[1 1]) && Tg.confidenceFlag",
    );
    let f = values(&mut e, "Sg.F");
    close(
        &f,
        &numbers(&want["f"]),
        1e-12,
        "NumPy frequencies, grayscale",
    );
    let sfr = values(&mut e, "Sg.SFR_I");
    close(
        &sfr,
        &numbers(&want["sfr"]),
        1e-9,
        "NumPy e-SFR, grayscale edge",
    );
    for (k, &freq) in f.iter().enumerate().filter(|(_, f)| **f <= 0.5) {
        assert!(
            (sfr[k] - gauss(1., freq)).abs() <= 1e-2,
            "analytic Gaussian MTF, grayscale, f = {freq}"
        );
    }
    close(
        &values(
            &mut e,
            "[Tg.slopeAngle Tg.MTF50 Tg.MTF50P Tg.MTF10 Tg.MTF10P]",
        ),
        &[
            want["angle"].as_f64().unwrap(),
            numbers(&want["mtf50"])[0],
            numbers(&want["mtf50p"])[0],
            numbers(&want["mtf10"])[0],
            numbers(&want["mtf10p"])[0],
        ],
        1e-9,
        "NumPy angle and MTFs, grayscale edge",
    );
    assert!((values(&mut e, "Tg.slopeAngle")[0] - 7.).abs() < 0.01);
    let analytic = (2f64.ln() / 2.).sqrt() / std::f64::consts::PI;
    assert!((values(&mut e, "Tg.MTF50")[0] / analytic - 1.).abs() < 1e-2);
    // One ROI: the average is that ROI, labelled with its orientation.
    run(&mut e, "Sa=Ag.SFR{1};");
    holds(
        &mut e,
        "isequal(size(Ag),[1 6]) && isstring(Ag.Orientation) && Ag.Orientation==\"horizontal\" && isequal(Sa,Sg) && isequal(Ag.MTF50,Tg.MTF50) && isequal(Ag.MTF10P,Tg.MTF10P)",
    );
    holds(
        &mut e,
        &format!(
            "isequal(Ag.Properties.VariableNames,{})",
            names(&["Orientation", "SFR", "MTF50", "MTF50P", "MTF10", "MTF10P"])
        ),
    );
}

#[test]
fn chart_sharpness_and_average_tables_match_numpy_oracle() {
    let mut e = Engine::default();
    let reference = fixture();
    let want = &reference["extended"];
    chart(&mut e, "c", "extended", "Extended");
    run(
        &mut e,
        "[T,A]=measureSharpness(c,'PercentResponse',[70 30]);",
    );
    assert_eq!(values(&mut e, "size(T)"), [60., 9.]);
    let mut all = SHARP_NAMES.to_vec();
    all.extend(["MTF70", "MTF70P", "MTF30", "MTF30P"]);
    holds(
        &mut e,
        &format!("isequal(T.Properties.VariableNames,{})", names(&all)),
    );
    close(
        &values(&mut e, "T.ROI"),
        &numbers(&want["roi"]),
        0.,
        "edge ROI numbers",
    );
    close(
        &values(&mut e, "T.slopeAngle"),
        &numbers(&want["angle"]),
        1e-9,
        "NumPy edge fit angles of the chart",
    );
    let flags: Vec<f64> = want["flag"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| f64::from(u8::from(v.as_bool().unwrap())))
        .collect();
    assert_eq!(values(&mut e, "T.confidenceFlag"), flags);
    run(
        &mut e,
        "h=zeros(60,1); quiet=true; for k=1:60, h(k)=height(T.SFR{k}); quiet=quiet && isempty(T.comment{k}); end",
    );
    close(
        &values(&mut e, "h"),
        &numbers(&want["rows"]),
        0.,
        "frequency samples per ROI",
    );
    holds(&mut e, "quiet && isequal(size(T.MTF70),[60 4])");
    for (column, key) in [
        ("MTF70", "mtf70"),
        ("MTF70P", "mtf70p"),
        ("MTF30", "mtf30"),
        ("MTF30P", "mtf30p"),
    ] {
        close(
            &values(&mut e, &format!("T.{column}")),
            &numbers(&want[key]),
            1e-8,
            &format!("NumPy {column} of the 60 chart edges"),
        );
    }
    // Full curves of a vertical (25) and a horizontal (26) edge.
    for k in [25, 26] {
        let roi = &want[format!("roi{k}")];
        run(&mut e, &format!("S=T.SFR{{{k}}};"));
        close(
            &values(&mut e, "[S.F S.SFR_R S.SFR_G S.SFR_B S.SFR_Y]"),
            &[numbers(&roi["f"]), numbers(&roi["sfr"])].concat(),
            1e-9,
            &format!("NumPy e-SFR of chart ROI {k}"),
        );
    }
    // Averages: vertical edges first, then horizontal; mixed ROI sizes are
    // resampled onto one frequency vector.
    assert_eq!(values(&mut e, "size(A)"), [2., 6.]);
    holds(
        &mut e,
        &format!(
            "isequal(A.Properties.VariableNames,{}) && isequal(A.Orientation,[\"vertical\";\"horizontal\"])",
            names(&["Orientation", "SFR", "MTF70", "MTF70P", "MTF30", "MTF30P"])
        ),
    );
    for (row, label) in [(1, "vertical"), (2, "horizontal")] {
        let mean = &want[label];
        assert_eq!(mean["count"].as_f64().unwrap(), 30.);
        run(&mut e, &format!("S=A.SFR{{{row}}};"));
        close(
            &values(&mut e, "[S.F S.SFR_R S.SFR_G S.SFR_B S.SFR_Y]"),
            &[numbers(&mean["f"]), numbers(&mean["sfr"])].concat(),
            1e-9,
            &format!("NumPy mean e-SFR, {label} edges"),
        );
        for (column, key) in [
            ("MTF70", "mtf70"),
            ("MTF70P", "mtf70p"),
            ("MTF30", "mtf30"),
            ("MTF30P", "mtf30p"),
        ] {
            close(
                &values(&mut e, &format!("A.{column}({row},:)")),
                &numbers(&mean[key]),
                1e-9,
                &format!("NumPy mean {column}, {label} edges"),
            );
        }
    }
    // The rendered edges are the pixel aperture: MTF70 near sinc^-1(0.7) = 0.44.
    holds(&mut e, "all(abs(A.MTF70(:)-0.45)<0.05)");

    // ROIIndex (name=value form), the intersection with ROIOrientation, defaults.
    run(
        &mut e,
        "[Ts,As]=measureSharpness(c,ROIIndex=25:28,PercentResponse=[70 30]);",
    );
    holds(
        &mut e,
        "isequal(size(Ts),[4 9]) && isequal(Ts.ROI,(25:28)') && isequal(Ts.MTF70,T.MTF70(25:28,:)) && isequal(Ts.slopeAngle,T.slopeAngle(25:28)) && isequal(Ts.SFR{2},T.SFR{26})",
    );
    for (row, label) in [(1, "subset_vertical"), (2, "subset_horizontal")] {
        let mean = &want[label];
        run(&mut e, &format!("S=As.SFR{{{row}}};"));
        close(
            &values(&mut e, "[S.F S.SFR_R S.SFR_G S.SFR_B S.SFR_Y]"),
            &[numbers(&mean["f"]), numbers(&mean["sfr"])].concat(),
            1e-9,
            &format!("NumPy mean e-SFR of ROIs 25:28, {label}"),
        );
        close(
            &values(&mut e, &format!("As.MTF70({row},:)")),
            &numbers(&mean["mtf70"]),
            1e-9,
            &format!("NumPy mean MTF70 of ROIs 25:28, {label}"),
        );
    }
    run(
        &mut e,
        "Tv=measureSharpness(c,'ROIOrientation','vertical'); Th=measureSharpness(c,'ROIOrientation',\"horizontal\",'ROIIndex',[26 25 26 3 4]); [T1,A1]=measureSharpness(c,'ROIIndex',uint8(26)); S1=A1.SFR{1};",
    );
    holds(
        &mut e,
        "isequal(Tv.ROI,(1:2:59)') && isequal(Th.ROI,[4;26]) && isequal(Tv.MTF50(13,:),measureSharpness(c,'ROIIndex',25).MTF50)",
    );
    holds(
        &mut e,
        "isequal(T1.Properties.VariableNames(6:7),{'MTF50','MTF50P'}) && isequal(size(T1),[1 7]) && isequal(size(A1),[1 4]) && A1.Orientation==\"horizontal\" && isequal(S1,T1.SFR{1}) && isequal(A1.MTF50,T1.MTF50)",
    );
    // One output does not need the second.
    holds(
        &mut e,
        "isequal(measureSharpness(c,'ROIIndex',26).MTF50P,T1.MTF50P)",
    );

    // Enhanced style: the four clipped corner edges have no ROI and no row.
    let want = &reference["enhanced"];
    chart(&mut e, "ce", "enhanced", "Enhanced");
    run(
        &mut e,
        "[Te,Ae]=measureSharpness(ce,'PercentResponse',[70 30]); [Tz,Az]=measureSharpness(ce,'ROIIndex',[1 19 41 59]);",
    );
    assert_eq!(values(&mut e, "size(Te)"), [56., 9.]);
    close(
        &values(&mut e, "Te.ROI"),
        &numbers(&want["roi"]),
        0.,
        "Enhanced edge ROI numbers",
    );
    holds(&mut e, "~any(ismember([1 19 41 59],Te.ROI))");
    close(
        &values(&mut e, "Te.MTF70"),
        &numbers(&want["mtf70"]),
        1e-8,
        "NumPy MTF70 of the Enhanced chart",
    );
    close(
        &values(&mut e, "Te.MTF30P"),
        &numbers(&want["mtf30p"]),
        1e-8,
        "NumPy MTF30P of the Enhanced chart",
    );
    // Row 1 = the 26 vertical edges, row 2 = the 30 horizontal ones.
    close(
        &values(&mut e, "Ae.MTF30'"),
        &[
            numbers(&want["vertical"]["mtf30"]),
            numbers(&want["horizontal"]["mtf30"]),
        ]
        .concat(),
        1e-9,
        "NumPy mean MTF30 of the Enhanced chart",
    );
    assert_eq!(want["vertical"]["count"].as_f64().unwrap(), 26.);
    holds(
        &mut e,
        "isequal(size(Tz),[0 7]) && isequal(size(Az),[0 4]) && isequal(size(Tz.MTF50),[0 4])",
    );
}

#[test]
fn chromatic_aberration_known_offsets_and_numpy_oracle() {
    let mut e = Engine::default();
    let reference = fixture();
    // Planes shifted by -0.3, 0 and +0.45 pixel across a vertical edge.
    let want = &reference["shift_v"];
    run(&mut e, SHIFT_V);
    run(
        &mut e,
        "T=measureChromaticAberration(C,[31 21 59 119]); P=T.edgeProfile{1}; N=T.normalizedEdgeProfile{1};",
    );
    assert_eq!(values(&mut e, "size(T)"), [1., 6.]);
    holds(
        &mut e,
        &format!(
            "isequal(T.Properties.VariableNames,{})",
            names(&[
                "ROI",
                "aberration",
                "percentAberration",
                "edgeProfile",
                "normalizedEdgeProfile",
                "ROIPositions"
            ])
        ),
    );
    holds(
        &mut e,
        &format!(
            "isequal(P.Properties.VariableNames,{}) && isequal(N.Properties.VariableNames,{})",
            names(&[
                "edgeProfile_R",
                "edgeProfile_G",
                "edgeProfile_B",
                "edgeProfile_Y"
            ]),
            names(&[
                "normalizedEdgeProfile_R",
                "normalizedEdgeProfile_G",
                "normalizedEdgeProfile_B",
                "normalizedEdgeProfile_Y"
            ])
        ),
    );
    let samples = want["samples"].as_f64().unwrap();
    // Documented: about four samples per pixel across the edge (60 columns).
    assert_eq!(samples, 240.);
    assert_eq!(
        values(&mut e, "[size(P) size(N)]"),
        [samples, 4., samples, 4.]
    );
    let known = want["known"].as_f64().unwrap();
    assert_eq!(known, 0.75);
    let got = values(&mut e, "[T.aberration T.percentAberration]");
    assert!(
        (got[0] - known).abs() < 5e-3,
        "known offset span {known}: {}",
        got[0]
    );
    close(
        &got,
        &[
            want["aberration"].as_f64().unwrap(),
            want["percent"].as_f64().unwrap(),
        ],
        1e-9,
        "NumPy aberration area and percentage",
    );
    // ROI centre (60.5, 80.5), image centre (100.5, 80.5): 40 pixels.
    assert_eq!(want["distance"].as_f64().unwrap(), 40.);
    assert!((got[1] - 100. * got[0] / 40.).abs() < 1e-12);
    close(
        &values(
            &mut e,
            "[P.edgeProfile_R P.edgeProfile_G P.edgeProfile_B P.edgeProfile_Y]",
        ),
        &numbers(&want["profile"]),
        1e-10,
        "NumPy oversampled edge profiles",
    );
    close(
        &values(
            &mut e,
            "[N.normalizedEdgeProfile_R N.normalizedEdgeProfile_G N.normalizedEdgeProfile_B N.normalizedEdgeProfile_Y]",
        ),
        &numbers(&want["normalized"]),
        1e-10,
        "NumPy normalised edge profiles",
    );
    // Normalised from 0 at the front to 1 at the tail; profiles keep the levels.
    holds(
        &mut e,
        "abs(N.normalizedEdgeProfile_G(1))<1e-6 && abs(N.normalizedEdgeProfile_G(end)-1)<1e-6 && abs(P.edgeProfile_Y(1)-0.1)<1e-6 && abs(P.edgeProfile_Y(end)-0.9)<1e-6",
    );
    holds(&mut e, "T.ROI==1 && isequal(T.ROIPositions,[31 21 59 119])");

    // Horizontal falling edge, offsets 0.25, 0 and -0.6 pixel, sigma 1.3.
    let want = &reference["shift_h"];
    run(&mut e, SHIFT_H);
    run(
        &mut e,
        "Th=measureChromaticAberration(H,[16 41 149 59]); Nh=Th.normalizedEdgeProfile{1};",
    );
    let known = want["known"].as_f64().unwrap();
    assert_eq!(known, 0.85);
    let got = values(&mut e, "[Th.aberration Th.percentAberration]");
    assert!(
        (got[0] - known).abs() < 5e-3,
        "known offset span {known}: {}",
        got[0]
    );
    close(
        &got,
        &[
            want["aberration"].as_f64().unwrap(),
            want["percent"].as_f64().unwrap(),
        ],
        1e-9,
        "NumPy aberration, horizontal edge",
    );
    // A falling edge is still normalised from 0 (front) to 1 (tail).
    holds(
        &mut e,
        "height(Nh)==240 && abs(Nh.normalizedEdgeProfile_Y(1))<1e-6 && abs(Nh.normalizedEdgeProfile_Y(end)-1)<1e-6",
    );
    // Two rectangles of one image; integer classes give the same area.
    run(
        &mut e,
        "T2=measureChromaticAberration(uint16(C*65535),[31 21 59 119;41 31 39 99]);",
    );
    holds(
        &mut e,
        "isequal(size(T2),[2 6]) && isequal(T2.ROI,[1;2]) && all(abs(T2.aberration-0.75)<5e-3) && height(T2.edgeProfile{2})==160",
    );

    // Chart form: the fixture is neutral gray, so no aberration at all.
    let want = &reference["extended"];
    chart(&mut e, "c", "extended", "Extended");
    run(&mut e, "Tc=measureChromaticAberration(c);");
    assert_eq!(values(&mut e, "size(Tc)"), [60., 5.]);
    holds(
        &mut e,
        &format!(
            "isequal(Tc.Properties.VariableNames,{}) && isequal(Tc.ROI,(1:60)')",
            names(&[
                "ROI",
                "aberration",
                "percentAberration",
                "edgeProfile",
                "normalizedEdgeProfile"
            ])
        ),
    );
    close(
        &values(&mut e, "Tc.aberration"),
        &numbers(&want["aberration"]),
        1e-12,
        "NumPy aberration of the gray chart",
    );
    holds(
        &mut e,
        "all(Tc.aberration==0) && all(Tc.percentAberration==0)",
    );
    for k in [25, 26] {
        let roi = &want[format!("roi{k}")];
        run(
            &mut e,
            &format!("P=Tc.edgeProfile{{{k}}}; N=Tc.normalizedEdgeProfile{{{k}}};"),
        );
        close(
            &values(
                &mut e,
                "[P.edgeProfile_R P.edgeProfile_G P.edgeProfile_B P.edgeProfile_Y]",
            ),
            &numbers(&roi["profile"]),
            1e-10,
            &format!("NumPy edge profiles of chart ROI {k}"),
        );
        close(
            &values(
                &mut e,
                "[N.normalizedEdgeProfile_R N.normalizedEdgeProfile_G N.normalizedEdgeProfile_B N.normalizedEdgeProfile_Y]",
            ),
            &numbers(&roi["normalized"]),
            1e-10,
            &format!("NumPy normalised profiles of chart ROI {k}"),
        );
    }
    // Blue plane moved one column: 1 pixel across the vertical edges and
    // tan(angle) across the horizontal ones.
    run(
        &mut e,
        "J=I; J(:,2:end,3)=I(:,1:end-1,3); cm=esfrChart(J,'RegistrationPoints',c.RegistrationPoints,'Style','Extended'); Tm=measureChromaticAberration(cm); Ta=measureSharpness(cm);",
    );
    close(
        &values(&mut e, "Tm.aberration"),
        &numbers(&want["moved"]["aberration"]),
        1e-9,
        "NumPy aberration, blue plane moved one column",
    );
    close(
        &values(&mut e, "Tm.percentAberration"),
        &numbers(&want["moved"]["percent"]),
        1e-9,
        "NumPy percent aberration, blue plane moved one column",
    );
    holds(
        &mut e,
        "all(abs(Tm.aberration(1:2:end)-1)<0.02) && all(abs(Tm.aberration(2:2:end)./tand(Ta.slopeAngle(2:2:end))-1)<0.05)",
    );
    // ROIIndex and ROIOrientation select rows as for measureSharpness.
    run(
        &mut e,
        "Ts=measureChromaticAberration(cm,ROIIndex=[4 3 60],ROIOrientation=\"vertical\");",
    );
    holds(
        &mut e,
        "isequal(Ts.ROI,3) && isequal(Ts.aberration,Tm.aberration(3)) && isequal(Ts.edgeProfile{1},Tm.edgeProfile{3})",
    );
    chart(&mut e, "ce", "enhanced", "Enhanced");
    holds(
        &mut e,
        "isequal(size(measureChromaticAberration(ce)),[56 5]) && isequal(size(measureChromaticAberration(ce,'ROIIndex',1)),[0 5])",
    );
}

#[test]
fn confidence_flags_degenerate_edges_and_rectangles() {
    let mut e = Engine::default();
    run(&mut e, GAUSS_V);
    // A straight edge: slope 0 is outside the documented 3.5 .. 15 degrees.
    run(
        &mut e,
        "Z=repmat([0.1*ones(1,20) 0.9*ones(1,20)],60,1); T=measureSharpness(Z,[1 1 39 59]);",
    );
    holds(
        &mut e,
        "T.slopeAngle<1e-9 && ~T.confidenceFlag && strcmp(T.comment{1},'Slope angle is outside the range of 3.5 to 15 degrees.') && all(isfinite(T.SFR{1}.SFR_I))",
    );
    // 20 degrees is too steep, a 0.5 / 0.6 edge has 9 % contrast, and both.
    run(
        &mut e,
        "[X,Y]=meshgrid(1:120,1:160); steep=0.1+0.4*(1+erf(((X-60.3)*cosd(20)+(Y-80.5)*sind(20))/sqrt(2))); Ts=measureSharpness(steep,[11 21 99 119]); faint=0.5+0.05*(1+erf(((X-60.3)*cosd(5)+(Y-80.5)*sind(5))/sqrt(2))); Tf=measureSharpness(faint,[31 21 59 119]); Tb=measureSharpness(0.5+Z/8,[1 1 39 59]);",
    );
    holds(
        &mut e,
        "abs(Ts.slopeAngle-20)<0.05 && ~Ts.confidenceFlag && strcmp(Ts.comment{1},'Slope angle is outside the range of 3.5 to 15 degrees.')",
    );
    holds(
        &mut e,
        "abs(Tf.slopeAngle-5)<0.01 && ~Tf.confidenceFlag && strcmp(Tf.comment{1},'Contrast within the ROI is less than 20%.') && abs(Tf.MTF50-0.1874)<2e-3",
    );
    holds(
        &mut e,
        "~Tb.confidenceFlag && strcmp(Tb.comment{1},'Slope angle is outside the range of 3.5 to 15 degrees. Contrast within the ROI is less than 20%.')",
    );
    // No edge at all: NaN measurements, flagged and explained, never an error.
    run(
        &mut e,
        "[Tn,An]=measureSharpness(ones(40,50,3),[5 5 30 20]); Sn=Tn.SFR{1}; W=I; W(60,70,2)=NaN; Tw=measureSharpness(W,[31 21 59 119]);",
    );
    holds(
        &mut e,
        "isnan(Tn.slopeAngle) && ~Tn.confidenceFlag && strcmp(Tn.comment{1},'No edge was found in the ROI.') && all(isnan(Tn.MTF50)) && all(isnan(Sn.SFR_Y)) && isequal(size(Sn),[22 5]) && all(isnan(An.MTF50))",
    );
    holds(
        &mut e,
        "~Tw.confidenceFlag && isnan(Tw.MTF50(2)) && isnan(Tw.MTF50(4))",
    );
    run(
        &mut e,
        "Cn=measureChromaticAberration(ones(40,50,3),[5 5 30 20]);",
    );
    holds(
        &mut e,
        "isnan(Cn.aberration) && isnan(Cn.percentAberration) && isequal(size(Cn.edgeProfile{1}),[84 4])",
    );
    // One flat channel (a red edge): that channel alone has no response.
    run(
        &mut e,
        "R=I; R(:,:,3)=0.2; Tr=measureSharpness(R,[31 21 59 119]);",
    );
    holds(
        &mut e,
        "Tr.confidenceFlag && isnan(Tr.MTF50(3)) && all(isfinite(Tr.MTF50([1 2 4])))",
    );
    // A square rectangle takes its orientation from the pixels; a wide or tall
    // one from its shape, as documented.
    run(
        &mut e,
        "[Tq,Aq]=measureSharpness(I,[31 51 59 59]); It=permute(I,[2 1 3]); [Tt,At]=measureSharpness(It,[51 31 59 59]); [Tl,Al]=measureSharpness(It,[21 31 119 59]);",
    );
    holds(
        &mut e,
        "Aq.Orientation==\"vertical\" && At.Orientation==\"horizontal\" && Al.Orientation==\"horizontal\" && abs(Tq.slopeAngle-5)<0.02 && abs(Tt.slopeAngle-5)<0.02",
    );
    // The transposed image gives the transposed measurement exactly.
    holds(
        &mut e,
        "isequal(Tl.MTF50,measureSharpness(I,[31 21 59 119]).MTF50) && isequal(Tl.SFR{1},measureSharpness(I,[31 21 59 119]).SFR{1})",
    );
    // Rectangles are clipped to the image; fractional corners round to pixels.
    run(
        &mut e,
        "Tc=measureSharpness(I,[-20 -20 200 300]); Tr=measureSharpness(I,[30.6 20.5 59.2 119.4]);",
    );
    holds(
        &mut e,
        "height(Tc.SFR{1})==121 && isequal(Tc.ROIPositions,[-20 -20 200 300]) && isequal(Tr.MTF50,measureSharpness(I,[31 21 59 119]).MTF50)",
    );
    // An empty list of rectangles gives empty tables.
    run(
        &mut e,
        "[T0,A0]=measureSharpness(I,zeros(0,4)); C0=measureChromaticAberration(I,zeros(0,4));",
    );
    holds(
        &mut e,
        "isequal(size(T0),[0 8]) && isequal(size(A0),[0 4]) && isequal(size(C0),[0 6])",
    );
}

#[test]
fn validation_errors_and_help_examples() {
    let mut e = Engine::default();
    run(&mut e, GAUSS_V);
    run(&mut e, "G=I(:,:,2); roi=[31 21 59 119];");
    chart(&mut e, "c", "extended", "Extended");
    for (code, text) in [
        ("measureSharpness()", "not enough input arguments"),
        ("measureChromaticAberration()", "not enough input arguments"),
        (
            "measureSharpness(G)",
            "expected an esfrChart object, or an image",
        ),
        ("measureSharpness(G,[1 2 3])", "n-by-4 numeric matrix"),
        ("measureSharpness(G,'abcd')", "n-by-4 numeric matrix"),
        ("measureSharpness(G,ones(2,4,2))", "n-by-4 numeric matrix"),
        ("measureSharpness(G,{roi})", "n-by-4 numeric matrix"),
        (
            "measureSharpness(G,[10 10 3 30])",
            "row 1 of roiPositions covers fewer than 5-by-5 pixels",
        ),
        (
            "measureSharpness(G,[roi;500 500 30 30])",
            "row 2 of roiPositions covers fewer than 5-by-5 pixels",
        ),
        (
            "measureSharpness(G,[10 10 0 30])",
            "positive Width and Height",
        ),
        ("measureSharpness(G,[10 10 NaN 30])", "must be finite"),
        ("measureSharpness(G,[10 Inf 20 30])", "must be finite"),
        ("measureSharpness(G,zeros(4097,4))", "at most 4096 ROIs"),
        (
            "measureSharpness(true(40),[1 1 30 20])",
            "real numeric m-by-n-by-3 RGB or m-by-n grayscale",
        ),
        (
            "measureSharpness({G},roi)",
            "real numeric m-by-n-by-3 RGB or m-by-n grayscale",
        ),
        (
            "measureSharpness(ones(40,40,2),roi)",
            "real numeric m-by-n-by-3 RGB or m-by-n grayscale",
        ),
        (
            "measureSharpness(ones(40,40,3,2),roi)",
            "real numeric m-by-n-by-3 RGB or m-by-n grayscale",
        ),
        ("measureSharpness(ones(4,40),roi)", "at least 5-by-5 pixels"),
        ("measureSharpness(G+1i,roi)", "real numeric"),
        (
            "measureChromaticAberration(G,roi)",
            "real numeric m-by-n-by-3 RGB array",
        ),
        (
            "measureChromaticAberration(I)",
            "expected an esfrChart object, or an image",
        ),
        (
            "measureSharpness(G,roi,'ROIIndex',1)",
            "only with an esfrChart object",
        ),
        (
            "measureSharpness(G,roi,'ROIOrientation','vertical')",
            "only with an esfrChart object",
        ),
        (
            "measureChromaticAberration(I,roi,'ROIIndex',1)",
            "only with an esfrChart object",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse',0)",
            "integers in the range [1, 100]",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse',101)",
            "integers in the range [1, 100]",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse',50.5)",
            "integers in the range [1, 100]",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse',[])",
            "integers in the range [1, 100]",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse','50')",
            "integers in the range [1, 100]",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse',[50 60;70 80])",
            "integers in the range [1, 100]",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse',NaN)",
            "integers in the range [1, 100]",
        ),
        (
            "measureSharpness(G,roi,'PercentResponse',[50 30 50])",
            "PercentResponse values must be unique",
        ),
        (
            "measureSharpness(c,'ROIIndex',61)",
            "integers between 1 and 60",
        ),
        (
            "measureSharpness(c,'ROIIndex',0)",
            "integers between 1 and 60",
        ),
        (
            "measureSharpness(c,'ROIIndex',2.5)",
            "integers between 1 and 60",
        ),
        (
            "measureSharpness(c,'ROIIndex',[])",
            "integers between 1 and 60",
        ),
        (
            "measureSharpness(c,'ROIIndex','a')",
            "integers between 1 and 60",
        ),
        (
            "measureChromaticAberration(c,'ROIIndex',-1)",
            "integers between 1 and 60",
        ),
        (
            "measureSharpness(c,'ROIOrientation','diagonal')",
            "must be 'both', 'vertical' or 'horizontal'",
        ),
        (
            "measureSharpness(c,'ROIOrientation',5)",
            "must be 'both', 'vertical' or 'horizontal'",
        ),
        (
            "measureChromaticAberration(c,'ROIOrientation','up')",
            "must be 'both', 'vertical' or 'horizontal'",
        ),
        ("measureSharpness(c,'Nope',1)", "unsupported option 'nope'"),
        (
            "measureChromaticAberration(c,'PercentResponse',50)",
            "unsupported option 'percentresponse'",
        ),
        (
            "measureSharpness(c,'ROIIndex')",
            "expected name-value pairs",
        ),
        ("measureSharpness(c,roi)", "expected name-value pairs"),
        ("measureSharpness(G,roi,50)", "expected name-value pairs"),
        ("[a,b,d]=measureSharpness(c)", "too many output arguments"),
        (
            "[a,b]=measureChromaticAberration(c)",
            "too many output arguments",
        ),
    ] {
        let message = error(&mut e, code);
        assert!(message.contains(text), "{code}: {message}");
    }
    // Option names are case-insensitive; 'both' is the default orientation.
    holds(
        &mut e,
        "isequal(measureSharpness(c,'roiindex',25:26,'roiorientation','BOTH','percentresponse',int8(40)).MTF40,measureSharpness(c,'ROIIndex',25:26,'PercentResponse',40).MTF40)",
    );
    // Every example of the two help pages runs and gives the value it states.
    for name in ["measureSharpness", "measureChromaticAberration"] {
        let page = e
            .execute(&format!("help {name}"))
            .unwrap()
            .output
            .join("\n");
        let examples: Vec<&str> = page
            .lines()
            .filter_map(|l| l.strip_prefix("Example: "))
            .collect();
        assert!(examples.len() >= 2, "{name}: {page}");
        for example in examples {
            let (code, comment) = example
                .rsplit_once("   % ")
                .unwrap_or_else(|| panic!("{name}: example without an output comment"));
            let stated: Vec<f64> = comment
                .trim()
                .trim_matches(['[', ']'])
                .split_whitespace()
                .map(|v| v.parse().unwrap_or_else(|_| panic!("{name}: {comment}")))
                .collect();
            let mut fresh = Engine::default();
            run(&mut fresh, code.trim());
            close(&values(&mut fresh, "ans"), &stated, 1e-9, example);
        }
    }
}

#[test]
fn workspace_preflight_includes_profiles_fft_and_retained_tables() {
    // Clipping leaves only five scan lines but a long oversampled profile.
    // Both power-of-two and prime pixel counts exercise FFT planning bounds.
    // Each old pixel-only / retained-table check fits these small budgets on
    // its own; the simultaneous working arrays do not. No numerical oracle is
    // needed for budget admission; first prove the same call is valid normally.
    for npix in [256, 257] {
        for (name, image, budget) in [
            ("measureSharpness", "L", 64 * 1024),
            ("measureChromaticAberration", "C", 144 * 1024),
        ] {
            let mut e = Engine::default();
            run(
                &mut e,
                &format!(
                    "L=0.1+0.4*(1+erf((repmat((1:{npix})',1,5)-128.3+repmat(0.1*(1:5),{npix},1))/sqrt(2))); C=cat(3,L,L,L); R=17;"
                ),
            );
            let call = format!("{name}({image},[1 1 {} {}])", 2 * npix, npix - 1);
            run(&mut e, &format!("T={call};"));
            holds(
                &mut e,
                if name == "measureSharpness" {
                    "isfinite(T.MTF50)"
                } else {
                    "T.aberration==0"
                },
            );
            run(&mut e, "clear T;");
            e.limits_set(Limits {
                memory_bytes: budget,
                ..Limits::default()
            });
            let message = error(&mut e, &format!("R={call};"));
            assert!(
                message.contains(&format!("{name}: workspace exceeds"))
                    && message.contains(&format!("{budget} byte memory budget")),
                "{name}, {npix} pixels: {message}"
            );
            e.limits_set(Limits::default());
            assert_eq!(values(&mut e, "R"), [17.]);
        }
    }
}

#[test]
fn rgb_images_through_function_handles_match_direct_calls() {
    let mut e = Engine::default();
    run(&mut e, GAUSS_V);
    run(
        &mut e,
        "roi=[31 21 59 119]; [T,A]=measureSharpness(I,roi); f=@measureSharpness; Th=f(I,roi); [Th2,Ah]=f(I,roi); C=measureChromaticAberration(I,roi); g=@measureChromaticAberration; Ch=g(I,roi);",
    );
    holds(
        &mut e,
        "isequal(T,Th) && isequal(T,Th2) && isequal(A,Ah) && isequal(C,Ch)",
    );
}

#[test]
fn esfr_sharp_cancellation() {
    // Six 1600 x 2400 rectangles on a straight edge: the uncancelled call runs
    // several hundred milliseconds (printed; see the task notes), far above the
    // 100 ms a cancel test needs, and stays inside the 256 MiB test budget
    // because each rectangle is released before the next one is read.
    let mut e = Engine::default();
    run(
        &mut e,
        "L=uint8(repmat(128+100*erf(((1:1600)-800.3)/2),2400,1)); roi=repmat([1 1 1599 2399],6,1);",
    );
    let begin = Instant::now();
    run(&mut e, "T=measureSharpness(L,roi);");
    eprintln!(
        "measureSharpness, 6 x (1600 x 2400) uint8 rectangles, uncancelled: {:?}",
        begin.elapsed()
    );
    holds(
        &mut e,
        "isequal(size(T),[6 8]) && height(T.SFR{6})==1601 && all(T.slopeAngle<1e-9) && all(isfinite(T.MTF50))",
    );
    run(&mut e, "C=cat(3,L,L,L);");
    for code in [
        "T=measureSharpness(L,roi);",
        "[T,A]=measureSharpness(C,roi);",
        "T=measureChromaticAberration(C,roi);",
    ] {
        let cancel = e.cancellation();
        let timer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            cancel.store(true, Ordering::Relaxed);
        });
        let begin = Instant::now();
        let outcome = e.execute(code);
        let elapsed = begin.elapsed();
        timer.join().unwrap();
        e.cancellation().store(false, Ordering::Relaxed);
        let message = match outcome {
            Ok(_) => panic!("{code}: finished in {elapsed:?} before the 20 ms cancel"),
            Err(err) => err.to_string(),
        };
        assert!(message.contains("cancelled"), "{code}: {message}");
        assert!(elapsed < Duration::from_secs(5), "{code}: {elapsed:?}");
    }
    // The engine stays usable.
    holds(
        &mut e,
        "height(measureSharpness(L(1:40,781:820),[1 1 39 39]).SFR{1})==41",
    );
}
