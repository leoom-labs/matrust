//! Histogram binning rules shared by `histcounts` (poly_interp) and the
//! `histogram` chart (plots_2d_more): bin edges, counts, normalization and the
//! NumBins/BinEdges/BinWidth/BinLimits/BinMethod/Normalization options.
use super::{auto_edges, bin_picker, real_matrix};
use crate::engine::{Engine, Value};
use crate::{Array, Matrix, Result};

/// Most bins one histogram or histcounts call may produce (MATLAB documents
/// the same 65536 ceiling for automatic binning).
pub(crate) const P2_MAX_BINS: usize = 65_536;

// ---------------------------------------------------------------- binning

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum P2Norm {
    Count,
    Probability,
    Pdf,
    Cdf,
    CountDensity,
    CumCount,
}
impl P2Norm {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        Ok(match text.to_ascii_lowercase().as_str() {
            "count" => Self::Count,
            "probability" => Self::Probability,
            "pdf" => Self::Pdf,
            "cdf" => Self::Cdf,
            "countdensity" => Self::CountDensity,
            "cumcount" => Self::CumCount,
            _ => {
                return Err(
                    "Normalization must be count, probability, pdf, cdf, countdensity or cumcount"
                        .into(),
                );
            }
        })
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Probability => "probability",
            Self::Pdf => "pdf",
            Self::Cdf => "cdf",
            Self::CountDensity => "countdensity",
            Self::CumCount => "cumcount",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum P2Method {
    Auto,
    Scott,
    Fd,
    Integers,
    Sturges,
    Sqrt,
}
impl P2Method {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        Ok(match text.to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "scott" => Self::Scott,
            "fd" => Self::Fd,
            "integers" => Self::Integers,
            "sturges" => Self::Sturges,
            "sqrt" => Self::Sqrt,
            _ => {
                return Err("BinMethod must be auto, scott, fd, integers, sturges or sqrt".into());
            }
        })
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Scott => "scott",
            Self::Fd => "fd",
            Self::Integers => "integers",
            Self::Sturges => "sturges",
            Self::Sqrt => "sqrt",
        }
    }
}

/// Binning request. At most one of `nbins`, `edges` and `width` is set.
#[derive(Clone, Debug)]
pub(crate) struct P2Bins {
    pub nbins: Option<usize>,
    pub edges: Option<Vec<f64>>,
    pub width: Option<f64>,
    pub limits: Option<[f64; 2]>,
    pub method: P2Method,
    pub norm: P2Norm,
}
impl Default for P2Bins {
    fn default() -> Self {
        Self {
            nbins: None,
            edges: None,
            width: None,
            limits: None,
            method: P2Method::Auto,
            norm: P2Norm::Count,
        }
    }
}

/// The "nice edge" placement shared with histcounts (see poly_interp).
pub(crate) struct P2Rules {
    pub auto: fn(&[f64]) -> Vec<f64>,
    pub picker: fn(f64, f64, Option<usize>, f64) -> Vec<f64>,
}

pub(crate) fn p2_min_max(x: &[f64]) -> Option<(f64, f64)> {
    let first = *x.first()?;
    Some(
        x.iter()
            .fold((first, first), |(l, h), &v| (l.min(v), h.max(v))),
    )
}

pub(crate) fn p2_linspace(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    (0..=n)
        .map(|i| {
            if i == n {
                hi
            } else {
                lo + (hi - lo) * i as f64 / n as f64
            }
        })
        .collect()
}

/// Linear-interpolation quantile on sorted data at position (n-1)p.
fn p2_quantile(sorted: &[f64], p: f64) -> f64 {
    let h = (sorted.len() - 1) as f64 * p;
    let i = h.floor() as usize;
    let j = (i + 1).min(sorted.len() - 1);
    sorted[i] + (h - i as f64) * (sorted[j] - sorted[i])
}

fn p2_check_bins(n: usize) -> Result<()> {
    if n > P2_MAX_BINS {
        return Err(format!("Binning exceeds {P2_MAX_BINS} bins"));
    }
    Ok(())
}

