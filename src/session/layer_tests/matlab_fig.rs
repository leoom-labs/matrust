//! FIG writer tests that build their figure with the engine
//! (from the inline test modules of src/files/matlab_fig.rs, same module names).
mod width_serialization_tests {
    use crate::files::fig_mat::{self as mat, Value};
    use crate::files::matlab_fig::{encode_matlab_figure, field, object, scalar};
    #[test]
    fn line_width_fig_writer_preserves_other_legacy_serialized_fields() {
        let mut engine = crate::Engine::default();
        engine.execute("semilogx([1 10 100],[1 2 4],'r--o');hold on;plot([1 10 100],[3 4 6],'b:');title('Rust figure');xlabel('Time');ylabel('Amplitude');axis([1 100 0 8]);grid on;").unwrap();
        // This exact historical width-only comparison retains the legacy canvas policy.
        engine.figure.as_mut().unwrap().appearance = None;
        assert!(engine.figure.as_ref().unwrap().zgrid);
        let bytes = encode_matlab_figure(engine.figure.as_ref().unwrap()).unwrap();
        let legacy = include_bytes!("../../../tests/fixtures/fig/legacy-writer-lines.fig");
        assert_eq!(&bytes[..128], &legacy[..128]);
        let mut actual = mat::hierarchy(&bytes[128..], mat::Endian::Little).unwrap();
        let expected = mat::hierarchy(&legacy[128..], mat::Endian::Little).unwrap();
        let Value::Struct(roots) = &mut actual else {
            panic!("expected FIG root structure");
        };
        let Value::Struct(properties) = roots[0].get_mut("properties").unwrap() else {
            panic!("expected FIG figure properties");
        };
        let properties = &mut properties[0];
        for (key, value) in [
            ("Units", "pixels"),
            ("Resize", "on"),
            ("NumberTitle", "on"),
            ("WindowState", "normal"),
        ] {
            assert_eq!(properties.remove(key).unwrap().text(), Some(value));
        }
        let position = properties.remove("Position").unwrap();
        assert_eq!(position.len(), 4);
        assert_eq!(
            std::array::from_fn(|i| position.number(i).unwrap()),
            [100., 100., 960., 560.]
        );
        assert_eq!(properties["Visible"].text(), Some("on"));
        properties.insert("Visible".into(), Value::Text("off".into()));
        fn strip_widths(value: &mut Value<'_>) -> usize {
            match value {
                Value::Struct(items) => items
                    .iter_mut()
                    .map(|fields| {
                        if let Some(data) = fields.remove("UserData") {
                            let metadata = object(&data).unwrap();
                            assert_eq!(metadata.len(), 1);
                            let hint =
                                object(field(metadata, "MatRustImplicitWidth").unwrap()).unwrap();
                            assert_eq!(hint.len(), 2);
                            assert_eq!(scalar(hint, "Version", 0.).unwrap(), 1.);
                            assert_eq!(scalar(hint, "ExportedValue", 0.).unwrap(), 1.5);
                        }
                        let removed = if let Some(width) = fields.remove("LineWidth") {
                            assert_eq!(width.len(), 1);
                            assert_eq!(width.number(0), Some(1.5));
                            1
                        } else {
                            0
                        };
                        removed + fields.values_mut().map(strip_widths).sum::<usize>()
                    })
                    .sum(),
                Value::Cell(items) => items.iter_mut().map(strip_widths).sum(),
                _ => 0,
            }
        }
        assert_eq!(strip_widths(&mut actual), 2);
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    }
}

