//! The `timeseries` value class: the samples of one signal over a time
//! vector. A scalar or vector signal is stored with one row per sample
//! (Length-by-n, time first); a matrix signal with its samples along the last
//! dimension (rows-by-cols-by-Length). Objects live in the bounded builtin
//! object registry (objects.rs) and have value semantics: `ts.Name = 'x'`
//! changes the variable it is written to and no other copy.
use super::{Engine, Execution, Value};
use crate::syntax::PathStep;
use crate::{Array, CellArray, CharacterRow, LogicalMatrix, Matrix, Result, StructArray};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub const CLASS: &str = "timeseries";
/// Name of a timeseries built without one.
const UNNAMED: &str = "unnamed";
/// The properties, in the order `properties(ts)` lists them.
const PROPERTIES: [&str; 7] = [
    "Name",
    "Time",
    "TimeInfo",
    "Data",
    "DataInfo",
    "Length",
    "IsTimeFirst",
];
/// Methods callable as `ts.name(...)`.
pub(super) const METHODS: [&str; 11] = [
    "get",
    "plot",
    "resample",
    "getsampleusingtime",
    "length",
    "isempty",
    "disp",
    "display",
    "properties",
    "fieldnames",
    "isa",
];

#[derive(Clone, Debug)]
pub struct Timeseries {
    name: String,
    /// Length-by-1.
    time: Matrix,
    /// Length-by-n when `sample` is None; else the sample dimensions followed
    /// by Length.
    data: Matrix,
    /// The dimensions of one sample of a matrix signal, whose samples are
    /// stacked along the last dimension. None: one row per sample.
    sample: Option<Vec<usize>>,
}

/// Finite and never decreasing.
fn check_time(t: &[f64]) -> Result<()> {
    if t.iter().any(|x| !x.is_finite()) || t.windows(2).any(|w| w[1] < w[0]) {
        return Err(
            "timeseries: the time values must be finite and in increasing order (sorting is not supported yet)."
                .into(),
        );
    }
    Ok(())
}

fn size_text(dims: &[usize]) -> String {
    dims.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join("x")
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Calculation cancelled".into())
    } else {
        Ok(())
    }
}

impl Timeseries {
    /// `timeseries(data)` and `timeseries(data, time)`. The first dimension
    /// of 2-D data runs along the time (a row vector is a row of samples,
    /// unless the time has one value); N-D data has its samples along the
    /// last dimension, and so has one matrix with one time. Without `time`
    /// the samples are at 0, 1, 2, ... seconds.
    pub(crate) fn new(data: &Matrix, time: Option<&Matrix>, name: Option<&str>) -> Result<Self> {
        let given = match time {
            Some(t) => {
                if t.is_nd() || (t.rows() != 1 && t.cols() != 1 && !t.is_empty()) {
                    return Err("timeseries: the time must be a vector.".into());
                }
                check_time(t.data())?;
                Some(t.data().to_vec())
            }
            None => None,
        };
        let n = given.as_ref().map(Vec::len);
        let dims = data.dims().to_vec();
        let mismatch = |n: usize| {
            format!(
                "timeseries: the data is {} and the time has {n} value{}; the first dimension of the data (the last one of an N-D array) must have one entry per time value.",
                size_text(&dims),
                if n == 1 { "" } else { "s" }
            )
        };
        let column = |len: usize| Matrix::from_column_slice(len, 1, data.data());
        let (rows, cols) = (data.rows(), data.cols());
        let (length, sample, data) = if data.is_nd() {
            let last = dims[dims.len() - 1];
            if let Some(n) = n
                && n != last
            {
                return Err(mismatch(n));
            }
            (last, Some(dims[..dims.len() - 1].to_vec()), data.clone())
        } else {
            match n {
                Some(n) if rows == n => (n, None, data.clone()),
                Some(n) if rows == 1 && cols == n => (n, None, column(n)?),
                Some(1) => (1, Some(vec![rows, cols]), data.clone()),
                Some(n) => return Err(mismatch(n)),
                None if rows == 1 => (cols, None, column(cols)?),
                None => (rows, None, data.clone()),
            }
        };
        let time = given.unwrap_or_else(|| (0..length).map(|k| k as f64).collect());
        Ok(Self {
            name: name.unwrap_or(UNNAMED).to_string(),
            time: Matrix::from_column_vec(length, 1, time)?,
            data,
            sample,
        })
    }

