use matrust::{Engine, Matrix};

type Kernel = fn(&Matrix) -> Matrix;
type Operation = (&'static str, Kernel, fn(f64) -> f64);
const OPS: [Operation; 8] = [
    ("tan", Matrix::tan, libm::tan),
    ("exp", Matrix::exp, libm::exp),
    ("log", Matrix::ln, libm::log),
    ("sqrt", Matrix::sqrt, f64::sqrt),
    ("abs", Matrix::abs, f64::abs),
    ("floor", Matrix::floor, f64::floor),
    ("ceil", Matrix::ceil, f64::ceil),
    ("round", Matrix::round, f64::round),
];

fn check(name: &str, x: f64, actual: f64, expected: f64) {
    if expected.is_nan() {
        assert!(actual.is_nan(), "{name}({x}) = {actual}, expected NaN");
    } else if expected == 0. || !expected.is_finite() || expected.abs() < f64::MIN_POSITIVE {
        assert_eq!(actual.to_bits(), expected.to_bits(), "{name}({x})");
    } else {
        let tolerance = if name == "log" {
            2e-15 * expected.abs().max(1.)
        } else {
            2e-15 * expected.abs()
        };
        assert!(
            (actual - expected).abs() <= tolerance,
            "{name}({x}) = {actual}, expected {expected}, relative error {}",
            (actual - expected) / expected
        );
    }
}

#[test]
fn transcendentals_match_scalar_over_dense_ranges_and_boundaries() {
    let mut angles: Vec<_> = (0..200_001)
        .map(|i| -8192. + i as f64 * 16384. / 200000.)
        .collect();
    for k in -5215..=5215 {
        let x = k as f64 * std::f64::consts::FRAC_PI_2;
        angles.extend([x.next_down(), x, x.next_up()]);
    }
    let mut exponents: Vec<_> = (0..200_001)
        .map(|i| -746. + i as f64 * 1457. / 200000.)
        .collect();
    for x in [
        -745.1332191019411_f64,
        -708.3964185322641,
        -700.,
        0.,
        700.,
        709.782712893384,
    ] {
        exponents.extend([x.next_down(), x, x.next_up()]);
    }
    let mut positive: Vec<_> = (0..200_001)
        .map(|i| libm::exp(-744. + i as f64 * 1453. / 200000.))
        .collect();
    for k in -1074..=1023 {
        let x = libm::scalbn(1., k);
        positive.extend([x.next_down(), x, x.next_up()]);
    }
    for (name, kernel, reference, values) in [
        (
            "tan",
            Matrix::tan as Kernel,
            libm::tan as fn(f64) -> f64,
            angles,
        ),
        ("exp", Matrix::exp, libm::exp, exponents),
        ("log", Matrix::ln, libm::log, positive),
    ] {
        let input = Matrix::from_column_vec(1, values.len(), values).unwrap();
        let output = kernel(&input);
        for (&x, &actual) in input.data().iter().zip(output.data()) {
            check(name, x, actual, reference(x));
        }
    }
}

#[test]
fn elementwise_special_values_tails_and_threads_preserve_semantics() {
    let special = [
        0.,
        -0.,
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::MIN_POSITIVE,
        0.5,
        -0.5,
        1.5,
        -1.5,
        1_f64.next_down(),
        1.,
        1_f64.next_up(),
        -745.,
        -710.,
        -700.,
        700.,
        710.,
        8192.,
        8192_f64.next_up(),
        1e20,
        -1e100,
        f64::MAX,
        -f64::MAX,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ];
    let serial = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let parallel = rayon::ThreadPoolBuilder::new()
        .num_threads(8)
        .build()
        .unwrap();
    for len in [
        0, 1, 31, 32, 33, 8191, 8192, 8193, 65535, 65536, 65537, 262143, 262144, 262145,
    ] {
        let input =
            Matrix::from_column_vec(1, len, special.into_iter().cycle().take(len).collect())
                .unwrap();
        for (name, kernel, reference) in OPS {
            let a = serial.install(|| kernel(&input));
            let b = parallel.install(|| kernel(&input));
            assert_eq!((a.rows(), a.cols()), (1, len));
            for ((&x, &actual), &other) in input.data().iter().zip(a.data()).zip(b.data()) {
                check(name, x, actual, reference(x));
                assert_eq!(
                    actual.to_bits(),
                    other.to_bits(),
                    "{name} differs across threads"
                );
            }
        }
    }
    // Verify vectorized lanes separately from mixed groups requiring scalar fallback.
    for x in special {
        let input = Matrix::filled(3, 11, x).unwrap();
        for (name, kernel, reference) in OPS {
            let actual = kernel(&input);
            assert_eq!((actual.rows(), actual.cols()), (3, 11));
            for &v in actual.data() {
                check(name, x, v, reference(x));
            }
        }
    }
}

#[test]
fn vector_groups_keep_scalar_fallback_and_tails_after_reshape() {
    // At 0.87 the scalar and vector kernels can round differently. Check
    // adjacent groups, including one where only the last lane is exceptional.
    let (rows, cols) = (257, 259);
    let mut values = vec![0.87; rows * cols];
    for group in values.as_chunks_mut::<8>().0 {
        group[7] = 8192_f64.next_up();
    }
    let original = Matrix::from_column_vec(1, values.len(), values).unwrap();
    let input = original.reshape(rows, cols).unwrap();
    let vector = wide::f64x4::splat(0.87);
    for (output, fast, scalar) in [
        (input.sin(), vector.sin(), libm::sin(0.87)),
        (input.exp(), vector.exp(), libm::exp(0.87)),
    ] {
        assert_eq!((output.rows(), output.cols()), (rows, cols));
        let (groups, tail) = output.data().as_chunks::<8>();
        for group in groups {
            assert_eq!(group[0].to_bits(), fast.to_array()[0].to_bits());
            assert_eq!(group[4].to_bits(), scalar.to_bits());
        }
        for &value in tail {
            assert_eq!(value.to_bits(), scalar.to_bits());
        }
    }
    let negated = input.map(|x| -x);
    let scalar = Matrix::scalar(3.);
    let left = scalar.zip(&input, |a, b| a - b).unwrap();
    let right = input.zip(&scalar, |a, b| a - b).unwrap();
    assert_eq!((negated.rows(), negated.cols()), (rows, cols));
    for (i, &x) in original.data().iter().enumerate() {
        assert_eq!(negated.data()[i].to_bits(), (-x).to_bits());
        assert_eq!(left.data()[i].to_bits(), (3. - x).to_bits());
        assert_eq!(right.data()[i].to_bits(), (x - 3.).to_bits());
    }
}

#[test]
fn script_math_dispatch_preserves_rounding_and_large_angle_behavior() {
    let mut engine = Engine::default();
    engine.execute("x=[-1.5 -0.5 0.5 1.5]; r=round(x); t=tan(1e20); e=exp(710); l=log(0); s=sqrt(4); a=abs(-2); f=floor(-0.5); c=ceil(-0.5);").unwrap();
    assert_eq!(engine.variables["r"].data(), &[-2., -1., 1., 2.]);
    assert!((engine.variables["t"].data()[0] - libm::tan(1e20)).abs() < 1e-15);
    assert_eq!(engine.variables["e"].data()[0], f64::INFINITY);
    assert_eq!(engine.variables["l"].data()[0], f64::NEG_INFINITY);
    assert_eq!(engine.variables["s"].data()[0], 2.);
    assert_eq!(engine.variables["a"].data()[0], 2.);
    assert_eq!(engine.variables["f"].data()[0], -1.);
    assert_eq!(
        engine.variables["c"].data()[0].to_bits(),
        (-0_f64).to_bits()
    );
}

#[test]
fn dot_power_fast_paths_and_special_values() {
    let mut engine = Engine::default();
    // Deterministic pseudo-random real data (both signs, including large chunk > 4096).
    engine
        .execute(
            "rng(0); x = randn(1, 5000) * 10; \
             sq_pow = x .^ 2; sq_mul = x .* x; \
             id_pow = x .^ 1; \
             z_pow = [x, 0, -0, NaN, Inf, -Inf] .^ 0; \
             zm_pow = [NaN, -3, 0] .^ (-0); \
             inv_pow = [2, -4, 0, -0, Inf, -Inf, NaN] .^ -1; \
             pos = [0, -0, 0.25, 1, 2, 9, 1e10, Inf, NaN]; \
             rt_pow = pos .^ 0.5; \
             rt_sqrt = sqrt(pos); \
             neg_zero_inv = 1 ./ ((-0) .^ 0.5); \
             r_neg_sq = [-2 3] .^ 2; \
             r_neg_inv = [-2 3] .^ -1; \
             r_inf_rt = Inf .^ 0.5; \
             r_ninf_sq = (-Inf) .^ 2; \
             r_nan_sq = NaN .^ 2; \
             r_ninf_nhalf = (-Inf) .^ (-0.5);",
        )
        .unwrap();

    // x.^2 == x.*x exact (bit-for-bit) on random data
    let sq_pow = engine.variables["sq_pow"].data();
    let sq_mul = engine.variables["sq_mul"].data();
    assert_eq!(sq_pow.len(), 5000);
    for (&a, &b) in sq_pow.iter().zip(sq_mul) {
        assert_eq!(a.to_bits(), b.to_bits());
    }

    // x.^1 exact
    for (&a, &b) in engine.variables["x"]
        .data()
        .iter()
        .zip(engine.variables["id_pow"].data())
    {
        assert_eq!(a.to_bits(), b.to_bits());
    }

    // x.^0 -> 1.0 everywhere, including NaN and +-Inf
    for &v in engine.variables["z_pow"].data() {
        assert_eq!(v.to_bits(), 1.0_f64.to_bits());
    }
    for &v in engine.variables["zm_pow"].data() {
        assert_eq!(v.to_bits(), 1.0_f64.to_bits());
    }

    // x.^-1 exact
    let inv = engine.variables["inv_pow"].data();
    assert_eq!(inv[0].to_bits(), 0.5_f64.to_bits());
    assert_eq!(inv[1].to_bits(), (-0.25_f64).to_bits());
    assert_eq!(inv[2].to_bits(), f64::INFINITY.to_bits());
    assert_eq!(inv[3].to_bits(), f64::NEG_INFINITY.to_bits());
    assert_eq!(inv[4].to_bits(), 0.0_f64.to_bits());
    assert_eq!(inv[5].to_bits(), (-0.0_f64).to_bits());
    assert!(inv[6].is_nan());

    // x.^0.5 vs sqrt, with -0 -> +0 (verified via 1./result == +Inf and bits)
    let rt_pow = engine.variables["rt_pow"].data();
    let rt_sqrt = engine.variables["rt_sqrt"].data();
    assert_eq!(rt_pow[0].to_bits(), 0.0_f64.to_bits());
    assert_eq!(rt_pow[1].to_bits(), 0.0_f64.to_bits()); // -0.^0.5 == +0
    assert_eq!(
        engine.variables["neg_zero_inv"].data()[0].to_bits(),
        f64::INFINITY.to_bits()
    );
    for i in 2..rt_pow.len() {
        if rt_sqrt[i].is_nan() {
            assert!(rt_pow[i].is_nan());
        } else {
            assert_eq!(rt_pow[i].to_bits(), rt_sqrt[i].to_bits());
        }
    }

    // [-2 3].^2 and [-2 3].^-1 stay real
    assert!(!engine.complex_variables.contains_key("r_neg_sq"));
    assert_eq!(engine.variables["r_neg_sq"].data(), &[4.0, 9.0]);
    assert!(!engine.complex_variables.contains_key("r_neg_inv"));
    assert_eq!(engine.variables["r_neg_inv"].data(), &[-0.5, 1.0 / 3.0]);

    // NaN / Inf bases
    assert_eq!(engine.variables["r_inf_rt"].data()[0], f64::INFINITY);
    assert_eq!(engine.variables["r_ninf_sq"].data()[0], f64::INFINITY);
    assert!(engine.variables["r_nan_sq"].data()[0].is_nan());
    assert!(!engine.complex_variables.contains_key("r_ninf_nhalf"));
    assert_eq!(engine.variables["r_ninf_nhalf"].data()[0], 0.0);
}

#[test]
fn dot_power_complex_promotion_scalar_matrix_and_expansion() {
    let mut engine = Engine::default();
    engine
        .execute(
            "c_half = [-1 4] .^ 0.5; \
             c_cbrt = [-8 8] .^ (1/3); \
             s_pos = 2 .^ [1 2 3]; \
             s_neg = (-2) .^ [0.5 1]; \
             m_pos = [2 3; 4 5] .^ [0.5 1.5; 2 0.25]; \
             m_neg_int = [-2 3; -4 5] .^ [2 3; -1 0]; \
             m_neg_frac = [2 3; -4 5] .^ [2 3; 0.5 1]; \
             exp_mat = [1; 2] .^ [1 2];",
        )
        .unwrap();

    // [-1 4].^0.5 -> complex [1i 2]
    let c_half = engine.complex_variables["c_half"].data();
    assert_eq!(c_half.len(), 2);
    assert!(c_half[0].re.abs() < 1e-15);
    assert!((c_half[0].im - 1.0).abs() < 1e-15);
    assert!((c_half[1].re - 2.0).abs() < 1e-15);
    assert_eq!(c_half[1].im, 0.0);

    // [-8 8].^(1/3) -> complex for -8: 2*(cos(pi/3) + i*sin(pi/3)) = 1 + i*sqrt(3)
    let c_cbrt = engine.complex_variables["c_cbrt"].data();
    assert_eq!(c_cbrt.len(), 2);
    assert!((c_cbrt[0].re - 1.0).abs() < 1e-14);
    assert!((c_cbrt[0].im - 3.0_f64.sqrt()).abs() < 1e-14);
    assert!((c_cbrt[1].re - 2.0).abs() < 1e-14);
    assert_eq!(c_cbrt[1].im, 0.0);

    // scalar .^ matrix
    assert!(!engine.complex_variables.contains_key("s_pos"));
    assert_eq!(engine.variables["s_pos"].data(), &[2.0, 4.0, 8.0]);
    let s_neg = engine.complex_variables["s_neg"].data();
    assert_eq!(s_neg.len(), 2);
    assert!(s_neg[0].re.abs() < 1e-15);
    assert!((s_neg[0].im - 2.0_f64.sqrt()).abs() < 1e-15);
    assert!((s_neg[1].re + 2.0).abs() < 1e-15);
    assert_eq!(s_neg[1].im, 0.0);

    // same-shape matrix .^ matrix: all-positive stays real
    assert!(!engine.complex_variables.contains_key("m_pos"));
    assert_eq!(
        (
            engine.variables["m_pos"].rows(),
            engine.variables["m_pos"].cols()
        ),
        (2, 2)
    );
    // negative base with integer exponents stays real
    assert!(!engine.complex_variables.contains_key("m_neg_int"));
    assert_eq!(
        engine.variables["m_neg_int"].data(),
        &[4.0, -0.25, 27.0, 1.0]
    );
    // one negative base with fractional exponent promotes to complex
    let m_neg_frac = engine.complex_variables["m_neg_frac"].data();
    assert_eq!(
        (
            engine.complex_variables["m_neg_frac"].rows(),
            engine.complex_variables["m_neg_frac"].cols()
        ),
        (2, 2)
    );
    assert!((m_neg_frac[0].re - 4.0).abs() < 1e-15 && m_neg_frac[0].im == 0.0);
    assert!(m_neg_frac[1].re.abs() < 1e-15 && (m_neg_frac[1].im - 2.0).abs() < 1e-15);
    assert!((m_neg_frac[2].re - 27.0).abs() < 1e-15 && m_neg_frac[2].im == 0.0);
    assert!((m_neg_frac[3].re - 5.0).abs() < 1e-15 && m_neg_frac[3].im == 0.0);

    // real expansion [1;2].^[1 2] unchanged -> [1 1; 2 4] (column-major: [1, 2, 1, 4])
    assert!(!engine.complex_variables.contains_key("exp_mat"));
    assert_eq!(
        (
            engine.variables["exp_mat"].rows(),
            engine.variables["exp_mat"].cols()
        ),
        (2, 2)
    );
    assert_eq!(engine.variables["exp_mat"].data(), &[1.0, 2.0, 1.0, 4.0]);
}

#[test]
fn dot_power_non_special_exponents_bit_identical_to_powf() {
    let mut engine = Engine::default();
    let bases = [
        0.0_f64,
        -0.0,
        1e-12,
        0.3,
        0.7,
        1.0,
        1.3,
        2.5,
        std::f64::consts::PI,
        17.7,
        1e5,
        f64::INFINITY,
        f64::NAN,
    ];
    let exponents = [
        3.0_f64,
        -2.0,
        4.0,
        1.5,
        -0.5,
        0.25,
        -1.75,
        2.5,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ];
    engine.variables.insert(
        "x".into(),
        Matrix::from_column_vec(1, bases.len(), bases.to_vec()).unwrap(),
    );
    for p in exponents {
        engine
            .variables
            .insert("p".into(), Matrix::from_column_vec(1, 1, vec![p]).unwrap());
        engine.execute("y = x .^ p;").unwrap();
        assert!(
            !engine.complex_variables.contains_key("y"),
            "unexpected complex promotion for p={p}"
        );
        let got = engine.variables["y"].data();
        assert_eq!(got.len(), bases.len());
        for (&x, &actual) in bases.iter().zip(got) {
            let expected = x.powf(p);
            if expected.is_nan() {
                assert!(actual.is_nan(), "x={x}, p={p}: expected NaN, got {actual}");
            } else {
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "x={x}, p={p}: got {actual} vs powf {expected}"
                );
            }
        }
    }
}

