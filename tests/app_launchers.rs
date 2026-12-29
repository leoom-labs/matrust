use matrust::{Array, Engine};

fn numeric(a: Array) -> Vec<f64> {
    match a {
        Array::Numeric(m) => m.data().to_vec(),
        _ => panic!("expected a numeric array"),
    }
}

#[test]
fn user_launcher_functions_keep_output_targets_and_input_names() {
    let function = "function [a,b] = imtool(x)
        assert(nargout == 2);
        a = x;
        if x == 3
            b = inputname(1);
        end
    end";
    let calls =
        "[v,~] = imtool(2); source = 3; [w,name] = imtool(source); assert(strcmp(name,'source'));";
    let folder = tempfile::tempdir().unwrap();
    let apps = folder.path().join("apps");
    std::fs::create_dir(&apps).unwrap();
    std::fs::write(apps.join("imtool.m"), function).unwrap();

    for (location, cwd, script) in [
        ("local", folder.path(), format!("{calls}\n{function}")),
        ("cwd", apps.as_path(), calls.to_owned()),
        (
            "addpath",
            folder.path(),
            format!("addpath('apps'); {calls}"),
        ),
    ] {
        let mut engine = Engine::default();
        engine.set_current_folder(cwd).unwrap();
        engine
            .execute(&script)
            .unwrap_or_else(|error| panic!("{location}: {error}"));
        assert_eq!(engine.variables["v"].data(), &[2.], "{location}");
        assert_eq!(engine.variables["w"].data(), &[3.], "{location}");
    }
}

#[test]
fn launcher_counts_expanded_inputs() {
    let mut engine = Engine::default();
    for (call, expected) in [
        ("C={}; imtool(C{:})", "imtool requires the desktop"),
        (
            "wrapper()\nfunction wrapper(varargin)\nimtool(varargin{:});\nend",
            "imtool requires the desktop",
        ),
        ("C={}; [x,y]=imtool(C{:})", "imtool: expected no outputs"),
        (
            "C={1,2}; imtool(C{:})",
            "imtool display range must be two finite increasing values",
        ),
        (
            "C={1,2}; fvtool(C{:})",
            "fvtool with arguments is not supported; call fvtool with no inputs",
        ),
    ] {
        let error = engine.execute(call).unwrap_err();
        assert!(error.ends_with(expected), "{call}: {error}");
    }
}

#[test]
fn indirect_launcher_calls_use_requested_output_count() {
    let mut engine = Engine::default();
    engine.execute("h=@imtool;").unwrap();
    for call in ["h()", "feval('imtool')", "feval(h)"] {
        let error = engine.execute(call).unwrap_err();
        assert!(
            error.ends_with("imtool requires the desktop"),
            "{call}: {error}"
        );
        let error = engine.execute(&format!("x = {call};")).unwrap_err();
        assert!(
            error.ends_with("imtool: expected no outputs"),
            "{call}: {error}"
        );
        let presentation = matrust::engine::app_launchers::present();
        engine.execute(call).unwrap();
        let launches = presentation.take();
        assert_eq!(launches.len(), 1, "{call}");
        assert_eq!(
            launches[0],
            matrust::engine::app_launchers::Launch::App(matrust::session::ToolTab::ImageViewer)
        );
    }
}

