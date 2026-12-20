//! NumPy reference: tool/ref-python.sh tool/refs/image/image_convert_rest.py.
use matrust::Engine;
fn run(s: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(s).unwrap_or_else(|x| panic!("{s}: {x}"));
    e
}
fn vals(e: &mut Engine, s: &str) -> Vec<f64> {
    e.execute(&format!("zz=double({s});"))
        .unwrap_or_else(|x| panic!("{s}: {x}"));
    e.variables["zz"].data().to_vec()
}
fn err(s: &str, text: &str) {
    let x = Engine::default().execute(s).unwrap_err();
    assert!(x.contains(text), "{x}");
}
#[test]
fn im2gray_numpy_classes_and_shape() {
    let mut e = run("A=cat(3,[1 0 0],[0 1 0],[0 0 1]);");
    let v = vals(&mut e, "im2gray(A)");
    for (a, b) in v
        .iter()
        .zip([0.298936021293775, 0.587043074451121, 0.114020904255103])
    {
        assert!((a - b).abs() < 1e-14);
    }
    for c in ["double", "single", "uint8", "uint16"] {
        assert_eq!(vals(&mut e, &format!("isa(im2gray({c}(A)),'{c}')")), [1.]);
        assert_eq!(
            vals(&mut e, &format!("isequal(im2gray({c}([1 2])),{c}([1 2]))")),
            [1.]
        );
    }
    err("im2gray(ones(2,2,4))", "M-by-N-by-3");
    err("im2gray(int8(1))", "expected double");
}
#[test]
fn im2int16_numpy_classes_and_nd() {
    let mut e = run("A=[0 .25 .5 .75 1];");
    for c in ["double", "single"] {
        assert_eq!(
            vals(&mut e, &format!("im2int16({c}(A))")),
            [-32768., -16384., -1., 16383., 32767.]
        );
    }
    assert_eq!(
        vals(&mut e, "im2int16(uint8([0 127 128 255]))"),
        [-32768., -129., 128., 32767.]
    );
    assert_eq!(
        vals(&mut e, "im2int16(uint16([0 32768 65535]))"),
        [-32768., 0., 32767.]
    );
    assert_eq!(vals(&mut e, "im2int16(logical([0 1]))"), [-32768., 32767.]);
    assert_eq!(vals(&mut e, "im2int16(int16([-9 8]))"), [-9., 8.]);
    assert_eq!(vals(&mut e, "im2int16([-1 2])"), [-32768., 32767.]);
    assert_eq!(
        vals(&mut e, "size(im2int16(ones(2,2,2,2)))"),
        [2., 2., 2., 2.]
    );
    err("im2int16(int8(1))", "unsupported image class");
    err("im2int16(1,'indexed')", "too many input");
}
#[test]
fn im2bw_numpy_thresholds_indexed_and_rgb() {
    let mut e = run("A=[0 .25 .5 .75 1];");
    for (level, expected) in [
        ("0", vec![0., 1., 1., 1., 1.]),
        (".5", vec![0., 0., 0., 1., 1.]),
        ("1", vec![0., 0., 0., 0., 0.]),
    ] {
        assert_eq!(vals(&mut e, &format!("im2bw(A,{level})")), expected);
    }
    assert_eq!(
        vals(&mut e, "im2bw(uint8([0 127 128 255]))"),
        [0., 0., 1., 1.]
    );
    assert_eq!(
        vals(&mut e, "im2bw(int16([-32768 -1 0 32767]))"),
        [0., 0., 1., 1.]
    );
    assert_eq!(vals(&mut e, "im2bw(logical([0 1]))"), [0., 1.]);
    assert_eq!(
        vals(&mut e, "im2bw([1 2 3],[0 0 0;1 1 1;1 0 0],.5)"),
        [0., 1., 0.]
    );
    assert_eq!(vals(&mut e, "im2bw(cat(3,[1 0],[0 1],[0 0]),.5)"), [0., 1.]);
    for class in [
        "double", "single", "logical", "int8", "uint8", "int16", "uint16", "int32", "uint32",
        "int64", "uint64",
    ] {
        assert_eq!(
            vals(&mut e, &format!("im2bw({class}([0 1]),0)")),
            if class.starts_with("int") {
                vec![1., 1.]
            } else {
                vec![0., 1.]
            }
        );
        assert_eq!(
            vals(&mut e, &format!("islogical(im2bw({class}([0 1]),1))")),
            [1.]
        );
    }
    assert_eq!(vals(&mut e, "im2bw(uint64(9223372036854775808),.5)"), [1.]);
    assert_eq!(vals(&mut e, "im2bw(int64(0),.5)"), [1.]);
    assert_eq!(vals(&mut e, "islogical(im2bw(A))"), [1.]);
    err("im2bw(1,2)", "level must be");
    err("im2bw([1 4],[0 0 0;1 1 1])", "invalid colormap index");
}
#[test]
fn ranges_numpy_and_split_all_classes() {
    let mut e = run("");
    for (c, lo, hi) in [
        ("double", 0., 1.),
        ("single", 0., 1.),
        ("logical", 0., 1.),
        ("int8", -128., 127.),
        ("uint8", 0., 255.),
        ("int16", -32768., 32767.),
        ("uint16", 0., 65535.),
        ("int32", -2147483648., 2147483647.),
        ("uint32", 0., 4294967295.),
        ("int64", i64::MIN as f64, i64::MAX as f64),
        ("uint64", 0., u64::MAX as f64),
    ] {
        assert_eq!(
            vals(&mut e, &format!("getrangefromclass({c}(0))")),
            [lo, hi]
        );
        e.execute(&format!("[x,y,z]=imsplit({c}(cat(3,[0 1],[1 0],[1 1])));"))
            .unwrap();
        assert_eq!(vals(&mut e, "x"), [0., 1.]);
        assert_eq!(vals(&mut e, &format!("isa(x,'{c}')")), [1.]);
    }
    e.execute("[xx,yy]=imsplit(cat(3,uint64(0),intmax('uint64')));")
        .unwrap();
    assert_eq!(vals(&mut e, "isequal(yy,intmax('uint64'))"), [1.]);
    assert_eq!(vals(&mut e, "isequal(imsplit([1 2]),[1 2])"), [1.]);
    err(
        "[x,y]=imsplit(ones(2,2,3))",
        "number of output arguments must equal",
    );
    err(
        "x=imsplit(ones(2,2,3))",
        "number of output arguments must equal",
    );
    err(
        "getrangefromclass('hello')",
        "expected a real numeric or logical",
    );
}

#[test]
#[ignore = "timing benchmark, run explicitly with MAT_CONVERT_WORKERS"]
fn benchmark_conversions() {
    let workers: usize = std::env::var("MAT_CONVERT_WORKERS")
        .unwrap_or_else(|_| "1".into())
        .parse()
        .unwrap();
    matrust::initialize_worker_pool(workers).unwrap();
    let mut e = run(
        "A=reshape(mod(0:1048575,256),1024,1024)/255; RGB=cat(3,A,A,A); U=uint8(A*255); M=repmat((0:255)'/255,1,3);",
    );
    for source in [
        "im2gray(RGB)",
        "im2int16(A)",
        "im2bw(A)",
        "im2bw(U)",
        "im2bw(U,M)",
        "getrangefromclass(A)",
        "[a,b,c]=imsplit(RGB)",
    ] {
        let start = std::time::Instant::now();
        for _ in 0..5 {
            e.execute(&format!("{source};")).unwrap();
        }
        eprintln!("workers={workers} {source}: {:?} / 5", start.elapsed());
    }
}
