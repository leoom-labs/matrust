//! References: NumPy + scikit-image; regenerate with
//! bash tool/ref-python.sh tool/refs/image/image_color_diff.py.
use matrust::Engine;
use matrust::engine::Limits;
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_color_diff.json")).unwrap()
}
fn list(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}
fn column_major(v: &Json) -> Vec<f64> {
    let rows = v.as_array().unwrap();
    (0..3)
        .flat_map(|k| rows.iter().map(move |r| r[k].as_f64().unwrap()))
        .collect()
}
fn literal(v: &[f64]) -> String {
    format!(
        "[{}]",
        v.iter()
            .map(|x| format!("{x:.17}"))
            .collect::<Vec<_>>()
            .join(" ")
    )
}
fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    e
}
fn values(e: &mut Engine, source: &str) -> Vec<f64> {
    e.execute(&format!("zz__=double({source});"))
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    e.variables["zz__"].data().to_vec()
}
fn close(actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len());
    for (i, (&x, &y)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tolerance,
            "at {i}: {x:.17} != {y:.17} (tol {tolerance})"
        );
    }
}
fn setup(data: &Json, image: bool) -> Engine {
    let n = data["rgb"].as_array().unwrap().len();
    let dims = if image {
        "4,4,3".to_owned()
    } else {
        format!("{n},3")
    };
    let mut e = Engine::default();
    for (name, key) in [
        ("C", "rgb"),
        ("D", "other"),
        ("L", "lab"),
        ("Q", "lab_other"),
    ] {
        e.execute(&format!(
            "{name}=reshape({},{dims});",
            literal(&column_major(&data[key]))
        ))
        .unwrap();
    }
    let mdims = if image {
        "4,4".to_owned()
    } else {
        format!("{n},1")
    };
    e.execute(&format!(
        "M=reshape({},{mdims});",
        literal(&list(&data["mask"]))
    ))
    .unwrap();
    e
}
fn metric_options() -> [(&'static str, &'static str, &'static str); 5] {
    [
        ("deltaE", "", "cie76"),
        ("imcolordiff", "", "cie94"),
        ("imcolordiff", ",'Standard','CIEDE2000'", "ciede2000"),
        (
            "imcolordiff",
            ",'Standard','CIE94','kL',2,'kC',1.2,'kH',.8,'K1',.048,'K2',.014",
            "textile94",
        ),
        (
            "imcolordiff",
            ",'Standard','CIEDE2000','kL',2,'kC',1.2,'kH',.8,'K1',.048,'K2',.014",
            "weighted2000",
        ),
    ]
}

#[test]
fn delta_e_imcolordiff_skimage_lists_images_classes_and_weights() {
    // skimage deltaE_cie76/ciede94/ciede2000; kL/kC/kH map unchanged,
    // MATLAB-style K1/K2 map to skimage k1/k2 (CIE94 only).
    let f = fixture();
    for (key, image) in [("list", false), ("image", true)] {
        let data = &f[key];
        let mut e = setup(data, image);
        for (function, options, metric) in metric_options() {
            close(
                &values(
                    &mut e,
                    &format!("{function}(L,Q,'isInputLab',true{options})"),
                ),
                &list(&data["lab_metrics"][metric]),
                2e-10,
            );
            close(
                &values(&mut e, &format!("{function}(C,D{options})")),
                &list(&data["rgb_metrics"][metric]),
                2e-10,
            );
            let shape = if image { vec![4., 4.] } else { vec![6., 1.] };
            assert_eq!(
                values(&mut e, &format!("size({function}(C,D{options}))")),
                shape
            );
            for (class, scale) in [("uint8", 255), ("uint16", 65535)] {
                let expr = format!("{function}({class}(C*{scale}),{class}(D*{scale}){options})");
                close(
                    &values(&mut e, &expr),
                    &list(&data[format!("{class}_metrics")][metric]),
                    2e-5,
                );
                assert_eq!(values(&mut e, &format!("isa({expr},'single')")), [1.]);
            }
            close(
                &values(&mut e, &format!("{function}(single(C),single(D){options})")),
                &list(&data["rgb_metrics"][metric]),
                3e-5,
            );
            assert_eq!(
                values(
                    &mut e,
                    &format!("isa({function}(single(C),D{options}),'double')")
                ),
                [1.]
            );
            assert_eq!(
                values(
                    &mut e,
                    &format!(
                        "isa({function}(single(L),single(Q),'isInputLab',true{options}),'single')"
                    )
                ),
                [1.]
            );
        }
    }
}

#[test]
fn delta_e_imcolordiff_skimage_reference_broadcast_and_batches() {
    // Independent skimage references exercise CIE94's argument asymmetry.
    let f = fixture();
    for (key, image) in [("list", false), ("image", true)] {
        let data = &f[key];
        let mut e = setup(data, image);
        let n = data["rgb"].as_array().unwrap().len();
        e.execute(&format!("T=reshape(Q,{n},3); R=T(1,:);"))
            .unwrap();
        for (function, options, metric) in metric_options() {
            close(
                &values(&mut e, &format!("{function}(L,R,'isInputLab',1{options})")),
                &list(&data["broadcast"][metric]),
                2e-10,
            );
            close(
                &values(
                    &mut e,
                    &format!("{function}(R,L,'isInputLab',true{options})"),
                ),
                &list(&data["broadcast_reverse"][metric]),
                2e-10,
            );
            e.execute("B=cat(4,C,C); E=cat(4,D,D);").unwrap();
            // Batch tests use the 4x4 fixture; lists are not image batches.
            if image {
                let expected = list(&data["rgb_metrics"][metric]).repeat(2);
                close(
                    &values(&mut e, &format!("{function}(B,E{options})")),
                    &expected,
                    2e-10,
                );
                assert_eq!(
                    values(&mut e, &format!("size({function}(B,E{options}))")),
                    [4., 4., 1., 2.]
                );
                e.execute("B=reshape(B,4,4,3,1,2); E=reshape(E,4,4,3,1,2);")
                    .unwrap();
                close(
                    &values(&mut e, &format!("{function}(B,E{options})")),
                    &expected,
                    2e-10,
                );
                close(
                    &values(&mut e, &format!("{function}(B,B{options})")),
                    &vec![0.; 32],
                    1e-12,
                );
            }
        }
    }
}

#[test]
fn imcolordiff_skimage_sharma_neutrals_blue_and_hue_wraps() {
    // Sharma/Wu/Dalal 2005 Lab samples, independently evaluated by skimage.
    let data = &fixture()["special"];
    let mut e = run(&format!(
        "L=reshape({},6,3); Q=reshape({},6,3);",
        literal(&column_major(&data["lab"])),
        literal(&column_major(&data["lab_other"]))
    ));
    for (function, options, metric) in metric_options() {
        close(
            &values(
                &mut e,
                &format!("{function}(L,Q,'isInputLab',true{options})"),
            ),
            &list(&data["metrics"][metric]),
            2e-10,
        );
    }
}

#[test]
fn colorangle_numpy_six_colors_and_image_pixels() {
    // NumPy degrees(arccos(dot(a,b)/(norm(a)*norm(b)))); API accepts vectors.
    let f = fixture();
    for (key, image) in [("list", false), ("image", true)] {
        let mut e = setup(&f[key], image);
        let expected = list(&f[key]["angles"]);
        e.execute(&format!(
            "C=reshape(C,{},3); D=reshape(D,{},3);",
            expected.len(),
            expected.len()
        ))
        .unwrap();
        for (i, angle) in expected.iter().enumerate() {
            close(
                &values(
                    &mut e,
                    &format!("colorangle(C({},:),D({},:)')", i + 1, i + 1),
                ),
                &[*angle],
                2e-12,
            );
        }
    }
    let mut e = run("C=[.2 .4 .8];");
    close(&values(&mut e, "colorangle(C*1e300,C*1e-300)"), &[0.], 2e-6);
    close(
        &values(&mut e, "colorangle(uint8([255 0 0]),uint16([0 65535 0]))"),
        &[90.],
        1e-12,
    );
    assert!(values(&mut e, "colorangle([0 0 0],[1 1 1])")[0].is_nan());
}

#[test]
fn chromadapt_numpy_lindbloom_bradford_vonkries_simple_all_spaces_classes() {
    // NumPy linear solves with published Bradford/von Kries/XYZ scaling
    // matrices; IEC sRGB and Adobe RGB (1998) transfer curves.
    let f = fixture();
    for (key, image) in [("list", false), ("image", true)] {
        let mut e = setup(&f[key], image);
        for space in ["srgb", "adobe-rgb-1998", "linear-rgb"] {
            for method in ["bradford", "vonkries", "simple"] {
                let options = format!(",'ColorSpace','{space}','Method','{method}'");
                let expression = format!("chromadapt(C,[.42 .57 .31]{options})");
                let expected = column_major(&f[key]["adapt"][space][method]);
                close(&values(&mut e, &expression), &expected, 2e-12);
                close(
                    &values(
                        &mut e,
                        &format!("chromadapt(single(C),single([.42 .57 .31]){options})"),
                    ),
                    &expected,
                    3e-6,
                );
                assert_eq!(
                    values(
                        &mut e,
                        &format!("isa(chromadapt(single(C),[.42 .57 .31]{options}),'single')")
                    ),
                    [1.]
                );
                if space == "linear-rgb" {
                    close(
                        &values(&mut e, &format!("chromadapt(C,[4.2 5.7 3.1]{options})")),
                        &expected,
                        2e-12,
                    );
                }
                for (class, scale) in [("uint8", 255), ("uint16", 65535)] {
                    e.execute(&format!(
                        "U={class}(C*{scale}); W={class}([.42 .57 .31]*{scale});"
                    ))
                    .unwrap();
                    let actual = values(&mut e, &format!("chromadapt(U,W{options})"));
                    let floating = values(
                        &mut e,
                        &format!("chromadapt(double(U)/{scale},double(W)/{scale}{options})"),
                    );
                    // Rounding and saturation of integer output is exact.
                    close(
                        &actual,
                        &floating
                            .iter()
                            .map(|x| (x * scale as f64).round())
                            .collect::<Vec<_>>(),
                        0.,
                    );
                    assert_eq!(
                        values(&mut e, &format!("isa(chromadapt(U,W{options}),'{class}')")),
                        [1.]
                    );
                }
            }
        }
        close(
            &values(&mut e, "chromadapt(C,[.42 .57 .31])"),
            &column_major(&f[key]["adapt"]["srgb"]["bradford"]),
            2e-12,
        );
    }
}

fn estimate_options() -> [(&'static str, &'static str, &'static str); 10] {
    [
        ("illumgray", "", "gray"),
        ("illumgray", ",0", "gray0"),
        ("illumgray", ",10", "gray10"),
        ("illumgray", ",[10 25],'Norm',2", "graypair"),
        ("illumwhite", "", "white"),
        ("illumwhite", ",0", "white0"),
        ("illumwhite", ",25", "white25"),
        ("illumpca", "", "pca"),
        ("illumpca", ",25", "pca25"),
        ("illumpca", ",50", "pca50"),
    ]
}

#[test]
fn illuminants_numpy_gray_percentiles_minkowski_white_patch_cheng_pca() {
    // NumPy Hazen percentiles + generalized means; white patch thresholds;
    // Cheng et al. 2014 projection ranking, centered NumPy SVD, unit direction.
    let f = fixture();
    for (key, image) in [("list", false), ("image", true)] {
        let data = &f[key];
        let mut e = setup(data, image);
        for (function, options, metric) in estimate_options() {
            for (mask, suffix) in [("", ""), (",'Mask',M", "_masked")] {
                let expression = format!("{function}(C{options}{mask})");
                close(
                    &values(&mut e, &expression),
                    &list(&data["estimates"][format!("{metric}{suffix}")]),
                    2e-12,
                );
                close(
                    &values(&mut e, &format!("{function}(single(C){options}{mask})")),
                    &list(&data["estimates"][format!("{metric}{suffix}")]),
                    2e-6,
                );
                assert_eq!(values(&mut e, &format!("size({expression})")), [1., 3.]);
                assert_eq!(values(&mut e, &format!("isa({expression},'double')")), [1.]);
                for (class, scale) in [("uint8", 255), ("uint16", 65535)] {
                    e.execute(&format!("U={class}(C*{scale});")).unwrap();
                    let actual = values(&mut e, &format!("{function}(U{options}{mask})"));
                    let normalized = values(
                        &mut e,
                        &format!("{function}(double(U)/{scale}{options}{mask})"),
                    );
                    close(&actual, &normalized, 2e-12);
                }
            }
        }
    }
}

#[test]
fn illuminants_numpy_chunked_sort_and_degenerate_conventions() {
    // Independent NumPy fixture >4096 pixels exercises the cancellable merge.
    let f = fixture();
    let mut e = run("C=reshape(mod((0:12869)*37+11,251)+1,65,66,3)/255;");
    for (function, options, key) in [
        ("illumgray", ",[10 25],'Norm',2", "gray"),
        ("illumwhite", ",25", "white"),
        ("illumpca", ",25", "pca"),
    ] {
        close(
            &values(&mut e, &format!("{function}(C{options})")),
            &list(&f["large"][key]),
            2e-12,
        );
    }
    close(
        &values(&mut e, "illumgray(ones(4,4,3)*.2)"),
        &[0.2; 3],
        1e-14,
    );
    close(
        &values(&mut e, "illumwhite(ones(4,4,3)*.2)"),
        &[0.2; 3],
        1e-14,
    );
    close(
        &values(&mut e, "illumpca(ones(4,4,3)*.2)"),
        &[1. / 3f64.sqrt(); 3],
        1e-12,
    );
    for function in ["illumgray", "illumwhite", "illumpca"] {
        close(
            &values(&mut e, &format!("{function}(zeros(4,4,3))")),
            &[0.; 3],
            0.,
        );
    }
    // NumPy p-norm formula stays finite for very large p or intensities.
    close(
        &values(&mut e, "illumgray(ones(4,4,3)*1e200,0,'Norm',200)"),
        &[1e200; 3],
        1e186,
    );
}

#[test]
fn wrong_sizes_classes_options_and_output_counts() {
    // Public documented input sizes/classes and ranges; no numeric oracle needed.
    let mut cases = vec![
        "deltaE([1 2],[1 2])",
        "deltaE(ones(2,3),ones(3,3))",
        "deltaE(ones(2,3),ones(1,2,3))",
        "deltaE([1;2;3],[1 2 3])",
        "deltaE([1 2 3],[1 2 3],'isInputLab',2)",
        "deltaE([1 2 3],[1 2 3],'Standard','CIE94')",
        "imcolordiff([1 2 3],[1 2 3],'Standard','CIE76')",
        "imcolordiff([1 2 3],[1 2 3],'kL',0)",
        "imcolordiff([1 2 3],[1 2 3],'K1',-1)",
        "imcolordiff([1 2 3],[1 2 3],'kH',[1 2])",
        "colorangle(ones(2,3),[1 2 3])",
        "colorangle([1 2 3],[1 2])",
        "chromadapt(ones(4,4,3),[0 1 1])",
        "chromadapt(ones(4,4,3),[1 2])",
        "chromadapt(ones(4,4,3),[1 1 1],'Method','other')",
        "chromadapt(ones(4,4,3),[1 1 1],'ColorSpace','prophoto-rgb')",
        "illumgray(ones(4,4,3),51)",
        "illumgray(ones(4,4,3),[10 95])",
        "illumgray(ones(4,4,3),[0 100])",
        "illumgray(ones(4,4,3),[1 2 3])",
        "illumgray(ones(4,4,3),'Norm',0)",
        "illumgray(ones(4,4,3),'Norm',Inf)",
        "illumpca(ones(4,4,3),0)",
        "illumpca(ones(4,4,3),51)",
        "illumwhite(ones(4,4,3),100)",
        "illumwhite(ones(4,4,3),-1)",
        "illumpca(ones(4,4,3),'Norm',2)",
        "illumwhite(ones(4,4,3),'Norm',2)",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    for function in ["deltaE", "imcolordiff"] {
        for class in ["logical", "int8", "int16", "int32", "uint32", "uint64"] {
            cases.push(format!("{function}({class}([1 2 3]),[1 2 3])"));
        }
        cases.push(format!(
            "{function}(uint8([1 2 3]),[1 2 3],'isInputLab',true)"
        ));
        cases.push(format!("{function}([NaN 0 0],[0 0 0])"));
        cases.push(format!("[x,y]={function}([1 2 3],[1 2 3]);"));
    }
    for function in ["chromadapt", "illumgray", "illumpca", "illumwhite"] {
        let tail = if function == "chromadapt" {
            ",[1 1 1]"
        } else {
            ""
        };
        for input in [
            "ones(4,4)",
            "ones(4,4,4)",
            "ones(4,4,3,2)",
            "int16(ones(4,4,3))",
            "true(4,4,3)",
            "ones(4,4,3)*1i",
        ] {
            cases.push(format!("{function}({input}{tail})"));
        }
        cases.push(format!("[x,y]={function}(ones(4,4,3){tail});"));
        if function != "chromadapt" {
            cases.push(format!("{function}(ones(4,4,3),'Mask',ones(4,3))"));
            cases.push(format!("{function}(ones(4,4,3),'Mask',zeros(4,4))"));
        }
    }
    for source in cases {
        assert!(
            Engine::default().execute(&source).is_err(),
            "accepted {source}"
        );
    }
}

#[test]
fn cancellation_and_workspace_limits() {
    // Resource contracts, independent of floating-point numerical references.
    for function in [
        "deltaE",
        "imcolordiff",
        "chromadapt",
        "illumgray",
        "illumpca",
        "illumwhite",
    ] {
        let mut e = run("C=ones(4,4,3)*.2;");
        let limits = Limits {
            memory_bytes: 1024,
            ..Limits::default()
        };
        e.limits_set(limits);
        let tail = match function {
            "deltaE" | "imcolordiff" => ",C",
            "chromadapt" => ",[.4 .5 .6]",
            _ => "",
        };
        let err = e.execute(&format!("{function}(C{tail});")).unwrap_err();
        assert!(err.contains("workspace") || err.contains("limit"), "{err}");
        e.limits_set(Limits::default());
        e.cancellation()
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            e.execute(&format!("{function}(C{tail});"))
                .unwrap_err()
                .contains("cancel")
        );
    }
}

#[test]
fn help_examples_and_function_registration() {
    // Every newly appended help example executes in its own engine.
    let help = include_str!("../assets/help/functions.md");
    for name in [
        "deltaE",
        "imcolordiff",
        "colorangle",
        "chromadapt",
        "illumgray",
        "illumpca",
        "illumwhite",
    ] {
        let page = help
            .split(&format!("## {name}\n"))
            .nth(1)
            .unwrap()
            .split("\n## ")
            .next()
            .unwrap();
        let mut examples = 0;
        for line in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            run(line);
            examples += 1;
        }
        assert!(examples > 0);
        let mut e = Engine::default();
        assert_eq!(values(&mut e, &format!("exist('{name}','builtin')")), [5.]);
    }
}
