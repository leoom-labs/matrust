//! iptcheckconn, iptcheckmap, iptnum2ordinal, iptgetpref and iptsetpref.
//! Validity rules and ordinals: SciPy ndimage / NumPy references from
//! tool/ref-python.sh tool/refs/image/image_ipt_utils.py (fixture image_ipt_utils.json).
//! Message forms and settings: the public MathWorks function pages (doc examples quoted).
use matrust::{Array, Engine};
use serde_json::Value;

fn refs() -> Value {
    serde_json::from_str(include_str!("fixtures/image/image_ipt_utils.json")).unwrap()
}

fn run(src: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(src).unwrap_or_else(|x| panic!("{src}: {x}"));
    e
}

fn err(e: &mut Engine, src: &str) -> String {
    match e.execute(src) {
        Ok(_) => panic!("{src}: expected an error"),
        Err(x) => x,
    }
}

fn err_has(src: &str, text: &str) {
    let x = err(&mut Engine::default(), src);
    assert!(x.contains(text), "{src} -> {x}\nwanted: {text}");
}

fn text(e: &mut Engine, expr: &str) -> String {
    e.execute(&format!("tmp_text = {expr};"))
        .unwrap_or_else(|x| panic!("{expr}: {x}"));
    match e.array("tmp_text").unwrap() {
        Array::Character(c) => String::from_utf16_lossy(c.units()),
        other => panic!("expected char from `{expr}`, got {other:?}"),
    }
}

fn num(e: &mut Engine, expr: &str) -> f64 {
    e.execute(&format!("tmp_num = double({expr});"))
        .unwrap_or_else(|x| panic!("{expr}: {x}"));
    let v = &e.variables["tmp_num"];
    assert_eq!(v.len(), 1, "{expr} is not scalar");
    v.data()[0]
}

fn yes(e: &mut Engine, expr: &str) {
    assert_eq!(num(e, &format!("isequal({expr}, true)")), 1., "{expr}");
}

/// MATLAB source for a fixture array: column-major data, shape, class.
fn array_src(case: &Value) -> String {
    let data: Vec<String> = case["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| match v {
            Value::Null => "NaN".into(),
            Value::String(s) if s == "inf" => "Inf".into(),
            Value::String(s) if s == "-inf" => "-Inf".into(),
            v => format!("{}", v.as_f64().unwrap()),
        })
        .collect();
    let shape: Vec<String> = case["shape"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_u64().unwrap().to_string())
        .collect();
    let values = if data.is_empty() {
        "zeros(0,0)".into()
    } else {
        format!("[{}]", data.join(" "))
    };
    let shaped = format!("reshape({values}, [{}])", shape.join(" "));
    match case["class"].as_str().unwrap() {
        "double" => shaped,
        class => format!("{class}({shaped})"),
    }
}

const CONN_LEAD: &str =
    "Function MYFUN expected input number 2, conn, to be a valid connectivity specifier.";

fn conn_reason(rule: &str) -> &'static str {
    match rule {
        "type" => "A connectivity specifier must be a real, full numeric or logical array.",
        "scalar" => "A scalar connectivity specifier must be 1, 4, 6, 8, 18, or 26.",
        "size" => "A nonscalar connectivity specifier must be 3-by-3-by- ... -by-3.",
        "values" => "A nonscalar connectivity specifier must contain only 0s and 1s.",
        "center" => "The central element of a connectivity specifier must be nonzero.",
        "symmetry" => "A connectivity specifier must be symmetric about its center.",
        other => panic!("unknown rule {other}"),
    }
}