#[test]
fn compound_real_expressions_match_separate_kernels_bit_for_bit() {
    for workers in [1, 8] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                let mut engine = Engine::default();
                // Last chunk has complete SIMD groups plus a 1-3 lane tail.
                // The outlier forces fallback for its group only, even where
                // a column ends or the next worker starts.
                for (rows, cols) in [(1, 65541), (2, 32771), (257, 259)] {
                    let mut values = vec![0.87; rows * cols];
                    for group in values.as_chunks_mut::<8>().0 {
                        group[7] = 8192_f64.next_up();
                    }
                    values[0] = -0.;
                    values[1024] = f64::from_bits(1);
                    let x = Matrix::from_column_vec(rows, cols, values).unwrap();
                    engine.variables.insert("x".into(), x.clone());
                    engine
                        .execute("y=exp(-x).*sin(3*x)+sqrt(x); z=cos(x)-(abs(2-x).*(x+sin(x)));")
                        .unwrap();
                    let y = x
                        .map(|v| -v)
                        .exp()
                        .coordinate_multiply(&x.map(|v| 3. * v).sin())
                        .unwrap()
                        .coordinate_add(&x.sqrt())
                        .unwrap();
                    let z = x
                        .cos()
                        .coordinate_subtract(
                            &x.map(|v| 2. - v)
                                .abs()
                                .coordinate_multiply(&x.coordinate_add(&x.sin()).unwrap())
                                .unwrap(),
                        )
                        .unwrap();
                    for (name, expected) in [("y", y), ("z", z), ("x", x)] {
                        let actual = &engine.variables[name];
                        assert_eq!((actual.rows(), actual.cols()), (rows, cols));
                        for (i, (got, want)) in
                            actual.data().iter().zip(expected.data()).enumerate()
                        {
                            assert_eq!(got.to_bits(), want.to_bits(), "{name} at {i}");
                        }
                    }
                }
            });
    }
}

