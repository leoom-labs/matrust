//! viewer3d and labelvolshow: object model and the figure they draw into.
//!
//! Reference sources (never MATLAB):
//! - property names, defaults and value ranges: the public MathWorks reference
//!   pages "viewer3d", "Viewer Properties" and "labelvolshow" (documentation
//!   text only), each default quoted at its assertion;
//! - view angles, canvas bytes and the opacity step index: NumPy, printed by
//!   tool/refs/image/volume_viewer3d.py (MATLAB `view(az, el)` puts the camera
//!   at r*[sin(az)cos(el), -cos(az)cos(el), sin(el)] from the target);
//! - rendered pixels: the MatRust label-overlay definition (an opaque label
//!   paints its LabelColor row, a hidden label paints nothing), checked on
//!   volumes whose projection along z is known by construction.
//!
//! The engine is headless: figures are engine state and no window is opened.
use matrust::Engine;
use matrust::plot::{Figure, VolumeObject, render_volume};

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}
fn values(e: &mut Engine, code: &str) -> Vec<f64> {
    run(e, &format!("zz__=double({code});"));
    e.variables["zz__"].data().to_vec()
}
fn truth(e: &mut Engine, code: &str) -> bool {
    values(e, code) == [1.]
}
fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}
fn close(got: &[f64], want: &[f64]) {
    assert_eq!(got.len(), want.len(), "{got:?} != {want:?}");
    for (a, b) in got.iter().zip(want) {
        assert!((a - b).abs() <= 1e-12, "{got:?} != {want:?}");
    }
}
/// The only open figure.
fn figure(e: &Engine) -> &Figure {
    let mut figures = e.figures();
    let (_, figure) = figures.next().expect("one figure");
    assert!(figures.next().is_none(), "one figure");
    figure
}
fn volumes(e: &Engine) -> &[VolumeObject] {
    &figure(e).axes.extras.volumes
}

/// Rows 1:2 carry label 3, rows 3:4 label 5; no background label.
const TWO_LABELS: &str = "L = zeros(4,4,2); L(1:2,:,:) = 3; L(3:4,:,:) = 5;";
/// Labels 0 (rows 1:2), 2 (row 3) and 7 (row 4) with an intensity ramp along x.
const THREE_LABELS: &str = "L = zeros(4,5,3); L(3,:,:) = 2; L(4,:,:) = 7; \
     V = repmat(reshape(0:4, 1, 5), [4 1 3]);";

#[test]
fn viewer_defaults_follow_the_reference_page() {
    let mut e = Engine::default();
    run(&mut e, "v = viewer3d;");
    assert!(truth(
        &mut e,
        "strcmp(class(v), 'images.ui.graphics.Viewer')"
    ));
    // Viewer Properties page, 3-D light-mode defaults.
    close(&values(&mut e, "v.BackgroundColor"), &[0., 0.251, 0.451]);
    close(
        &values(&mut e, "v.GradientColor"),
        &[0.0667, 0.4431, 0.7451],
    );
    close(&values(&mut e, "v.CameraPosition"), &[1., 1., 1.]);
    close(&values(&mut e, "v.CameraTarget"), &[0., 0., 0.]);
    close(&values(&mut e, "v.CameraUpVector"), &[0., 0., 1.]);
    close(&values(&mut e, "v.CameraZoom"), &[1.]);
    close(&values(&mut e, "v.AmbientLight"), &[0.4]);
    close(&values(&mut e, "v.DiffuseLight"), &[0.6]);
    for (property, default) in [
        ("BackgroundGradient", "on"),
        ("Lighting", "on"),
        ("OrientationAxes", "on"),
        ("Box", "off"),
        ("ScaleBar", "off"),
        ("Denoising", "off"),
        ("RenderingQuality", "auto"),
    ] {
        assert!(
            truth(&mut e, &format!("strcmp(v.{property}, '{default}')")),
            "{property}"
        );
    }
    assert!(truth(&mut e, "isempty(v.Title)"));
    assert!(truth(&mut e, "isempty(v.Children)"));
    assert!(truth(&mut e, "isvalid(v)"));

    // The viewer is a new figure: plain background, camera direction as the view.
    let figure = figure(&e);
    assert_eq!(figure.color, [0, 64, 115]);
    assert!(figure.axes.extras.volumes.is_empty());
    assert!(!figure.axes.extras.axis_off);
    // NumPy: view [1, 1, 1].
    close(&figure.axes.view, &[135., 35.26438968275466]);
}