#[test]
fn iptcheckconn_scipy_numpy_cases_every_rule() {
    // Reference: SciPy generate_binary_structure + NumPy flip (fixture "conn").
    let r = refs();
    let cases = r["conn"].as_array().unwrap();
    assert!(cases.len() >= 45);
    let mut rules = std::collections::BTreeSet::new();
    for case in cases {
        let label = case["label"].as_str().unwrap();
        let rule = case["rule"].as_str().unwrap();
        rules.insert(rule);
        let src = format!("iptcheckconn({}, 'myfun', 'conn', 2)", array_src(case));
        let mut e = Engine::default();
        match (rule, e.execute(&src)) {
            ("ok", Ok(x)) => assert!(x.output.is_empty(), "{label}: printed {:?}", x.output),
            ("ok", Err(x)) => panic!("{label}: {src} -> {x}"),
            (_, Ok(_)) => panic!("{label}: {src} accepted, expected rule {rule}"),
            (_, Err(x)) => {
                let want = format!("{CONN_LEAD} {}", conn_reason(rule));
                assert!(x.contains(&want), "{label}: {x}\nwanted: {want}");
            }
        }
    }
    let all = ["ok", "scalar", "size", "values", "center", "symmetry"];
    assert_eq!(rules.into_iter().collect::<Vec<_>>().len(), all.len());
}

#[test]
fn iptcheckconn_doc_example_types_and_arguments() {
    // Doc example message, quoted from the iptcheckconn page.
    let x = err(
        &mut Engine::default(),
        "iptcheckconn(eye(4),'myfun','myvar',2)",
    );
    assert!(
        x.contains(
            "Function MYFUN expected input number 2, myvar, to be a valid connectivity \
             specifier. A nonscalar connectivity specifier must be 3-by-3-by- ... -by-3."
        ),
        "{x}"
    );
    let reason = conn_reason("type");
    for bad in [
        "'a'",
        "{1}",
        "1+2i",
        "complex(ones(3),0)",
        "struct()",
        "sparse(ones(3))",
    ] {
        err_has(
            &format!("iptcheckconn({bad}, 'myfun', 'conn', 2)"),
            &format!("{CONN_LEAD} {reason}"),
        );
    }
    // FUNC_NAME is upper-cased, VAR_NAME kept, string scalars and integer classes accepted.
    err_has(
        "iptcheckconn(5, \"imDilate\", \"SE\", uint8(3))",
        "Function IMDILATE expected input number 3, SE, to be a valid connectivity specifier. \
         A scalar connectivity specifier must be 1, 4, 6, 8, 18, or 26.",
    );
    err_has(
        "iptcheckconn(5, 'f', 'c', 12)",
        "Function F expected input number 12, c, to be",
    );
    let mut e = run("iptcheckconn(8, \"f\", \"c\", int32(1)); iptcheckconn(true, 'f', 'c', 1);");
    let x = err(&mut e, "x = iptcheckconn(8, 'f', 'c', 1);");
    assert!(x.contains("does not return a value"), "{x}");
    err_has(
        "iptcheckconn(8, 'f', 'c')",
        "iptcheckconn: expected 4 input arguments",
    );
    err_has(
        "iptcheckconn(8, 'f', 'c', 1, 2)",
        "iptcheckconn: expected 4 input arguments",
    );
    err_has(
        "iptcheckconn(8, 3, 'c', 1)",
        "iptcheckconn: FUNC_NAME must be a character vector",
    );
    err_has(
        "iptcheckconn(8, 'f', {1}, 1)",
        "iptcheckconn: VAR_NAME must be a character vector",
    );
    for pos in ["0", "-1", "1.5", "NaN", "Inf", "[1 2]", "'2'", "true"] {
        err_has(
            &format!("iptcheckconn(8, 'f', 'c', {pos})"),
            "iptcheckconn: ARG_POS must be a positive integer",
        );
    }
    err_has(
        "[a, b] = iptcheckconn(8, 'f', 'c', 1)",
        "too many output arguments",
    );
}