/// Number of bins (or full edges) a bin method chooses for finite data.
fn p2_method_edges(finite: &[f64], method: P2Method, rules: &P2Rules) -> Result<Vec<f64>> {
    let Some((lo, hi)) = p2_min_max(finite) else {
        return Ok(vec![0., 1.]);
    };
    let n = finite.len() as f64;
    let edges = match method {
        P2Method::Auto => (rules.auto)(finite),
        P2Method::Scott => {
            let mean = finite.iter().sum::<f64>() / n;
            let var = if finite.len() > 1 {
                finite.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (n - 1.)
            } else {
                0.
            };
            (rules.picker)(lo, hi, None, 3.5 * var.sqrt() / n.cbrt())
        }
        P2Method::Fd => {
            let mut sorted = finite.to_vec();
            sorted.sort_by(f64::total_cmp);
            let iqr = p2_quantile(&sorted, 0.75) - p2_quantile(&sorted, 0.25);
            let width = if iqr > 0. {
                2. * iqr / n.cbrt()
            } else {
                (hi - lo) / 10.
            };
            (rules.picker)(lo, hi, None, width)
        }
        P2Method::Integers => {
            let left = lo.round() - 0.5;
            let count = ((hi.round() + 0.5 - left).round() as usize).max(1);
            p2_check_bins(count)?;
            (0..=count).map(|i| left + i as f64).collect()
        }
        P2Method::Sturges => {
            let bins = (n.log2() + 1.).ceil().max(1.);
            (rules.picker)(lo, hi, None, (hi - lo) / bins)
        }
        P2Method::Sqrt => {
            let bins = n.sqrt().ceil().max(1.);
            (rules.picker)(lo, hi, None, (hi - lo) / bins)
        }
    };
    p2_check_bins(edges.len().saturating_sub(1))?;
    Ok(edges)
}

/// Bin edges. Rules, in order:
/// - explicit edges are used as given (nondecreasing, at least two);
/// - BinLimits [lo,hi] with NumBins n: n equal bins over the limits
///   (identical to numpy.histogram_bin_edges(x, n, range=(lo,hi)));
/// - BinLimits with BinWidth w: edges lo, lo+w, ..., the last edge is hi;
/// - BinLimits alone: the bin method's bin count on the data inside the limits,
///   spread evenly over the limits;
/// - BinWidth w alone: edges at multiples of w from w*floor(min/w) to the
///   first multiple at or above max;
/// - NumBins alone: the histcounts "nice" edges for that count;
/// - otherwise the bin method (auto: integer bins for integer data spanning at
///   most 50, else Scott's rule with nice edges).
pub(crate) fn p2_edges(data: &[f64], bins: &P2Bins, rules: &P2Rules) -> Result<Vec<f64>> {
    if let Some(edges) = &bins.edges {
        if edges.len() < 2
            || edges.iter().any(|v| v.is_nan())
            || edges.windows(2).any(|w| w[1] < w[0])
        {
            return Err("Bin edges must be a nondecreasing vector of at least two values".into());
        }
        p2_check_bins(edges.len() - 1)?;
        return Ok(edges.clone());
    }
    let finite: Vec<f64> = data.iter().copied().filter(|v| v.is_finite()).collect();
    if let Some([lo, hi]) = bins.limits {
        if !(lo.is_finite() && hi.is_finite() && lo <= hi) {
            return Err("BinLimits must be a finite increasing two-element vector".into());
        }
        if let Some(n) = bins.nbins {
            p2_check_bins(n)?;
            return Ok(p2_linspace(lo, hi, n));
        }
        if let Some(w) = bins.width {
            let count = (((hi - lo) / w) * (1. - 1e-12)).ceil().max(1.);
            if count > P2_MAX_BINS as f64 {
                return Err(format!("Binning exceeds {P2_MAX_BINS} bins"));
            }
            let count = count as usize;
            let mut edges: Vec<f64> = (0..count).map(|i| lo + i as f64 * w).collect();
            edges.push(hi);
            return Ok(edges);
        }
        let inside: Vec<f64> = finite
            .iter()
            .copied()
            .filter(|v| (lo..=hi).contains(v))
            .collect();
        let n = p2_method_edges(&inside, bins.method, rules)?.len() - 1;
        return Ok(p2_linspace(lo, hi, n.max(1)));
    }
    let Some((lo, hi)) = p2_min_max(&finite) else {
        return Ok(match bins.nbins {
            Some(n) => {
                p2_check_bins(n)?;
                (0..=n).map(|i| i as f64).collect()
            }
            None => vec![0., 1.],
        });
    };
    if let Some(w) = bins.width {
        let left = w * (lo / w).floor();
        let count = ((hi - left) / w).ceil().max(1.);
        if count > P2_MAX_BINS as f64 {
            return Err(format!("Binning exceeds {P2_MAX_BINS} bins"));
        }
        let count = count as usize;
        let mut edges: Vec<f64> = (0..=count).map(|i| left + i as f64 * w).collect();
        // Rounding may leave the maximum just past the last multiple.
        if *edges.last().unwrap() < hi {
            edges.push(left + (count + 1) as f64 * w);
        }
        return Ok(edges);
    }
    if let Some(n) = bins.nbins {
        p2_check_bins(n)?;
        return Ok((rules.picker)(lo, hi, Some(n), (hi - lo) / n as f64));
    }
    p2_method_edges(&finite, bins.method, rules)
}