#[test]
fn viewer_properties_are_set_by_name_value_dot_and_set() {
    let mut e = Engine::default();
    // The reference page example: viewer3d(BackgroundColor="green",BackgroundGradient=false).
    run(
        &mut e,
        "v = viewer3d('cameraposition', [0 -5 0], 'OrientationAxes', 'off', \
         BackgroundColor=\"green\", BackgroundGradient=false, Title=\"Scan\");",
    );
    close(&values(&mut e, "v.BackgroundColor"), &[0., 1., 0.]);
    assert!(truth(&mut e, "strcmp(v.BackgroundGradient, 'off')"));
    assert!(truth(&mut e, "strcmp(v.Title, 'Scan')"));
    assert!(truth(&mut e, "strcmp(get(v, 'title'), 'Scan')"));
    {
        let figure = figure(&e);
        assert_eq!(figure.color, [0, 255, 0]);
        assert_eq!(figure.axes.title, "Scan");
        assert!(figure.axes.extras.axis_off);
        close(&figure.axes.view, &[0., 0.]);
    }

    // The handle changes in place: a copy sees the new values.
    run(
        &mut e,
        "w = v; v.CameraPosition = [5 0 0]; v.CameraZoom = 2.5; v.Lighting = false; \
         v.RenderingQuality = 'High'; v.BackgroundColor = '#FF8000'; v.Box = 1; \
         set(v, 'Title', 'Head', 'ScaleBar', 'on', 'AmbientLight', 0.25);",
    );
    close(&values(&mut e, "w.CameraPosition"), &[5., 0., 0.]);
    close(&values(&mut e, "w.CameraZoom"), &[2.5]);
    close(&values(&mut e, "w.AmbientLight"), &[0.25]);
    close(&values(&mut e, "w.BackgroundColor"), &[1., 128. / 255., 0.]);
    for (property, value) in [
        ("Lighting", "off"),
        ("RenderingQuality", "high"),
        ("Box", "on"),
        ("ScaleBar", "on"),
        ("Title", "Head"),
    ] {
        assert!(
            truth(&mut e, &format!("strcmp(w.{property}, '{value}')")),
            "{property}"
        );
    }
    {
        let figure = figure(&e);
        assert_eq!(figure.color, [255, 128, 0]);
        assert_eq!(figure.axes.title, "Head");
        close(&figure.axes.view, &[90., 0.]);
    }

    // A setting that is not a camera property keeps a view chosen with view().
    run(&mut e, "view(20, 40); v.Title = 'Turned';");
    close(&figure(&e).axes.view, &[20., 40.]);

    // get(v) is a struct of every property; properties and isprop list them.
    run(&mut e, "s = get(v); p = properties(v);");
    assert!(truth(
        &mut e,
        "isfield(s, 'CameraZoom') && s.CameraZoom == 2.5"
    ));
    close(&values(&mut e, "numel(p)"), &[18.]);
    assert!(truth(&mut e, "isprop(v, 'RenderingQuality')"));
    assert!(!truth(&mut e, "isprop(v, 'LabelColor')"));
    let shown = e.execute("disp(v)").unwrap().output.join("\n");
    assert!(shown.contains("Viewer with properties:"), "{shown}");
    assert!(shown.contains("CameraZoom: 2.5"), "{shown}");
}

