//! Classifier fitting front end; all model state is immutable.
use super::super::classifier_objects::ClassifierObjectsExt;
use super::super::classifier_objects::{
    Classifier, FitOptions, KernelDensity, Kind, Labels, Metric, Node, SvmKernel, VoteWeight,
    predictor_matrix,
};
use super::svm_margin::{self, Kept, MarginStep};
use super::*;
use crate::{Array, Matrix};
use std::sync::Arc;

pub(in crate::engine) fn labels(e: &Engine, v: &Value, name: &str) -> Result<Labels> {
    if !v.is_character() && (v.is_nd() || (v.dims()[0] != 1 && v.dims()[1] != 1)) {
        return Err(format!("{name}: response must be a vector"));
    }
    match v {
        Value::Matrix(m) => {
            if m.data().iter().any(|v| v.is_infinite()) {
                return Err(format!("{name}: responses must be finite"));
            }
            if m.rows() != 1 && m.cols() != 1 {
                return Err(format!("{name}: response must be a vector"));
            }
            Ok(Labels::Numeric(m.data().to_vec()))
        }
        Value::Logical(m) => {
            if m.rows() != 1 && m.cols() != 1 {
                return Err(format!("{name}: response must be a vector"));
            }
            Ok(Labels::Logical(m.data().iter().map(|&x| x != 0).collect()))
        }
        Value::Text(s) => Ok(Labels::Text(vec![s.clone()])),
        Value::QuotedString(s) => Ok(Labels::String(vec![s.clone()])),
        Value::Container(Array::Str(s)) if s.data().iter().any(Option::is_none) => {
            Err(format!("{name}: missing response labels are not supported"))
        }
        Value::Container(Array::Str(s)) => Ok(Labels::String(
            s.data()
                .iter()
                .map(|x| x.as_ref().map_or(String::new(), |x| x.to_string()))
                .collect(),
        )),
        Value::Container(Array::Character(c)) => Ok(Labels::Text(
            (0..c.rows())
                .map(|r| {
                    String::from_utf16_lossy(
                        &(0..c.cols())
                            .map(|j| c.units()[r + j * c.rows()])
                            .collect::<Vec<_>>(),
                    )
                    .trim_end()
                    .into()
                })
                .collect(),
        )),
        Value::Container(Array::Cell(c)) => {
            let mut z = Vec::new();
            for i in 0..c.len() {
                match c.get_linear(i)?.as_ref() {
                    Array::Character(x) => z.push(x.to_utf8(&e.cancel)?),
                    Array::Str(x) if x.len() == 1 => z.push(
                        x.data()[0]
                            .as_ref()
                            .map_or(String::new(), |x| x.to_string()),
                    ),
                    _ => return Err(format!("{name}: cell response must contain text")),
                }
            }
            Ok(Labels::Text(z))
        }
        Value::Container(Array::Categorical(c))
            if (0..c.len()).any(|i| c.text(i) == "<undefined>") =>
        {
            Err(format!(
                "{name}: undefined response labels are not supported"
            ))
        }
        Value::Container(Array::Categorical(c)) => Ok(Labels::Categorical(
            (0..c.len()).map(|i| c.text(i).to_string()).collect(),
            c.categories().clone(),
            c.is_ordinal(),
        )),
        Value::Container(Array::Typed(v)) => {
            if (0..v.len()).any(|i| v.real(i).is_infinite()) {
                return Err(format!("{name}: responses must be finite"));
            }
            Ok(Labels::Typed(v.clone()))
        }
        _ => Err(format!("{name}: unsupported response type")),
    }
}
fn opt_text(e: &Engine, v: &Value, name: &str) -> Result<String> {
    e.text_value(v.clone())
        .map(|s| s.to_ascii_lowercase())
        .map_err(|_| format!("{name}: expected text option"))
}
/// Options of the support vector learner, shared by fitcsvm and templateSVM.
pub(super) const SVM_OPTIONS: &[&str] = &[
    "boxconstraint",
    "kernelfunction",
    "kernelscale",
    "polynomialorder",
    "standardize",
];
pub(super) fn svm_options(
    e: &Engine,
    name: &str,
    pairs: &[(String, &Value)],
) -> Result<FitOptions> {
    let mut c = 1.;
    let mut kernel = "linear".to_string();
    let mut scale = Some(1.);
    let mut order = None;
    let mut standardize = false;
    for (k, v) in pairs {
        match k.as_str() {
            "boxconstraint" => {
                c = scalar(e, name, v)?;
                if c <= 0. {
                    return Err(format!("{name}: BoxConstraint must be positive"));
                }
            }
            "kernelfunction" => {
                kernel = opt_text(e, v, name)?;
                if kernel == "gaussian" {
                    kernel = "rbf".into();
                }
            }
            "kernelscale" => {
                scale = if opt_text(e, v, name).is_ok_and(|s| s == "auto") {
                    None
                } else {
                    let s = scalar(e, name, v)?;
                    if s <= 0. || !(s * s).is_finite() || s * s == 0. {
                        return Err(format!(
                            "{name}: KernelScale must be 'auto' or have a finite positive square"
                        ));
                    }
                    Some(s)
                };
            }
            "polynomialorder" => {
                let q = integer(e, name, v)?;
                if q > 16 {
                    return Err(format!("{name}: PolynomialOrder must be at most 16"));
                }
                order = Some(q as i32);
            }
            _ => standardize = boolean(e, name, v)?,
        }
    }
    if !["linear", "rbf", "polynomial"].contains(&kernel.as_str()) {
        return Err(format!(
            "{name}: KernelFunction must be linear, gaussian, rbf or polynomial"
        ));
    }
    if order.is_some() && kernel != "polynomial" {
        return Err(format!(
            "{name}: PolynomialOrder needs KernelFunction 'polynomial'"
        ));
    }
    Ok(FitOptions::Svm {
        c,
        kernel,
        scale,
        order: order.unwrap_or(3),
        standardize,
    })
}
/// Shown when an SVM solver ended before its tolerance: the model is usable
/// but approximate, as the documented fitting functions return it too.
pub(super) fn warn_unconverged(
    e: &mut Engine,
    name: &str,
    c: &Classifier,
    out: &mut Execution,
) -> Result<()> {
    if c.converged() {
        return Ok(());
    }
    svm_margin::warn(e, name, out)
}
pub(super) fn fit(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if a.len() < 2 {
        return Err(format!("{name}: expected predictors and response"));
    }
    let (x, names, response, y) = if let Value::Container(Array::Table(t)) = &a[0] {
        if a[1].is_character() || matches!(&a[1], Value::QuotedString(_) | Value::Text(_)) {
            let response = e.text_value(a[1].clone())?;
            let index = t
                .names()
                .iter()
                .position(|n| n == &response)
                .ok_or_else(|| format!("{name}: unknown response variable '{response}'"))?;
            let names: Vec<_> = t
                .names()
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != index)
                .map(|(_, n)| n.clone())
                .collect();
            let (x, _) = predictor_matrix(e, &a[0], Some(&names), name)?;
            let y = labels(e, &Value::from(t.column(index).clone()), name)?;
            (x, names, response, y)
        } else {
            let (x, names) = predictor_matrix(e, &a[0], None, name)?;
            (x, names, "Y".into(), labels(e, &a[1], name)?)
        }
    } else {
        let (x, names) = predictor_matrix(e, &a[0], None, name)?;
        (x, names, "Y".into(), labels(e, &a[1], name)?)
    };
    if matches!(&y, Labels::Numeric(v) if v.iter().any(|v| v.is_nan()))
        || matches!(&y,Labels::Typed(v) if (0..v.len()).any(|i|v.real(i).is_nan()))
    {
        return Err(format!("{name}: responses must be finite"));
    }
    let allowed: &[&str] = match name {
        "fitcknn" => &["numneighbors", "distance", "distanceweight", "standardize"],
        "fitctree" => &[
            "maxnumsplits",
            "minleafsize",
            "minparentsize",
            "splitcriterion",
        ],
        "fitcsvm" => SVM_OPTIONS,
        "fitcnb" => &["distributionnames", "prior"],
        _ => return Err(format!("{name}: unsupported classifier")),
    };
    let pairs = options(name, &a[2..], allowed)?;
    if name == "fitcsvm" {
        let options = svm_options(e, name, &pairs)?;
        let model = train(e, x, y, names, response, options)?;
        warn_unconverged(e, name, &model, out)?;
        return e.classifier_new(model).map(|v| vec![v]);
    }
    let mut neighbors = 1;
    let mut metric = Metric::Euclidean;
    let mut weight = VoteWeight::Equal;
    let mut standardize = false;
    let mut max_splits = x.rows().saturating_sub(1);
    let mut min_leaf = 1;
    let mut min_parent = 10;
    let mut density = false;
    for (k, v) in pairs {
        match k.as_str() {
            "numneighbors" => neighbors = integer(e, name, v)?,
            "distance" => {
                metric = Metric::parse(&opt_text(e, v, name)?)
                    .ok_or_else(|| format!("{name}: unsupported Distance"))?;
            }
            "distanceweight" => {
                weight = VoteWeight::parse(&opt_text(e, v, name)?).ok_or_else(|| {
                    format!("{name}: DistanceWeight must be equal, inverse or squaredinverse")
                })?;
            }
            "standardize" => standardize = boolean(e, name, v)?,
            "maxnumsplits" => {
                let z = scalar(e, name, v)?;
                if z < 0. || z.fract() != 0. || z > 20_000. {
                    return Err(format!(
                        "{name}: MaxNumSplits must be an integer from 0 to 20000"
                    ));
                }
                max_splits = z as usize;
            }
            "minleafsize" => min_leaf = integer(e, name, v)?,
            "minparentsize" => {
                min_parent = integer(e, name, v)?;
                if min_parent < 2 {
                    return Err(format!("{name}: MinParentSize must be at least 2"));
                }
            }
            "splitcriterion" => {
                if opt_text(e, v, name)? != "gdi" {
                    return Err(format!("{name}: only SplitCriterion 'gdi' is supported"));
                }
            }
            "distributionnames" => {
                density = match opt_text(e, v, name)?.as_str() {
                    "normal" | "gaussian" => false,
                    "kernel" => true,
                    _ => {
                        return Err(format!(
                            "{name}: DistributionNames must be 'normal' or 'kernel'; mn and mvmn are not supported yet"
                        ));
                    }
                };
            }
            "prior" => {
                if opt_text(e, v, name)? != "empirical" {
                    return Err(format!("{name}: only Prior 'empirical' is supported"));
                }
            }
            _ => unreachable!(),
        }
    }
    let options = match name {
        "fitcknn" => FitOptions::Knn {
            neighbors,
            metric,
            weight,
            standardize,
        },
        "fitctree" => FitOptions::Tree {
            max_splits,
            min_leaf,
            min_parent,
        },
        _ => FitOptions::Nb { density },
    };
    let model = train(e, x, y, names, response, options)?;
    e.classifier_new(model).map(|v| vec![v])
}