/// Counts with half-open bins [e_k, e_k+1) and a closed last bin.
pub(crate) fn p2_counts(data: &[f64], edges: &[f64]) -> Vec<f64> {
    let nb = edges.len() - 1;
    let mut counts = vec![0.; nb];
    let (first, last) = (edges[0], edges[nb]);
    for &x in data {
        if x.is_nan() || x < first || x > last {
            continue;
        }
        let j = edges.partition_point(|&e| e <= x);
        counts[(j.max(1) - 1).min(nb - 1)] += 1.;
    }
    counts
}

/// Normalized values. `total` is the number of elements of the input data.
pub(crate) fn p2_normalize(counts: &[f64], edges: &[f64], total: usize, norm: P2Norm) -> Vec<f64> {
    let n = total.max(1) as f64;
    let width = |i: usize| edges[i + 1] - edges[i];
    let mut running = 0.;
    counts
        .iter()
        .enumerate()
        .map(|(i, &c)| match norm {
            P2Norm::Count => c,
            P2Norm::Probability => c / n,
            P2Norm::Pdf => c / (n * width(i)),
            P2Norm::CountDensity => c / width(i),
            P2Norm::Cdf => {
                running += c;
                running / n
            }
            P2Norm::CumCount => {
                running += c;
                running
            }
        })
        .collect()
}

pub(in crate::engine) fn p2_text(e: &Engine, value: &Value) -> Option<String> {
    match value {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(Array::Character(c)) => c.to_utf8(&e.cancel).ok(),
        Value::Container(Array::Str(s)) if s.len() == 1 => s.data()[0].as_deref().map(Into::into),
        _ => None,
    }
}

pub(in crate::engine) fn p2_vec(value: &Value, who: &str) -> Result<Vec<f64>> {
    Ok(real_matrix(value, who)?.data().to_vec())
}

pub(in crate::engine) fn p2_scalar(value: &Value, who: &str, what: &str) -> Result<f64> {
    let m = real_matrix(value, who)?;
    if m.len() != 1 || !m.data()[0].is_finite() {
        return Err(format!("{who}: {what} must be a finite scalar"));
    }
    Ok(m.data()[0])
}

pub(in crate::engine) fn p2_row(values: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_slice(
        1,
        values.len(),
        values,
    )?))
}

/// Split positional arguments from trailing Name,Value pairs: the pairs start
/// at the first text argument that names one of `names` (case-insensitive).
pub(in crate::engine) fn p2_split<'a>(
    e: &Engine,
    args: &'a [Value],
    names: &[&str],
) -> (&'a [Value], &'a [Value]) {
    let start = args
        .iter()
        .position(|a| {
            p2_text(e, a).is_some_and(|s| names.iter().any(|n| n.eq_ignore_ascii_case(&s)))
        })
        .unwrap_or(args.len());
    (&args[..start], &args[start..])
}

pub(in crate::engine) fn p2_pairs<'a>(
    e: &Engine,
    rest: &'a [Value],
    who: &str,
) -> Result<Vec<(String, &'a Value)>> {
    if !rest.len().is_multiple_of(2) || rest.len() > 64 {
        return Err(format!("{who}: name-value arguments must come in pairs"));
    }
    rest.chunks(2)
        .map(|p| {
            let name = p2_text(e, &p[0]).ok_or(format!("{who}: property names must be text"))?;
            Ok((name.to_ascii_lowercase(), &p[1]))
        })
        .collect()
}

