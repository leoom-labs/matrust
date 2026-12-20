//! Headless execution tests for the 5 IPT example scripts in `examples/ipt/`.
//!
//! Reference values: `bash tool/ref-python.sh tool/refs/image/ipt_demos.py`
//! -> `tests/fixtures/image/ipt_demos.json` (scikit-image / SciPy / NumPy),
//! plus exact synthetic geometry / rng-independent invariants documented per test.
use matrust::Engine;
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/ipt_demos.json")).unwrap()
}

fn run_script(script: &str) -> (Engine, String) {
    let mut e = Engine::default();
    let exec = e
        .execute(script)
        .unwrap_or_else(|err| panic!("script failed:\n{err}"));
    assert!(e.figure.is_some(), "expected >= 1 figure open before close");
    (e, exec.output.join("\n"))
}

fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({expr});"))
        .unwrap_or_else(|err| panic!("{expr}\n{err}"));
    e.variables["zz__"].data().to_vec()
}

fn scalar(e: &mut Engine, expr: &str) -> f64 {
    values(e, expr)[0]
}

fn close_all(e: &mut Engine) {
    e.execute("close all;").unwrap();
    assert!(e.figure.is_none(), "expected all figures closed");
}

#[test]
fn ipt_filtering_demo() {
    let script = include_str!("../examples/ipt/ipt_filtering.m");
    let (mut e, out) = run_script(script);
    assert!(
        out.contains("PSNR noisy="),
        "missing printed summary: {out}"
    );

    // RNG-independent invariants per doc: median filtering improves PSNR over
    // salt & pepper noise, SSIM is in (0.5, 1.0], and Sobel detects edges.
    let p_noisy = scalar(&mut e, "p_noisy");
    let p_med = scalar(&mut e, "p_med");
    let s_med = scalar(&mut e, "s_med");
    let edges = scalar(&mut e, "edge_count");
    let clean_edges = scalar(&mut e, "clean_edge_count");
    assert!(
        p_med > p_noisy,
        "median filter should improve PSNR: {p_med} vs {p_noisy}"
    );
    assert!(s_med > 0.5 && s_med <= 1.0, "unexpected SSIM: {s_med}");
    assert!(edges > 0.0 && clean_edges > 0.0, "expected positive edges");
    close_all(&mut e);
}

#[test]
fn ipt_morphology_regions_demo() {
    let fx = &fixture()["morphology"];
    let script = include_str!("../examples/ipt/ipt_morphology_regions.m");
    let (mut e, out) = run_script(script);
    assert!(out.contains("Regions="), "missing printed summary: {out}");

    assert_eq!(
        scalar(&mut e, "n_regions"),
        fx["n_regions"].as_f64().unwrap()
    );
    assert_eq!(
        scalar(&mut e, "total_area"),
        fx["total_area"].as_f64().unwrap()
    );

    let centroids = values(&mut e, "sortrows(stats.Centroid)");
    let expected: Vec<f64> = fx["centroids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[0].as_f64().unwrap())
        .chain(
            fx["centroids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row[1].as_f64().unwrap()),
        )
        .collect();
    assert_eq!(centroids.len(), expected.len());
    for (got, want) in centroids.iter().zip(expected.iter()) {
        assert!((got - want).abs() < 1e-10, "centroid {got} vs {want}");
    }
    close_all(&mut e);
}

#[test]
fn ipt_geometry_registration_demo() {
    let fx = &fixture()["geometry"];
    let script = include_str!("../examples/ipt/ipt_geometry_registration.m");
    let (mut e, out) = run_script(script);
    assert!(
        out.contains("Recovered angle="),
        "missing printed summary: {out}"
    );

    let applied = fx["applied_angle_deg"].as_f64().unwrap();
    let recovered = scalar(&mut e, "recovered_angle");
    assert!(
        (recovered - applied).abs() < 0.25,
        "recovered angle {recovered} vs applied {applied}"
    );
    let p_before = scalar(&mut e, "p_before");
    let p_after = scalar(&mut e, "p_after");
    assert!(
        p_after > p_before + 5.0,
        "registration should improve PSNR: {p_after} vs {p_before}"
    );
    let half_sz = values(&mut e, "size(half_img)");
    let want_sz: Vec<f64> = fx["half_size"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(half_sz, want_sz);
    close_all(&mut e);
}

#[test]
fn ipt_color_segmentation_demo() {
    let fx = &fixture()["color_segmentation"];
    let script = include_str!("../examples/ipt/ipt_color_segmentation.m");
    let (mut e, out) = run_script(script);
    assert!(
        out.contains("K-means clusters="),
        "missing printed summary: {out}"
    );

    assert_eq!(
        scalar(&mut e, "km_labels"),
        fx["km_clusters"].as_f64().unwrap()
    );
    assert_eq!(
        scalar(&mut e, "ws_regions"),
        fx["ws_regions"].as_f64().unwrap()
    );
    assert!(
        scalar(&mut e, "n_sp") > 0.0,
        "expected positive superpixels"
    );
    let max_v = scalar(&mut e, "max(HSV(:))");
    assert!((max_v - fx["max_hsv"].as_f64().unwrap()).abs() < 1e-12);
    close_all(&mut e);
}

#[test]
fn ipt_roi_display_demo() {
    let fx = &fixture()["roi_display"];
    let script = include_str!("../examples/ipt/ipt_roi_display.m");
    let (mut e, out) = run_script(script);
    assert!(
        out.contains("Circle mask="),
        "missing printed summary: {out}"
    );

    assert_eq!(scalar(&mut e, "n_poly"), fx["n_poly"].as_f64().unwrap());
    // Circle ROI mask area is within 3 pixels of the exact lattice disk count (pi*7^2 ~ 153.9).
    let n_circ = scalar(&mut e, "n_circ");
    let ref_circ = fx["n_circ"].as_f64().unwrap();
    assert!(
        (n_circ - ref_circ).abs() <= 3.0,
        "circle mask pixels {n_circ} vs {ref_circ}"
    );
    let fill_mean = scalar(&mut e, "fill_mean");
    let ref_mean = fx["fill_mean"].as_f64().unwrap();
    assert!(
        (fill_mean - ref_mean).abs() < 5e-3,
        "harmonic fill mean {fill_mean} vs {ref_mean}"
    );
    close_all(&mut e);
}