#[test]
fn iptcheckmap_numpy_cases_and_doc_example() {
    // Reference: NumPy dtype/ndim/shape/range checks (fixture "map").
    let r = refs();
    let lead = "Function MYFUN expected input number 2, var_name, to be a valid colormap.";
    for case in r["map"].as_array().unwrap() {
        let label = case["label"].as_str().unwrap();
        let src = format!(
            "iptcheckmap({}, 'myfun', 'var_name', 2)",
            case["expr"].as_str().unwrap()
        );
        let mut e = Engine::default();
        let reason = match case["rule"].as_str().unwrap() {
            "ok" => {
                let x = e.execute(&src).unwrap_or_else(|x| panic!("{label}: {x}"));
                assert!(x.output.is_empty());
                continue;
            }
            "shape" => "Valid colormaps must be nonempty, double, 2-D matrices with 3 columns.",
            "range" => "Valid colormaps cannot have values outside the range [0,1].",
            other => panic!("{other}"),
        };
        let x = err(&mut e, &src);
        assert!(x.contains(&format!("{lead} {reason}")), "{label}: {x}");
    }
    // Doc example (string scalar arguments), message quoted from the iptcheckmap page.
    err_has(
        "bad_map = ones(10); iptcheckmap(bad_map, \"myfun\", \"var_name\", 2)",
        "Function MYFUN expected input number 2, var_name, to be a valid colormap. \
         Valid colormaps must be nonempty, double, 2-D matrices with 3 columns.",
    );
    run("iptcheckmap(jet(16), 'f', 'm', 1); iptcheckmap(zeros(1,3), 'f', 'm', 1);");
    err_has(
        "iptcheckmap(sparse(gray(2)), 'f', 'm', 1)",
        "2-D matrices with 3 columns",
    );
    err_has(
        "iptcheckmap(gray(2), 'f', 'm')",
        "iptcheckmap: expected 4 input arguments",
    );
    err_has(
        "iptcheckmap(gray(2), 'f', 'm', 0)",
        "iptcheckmap: ARG_POS must be a positive integer",
    );
    let x = err(
        &mut Engine::default(),
        "m = iptcheckmap(gray(2), 'f', 'm', 1);",
    );
    assert!(x.contains("does not return a value"), "{x}");
}

#[test]
fn iptnum2ordinal_english_ordinals() {
    // Reference: English ordinal rule from the fixture "ordinal" (doc: 4 -> 'fourth', 23 -> '23rd').
    let r = refs();
    let mut e = Engine::default();
    let list = r["ordinal"].as_array().unwrap();
    for n in (1..=25).chain([101, 111, 112, 113, 122]) {
        assert!(
            list.iter()
                .any(|p| p[0].as_str().is_some_and(|s| s == format!("{n}"))),
            "{n} missing"
        );
    }
    for pair in list {
        let (n, want) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        assert_eq!(text(&mut e, &format!("iptnum2ordinal({n})")), want, "{n}");
    }
    assert_eq!(text(&mut e, "iptnum2ordinal(4)"), "fourth");
    assert_eq!(text(&mut e, "iptnum2ordinal(23)"), "23rd");
    assert_eq!(text(&mut e, "iptnum2ordinal(uint8(21))"), "21st");
    assert_eq!(text(&mut e, "iptnum2ordinal(single(12))"), "twelfth");
    let max = &r["ordinal_uint64_max"];
    assert_eq!(
        text(&mut e, "iptnum2ordinal(intmax('uint64'))"),
        max[1].as_str().unwrap()
    );
    yes(
        &mut e,
        "isequal(size(iptnum2ordinal(1)), [1 5]) && ischar(iptnum2ordinal(30))",
    );
    for bad in [
        "0", "-1", "1.5", "NaN", "Inf", "[1 2]", "[]", "'a'", "true", "1+2i", "int8(-3)",
    ] {
        err_has(
            &format!("iptnum2ordinal({bad})"),
            "iptnum2ordinal: NUMBER must be a positive integer scalar",
        );
    }
    err_has(
        "iptnum2ordinal()",
        "iptnum2ordinal: expected one input argument",
    );
    err_has(
        "iptnum2ordinal(1, 2)",
        "iptnum2ordinal: expected one input argument",
    );
    err_has("[a, b] = iptnum2ordinal(1)", "too many output arguments");
}

