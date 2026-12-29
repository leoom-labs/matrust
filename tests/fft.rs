use matrust::{
    Array, Complex64, ComplexMatrix, Engine, LogicalMatrix, Matrix,
    dsp::{self, FftOptions, TransformDirection},
};
use std::sync::atomic::{AtomicBool, Ordering};
const BUDGET: usize = 256 * 1024 * 1024;

fn values(a: &Array) -> Vec<Complex64> {
    match a {
        Array::Numeric(a) => a.data().iter().map(|&x| Complex64::new(x, 0.)).collect(),
        Array::Complex(a) => a.data().to_vec(),
        Array::Logical(a) => a
            .data()
            .iter()
            .map(|&x| Complex64::new(f64::from(x), 0.))
            .collect(),
        _ => panic!("numeric result expected"),
    }
}
fn compare(a: &[Complex64], b: &[Complex64], tolerance: f64) {
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().zip(b) {
        assert!(
            (a.re - b.re).abs() <= tolerance * (1. + b.re.abs()),
            "real {a:?} versus {b:?}"
        );
        assert!(
            (a.im - b.im).abs() <= tolerance * (1. + b.im.abs()),
            "imaginary {a:?} versus {b:?}"
        );
    }
}
// Independent O(N^2) definition ONLY for small test vectors; not a production
// transform and not a RustFFT-internal reference. Includes explicit coordinate
// gathering so an identical production scatter bug cannot validate itself.
fn definition(a: &Array, n: usize, dim: usize, inverse: bool) -> Vec<Complex64> {
    let input = values(a);
    let (rows, cols) = if dim == 1 {
        (n, a.cols())
    } else {
        (a.rows(), n)
    };
    let mut output = vec![Complex64::new(0., 0.); rows * cols];
    for column in 0..cols {
        for row in 0..rows {
            let frequency = if dim == 1 { row } else { column };
            let mut sum = Complex64::new(0., 0.);
            for t in 0..n {
                let (r, c) = if dim == 1 { (t, column) } else { (row, t) };
                if r < a.rows() && c < a.cols() {
                    let angle = (if inverse { 1. } else { -1. })
                        * std::f64::consts::TAU
                        * (frequency * t) as f64
                        / n as f64;
                    sum += input[c * a.rows() + r] * Complex64::new(angle.cos(), angle.sin());
                }
            }
            output[column * rows + row] = if inverse { sum / n as f64 } else { sum };
        }
    }
    output
}

#[test]
fn typed_two_axis_padded_truncated_prime_transforms_match_independent_definition() {
    let cancel = AtomicBool::new(false);
    let inputs = [
        Array::Numeric(
            Matrix::from_column_vec(3, 5, (0..15).map(|i| (i as f64 - 4.) / 8.).collect()).unwrap(),
        ),
        Array::Logical(
            LogicalMatrix::from_column_vec(
                3,
                5,
                (0usize..15)
                    .map(|i| u8::from(i.is_multiple_of(3)))
                    .collect(),
                &cancel,
            )
            .unwrap(),
        ),
        Array::Complex(
            ComplexMatrix::from_column_vec(
                3,
                5,
                (0..15)
                    .map(|i| Complex64::new((i as f64 - 4.) / 8., ((i * 7) % 11) as f64 / 16.))
                    .collect(),
                &cancel,
            )
            .unwrap(),
        ),
    ];
    for input in inputs {
        let alias = input.clone();
        let original = values(&input);
        for dim in [1, 2] {
            for n in [0, 1, 2, 3, 5, 8, 17, 31] {
                for direction in [TransformDirection::Forward, TransformDirection::Inverse] {
                    let out = dsp::fourier(
                        &input,
                        FftOptions {
                            length: Some(n),
                            dimension: Some(dim),
                        },
                        direction,
                        BUDGET,
                        &cancel,
                    )
                    .unwrap();
                    assert_eq!(
                        (out.rows(), out.cols()),
                        if dim == 1 { (n, 5) } else { (3, n) }
                    );
                    compare(
                        &values(&out),
                        &definition(&input, n, dim, direction == TransformDirection::Inverse),
                        2e-12,
                    );
                }
            }
        }
        assert!(input.same_snapshot(&alias));
        for (a, b) in values(&input).iter().zip(original) {
            assert_eq!(a.re.to_bits(), b.re.to_bits());
            assert_eq!(a.im.to_bits(), b.im.to_bits());
        }
    }
}