#[test]
fn app_launchers_require_the_desktop_and_no_inputs_or_outputs() {
    let mut engine = Engine::default();
    engine.execute("obj = inputParser;").unwrap();
    for name in [
        "signalAnalyzer",
        "fvtool",
        "windowDesigner",
        "signalMultiresolutionAnalyzer",
        "waveletSignalDenoiser",
        "waveletTimeFrequencyAnalyzer",
        "pidTuner",
        "controlSystemDesigner",
        "linearSystemAnalyzer",
        "modelReducer",
        "systemIdentification",
        "curveFitter",
        "cftool",
        "splineTool",
        "distributionFitter",
        "disttool",
        "randtool",
        "classificationLearner",
        "regressionLearner",
        "imageViewer",
        "imtool",
        "imageSegmenter",
        "colorThresholder",
        "imageRegionAnalyzer",
        "imageBatchProcessor",
        "dataCleaner",
        "uiimport",
    ] {
        for call in [name.to_owned(), format!("{name}()")] {
            let error = engine.execute(&call).unwrap_err();
            assert!(
                error.ends_with(&format!("{name} requires the desktop")),
                "{call}: {error}"
            );
        }
        // imtool/imageViewer take image inputs: see the tests below.
        let image_app = matches!(name, "imtool" | "imageViewer");
        for call in [
            format!("{name}(1)"),
            format!("{name}(obj)"),
            format!("{name}(zeros(2,2,3))"),
            format!("{name} filename"),
        ] {
            if image_app {
                continue;
            }
            let error = engine.execute(&call).unwrap_err();
            assert!(
                error.ends_with(&format!(
                    "{name} with arguments is not supported; call {name} with no inputs"
                )),
                "{call}: {error}"
            );
        }
        for call in [format!("x = {name}()"), format!("[x,y] = {name}()")] {
            let error = engine.execute(&call).unwrap_err();
            assert!(
                error.ends_with(&format!("{name}: expected no outputs")),
                "{call}: {error}"
            );
        }
        engine.execute(&format!("code = exist('{name}');")).unwrap();
        assert_eq!(engine.variables["code"].data(), &[5.], "{name}");
        let which = engine
            .execute(&format!("which {name}"))
            .unwrap()
            .output
            .join("\n");
        assert!(
            which.contains("built-in (") && which.ends_with(&format!("{name})")),
            "{name}: {which}"
        );
    }
}

