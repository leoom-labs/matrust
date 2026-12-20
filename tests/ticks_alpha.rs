use matrust::{Array, Engine};

fn cell_strings(engine: &mut Engine, expr: &str) -> Vec<String> {
    engine.execute(&format!("res__ = {expr};")).unwrap();
    let Array::Cell(cell) = engine.array("res__").unwrap() else {
        panic!("expected cell array");
    };
    assert_eq!(cell.cols(), 1, "expected cell column");
    (0..cell.len())
        .map(|i| {
            let elem = cell.get_linear(i).unwrap();
            let Array::Character(ch) = elem.as_ref() else {
                panic!("expected char element in cell");
            };
            String::from_utf16_lossy(ch.units())
        })
        .collect()
}

fn scalar_value(engine: &mut Engine, expr: &str) -> f64 {
    engine.execute(&format!("res__ = {expr};")).unwrap();
    let Array::Numeric(m) = engine.array("res__").unwrap() else {
        panic!("expected numeric scalar");
    };
    assert_eq!(m.len(), 1);
    m.data()[0]
}

#[test]
fn numeric_and_logical_tick_labels_round_trip() {
    let mut engine = Engine::default();
    engine
        .execute("plot(1:3, 1:3); set(gca, 'XTick', [0.01 0.1 1], 'XTickLabel', [0.01 0.1 1]);")
        .unwrap();
    assert_eq!(
        cell_strings(&mut engine, "get(gca, 'XTickLabel')"),
        vec!["0.01", "0.1", "1"]
    );

    engine
        .execute("ax = gca; ax.YTickLabel = [1e-3 NaN 1];")
        .unwrap();
    assert_eq!(
        cell_strings(&mut engine, "ax.YTickLabel"),
        vec!["0.001", "NaN", "1"]
    );

    engine
        .execute("zticks([0 1]); zticklabels([true false]);")
        .unwrap();
    assert_eq!(cell_strings(&mut engine, "zticklabels"), vec!["1", "0"]);

    let err_mat = engine
        .execute("set(gca, 'XTickLabel', [1 2; 3 4]);")
        .unwrap_err();
    assert!(err_mat.to_string().contains("vector"), "{err_mat}");

    let err_complex = engine
        .execute("set(gca, 'XTickLabel', [1 2i]);")
        .unwrap_err();
    assert!(err_complex.to_string().contains("real"), "{err_complex}");
}

#[test]
fn alpha_sets_face_alpha_on_mesh_and_patch() {
    let mut engine = Engine::default();
    engine
        .execute("hm = mesh(peaks(5)); hold on; hp = patch([0 1 0], [0 0 1], 'r'); alpha(.4);")
        .unwrap();
    assert!((scalar_value(&mut engine, "get(hm, 'FaceAlpha')") - 0.4).abs() < 1e-12);
    assert!((scalar_value(&mut engine, "get(hp, 'FaceAlpha')") - 0.4).abs() < 1e-12);

    engine.execute("alpha(hp, 0.2);").unwrap();
    assert!((scalar_value(&mut engine, "get(hp, 'FaceAlpha')") - 0.2).abs() < 1e-12);
    assert!((scalar_value(&mut engine, "get(hm, 'FaceAlpha')") - 0.4).abs() < 1e-12);

    engine.execute("alpha([hm hp], 0.7);").unwrap();
    assert!((scalar_value(&mut engine, "get(hm, 'FaceAlpha')") - 0.7).abs() < 1e-12);
    assert!((scalar_value(&mut engine, "get(hp, 'FaceAlpha')") - 0.7).abs() < 1e-12);

    engine.execute("alpha('opaque');").unwrap();
    assert!((scalar_value(&mut engine, "get(hm, 'FaceAlpha')") - 1.0).abs() < 1e-12);
    assert!((scalar_value(&mut engine, "get(hp, 'FaceAlpha')") - 1.0).abs() < 1e-12);

    engine.execute("alpha('clear');").unwrap();
    assert!((scalar_value(&mut engine, "get(hm, 'FaceAlpha')") - 0.0).abs() < 1e-12);

    let err_flat = engine.execute("alpha('flat');").unwrap_err();
    assert!(
        err_flat.to_string().contains("not supported yet"),
        "{err_flat}"
    );

    let err_vec = engine.execute("alpha([0.1 0.2]);").unwrap_err();
    assert!(
        err_vec.to_string().contains("not supported yet"),
        "{err_vec}"
    );
}

#[test]
fn alpha_without_axes_creates_axes_and_returns_nothing() {
    let mut engine = Engine::default();
    let out = engine.execute("alpha(0.5)").unwrap();
    assert!(out.output.is_empty());
    engine.execute("has_ax__ = ishandle(gca);").unwrap();
    assert!(matches!(engine.array("has_ax__"), Some(Array::Logical(_))));
}
