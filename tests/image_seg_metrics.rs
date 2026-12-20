//! NumPy and SciPy references from tool/refs/image/image_seg_metrics.py.
use matrust::Engine;
use serde_json::Value;

fn refs() -> Value {
    serde_json::from_str(include_str!("fixtures/image/image_seg_metrics.json")).unwrap()
}

fn close(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-9, "{got} != {want}");
}

fn expect(got: f64, want: &Value) {
    match want.as_f64() {
        None => assert!(got.is_nan(), "{got} is not NaN"),
        Some(value) => close(got, value),
    }
}

fn expect_col(got: &[f64], want: &Value) {
    let want = want.as_array().unwrap();
    assert_eq!(got.len(), want.len());
    for (got, want) in got.iter().zip(want) {
        expect(*got, want);
    }
}

fn column(engine: &Engine, name: &str, rows: usize) {
    let value = &engine.variables[name];
    assert_eq!(value.rows(), rows, "{name} rows");
    assert_eq!(value.cols(), 1, "{name} cols");
}

fn run(src: &str) -> Engine {
    let mut engine = Engine::default();
    engine.execute(src).unwrap();
    engine
}

fn error_has(src: &str, text: &str) {
    let err = Engine::default().execute(src).unwrap_err();
    assert!(err.contains(text), "{src} -> {err}");
}

#[test]
fn dice_jaccard_logical_nd_labels_and_empty() {
    let r = refs();
    let engine = run(
        "A=false(32,32); A(5:16,5:16)=true; B=false(32,32); B(5:16,7:18)=true; \
         d=dice(A,B); j=jaccard(A,B); \
         H=logical([1 1 0; 0 1 0]); G=logical([1 0 0; 0 1 1]); hd=dice(H,G); hj=jaccard(H,G); \
         V=false(4,5,3); V(2:3,2:4,1:2)=true; W=false(4,5,3); W(2:3,3:5,2:3)=true; \
         vd=dice(V,W); vj=jaccard(V,W); \
         P=false(2,2,2,2); P(1,1,1,1)=true; P(2,2,2,2)=true; Q=false(2,2,2,2); Q(1,1,1,1)=true; \
         pd=dice(P,Q); pj=jaccard(P,Q); \
         L1=[1 1 2 0; 1 0 2 2; 0 3 3 0]; L2=[1 2 2 2; 1 1 0 2; 3 3 0 0]; \
         ld=dice(L1,L2); lj=jaccard(L1,L2); \
         ed=dice(false(2,2),false(2,2)); ej=jaccard(false(2,2),false(2,2)); \
         zd=dice(zeros(2,2),zeros(2,2)); zj=jaccard(zeros(2,2),zeros(2,2)); \
         gap=[0 2; 0 2]; gd=dice(gap,gap); gj=jaccard(gap,gap); \
         z1=dice(true,false);",
    );
    close(
        engine.variables["d"].data()[0],
        r["squares"]["dice"].as_f64().unwrap(),
    );
    close(
        engine.variables["j"].data()[0],
        r["squares"]["jaccard"].as_f64().unwrap(),
    );
    column(&engine, "d", 1);
    close(engine.variables["hd"].data()[0], 2.0 / 3.0);
    close(engine.variables["hj"].data()[0], 0.5);
    close(
        engine.variables["vd"].data()[0],
        r["volume"]["dice"].as_f64().unwrap(),
    );
    close(
        engine.variables["vj"].data()[0],
        r["volume"]["jaccard"].as_f64().unwrap(),
    );
    close(
        engine.variables["pd"].data()[0],
        r["hyper"]["dice"].as_f64().unwrap(),
    );
    close(
        engine.variables["pj"].data()[0],
        r["hyper"]["jaccard"].as_f64().unwrap(),
    );
    column(&engine, "ld", 3);
    column(&engine, "lj", 3);
    expect_col(engine.variables["ld"].data(), &r["labels"]["dice"]);
    expect_col(engine.variables["lj"].data(), &r["labels"]["jaccard"]);
    assert!(engine.variables["ed"].data()[0].is_nan());
    assert!(engine.variables["ej"].data()[0].is_nan());
    column(&engine, "ed", 1);
    assert!(engine.variables["zd"].data()[0].is_nan());
    assert!(engine.variables["zj"].data()[0].is_nan());
    column(&engine, "zd", 1);
    column(&engine, "gd", 2);
    assert!(engine.variables["gd"].data()[0].is_nan());
    close(engine.variables["gd"].data()[1], 1.0);
    assert!(engine.variables["gj"].data()[0].is_nan());
    close(engine.variables["gj"].data()[1], 1.0);
    close(engine.variables["z1"].data()[0], 0.0);
}