#[test]
fn viewer_rejects_invalid_values_and_opens_no_figure() {
    let mut e = Engine::default();
    for (code, part) in [
        ("viewer3d(BackgroundColor=[1 2 3])", "RGB triplet"),
        ("viewer3d('BackgroundColor', 'nocolor')", "RGB triplet"),
        ("viewer3d('GradientColor', [0.5 0.5])", "RGB triplet"),
        ("viewer3d('CameraPosition', [1 2])", "3-element vector"),
        ("viewer3d('CameraTarget', [1 NaN 3])", "3-element vector"),
        ("viewer3d('CameraUpVector', [0 0 0])", "must not be [0 0 0]"),
        ("viewer3d('CameraZoom', 0)", "positive number"),
        ("viewer3d('CameraZoom', -2)", "positive number"),
        (
            "viewer3d('Lighting', 'maybe')",
            "'on', 'off', true or false",
        ),
        (
            "viewer3d('BackgroundGradient', 2)",
            "'on', 'off', true or false",
        ),
        (
            "viewer3d('RenderingQuality', 'ultra')",
            "'auto', 'low', 'medium' or 'high'",
        ),
        ("viewer3d('AmbientLight', 1.5)", "range [0, 1]"),
        ("viewer3d('Title', 5)", "string or character vector"),
        (
            "viewer3d('Shininess', 1)",
            "unsupported property 'Shininess'; supported: BackgroundColor",
        ),
        ("viewer3d('Title')", "name-value pairs"),
        ("viewer3d(5)", "viewer3d(parent) is not supported yet"),
        ("viewer3d('Parent', 1)", "Parent is not supported yet"),
        ("[a, b] = viewer3d()", "too many output arguments"),
    ] {
        let message = error(&mut e, code);
        assert!(message.contains(part), "{code}: {message}");
        assert_eq!(e.figures().count(), 0, "{code}");
    }

    run(&mut e, "v = viewer3d;");
    for (code, part) in [
        ("v.Children = 1", "Children is read-only"),
        ("v.Parent = 1", "Parent cannot be changed"),
        ("v.CameraZoom = [1 2]", "positive number"),
        ("set(v, 'Lighting')", "name-value pairs"),
        ("v.Nope", "'Nope'"),
        ("get(v, 'Nope')", "unsupported property 'Nope'"),
    ] {
        let message = error(&mut e, code);
        assert!(message.contains(part), "{code}: {message}");
    }
    // A rejected value changes nothing.
    close(&values(&mut e, "v.CameraZoom"), &[1.]);
}

#[test]
fn volshow_with_a_viewer_parent_adds_children() {
    let mut e = Engine::default();
    run(
        &mut e,
        "v = viewer3d(BackgroundColor='black'); A = rand(4,5,6); B = rand(3,3,3); \
         h1 = volshow(A, 'Parent', v); h2 = volshow(B, Parent=v, Colormap='hot');",
    );
    // Both volumes are in the viewer's figure, which keeps its scene settings.
    let dims: Vec<_> = volumes(&e).iter().map(|v| v.dims).collect();
    assert_eq!(dims, [[4, 5, 6], [3, 3, 3]]);
    assert_eq!(figure(&e).color, [0, 0, 0]);
    // Children lists the Volume objects, the newest first.
    close(&values(&mut e, "size(v.Children)"), &[2., 1.]);
    run(&mut e, "c = v.Children; first = c(1); last = c(2);");
    close(&values(&mut e, "size(first.Data)"), &[3., 3., 3.]);
    close(&values(&mut e, "size(last.Data)"), &[4., 5., 6.]);
    assert!(truth(&mut e, "strcmp(class(first), class(h2))"));

    // A Volume moves into a viewer through its Parent property as well.
    run(
        &mut e,
        "figure; h3 = volshow(rand(2,2,2)); set(h3, 'Parent', v);",
    );
    close(&values(&mut e, "numel(v.Children)"), &[3.]);

    let message = error(
        &mut e,
        "h = labelvolshow(ones(2,2,2)); volshow(A, 'Parent', h)",
    );
    assert!(message.contains("not a labelvolshow object"), "{message}");
}