#[test]
fn vector_output_reuses_the_lane_without_changing_padding_or_class() {
    let cancel = AtomicBool::new(false);
    let mut e = Engine::default();
    e.execute("a=[2 -3 0 7]; b=logical([1;0;0;1]); c=[1+2i 2-1i 3+4i -5i]; d=zeros(0,1);")
        .unwrap();
    for (name, dim) in [("a", 2), ("b", 1), ("c", 2), ("d", 1)] {
        let input = e.array(name).unwrap();
        let original = values(&input);
        for n in [1, 3, 4, 7, 16] {
            for direction in [TransformDirection::Forward, TransformDirection::Inverse] {
                let inverse = direction == TransformDirection::Inverse;
                let output = dsp::fourier(
                    &input,
                    FftOptions {
                        length: Some(n),
                        dimension: Some(dim),
                    },
                    direction,
                    BUDGET,
                    &cancel,
                )
                .unwrap();
                let shape = if dim == 1 { (n, 1) } else { (1, n) };
                assert_eq!((output.rows(), output.cols()), shape);
                if !inverse || name == "c" {
                    assert!(matches!(output, Array::Complex(_)));
                }
                compare(
                    &values(&output),
                    &definition(&input, n, dim, inverse),
                    1e-12,
                );
            }
        }
        assert_eq!(values(&input), original);
    }
}

#[test]
fn reusable_plan_matches_fresh_transforms_across_shapes_directions_and_lengths() {
    let cancel = AtomicBool::new(false);
    let input: Array = Matrix::from_column_vec(2, 3, vec![1., 2., 3., 4., 5., 6.])
        .unwrap()
        .into();
    let mut plan = None;
    use TransformDirection::{Forward, Inverse};
    for (n, dim, direction) in [
        (4096, 1, Forward),
        (4096, 2, Forward),
        (4096, 2, Inverse),
        (8192, 1, Inverse),
        (4095, 1, Inverse),
    ] {
        let options = FftOptions {
            length: Some(n),
            dimension: Some(dim),
        };
        let actual = options
            .fourier_with_plan(&input, direction, BUDGET, &cancel, &mut plan)
            .unwrap();
        let fresh = dsp::fourier(&input, options, direction, BUDGET, &cancel).unwrap();
        assert_eq!((actual.rows(), actual.cols()), (fresh.rows(), fresh.cols()));
        assert!(matches!(actual, Array::Complex(_)));
        compare(&values(&actual), &values(&fresh), 0.);
        assert_eq!(plan.is_some(), n.is_power_of_two());
    }
}

#[test]
fn inverse_real_class_requires_exact_effective_symmetry_in_every_lane() {
    let mut e = Engine::default();
    e.execute("A=[10 4; -2+2i 1+3i; -2 8; -2-2i 1-3i]; R=ifft(A); C=ifft([A [1;2;3;4]]); Row=ifft(A.',[],2); Pad=ifft([2 0],4); Trunc=ifft([2 0 3i],2); Almost=ifft([2 1+1i 0 1-1.0000000000000002i]);").unwrap();
    assert!(e.array("R").unwrap().is_numeric_array());
    assert!(matches!(e.array("R"), Some(Array::Numeric(_))));
    assert!(matches!(e.array("Row"), Some(Array::Numeric(_))));
    assert!(matches!(e.array("Pad"), Some(Array::Numeric(_))));
    assert!(matches!(e.array("Trunc"), Some(Array::Numeric(_))));
    assert!(matches!(e.array("C"), Some(Array::Complex(_))));
    assert!(matches!(e.array("Almost"), Some(Array::Complex(_))));
    compare(
        &values(&e.array("R").unwrap()),
        &definition(&e.array("A").unwrap(), 4, 1, true),
        1e-13,
    );
    e.execute("Special=ifft([Inf 0]);").unwrap();
    assert!(matches!(e.array("Special"), Some(Array::Complex(_))));
}