/// imtool doc page Syntax + Name-Value (imageViewer takes the same forms):
/// argument errors at the call, also without the desktop (-batch).
#[test]
fn image_viewer_launchers_check_arguments_at_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("gray.png");
    let png = png.to_str().unwrap().replace('\'', "''");
    let mut engine = Engine::default();
    engine
        .execute(&format!(
            "obj = inputParser; imwrite(uint8(magic(4)*10), '{png}'); file = '{png}'; zoom = 'fit';"
        ))
        .unwrap();
    for name in ["imtool", "imageViewer"] {
        for (call, expected) in [
            (
                "magic(4),[3 1]",
                "display range must be two finite increasing values",
            ),
            (
                "magic(4),[1 NaN]",
                "display range must be two finite increasing values",
            ),
            (
                "magic(4),'DisplayRange',[2 2]",
                "DisplayRange must be two finite increasing values",
            ),
            (
                "magic(4),'DisplayRange','x'",
                "DisplayRange must be numeric",
            ),
            (
                "uint8(magic(4)),[0 0 2; 1 1 1]",
                "Colormap values must be in the range [0, 1]",
            ),
            (
                "uint8(magic(4)),'Colormap',[0 0; 1 1]",
                "Colormap must be an m-by-3 matrix",
            ),
            (
                "rand(4,4,3),gray(4)",
                "a colormap needs an M-by-N indexed image",
            ),
            (
                "magic(4),'Foo',1",
                "unsupported option 'foo' (supported: Colormap, DisplayRange, InitialMagnification, Interpolation)",
            ),
            (
                "magic(4),'InitialMagnification','huge'",
                "InitialMagnification must be 'adaptive', 'fit' or a positive finite scalar",
            ),
            (
                "magic(4),'InitialMagnification',-5",
                "InitialMagnification must be 'adaptive', 'fit' or a positive finite scalar",
            ),
            (
                "magic(4),'Interpolation','cubic'",
                "Interpolation must be 'nearest' or 'bilinear'",
            ),
            (
                "magic(4),'DisplayRange'",
                "name-value arguments must come in pairs",
            ),
            (
                "int16(magic(4))",
                "expected a real M-by-N or M-by-N-by-3 uint8, uint16, single, double or logical image",
            ),
            (
                "complex(magic(4),1)",
                "expected a real M-by-N or M-by-N-by-3 uint8, uint16, single, double or logical image",
            ),
            (
                "zeros(2,2,2)",
                "expected a real M-by-N or M-by-N-by-3 uint8, uint16, single, double or logical image",
            ),
            (
                "obj",
                "expected a real M-by-N or M-by-N-by-3 uint8, uint16, single, double or logical image",
            ),
            ("1,2,3", "or {name}(filename), then Name,Value pairs"),
            (
                "string(missing)",
                "text inputs must be character vectors or nonmissing string scalars",
            ),
            (
                "[\"a.png\" \"b.png\"]",
                "text inputs must be character vectors or nonmissing string scalars",
            ),
            (
                "magic(4),\"Interpolation\",\"cubic\"",
                "Interpolation must be 'nearest' or 'bilinear'",
            ),
        ] {
            let call = format!("{name}({call})");
            let error = engine.execute(&call).unwrap_err();
            let expected = expected.replace("{name}", name);
            assert!(error.ends_with(&expected), "{call}: {error}");
            assert!(!error.contains("requires the desktop"), "{call}: {error}");
        }
        let missing = dir.path().join("missing_1209.png");
        let call = format!(
            "{name}('{}')",
            missing.to_str().unwrap().replace('\'', "''")
        );
        let error = engine.execute(&call).unwrap_err();
        assert!(!error.contains("requires the desktop"), "{call}: {error}");
        for valid in [
            "uint8(magic(4)*10),[20 100]".to_owned(),
            "magic(4),[]".into(),
            "magic(4),'DisplayRange',[]".into(),
            "rand(4,5,3)".into(),
            "true(3,4)".into(),
            "uint8([0 1; 1 0]),[0 0 0; 1 0 0]".into(),
            "magic(4),'Colormap',gray(8)".into(),
            "magic(4),'InitialMagnification',200".into(),
            "magic(4),'InitialMagnification','fit'".into(),
            "magic(4),InitialMagnification='adaptive',Interpolation='bilinear'".into(),
            format!("'{png}'"),
            format!("'{png}',[20 100]"),
            // String scalars and stored text mean the same as char literals.
            format!("\"{}\"", png.replace("''", "'")),
            format!("string('{png}'),[20 100]"),
            "file".into(),
            "magic(4),\"InitialMagnification\",\"fit\"".into(),
            "magic(4),InitialMagnification=\"adaptive\",Interpolation=\"bilinear\"".into(),
            "magic(4),'InitialMagnification',zoom".into(),
        ] {
            let call = format!("{name}({valid})");
            let error = engine.execute(&call).unwrap_err();
            assert!(
                error.ends_with(&format!("{name} requires the desktop")),
                "{call}: {error}"
            );
            let error = engine.execute(&format!("x = {call};")).unwrap_err();
            assert!(
                error.ends_with(&format!("{name}: expected no outputs")),
                "{call}: {error}"
            );
        }
    }
}