#[test]
fn viewer_close_and_delete_close_the_figure() {
    let mut e = Engine::default();
    run(&mut e, "v = viewer3d; w = viewer3d; u = viewer3d;");
    assert_eq!(e.figures().count(), 3);
    run(&mut e, "close(v);");
    assert_eq!(e.figures().count(), 2);
    run(&mut e, "delete(w);");
    assert_eq!(e.figures().count(), 1);
    assert!(!truth(&mut e, "isvalid(v)"));
    assert!(!truth(&mut e, "isvalid(w)"));
    assert!(truth(&mut e, "isvalid(u)"));
    for code in [
        "v.Title",
        "v.Title = 'x'",
        "get(w, 'Title')",
        "set(w, 'Title', 'x')",
    ] {
        let message = error(&mut e, code);
        assert!(
            message.contains("Invalid or deleted object"),
            "{code}: {message}"
        );
    }
    let message = error(&mut e, "volshow(rand(2,2,2), 'Parent', v)");
    assert!(message.contains("viewer3d window was closed"), "{message}");
    // Closing twice is harmless.
    run(&mut e, "close(v); delete(w);");
    assert_eq!(e.figures().count(), 1);

    // A figure closed from outside invalidates the viewer; its settings stay readable.
    run(&mut e, "close all;");
    assert_eq!(e.figures().count(), 0);
    assert!(!truth(&mut e, "isvalid(u)"));
    assert!(truth(&mut e, "isempty(u.Children)"));
    close(&values(&mut e, "u.CameraZoom"), &[1.]);
    let message = error(&mut e, "volshow(rand(2,2,2), 'Parent', u)");
    assert!(message.contains("viewer3d window was closed"), "{message}");
}

#[test]
fn labelvolshow_defaults_and_label_bookkeeping() {
    let mut e = Engine::default();
    run(&mut e, &format!("{THREE_LABELS} h = labelvolshow(L);"));
    assert!(truth(&mut e, "strcmp(class(h), 'labelvolshow')"));
    // numLabels = 3 distinct values; per-label properties have one row each.
    close(&values(&mut e, "h.LabelsPresent"), &[0., 2., 7.]);
    close(&values(&mut e, "size(h.LabelsPresent)"), &[3., 1.]);
    close(&values(&mut e, "size(h.LabelColor)"), &[3., 3.]);
    close(&values(&mut e, "size(h.LabelOpacity)"), &[3., 1.]);
    close(&values(&mut e, "size(h.LabelVisibility)"), &[3., 1.]);
    // labelvolshow page: opaque and visible "for all labels except label 0".
    close(&values(&mut e, "h.LabelOpacity"), &[0., 1., 1.]);
    close(&values(&mut e, "h.LabelVisibility"), &[0., 1., 1.]);
    assert!(truth(&mut e, "islogical(h.LabelVisibility)"));
    // Default colours (MatRust choice, the reference is random): black for
    // label 0, then the fixed overlay palette in label order.
    close(
        &values(&mut e, "h.LabelColor"),
        &[0., 0., 0.85, 0., 0.447, 0.325, 0., 0.741, 0.098],
    );
    // labelvolshow page defaults.
    close(&values(&mut e, "h.BackgroundColor"), &[0.3, 0.75, 0.93]);
    close(&values(&mut e, "h.CameraPosition"), &[4., 4., 2.5]);
    close(&values(&mut e, "h.CameraUpVector"), &[0., 0., 1.]);
    close(&values(&mut e, "h.CameraTarget"), &[0., 0., 0.]);
    close(&values(&mut e, "h.CameraViewAngle"), &[15.]);
    close(&values(&mut e, "h.ScaleFactors"), &[1., 1., 1.]);
    close(&values(&mut e, "h.VolumeOpacity"), &[0.5]);
    close(&values(&mut e, "h.VolumeThreshold"), &[0.4]);
    assert!(truth(&mut e, "h.InteractionsEnabled"));
    // "The default is false when the object contains only a labeled volume."
    assert!(!truth(&mut e, "h.ShowIntensityVolume"));
    close(&values(&mut e, "numel(properties(h))"), &[15.]);

    let figure = figure(&e);
    assert_eq!(figure.color, [77, 191, 237]);
    // NumPy: view [4, 4, 2.5].
    close(&figure.axes.view, &[135., 23.842636023792362]);
    let [volume] = &figure.axes.extras.volumes[..] else {
        panic!("one volume");
    };
    assert_eq!(volume.dims, [4, 5, 3]);
    // The overlay holds the index of each voxel's label in LabelsPresent.
    let overlay = volume.overlay_data.as_ref().unwrap();
    assert_eq!(&overlay.data[..4], [1., 1., 2., 3.]);
    assert_eq!(*volume.overlay_alphamap, [0., 1., 1.]);
    assert_eq!(volume.overlay_colormap.len(), 3);
    // Labels alone: the data volume is not drawn.
    assert!(volume.alphamap.iter().all(|&a| a == 0.));
}

