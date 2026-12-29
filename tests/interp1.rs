//! Independent analytic contract tests; no fabricated MATLAB fixture.
use matrust::{
    Array, Engine, Matrix,
    array::{InterpolationMethod, interpolate_vectors},
};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};
fn row(data: &[f64]) -> Matrix {
    Matrix::from_column_slice(1, data.len(), data).unwrap()
}
fn run(x: &Matrix, v: &Matrix, q: &Matrix, method: InterpolationMethod, fill: f64) -> Matrix {
    interpolate_vectors(x, v, q, method, fill, &AtomicBool::new(false)).unwrap()
}

#[test]
fn affine_nonuniform_unsorted_pairs_and_query_shapes() {
    for (x, v) in [
        ([4., 0., 1.], [9., 1., 3.]),
        ([0., 1., 4.], [1., 3., 9.]),
        ([4., 1., 0.], [9., 3., 1.]),
    ] {
        for column_x in [false, true] {
            let x = Matrix::from_column_slice(
                if column_x { 3 } else { 1 },
                if column_x { 1 } else { 3 },
                &x,
            )
            .unwrap();
            let v = Matrix::from_column_slice(
                if column_x { 1 } else { 3 },
                if column_x { 3 } else { 1 },
                &v,
            )
            .unwrap();
            let q = Matrix::from_column_slice(2, 3, &[0., 0.5, 1., 2., 3., 4.]).unwrap();
            let output = run(&x, &v, &q, InterpolationMethod::Linear, f64::NAN);
            assert_eq!((output.rows(), output.cols()), (2, 3));
            assert_eq!(output.data(), &[1., 2., 3., 5., 7., 9.]);
            for (rows, cols) in [(0, 0), (1, 0), (0, 1), (0, 3), (3, 0)] {
                let q = Matrix::from_column_vec(rows, cols, vec![]).unwrap();
                let output = run(&x, &v, &q, InterpolationMethod::Nearest, 7.);
                assert_eq!((output.rows(), output.cols()), (rows, cols));
            }
        }
    }
}

#[test]
fn stored_knots_fill_bits_nan_queries_and_nearest_ties() {
    let fill = f64::from_bits(0x7ff800000000005a);
    let x = row(&[4., 0., 1.]);
    let v = row(&[40., -0., 10.]);
    let q = row(&[
        -1.,
        0.,
        0.5,
        1.,
        2.5,
        4.,
        5.,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NAN,
    ]);
    for method in [InterpolationMethod::Linear, InterpolationMethod::Nearest] {
        let out = run(&x, &v, &q, method, fill);
        for i in [0, 6, 7, 8] {
            assert_eq!(out.data()[i].to_bits(), fill.to_bits());
        }
        assert_eq!(out.data()[1].to_bits(), (-0.0f64).to_bits());
        assert_eq!(out.data()[3], 10.);
        assert_eq!(out.data()[5], 40.);
        assert!(out.data()[9].is_nan());
    }
    let nearest = run(&x, &v, &q, InterpolationMethod::Nearest, -7.);
    assert_eq!(nearest.data()[2], 10.);
    assert_eq!(nearest.data()[4], 40.);
    assert!(nearest.data()[9].is_nan());
}