pub(in crate::engine) fn train(
    e: &mut Engine,
    x: Matrix,
    y: Labels,
    names: Vec<String>,
    response: String,
    options: FitOptions,
) -> Result<Classifier> {
    let (n, p) = (x.rows(), x.cols());
    if n == 0 || p == 0 || x.data().iter().any(|x| !x.is_finite()) {
        return Err("fitc: predictors must be a nonempty finite real matrix".into());
    }
    if n != y.len() {
        return Err("fitc: X and Y must have the same number of observations".into());
    }
    if n > 20_000 || p > 512 || x.len() > 2_000_000 {
        return Err(
            "fitc: training limit is 20000 rows, 512 predictors and 2000000 elements".into(),
        );
    }
    let (class_rows, codes) = y.class_indices();
    let classes = class_rows.len();
    if classes > 256 {
        return Err("fitc: at most 256 response classes are supported".into());
    }
    e.preflight_elements(x.len().saturating_mul(2).saturating_add(n * classes * 2))?;
    let standardize = matches!(
        options,
        FitOptions::Knn {
            standardize: true,
            ..
        } | FitOptions::Svm {
            standardize: true,
            ..
        }
    );
    let mut means = vec![0.; p];
    let mut scales = vec![1.; p];
    if standardize {
        for j in 0..p {
            e.check_cancel()?;
            means[j] = (0..n).map(|i| x.data()[i + j * n]).sum::<f64>() / n as f64;
            scales[j] = ((0..n)
                .map(|i| (x.data()[i + j * n] - means[j]).powi(2))
                .sum::<f64>()
                / n.saturating_sub(1).max(1) as f64)
                .sqrt();
            if scales[j] == 0. {
                scales[j] = 1.;
            }
            if !means[j].is_finite() || !scales[j].is_finite() {
                return Err("fitc: numerical overflow during standardization".into());
            }
        }
    }
    let standardized = if standardize {
        let data = (0..p)
            .flat_map(|j| {
                (0..n).map({
                    let x = &x;
                    let means = &means;
                    let scales = &scales;
                    move |i| (x.data()[i + j * n] - means[j]) / scales[j]
                })
            })
            .collect();
        Matrix::from_column_vec(n, p, data)?
    } else {
        x.clone()
    };
    let kind = match &options {
        FitOptions::Advanced(config) => {
            Kind::Advanced(Arc::new(super::ml::train(e, &x, &codes, classes, config)?))
        }
        FitOptions::Knn {
            neighbors,
            metric,
            weight,
            ..
        } => {
            if *neighbors > n {
                return Err("fitcknn: NumNeighbors cannot exceed observations".into());
            }
            // An all-zero row has no direction, hence no angle to any other row.
            if *metric == Metric::Cosine
                && (0..n).any(|i| (0..p).all(|j| standardized.data()[i + j * n] == 0.))
            {
                return Err(
                    "fitcknn: Distance 'cosine' needs rows with at least one nonzero predictor"
                        .into(),
                );
            }
            Kind::Knn {
                neighbors: *neighbors,
                metric: *metric,
                weight: *weight,
            }
        }
        FitOptions::Nb { density: true } => {
            let mut groups = vec![Vec::new(); classes];
            for (i, &k) in codes.iter().enumerate() {
                groups[k].push(i);
            }
            let mut widths = vec![vec![0.; p]; classes];
            for (width, ids) in widths.iter_mut().zip(&groups) {
                for (j, w) in width.iter_mut().enumerate() {
                    e.check_cancel()?;
                    let points: Vec<_> = ids.iter().map(|&i| x.data()[i + j * n]).collect();
                    *w = kernel_width(points);
                    if !w.is_finite() || *w <= 0. {
                        return Err("fitcnb: numerical overflow in the kernel width".into());
                    }
                }
            }
            Kind::NbKernel(KernelDensity {
                widths,
                priors: groups.iter().map(|g| g.len() as f64 / n as f64).collect(),
                groups,
            })
        }
        FitOptions::Nb { density: false } => {
            let mut meansc = vec![vec![0.; p]; classes];
            let mut vars = vec![vec![0.; p]; classes];
            let mut counts = vec![0usize; classes];
            // Welford updates give an unbiased per-class sample variance.
            for (i, &k) in codes.iter().enumerate() {
                if i.is_multiple_of(256) {
                    e.check_cancel()?;
                }
                counts[k] += 1;
                for j in 0..p {
                    let z = x.data()[i + j * n];
                    let d = z - meansc[k][j];
                    meansc[k][j] += d / counts[k] as f64;
                    vars[k][j] += d * (z - meansc[k][j]);
                }
            }
            for k in 0..classes {
                for j in 0..p {
                    vars[k][j] =
                        (vars[k][j] / counts[k].saturating_sub(1).max(1) as f64).max(1e-12);
                    if !meansc[k][j].is_finite() || !vars[k][j].is_finite() {
                        return Err("fitcnb: numerical overflow in Gaussian parameters".into());
                    }
                }
            }
            Kind::Nb {
                means: meansc,
                vars,
                priors: counts.iter().map(|&n_k| n_k as f64 / n as f64).collect(),
            }
        }
        FitOptions::Tree {
            max_splits,
            min_leaf,
            min_parent,
        } => Kind::Tree {
            nodes: cart(
                e,
                &standardized,
                &codes,
                classes,
                *max_splits,
                *min_leaf,
                *min_parent,
            )?,
        },
        FitOptions::Svm {
            c,
            kernel,
            scale,
            order,
            ..
        } => {
            if classes != 2 {
                return Err("fitcsvm: exactly two classes are required; use fitcecoc for multiclass classification".into());
            }
            let kernel = SvmKernel {
                name: kernel.clone(),
                scale: match scale {
                    Some(s) => *s,
                    None => automatic_scale(e, &standardized)?,
                },
                order: *order,
            };
            let s = smo(e, &standardized, &codes, *c, &kernel)?;
            Kind::Svm {
                alpha: s.alpha,
                bias: s.bias,
                kernel,
                converged: s.converged,
            }
        }
    };
    Ok(Classifier {
        kind,
        options,
        x,
        y,
        codes,
        class_rows,
        names,
        response,
        means,
        scales,
    })
}

