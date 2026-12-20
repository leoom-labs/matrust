use super::*;

pub const REORDERED: &[u8] = include_bytes!("../../../../tests/fixtures/fig/reordered.fig");
pub const SUBSET: &[u8] = include_bytes!("../../../../tests/fixtures/fig/subset.fig");

pub fn assert_members(figure: &Figure, indices: &[usize]) {
    assert_eq!(
        figure.legend_members().map(|(i, _)| i).collect::<Vec<_>>(),
        indices
    );
    let state = figure.legend_state.as_ref().unwrap();
    assert!(
        !state.auto_update,
        "import retains the explicit saved selection"
    );
    assert_eq!(figure.series[0].label, "First");
    assert_eq!(figure.series[1].label, "Second");
    assert!(figure.series[0].visible && !figure.series[1].visible);
    assert_eq!(
        figure.series[0].points.iter().collect::<Vec<_>>(),
        vec![[1., 1.], [10., 2.], [100., 4.]]
    );
    assert_eq!(
        figure.series[1].points.iter().collect::<Vec<_>>(),
        vec![[1., 3.], [10., 4.], [100., 6.]]
    );
}

#[test]
fn derived_ordered_and_subset_figs_keep_samples_labels_and_hidden_members() {
    // These are explicitly authored projections of authentic reference fields,
    // not independently generated MATLAB subset/reordered fixtures.
    for (bytes, indices, visible) in [(REORDERED, &[1, 0][..], true), (SUBSET, &[1][..], false)] {
        let figure = decode_matlab_figure(bytes).unwrap();
        assert_members(&figure, indices);
        assert_eq!(figure.legend, visible);
        let mut shown = figure.clone();
        shown.legend = true;
        let svg = shown.svg();
        assert!(
            svg.contains("Second"),
            "hidden series remains a legend member"
        );
        if indices.len() == 2 {
            assert!(svg.find("Second").unwrap() < svg.find("First").unwrap());
        } else {
            assert!(!svg.contains("First"));
        }
        let old = shown.clone();
        shown
            .add(vec![Series::new(vec![[1., 9.]], PlotKind::Line)])
            .unwrap();
        assert_eq!(
            shown.legend_members().map(|(i, _)| i).collect::<Vec<_>>(),
            indices
        );
        for (a, b) in old.series.iter().zip(&shown.series) {
            assert!(a.points.same_storage(&b.points));
        }
    }
}

#[test]
fn label_count_conflicts_and_foreign_axes_handles_remain_rejected() {
    let expanded = mat::expand(REORDERED).unwrap();
    let root = expanded.hierarchy().unwrap();
    let all = children(object(&root).unwrap()).unwrap();
    let axis = all
        .iter()
        .find(|n| n["type"].text() == Some("axes"))
        .unwrap();
    for labels in [
        vec!["Second".into(), "First".into()],
        vec!["Different".into()],
    ] {
        assert!(
            decode_axes(
                axis,
                true,
                Some(labels),
                Some(vec![1]),
                crate::plot::MAX_POINTS,
                crate::plot::MAX_SERIES,
                10000
            )
            .is_err()
        );
    }
    // A separate admitted axes is represented by a real parsed second node,
    // so the same-figure map must retain axes ownership, not merely existence.
    let second = node(
        "axes",
        7.,
        vec![],
        vec![node("line", 8., vec![], vec![], &[])],
        &[],
    );
    let bytes = mat::file(mat::structure("hgS_070000", second)).unwrap();
    let second_expanded = mat::expand(&bytes).unwrap();
    let second_value = second_expanded.hierarchy().unwrap();
    let second_axis = object(&second_value).unwrap();
    let map = legend_series_handles(&[axis, second_axis]).unwrap();
    let handles = 8_f64.to_le_bytes();
    let props = BTreeMap::from([(
        "ApplicationData".into(),
        Value::Struct(vec![BTreeMap::from([(
            "PlotChildren".into(),
            Value::Number {
                kind: 9,
                endian: mat::Endian::Little,
                bytes: &handles,
                count: 1,
                shape: [1, 1],
            },
        )])]),
    )]);
    assert!(
        validate_legend_membership(&props, &map, 0)
            .unwrap_err()
            .contains("own axes")
    );
    assert_eq!(
        validate_legend_membership(&props, &map, 1).unwrap(),
        Some(vec![0])
    );
    // The fixed saved-list policy is bounded before any result allocation.
    let too_many = vec![0_u8; 65 * 8];
    let props = BTreeMap::from([(
        "ApplicationData".into(),
        Value::Struct(vec![BTreeMap::from([(
            "PlotChildren".into(),
            Value::Number {
                kind: 9,
                endian: mat::Endian::Little,
                bytes: &too_many,
                count: 65,
                shape: [1, 65],
            },
        )])]),
    )]);
    assert!(
        validate_legend_membership(&props, &map, 0)
            .unwrap_err()
            .contains("1..64")
    );
}