#[test]
fn default_dimension_empty_shapes_known_quarter_turn_and_round_trip() {
    let mut e = Engine::default();
    e.execute("A=[1 2 3 4]; Alias=A; F=fft(A); C=fft(A.'); R=ifft(F); E=fft([]); E03=fft(zeros(0,3)); E30=ifft(zeros(3,0)); EP=fft(zeros(0,3),4); Z=fft(A,0); S=fft(3); L=fft(logical([1 0 1 0])); LS=fft(A,true); LD=fft(A,[],true);").unwrap();
    compare(
        &values(&e.array("F").unwrap()),
        &[
            Complex64::new(10., 0.),
            Complex64::new(-2., 2.),
            Complex64::new(-2., 0.),
            Complex64::new(-2., -2.),
        ],
        1e-14,
    );
    compare(
        &values(&e.array("R").unwrap()),
        &values(&e.array("A").unwrap()),
        1e-14,
    );
    assert_eq!(
        (e.array("C").unwrap().rows(), e.array("C").unwrap().cols()),
        (4, 1)
    );
    compare(
        &values(&e.array("LS").unwrap()),
        &[Complex64::new(1., 0.)],
        0.,
    );
    compare(
        &values(&e.array("LD").unwrap()),
        &values(&e.array("A").unwrap()),
        0.,
    );
    for (name, shape) in [
        ("E", (0, 0)),
        ("E03", (0, 3)),
        ("E30", (3, 0)),
        ("EP", (4, 3)),
        ("Z", (1, 0)),
    ] {
        let a = e.array(name).unwrap();
        assert_eq!((a.rows(), a.cols()), shape);
        assert!(values(&a).iter().all(|z| z.re == 0. && z.im == 0.));
    }
    assert!(
        e.array("A")
            .unwrap()
            .same_snapshot(&e.array("Alias").unwrap())
    );
}

#[test]
fn unsupported_shapes_options_and_budget_errors_preserve_destination_and_aliases() {
    let mut e = Engine::default();
    e.execute("saved=[7 8];Alias=saved;").unwrap();
    for expression in [
        "fft([1 2],-1)",
        "fft([1 2],1.5)",
        "fft([1 2],Inf)",
        "fft([1 2],1048577)",
        "fft([1 2],[],33)",
        "fft([1 2],[],0)",
        "ifft([1 2],[],1,'nonsymmetric')",
        "fft('abc')",
        "fft({1})",
        "fft([1 2],1i)",
    ] {
        assert!(
            e.execute(&format!("saved={expression};")).is_err(),
            "{expression}"
        );
        assert!(
            e.array("saved")
                .unwrap()
                .same_snapshot(&e.array("Alias").unwrap())
        );
    }
    let input: Array = Matrix::scalar(1.).into();
    assert!(
        dsp::fourier(
            &input,
            FftOptions::default(),
            TransformDirection::Forward,
            1,
            &AtomicBool::new(false)
        )
        .unwrap_err()
        .contains("budget")
    );
    let stopped = AtomicBool::new(true);
    assert_eq!(
        dsp::fourier(
            &input,
            FftOptions::default(),
            TransformDirection::Forward,
            BUDGET,
            &stopped
        )
        .unwrap_err(),
        "Calculation cancelled"
    );
    stopped.store(false, Ordering::Relaxed);
    assert!(
        dsp::fourier(
            &input,
            FftOptions::default(),
            TransformDirection::Forward,
            BUDGET,
            &stopped
        )
        .is_ok()
    );
}

