//! Tests for `imgetfile`, `imputfile`, `imsave`, `immovie`, `imageshow`, and `viewer2d`.
//!
//! Reference sources (never MATLAB):
//! - Function signatures, defaults, property names, and error behaviour: the
//!   public MathWorks Image Processing Toolbox documentation pages for
//!   `imgetfile`, `imputfile`, `imsave`, `immovie`, `imageshow`, and `viewer2d`.
//! - `immovie` frame slicing and uint8 scaling: NumPy, computed by
//!   `bash tool/ref-python.sh tool/refs/image/image_viewers.py`.
//!
//! All tests run headless: file dialogs use a scripted `HostIo` (same pattern as
//! `tests/gui_dialogs.rs`), and viewer objects inspect engine figure state.
use matrust::engine::{DialogReply, DialogRequest};
use matrust::{Engine, HostIo};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Script {
    replies: Arc<Mutex<VecDeque<DialogReply>>>,
    requests: Arc<Mutex<Vec<DialogRequest>>>,
}

struct ScriptedHost(Script);

impl HostIo for ScriptedHost {
    fn read_line(&mut self, _prompt: &str) -> Option<String> {
        None
    }
    fn dialog(&mut self, request: DialogRequest) -> DialogReply {
        let blocks = request.blocks();
        self.0.requests.lock().unwrap().push(request);
        if !blocks {
            return DialogReply::Done;
        }
        self.0
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("a scripted dialog reply")
    }
}

fn scripted_engine(replies: Vec<DialogReply>) -> (Engine, Script) {
    let script = Script::default();
    script.replies.lock().unwrap().extend(replies);
    let mut e = Engine::default();
    e.set_host_io(Some(Box::new(ScriptedHost(script.clone()))));
    (e, script)
}

fn files(folder: &str, names: &[&str], filter: usize) -> DialogReply {
    DialogReply::Files {
        folder: folder.into(),
        names: names.iter().map(|s| (*s).to_owned()).collect(),
        filter,
    }
}

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}

fn check(e: &mut Engine, expr: &str) {
    run(e, &format!("t__ = {expr}; ok__ = double(all(t__(:)));"));
    assert_eq!(e.variables["ok__"].data(), [1.], "{expr}");
}

fn vals(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("z__ = double({expr});"));
    e.variables["z__"].data().to_vec()
}