const FIELDS: &str = "{'ImshowAxesVisible'; 'ImshowBorder'; 'ImshowInitialMagnification'; \
                      'ImtoolInitialMagnification'; 'ImtoolStartWithOverview'; \
                      'VolumeViewerUseHardware'; 'UseIPPL'}";

#[test]
fn iptgetpref_struct_defaults_and_round_trip() {
    // Defaults and names: settings table of the iptsetpref/iptgetpref pages.
    let mut e = run("p = iptgetpref;");
    yes(
        &mut e,
        &format!("isstruct(p) && isscalar(p) && isequal(fieldnames(p), {FIELDS})"),
    );
    assert_eq!(text(&mut e, "p.ImshowAxesVisible"), "off");
    assert_eq!(text(&mut e, "iptgetpref('ImshowAxesVisible')"), "off");
    assert_eq!(text(&mut e, "p.ImshowBorder"), "loose");
    yes(
        &mut e,
        "isa(p.ImshowInitialMagnification, 'double') && p.ImshowInitialMagnification == 100",
    );
    assert_eq!(text(&mut e, "p.ImtoolInitialMagnification"), "adaptive");
    yes(
        &mut e,
        "islogical(p.ImtoolStartWithOverview) && ~p.ImtoolStartWithOverview",
    );
    yes(
        &mut e,
        "islogical(p.VolumeViewerUseHardware) && p.VolumeViewerUseHardware",
    );
    yes(&mut e, "islogical(p.UseIPPL) && p.UseIPPL");

    // Round trips; names case-insensitive and abbreviable, text values case-insensitive.
    e.execute("iptsetpref('ImshowBorder', 'tight');").unwrap();
    assert_eq!(text(&mut e, "iptgetpref('ImshowBorder')"), "tight");
    e.execute("iptsetpref(\"imshowborder\", \"LOOSE\");")
        .unwrap();
    assert_eq!(text(&mut e, "iptgetpref('IMSHOWB')"), "loose");
    e.execute("iptsetpref('ImshowAxes', 'On');").unwrap();
    assert_eq!(text(&mut e, "iptgetpref('imshowaxesvisible')"), "on");
    e.execute("iptsetpref('ImshowInitialMagnification', 50);")
        .unwrap();
    yes(&mut e, "iptgetpref('ImshowInitialMagnification') == 50");
    e.execute("iptsetpref('ImshowInitialMagnification', uint8(200));")
        .unwrap();
    yes(
        &mut e,
        "isa(iptgetpref('ImshowInitialMag'), 'double') && iptgetpref('ImshowInitialMag') == 200",
    );
    e.execute("iptsetpref('ImshowInitialMagnification', 'FIT');")
        .unwrap();
    assert_eq!(
        text(&mut e, "iptgetpref('ImshowInitialMagnification')"),
        "fit"
    );
    e.execute("iptsetpref('ImtoolInitialMagnification', 33.5);")
        .unwrap();
    yes(&mut e, "iptgetpref('ImtoolInitialMagnification') == 33.5");
    e.execute("iptsetpref('ImtoolInitialMagnification', 'fit');")
        .unwrap();
    assert_eq!(
        text(&mut e, "iptgetpref('ImtoolInitialMagnification')"),
        "fit"
    );
    e.execute("iptsetpref('ImtoolStartWithOverview', true); iptsetpref('UseIPPL', 0); iptsetpref('v', false);")
        .unwrap();
    yes(
        &mut e,
        "islogical(iptgetpref('ImtoolStartWithOverview')) && iptgetpref('ImtoolStartWithOverview')",
    );
    yes(
        &mut e,
        "islogical(iptgetpref('UseIPPL')) && ~iptgetpref('UseIPPL')",
    );
    yes(&mut e, "~iptgetpref('VolumeViewerUseHardware')");
    e.execute("q = iptgetpref;").unwrap();
    assert_eq!(text(&mut e, "q.ImshowAxesVisible"), "on");
    assert_eq!(text(&mut e, "q.ImshowInitialMagnification"), "fit");
    yes(
        &mut e,
        "q.ImtoolStartWithOverview && ~q.UseIPPL && ~q.VolumeViewerUseHardware",
    );

    // Session scope: a new engine starts from the defaults.
    let mut fresh = Engine::default();
    assert_eq!(text(&mut fresh, "iptgetpref('ImshowBorder')"), "loose");
    yes(&mut fresh, "iptgetpref('UseIPPL')");
}