#[test]
fn local_functions_keep_precedence_over_builtins() {
    let mut e = Engine::default();
    e.execute("R=fft(2);S=ifft(3);function y=fft(x);y=x+7;end;function y=ifft(x);y=x+9;end")
        .unwrap();
    assert_eq!(e.variables["R"].data(), &[9.]);
    assert_eq!(e.variables["S"].data(), &[12.]);
}

#[test]
fn large_prime_and_power_of_two_round_trips_match_in_one_and_eight_worker_pools() {
    let pools = [1, 8].map(|workers| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
    });
    let cancel = AtomicBool::new(false);
    for (rows, cols, dim) in [(65521, 1, 1), (32768, 9, 1), (9, 32768, 2)] {
        let input: Array = ComplexMatrix::from_column_vec(
            rows,
            cols,
            (0..rows * cols)
                .map(|i| Complex64::new(((i * 3) % 31) as f64 / 16., ((i * 7) % 17) as f64 / 8.))
                .collect(),
            &cancel,
        )
        .unwrap()
        .into();
        let alias = input.clone();
        let mut first: Option<Vec<Complex64>> = None;
        for pool in &pools {
            let options = FftOptions {
                length: None,
                dimension: Some(dim),
            };
            let transformed = pool
                .install(|| {
                    dsp::fourier(
                        &input,
                        options,
                        TransformDirection::Forward,
                        BUDGET,
                        &cancel,
                    )
                })
                .unwrap();
            if let Some(expected) = &first {
                compare(&values(&transformed), expected, 0.);
            } else {
                first = Some(values(&transformed));
            }
            let restored = pool
                .install(|| {
                    dsp::fourier(
                        &transformed,
                        options,
                        TransformDirection::Inverse,
                        BUDGET,
                        &cancel,
                    )
                })
                .unwrap();
            compare(&values(&restored), &values(&input), 2e-10);
            assert!(input.same_snapshot(&alias));
        }
    }
}