#[test]
fn bfscore_scipy_edt_squares_thresholds_and_boundary_rule() {
    let r = refs();
    let mut src = String::from(
        "A=false(32,32); A(5:16,5:16)=true; B=false(32,32); B(5:16,7:18)=true; \
         sd=bfscore(A,B); ",
    );
    let rows = r["squares"]["thresholds"].as_array().unwrap();
    for (i, row) in rows.iter().enumerate() {
        let threshold = row["threshold"].as_f64().unwrap();
        src.push_str(&format!("[s{i},p{i},r{i}]=bfscore(A,B,{threshold}); "));
    }
    src.push_str(
        "P=false(95,95); Q=false(95,95); P(11,11)=true; Q(11,12)=true; \
         pd=bfscore(P,Q); pix1=bfscore(P,Q,1); \
         K=false(5,5); K(2:4,2:4)=true; C=false(5,5); C(3,3)=true; \
         [kh,ph,rh]=bfscore(K,C,0.5); [km,pm,rm]=bfscore(K,C,1.2); \
         U=true(3,3,3); U(1,1,1)=false; M=false(3,3,3); M(2,2,2)=true; \
         [us,up,ur]=bfscore(U,M,0.5); \
         V=false(4,5,3); V(2:3,2:4,1:2)=true; W=false(4,5,3); W(2:3,3:5,2:3)=true; \
         [vs,vp,vr]=bfscore(V,W,1.25); \
         L1=[1 1 2 0; 1 0 2 2; 0 3 3 0]; L2=[1 2 2 2; 1 1 0 2; 3 3 0 0]; \
         [ls,lp,lr]=bfscore(L1,L2,1.5); \
         D=false(4,4); E=false(4,4); D(2,2)=true; E(3,3)=true; \
         dz=bfscore(D,E,1.4); do=bfscore(D,E,1.5); \
         F=false(4,4); G=false(4,4); F(2,2)=true; G(2,3)=true; \
         oz=bfscore(F,G,1); oo=bfscore(F,G,1.5); \
         [es,ep,er]=bfscore(false(3,3), logical([0 0 0; 0 1 0; 0 0 0]), 1); \
         [fs,fp,fr]=bfscore(logical([0 0 0; 0 1 0; 0 0 0]), false(3,3), 1); \
         [bs,bp,br]=bfscore(false(2,2), false(2,2)); \
         S=false(1,5); T=false(1,5); S(1,1)=true; T(1,5)=true; \
         [zs,zp,zr]=bfscore(S,T,0.5); \
         I=logical([0 1 0; 0 1 0; 0 0 0]); it=bfscore(I,I,1e-6); \
         gap=[0 2; 0 2]; [gs,gp,gr]=bfscore(gap,gap,1); \
         [two,prec]=bfscore(I,I,1);",
    );
    let engine = run(&src);
    expect(
        engine.variables["sd"].data()[0],
        &r["squares"]["default"]["score"],
    );
    close(
        r["squares"]["default_threshold"].as_f64().unwrap(),
        0.0075 * (32.0_f64.hypot(32.0)),
    );
    close(
        r["pixel_shift"]["default_threshold"].as_f64().unwrap(),
        0.0075 * (95.0_f64.hypot(95.0)),
    );
    assert!(r["pixel_shift"]["default_threshold"].as_f64().unwrap() > 1.0);
    for (i, row) in rows.iter().enumerate() {
        expect(engine.variables[&format!("s{i}")].data()[0], &row["score"]);
        expect(
            engine.variables[&format!("p{i}")].data()[0],
            &row["precision"],
        );
        expect(engine.variables[&format!("r{i}")].data()[0], &row["recall"]);
    }
    expect(
        engine.variables["pd"].data()[0],
        &r["pixel_shift"]["default"]["score"],
    );
    expect(
        engine.variables["pix1"].data()[0],
        &r["pixel_shift"]["at_one"]["score"],
    );
    expect(
        engine.variables["kh"].data()[0],
        &r["block_center"]["at_half"]["score"],
    );
    expect(
        engine.variables["ph"].data()[0],
        &r["block_center"]["at_half"]["precision"],
    );
    expect(
        engine.variables["rh"].data()[0],
        &r["block_center"]["at_half"]["recall"],
    );
    expect(
        engine.variables["km"].data()[0],
        &r["block_center"]["at_1_2"]["score"],
    );
    expect(
        engine.variables["pm"].data()[0],
        &r["block_center"]["at_1_2"]["precision"],
    );
    expect(
        engine.variables["rm"].data()[0],
        &r["block_center"]["at_1_2"]["recall"],
    );
    expect(engine.variables["us"].data()[0], &r["cube_center"]["score"]);
    expect(
        engine.variables["up"].data()[0],
        &r["cube_center"]["precision"],
    );
    expect(
        engine.variables["ur"].data()[0],
        &r["cube_center"]["recall"],
    );
    expect(
        engine.variables["vs"].data()[0],
        &r["volume"]["bfscore"]["score"],
    );
    expect(
        engine.variables["vp"].data()[0],
        &r["volume"]["bfscore"]["precision"],
    );
    expect(
        engine.variables["vr"].data()[0],
        &r["volume"]["bfscore"]["recall"],
    );
    column(&engine, "ls", 3);
    expect_col(
        engine.variables["ls"].data(),
        &r["labels"]["bfscore"]["score"],
    );
    expect_col(
        engine.variables["lp"].data(),
        &r["labels"]["bfscore"]["precision"],
    );
    expect_col(
        engine.variables["lr"].data(),
        &r["labels"]["bfscore"]["recall"],
    );
    close(engine.variables["dz"].data()[0], 0.0);
    close(engine.variables["do"].data()[0], 1.0);
    close(engine.variables["oz"].data()[0], 0.0);
    close(engine.variables["oo"].data()[0], 1.0);
    assert!(engine.variables["es"].data()[0].is_nan());
    assert!(engine.variables["ep"].data()[0].is_nan());
    close(engine.variables["er"].data()[0], 0.0);
    assert!(engine.variables["fs"].data()[0].is_nan());
    close(engine.variables["fp"].data()[0], 0.0);
    assert!(engine.variables["fr"].data()[0].is_nan());
    assert!(engine.variables["bs"].data()[0].is_nan());
    assert!(engine.variables["bp"].data()[0].is_nan());
    assert!(engine.variables["br"].data()[0].is_nan());
    close(engine.variables["zs"].data()[0], 0.0);
    close(engine.variables["zp"].data()[0], 0.0);
    close(engine.variables["zr"].data()[0], 0.0);
    close(engine.variables["it"].data()[0], 1.0);
    assert!(engine.variables["gs"].data()[0].is_nan());
    close(engine.variables["gs"].data()[1], 1.0);
    assert!(engine.variables["gp"].data()[0].is_nan());
    close(engine.variables["gp"].data()[1], 1.0);
    assert!(engine.variables["gr"].data()[0].is_nan());
    close(engine.variables["gr"].data()[1], 1.0);
    close(engine.variables["two"].data()[0], 1.0);
    close(engine.variables["prec"].data()[0], 1.0);
}

