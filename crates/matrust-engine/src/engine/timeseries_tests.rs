// timeseries (timeseries.rs): constructor layouts, TimeInfo, resample and
// getsampleusingtime, then the same through the interpreter. The layouts and
// the meaning of each function follow the public reference pages
// (https://www.mathworks.com/help/matlab/ref/timeseries.html, .../timeseries.resample.html,
// .../timeseries.getsampleusingtime.html); expected numbers are the
// interpolation formulas evaluated with NumPy (each test names the call).
use super::*;
use crate::Engine;

fn matrix(rows: usize, cols: usize, data: &[f64]) -> Matrix {
    Matrix::from_column_slice(rows, cols, data).unwrap()
}

fn series(data: &Matrix, time: &[f64]) -> Timeseries {
    let time = matrix(time.len(), 1, time);
    Timeseries::new(data, Some(&time), None).unwrap()
}

fn cancel() -> AtomicBool {
    AtomicBool::new(false)
}

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
    }
}

fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

fn holds(e: &mut Engine, condition: &str) {
    run(e, &format!("ok__ = double(all({condition}));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

// timeseries page, "Data": one row per sample for a scalar or a vector
// signal (the first dimension is aligned with the time).
#[test]
fn a_scalar_signal_is_a_column_and_a_vector_signal_has_one_row_per_sample() {
    // A row and a column of four samples both give 4-by-1 data.
    for (rows, cols) in [(1, 4), (4, 1)] {
        let ts = series(&matrix(rows, cols, &[5., 6., 7., 8.]), &[0., 1., 2., 3.]);
        assert_eq!(ts.len(), 4);
        assert_eq!(ts.data().dims().as_ref(), [4, 1]);
        assert_eq!(ts.data().data(), [5., 6., 7., 8.]);
        assert!(ts.is_time_first());
    }
    // Three samples of a two-element signal: 3-by-2.
    let ts = series(&matrix(3, 2, &[1., 2., 3., 10., 20., 30.]), &[0., 0.5, 1.]);
    assert_eq!((ts.len(), ts.width()), (3, 2));
    assert_eq!(ts.data().dims().as_ref(), [3, 2]);
    assert_eq!([ts.value(1, 0), ts.value(1, 1)], [2., 20.]);
    // One time value: a row is one sample of a vector signal.
    let ts = series(&matrix(1, 3, &[1., 2., 3.]), &[7.]);
    assert_eq!((ts.len(), ts.width()), (1, 3));
    // A scalar.
    let ts = Timeseries::new(&Matrix::scalar(4.), None, None).unwrap();
    assert_eq!(
        (ts.len(), ts.time(), ts.data().data()),
        (1, &[0.][..], &[4.][..])
    );
    // Without a time the samples are one second apart from 0.
    let ts = Timeseries::new(&matrix(3, 1, &[1., 2., 3.]), None, None).unwrap();
    assert_eq!(ts.time(), [0., 1., 2.]);
    assert_eq!(ts.name(), "unnamed");
    // No data: an empty series.
    let ts = Timeseries::new(&Matrix::filled(0, 0, 0.).unwrap(), None, None).unwrap();
    assert_eq!(ts.len(), 0);
}

// timeseries page, "Data": a matrix signal has its samples along the last
// dimension (rows-by-cols-by-Length), and IsTimeFirst is then false.
#[test]
fn a_matrix_signal_is_stacked_along_the_last_dimension() {
    // Two samples of a 2-by-2 signal: [1 3;2 4] at t = 0 and [5 7;6 8] at 2.
    let data = matrix(2, 4, &[1., 2., 3., 4., 5., 6., 7., 8.])
        .with_dims(&[2, 2, 2])
        .unwrap();
    let ts = series(&data, &[0., 2.]);
    assert_eq!(ts.len(), 2);
    assert_eq!(ts.data().dims().as_ref(), [2, 2, 2]);
    assert!(!ts.is_time_first());
    assert_eq!(ts.width(), 4);
    assert_eq!([ts.value(0, 2), ts.value(1, 2)], [3., 7.]);
    // One matrix with one time is one sample of a matrix signal.
    let ts = series(&matrix(2, 2, &[1., 2., 3., 4.]), &[0.]);
    assert_eq!((ts.len(), ts.width()), (1, 4));
    assert!(!ts.is_time_first());
    // The logged form keeps the sample shape for a single sample too.
    let ts = Timeseries::logged("m", &[0.], matrix(2, 2, &[1., 2., 3., 4.]), Some([2, 2])).unwrap();
    assert_eq!((ts.len(), ts.width(), ts.name()), (1, 4, "m"));
    // Mismatches are refused, as is an unsorted time.
    let e = Timeseries::new(&data, Some(&matrix(3, 1, &[0., 1., 2.])), None).unwrap_err();
    assert!(e.contains("2x2x2") && e.contains("3 values"), "{e}");
    let e = Timeseries::new(
        &matrix(2, 3, &[0.; 6]),
        Some(&matrix(3, 1, &[0., 1., 2.])),
        None,
    )
    .unwrap_err();
    assert!(e.contains("2x3"), "{e}");
    let e = Timeseries::new(
        &matrix(2, 1, &[0.; 2]),
        Some(&matrix(2, 1, &[1., 0.])),
        None,
    )
    .unwrap_err();
    assert!(e.contains("increasing order"), "{e}");
    assert!(Timeseries::logged("m", &[0., 1.], matrix(3, 1, &[0.; 3]), None).is_err());
}

// timeseries page, "TimeInfo": Start and End are the first and the last
// time; Increment is the spacing of uniformly sampled data and NaN otherwise.
#[test]
fn time_info_gives_start_end_and_the_uniform_increment() {
    let c = cancel();
    let field = |ts: &Timeseries, name: &str| -> Vec<f64> {
        let Array::Struct(info) = ts.property("TimeInfo", &c).unwrap() else {
            panic!("TimeInfo is not a struct");
        };
        let slot = info.get(info.field_index(name).unwrap(), 0).unwrap();
        match slot.as_ref() {
            Array::Numeric(m) => m.data().to_vec(),
            other => panic!("{name} is {}", other.class()),
        }
    };
    // 0.1 * (2:6): uniform to rounding.
    let times: Vec<f64> = (2..=6).map(|k| 0.1 * f64::from(k)).collect();
    let ts = series(&matrix(5, 1, &[0.; 5]), &times);
    assert_eq!(field(&ts, "Start"), [0.2]);
    assert_eq!(field(&ts, "End"), [0.6000000000000001]);
    let increment = field(&ts, "Increment")[0];
    assert!((increment - 0.1).abs() < 1e-15, "{increment}");
    // Uneven spacing.
    let ts = series(&matrix(3, 1, &[0.; 3]), &[0., 1., 3.]);
    assert_eq!(
        (field(&ts, "Start"), field(&ts, "End")),
        (vec![0.], vec![3.])
    );
    assert!(field(&ts, "Increment")[0].is_nan());
    // One sample has no spacing; no sample has no start either.
    let ts = series(&Matrix::scalar(1.), &[2.]);
    assert_eq!(field(&ts, "Start"), field(&ts, "End"));
    assert!(field(&ts, "Increment")[0].is_nan());
    let ts = Timeseries::new(&Matrix::filled(0, 0, 0.).unwrap(), None, None).unwrap();
    assert!(field(&ts, "Start").is_empty() && field(&ts, "End").is_empty());
    // Units are seconds; the data has none.
    let units = |ts: &Timeseries, property: &str| -> String {
        let Array::Struct(info) = ts.property(property, &c).unwrap() else {
            panic!("{property} is not a struct");
        };
        match info
            .get(info.field_index("Units").unwrap(), 0)
            .unwrap()
            .as_ref()
        {
            Array::Character(text) => text.to_utf8(&c).unwrap(),
            other => panic!("Units is {}", other.class()),
        }
    };
    assert_eq!(units(&ts, "TimeInfo"), "seconds");
    assert_eq!(units(&ts, "DataInfo"), "");
    assert!(ts.property("Nope", &c).unwrap_err().contains("'Nope'"));
}

// resample page: linear interpolation by default, zero-order hold with 'zoh'.
// numpy: np.interp([0, .5, 1, 2, 3], [0, 1, 3], [0, 10, 30]) -> [0 5 10 20 30],
//        np.interp(.., [1, -1, 3]) -> [1 0 -1 1 3];
// hold: np.array(a)[np.searchsorted([0, 1, 3], x, side='right') - 1] ->
//        [0 0 10 10 30] and [1 1 -1 -1 3].
#[test]
fn resample_interpolates_linearly_or_holds_the_last_sample() {
    let c = cancel();
    let ts = series(&matrix(3, 2, &[0., 10., 30., 1., -1., 3.]), &[0., 1., 3.]);
    let x = [0., 0.5, 1., 2., 3.];
    let linear = ts.resample(&x, false, &c).unwrap();
    assert_eq!(linear.time(), x);
    assert_eq!(linear.data().dims().as_ref(), [5, 2]);
    assert_eq!(
        linear.data().data(),
        [0., 5., 10., 20., 30., 1., 0., -1., 1., 3.]
    );
    let held = ts.resample(&x, true, &c).unwrap();
    assert_eq!(
        held.data().data(),
        [0., 0., 10., 10., 30., 1., 1., -1., -1., 3.]
    );
    // Outside the series there is nothing to interpolate: NaN.
    for hold in [false, true] {
        let outside = ts.resample(&[-1., 3.5], hold, &c).unwrap();
        assert!(outside.data().data().iter().all(|v| v.is_nan()));
    }
    // A matrix signal keeps its sample shape: [1 3;2 4] at 0, [5 7;6 8] at 2,
    // so [3 5;4 6] halfway.
    let data = matrix(2, 4, &[1., 2., 3., 4., 5., 6., 7., 8.])
        .with_dims(&[2, 2, 2])
        .unwrap();
    let ts = series(&data, &[0., 2.]);
    let mid = ts.resample(&[0., 1., 2.], false, &c).unwrap();
    assert_eq!(mid.data().dims().as_ref(), [2, 2, 3]);
    assert_eq!(
        mid.data().data(),
        [1., 2., 3., 4., 3., 4., 5., 6., 5., 6., 7., 8.]
    );
    assert!(ts.resample(&[1., 0.], false, &c).is_err());
    // The result keeps the name.
    assert_eq!(mid.name(), "unnamed");
}

// getsampleusingtime page: the samples from the first to the last time,
// both included.
#[test]
fn getsampleusingtime_keeps_the_samples_within_both_bounds() {
    let c = cancel();
    let ts = series(
        &matrix(5, 1, &[10., 11., 12., 13., 14.]),
        &[0., 1., 2., 3., 4.],
    );
    let part = ts.between(1., 3., &c).unwrap();
    assert_eq!(part.time(), [1., 2., 3.]);
    assert_eq!(part.data().data(), [11., 12., 13.]);
    // Bounds between samples, and beyond both ends.
    let part = ts.between(0.5, 2.5, &c).unwrap();
    assert_eq!(part.time(), [1., 2.]);
    let part = ts.between(-5., 50., &c).unwrap();
    assert_eq!(part.len(), 5);
    // One time, and an interval without samples.
    assert_eq!(ts.between(2., 2., &c).unwrap().data().data(), [12.]);
    let none = ts.between(2.25, 2.75, &c).unwrap();
    assert_eq!((none.len(), none.data().dims().as_ref()), (0, &[0, 1][..]));
    assert!(ts.between(3., 1., &c).is_err());
    assert!(ts.between(f64::NAN, 1., &c).is_err());
    // A vector signal keeps its columns.
    let ts = series(&matrix(3, 2, &[1., 2., 3., 10., 20., 30.]), &[0., 1., 2.]);
    let part = ts.between(1., 2., &c).unwrap();
    assert_eq!(part.data().dims().as_ref(), [2, 2]);
    assert_eq!(part.data().data(), [2., 3., 20., 30.]);
}

// The class through the interpreter: constructor forms, property reads,
// get, length, isempty, class and value semantics of ts.Name = ...
#[test]
fn the_interpreter_builds_reads_and_copies_a_timeseries() {
    let mut e = Engine::default();
    run(
        &mut e,
        "ts = timeseries([1 2 4], [0 0.5 1], 'Name', 'speed');",
    );
    holds(&mut e, "isequal(class(ts), 'timeseries')");
    holds(
        &mut e,
        "isequal(ts.Data, [1;2;4]) && isequal(ts.Time, [0;0.5;1])",
    );
    holds(
        &mut e,
        "isequal(ts.Name, 'speed') && ts.Length == 3 && ts.IsTimeFirst",
    );
    holds(
        &mut e,
        "ts.TimeInfo.Start == 0 && ts.TimeInfo.End == 1 && ts.TimeInfo.Increment == 0.5",
    );
    holds(
        &mut e,
        "isequal(ts.TimeInfo.Units, 'seconds') && isempty(ts.DataInfo.Units)",
    );
    holds(
        &mut e,
        "isequal(get(ts, 'Name'), 'speed') && isequal(get(ts, 'data'), [1;2;4])",
    );
    holds(
        &mut e,
        "length(ts) == 3 && ~isempty(ts) && isa(ts, 'timeseries') && ~isa(ts, 'handle')",
    );
    holds(
        &mut e,
        "isempty(timeseries()) && length(timeseries([])) == 0",
    );
    holds(
        &mut e,
        "isequal(properties(ts), {'Name';'Time';'TimeInfo';'Data';'DataInfo';'Length';'IsTimeFirst'})",
    );
    // Without a time: 0, 1, 2, ...; a name alone after the data.
    run(&mut e, "d = timeseries([3;4;5], 'Name', 'd');");
    holds(&mut e, "isequal(d.Time, [0;1;2]) && isequal(d.Name, 'd')");
    run(&mut e, "u = timeseries(7);");
    holds(
        &mut e,
        "isequal(u.Name, 'unnamed') && u.Length == 1 && u.Time == 0",
    );
    // A matrix signal: 2-by-2-by-3.
    run(&mut e, "m = timeseries(reshape(1:12, 2, 2, 3), [0 1 2]);");
    holds(
        &mut e,
        "isequal(size(m.Data), [2 2 3]) && m.Length == 3 && ~m.IsTimeFirst",
    );
    // Value semantics: the copy keeps its name.
    run(&mut e, "copy = ts; ts.Name = 'x';");
    holds(
        &mut e,
        "isequal(ts.Name, 'x') && isequal(copy.Name, 'speed')",
    );
    holds(&mut e, "isequal(ts.Data, copy.Data) && ~isequal(ts, copy)");
    run(
        &mut e,
        "same = timeseries([1 2 4], [0 0.5 1], 'Name', 'speed');",
    );
    holds(&mut e, "isequal(same, copy)");
    // The object inside a structure changes there only.
    run(&mut e, "s.a = copy; s.a.Name = 'inner';");
    holds(
        &mut e,
        "isequal(s.a.Name, 'inner') && isequal(copy.Name, 'speed')",
    );
    // resample and getsampleusingtime return new objects.
    run(
        &mut e,
        "r = resample(ts, [0 0.25 1]); z = ts.resample([0.25 0.75], 'zoh');",
    );
    holds(
        &mut e,
        "isequal(r.Data, [1;1.5;4]) && isequal(z.Data, [1;2]) && isequal(r.Name, 'x')",
    );
    run(&mut e, "g = getsampleusingtime(ts, 0.5, 1);");
    holds(&mut e, "isequal(g.Time, [0.5;1]) && isequal(g.Data, [2;4])");
    // The display names the class and the sizes.
    let shown = e.execute("disp(ts)").unwrap().output.join("\n");
    assert!(shown.contains("  timeseries"), "{shown}");
    assert!(shown.contains("            Name: 'x'"), "{shown}");
    assert!(shown.contains("            Data: [3x1 double]"), "{shown}");
    let shown = e.execute("ts").unwrap().output.join("\n");
    assert!(
        shown.contains("ts =") && shown.contains("Common Properties:"),
        "{shown}"
    );
    // What is left out says so.
    let err = error(&mut e, "ts.Data = [1;2;3];");
    assert!(err.contains("'Data' cannot be set yet"), "{err}");
    let err = error(&mut e, "timeseries([1 2 3], [0 1])");
    assert!(err.contains("1x3") && err.contains("2 values"), "{err}");
    let err = error(&mut e, "timeseries(1, 0, 'Units', 'x')");
    assert!(err.contains("'Units' is not supported yet"), "{err}");
    let err = error(&mut e, "resample(ts, [0 1], 'cubic')");
    assert!(err.contains("'linear' or 'zoh'"), "{err}");
    let err = error(&mut e, "ts.Nope");
    assert!(err.contains("'Nope'"), "{err}");
    let err = error(&mut e, "set(ts, 'Name', 'y')");
    assert!(err.contains("value object"), "{err}");
}