#[test]
fn labelvolshow_embeds_the_intensity_volume() {
    let mut e = Engine::default();
    run(&mut e, &format!("{THREE_LABELS} h = labelvolshow(L, V);"));
    // "The default is true when the object contains both a labeled volume and
    // an intensity volume."
    assert!(truth(&mut e, "h.ShowIntensityVolume"));
    {
        let [volume] = volumes(&e) else {
            panic!("one volume");
        };
        assert_eq!(volume.data_limits, [0., 4.]);
        assert_eq!(&volume.data[..5], [0., 0., 0., 0., 1.]);
        // Below VolumeThreshold 0.4 of the range: opacity 0; above: VolumeOpacity 0.5.
        assert_eq!(volume.alphamap.len(), 256);
        assert!(volume.alphamap[..102].iter().all(|&a| a == 0.));
        assert!(volume.alphamap[102..].iter().all(|&a| a == 0.5));
        // Embedded labels are opaque where visible (LabelOpacity does not apply).
        assert_eq!(*volume.overlay_alphamap, [0., 1., 1.]);
    }

    run(
        &mut e,
        "h.VolumeThreshold = 0.8; h.VolumeOpacity = 1; h.LabelOpacity = [0; 0.5; 0.25]; \
         h.ScaleFactors = [1 1 2];",
    );
    {
        let [volume] = volumes(&e) else {
            panic!("one volume");
        };
        assert!(volume.alphamap[..204].iter().all(|&a| a == 0.));
        assert!(volume.alphamap[204..].iter().all(|&a| a == 1.));
        assert_eq!(*volume.overlay_alphamap, [0., 1., 1.]);
        assert_eq!(volume.transformation, [1., 1., 2.]);
    }

    // Labels alone: the data is hidden and LabelOpacity applies.
    run(&mut e, "h.ShowIntensityVolume = false;");
    {
        let [volume] = volumes(&e) else {
            panic!("one volume");
        };
        assert!(volume.alphamap.iter().all(|&a| a == 0.));
        assert_eq!(*volume.overlay_alphamap, [0., 0.5, 0.25]);
    }
    run(&mut e, "h.ShowIntensityVolume = true;");
    let [volume] = volumes(&e) else {
        panic!("one volume");
    };
    assert_eq!(&volume.data[..5], [0., 0., 0., 0., 1.]);
    assert_eq!(*volume.overlay_alphamap, [0., 1., 1.]);
}