#[test]
fn iptsetpref_listing_invalid_names_and_values() {
    let mut e = Engine::default();
    let x = e.execute("iptsetpref('ImshowBorder')").unwrap();
    assert_eq!(x.output, ["ImshowBorder: [ {loose} | tight ]"]);
    let lines = [
        ("ImshowAxesVisible", "ImshowAxesVisible: [ on | {off} ]"),
        (
            "ImshowInitialMagnification",
            "ImshowInitialMagnification: [ {100} | fit ] or a positive numeric scalar (percent)",
        ),
        (
            "ImtoolInitialMagnification",
            "ImtoolInitialMagnification: [ {adaptive} | fit ] or a positive numeric scalar (percent)",
        ),
        (
            "ImtoolStartWithOverview",
            "ImtoolStartWithOverview: [ true | {false} ]",
        ),
        (
            "VolumeViewerUseHardware",
            "VolumeViewerUseHardware: [ {true} | false ]",
        ),
        ("useippl", "UseIPPL: [ {true} | false ]"),
    ];
    for (name, want) in lines {
        let x = e.execute(&format!("iptsetpref('{name}')")).unwrap();
        assert_eq!(x.output, [want], "{name}");
    }
    let x = err(&mut e, "v = iptsetpref('ImshowBorder', 'tight');");
    assert!(x.contains("does not return a value"), "{x}");

    // Unknown, undocumented and ambiguous names.
    let unknown = "unknown Image Processing Toolbox setting 'Nope'. Valid settings: \
                   ImshowAxesVisible, ImshowBorder, ImshowInitialMagnification, \
                   ImtoolInitialMagnification, ImtoolStartWithOverview, \
                   VolumeViewerUseHardware, UseIPPL";
    err_has("iptsetpref('Nope', 1)", &format!("iptsetpref: {unknown}"));
    err_has("iptgetpref('Nope')", &format!("iptgetpref: {unknown}"));
    err_has(
        "iptsetpref('Nope')",
        "iptsetpref: unknown Image Processing Toolbox setting 'Nope'",
    );
    err_has(
        "iptgetpref('ImageTilingAllowed')",
        "unknown Image Processing Toolbox setting",
    );
    err_has(
        "iptgetpref('')",
        "unknown Image Processing Toolbox setting ''",
    );
    err_has(
        "iptgetpref('imshow')",
        "iptgetpref: ambiguous setting name 'imshow' (matches ImshowAxesVisible, ImshowBorder, \
         ImshowInitialMagnification)",
    );
    err_has(
        "iptsetpref('Im', 1)",
        "iptsetpref: ambiguous setting name 'Im'",
    );
    err_has(
        "iptgetpref(5)",
        "iptgetpref: setting name must be a character vector or string scalar",
    );
    err_has(
        "iptsetpref({1}, 5)",
        "iptsetpref: setting name must be a character vector or string scalar",
    );

    // Invalid values leave the setting unchanged.
    let bad = [
        ("ImshowBorder", "'wide'", "'loose' or 'tight'"),
        ("ImshowBorder", "1", "'loose' or 'tight'"),
        ("ImshowAxesVisible", "true", "'on' or 'off'"),
        (
            "ImshowInitialMagnification",
            "0",
            "'fit' or a positive numeric scalar (percent)",
        ),
        (
            "ImshowInitialMagnification",
            "-5",
            "'fit' or a positive numeric scalar (percent)",
        ),
        (
            "ImshowInitialMagnification",
            "Inf",
            "'fit' or a positive numeric scalar (percent)",
        ),
        (
            "ImshowInitialMagnification",
            "NaN",
            "'fit' or a positive numeric scalar (percent)",
        ),
        (
            "ImshowInitialMagnification",
            "[50 60]",
            "'fit' or a positive numeric scalar (percent)",
        ),
        (
            "ImshowInitialMagnification",
            "'adaptive'",
            "'fit' or a positive numeric scalar (percent)",
        ),
        (
            "ImshowInitialMagnification",
            "true",
            "'fit' or a positive numeric scalar (percent)",
        ),
        (
            "ImtoolInitialMagnification",
            "'big'",
            "'adaptive', 'fit' or a positive numeric scalar (percent)",
        ),
        ("ImtoolStartWithOverview", "'on'", "true or false"),
        ("ImtoolStartWithOverview", "2", "true or false"),
        ("UseIPPL", "[true false]", "true or false"),
    ];
    let mut e = Engine::default();
    for (name, value, allowed) in bad {
        let x = err(&mut e, &format!("iptsetpref('{name}', {value})"));
        let want =
            format!("iptsetpref: invalid value for setting '{name}'; valid values are {allowed}");
        assert!(x.contains(&want), "{name}={value}: {x}\nwanted: {want}");
    }
    e.execute("p = iptgetpref;").unwrap();
    assert_eq!(text(&mut e, "p.ImshowBorder"), "loose");
    yes(
        &mut e,
        "p.ImshowInitialMagnification == 100 && p.UseIPPL && ~p.ImtoolStartWithOverview",
    );

    // Arity and outputs.
    err_has(
        "iptsetpref()",
        "iptsetpref: expected iptsetpref(prefname) or iptsetpref(prefname, prefvalue)",
    );
    err_has(
        "iptsetpref('ImshowBorder', 'tight', 'ImshowAxesVisible')",
        "iptsetpref: expected iptsetpref(prefname) or iptsetpref(prefname, prefvalue)",
    );
    err_has(
        "iptgetpref('ImshowBorder', 1)",
        "iptgetpref: expected iptgetpref or iptgetpref(prefname)",
    );
    err_has("[a, b] = iptgetpref", "too many output arguments");
}