#[test]
fn compound_real_expressions_preserve_shadowing_and_complex_promotion() {
    let mut engine = Engine::default();
    engine
        .execute(
            "x=ones(1,65539); sin=@(v) v+2; a=sin(x)+exp(-x); clear sin; \
         cos=[7 8]; b=cos(x)+abs(x); x(end)=-4; c=sqrt(x)+abs(x);",
        )
        .unwrap();
    assert_eq!(
        engine.variables["a"].data()[0],
        3. + Matrix::filled(1, 32, -1.).unwrap().exp().data()[0]
    );
    assert!(engine.variables["b"].data().iter().all(|&v| v == 8.));
    let c = engine.complex_variables["c"].data();
    assert_eq!((c[0].re, c[0].im), (2., 0.));
    assert_eq!((c[65538].re, c[65538].im), (4., 2.));

    let mut local = Engine::default();
    local
        .execute("x=ones(1,65539); a=cos(x)+sin(x);\nfunction y=sin(x)\ny=x+4;\nend")
        .unwrap();
    let expected = local.variables["x"].cos();
    for (&got, &v) in local.variables["a"].data().iter().zip(expected.data()) {
        assert_eq!(got, v + 5.);
    }
}

#[test]
fn compound_real_expressions_charge_each_intermediate() {
    let mut engine = Engine::default();
    let len = 65537;
    engine
        .variables
        .insert("x".into(), Matrix::filled(1, len, 0.87).unwrap());
    let statement = "y=cos(2*x)-exp(-x);";
    // Scalar literal, scale, cos, negation, exp, difference. Reads of x are shared.
    let units = 1 + 5 * len;
    engine.limits.evaluation_units = Some(units);
    engine.execute(statement).unwrap();
    assert_eq!(engine.evaluated_elements, units);
    engine.limits.evaluation_units = Some(units - 1);
    let error = engine.execute(statement).unwrap_err();
    assert!(error.contains("evaluation budget"), "{error}");
}