struct Split {
    node: usize,
    ids: Vec<usize>,
    feature: usize,
    threshold: f64,
    gain: f64,
}
fn leaf(codes: &[usize], ids: &[usize], classes: usize) -> Node {
    let mut scores = vec![0.; classes];
    for &i in ids {
        scores[codes[i]] += 1. / ids.len() as f64;
    }
    Node {
        split: None,
        scores,
    }
}
struct TreeSearch<'a> {
    x: &'a Matrix,
    codes: &'a [usize],
    classes: usize,
    min_leaf: usize,
    min_parent: usize,
}
fn best_split(
    e: &Engine,
    search: &TreeSearch<'_>,
    node: usize,
    ids: Vec<usize>,
    work: &mut usize,
) -> Result<Option<Split>> {
    let TreeSearch {
        x,
        codes,
        classes,
        min_leaf,
        min_parent,
    } = *search;
    if ids.len() < min_parent || ids.len() < min_leaf.saturating_mul(2) {
        return Ok(None);
    }
    let mut total = vec![0usize; classes];
    for &i in &ids {
        total[codes[i]] += 1;
    }
    if total.iter().filter(|&&n| n > 0).count() < 2 {
        return Ok(None);
    }
    let parent = total.iter().map(|&n| (n as f64).powi(2)).sum::<f64>() / ids.len() as f64;
    let mut best: Option<(f64, usize, f64)> = None;
    for j in 0..x.cols() {
        e.check_cancel()?;
        *work = work.saturating_add(ids.len());
        if *work > 50_000_000 {
            return Err("fitctree: split search work limit exceeded".into());
        }
        let mut sorted = ids.clone();
        sorted.sort_unstable_by(|&a, &b| {
            x.data()[a + j * x.rows()]
                .total_cmp(&x.data()[b + j * x.rows()])
                .then(a.cmp(&b))
        });
        let mut left = vec![0usize; classes];
        let mut right = total.clone();
        let mut left_sq = 0.;
        let mut right_sq = total.iter().map(|&n| (n as f64).powi(2)).sum::<f64>();
        for k in 1..sorted.len() {
            let label = codes[sorted[k - 1]];
            left_sq += 2. * left[label] as f64 + 1.;
            left[label] += 1;
            right_sq += 1. - 2. * right[label] as f64;
            right[label] -= 1;
            let a = x.data()[sorted[k - 1] + j * x.rows()];
            let b = x.data()[sorted[k] + j * x.rows()];
            if k < min_leaf || sorted.len() - k < min_leaf || a == b {
                continue;
            }
            let gain = left_sq / k as f64 + right_sq / (sorted.len() - k) as f64 - parent;
            if best.is_none_or(|(g, _, _)| gain > g + 1e-12) {
                let midpoint = a * 0.5 + b * 0.5;
                best = Some((gain, j, if midpoint < b { midpoint } else { a }));
            }
        }
    }
    Ok(best.map(|(gain, feature, threshold)| Split {
        node,
        ids,
        feature,
        threshold,
        gain,
    }))
}
fn cart(
    e: &Engine,
    x: &Matrix,
    codes: &[usize],
    classes: usize,
    max_splits: usize,
    min_leaf: usize,
    min_parent: usize,
) -> Result<Vec<Node>> {
    let ids: Vec<_> = (0..x.rows()).collect();
    let mut nodes = vec![leaf(codes, &ids, classes)];
    if max_splits == 0 {
        return Ok(nodes);
    }
    let search = TreeSearch {
        x,
        codes,
        classes,
        min_leaf,
        min_parent,
    };
    let mut work = 0;
    let mut pending = Vec::new();
    if let Some(s) = best_split(e, &search, 0, ids, &mut work)? {
        pending.push(s);
    }
    for count in 0..max_splits {
        e.check_cancel()?;
        let Some(best) = (0..pending.len()).max_by(|&a, &b| {
            pending[a]
                .gain
                .total_cmp(&pending[b].gain)
                .then_with(|| pending[b].node.cmp(&pending[a].node))
        }) else {
            break;
        };
        let s = pending.swap_remove(best);
        let (left, right): (Vec<_>, Vec<_>) = s
            .ids
            .into_iter()
            .partition(|&i| x.data()[i + s.feature * x.rows()] <= s.threshold);
        let l = nodes.len();
        let r = l + 1;
        nodes[s.node].split = Some((s.feature, s.threshold, l, r));
        nodes.push(leaf(codes, &left, classes));
        nodes.push(leaf(codes, &right, classes));
        if count + 1 < max_splits {
            if let Some(s) = best_split(e, &search, l, left, &mut work)? {
                pending.push(s);
            }
            if let Some(s) = best_split(e, &search, r, right, &mut work)? {
                pending.push(s);
            }
        }
    }
    Ok(nodes)
}

