//! Independent slice and pixel expectations: NumPy, regenerated with
//! bash tool/ref-python.sh tool/refs/image/volume_slice_rgb.py.
use matrust::plot::{Axes, ImageDataClass, ImageMapping};
use matrust::{Engine, NumericClass};
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/volume_slice_rgb.json")).unwrap()
}

fn expected_values(values: &Json) -> Vec<f64> {
    values
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

fn assert_slice(actual: &[f64], expected: &Json) {
    let expected = expected_values(expected);
    assert_eq!(actual.len(), expected.len());
    for (index, (&actual, &expected)) in actual.iter().zip(&expected).enumerate() {
        assert!(
            (actual - expected).abs() <= 1e-15,
            "sample {index}: {actual} != {expected}"
        );
    }
}

fn rgb_pane_bytes(axes: &Axes) -> Vec<u8> {
    let extras = &axes.extras;
    extras.images[0].rgb(&extras.effective_colormap(), extras.color_limits())
}

fn find_axes<'a>(e: &'a Engine, id: &matrust::ObjectIdentity) -> &'a Axes {
    e.figure
        .as_ref()
        .unwrap()
        .all_axes()
        .find(|(_, a)| a.identity.same_object(id))
        .unwrap()
        .1
}

#[test]
fn volume_slice_rgb_directions_match_squeezed_slices() {
    let expected = &fixture()["double"];
    let ny = 3usize;
    let nx = 4usize;
    let nz = 5usize;
    let mut e = Engine::default();
    e.execute(&format!(
        "ny = {ny}; nx = {nx}; nz = {nz};
         V = zeros(ny, nx, nz, 3);
         for c = 1:3
             for k = 1:nz
                 for j = 1:nx
                     for i = 1:ny
                         V(i, j, k, c) = (i + 10*j + 100*k + 1000*c) / 4000;
                     end
                 end
             end
         end

         s = sliceViewer(V);
         assert(s.SliceNumber == 3);
         assert(isequal(s.SliceDirection, [0 0 1]));
         ax = getAxesHandles(s);
         assert(isgraphics(ax));"
    ))
    .unwrap();

    let img_z3 = &e.figure.as_ref().unwrap().axes.extras.images[0];
    assert_eq!((img_z3.rows, img_z3.cols), (ny, nx));
    assert_eq!(img_z3.mapping, ImageMapping::TrueColor { full_scale: 1.0 });
    assert_eq!(img_z3.data_class, ImageDataClass::Double);
    assert_slice(&img_z3.data, &expected["z3"]);

    e.execute("s.SliceNumber = 2;").unwrap();
    let img_z2 = &e.figure.as_ref().unwrap().axes.extras.images[0];
    assert_eq!((img_z2.rows, img_z2.cols), (ny, nx));
    assert_slice(&img_z2.data, &expected["z2"]);

    e.execute(
        "s.SliceDirection = 'X';
         assert(s.SliceNumber == 2);",
    )
    .unwrap();
    let img_x2 = &e.figure.as_ref().unwrap().axes.extras.images[0];
    assert_eq!((img_x2.rows, img_x2.cols), (ny, nz));
    assert_slice(&img_x2.data, &expected["x2"]);

    e.execute(
        "s.SliceDirection = 'Y';
         assert(s.SliceNumber == 2);",
    )
    .unwrap();
    let img_y2 = &e.figure.as_ref().unwrap().axes.extras.images[0];
    assert_eq!((img_y2.rows, img_y2.cols), (nz, nx));
    assert_slice(&img_y2.data, &expected["y2"]);
}

#[test]
fn volume_slice_rgb_orthosliceviewer_panes_and_crosshair() {
    let expected = &fixture()["uint8"];
    let ny = 3usize;
    let nx = 4usize;
    let nz = 5usize;
    let mut e = Engine::default();
    e.execute(&format!(
        "ny = {ny}; nx = {nx}; nz = {nz};
         V = zeros(ny, nx, nz, 3, 'uint8');
         for c = 1:3
             for k = 1:nz
                 for j = 1:nx
                     for i = 1:ny
                         V(i, j, k, c) = uint8(mod(i*7 + j*13 + k*19 + c*41, 256));
                     end
                 end
             end
         end
         o = orthosliceViewer(V, 'SliceNumbers', [3 2 4]);
         assert(isequal(o.SliceNumbers, [3 2 4]));
         assert(strcmp(o.CrosshairEnabled, 'on'));
         [hXY, hYZ, hXZ] = getAxesHandles(o);
         assert(isgraphics(hXY) && isgraphics(hYZ) && isgraphics(hXZ));"
    ))
    .unwrap();

    let ov = &e.figure.as_ref().unwrap().orthoslice_viewers[0];
    let ax_xy = find_axes(&e, &ov.axes_identities[0]);
    let ax_yz = find_axes(&e, &ov.axes_identities[1]);
    let ax_xz = find_axes(&e, &ov.axes_identities[2]);

    for (ax, expected_pane, dims) in [
        (ax_xy, "xy", (ny, nx)),
        (ax_yz, "yz", (ny, nz)),
        (ax_xz, "xz", (nz, nx)),
    ] {
        let img = &ax.extras.images[0];
        assert_eq!((img.rows, img.cols), dims);
        assert_eq!(img.data_class, ImageDataClass::Typed(NumericClass::Uint8));
        assert_eq!(img.mapping, ImageMapping::TrueColor { full_scale: 255.0 });
        assert_slice(&img.data, &expected[expected_pane]);
    }

    e.execute(
        "o.CrosshairEnabled = 'off';
         assert(strcmp(o.CrosshairEnabled, 'off'));
         assert(strcmp(hXY.Children(1).Visible, 'off'));",
    )
    .unwrap();
}