#[test]
fn finite_extremes_subnormal_spans_and_exact_adjacent_knots() {
    let max = f64::MAX;
    let tiny = f64::from_bits(1);
    let x = row(&[-max, max]);
    let q = row(&[-max, -max / 2., 0., max / 2., max]);
    let linear = run(&x, &x, &q, InterpolationMethod::Linear, 0.);
    assert_eq!(linear.data()[0].to_bits(), (-max).to_bits());
    assert_eq!(linear.data()[4].to_bits(), max.to_bits());
    assert_eq!(linear.data()[2], 0.);
    for (got, want) in linear.data().iter().zip(q.data()) {
        assert!(got.is_finite());
        assert!((got / max - want / max).abs() <= 4. * f64::EPSILON);
    }
    let nearest = run(
        &x,
        &row(&[1., 2.]),
        &row(&[-tiny, 0., tiny]),
        InterpolationMethod::Nearest,
        0.,
    );
    assert_eq!(nearest.data(), &[1., 2., 2.]);
    assert_eq!(
        run(
            &row(&[0., 2. * tiny]),
            &row(&[2., 4.]),
            &row(&[tiny]),
            InterpolationMethod::Linear,
            0.
        )
        .data(),
        &[3.]
    );
    let next = f64::from_bits(1.0f64.to_bits() + 1);
    let endpoints = run(
        &row(&[1., next]),
        &row(&[-0., max]),
        &row(&[1., next]),
        InterpolationMethod::Linear,
        0.,
    );
    assert_eq!(endpoints.data()[0].to_bits(), (-0.0f64).to_bits());
    assert_eq!(endpoints.data()[1], max);
    for values in [[max, max], [max / 2., max], [-max, -max / 2.]] {
        let result = run(
            &row(&[0., 1.]),
            &row(&values),
            &row(&[0.25, 0.5, 0.75]),
            InterpolationMethod::Linear,
            0.,
        );
        assert!(
            result
                .data()
                .iter()
                .all(|&v| v.is_finite() && v >= values[0] && v <= values[1])
        );
    }
}

#[test]
fn public_options_aliases_fill_and_invalid_forms_preserve_destinations() {
    let mut e = Engine::default();
    e.execute("x=[4 0 1];v=[9 1 3];alias=v;q=[0 0.5;2 4];a=interp1(x,v,q);method=char('nearest');b=interp1(x,v,q,method,-7);c=interp1(x,v,[-1 5],'linear',-7);args={x,v,q,'linear'};d=interp1(args{:});").unwrap();
    assert_eq!(e.variables["a"].data(), e.variables["d"].data());
    assert_eq!(e.variables["a"].data(), &[1., 5., 2., 9.]);
    assert_eq!(e.variables["c"].data(), &[-7., -7.]);
    assert!(
        e.array("v")
            .unwrap()
            .same_snapshot(&e.array("alias").unwrap())
    );
    e.execute("out=29;").unwrap();
    let before = e.workspace();
    for call in [
        "interp1(x,v,q,\"linea\")",
        "interp1(x,v,q,'linear',[1 2])",
        "interp1(x,v,q,'linear',true)",
        "interp1(logical(x),v,q)",
        "interp1(x,v,char('q'))",
        "interp1({1},v,q)",
        "interp1([0 0],[1 2],[])",
        "interp1([0 -0],[1 2],[])",
        "interp1([0 Inf],[1 2],[])",
        "interp1(0,1,[])",
        "interp1([],[],[])",
        "interp1([0 1],[1 2 3],q)",
        "interp1([0 1;2 3],[1 2;3 4],q)",
    ] {
        assert!(e.execute(&format!("out={call};")).is_err(), "{call}");
        for (name, value) in &before {
            assert!(
                e.array(name).unwrap().same_snapshot(value),
                "{name}: {call}"
            );
        }
    }
    let cancel = e.cancellation();
    cancel.store(true, Ordering::Relaxed);
    assert!(
        e.execute("out=interp1(x,v,q);")
            .unwrap_err()
            .contains("cancelled")
    );
    assert!(e.array("out").unwrap().same_snapshot(&before["out"]));
    cancel.store(false, Ordering::Relaxed);
    e.execute("out=interp1(x,v,q);").unwrap();
}

#[test]
fn function_and_index_precedence_and_existing_argument_effects() {
    let mut local = Engine::default();
    local
        .execute("[a,b]=interp1(7);function [a,b]=interp1(x);a=x;b=8;end")
        .unwrap();
    assert_eq!(local.variables["a"].data(), &[7.]);
    assert_eq!(local.variables["b"].data(), &[8.]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("interp1.m"),
        "function y=interp1(x)\ny=x+1;\nend\n",
    )
    .unwrap();
    let mut file = Engine::default();
    file.set_function_directory(dir.path()).unwrap();
    file.execute("a=interp1(9);").unwrap();
    assert_eq!(file.variables["a"].data(), &[10.]);
    let mut variable = Engine::default();
    variable.execute("interp1=[11 13];a=interp1(2);").unwrap();
    assert_eq!(variable.variables["a"].data(), &[13.]);
    let mut e = Engine::default();
    assert!(e.execute("[a,b]=interp1(figure(9));").is_err());
    assert!(e.figure_ids().is_empty());
    assert!(e.execute("a=interp1(figure(10));").is_err());
    assert_eq!(e.figure_ids(), vec![10]);
    assert!(matrust::session::FUNCTIONS.contains(&"interp1"));
}