/// The image payload sits next to the launch record; no workspace variables.
/// magic(4) holds 1..16 (published magic-square definition, Octave magic).
#[test]
fn image_viewer_launch_payload_carries_the_call() {
    use matrust::engine::app_launchers::{ImageSource, Launch, Magnification};
    use matrust::session::ToolTab;
    let mut engine = Engine::default();
    let presentation = matrust::engine::app_launchers::present();
    engine
        .execute("imtool(uint8(magic(4)*10),[20 100],'InitialMagnification',200)")
        .unwrap();
    let requests = presentation.take();
    assert_eq!(requests.launches, [Launch::App(ToolTab::ImageViewer)]);
    let image = requests.image.unwrap();
    assert_eq!(image.display_range, Some([20., 100.]));
    assert_eq!(image.magnification, Magnification::Percent(200.));
    let ImageSource::Array(array) = &image.source else {
        panic!("array source");
    };
    assert_eq!((array.class(), &array.dims()[..]), ("uint8", &[4, 4][..]));
    assert!(engine.variables.is_empty(), "no hidden variables");

    for (call, range) in [
        ("imageViewer(magic(4),[])", Some([1., 16.])),
        ("imtool(magic(4),'DisplayRange',[])", Some([1., 16.])),
        // [] is [min(I(:)) max(I(:))] (imtool/imageViewer doc), equal
        // endpoints of a constant image included.
        ("imtool(uint8(ones(3)),[])", Some([1., 1.])),
        ("imtool(7*ones(2),[])", Some([7., 7.])),
        ("imtool(7*ones(2),'DisplayRange',[])", Some([7., 7.])),
        ("imageViewer(7*ones(2),[])", Some([7., 7.])),
        ("imageViewer(7*ones(2),'DisplayRange',[])", Some([7., 7.])),
        ("imtool(magic(4))", None),
        // Truecolor and indexed images have no display range.
        ("imtool(rand(3,3,3),[0 0.5])", None),
        (
            "imtool(uint8([0 1]),[0 0 0; 1 1 1],'DisplayRange',[0 1])",
            None,
        ),
    ] {
        engine.execute(call).unwrap();
        let image = presentation.take().image.unwrap();
        assert_eq!(image.display_range, range, "{call}");
        assert_eq!(image.magnification, Magnification::Adaptive, "{call}");
    }

    engine
        .execute("imtool(uint8([0 1; 2 1]), [0 0 0; 1 0 0; 0 0 1], 'InitialMagnification', 'fit')")
        .unwrap();
    let image = presentation.take().image.unwrap();
    let map = image.map.unwrap();
    assert_eq!(&map.dims()[..], &[3, 3]);
    assert_eq!(numeric(map), [0., 1., 0., 0., 0., 0., 0., 0., 1.]);
    assert!(image.colormap.is_none());
    assert_eq!(image.magnification, Magnification::Fit);

    // 'Colormap' colours an intensity image and replaces an indexed image's map.
    engine
        .execute("imtool(magic(4),'Colormap',[0 0 0; 1 0 0])")
        .unwrap();
    let image = presentation.take().image.unwrap();
    assert!(image.map.is_none());
    assert_eq!(numeric(image.colormap.unwrap()), [0., 1., 0., 0., 0., 0.]);
    engine
        .execute("imtool(uint8([0 1]),[0 0 0; 1 1 1],'Colormap',[1 0 0; 0 1 0])")
        .unwrap();
    let image = presentation.take().image.unwrap();
    assert_eq!(numeric(image.map.unwrap()), [1., 0., 0., 1., 0., 0.]);
    assert!(image.colormap.is_none());

    // A later call without inputs keeps the viewer's image, also one queued
    // earlier in the same job; other windows do not touch it.
    for (call, launches) in [
        ("imtool([0 1]); imtool", 1),
        ("imageViewer([0 1]); imageViewer", 1),
        ("imtool([0 1]); imageViewer", 1),
        ("imtool([0 1]); imtool; imageSegmenter; imtool", 2),
    ] {
        engine.execute(call).unwrap();
        let requests = presentation.take();
        assert_eq!(requests.len(), launches, "{call}");
        let image = requests.image.expect(call);
        let ImageSource::Array(array) = &image.source else {
            panic!("array source");
        };
        assert_eq!(numeric(array.clone()), [0., 1.], "{call}");
    }
    engine.execute("imtool").unwrap();
    assert!(presentation.take().image.is_none());
    engine.execute("imtool(magic(4)); imageSegmenter").unwrap();
    let requests = presentation.take();
    assert_eq!(requests.len(), 2);
    assert!(requests.image.is_some());
    assert!(engine.variables.is_empty(), "no hidden variables");
}