    /// The samples of a logged signal: `data` is Length-by-n, or with
    /// `sample` = [rows, cols] rows-by-cols-by-Length.
    pub fn logged(
        name: &str,
        time: &[f64],
        data: Matrix,
        sample: Option<[usize; 2]>,
    ) -> Result<Self> {
        let n = time.len();
        let fits = match sample {
            Some([r, c]) => r.checked_mul(c).and_then(|w| w.checked_mul(n)) == Some(data.len()),
            None => !data.is_nd() && data.rows() == n,
        };
        if !fits {
            return Err("timeseries: the logged data does not match its time vector.".into());
        }
        Ok(Self {
            name: name.to_string(),
            time: Matrix::from_column_slice(n, 1, time)?,
            data,
            sample: sample.map(|s| s.to_vec()),
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn name(&self) -> &str {
        &self.name
    }
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.time.len()
    }
    pub fn time(&self) -> &[f64] {
        self.time.data()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn data(&self) -> &Matrix {
        &self.data
    }
    pub fn is_time_first(&self) -> bool {
        self.sample.is_none()
    }
    /// Values per sample.
    fn width(&self) -> usize {
        match &self.sample {
            Some(dims) => dims.iter().product(),
            None => self.data.cols(),
        }
    }
    /// Value `j` (column-major within the sample) of sample `k`.
    fn value(&self, k: usize, j: usize) -> f64 {
        let d = self.data.data();
        match &self.sample {
            Some(_) => d[k * self.width() + j],
            None => d[j * self.len() + k],
        }
    }
    pub(crate) fn bytes(&self) -> usize {
        64 + self.name.len() + 8 * (self.time.len() + self.data.len())
    }
    /// Equal names, times and data (NaN differs from NaN, as in isequal).
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.name == other.name
            && self.sample == other.sample
            && self.time.data() == other.time.data()
            && self.data.dims() == other.data.dims()
            && self.data.data() == other.data.data()
    }

    fn with_name(&self, name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..self.clone()
        }
    }

    /// A series of the same sample shape at `time`, whose value `j` of
    /// sample `k` is `f(k, j)`.
    fn rebuilt(
        &self,
        time: Vec<f64>,
        cancel: &AtomicBool,
        f: impl Fn(usize, usize) -> f64,
    ) -> Result<Self> {
        let (n, w) = (time.len(), self.width());
        Matrix::checked_len(n, w)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(n * w)
            .map_err(|_| "timeseries: cannot allocate the samples")?;
        let data = match &self.sample {
            Some(dims) => {
                for k in 0..n {
                    if k.is_multiple_of(4096) {
                        check_cancel(cancel)?;
                    }
                    values.extend((0..w).map(|j| f(k, j)));
                }
                let rows = dims.first().copied().unwrap_or(1);
                let cols = dims.iter().skip(1).product::<usize>() * n;
                let mut full = dims.clone();
                full.push(n);
                Matrix::from_column_vec(rows, cols, values)?.with_dims(&full)?
            }
            None => {
                for j in 0..w {
                    check_cancel(cancel)?;
                    values.extend((0..n).map(|k| f(k, j)));
                }
                Matrix::from_column_vec(n, w, values)?
            }
        };
        Ok(Self {
            name: self.name.clone(),
            time: Matrix::from_column_vec(n, 1, time)?,
            data,
            sample: self.sample.clone(),
        })
    }

    /// The values at `new_time`: linear interpolation between the two
    /// samples around each time, or with `hold` the sample at or before it
    /// (zero-order hold). A time outside the series gives NaN.
    pub(crate) fn resample(
        &self,
        new_time: &[f64],
        hold: bool,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        check_time(new_time)?;
        let t = self.time();
        let n = t.len();
        // (sample at or before the time, weight of the next sample); None
        // outside the series.
        let places: Vec<Option<(usize, f64)>> = new_time
            .iter()
            .map(|&x| {
                let after = t.partition_point(|s| *s <= x);
                if after == 0 || x > t[n - 1] {
                    return None;
                }
                let lo = after - 1;
                if hold || lo + 1 == n || t[lo] == x {
                    Some((lo, 0.))
                } else {
                    Some((lo, (x - t[lo]) / (t[lo + 1] - t[lo])))
                }
            })
            .collect();
        self.rebuilt(new_time.to_vec(), cancel, |k, j| match places[k] {
            None => f64::NAN,
            Some((lo, 0.)) => self.value(lo, j),
            Some((lo, w)) => {
                let (a, b) = (self.value(lo, j), self.value(lo + 1, j));
                a + (b - a) * w
            }
        })
    }

    /// The samples with `t1 <= time <= t2`.
    pub(crate) fn between(&self, t1: f64, t2: f64, cancel: &AtomicBool) -> Result<Self> {
        if t1.is_nan() || t2.is_nan() || t2 < t1 {
            return Err(
                "getsampleusingtime: the times must be numbers with the first one not after the second."
                    .into(),
            );
        }
        let t = self.time();
        let lo = t.partition_point(|s| *s < t1);
        let hi = t.partition_point(|s| *s <= t2).max(lo);
        self.rebuilt(t[lo..hi].to_vec(), cancel, |k, j| self.value(lo + k, j))
    }

    /// The spacing of a uniformly sampled series; NaN when the spacing
    /// varies or there are fewer than two samples.
    pub(crate) fn increment(&self) -> f64 {
        let t = self.time();
        let n = t.len();
        if n < 2 {
            return f64::NAN;
        }
        let d = (t[n - 1] - t[0]) / (n - 1) as f64;
        let uniform = t.windows(2).all(|w| {
            ((w[1] - w[0]) - d).abs() <= 4. * f64::EPSILON * w[0].abs().max(w[1].abs()).max(d)
        });
        if uniform { d } else { f64::NAN }
    }

    /// The samples as columns: Length-by-n (a matrix signal has one column
    /// per element).
    fn columns(&self, cancel: &AtomicBool) -> Result<Matrix> {
        if self.sample.is_none() {
            return Ok(self.data.clone());
        }
        let (n, w) = (self.len(), self.width());
        let mut values = Vec::with_capacity(n * w);
        for j in 0..w {
            check_cancel(cancel)?;
            values.extend((0..n).map(|k| self.value(k, j)));
        }
        Matrix::from_column_vec(n, w, values)
    }

    pub fn property(&self, name: &str, cancel: &AtomicBool) -> Result<Array> {
        let chars = |s: &str| -> Result<Array> {
            Ok(Array::Character(CharacterRow::from_text(s, cancel)?))
        };
        let scalar = |x: f64| Array::Numeric(Matrix::scalar(x));
        let structure = |fields: Vec<(&str, Array)>| -> Result<Array> {
            let (names, slots): (Vec<String>, Vec<Arc<Array>>) = fields
                .into_iter()
                .map(|(n, v)| (n.to_string(), Arc::new(v)))
                .unzip();
            Ok(Array::Struct(StructArray::from_slots(
                1, 1, names, slots, cancel,
            )?))
        };
        // An empty series has no start and no end.
        let edge = |x: Option<&f64>| match x {
            Some(x) => Ok(scalar(*x)),
            None => Matrix::filled(0, 0, 0.).map(Array::Numeric),
        };
        match name {
            "Name" => chars(&self.name),
            "Time" => Ok(Array::Numeric(self.time.clone())),
            "Data" => Ok(Array::Numeric(self.data.clone())),
            "Length" => Ok(scalar(self.len() as f64)),
            "IsTimeFirst" => Ok(Array::Logical(LogicalMatrix::scalar(self.is_time_first()))),
            "TimeInfo" => structure(vec![
                ("Units", chars("seconds")?),
                ("Start", edge(self.time().first())?),
                ("End", edge(self.time().last())?),
                ("Increment", scalar(self.increment())),
            ]),
            "DataInfo" => structure(vec![("Units", chars("")?)]),
            _ => Err(format!(
                "Unrecognized method, property, or field '{name}' for class '{CLASS}'. Its properties are: {}.",
                PROPERTIES.join(", ")
            )),
        }
    }

    /// The display text.
    pub(crate) fn body(&self) -> String {
        let size = |m: &Matrix| format!("[{} double]", size_text(&m.dims()));
        let mut text = format!("  {CLASS}\n\n  Common Properties:\n");
        for (name, value) in [
            ("Name", format!("'{}'", self.name)),
            ("Time", size(&self.time)),
            ("TimeInfo", "[1x1 struct]".into()),
            ("Data", size(&self.data)),
            ("DataInfo", "[1x1 struct]".into()),
        ] {
            text.push_str(&format!("{name:>16}: {value}\n"));
        }
        text
    }
}

// ------------------------------------------------------------ interpreter

fn text(e: &Engine, v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(Array::Character(c)) if c.rows() <= 1 => c.to_utf8(&e.cancel).ok(),
        Value::Container(Array::Str(s)) if s.len() == 1 => {
            s.data()[0].as_deref().map(str::to_string)
        }
        _ => None,
    }
}