#[test]
fn volume_slice_rgb_class_preservation_and_truecolor_rendering() {
    let fixture = fixture();
    for (cls, expr, expected_class) in [
        (
            "double",
            "cat(4, ones(2,2,2), zeros(2,2,2), 0.5*ones(2,2,2))",
            ImageDataClass::Double,
        ),
        (
            "single",
            "single(cat(4, ones(2,2,2), 0.5*ones(2,2,2), zeros(2,2,2)))",
            ImageDataClass::Typed(NumericClass::Single),
        ),
        (
            "uint8",
            "uint8(cat(4, 255*ones(2,2,2), zeros(2,2,2), 128*ones(2,2,2)))",
            ImageDataClass::Typed(NumericClass::Uint8),
        ),
        (
            "uint16",
            "uint16(cat(4, 32768*ones(2,2,2), 65535*ones(2,2,2), 16384*ones(2,2,2)))",
            ImageDataClass::Typed(NumericClass::Uint16),
        ),
        (
            "logical",
            "cat(4, true(2,2,2), false(2,2,2), true(2,2,2))",
            ImageDataClass::Logical,
        ),
    ] {
        let expected = &fixture["classes"][cls];
        let expected_rgb: Vec<u8> = expected["rgb"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u8)
            .collect();
        for viewer in ["sliceViewer", "orthosliceViewer"] {
            let mut e = Engine::default();
            e.execute(&format!(
                "V = {expr};
                 s = {viewer}(V, 'Colormap', 'hot', 'DisplayRange', [0.2 0.4]);
                 ax = getAxesHandles(s);
                 assert(all(isgraphics(ax)));"
            ))
            .unwrap();
            for (_, ax) in e.figure.as_ref().unwrap().all_axes() {
                let img = &ax.extras.images[0];
                assert_eq!(img.data_class, expected_class, "{viewer} class {cls}");
                assert_eq!(
                    img.mapping,
                    ImageMapping::TrueColor {
                        full_scale: expected["full_scale"].as_f64().unwrap()
                    },
                    "{viewer} mapping {cls}"
                );
                assert_eq!(
                    rgb_pane_bytes(ax),
                    expected_rgb.repeat(4),
                    "{viewer} rgb {cls}"
                );
            }
        }
    }
}

#[test]
fn volume_slice_rgb_properties_and_errors() {
    let mut e = Engine::default();
    e.execute(
        "V = zeros(2, 3, 4, 3);
         s = sliceViewer(V, 'Tag', 'rgb_sv', 'ScaleFactors', [1 2 3], 'Visible', 'off');
         assert(strcmp(s.Tag, 'rgb_sv'));
         assert(isequal(s.ScaleFactors, [1 2 3]));
         assert(strcmp(s.Visible, 'off'));",
    )
    .unwrap();

    for fn_name in ["sliceViewer", "orthosliceViewer"] {
        for class in ["int8", "int16", "int32", "uint32", "int64", "uint64"] {
            let err = e
                .execute(&format!("{fn_name}({class}(ones(2, 3, 4, 3)));"))
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("RGB volumes must be uint8, uint16, single, double, or logical"),
                "{err}"
            );
            assert!(err.contains(&format!("got {class}")), "{err}");
            // Existing grayscale support for these classes remains unchanged.
            e.execute(&format!("{fn_name}({class}(ones(2, 3, 4))); close all;"))
                .unwrap();
        }
        let err_5d = e
            .execute(&format!("{fn_name}(zeros(2, 3, 4, 3, 2));"))
            .unwrap_err()
            .to_string();
        assert!(err_5d.contains("2-D, 3-D, or 4-D RGB"), "{err_5d}");
        assert!(err_5d.contains("5-D"), "{err_5d}");

        for bad_c in [2, 4] {
            let err_c = e
                .execute(&format!("{fn_name}(zeros(2, 3, 4, {bad_c}));"))
                .unwrap_err()
                .to_string();
            assert!(err_c.contains("4-D RGB"), "{err_c}");
            assert!(err_c.contains("3"), "{err_c}");
        }
    }
}