#[test]
fn feval_forwards_image_builtins_and_keeps_nd_guard_for_others() {
    let mut e = Engine::default();
    e.execute(
        "rgb = uint8(cat(3, [10 20; 30 40], [50 60; 70 80], [90 100; 110 120])); \
         g1 = rgb2gray(rgb); \
         g2 = feval(@rgb2gray, rgb); \
         V = reshape(1:8, [2 2 2]); \
         r1 = imresize3(V, 2); \
         r2 = feval(@imresize3, V, 2); \
         A = uint8(cat(3, magic(8), magic(8)+1, magic(8)+2)); \
         s1 = ssim(A, A); \
         s2 = feval('ssim', A, A); \
         ok_non_image = (feval(@sin, 0) == 0);",
    )
    .unwrap();
    yes(
        &mut e,
        "isequal(g1, g2) && strcmp(class(g2), 'uint8') && strcmp(class(feval(@imresize3, int64(ones(2,2,2)), 2)), 'int64') && isequal(r1, r2) && isequal(s1, s2) && ok_non_image",
    );
    // Non-image builtin with N-D input keeps the N-D guard refusal.
    let refused = err(&mut e, "feval(@det, ones(2, 2, 2))");
    assert!(
        refused.contains("N-D") || refused.contains("2-D") || refused.contains("dimension"),
        "expected N-D refusal, got: {refused}"
    );
}