/// A real double array from a double or logical value.
fn numbers(e: &Engine, who: &str, what: &str, v: &Value) -> Result<Matrix> {
    match v {
        Value::Matrix(m) => Ok(m.clone()),
        Value::Logical(l) => l.to_numeric(&e.cancel),
        _ => Err(format!(
            "{who}: {what} must be a real double or logical array (other data types are not supported yet)."
        )),
    }
}

fn number(e: &Engine, who: &str, what: &str, v: &Value) -> Result<f64> {
    match numbers(e, who, what, v)?.data() {
        [x] => Ok(*x),
        _ => Err(format!("{who}: {what} must be a scalar.")),
    }
}

/// `timeseries(data)`, `timeseries(data, time)` and either with
/// `'Name', name` after it.
fn construct(e: &mut Engine, args: &[Value]) -> Result<Value> {
    const USAGE: &str = "timeseries: use timeseries(data), timeseries(data, time) or timeseries(data, time, 'Name', name).";
    let positional = args
        .iter()
        .position(|v| text(e, v).is_some())
        .unwrap_or(args.len());
    if positional > 2 || !(args.len() - positional).is_multiple_of(2) {
        return Err(USAGE.into());
    }
    let mut name = None;
    for pair in args[positional..].chunks(2) {
        let key = text(e, &pair[0]).unwrap_or_default();
        if !key.eq_ignore_ascii_case("Name") {
            return Err(format!(
                "timeseries: the parameter '{key}' is not supported yet; only 'Name' is."
            ));
        }
        name = Some(
            text(e, &pair[1])
                .ok_or("timeseries: the name must be a character vector or a string scalar.")?,
        );
    }
    let data = match args.first().filter(|_| positional > 0) {
        Some(v) => numbers(e, CLASS, "the data", v)?,
        None => Matrix::filled(0, 0, 0.)?,
    };
    let time = match args.get(1).filter(|_| positional > 1) {
        Some(v) => Some(numbers(e, CLASS, "the time", v)?),
        None => None,
    };
    let ts = Timeseries::new(&data, time.as_ref(), name.as_deref())?;
    super::objects::timeseries_new(e, ts)
}