/// Width of the normal kernel for one predictor within one class: the value
/// that is optimal for a Gaussian, sigma*(4/(3n))^(1/5), with the robust
/// sigma = median(|x - median(x)|)/0.6745 (Bowman and Azzalini 1997, p. 31).
/// It is the default width of fitdist and ksdensity as well.
fn kernel_width(mut points: Vec<f64>) -> f64 {
    fn median(v: &mut [f64]) -> f64 {
        v.sort_by(f64::total_cmp);
        let h = v.len() / 2;
        if v.len().is_multiple_of(2) {
            0.5 * v[h - 1] + 0.5 * v[h]
        } else {
            v[h]
        }
    }
    let n = points.len();
    let middle = median(&mut points);
    let range = points[n - 1] - points[0];
    for v in &mut points {
        *v = (*v - middle).abs();
    }
    let mut sigma = median(&mut points) / 0.6745;
    if sigma <= 0. {
        sigma = range;
    }
    if sigma <= 0. {
        sigma = 1.;
    }
    sigma * (4. / (3. * n as f64)).powf(0.2)
}

/// KernelScale 'auto': the median distance between two different training
/// rows. Above 512 rows an even selection of 512 rows is compared, so the
/// value never depends on the random stream.
fn automatic_scale(e: &Engine, x: &Matrix) -> Result<f64> {
    let (n, p) = (x.rows(), x.cols());
    let m = n.min(512);
    let rows: Vec<_> = (0..m).map(|i| i * n / m).collect();
    e.preflight_elements(m * m / 2)?;
    let mut distances = Vec::with_capacity(m * m / 2);
    for (k, &a) in rows.iter().enumerate() {
        e.check_cancel()?;
        for &b in &rows[..k] {
            let d = (0..p)
                .map(|j| (x.data()[a + j * n] - x.data()[b + j * n]).powi(2))
                .sum::<f64>()
                .sqrt();
            if d > 0. && d.is_finite() {
                distances.push(d);
            }
        }
    }
    distances.sort_by(f64::total_cmp);
    let h = distances.len() / 2;
    Ok(match distances.len() {
        0 => 1.,
        n if n.is_multiple_of(2) => 0.5 * distances[h - 1] + 0.5 * distances[h],
        _ => distances[h],
    })
}

