use super::*;
use crate::plot::{Figure, Series};
#[cfg(test)]
use std::sync::Arc;
pub fn scene() -> Figure {
    let mut f = Figure {
        axes: crate::plot::Axes {
            series: vec![
                Series::new(vec![[1., 2.], [2., 4.]], PlotKind::Bar),
                Series::new(vec![[1., 3.], [2., 5.]], PlotKind::Stem),
            ],
            ..crate::plot::Axes::default()
        },
        ..Figure::default()
    };
    let b = Baseline::new(
        BaselineValue::Value(-3.),
        BaselineStyle {
            color: [0.15, 0.25, 0.35],
            pattern: LinePattern::DashDot,
            width_points: 1.125,
            visible: true,
        },
        f.series.iter().map(|s| s.identity.clone()).collect(),
    )
    .unwrap();
    f.replace_baselines(vec![b], &AtomicBool::new(false))
        .unwrap();
    f
}
#[test]
fn prepared_stem_bounds_svg_and_cache_follow_shared_metadata_without_sample_changes() {
    let mut f = scene();
    let old = f.clone();
    let stamp = crate::plot::SnapshotStamp::new(&f);
    let (axes, (_, y)) = f.display_axes_cancellable(&AtomicBool::new(false)).unwrap();
    assert_eq!(y, [-3., 5.]);
    let points = f
        .display_series_points_cancellable(1, 1024, axes, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(points[0], [1., -3.]);
    assert_eq!(points[1], [1., 3.]);
    let svg = f.svg();
    assert_eq!(svg.matches("data-matrust-baseline").count(), 1);
    assert!(svg.contains("stroke=\"rgb(15%,25%,35%)\""));
    assert!(svg.contains("stroke-dasharray=\"8 4 2 4\""));
    assert!(
        !svg.contains("stroke=\"#777777\""),
        "Explicit record suppresses legacy baseline path; axes border is independent"
    );
    assert!(stamp.matches(&f));
    f.baselines[0].style.visible = false;
    assert!(!stamp.matches(&f));
    assert!(!f.svg().contains("data-matrust-baseline"));
    assert!(!f.svg().contains("stroke=\"#777777\""));
    assert_eq!(
        f.bounds().1,
        [-3., 5.],
        "hidden stroke still owns the member geometry base"
    );
    for (a, b) in old.series.iter().zip(&f.series) {
        assert!(a.points.same_storage(&b.points));
    }
    assert!(
        f.display_series_points_cancellable(1, 1024, axes, &AtomicBool::new(true))
            .is_err()
    );
}
#[test]
fn distinct_equal_standalone_records_draw_independently_and_log_geometry_uses_resolved_base() {
    let mut f = scene();
    f.series[0].points = Arc::new(vec![[1., -2.], [2., -4.]]).into();
    f.series[1].points = Arc::new(vec![[1., -3.], [2., -5.]]).into();
    f.yscale = AxisScale::Log;
    f.baselines[0].value = BaselineValue::Automatic;
    let mut standalone =
        Baseline::new(BaselineValue::Value(-1.), f.baselines[0].style, vec![]).unwrap();
    standalone.style.pattern = LinePattern::Dotted;
    f.baselines.push(standalone);
    f.validate().unwrap();
    let axes = f.axis_transforms();
    assert!(axes[1].negative);
    assert_eq!(f.effective_baseline(0, axes[1]).unwrap(), -1.);
    let geometry = f.display_series_points(1, 1024, axes);
    assert_eq!(geometry[0][1].to_bits(), axes[1].forward(-1.).to_bits());
    assert_eq!(f.svg().matches("data-matrust-baseline").count(), 2);
    assert_eq!(f.series.len(), 2);
    assert_eq!(f.legend_entries().count(), 0);
}
pub fn metadata(bytes: &[u8]) -> serde_json::Value {
    let n = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    serde_json::from_slice(&bytes[12..12 + n]).unwrap()
}
pub fn replace_metadata(bytes: &[u8], value: &serde_json::Value) -> Vec<u8> {
    let old = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let json = serde_json::to_vec(value).unwrap();
    let mut out = bytes[..8].to_vec();
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend(json);
    out.extend_from_slice(&bytes[12 + old..]);
    out
}
#[test]
fn native_p_q_preserve_exact_rgb_signed_zero_and_membership_reject_downgrade_and_corruption() {
    let mut f = scene();
    f.appearance = None; // Exercise the pre-theme native capability.
    f.axes.palette_cycle = None; // Empty layout axes are not in all_axes_mut().
    for axes in f.all_axes_mut() {
        axes.palette_cycle = None;
        for series in &mut axes.series {
            series.auto_palette = None;
        }
    }
    f.baselines[0].value = BaselineValue::Value(-0.);
    f.baselines[0].style.color[1] = -0.;
    f.series[0].face_edge_color = Some([4, 5, 6]);
    let bytes = crate::files::encode_native_figure(&f).unwrap();
    assert!(bytes.starts_with(b"MATRFIGP"));
    let got = crate::files::decode_native_figure(&bytes).unwrap();
    assert!(f.same_metadata(&got));
    assert!(
        !got.baselines[0]
            .identity
            .same_object(&f.baselines[0].identity)
    );
    assert!(got.baselines[0].members[0].same_object(&got.series[0].identity));
    assert!(got.baselines[0].members[1].same_object(&got.series[1].identity));
    assert_eq!(
        got.baselines[0].style.color.map(f64::to_bits),
        f.baselines[0].style.color.map(f64::to_bits)
    );
    assert_eq!(
        got.effective_baseline(0, AxisTransform::default())
            .unwrap()
            .to_bits(),
        (-0f64).to_bits()
    );
    for header in [b"MATRFIGL", b"MATRFIGJ", b"MATRFIGH"] {
        let mut bad = bytes.clone();
        bad[..8].copy_from_slice(header);
        assert!(crate::files::decode_native_figure(&bad).is_err());
    }
    for members in [
        serde_json::json!([0, 0]),
        serde_json::json!([0, 2]),
        serde_json::json!(vec![0; 65]),
    ] {
        let mut m = metadata(&bytes);
        m["baselines"][0]["members"] = members;
        assert!(crate::files::decode_native_figure(&replace_metadata(&bytes, &m)).is_err());
    }
    let mut m = metadata(&bytes);
    m["baselines"][0]["color"] = serde_json::json!([0.15, 1.01, 0.]);
    assert!(crate::files::decode_native_figure(&replace_metadata(&bytes, &m)).is_err());
    let left_axes = f.axes.clone();
    f.select_subplot(crate::plot::Position::from_grid(1, 2, &[1]).unwrap(), false)
        .unwrap();
    f.axes = left_axes;
    f.select_subplot(crate::plot::Position::from_grid(1, 2, &[2]).unwrap(), false)
        .unwrap();
    let bytes = crate::files::encode_native_figure(&f).unwrap();
    assert!(bytes.starts_with(b"MATRFIGQ"));
    let got = crate::files::decode_native_figure(&bytes).unwrap();
    assert!(f.same_metadata(&got));
    let mut bad = bytes.clone();
    bad[..8].copy_from_slice(b"MATRFIGM");
    assert!(crate::files::decode_native_figure(&bad).is_err());
}

#[test]
fn incomplete_external_routes_reject_only_new_metadata_before_destination_publication() {
    let f = scene();
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("baseline.m");
    std::fs::write(&script, b"original").unwrap();
    let stop = AtomicBool::new(false);
    assert!(crate::files::write_matlab_plot_script_with_cancel(&script, &f, &stop).is_err());
    assert_eq!(std::fs::read(&script).unwrap(), b"original");
    assert!(crate::files::write_matlab_plot_bundle_with_cancel(&script, &f, &stop).is_err());
    assert_eq!(std::fs::read(&script).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(crate::files::matlab_figure_export_restriction(&f).is_some());
    let mut legacy = f.clone();
    legacy.baselines.clear();
    assert!(crate::files::matlab_plot_script(&legacy, &stop).is_ok());
    // The historic bare-series logarithmic omission path must remain infallible.
    legacy.series.remove(0);
    legacy.series[0].base_value = Some(-2.);
    legacy.yscale = AxisScale::Log;
    legacy.ylim = Some([1., 10.]);
    let transform = legacy.axis_transforms();
    assert_eq!(legacy.render_baseline(0, transform[1]).unwrap(), -2.);
    assert!(!legacy.svg().is_empty());
}

#[test]
fn legacy_stem_default_is_shared_explicit_policy_without_materializing_records() {
    let style = BaselineStyle::legacy_stem();
    assert_eq!(style.display_rgb(), [119; 3]);
    assert_eq!(style.display_width(), 1.);
    assert_eq!(style.width_points.to_bits(), 0.75f64.to_bits());
    assert_eq!(style.pattern, LinePattern::Solid);
    assert!(style.visible);
    let mut f = Figure::default();
    f.add(vec![
        Series::new(vec![[1., 2.], [2., 4.]], PlotKind::Stem),
        Series::new(vec![[1., 3.], [2., 5.]], PlotKind::Stem),
    ])
    .unwrap();
    f.xlim = Some([0., 3.]);
    f.ylim = Some([-1., 6.]);
    let before = f.clone();
    let svg = f.svg();
    let paths: Vec<_> = svg
        .split("<path ")
        .skip(1)
        .map(|s| s.split("/>").next().unwrap())
        .filter(|s| s.contains("stroke=\"#777777\""))
        .collect();
    assert_eq!(
        paths.len(),
        1,
        "Legacy equal-coordinate de-duplication is unchanged"
    );
    assert!(paths[0].contains("stroke-width=\"1\""));
    assert!(paths[0].contains('H'));
    assert!(
        svg.contains("stroke=\"#777\""),
        "Axes border remains independent"
    );
    assert!(f.baselines.is_empty());
    assert!(f.same_snapshot(&before));
    for (a, b) in f.series.iter().zip(&before.series) {
        assert!(a.points.same_storage(&b.points));
    }
    for s in &mut f.series {
        s.visible = false;
    }
    assert!(!f.svg().contains("stroke=\"#777777\""));
}