#[test]
fn error_texts_size_class_and_labels() {
    error_has(
        "dice(true(2,2), true(2,3))",
        "dice: inputs must have the same size",
    );
    error_has(
        "jaccard(false(2,2,2), false(3,2,2))",
        "jaccard: inputs must have the same size",
    );
    error_has(
        "bfscore(true(2,2), ones(2,2))",
        "bfscore: inputs must have the same class",
    );
    error_has(
        "dice(uint8([1 0; 0 1]), uint8([1 0; 0 0]))",
        "dice: inputs must have class logical, double, or categorical",
    );
    error_has(
        "jaccard(single([1 0]), single([1 1]))",
        "jaccard: inputs must have class logical, double, or categorical",
    );
    error_has(
        "dice([0 1.5; 0 2], [0 1; 0 2])",
        "dice: label images must contain nonnegative integers",
    );
    error_has(
        "jaccard([0 -1], [0 1])",
        "jaccard: label images must contain nonnegative integers",
    );
    error_has(
        "bfscore([0 NaN], [0 1])",
        "bfscore: label images must contain nonnegative integers",
    );
    error_has(
        "dice(categorical([1 0; 2 1],[1 2],{'a','b'}), categorical([1 2; 0 1],[1 2],{'b','a'}))",
        "dice: categorical inputs must have the same categories",
    );
    error_has(
        "bfscore(false(2,2,2,2), false(2,2,2,2))",
        "bfscore: input must be 2-D or 3-D",
    );
    error_has(
        "bfscore(true, true, 0)",
        "bfscore: threshold must be a positive scalar",
    );
    error_has(
        "bfscore(true, true, -1)",
        "bfscore: threshold must be a positive scalar",
    );
    error_has(
        "bfscore(true, true, NaN)",
        "bfscore: threshold must be a positive scalar",
    );
    error_has(
        "bfscore(true, true, [1 2])",
        "bfscore: threshold must be a positive scalar",
    );
    error_has("dice(true)", "dice: not enough input arguments");
    error_has(
        "jaccard(true, true, 1)",
        "jaccard: too many input arguments",
    );
    error_has("bfscore(true)", "bfscore: not enough input arguments");
    error_has(
        "bfscore(true, true, 1, 1)",
        "bfscore: too many input arguments",
    );
    error_has("[a,b]=dice(true, true)", "dice: too many output arguments");
    error_has(
        "[a,b]=jaccard(true, true)",
        "jaccard: too many output arguments",
    );
    error_has(
        "[a,b,c,d]=bfscore(true, true)",
        "bfscore: too many output arguments",
    );
}

