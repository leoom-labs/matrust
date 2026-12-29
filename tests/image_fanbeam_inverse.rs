//! References: Kak & Slaney (1988), ch. 3; analytic disk chords and NumPy ray mapping.
use matrust::{Engine, Matrix};
fn run(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|x| panic!("{s}: {x}"));
}
fn disk() -> Engine {
    let n = 25;
    let data = (0..n)
        .flat_map(|c| {
            (0..n).map(move |r| {
                if (c as i32 - 12).pow(2) + (r as i32 - 12).pow(2) <= 64 {
                    1.
                } else {
                    0.
                }
            })
        })
        .collect();
    let mut e = Engine::default();
    e.variables
        .insert("I".into(), Matrix::from_column_vec(n, n, data).unwrap());
    e
}
#[test]
fn ifanbeam_kak_slaney_disk_and_filters() {
    let mut e = disk();
    for geometry in ["arc", "line"] {
        let spacing = if geometry == "arc" { 1. } else { 1.5 };
        run(
            &mut e,
            &format!(
                "F=fanbeam(I,80,'FanRotationIncrement',5,'FanSensorGeometry','{geometry}','FanSensorSpacing',{spacing}); [J,H]=ifanbeam(F,80,'FanRotationIncrement',5,'FanSensorGeometry','{geometry}','FanSensorSpacing',{spacing},'OutputSize',25);"
            ),
        );
        let rmse = (e.variables["J"]
            .data()
            .iter()
            .zip(e.variables["I"].data())
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            / 625.)
            .sqrt();
        assert!(rmse < 0.20, "Kak and Slaney disk RMSE {geometry}: {rmse}");
        run(
            &mut e,
            &format!(
                "[P,x,t]=fan2para(F,80,'FanRotationIncrement',5,'FanSensorGeometry','{geometry}','FanSensorSpacing',{spacing},'ParallelSensorSpacing',1); [K,G]=iradon(P,t,'linear','Ram-Lak',1,25);"
            ),
        );
        assert_eq!(e.variables["H"].data(), e.variables["G"].data());
        for f in [
            "Ram-Lak",
            "Shepp-Logan",
            "Cosine",
            "Hamming",
            "Hann",
            "None",
        ] {
            run(
                &mut e,
                &format!(
                    "[J,H]=ifanbeam(F,80,'FanRotationIncrement',5,'FanSensorGeometry','{geometry}','FanSensorSpacing',{spacing},'Filter','{f}','FrequencyScaling',0.8,'OutputSize',16);"
                ),
            );
            assert_eq!(e.variables["J"].dims().as_ref(), [16, 16]);
            assert!(e.variables["J"].data().iter().all(|x| x.is_finite()));
        }
    }
}
#[test]
fn para2fan_analytic_disk_and_roundtrip() {
    let mut e = disk();
    run(
        &mut e,
        "P=radon(I,0:5:175); [F,s,a]=para2fan(P,80,'FanRotationIncrement',5,'FanSensorSpacing',1); G=fanbeam(I,80,'FanRotationIncrement',5,'FanSensorSpacing',1); [Q,x,t]=fan2para(G,80,'FanRotationIncrement',5); [R,u,v]=para2fan(Q,80,'FanRotationIncrement',5,'FanSensorSpacing',1,'ParallelSensorSpacing',x(2)-x(1));",
    );
    assert_eq!(e.variables["a"].dims().as_ref(), [1, 72]);
    assert_eq!(e.variables["s"].dims()[1], 1);
    assert_eq!(e.variables["a"].data()[1], 5.);
    assert!(
        e.variables["s"]
            .data()
            .windows(2)
            .all(|w| (w[1] - w[0] - 1.).abs() < 1e-12)
    );
    // Compare rays inside half the disk radius; outside it edge digitization dominates.
    let f = &e.variables["F"];
    let g = &e.variables["G"];
    let r = &e.variables["R"];
    for k in 0..72 {
        for offset in -2isize..=2 {
            let fi = (f.dims()[0] as isize / 2 + offset) as usize;
            let gi = (g.dims()[0] as isize / 2 + offset) as usize;
            let ri = (r.dims()[0] as isize / 2 + offset) as usize;
            let x = f.data()[k * f.dims()[0] + fi];
            let y = g.data()[k * g.dims()[0] + gi];
            let z = r.data()[k * r.dims()[0] + ri];
            assert!(
                (x - y).abs() / y < 0.03,
                "disk angle {k}, sensor {offset}: {x} {y}"
            );
            assert!(
                (z - y).abs() / y < 0.05,
                "roundtrip angle {k}, sensor {offset}: {z} {y}"
            );
        }
    }
}
#[test]
fn fan_inverse_documented_errors_kak_slaney() {
    for (s, msg) in [
        ("ifanbeam(ones(3,360),10,'bad',1)", "unknown option"),
        ("ifanbeam(ones(3,360),10,'Filter','bad')", "filter"),
        ("ifanbeam(ones(3,360),10,'OutputSize',1.5)", "output size"),
        ("para2fan(ones(5,180),1)", "D is too small"),
        (
            "para2fan(ones(5,180),10,'FanCoverage','bad')",
            "cycle or minimal",
        ),
        ("[a,b,c,d]=para2fan(ones(5,180),10)", "at most three"),
    ] {
        let err = Engine::default().execute(s).unwrap_err();
        assert!(err.contains(msg), "{s}: {err}");
    }
}

#[test]
fn para2fan_reuses_both_half_turns_and_preserves_full_cycle() {
    // For D=4 and gamma=±30 degrees the two outer rays sample t=±2.
    // At 90 and 270 degrees all three rays have the same half-turn parity.
    let mut e = Engine::default();
    for method in ["nearest", "linear", "pchip", "spline", "v5cubic"] {
        for coverage in ["halfcycle", "cycle"] {
            run(
                &mut e,
                &format!(
                    "P=repmat((1:5)',1,12); F=para2fan(P,4,'FanSensorSpacing',30,'FanRotationIncrement',90,'ParallelCoverage','{coverage}','Interpolation','{method}');"
                ),
            );
            let f = &e.variables["F"];
            assert_eq!(f.dims().as_ref(), [3, 4]);
            let mut expected = [1., 3., 5.];
            if coverage == "halfcycle" {
                expected.reverse();
            }
            for (j, rays) in [(1, &[1., 3., 5.][..]), (3, &expected[..])] {
                for (k, &value) in rays.iter().enumerate() {
                    assert!(
                        (f.data()[3 * j + k] - value).abs() < 1e-12,
                        "{method} {coverage} {:?}",
                        f.data()
                    );
                }
            }
        }
    }
}