#[test]
fn symmetric_inverse_reconstructs_conjugate_half_and_matches_numpy_reference() {
    let mut e = Engine::default();
    // Red case: [1 2+1i 3 99] -> irfft([1, 2+1j, 3], 4) = [2, -1, 0, 0]
    e.execute(
        "R=ifft([1 2+1i 3 99],'symmetric');\
         R2=ifft([1 2+1i 3 -500i],'symmetric');\
         PadCol=ifft([1;2],4,'symmetric');\
         M=[1+2i 3-1i 5i; 4+1.5i -2+0.5i 1.25-0.75i];\
         Lanes1=ifft(M,5,1,'symmetric');\
         Lanes2=ifft(M,5,2,'symmetric');\
         Odd5=ifft([2-9i -0.5+1.25i 1.5-0.75i 99-99i -42+7i],'symmetric');\
         Trunc3=ifft([1.5+4i -0.25+0.5i 99+99i 12-3i -8+4i],3,'symmetric');\
         N1=ifft(3.5-8i,'symmetric');\
         N2=ifft([3.5-8i -1.5+4i],'symmetric');\
         N0=ifft([1 2+1i],0,'symmetric');\
         E0=ifft([],'symmetric');\
         E03=ifft(zeros(0,3),'symmetric');\
         E30=ifft(zeros(3,0),'symmetric');\
         EP=ifft(zeros(0,3),4,'symmetric');\
         RealIn=ifft([1 2 3 99],'symmetric');\
         LogIn=ifft(logical([1 0 1 1]),'symmetric');",
    )
    .unwrap();

    let assert_real_values = |name: &str, shape: (usize, usize), expected: &[f64]| {
        let a = e.array(name).unwrap_or_else(|| panic!("missing {name}"));
        assert!(
            matches!(a, Array::Numeric(_)),
            "{name} should be real double Matrix, got {a:?}"
        );
        assert_eq!((a.rows(), a.cols()), shape, "{name} shape");
        let expected_c: Vec<Complex64> = expected.iter().map(|&x| Complex64::new(x, 0.)).collect();
        compare(&values(&a), &expected_c, 1e-13);
    };

    assert_real_values("R", (1, 4), &[2.0, -1.0, 0.0, 0.0]);
    assert_real_values("R2", (1, 4), &[2.0, -1.0, 0.0, 0.0]);
    assert_real_values("PadCol", (4, 1), &[1.25, 0.25, -0.75, 0.25]);
    assert_real_values(
        "Lanes1",
        (5, 3),
        &[
            1.8,
            0.12379328122282383,
            -1.4470983423753998,
            -0.7417560396244322,
            1.2650611007770083,
            -0.2,
            0.16257510124101135,
            1.1296565450414633,
            1.3647706459584528,
            0.5429977077590727,
            0.5,
            0.43982545207601975,
            -0.2281729214997318,
            -0.5808440728752157,
            -0.13080845770107233,
        ],
    );
    assert_real_values(
        "Lanes2",
        (2, 5),
        &[
            1.4000000000000001,
            0.5,
            -0.22432750481694796,
            0.13440217974127955,
            1.3664067402573594,
            1.1988480873403908,
            -2.908047526757233,
            2.0045960980344724,
            1.3659682913168218,
            0.1621536348838571,
        ],
    );
    assert_real_values(
        "Odd5",
        (1, 5),
        &[
            0.8,
            -0.4464062779597928,
            0.16800401446517538,
            1.3264231765347407,
            0.15197908695987686,
        ],
    );
    assert_real_values(
        "Trunc3",
        (1, 3),
        &[0.3333333333333333, 0.29465819873852045, 0.8720084679281461],
    );
    assert_real_values("N1", (1, 1), &[3.5]);
    assert_real_values("N2", (1, 2), &[1.0, 2.5]);
    assert_real_values("N0", (1, 0), &[]);
    assert_real_values("E0", (0, 0), &[]);
    assert_real_values("E03", (0, 3), &[]);
    assert_real_values("E30", (3, 0), &[]);
    assert_real_values("EP", (4, 3), &[0.0; 12]);
    assert_real_values("RealIn", (1, 4), &[2.0, -0.5, 0.0, -0.5]);
    assert_real_values("LogIn", (1, 4), &[0.5, 0.0, 0.5, 0.0]);

    // Invalid dimensions, oversize, and alias-preserving error handling
    e.execute("saved=[7 8];Alias=saved;").unwrap();
    for expression in [
        "ifft([1 2],[],33,'symmetric')",
        "ifft([1 2],[],0,'symmetric')",
        "ifft([1 2],1048577,'symmetric')",
        "ifft('symmetric')",
    ] {
        assert!(
            e.execute(&format!("saved={expression};")).is_err(),
            "{expression}"
        );
        assert!(
            e.array("saved")
                .unwrap()
                .same_snapshot(&e.array("Alias").unwrap())
        );
    }

    // Budget and cancellation checks on dsp::fourier_symmetric
    let input: Array = Matrix::scalar(1.).into();
    assert!(
        dsp::fourier_symmetric(&input, FftOptions::default(), 1, &AtomicBool::new(false))
            .unwrap_err()
            .contains("budget")
    );
    let stopped = AtomicBool::new(true);
    assert_eq!(
        dsp::fourier_symmetric(&input, FftOptions::default(), BUDGET, &stopped).unwrap_err(),
        "Calculation cancelled"
    );
}