#[test]
fn categorical_matches_label_scores() {
    let engine = run(
        "L1=[1 1 2 0; 1 0 2 2; 0 3 3 0]; L2=[1 2 2 2; 1 1 0 2; 3 3 0 0]; \
         d=dice(L1,L2); j=jaccard(L1,L2); [s,p,r]=bfscore(L1,L2,1.5); \
         c1=categorical(L1,[1 2 3],{'a','b','c'}); \
         c2=categorical(L2,[1 2 3],{'a','b','c'}); \
         cd=dice(c1,c2); cj=jaccard(c1,c2); [cs,cp,cr]=bfscore(c1,c2,1.5); \
         o1=categorical(L1,[1 2 3],{'a','b','c'},'Ordinal',1); \
         o2=categorical(L2,[1 2 3],{'a','b','c'},'Ordinal',0); \
         od=dice(o1,o2);",
    );
    same(engine.variables["d"].data(), engine.variables["cd"].data());
    same(engine.variables["j"].data(), engine.variables["cj"].data());
    same(engine.variables["s"].data(), engine.variables["cs"].data());
    same(engine.variables["p"].data(), engine.variables["cp"].data());
    same(engine.variables["r"].data(), engine.variables["cr"].data());
    same(engine.variables["d"].data(), engine.variables["od"].data());
    column(&engine, "cd", 3);
    error_has(
        "L=[1 0; 2 1]; dice(categorical(L,[1 2],{'a','b'}), L)",
        "dice: inputs must have the same class",
    );
}

fn same(left: &[f64], right: &[f64]) {
    assert_eq!(left.len(), right.len());
    for (left, right) in left.iter().zip(right) {
        if left.is_nan() {
            assert!(right.is_nan(), "{left} != {right}");
        } else {
            close(*left, *right);
        }
    }
}

#[test]
#[ignore = "release timing; run separately"]
fn benchmark_seg_metrics_release() {
    use std::time::Instant;
    for workers in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| {
            let mut engine = run(
                "A=false(512,512); A(50:400,50:400)=true; B=false(512,512); B(52:402,53:403)=true;",
            );
            for expression in ["dice(A,B)", "jaccard(A,B)", "bfscore(A,B,2.5)"] {
                let mut best = std::time::Duration::MAX;
                for _ in 0..5 {
                    let start = Instant::now();
                    engine.execute(expression).unwrap();
                    best = best.min(start.elapsed());
                }
                println!("{expression} 512x512 workers={workers} best-of-5 {best:?}");
            }
        });
    }
}