#[test]
fn image_viewer_launch_reads_files_at_the_call() {
    use matrust::engine::app_launchers::ImageSource;
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::default();
    engine.set_current_folder(dir.path()).unwrap();
    engine
        .execute("imwrite(uint8(magic(4)*10), 'gray.png'); clear")
        .unwrap();
    let presentation = matrust::engine::app_launchers::present();
    engine.execute("imtool('gray.png', [])").unwrap();
    let image = presentation.take().image.unwrap();
    let ImageSource::File(path) = &image.source else {
        panic!("file source");
    };
    assert_eq!(
        path.canonicalize().unwrap(),
        dir.path().join("gray.png").canonicalize().unwrap()
    );
    // [] on the file's pixels: magic(4)*10 spans 10..160.
    assert_eq!(image.display_range, Some([10., 160.]));
    assert!(image.map.is_none());
    assert!(engine.variables.is_empty(), "no hidden variables");
    for call in [
        "imtool(\"gray.png\", [])",
        "imageViewer(string('gray.png'), [])",
        "f = 'gray.png'; imtool(f, [])",
        "feval('imtool', \"gray.png\", [])",
        "h = @imageViewer; h('gray.png', [])",
    ] {
        engine.execute(call).unwrap();
        let image = presentation.take().image.expect(call);
        assert!(
            matches!(&image.source, ImageSource::File(file) if file == path),
            "{call}"
        );
        assert_eq!(image.display_range, Some([10., 160.]), "{call}");
    }
}

/// App commands with their own presentation hook, and their arity errors.
const HOOK_LAUNCHERS: &[(&str, &str)] = &[
    ("nnstart", "expected no inputs or outputs"),
    ("nftool", "expected no inputs or outputs"),
    ("nprtool", "expected no inputs or outputs"),
    ("nctool", "expected no inputs or outputs"),
    ("ntstool", "expected no inputs or outputs"),
    ("bertool", "expected no inputs or outputs"),
    ("wirelessWaveformGenerator", "expected no inputs or outputs"),
    ("econometricModeler", "expected no inputs or outputs"),
    (
        "fuzzyLogicDesigner",
        "expected zero or one input and no outputs",
    ),
    ("mpcDesigner", "expected zero or one input and no outputs"),
    ("appdesigner", "expected zero or one input and no outputs"),
    ("dicomBrowser", "Too many output arguments."),
    ("implay", "expected zero, one or two inputs and no outputs"),
    ("registrationEstimator", "and no outputs"),
    ("cameraCalibrator", "and no outputs"),
    ("volumeViewer", "and no outputs"),
    ("pdeModeler", "and no outputs"),
];

#[test]
fn hook_launchers_called_indirectly_request_no_output() {
    let mut engine = Engine::default();
    for (name, arity) in HOOK_LAUNCHERS {
        engine.execute(&format!("h = @{name};")).unwrap();
        for call in [
            (*name).to_owned(),
            format!("feval('{name}')"),
            "feval(h)".into(),
            "h()".into(),
            format!("g = @() {name}; g()"),
            format!("g = @() {name}(); g()"),
        ] {
            let error = engine.execute(&call).unwrap_err();
            assert!(
                error.ends_with(&format!("{name} requires the desktop")),
                "{call}: {error}"
            );
        }
        for call in [format!("x = feval('{name}');"), "x = h();".into()] {
            let error = engine.execute(&call).unwrap_err();
            assert!(error.ends_with(arity), "{name}: {call}: {error}");
        }
    }
    for call in ["feval('bertool', 1)", "h = @bertool; h(1)"] {
        let error = engine.execute(call).unwrap_err();
        assert!(
            error.ends_with("bertool: expected no inputs or outputs"),
            "{call}: {error}"
        );
    }
}