#[test]
fn actual_one_eight_contexts_unsorted_boundary_and_shared_input() {
    let n = 524_289;
    let x = Matrix::from_column_vec(1, n, (0..n).map(|i| ((i * 2) % n) as f64).collect()).unwrap();
    let v = x.clone();
    let q = row(&[0., 0.5, 4096.25, 524287.5, 524288.]);
    let inputs = BTreeMap::from([
        ("x".into(), Array::Numeric(x.clone())),
        ("v".into(), Array::Numeric(v.clone())),
        ("q".into(), Array::Numeric(q.clone())),
    ]);
    for workers in [1, 8] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                assert_eq!(rayon::current_num_threads(), workers);
                let mut e = Engine::default();
                e.merge_workspace(inputs.clone()).unwrap();
                e.execute("out=interp1(x,v,q);near=interp1(x,v,q,'nearest');")
                    .unwrap();
                assert_eq!(e.variables["out"].data(), q.data());
                assert_eq!(
                    e.variables["near"].data(),
                    &[0., 1., 4096., 524288., 524288.]
                );
                for (name, value) in &inputs {
                    assert!(e.array(name).unwrap().same_snapshot(value));
                }
            });
    }
}

#[test]
fn interp1_nd_query_shape_values_nan_extrap_and_logical_mask() {
    let mut e = Engine::default();
    e.execute(
        "x = [0 1 2 3];\n\
         v = [0 2 4 6];\n\
         q = reshape([-0.5, 0, 0.5, 1, 1.5, 2, 2.5, 3, 3.5, 0.25, 1.25, 2.25], [2 3 2]);\n\
         y_lin = interp1(x, v, q);\n\
         y_ext = interp1(x, v, q, 'linear', 'extrap');\n\
         y_fill = interp1(x, v, q, 'linear', -9);\n\
         y_near = interp1(x, v, q, 'nearest');\n\
         y_spl = interp1(x, v, q, 'spline');\n\
         % k-Wave getWin 3-D rotation pattern with logical-indexed query\n\
         ll = linspace(-2, 2, 5);\n\
         win_lin = [0 0.5 1 0.5 0];\n\
         [gx, gy, gz] = ndgrid(linspace(-2, 2, 3), linspace(-2, 2, 3), linspace(-2, 2, 3));\n\
         r = sqrt(gx.^2 + gy.^2 + gz.^2);\n\
         r(r > 2) = 2;\n\
         win = interp1(ll, win_lin, r);\n\
         win(r <= 2) = interp1(ll, win_lin, r(r <= 2));\n",
    )
    .unwrap();

    for name in ["y_lin", "y_ext", "y_fill", "y_near", "y_spl"] {
        assert_eq!(e.variables[name].dims().as_ref(), &[2, 3, 2], "{name}");
    }
    let y_lin = e.variables["y_lin"].data();
    assert!(y_lin[0].is_nan());
    assert!(y_lin[8].is_nan());
    assert!((y_lin[2] - 1.0).abs() < 1e-12);
    assert!((y_lin[9] - 0.5).abs() < 1e-12);

    let y_ext = e.variables["y_ext"].data();
    assert!((y_ext[0] - (-1.0)).abs() < 1e-12);
    assert!((y_ext[8] - 7.0).abs() < 1e-12);

    let y_fill = e.variables["y_fill"].data();
    assert_eq!(y_fill[0], -9.0);
    assert_eq!(y_fill[8], -9.0);

    let y_spl = e.variables["y_spl"].data();
    assert!((y_spl[0] - (-1.0)).abs() < 1e-10);
    assert!((y_spl[8] - 7.0).abs() < 1e-10);

    assert_eq!(e.variables["win"].dims().as_ref(), &[3, 3, 3]);
    // Center point (2,2,2) has r = 0 -> win = 1.0.
    assert!((e.variables["win"].data()[13] - 1.0).abs() < 1e-12);

    // N-D v remains unsupported.
    assert!(
        e.execute("interp1([1 2], zeros(2,2,2), [1 2]);")
            .unwrap_err()
            .contains("N-D")
    );
}