#[test]
fn labelvolshow_rejects_invalid_values_and_draws_nothing() {
    let mut e = Engine::default();
    run(&mut e, THREE_LABELS);
    for (code, part) in [
        // LabelColor: numLabels-by-3, values in [0, 1].
        (
            "labelvolshow(L, 'LabelColor', [1 0 0; 0 1 0])",
            "numLabels-by-3 matrix with values in [0, 1]; L has 3 labels",
        ),
        (
            "labelvolshow(L, 'LabelColor', ones(3, 2))",
            "numLabels-by-3",
        ),
        (
            "labelvolshow(L, 'LabelColor', [1 0 0; 0 1 0; 0 0 1.5])",
            "numLabels-by-3",
        ),
        ("labelvolshow(L, 'LabelColor', 'red')", "numLabels-by-3"),
        // LabelOpacity: numLabels-by-1, values in [0, 1].
        (
            "labelvolshow(L, 'LabelOpacity', [0; 1; 1.5])",
            "LabelOpacity values must be in the range [0, 1]",
        ),
        (
            "labelvolshow(L, 'LabelOpacity', [0; -0.1; 1])",
            "LabelOpacity values must be in the range [0, 1]",
        ),
        (
            "labelvolshow(L, 'LabelOpacity', [0; 1])",
            "LabelOpacity must be a numLabels-by-1 vector; L has 3 labels",
        ),
        (
            "labelvolshow(L, 'LabelVisibility', [true; false])",
            "LabelVisibility must be a numLabels-by-1 vector",
        ),
        (
            "labelvolshow(L, 'LabelVisibility', [0; 2; 1])",
            "logical vector",
        ),
        (
            "labelvolshow(L, V, 'VolumeOpacity', 1.2)",
            "VolumeOpacity must be a number in the range [0, 1]",
        ),
        (
            "labelvolshow(L, V, 'VolumeThreshold', -0.1)",
            "VolumeThreshold must be a number in the range [0, 1]",
        ),
        (
            "labelvolshow(L, 'ShowIntensityVolume', true)",
            "needs an intensity volume",
        ),
        ("labelvolshow(L, 'CameraViewAngle', 180)", "range [0, 180)"),
        (
            "labelvolshow(L, 'ScaleFactors', [1 0 1])",
            "positive numbers",
        ),
        (
            "labelvolshow(L, 'BackgroundColor', [0.5 0.5])",
            "RGB triplet",
        ),
        (
            "labelvolshow(L, 'LabelsPresent', [0; 1; 2])",
            "LabelsPresent is read-only",
        ),
        (
            "labelvolshow(L, 'Colormap', 'jet')",
            "unsupported property 'Colormap'; supported: BackgroundColor",
        ),
        (
            "labelvolshow(L, 'Parent', 99)",
            "Parent must be a figure handle",
        ),
        ("labelvolshow(L, 'LabelColor')", "expected labelvolshow(L)"),
        ("labelvolshow()", "expected labelvolshow(L)"),
        (
            "labelvolshow(L, V(:,:,1:2))",
            "L and V must be the same size ([4 5 3] and [4 5 2])",
        ),
        ("labelvolshow(ones(4, 5))", "L must be a nonempty 3-D array"),
        (
            "labelvolshow(L, ones(4, 5))",
            "V must be a nonempty 3-D array",
        ),
        ("labelvolshow(L + NaN)", "finite label values"),
        (
            "labelvolshow(L * 1i + 1i)",
            "complex input is not supported",
        ),
        (
            "labelvolshow(reshape(1:5000, 10, 50, 10))",
            "more than 4096 distinct labels",
        ),
    ] {
        let message = error(&mut e, code);
        assert!(message.contains(part), "{code}: {message}");
        assert_eq!(e.figures().count(), 0, "{code}");
    }

    run(&mut e, "h = labelvolshow(L, V);");
    for (code, part) in [
        ("h.LabelColor = [1 0 0]", "numLabels-by-3"),
        ("h.LabelOpacity(2) = 2", "range [0, 1]"),
        ("h.LabelOpacity(5) = 1", "numLabels-by-1"),
        ("h.VolumeOpacity = 'high'", "range [0, 1]"),
        ("h.LabelsPresent = [1; 2; 3]", "read-only"),
        ("h.Parent = 1", "Parent cannot be changed"),
        ("close(h)", "no window of its own"),
        ("h.Nope", "'Nope'"),
    ] {
        let message = error(&mut e, code);
        assert!(message.contains(part), "{code}: {message}");
    }
    close(&values(&mut e, "h.LabelOpacity"), &[0., 1., 1.]);
}

