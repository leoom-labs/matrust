//! Endian FIG tests that open through the engine (from src/files/fig_endian_tests.rs).
use crate::files::fig_mat::endian_tests::{
    assert_same_figure, authored_matrix, transcode_le, word, wrap,
};
use crate::files::fig_mat::{Endian, Value, element, expand, file, hierarchy, numbers, structure};
use crate::files::{load_figure, save_figure};
use crate::plot::{Figure, PlotKind, Series};

#[test]
fn authored_big_endian_figs_open_publicly_with_ordered_legends_and_native_roundtrip() {
    let mut engine = crate::Engine::default();
    engine.execute("plot([1 2 3],[-0 2 4],'r--o');title('\u{03bb}\u{1f642}');xlabel('Time');ylabel('Signal');").unwrap();
    let ordinary =
        crate::files::matlab_fig::encode_matlab_figure(engine.figure.as_ref().unwrap()).unwrap();
    let mut exceptional = Figure::default();
    exceptional
        .add(vec![Series::new(
            vec![[1., -0.], [2., f64::from_bits(1)], [3., 1.]],
            PlotKind::Line,
        )])
        .unwrap();
    let exceptional = crate::files::matlab_fig::encode_matlab_figure(&exceptional).unwrap();
    let reordered = include_bytes!("../../../tests/fixtures/fig/reordered.fig");
    let subset = include_bytes!("../../../tests/fixtures/fig/subset.fig");
    let directory = tempfile::tempdir().unwrap();
    for little in [
        ordinary.as_slice(),
        exceptional.as_slice(),
        reordered.as_slice(),
        subset.as_slice(),
    ] {
        let source = directory.path().join("authored.fig");
        std::fs::write(&source, little).unwrap();
        let expected = load_figure(&source).unwrap();
        for endian in [Endian::Little, Endian::Big] {
            for compact in [false, true] {
                for compressed in [false, true] {
                    let elements = transcode_le(&little[128..], endian, compact);
                    let authored = wrap(&elements, endian, compressed);
                    std::fs::write(&source, &authored).unwrap();
                    let mut opened = crate::Engine::default();
                    let path = source
                        .to_string_lossy()
                        .replace('\\', "/")
                        .replace('\'', "''");
                    opened.execute(&format!("openfig('{path}');")).unwrap();
                    let figure = opened.figure.as_ref().unwrap();
                    assert_same_figure(&expected, figure);
                    let native = directory.path().join("roundtrip.mfig");
                    save_figure(&native, figure).unwrap();
                    assert_same_figure(figure, &load_figure(&native).unwrap());
                    assert_eq!(std::fs::read(&source).unwrap(), authored);
                }
            }
        }
    }
}