fn err_of(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "matrust_image_viewers_{}_{}",
        tag,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn imgetfile_single_multiselect_and_cancel() {
    let start = std::env::temp_dir().join("img_start");
    let start_str = start.to_str().unwrap().replace('\'', "''");
    let (mut e, script) = scripted_engine(vec![
        files("/imgs", &["photo.png"], 0),
        DialogReply::Cancelled,
        files("/imgs", &["a.png", "b.jpg"], 0),
        files("/imgs", &["solo.tif"], 0),
        DialogReply::Cancelled,
    ]);

    // Single selection with InitialPath.
    run(
        &mut e,
        &format!("[f, c] = imgetfile('InitialPath', '{start_str}');"),
    );
    let expected = PathBuf::from("/imgs").join("photo.png");
    check(
        &mut e,
        &format!(
            "ischar(f) && strcmp(f, '{}') && islogical(c) && ~c",
            expected.to_str().unwrap()
        ),
    );

    // Cancel in single-select mode -> '' and true.
    run(&mut e, "[f, c] = imgetfile;");
    check(&mut e, "ischar(f) && isempty(f) && islogical(c) && c");

    // MultiSelect = true with 2 files -> 1x2 cell array of full paths.
    run(&mut e, "[f, c] = imgetfile('MultiSelect', true);");
    let exp_a = PathBuf::from("/imgs").join("a.png");
    let exp_b = PathBuf::from("/imgs").join("b.jpg");
    check(&mut e, "iscell(f) && isequal(size(f), [1 2]) && ~c");
    check(
        &mut e,
        &format!(
            "strcmp(f{{1}}, '{}') && strcmp(f{{2}}, '{}')",
            exp_a.to_str().unwrap(),
            exp_b.to_str().unwrap()
        ),
    );

    // MultiSelect = true with 1 file -> still 1x1 cell array per doc.
    run(&mut e, "[f, c] = imgetfile(MultiSelect=true);");
    let exp_solo = PathBuf::from("/imgs").join("solo.tif");
    check(
        &mut e,
        &format!(
            "iscell(f) && isequal(size(f), [1 1]) && strcmp(f{{1}}, '{}') && ~c",
            exp_solo.to_str().unwrap()
        ),
    );

    // Cancel in MultiSelect mode -> {} and true.
    run(&mut e, "[f, c] = imgetfile('MultiSelect', true);");
    check(&mut e, "iscell(f) && isempty(f) && islogical(c) && c");

    // Verify requests sent to host.
    let reqs = script.requests.lock().unwrap();
    assert_eq!(reqs.len(), 5);
    let DialogRequest::OpenFile {
        title,
        filters,
        folder,
        multiple,
        ..
    } = &reqs[0]
    else {
        panic!("expected OpenFile");
    };
    assert_eq!(title, "Open Image");
    assert!(!multiple);
    assert_eq!(folder.as_deref(), Some(start.as_path()));
    assert!(filters[0].patterns.iter().any(|p| p == "*.png"));
    assert!(filters[0].patterns.iter().any(|p| p == "*.jpg"));
    assert!(matches!(
        &reqs[2],
        DialogRequest::OpenFile { multiple: true, .. }
    ));

    // Error paths: bad option, headless host without dialog UI.
    assert!(err_of(&mut e, "imgetfile('Bogus', 1);").contains("unsupported option"));
    let mut headless = Engine::default();
    assert!(err_of(&mut headless, "imgetfile;").contains("dialog UI"));
}

#[test]
fn imputfile_extension_filter_and_cancel() {
    let (mut e, script) = scripted_engine(vec![
        files("/out", &["result.PNG"], 0),
        files("/out", &["noext"], 2), // filter 2 is TIFF (*.tif, *.tiff)
        DialogReply::Cancelled,
    ]);

    // Explicit extension in chosen file name.
    run(&mut e, "[f, ext, c] = imputfile;");
    let exp1 = PathBuf::from("/out").join("result.PNG");
    check(
        &mut e,
        &format!(
            "strcmp(f, '{}') && strcmp(ext, 'png') && islogical(c) && ~c",
            exp1.to_str().unwrap()
        ),
    );

    // Missing extension -> derived from chosen filter index (2 -> tif).
    run(&mut e, "[f, ext, c] = imputfile;");
    let exp2 = PathBuf::from("/out").join("noext.tif");
    check(
        &mut e,
        &format!(
            "strcmp(f, '{}') && strcmp(ext, 'tif') && ~c",
            exp2.to_str().unwrap()
        ),
    );

    // Cancel -> '', '', true.
    run(&mut e, "[f, ext, c] = imputfile;");
    check(&mut e, "isempty(f) && isempty(ext) && islogical(c) && c");

    let reqs = script.requests.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(matches!(&reqs[0], DialogRequest::SaveFile { title, .. } if title == "Save Image"));

    // Invalid arg/output counts.
    assert!(err_of(&mut e, "imputfile(1);").contains("too many input"));
    assert!(err_of(&mut e, "[a,b,c,d] = imputfile;").contains("too many output"));
}

#[test]
fn imsave_roundtrips_cdata_through_imwrite_and_imread() {
    let dir = temp_dir("imsave");
    let dir_str = dir.to_str().unwrap().to_owned();
    let (mut e, _) = scripted_engine(vec![
        files(&dir_str, &["saved_rgb.png"], 0),
        files(&dir_str, &["saved_viewer.png"], 0),
        DialogReply::Cancelled,
    ]);

    // 1. Current image figure (imshow) -> imsave writes PNG, imread matches CData.
    run(
        &mut e,
        "I = uint8(reshape(mod((0:35)*7, 256), 3, 4, 3)); imshow(I);",
    );
    run(&mut e, "[fn1, c1] = imsave;");
    check(&mut e, "~c1 && ischar(fn1) && ~isempty(fn1)");
    run(&mut e, "R1 = imread(fn1);");
    check(&mut e, "isequal(R1, I)");

    // 2. Explicit imageshow handle -> imsave(h) writes PNG, imread matches Data.
    run(
        &mut e,
        "G = uint8([10 40 80; 120 180 240]); h = imageshow(G);",
    );
    run(&mut e, "[fn2, c2] = imsave(h);");
    check(&mut e, "~c2 && ~isempty(fn2)");
    run(&mut e, "R2 = imread(fn2);");
    check(&mut e, "isequal(R2, G)");

    // 3. Cancel returns '' and true.
    run(&mut e, "[fn3, c3] = imsave(h);");
    check(&mut e, "isempty(fn3) && islogical(c3) && c3");

    // 4. No image in figure errors cleanly.
    run(&mut e, "close all;");
    assert!(err_of(&mut e, "imsave;").contains("no image"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn immovie_rgb_and_indexed_match_numpy_slices() {
    // Expected values from: bash tool/ref-python.sh tool/refs/image/image_viewers.py (NumPy).
    let mut e = Engine::default();

    // 1. uint8 RGB multiframe (2 x 3 x 3 x 2).
    run(
        &mut e,
        "RGB = uint8(reshape(0:35, 2, 3, 3, 2)); mov = immovie(RGB);",
    );
    check(
        &mut e,
        "isstruct(mov) && isequal(size(mov), [1 2]) && isa(mov(1).cdata, 'uint8') && isempty(mov(1).colormap)",
    );
    check(
        &mut e,
        "isequal(size(mov(1).cdata), [2 3 3]) && isequal(size(mov(2).cdata), [2 3 3])",
    );
    assert_eq!(
        vals(&mut e, "mov(1).cdata(:)"),
        (0..18).map(f64::from).collect::<Vec<_>>()
    );
    assert_eq!(
        vals(&mut e, "mov(2).cdata(:)"),
        (18..36).map(f64::from).collect::<Vec<_>>()
    );

    // 2. double RGB multiframe in [0, 1] -> converted to uint8 (NumPy reference).
    run(
        &mut e,
        "RGBd = reshape(linspace(0, 1, 24), 2, 2, 3, 2); movd = immovie(RGBd);",
    );
    check(
        &mut e,
        "isa(movd(1).cdata, 'uint8') && isempty(movd(2).colormap)",
    );
    assert_eq!(
        vals(&mut e, "movd(1).cdata(:)"),
        vec![0., 11., 22., 33., 44., 55., 67., 78., 89., 100., 111., 122.]
    );
    assert_eq!(
        vals(&mut e, "movd(2).cdata(:)"),
        vec![
            133., 144., 155., 166., 177., 188., 200., 211., 222., 233., 244., 255.
        ]
    );

    // 3. uint16 RGB multiframe -> converted to uint8 (NumPy reference).
    run(
        &mut e,
        "RGB16 = reshape(uint16([0 32768 65535 16384 49151 257 65535 0 32767 1000 20000 60000]), 2, 1, 3, 2); mov16 = immovie(RGB16);",
    );
    check(&mut e, "isa(mov16(1).cdata, 'uint8')");
    assert_eq!(
        vals(&mut e, "mov16(1).cdata(:)"),
        vec![0., 128., 255., 64., 191., 1.]
    );
    assert_eq!(
        vals(&mut e, "mov16(2).cdata(:)"),
        vec![255., 0., 127., 4., 78., 233.]
    );

    // 4. uint8 indexed multiframe (2 x 3 x 1 x 3) with colormap.
    run(
        &mut e,
        "X = uint8(reshape(0:17, 2, 3, 1, 3)); map = gray(16); movx = immovie(X, map);",
    );
    check(
        &mut e,
        "isequal(size(movx), [1 3]) && isa(movx(1).cdata, 'uint8') && isequal(movx(2).colormap, map)",
    );
    assert_eq!(
        vals(&mut e, "movx(1).cdata(:)"),
        vec![0., 1., 2., 3., 4., 5.]
    );
    assert_eq!(
        vals(&mut e, "movx(2).cdata(:)"),
        vec![6., 7., 8., 9., 10., 11.]
    );
    assert_eq!(
        vals(&mut e, "movx(3).cdata(:)"),
        vec![12., 13., 14., 15., 16., 17.]
    );

    // 5. Single-frame RGB (M x N x 3) and single-frame indexed (M x N).
    run(&mut e, "m1 = immovie(uint8(zeros(3, 4, 3)));");
    check(
        &mut e,
        "isequal(size(m1), [1 1]) && isequal(size(m1(1).cdata), [3 4 3])",
    );
    run(&mut e, "m2 = immovie(ones(3, 4), gray(8));");
    check(
        &mut e,
        "isequal(size(m2), [1 1]) && isequal(size(m2(1).cdata), [3 4])",
    );
}

#[test]
fn immovie_dimension_and_colormap_errors() {
    let mut e = Engine::default();
    assert!(err_of(&mut e, "immovie(zeros(4, 4));").contains("M-by-N-by-3-by-K"));
    assert!(err_of(&mut e, "immovie(zeros(4, 4, 2, 3));").contains("M-by-N-by-3-by-K"));
    assert!(err_of(&mut e, "immovie(zeros(4, 4, 2, 3), gray(8));").contains("M-by-N-by-1-by-K"));
    assert!(err_of(&mut e, "immovie(zeros(4, 4, 1, 2), [0 1]);").contains("colormap"));
    assert!(err_of(&mut e, "immovie(zeros(4, 4, 1, 2), [0 0 2]);").contains("colormap"));
}

#[test]
fn viewer2d_defaults_properties_and_errors() {
    let mut e = Engine::default();
    run(&mut e, "v = viewer2d;");
    check(&mut e, "strcmp(class(v), 'images.ui.graphics2d.Viewer')");
    check(&mut e, "isvalid(v)");
    check(&mut e, "isequal(v.BackgroundColor, [0.94 0.94 0.94])");
    check(&mut e, "isempty(v.Title) && isempty(v.Children)");
    check(
        &mut e,
        "strcmp(v.ScaleBar, 'off') && strcmp(v.ScaleBarUnits, 'px')",
    );
    check(
        &mut e,
        "strcmp(v.OrientationAxes, 'off') && strcmp(v.Visible, 'on')",
    );
    check(
        &mut e,
        "strcmp(v.Interactions, 'all') && isequal(v.CurrentPoint, [0 0])",
    );
    check(&mut e, "strcmp(get(v.Parent, 'Type'), 'figure')");

    // Set via dot syntax and set().
    run(
        &mut e,
        "v.Title = 'Microscopy'; v.BackgroundColor = 'black'; set(v, 'OrientationAxes', 'on', 'ScaleBar', true, 'Tag', 'main');",
    );
    check(&mut e, "strcmp(get(v, 'Title'), 'Microscopy')");
    check(&mut e, "isequal(v.BackgroundColor, [0 0 0])");
    check(
        &mut e,
        "strcmp(v.OrientationAxes, 'on') && strcmp(v.ScaleBar, 'on')",
    );
    check(&mut e, "strcmp(v.Tag, 'main')");

    // Backing figure reflects background color, title, and axes visibility.
    let (_, fig) = e.figures().next().expect("viewer2d figure");
    assert_eq!(fig.color, [0, 0, 0]);
    assert_eq!(fig.axes.title, "Microscopy");
    assert!(!fig.axes.extras.axis_off);

    // Invalid property values and read-only properties error.
    assert!(err_of(&mut e, "v.BackgroundColor = [2 0 0];").contains("BackgroundColor"));
    assert!(err_of(&mut e, "v.Interactions = 'bogus';").contains("Interactions"));
    assert!(err_of(&mut e, "v.CurrentPoint = [1 2];").contains("read-only"));
    assert!(err_of(&mut e, "v.Children = [];").contains("read-only"));
    assert!(err_of(&mut e, "viewer2d('NotAProp', 1);").contains("unsupported property"));

    // Attach to an existing figure.
    run(
        &mut e,
        "f2 = figure; v2 = viewer2d(f2, 'Title', 'Attached');",
    );
    check(
        &mut e,
        "strcmp(v2.Title, 'Attached') && isequal(v2.Parent, f2)",
    );

    // close(v) invalidates handle.
    run(&mut e, "close(v);");
    check(&mut e, "~isvalid(v)");
}

#[test]
fn imageshow_creates_viewer2d_and_roundtrips_properties() {
    let mut e = Engine::default();
    run(
        &mut e,
        "I = uint8([0 64; 128 255]); h = imageshow(I, 'Interpolation', 'linear', 'Tag', 'img1');",
    );
    check(&mut e, "strcmp(class(h), 'images.ui.graphics.Image')");
    check(&mut e, "isvalid(h)");
    check(&mut e, "isequal(h.Data, I)");
    check(&mut e, "isequal(h.DisplayRange, [0 255])");
    check(&mut e, "strcmp(h.DisplayRangeMode, 'auto')");
    check(&mut e, "strcmp(h.Interpolation, 'linear')");
    check(&mut e, "strcmp(h.Visible, 'on') && strcmp(h.Tag, 'img1')");
    check(&mut e, "isequal(size(h.Colormap), [256 3])");

    // Without Parent, imageshow created a viewer2d in a new figure.
    run(&mut e, "p = h.Parent;");
    check(
        &mut e,
        "strcmp(class(p), 'images.ui.graphics2d.Viewer') && isvalid(p)",
    );
    check(&mut e, "isequal(p.Children, h)");

    // Mutate properties via dot and set(), verify figure ImageObject updates.
    run(
        &mut e,
        "h.DisplayRange = [10 200]; set(h, 'Visible', 'off', 'AlphaData', 0.5, 'Interpolation', 'nearest');",
    );
    check(
        &mut e,
        "isequal(h.DisplayRange, [10 200]) && strcmp(h.DisplayRangeMode, 'manual')",
    );
    check(
        &mut e,
        "strcmp(h.Visible, 'off') && h.AlphaData == 0.5 && strcmp(h.Interpolation, 'nearest')",
    );
    let (_, fig) = e.figures().next().expect("imageshow figure");
    assert_eq!(fig.axes.extras.images.len(), 1);
    assert!(!fig.axes.extras.images[0].visible);
    assert_eq!(fig.axes.extras.clim, Some([10., 200.]));

    // DisplayRange = [] switches to data-range.
    run(&mut e, "h.DisplayRange = [];");
    check(
        &mut e,
        "isequal(h.DisplayRange, [0 255]) && strcmp(h.DisplayRangeMode, 'data-range')",
    );
}

#[test]
fn imageshow_parent_child_filename_and_validation() {
    let dir = temp_dir("imageshow_file");
    let png = dir.join("sample.png");
    let png_str = png.to_str().unwrap().replace('\'', "''");

    let mut e = Engine::default();
    run(
        &mut e,
        &format!("A = uint8([1 2; 3 4]); imwrite(A, '{png_str}');"),
    );

    // Explicit viewer2d Parent with two child imageshow objects.
    run(
        &mut e,
        &format!(
            "v = viewer2d('Title', 'Pair'); h1 = imageshow(A, 'Parent', v); h2 = imageshow('{png_str}', 'Parent', v);"
        ),
    );
    check(&mut e, "isequal(h2.Data, A)");
    check(&mut e, "numel(v.Children) == 2");
    check(&mut e, "isequal(h1.Parent, v) && isequal(h2.Parent, v)");
    // Newest child is first in Children.
    check(
        &mut e,
        "isequal(v.Children(1), h2) && isequal(v.Children(2), h1)",
    );

    // Deleting one child removes it from viewer2d.Children.
    run(&mut e, "delete(h2);");
    check(
        &mut e,
        "~isvalid(h2) && isvalid(h1) && numel(v.Children) == 1 && isequal(v.Children, h1)",
    );

    // Validation errors.
    assert!(err_of(&mut e, "imageshow(A, 'Interpolation', 'cubic');").contains("Interpolation"));
    assert!(err_of(&mut e, "imageshow(A, 'DisplayRange', [5 1]);").contains("DisplayRange"));
    assert!(err_of(&mut e, "imageshow(A, 'AlphaData', 1.5);").contains("AlphaData"));
    assert!(err_of(&mut e, "imageshow(A, 'Parent', 123);").contains("viewer2d"));

    // Deleting the viewer invalidates remaining children too.
    run(&mut e, "delete(v);");
    check(&mut e, "~isvalid(v) && ~isvalid(h1)");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn viewer2d_and_imageshow_invalidated_on_parent_close() {
    let mut e = Engine::default();
    run(
        &mut e,
        "v = viewer2d(); h = imageshow(ones(2), 'Parent', v); close(v.Parent);",
    );
    check(&mut e, "~isvalid(v) && ~isvalid(h)");
    assert!(err_of(&mut e, "h.Data = zeros(2);").contains("Invalid or deleted"));
    assert!(err_of(&mut e, "v.Title = 'x';").contains("Invalid or deleted"));
    assert!(err_of(&mut e, "x = h.Data;").contains("Invalid or deleted"));
    assert!(err_of(&mut e, "x = v.Title;").contains("Invalid or deleted"));
    assert!(err_of(&mut e, "get(h, 'Data');").contains("Invalid or deleted"));
    assert!(err_of(&mut e, "get(v, 'Title');").contains("Invalid or deleted"));
    assert!(err_of(&mut e, "properties(v);").contains("Invalid or deleted"));
    assert!(err_of(&mut e, "fieldnames(h);").contains("Invalid or deleted"));

    run(
        &mut e,
        "v2 = viewer2d(); h2 = imageshow(ones(2), 'Parent', v2); delete(v2.Parent);",
    );
    check(&mut e, "~isvalid(v2) && ~isvalid(h2)");
}