#[test]
fn labelvolshow_paints_label_colours() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("{TWO_LABELS} h = labelvolshow(L, LabelColor=[1 0 0; 0 0 1]); view(0, 90);"),
    );
    close(&values(&mut e, "h.LabelsPresent"), &[3., 5.]);
    close(&values(&mut e, "h.LabelOpacity"), &[1., 1.]);
    let paint = |e: &Engine| {
        let figure = figure(e);
        let (w, h, pixels) = render_volume(&figure.axes.extras.volumes[0], figure.axes.view, None);
        assert_eq!((w, h), (4, 4));
        pixels
    };
    // Along z every ray meets one label: its colour, fully opaque.
    let pixels = paint(&e);
    for row in 0..4 {
        let want = if row < 2 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        for col in 0..4 {
            assert_eq!(pixels[row * 4 + col], want, "row {row}, column {col}");
        }
    }

    // Per-label changes through indexing: recolour label 5, hide label 3.
    run(
        &mut e,
        "h.LabelColor(2,:) = [0 1 0]; h.LabelVisibility(1) = false;",
    );
    close(&values(&mut e, "h.LabelColor"), &[1., 0., 0., 1., 0., 0.]);
    close(&values(&mut e, "h.LabelVisibility"), &[0., 1.]);
    let pixels = paint(&e);
    for row in 0..4 {
        let want = if row < 2 {
            [0, 0, 0, 0]
        } else {
            [0, 255, 0, 255]
        };
        for col in 0..4 {
            assert_eq!(pixels[row * 4 + col], want, "row {row}, column {col}");
        }
    }

    // Integer and logical label volumes: labels are the distinct values.
    run(
        &mut e,
        "close all; a = labelvolshow(uint8(L)); b = labelvolshow(L > 3); c = labelvolshow(-L);",
    );
    close(&values(&mut e, "a.LabelsPresent"), &[3., 5.]);
    close(&values(&mut e, "b.LabelsPresent"), &[0., 1.]);
    close(&values(&mut e, "c.LabelsPresent"), &[-5., -3.]);
    // A categorical volume is labeled by its category codes.
    run(&mut e, "d = labelvolshow(categorical(L));");
    close(&values(&mut e, "d.LabelsPresent"), &[1., 2.]);
    // Without hold each call replaces the axes content, like volshow.
    assert_eq!(volumes(&e).len(), 1);
}

#[test]
fn labelvolshow_parent_delete_and_closed_display() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "{TWO_LABELS} f = figure; g = figure; h = labelvolshow(L, 'Parent', f, \
             'BackgroundColor', 'k'); p = h.Parent;"
        ),
    );
    // The volume is drawn in figure f, not in the current figure g.
    let drawn: Vec<_> = e
        .figures()
        .map(|(_, figure)| (figure.axes.extras.volumes.len(), figure.color))
        .collect();
    assert_eq!(drawn.len(), 2);
    assert!(drawn.contains(&(1, [0, 0, 0])), "{drawn:?}");
    assert!(truth(&mut e, "isvalid(h)"));
    assert!(truth(&mut e, "strcmp(class(p), class(f))"));

    run(&mut e, "delete(h);");
    assert!(e.figures().all(|(_, f)| f.axes.extras.volumes.is_empty()));
    assert_eq!(e.figures().count(), 2);
    assert!(!truth(&mut e, "isvalid(h)"));
    let message = error(&mut e, "h.LabelColor");
    assert!(message.contains("Invalid or deleted object"), "{message}");

    // A display closed from outside keeps its settings, which still validate.
    run(
        &mut e,
        "k = labelvolshow(L); close all; k.LabelOpacity = [0.5; 0.25];",
    );
    assert!(!truth(&mut e, "isvalid(k)"));
    close(&values(&mut e, "k.LabelOpacity"), &[0.5, 0.25]);
    assert!(truth(&mut e, "isempty(k.Parent)"));
    let message = error(&mut e, "k.LabelOpacity = [2; 0]");
    assert!(message.contains("range [0, 1]"), "{message}");
    assert_eq!(e.figures().count(), 0);
}

#[test]
fn labelvolshow_rejects_wide_int64_labels() {
    let mut e = Engine::default();
    let message = error(
        &mut e,
        "L = zeros(2,2,2,'int64'); L(1) = intmax('int64'); labelvolshow(L)",
    );
    assert!(message.contains("above 2^53"), "{message}");
    // Exact int64 labels below 2^53 still work.
    run(
        &mut e,
        "L = zeros(2,2,2,'int64'); L(1) = 2^53; h = labelvolshow(L);",
    );
    assert_eq!(values(&mut e, "h.LabelsPresent"), [0., 2f64.powi(53)]);
}