pub(super) struct Dual {
    pub alpha: Vec<f64>,
    pub bias: f64,
    pub converged: bool,
}
/// KKT gap the solver aims at.
const SMO_TOLERANCE: f64 = 1e-7;
/// Most pair steps of one run; the round after them only measures.
const SMO_ROUNDS: usize = 200_000;
// Two-variable SMO on the C-SVC dual. Signed pair steps preserve sum(y*alpha)=0.
// The working-set KKT gap provides an explicit convergence check. Runs that
// need more than a few thousand pair steps get a Newton step on the margin
// vectors in between; a bounded run that still cannot converge says so.
pub(super) fn smo(
    e: &Engine,
    x: &Matrix,
    codes: &[usize],
    c: f64,
    kernel: &SvmKernel,
) -> Result<Dual> {
    let n = x.rows();
    if n > 2048 || (n as u128) * (n as u128) * x.cols() as u128 > 100_000_000 {
        return Err(
            "fitcsvm: SMO limit is 2048 observations and 100000000 kernel element products".into(),
        );
    }
    e.preflight_elements(Matrix::checked_len(n, n)?.saturating_add(n * 8))?;
    let rows: Vec<_> = (0..n).map(|i| row(x, i)).collect();
    let mut gram = vec![0.; n * n];
    for i in 0..n {
        e.check_cancel()?;
        for j in 0..=i {
            let v = kernel.value(&rows[i], &rows[j]);
            if !v.is_finite() {
                return Err("fitcsvm: numerical overflow in kernel; use Standardize".into());
            }
            gram[i * n + j] = v;
            gram[j * n + i] = v;
        }
    }
    let y: Vec<_> = codes
        .iter()
        .map(|&k| if k == 1 { 1. } else { -1. })
        .collect();
    let mut alpha = vec![0.; n];
    let mut gradient = vec![0.0f64; n]; // sum(alpha*y*K), without bias
    let mut margin = MarginStep::new(&gram, n, c);
    let mut kept = Kept::new(&alpha);
    let refresh = |kept: &mut Kept, alpha: &[f64], gradient: &mut [f64]| {
        kept.refresh(&gram, alpha, |i| y[i], gradient, |_| 0.)
    };
    for step in 0..=SMO_ROUNDS {
        if step.is_multiple_of(64) {
            e.check_cancel()?;
        }
        if step == SMO_ROUNDS {
            refresh(&mut kept, &alpha, &mut gradient);
        } else if step >= svm_margin::FIRST && step.is_multiple_of(svm_margin::EVERY) {
            margin.run(e, &mut alpha, &mut gradient, |i| y[i], |g, i| y[i] - g[i])?;
            refresh(&mut kept, &alpha, &mut gradient);
        }
        let f = |i: usize| y[i] - gradient[i];
        let up = |i: usize| {
            if y[i] > 0. {
                alpha[i] < c
            } else {
                alpha[i] > 0.
            }
        };
        let low = |i: usize| {
            if y[i] > 0. {
                alpha[i] > 0.
            } else {
                alpha[i] < c
            }
        };
        let i = (0..n)
            .filter(|&i| up(i))
            .max_by(|&a, &b| f(a).total_cmp(&f(b)))
            .unwrap();
        let min_low = (0..n)
            .filter(|&j| low(j))
            .map(f)
            .fold(f64::INFINITY, f64::min);
        let gap = f(i) - min_low;
        if !gap.is_finite() {
            return Err("fitcsvm: numerical overflow in kernel; use Standardize".into());
        }
        kept.measure(&alpha, (f(i) + min_low) * 0.5, gap);
        if step == SMO_ROUNDS {
            break;
        }
        if gap <= SMO_TOLERANCE {
            if kept.restart() {
                refresh(&mut kept, &alpha, &mut gradient);
                continue;
            }
            break;
        }
        let cap_i = if y[i] > 0. { c - alpha[i] } else { alpha[i] };
        let mut best = None;
        for j in 0..n {
            if j == i || !low(j) {
                continue;
            }
            let gap = f(i) - f(j);
            if gap <= 0. {
                continue;
            }
            let cap_j = if y[j] > 0. { alpha[j] } else { c - alpha[j] };
            let eta = (gram[i * n + i] + gram[j * n + j] - 2. * gram[i * n + j]).max(0.);
            let t = if eta > 0. {
                (gap / eta).min(cap_i).min(cap_j)
            } else {
                cap_i.min(cap_j)
            };
            let improvement = t * (gap - 0.5 * eta * t);
            if best.is_none_or(|(_, _, value)| improvement > value) {
                best = Some((j, t, improvement));
            }
        }
        let Some((j, t, _)) = best.filter(|&(_, t, improvement)| improvement > 0. && t > 0.) else {
            // No pair improves the dual any more within working precision.
            if kept.restart() {
                refresh(&mut kept, &alpha, &mut gradient);
                continue;
            }
            break;
        };
        kept.moved();
        alpha[i] = (alpha[i] + y[i] * t).clamp(0., c);
        alpha[j] = (alpha[j] - y[j] * t).clamp(0., c);
        for k in 0..n {
            gradient[k] += t * (gram[i * n + k] - gram[j * n + k]);
        }
    }
    Ok(Dual {
        converged: kept.gap <= svm_margin::ACCEPTED_GAP,
        alpha: kept.theta,
        bias: kept.bias,
    })
}