#[test]
fn endian_malformed_tags_dimensions_text_and_compression_reject_without_publication() {
    for endian in [Endian::Little, Endian::Big] {
        let data = match endian {
            Endian::Little => 1_f64.to_le_bytes(),
            Endian::Big => 1_f64.to_be_bytes(),
        };
        let good = authored_matrix(6, 1, 9, &data, endian);
        let mut old_name = good.clone();
        let offset = old_name
            .windows(10)
            .position(|w| w == b"hgS_070000")
            .unwrap();
        old_name[offset..offset + 10].copy_from_slice(b"hgS_050200");
        assert_eq!(
            expand(&wrap(&old_name, endian, false))
                .unwrap()
                .hierarchy()
                .unwrap()
                .number(0),
            Some(1.)
        );
        let mut nested = numbers([1.].into_iter());
        for _ in 0..34 {
            nested = structure("", vec![("nested", nested)]);
        }
        let nested = file(structure("hgS_070000", vec![("root", nested)])).unwrap();
        let nested = transcode_le(&nested[128..], endian, true);
        assert!(
            expand(&wrap(&nested, endian, true))
                .unwrap()
                .hierarchy()
                .unwrap_err()
                .contains("nesting")
        );
        let mut negative = good.clone();
        negative[32..36].copy_from_slice(&word(u32::MAX, endian));
        let mut huge = good.clone();
        huge[36..40].copy_from_slice(&word(4_000_001, endian));
        for matrix in [negative, huge, authored_matrix(6, 2, 9, &data, endian)] {
            assert!(
                expand(&wrap(&matrix, endian, false))
                    .unwrap()
                    .hierarchy()
                    .is_err()
            );
        }
        for (kind, data) in [
            (17, vec![0]),
            (
                17,
                match endian {
                    Endian::Little => vec![0, 0xd8],
                    Endian::Big => vec![0xd8, 0],
                },
            ),
            (18, word(0x110000, endian).to_vec()),
        ] {
            assert!(
                expand(&wrap(
                    &authored_matrix(4, 1, kind, &data, endian),
                    endian,
                    false
                ))
                .unwrap()
                .hierarchy()
                .is_err()
            );
        }
        let bad_tag = word((5 << 16) | 1, endian)
            .into_iter()
            .chain([0; 4])
            .collect::<Vec<_>>();
        assert!(
            element(&bad_tag, &mut 0, endian)
                .unwrap_err()
                .contains("compact")
        );
        let mut truncated = wrap(&good, endian, false);
        truncated.pop();
        assert!(expand(&truncated).is_err());
        let mut corrupt = wrap(&good, endian, true);
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(expand(&corrupt).is_err());
        let double = [good.clone(), good].concat();
        assert!(expand(&wrap(&double, endian, true)).is_err());
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("invalid.fig");
        std::fs::write(&source, &corrupt).unwrap();
        let mut engine = crate::Engine::default();
        engine.execute("plot([1 2],[3 4]);").unwrap();
        let before = engine.figure.as_ref().unwrap().clone();
        let ids = engine.figure_ids();
        let path = source
            .to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''");
        assert!(engine.execute(&format!("openfig('{path}');")).is_err());
        assert_eq!(engine.figure_ids(), ids);
        assert!(crate::plot::SnapshotStamp::new(&before).matches(engine.figure.as_ref().unwrap()));
        assert_eq!(std::fs::read(source).unwrap(), corrupt);
    }
}

#[test]
fn big_endian_nonfinite_handles_and_cancelled_open_preserve_existing_figure() {
    use std::sync::atomic::Ordering;
    let little = include_bytes!("../../../tests/fixtures/fig/reordered.fig");
    let elements = transcode_le(&little[128..], Endian::Big, true);
    let offset = {
        let root = hierarchy(&elements, Endian::Big).unwrap();
        let Value::Number { bytes, kind: 9, .. } = &root.structs().unwrap()[0]["handle"] else {
            panic!("double handle")
        };
        bytes.as_ptr() as usize - elements.as_ptr() as usize
    };
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("handle.fig");
    let path = source
        .to_string_lossy()
        .replace('\\', "/")
        .replace('\'', "''");
    let command = format!("openfig('{path}');");
    let mut engine = crate::Engine::default();
    engine
        .execute("A=[1 2];Alias=A;plot([1 2],[3 4]);")
        .unwrap();
    let input = engine.array("A").unwrap();
    let before = engine.figure.as_ref().unwrap().clone();
    let ids = engine.figure_ids();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut mutated = elements.clone();
        mutated[offset..offset + 8].copy_from_slice(&bad.to_be_bytes());
        let bytes = wrap(&mutated, Endian::Big, true);
        std::fs::write(&source, &bytes).unwrap();
        assert!(engine.execute(&command).is_err());
        assert_eq!(engine.figure_ids(), ids);
        assert!(crate::plot::SnapshotStamp::new(&before).matches(engine.figure.as_ref().unwrap()));
        assert!(engine.take_figure_file_events().is_empty());
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
    }
    let good = wrap(&elements, Endian::Big, true);
    std::fs::write(&source, &good).unwrap();
    engine.cancellation().store(true, Ordering::Relaxed);
    assert!(engine.execute(&command).is_err());
    assert_eq!(engine.figure_ids(), ids);
    assert!(crate::plot::SnapshotStamp::new(&before).matches(engine.figure.as_ref().unwrap()));
    engine.cancellation().store(false, Ordering::Relaxed);
    engine.execute(&command).unwrap();
    assert_eq!(
        engine
            .figure
            .as_ref()
            .unwrap()
            .legend_members()
            .map(|(i, _)| i)
            .collect::<Vec<_>>(),
        vec![1, 0]
    );
    assert!(input.same_snapshot(&engine.array("A").unwrap()));
    assert!(input.same_snapshot(&engine.array("Alias").unwrap()));
    assert_eq!(std::fs::read(source).unwrap(), good);
}