/// The constructor, and every call whose first argument is a timeseries or
/// a Simulink.SimulationData object (their methods come before the
/// graphics, signal and array builtins named get, plot, resample, find and
/// length). None leaves the call to the other builtins.
pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if name == CLASS {
        return construct(e, args).map(Some);
    }
    match args.first() {
        Some(first) if super::objects::is_logged_data(e, first) => e.obj_call(name, args, out),
        _ => Ok(None),
    }
}

fn names_column(e: &Engine, names: &[&str]) -> Result<Value> {
    let items = names
        .iter()
        .map(|n| CharacterRow::from_text(n, &e.cancel).map(|c| Arc::new(Array::Character(c))))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        items.len(),
        1,
        items,
        &e.cancel,
    )?)))
}

/// `name(ts, rest...)` and `ts.name(rest...)`; None for the queries every
/// object answers (class, disp, isobject, ...).
pub(super) fn method(
    e: &mut Engine,
    ts: &Arc<Timeseries>,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let no_more = |usage: &str| -> Result<()> {
        if rest.is_empty() {
            Ok(())
        } else {
            Err(format!("{name}: use {usage} for a timeseries."))
        }
    };
    Ok(Some(match name {
        "get" => {
            let asked = match rest {
                [v] => text(e, v),
                _ => None,
            }
            .ok_or("get: use get(ts, name) with one property name of a timeseries.")?;
            let property = PROPERTIES
                .iter()
                .find(|p| p.eq_ignore_ascii_case(&asked))
                .copied()
                .unwrap_or(asked.as_str());
            ts.property(property, &e.cancel)?.into()
        }
        "set" => {
            return Err(
                "set: a timeseries is a value object; assign the property instead (ts.Name = 'x')."
                    .into(),
            );
        }
        "delete" | "isvalid" => {
            return Err(format!("{name}: a timeseries is a value object."));
        }
        "length" => {
            no_more("length(ts)")?;
            Value::Matrix(Matrix::scalar(ts.len() as f64))
        }
        "isempty" => {
            no_more("isempty(ts)")?;
            Value::Logical(LogicalMatrix::scalar(ts.len() == 0))
        }
        "properties" | "fieldnames" => {
            no_more(&format!("{name}(ts)"))?;
            names_column(e, &PROPERTIES)?
        }
        "isa" => {
            let kind = match rest {
                [v] => text(e, v),
                _ => None,
            }
            .ok_or("isa: use isa(ts, classname).")?;
            Value::Logical(LogicalMatrix::scalar(kind == CLASS))
        }
        "resample" => {
            let (times, hold) = match rest {
                [t] => (t, false),
                [t, how] => {
                    let how = text(e, how).unwrap_or_default();
                    if how.eq_ignore_ascii_case("zoh") {
                        (t, true)
                    } else if how.eq_ignore_ascii_case("linear") {
                        (t, false)
                    } else {
                        return Err(format!(
                            "resample: the interpolation method of a timeseries must be 'linear' or 'zoh', not '{how}'."
                        ));
                    }
                }
                _ => {
                    return Err(
                        "resample: use resample(ts, time) or resample(ts, time, 'zoh') for a timeseries."
                            .into(),
                    );
                }
            };
            let times = numbers(e, name, "the new time vector", times)?;
            if times.is_nd() || (times.rows() != 1 && times.cols() != 1 && !times.is_empty()) {
                return Err("resample: the new time must be a vector.".into());
            }
            let changed = ts.resample(times.data(), hold, &e.cancel)?;
            super::objects::timeseries_new(e, changed)?
        }
        "getsampleusingtime" => {
            let [t1, t2] = rest else {
                return Err(
                    "getsampleusingtime: use getsampleusingtime(ts, t1, t2) with the first and the last time."
                        .into(),
                );
            };
            let t1 = number(e, name, "the first time", t1)?;
            let t2 = number(e, name, "the last time", t2)?;
            let part = ts.between(t1, t2, &e.cancel)?;
            super::objects::timeseries_new(e, part)?
        }
        "plot" => plot(e, ts, rest, out)?,
        _ => return Ok(None),
    }))
}