mod line_style_none_fig_tests {
    use crate::files::matlab_fig::{decode_matlab_figure, encode_matlab_figure};
    use crate::plot::{LinePattern, PlotKind};
    #[test]
    fn line_style_none_scatter_hint_retains_kind_and_dormant_pattern_on_new_exports() {
        for pattern in [
            LinePattern::Solid,
            LinePattern::Dashed,
            LinePattern::Dotted,
            LinePattern::DashDot,
            LinePattern::None,
        ] {
            let mut e = crate::Engine::default();
            e.execute("scatter([1 2],[3 4],'Marker','x','SizeData',144);")
                .unwrap();
            let mut f = e.figure.unwrap();
            f.series[0].pattern = pattern;
            let restored = decode_matlab_figure(&encode_matlab_figure(&f).unwrap()).unwrap();
            assert_eq!(restored.series[0].kind, PlotKind::Scatter);
            assert_eq!(restored.series[0].pattern, pattern);
            assert_eq!(restored.svg(), f.svg());
        }
    }
}

mod implicit_width_tests {
    use crate::files::fig_mat::{self as mat, Value};
    use crate::files::matlab_fig::{decode_matlab_figure, encode_matlab_figure, object, scalar};
    use crate::plot::{LinePattern, PlotKind};
    fn assert_public_width(value: &Value<'_>, expected: f64, implicit: bool) -> usize {
        match value {
            Value::Struct(items) => items
                .iter()
                .map(|fields| {
                    let here = if fields.contains_key("XData") {
                        assert_eq!(scalar(fields, "LineWidth", f64::NAN).unwrap(), expected);
                        let hint = fields
                            .get("UserData")
                            .and_then(Value::structs)
                            .and_then(|items| items[0].get("MatRustImplicitWidth"));
                        assert_eq!(hint.is_some(), implicit);
                        if let Some(hint) = hint {
                            let metadata = object(hint).unwrap();
                            assert_eq!(
                                scalar(metadata, "ExportedValue", f64::NAN).unwrap(),
                                expected
                            );
                        }
                        1
                    } else {
                        0
                    };
                    here + fields
                        .values()
                        .map(|v| assert_public_width(v, expected, implicit))
                        .sum::<usize>()
                })
                .sum(),
            Value::Cell(items) => items
                .iter()
                .map(|v| assert_public_width(v, expected, implicit))
                .sum(),
            _ => 0,
        }
    }
    #[test]
    fn implicit_and_explicit_width_roundtrips_preserve_rendering_and_semantics() {
        for kind in [PlotKind::Line, PlotKind::Scatter] {
            for pattern in [LinePattern::Solid, LinePattern::Dashed, LinePattern::None] {
                for markers in [false, true] {
                    for width in [None, Some(0.75), Some(1.5), Some(3.)] {
                        let mut e = crate::Engine::default();
                        e.execute("plot([1 2],[3 4],'Marker','x','MarkerSize',12);")
                            .unwrap();
                        let mut f = e.figure.unwrap();
                        let original = &mut f.series[0];
                        original.kind = kind;
                        original.pattern = pattern;
                        original.markers = markers || kind == PlotKind::Scatter;
                        original.line_width = width;
                        let bytes = encode_matlab_figure(&f).unwrap();
                        let public = width.unwrap_or(
                            if kind == PlotKind::Scatter || pattern == LinePattern::None {
                                0.75
                            } else {
                                1.5
                            },
                        );
                        assert_eq!(
                            assert_public_width(
                                &mat::hierarchy(&bytes[128..], mat::Endian::Little).unwrap(),
                                public,
                                width.is_none()
                            ),
                            1
                        );
                        let restored = decode_matlab_figure(&bytes).unwrap();
                        let actual = &restored.series[0];
                        assert_eq!(actual.line_width, width);
                        assert_eq!(actual.kind, kind);
                        assert_eq!(actual.pattern, pattern);
                        assert_eq!(actual.stroke_width(1.7), f.series[0].stroke_width(1.7));
                        assert_eq!(actual.stroke_width(1.), f.series[0].stroke_width(1.));
                        assert_eq!(restored.svg(), f.svg());
                        // A second exchange must not turn an implicit default explicit.
                        let twice = decode_matlab_figure(&encode_matlab_figure(&restored).unwrap())
                            .unwrap();
                        assert_eq!(twice.series[0].line_width, width);
                        assert_eq!(twice.svg(), f.svg());
                    }
                }
            }
        }
    }
}