pub(in crate::engine) const HIST_NAMES: &[&str] = &[
    "NumBins",
    "BinEdges",
    "BinWidth",
    "BinLimits",
    "BinMethod",
    "Normalization",
    "DisplayStyle",
    "FaceColor",
    "EdgeColor",
    "FaceAlpha",
    "DisplayName",
    "LineWidth",
];

pub(in crate::engine) fn p2_rules() -> P2Rules {
    P2Rules {
        auto: auto_edges,
        picker: bin_picker,
    }
}

/// Apply one binning name-value pair; Ok(false) when the name is not binning.
pub(in crate::engine) fn p2_bin_option(
    e: &Engine,
    bins: &mut P2Bins,
    name: &str,
    value: &Value,
) -> Result<bool> {
    match name {
        "numbins" => {
            let n = p2_scalar(value, "histogram", "NumBins")?;
            if n < 1. || n.fract() != 0. || n > P2_MAX_BINS as f64 {
                return Err(format!("NumBins must be an integer in 1..{P2_MAX_BINS}"));
            }
            bins.nbins = Some(n as usize);
            bins.edges = None;
            bins.width = None;
        }
        "binedges" => {
            bins.edges = Some(p2_vec(value, "histogram")?);
            bins.nbins = None;
            bins.width = None;
            bins.limits = None;
        }
        "binwidth" => {
            let w = p2_scalar(value, "histogram", "BinWidth")?;
            if w <= 0. {
                return Err("BinWidth must be positive".into());
            }
            bins.width = Some(w);
            bins.nbins = None;
            bins.edges = None;
        }
        "binlimits" => {
            let v = p2_vec(value, "histogram")?;
            if v.len() != 2 || !v.iter().all(|x| x.is_finite()) || v[0] > v[1] {
                return Err("BinLimits must be a finite nondecreasing two-element vector".into());
            }
            bins.limits = Some([v[0], v[1]]);
            bins.edges = None;
        }
        "binmethod" => {
            bins.method = P2Method::parse(&p2_text(e, value).ok_or("BinMethod must be text")?)?;
            bins.nbins = None;
            bins.edges = None;
            bins.width = None;
        }
        "normalization" => {
            bins.norm = P2Norm::parse(&p2_text(e, value).ok_or("Normalization must be text")?)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(in crate::engine) fn p2_bin(
    data: &Matrix,
    bins: &P2Bins,
) -> Result<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    let edges = p2_edges(data.data(), bins, &p2_rules())?;
    let counts = p2_counts(data.data(), &edges);
    let values = p2_normalize(&counts, &edges, data.len(), bins.norm);
    Ok((edges, counts, values))
}

/// histcounts(X, ..., Name, Value): NumBins, BinEdges, BinWidth, BinLimits,
/// BinMethod and Normalization.
pub(in crate::engine) fn p2_histcounts(
    e: &Engine,
    args: &[Value],
    nout: usize,
) -> Result<Vec<Value>> {
    let args = e.text_arguments(args.to_vec())?;
    let x = real_matrix(&args[0], "histcounts")?;
    let (positional, rest) = p2_split(e, &args[1..], HIST_NAMES);
    let mut bins = P2Bins::default();
    match positional {
        [] => {}
        [v] => {
            let m = real_matrix(v, "histcounts")?;
            if m.len() == 1 {
                p2_bin_option(e, &mut bins, "numbins", v)?;
            } else {
                p2_bin_option(e, &mut bins, "binedges", v)?;
            }
        }
        _ => return Err("histcounts: too many positional arguments".into()),
    }
    for (name, value) in p2_pairs(e, rest, "histcounts")? {
        if !p2_bin_option(e, &mut bins, &name, value)? {
            return Err(format!(
                "histcounts: unsupported option '{name}'; use NumBins, BinEdges, BinWidth, BinLimits, BinMethod or Normalization"
            ));
        }
    }
    let (edges, _, values) = p2_bin(&x, &bins)?;
    let mut out = vec![p2_row(&values)?];
    if nout > 1 {
        out.push(p2_row(&edges)?);
    }
    Ok(out)
}