/// `plot(ts, ...)`: the data against the time, with the time axis and the
/// title labelled. More arguments go to plot (a line specification).
fn plot(e: &mut Engine, ts: &Timeseries, rest: &[Value], out: &mut Execution) -> Result<Value> {
    let mut args = vec![
        Value::Matrix(ts.time.clone()),
        Value::Matrix(ts.columns(&e.cancel)?),
    ];
    args.extend_from_slice(rest);
    let lines = e.call("plot", args, out)?;
    e.call("xlabel", vec![Value::Text("Time (seconds)".into())], out)?;
    let title = format!("Time Series Plot:{}", ts.name);
    e.call("title", vec![Value::Text(title)], out)?;
    Ok(lines)
}

/// `ts.Name = value`: the changed copy.
pub(super) fn assign(
    e: &mut Engine,
    ts: &Timeseries,
    steps: &[PathStep],
    value: &Array,
    out: &mut Execution,
) -> Result<Timeseries> {
    let property = match steps {
        [PathStep::Field(name)] => name.clone(),
        [PathStep::Dynamic(key)] => e.dynamic_field_name(key, out)?,
        _ => {
            return Err("timeseries: assign the complete property value (ts.Name = 'x').".into());
        }
    };
    match property.as_str() {
        "Name" => {
            let name = text(e, &Value::Container(value.clone()))
                .ok_or("timeseries: the name must be a character vector or a string scalar.")?;
            Ok(ts.with_name(&name))
        }
        p if PROPERTIES.contains(&p) => Err(format!(
            "timeseries: the property '{p}' cannot be set yet (only Name can); build a new timeseries with timeseries(data, time)."
        )),
        _ => Err(format!(
            "Unrecognized property '{property}' for class '{CLASS}'."
        )),
    }
}

#[cfg(test)]
#[path = "timeseries_tests.rs"]
mod timeseries_tests;