#[test]
fn extreme_linear_segments_match_high_precision_binary_inputs() {
    // tool/refs/interp/linear_extremes.py evaluates the affine formula with mpmath.
    let cases = include_str!("fixtures/interp/linear_extremes.csv");
    for line in cases.lines().skip(1) {
        let [lo, hi, a, b, q, expected, nearest]: [f64; 7] = line
            .split(',')
            .map(|s| s.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let x = row(&[hi, lo]);
        let v = row(&[b, a]);
        let query = row(&[q]);
        for (method, want) in [
            (InterpolationMethod::Linear, expected),
            (InterpolationMethod::Nearest, nearest),
        ] {
            let out = matrust::array::interpolate_extrapolating_vectors(
                &x,
                &v,
                &query,
                method,
                &AtomicBool::new(false),
            )
            .unwrap();
            let actual = out.data()[0];
            let tolerance = if method == InterpolationMethod::Nearest {
                0.
            } else {
                4. * f64::EPSILON * want.abs()
            };
            assert!(
                (actual - want).abs() <= tolerance,
                "{method:?} for {line}: {actual}"
            );
        }
    }
}

#[test]
fn interp1_method_spelling_extrapolation_and_columns_agree_at_extremes() {
    let mut e = Engine::default();
    for method in ["linear", "*linear", "LINEAR", "*Linear"] {
        e.execute(&format!(
            "x=[-1 0]; y=[1e18 0]; q=[-1e-16 -1e-17 -1e-18];
             a=interp1(x,y,q,'{method}');
             b=interp1(x,y,q,'{method}','extrap');
             c=interp1(x,[y' y'],q,'{method}');
             d=interp1([1 2],[1e308 -1e308],1.5,'{method}');"
        ))
        .unwrap();
        for key in ["a", "b", "c"] {
            for (&got, want) in e.variables[key]
                .data()
                .iter()
                .zip([100., 10., 1.].into_iter().cycle())
            {
                assert!(
                    (got - want).abs() <= 4. * f64::EPSILON * want,
                    "{method}: {got}"
                );
            }
        }
        assert_eq!(e.variables["d"].data(), &[0.]);
    }
    e.execute(
        "a=interp1([-1 1],[10 20],[-1e-20 0 1e-20],'*nearest','extrap');
               b=interp1([-1 1],[10 20;20 30],[-1e-20 0 1e-20],'NEAREST');",
    )
    .unwrap();
    assert_eq!(e.variables["a"].data(), &[10., 20., 20.]);
    assert_eq!(e.variables["b"].data(), &[10., 20., 20., 20., 30., 30.]);
}

#[test]
fn exact_cubic_knots_retain_stored_values_and_v5_fill_policy() {
    let mut e = Engine::default();
    for method in ["pchip", "spline", "makima", "v5cubic"] {
        e.execute(&format!("v=interp1([0 1],[1e20 1],1,'{method}');"))
            .unwrap();
        assert_eq!(e.variables["v"].data(), &[1.], "{method}");
    }
    e.execute(
        "x=[1e16 1e16+2 1e16+8]; v=interp1(x,[0 1 2],x,'v5cubic');
        a=interp1([0 1 3],[0 1 9],[-1 4],'v5cubic','extrap');
        b=interp1([0 1 3],[0 1 9],[-1 4],'v5cubic',-9);
        c=interp1([0 1 2],[0 1e200 2e200],0.5,'makima');",
    )
    .unwrap();
    assert_eq!(e.variables["v"].data(), &[0., 1., 2.]);
    assert!(e.variables["a"].data().iter().all(|x| x.is_nan()));
    assert_eq!(e.variables["b"].data(), &[-9., -9.]);
    assert!((e.variables["c"].data()[0] / 5e199 - 1.).abs() < 1e-14);
}

#[test]
fn dense_blocks_match_individual_queries_even_at_boundaries() {
    let x = row(&[1e200, 1., 0., -1.]);
    let y = row(&[1e200, 0., 1., -2.]);
    let mut queries = (0..2081)
        .map(|i| (i * 17 % 127 + 1) as f64 / 128.)
        .collect::<Vec<_>>();
    for (i, q) in [
        (32, 0.),
        (95, -0.25),
        (104, f64::NAN),
        (191, 1.),
        (225, -2.),
        (240, 1e200),
        (1023, f64::INFINITY),
        (1024, -1.),
    ] {
        queries[i] = q;
    }
    queries[256..800].fill(1e199);
    queries[777] = 1.0000000000000002;
    let output = run(&x, &y, &row(&queries), InterpolationMethod::Linear, -0.);
    for (&q, &got) in queries.iter().zip(output.data()) {
        let single = run(&x, &y, &row(&[q]), InterpolationMethod::Linear, -0.);
        assert_eq!(got.to_bits(), single.data()[0].to_bits(), "{q}");
    }
    let x = row(&[0., 1e200]);
    let mut tiny = vec![1e150; 128];
    tiny[51] = 1e-150;
    let result = run(&x, &x, &row(&tiny), InterpolationMethod::Linear, 0.);
    assert!((result.data()[51] / 1e-150 - 1.).abs() < 1e-14);
}

#[test]
fn clustered_spline_and_large_offset_cubic_use_real_knot_spacing() {
    // Independent high-precision solve in tool/refs/interp/clustered_spline.py.
    let mut e = Engine::default();
    for grid in ["[0 1 1+1e-9 2]", "[0 .3 .1+.2 1]", "[1 .1+.2 .3 0]"] {
        e.execute(&format!("x={grid}; q=[.15 .5]; a=spline(x,x,q); b=interp1(x,x,q,'spline'); c=interpn(sort(x),sort(x),q,'spline');")).unwrap();
        for key in ["a", "b", "c"] {
            assert_eq!(e.variables[key].data(), &[0.15, 0.5], "{key} {grid}");
        }
    }
    e.execute(
        "x=[-2 0 2^-30 2]; v=x.^3-2*x+3; q=[-1.5 -.25 1.5];
               a=spline(x,v,q); b=interpn(x,v,q,'spline');
               t=[0 1 2 4 5]; x=1e9+t/32; q=1e9+1.5/32;
               c=interpn(x,t,q,'cubic');
               d=interp3(x,1:3,1:3,repmat(t,[3 1 3]),q,2,2,'cubic');
               k=interpn([0 1 2],[0 1 NaN],1,'linear');",
    )
    .unwrap();
    for key in ["a", "b"] {
        for (&got, want) in e.variables[key].data().iter().zip([2.625, 3.484375, 3.375]) {
            assert!((got - want).abs() < 1e-13, "{key}: {got}");
        }
    }
    for key in ["c", "d"] {
        assert!((e.variables[key].data()[0] - 1.5).abs() < 1e-13, "{key}");
    }
    assert_eq!(e.variables["k"].data(), &[1.]);
}

#[test]
fn cubic_and_step_queries_can_reverse_jump_and_revisit_knots() {
    let mut e = Engine::default();
    e.execute(
        "x=[0 1 3 6 8]; q=reshape([0 1.5 7 8 3 1 0.5 6],2,2,2);
               a=interp1(x,x,q,'spline'); b=interp1(x,x,q,'pchip');
               c=interp1(x,x,q,'next'); d=interp1(x,x,q,'previous');",
    )
    .unwrap();
    for key in ["a", "b", "c", "d"] {
        assert_eq!(e.variables[key].dims().as_ref(), &[2, 2, 2]);
    }
    for key in ["a", "b"] {
        assert_eq!(e.variables[key].data(), e.variables["q"].data());
    }
    assert_eq!(e.variables["c"].data(), &[0., 3., 8., 8., 3., 1., 1., 6.]);
    assert_eq!(e.variables["d"].data(), &[0., 1., 6., 8., 3., 1., 0., 6.]);
}