#[test]
fn grouped_short_transforms_preserve_lane_order_remainders_and_tight_budgets() {
    // 16 full 512-row blocks plus a short final block. A single impulse at
    // n/4 has the exact four-bin cycle 1, -i, -1, i, scaled by its amplitude.
    const N: usize = 32;
    const LANES: usize = 8195;
    let cancel = AtomicBool::new(false);
    for dim in [1, 2] {
        let index = |lane: usize, k: usize| {
            if dim == 1 {
                lane * N + k
            } else {
                k * LANES + lane
            }
        };
        let (rows, cols) = if dim == 1 { (N, LANES) } else { (LANES, N) };
        let mut impulse = vec![0.; N * LANES];
        for lane in 0..LANES {
            impulse[index(lane, N / 4)] = (lane + 1) as f64;
        }
        let input: Array = Matrix::from_column_vec(rows, cols, impulse).unwrap().into();
        let alias = input.clone();
        let options = FftOptions {
            length: None,
            dimension: Some(dim),
        };
        let planning = 1024 * 1024 + N * 128;
        let tight = planning + 4 * N * 16;
        for (workers, headroom) in [(1, BUDGET / 2), (8, tight), (8, BUDGET / 2)] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let spectrum = pool
                .install(|| {
                    dsp::fourier(
                        &input,
                        options,
                        TransformDirection::Forward,
                        16 * N * LANES + headroom,
                        &cancel,
                    )
                })
                .unwrap();
            let Array::Complex(z) = &spectrum else {
                panic!("expected complex FFT")
            };
            for lane in 0..LANES {
                let a = (lane + 1) as f64;
                let cycle = [(a, 0.), (0., -a), (-a, 0.), (0., a)];
                for k in 0..N {
                    let point = z.data()[index(lane, k)];
                    assert_eq!((point.re, point.im), cycle[k % 4]);
                }
            }
            let back = pool
                .install(|| {
                    dsp::fourier_symmetric(&spectrum, options, 8 * N * LANES + headroom, &cancel)
                })
                .unwrap();
            let (Array::Numeric(original), Array::Numeric(restored)) = (&input, back) else {
                panic!("expected real inverse")
            };
            assert_eq!((restored.rows(), restored.cols()), (rows, cols));
            assert_eq!(original.data(), restored.data());
            assert!(input.same_snapshot(&alias));
        }
    }
}

/// Expected numbers: numpy.fft.fft and ifft along axis 0, 1 and 2 of the same array.
#[test]
fn one_dimension_of_an_nd_array_is_transformed() {
    let mut e = Engine::default();
    e.execute(
        "x=reshape([1 4 9 5 3 3 5 9 4 1 0 1 4 9 5 3 3 5 9 4 1 0 1 4],2,3,4); close=@(a,b) max(abs(a(:)-b(:)))<1e-13;\n\
         f1=fft(x); assert(isequal(size(f1),[2 3 4])); assert(close(f1,[5 -3 14 4 6 0 14 -4 5 3 1 -1 13 -5 8 2 8 -2 13 5 1 1 5 -3]));\n\
         f2=fft(x,[],2); r=sqrt(3); assert(isequal(size(f2),[2 3 4])); assert(close(f2(:,:,3),[12 17 -1i*r 5+1i*r 1i*r 5-1i*r]));\n\
         f3=fft(x,[],3); assert(isequal(size(f3),[2 3 4])); assert(close(f3(2,:,:),[26 9 13 -5-5i 2-1i -2+3i 0 7 3 -5+5i 2+1i -2-3i]));\n\
         n3=fft(x,3,3); assert(isequal(size(n3),[2 3 3])); assert(close(n3(1,2,:),[18 4.5+0.866025403784439i 4.5-0.866025403784439i]));\n\
         i2=ifft(x,5,2); assert(isequal(size(i2),[2 5 4])); assert(close(i2(2,:,4),[1.6 0.152786404500042+0.470228201833979i 1.04721359549996-0.760845213036123i 1.04721359549996+0.760845213036123i 0.152786404500042-0.470228201833979i]));\n\
         assert(close(ifft(f3,[],3),x)); b=ifft(f2,[],2,'symmetric'); assert(isreal(b) && close(b,x));\n\
         s=fft(single(x),[],3); assert(isa(s,'single')); assert(max(abs(double(s(:))-f3(:)))<1e-5);\n\
         m=[1 2;3 4]; assert(isequal(fft(m,[],3),m)); t=fft(m,2,3); assert(isequal(size(t),[2 2 2])); assert(isequal(t(:,:,2),m));",
    )
    .unwrap();
    assert!(e.execute("fft(ones(2,2,2),[],0);").is_err());
}