#[test]
fn hook_launchers_called_indirectly_open_the_app_once() {
    use matrust::engine::{comm_app_hooks, neural_app_hooks};
    use std::{cell::RefCell, rc::Rc};
    let opened = Rc::new(RefCell::new(Vec::new()));
    let (comm, neural, dicom) = (opened.clone(), opened.clone(), opened.clone());
    let _comm = comm_app_hooks::present(move |app| {
        comm.borrow_mut().push(format!("{app:?}"));
        Ok(())
    });
    let _neural = neural_app_hooks::present(move |app| {
        neural.borrow_mut().push(format!("{app:?}"));
        Ok(())
    });
    let _dicom = matrust::present_dicom_browser(move |folder| {
        dicom
            .borrow_mut()
            .push(format!("dicom {}", folder.is_some()));
        Ok(())
    });
    let mut engine = Engine::default();
    engine.execute("ans = 19;").unwrap();
    for (call, expected) in [
        ("feval('bertool')", "Ber"),
        ("h = @wirelessWaveformGenerator; h()", "Waveform"),
        ("g = @() nftool; g()", "Fitting"),
        ("feval(@nnstart)", "Picker"),
        ("feval('dicomBrowser')", "dicom false"),
        ("h = @dicomBrowser; h('sub')", "dicom true"),
    ] {
        engine
            .execute(call)
            .unwrap_or_else(|error| panic!("{call}: {error}"));
        assert_eq!(opened.take(), [expected], "{call}");
    }
    assert_eq!(engine.variables["ans"].data(), &[19.]);
}

/// Argument errors come before the missing desktop, as for imtool. Files are
/// not read without a desktop.
#[test]
fn hook_launchers_check_arguments_before_the_desktop() {
    let mut engine = Engine::default();
    engine
        .execute("plant = tf(1,[1 1]); controller = mpc(plant,0.1); fis = mamfis;")
        .unwrap();
    let app = "appdesigner: file name must be a character vector or nonmissing string scalar";
    let fuzzy = "fuzzyLogicDesigner: expected a mamfis or sugfis object or a file name";
    let mpc = "mpcDesigner: expected an ss, tf, zpk or mpc object";
    for (call, expected) in [
        ("appdesigner(123)", app),
        ("appdesigner(string(missing))", app),
        ("feval('appdesigner',123)", app),
        ("fuzzyLogicDesigner(123)", fuzzy),
        ("fuzzyLogicDesigner(string(missing))", fuzzy),
        ("h = @fuzzyLogicDesigner; h(123)", fuzzy),
        ("mpcDesigner(123)", mpc),
        ("mpcDesigner('plant')", mpc),
        (
            "mpcDesigner(tf(1,[2 1]))",
            "mpcDesigner: store the plant or controller in a workspace variable first",
        ),
        (
            "dicomBrowser(123)",
            "dicomBrowser: folder must be a character vector or string scalar",
        ),
        (
            "dicomBrowser(string(missing))",
            "dicomBrowser: folder must be a nonmissing string scalar",
        ),
        ("appdesigner('MyApp.m')", "appdesigner requires the desktop"),
        (
            "appdesigner(\"MyApp.m\")",
            "appdesigner requires the desktop",
        ),
        (
            "fuzzyLogicDesigner(fis)",
            "fuzzyLogicDesigner requires the desktop",
        ),
        (
            "fuzzyLogicDesigner(\"tipper.fis\")",
            "fuzzyLogicDesigner requires the desktop",
        ),
        ("mpcDesigner(plant)", "mpcDesigner requires the desktop"),
        (
            "mpcDesigner(controller)",
            "mpcDesigner requires the desktop",
        ),
        (
            "feval('mpcDesigner',plant)",
            "mpcDesigner requires the desktop",
        ),
        ("dicomBrowser(\"sub\")", "dicomBrowser requires the desktop"),
    ] {
        let error = engine.execute(call).unwrap_err();
        assert!(error.ends_with(expected), "{call}: {error}");
    }
}
