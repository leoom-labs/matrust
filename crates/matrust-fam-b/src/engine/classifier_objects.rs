//! Immutable classifier state and the shared prediction dispatch.
use super::{Engine, Value};
use crate::{Array, CellArray, CharacterRow, LogicalMatrix, Matrix, Result, StringArray};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug)]
pub(super) enum Labels {
    Numeric(Vec<f64>),
    Typed(crate::TypedArray),
    Logical(Vec<bool>),
    Text(Vec<String>),
    String(Vec<String>),
    Categorical(Vec<String>, Arc<Vec<String>>, bool),
}
impl Labels {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Numeric(v) => v.len(),
            Self::Typed(v) => v.len(),
            Self::Logical(v) => v.len(),
            Self::Text(v) | Self::String(v) | Self::Categorical(v, ..) => v.len(),
        }
    }
    pub(super) fn key(&self, i: usize) -> String {
        match self {
            Self::Numeric(v) => format!("N{:016x}", if v[i] == 0. { 0 } else { v[i].to_bits() }),
            Self::Typed(v) => {
                if v.is_integer() {
                    format!("I{}", v.int(i))
                } else {
                    let z = v.real(i);
                    format!("S{:016x}", if z == 0. { 0 } else { z.to_bits() })
                }
            }
            Self::Logical(v) => format!("L{}", v[i] as u8),
            Self::Text(v) | Self::String(v) | Self::Categorical(v, ..) => format!("T{}", v[i]),
        }
    }
    // ClassNames is sorted (categoricals use category order), independent of row order.
    pub(super) fn class_indices(&self) -> (Vec<usize>, Vec<usize>) {
        let mut ids: Vec<_> = (0..self.len()).collect();
        ids.sort_by(|&a, &b| match self {
            Self::Numeric(v) => v[a].partial_cmp(&v[b]).unwrap(),
            Self::Typed(v) => {
                if v.is_integer() {
                    v.int(a).cmp(&v.int(b))
                } else {
                    v.real(a).partial_cmp(&v.real(b)).unwrap()
                }
            }
            Self::Logical(v) => v[a].cmp(&v[b]),
            Self::Text(v) | Self::String(v) => v[a].cmp(&v[b]),
            Self::Categorical(v, cats, _) => cats
                .iter()
                .position(|x| x == &v[a])
                .cmp(&cats.iter().position(|x| x == &v[b])),
        });
        ids.dedup_by(|a, b| self.key(*a) == self.key(*b));
        let lookup: BTreeMap<_, _> = ids
            .iter()
            .enumerate()
            .map(|(k, &i)| (self.key(i), k))
            .collect();
        let codes = (0..self.len()).map(|i| lookup[&self.key(i)]).collect();
        (ids, codes)
    }
    pub(super) fn subset(&self, ids: &[usize]) -> Result<Self> {
        Ok(match self {
            Self::Numeric(v) => Self::Numeric(ids.iter().map(|&i| v[i]).collect()),
            Self::Typed(v) => Self::Typed(v.select(ids.len(), 1, ids)?),
            Self::Logical(v) => Self::Logical(ids.iter().map(|&i| v[i]).collect()),
            Self::Text(v) => Self::Text(ids.iter().map(|&i| v[i].clone()).collect()),
            Self::String(v) => Self::String(ids.iter().map(|&i| v[i].clone()).collect()),
            Self::Categorical(v, cats, ordinal) => Self::Categorical(
                ids.iter().map(|&i| v[i].clone()).collect(),
                cats.clone(),
                *ordinal,
            ),
        })
    }
    /// The labels of these rows as text, whatever their type.
    fn texts(&self, ids: &[usize]) -> Vec<String> {
        ids.iter()
            .map(|&i| match self {
                Self::Numeric(v) => v[i].to_string(),
                Self::Typed(v) if v.is_integer() => v.int(i).to_string(),
                Self::Typed(v) => (v.real(i) as f32).to_string(),
                Self::Logical(v) => u8::from(v[i]).to_string(),
                Self::Text(v) | Self::String(v) | Self::Categorical(v, ..) => v[i].clone(),
            })
            .collect()
    }
    pub(super) fn values(&self, ids: &[usize], e: &Engine) -> Result<Value> {
        self.optional_values(&ids.iter().copied().map(Some).collect::<Vec<_>>(), e)
    }
    fn optional_values(&self, ids: &[Option<usize>], e: &Engine) -> Result<Value> {
        match self {
            Self::Typed(v) => {
                let values = if v.is_integer() {
                    crate::TypedArray::from_ints(
                        v.class(),
                        ids.len(),
                        1,
                        ids.iter().map(|i| i.map_or(0, |i| v.int(i))),
                    )?
                } else {
                    crate::TypedArray::from_reals(
                        v.class(),
                        ids.len(),
                        1,
                        ids.iter().map(|i| i.map_or(f64::NAN, |i| v.real(i))),
                    )?
                };
                Ok(Value::Container(Array::Typed(values)))
            }
            Self::Numeric(v) => Ok(Value::Matrix(Matrix::from_column_vec(
                ids.len(),
                1,
                ids.iter().map(|i| i.map_or(f64::NAN, |i| v[i])).collect(),
            )?)),
            Self::Logical(v) => Ok(Value::Logical(LogicalMatrix::from_column_vec(
                ids.len(),
                1,
                ids.iter()
                    .map(|i| u8::from(i.is_some_and(|i| v[i])))
                    .collect(),
                &e.cancel,
            )?)),
            Self::Text(v) => cellstr(
                ids.iter()
                    .map(|i| i.map_or(String::new(), |i| v[i].clone()))
                    .collect(),
                e,
            ),
            Self::String(v) => Ok(Value::Container(Array::Str(StringArray::new(
                ids.len(),
                1,
                ids.iter()
                    .map(|i| i.map(|i| Arc::from(v[i].as_str())))
                    .collect(),
            )?))),
            Self::Categorical(v, cats, ordinal) => {
                let codes = ids
                    .iter()
                    .map(|i| {
                        i.and_then(|i| cats.iter().position(|x| x == &v[i]))
                            .map_or(0, |p| (p + 1) as u32)
                    })
                    .collect();
                Ok(Value::Container(Array::Categorical(
                    crate::CategoricalArray::new(ids.len(), 1, codes, cats.clone(), *ordinal)?,
                )))
            }
        }
    }
    fn bytes(&self) -> usize {
        match self {
            Self::Numeric(v) => v.len() * 8,
            Self::Typed(v) => v.bytes(),
            Self::Logical(v) => v.len(),
            Self::Text(v) | Self::String(v) => {
                v.len() * 24 + v.iter().map(String::len).sum::<usize>()
            }
            Self::Categorical(v, cats, _) => {
                (v.len() + cats.len()) * 24
                    + v.iter().chain(cats.iter()).map(String::len).sum::<usize>()
            }
        }
    }
}
fn cellstr(items: Vec<String>, e: &Engine) -> Result<Value> {
    let a = items
        .into_iter()
        .map(|s| CharacterRow::from_text(&s, &e.cancel).map(|x| Arc::new(Array::Character(x))))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        a.len(),
        1,
        a,
        &e.cancel,
    )?)))
}

/// Distance of the nearest-neighbour classifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Metric {
    Euclidean,
    Cityblock,
    Chebychev,
    Minkowski,
    Cosine,
}
impl Metric {
    const ALL: [Self; 5] = [
        Self::Euclidean,
        Self::Cityblock,
        Self::Chebychev,
        Self::Minkowski,
        Self::Cosine,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Euclidean => "euclidean",
            Self::Cityblock => "cityblock",
            Self::Chebychev => "chebychev",
            Self::Minkowski => "minkowski",
            Self::Cosine => "cosine",
        }
    }
    pub(super) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }
}
/// Weight of one neighbour's vote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VoteWeight {
    Equal,
    Inverse,
    SquaredInverse,
}
impl VoteWeight {
    const ALL: [Self; 3] = [Self::Equal, Self::Inverse, Self::SquaredInverse];
    fn name(self) -> &'static str {
        match self {
            Self::Equal => "equal",
            Self::Inverse => "inverse",
            Self::SquaredInverse => "squaredinverse",
        }
    }
    pub(super) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }
}
/// Kernel of a support vector classifier; predictors are divided by `scale`.
#[derive(Clone, Debug)]
pub(super) struct SvmKernel {
    pub name: String,
    pub scale: f64,
    pub order: i32,
}
impl SvmKernel {
    pub(super) fn value(&self, a: &[f64], b: &[f64]) -> f64 {
        let s = self.scale;
        if self.name == "rbf" {
            let d: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
            return (-d / (s * s)).exp();
        }
        let dot: f64 = a.iter().zip(b).map(|(a, b)| (a / s) * (b / s)).sum();
        if self.name == "polynomial" {
            (1. + dot).powi(self.order)
        } else {
            dot
        }
    }
}
/// Naive Bayes with a normal kernel density per class and predictor.
#[derive(Clone, Debug)]
pub(super) struct KernelDensity {
    /// Kernel width by class and predictor.
    pub widths: Vec<Vec<f64>>,
    pub priors: Vec<f64>,
    /// Training rows of each class.
    pub groups: Vec<Vec<usize>>,
}
impl KernelDensity {
    /// Logarithm of prior times the product of the predictor densities.
    fn log_joint(&self, x: &Matrix, q: &[f64], k: usize) -> f64 {
        let ids = &self.groups[k];
        let mut total = self.priors[k].ln();
        for (j, &z) in q.iter().enumerate() {
            let h = self.widths[k][j];
            let exponent = |i: &usize| -0.5 * ((z - x.data()[i + j * x.rows()]) / h).powi(2);
            let top = ids.iter().map(exponent).fold(f64::NEG_INFINITY, f64::max);
            let sum: f64 = ids.iter().map(|i| (exponent(i) - top).exp()).sum();
            total +=
                top + sum.ln() - (ids.len() as f64 * h).ln() - 0.5 * std::f64::consts::TAU.ln();
        }
        total
    }
}

#[derive(Clone, Debug)]
pub(super) enum FitOptions {
    Advanced(Box<super::stats_models::ml::Config>),
    Knn {
        neighbors: usize,
        metric: Metric,
        weight: VoteWeight,
        standardize: bool,
    },
    Nb {
        /// Kernel density instead of a Gaussian per class and predictor.
        density: bool,
    },
    Tree {
        max_splits: usize,
        min_leaf: usize,
        min_parent: usize,
    },
    Svm {
        c: f64,
        kernel: String,
        /// `None` selects the scale from the training rows.
        scale: Option<f64>,
        order: i32,
        standardize: bool,
    },
}
#[derive(Clone, Debug)]
pub(super) enum Kind {
    Advanced(Arc<super::stats_models::ml::Model>),
    Knn {
        neighbors: usize,
        metric: Metric,
        weight: VoteWeight,
    },
    Nb {
        means: Vec<Vec<f64>>,
        vars: Vec<Vec<f64>>,
        priors: Vec<f64>,
    },
    NbKernel(KernelDensity),
    Tree {
        nodes: Vec<Node>,
    },
    Svm {
        alpha: Vec<f64>,
        bias: f64,
        kernel: SvmKernel,
        converged: bool,
    },
    Partitioned {
        trained: Vec<Arc<Classifier>>,
        test_indices: Vec<Vec<usize>>,
    },
}
#[derive(Clone, Debug)]
pub(super) struct Node {
    pub split: Option<(usize, f64, usize, usize)>,
    pub scores: Vec<f64>,
}
#[derive(Clone, Debug)]
pub(super) struct Classifier {
    pub kind: Kind,
    pub options: FitOptions,
    pub x: Matrix,
    pub y: Labels,
    pub codes: Vec<usize>,
    pub class_rows: Vec<usize>,
    pub names: Vec<String>,
    pub response: String,
    pub means: Vec<f64>,
    pub scales: Vec<f64>,
}
impl Classifier {
    pub(super) fn class(&self) -> &'static str {
        match &self.kind {
            Kind::Advanced(m) => m.class(),
            Kind::Knn { .. } => "ClassificationKNN",
            Kind::Tree { .. } => "ClassificationTree",
            Kind::Svm { .. } => "ClassificationSVM",
            Kind::Nb { .. } | Kind::NbKernel(_) => "ClassificationNaiveBayes",
            Kind::Partitioned { .. } => "ClassificationPartitionedModel",
        }
    }
    /// False when an iterative solver in this model ended before its tolerance.
    pub(super) fn converged(&self) -> bool {
        use super::stats_models::ml::Model;
        match &self.kind {
            Kind::Svm { converged, .. } => *converged,
            Kind::Advanced(m) => match m.as_ref() {
                Model::Linear { converged, .. } => *converged,
                Model::Ecoc { learners, .. } => learners.iter().all(|c| c.converged()),
                _ => true,
            },
            Kind::Partitioned { trained, .. } => trained.iter().all(|c| c.converged()),
            _ => true,
        }
    }
    pub(super) fn bytes(&self) -> usize {
        let state = match &self.kind {
            Kind::Advanced(m) => m.bytes(),
            Kind::Knn { .. } => 16,
            Kind::NbKernel(d) => {
                (d.widths.iter().map(Vec::len).sum::<usize>()
                    + d.groups.iter().map(Vec::len).sum::<usize>()
                    + d.priors.len())
                    * 8
            }
            Kind::Nb {
                means,
                vars,
                priors,
            } => {
                (means.iter().map(Vec::len).sum::<usize>()
                    + vars.iter().map(Vec::len).sum::<usize>()
                    + priors.len())
                    * 8
            }
            Kind::Tree { nodes } => {
                nodes.len() * std::mem::size_of::<Node>()
                    + nodes.iter().map(|n| n.scores.len() * 8).sum::<usize>()
            }
            Kind::Svm { alpha, .. } => alpha.len() * 8,
            Kind::Partitioned {
                trained,
                test_indices,
            } => {
                trained.iter().map(|c| c.bytes()).sum::<usize>()
                    + test_indices.iter().map(|v| v.len() * 8).sum::<usize>()
            }
        };
        self.x.len() * 8
            + self.y.bytes()
            + (self.codes.len() + self.class_rows.len() + self.means.len() + self.scales.len()) * 8
            + self.names.iter().map(|s| s.len() + 24).sum::<usize>()
            + state
            + 512
    }
    pub(super) fn body(&self) -> String {
        format!(
            "  {} with properties:\n\n{:>23}: {}\n{:>23}: {}\n{:>23}: {}\n{:>23}: {}\n",
            self.class(),
            "NumObservations",
            self.x.rows(),
            "NumPredictors",
            self.x.cols(),
            "ClassNames",
            self.class_rows.len(),
            "ResponseName",
            self.response
        )
    }
}
pub(super) fn property_names(e: &Engine, c: &Classifier) -> Result<Value> {
    let mut names = vec![
        "ClassNames",
        "ResponseName",
        "PredictorNames",
        "NumObservations",
        "X",
        "Y",
    ];
    match &c.kind {
        Kind::Advanced(m) => names.extend(super::stats_models::ml::property_names(m)),
        Kind::Nb { .. } => names.extend(["DistributionNames", "DistributionParameters"]),
        Kind::NbKernel(_) => names.extend(["DistributionNames", "Kernel", "Width"]),
        Kind::Knn { .. } => names.extend(["NumNeighbors", "Distance", "DistanceWeight"]),
        Kind::Tree { .. } => names.extend([
            "NumNodes",
            "Children",
            "CutPoint",
            "CutPredictor",
            "NodeClass",
        ]),
        Kind::Svm { kernel, .. } => {
            names.extend(["Alpha", "Bias", "SupportVectors", "KernelParameters"]);
            if kernel.name == "linear" {
                names.push("Beta");
            }
        }
        Kind::Partitioned { .. } => names.push("KFold"),
    }
    cellstr(names.into_iter().map(String::from).collect(), e)
}
pub(super) fn property(e: &Engine, c: &Classifier, name: &str) -> Result<Value> {
    match name {
        "ClassNames" => return c.y.values(&c.class_rows, e),
        "ResponseName" => return Ok(Value::Text(c.response.clone())),
        "PredictorNames" => return cellstr(c.names.clone(), e),
        "NumObservations" => return Ok(Value::Matrix(Matrix::scalar(c.x.rows() as f64))),
        "X" => return Ok(Value::Matrix(c.x.clone())),
        "Y" => return c.y.values(&(0..c.y.len()).collect::<Vec<_>>(), e),
        _ => {}
    }
    match (&c.kind, name) {
        (Kind::Advanced(m), _) => super::stats_models::ml::property(e, m, name),
        (Kind::Nb { means, vars, .. }, "DistributionParameters") => {
            let mut cells = Vec::new();
            for j in 0..c.x.cols() {
                for k in 0..c.class_rows.len() {
                    cells.push(Arc::new(Array::Numeric(Matrix::from_column_vec(
                        2,
                        1,
                        vec![means[k][j], vars[k][j].sqrt()],
                    )?)));
                }
            }
            Ok(Value::Container(Array::Cell(CellArray::from_shared(
                c.class_rows.len(),
                c.x.cols(),
                cells,
                &e.cancel,
            )?)))
        }
        (Kind::Nb { .. }, "DistributionNames") => Ok(Value::Text("normal".into())),
        (Kind::NbKernel(_), "DistributionNames") => Ok(Value::Text("kernel".into())),
        (Kind::NbKernel(_), "Kernel") => Ok(Value::Text("normal".into())),
        (Kind::NbKernel(d), "Width") => {
            let classes = d.widths.len();
            Ok(Value::Matrix(Matrix::from_column_vec(
                classes,
                c.x.cols(),
                (0..c.x.cols())
                    .flat_map(|j| d.widths.iter().map(move |w| w[j]))
                    .collect(),
            )?))
        }
        (Kind::Knn { neighbors, .. }, "NumNeighbors") => {
            Ok(Value::Matrix(Matrix::scalar(*neighbors as f64)))
        }
        (Kind::Knn { metric, .. }, "Distance") => Ok(Value::Text(metric.name().into())),
        (Kind::Knn { weight, .. }, "DistanceWeight") => Ok(Value::Text(weight.name().into())),
        // One entry per node; a leaf has no cut.
        (Kind::Tree { nodes }, "CutPoint") => Ok(Value::Matrix(Matrix::from_column_vec(
            nodes.len(),
            1,
            nodes
                .iter()
                .map(|n| n.split.map_or(f64::NAN, |(_, t, _, _)| t))
                .collect(),
        )?)),
        (Kind::Tree { nodes }, "CutPredictor") => cellstr(
            nodes
                .iter()
                .map(|n| {
                    n.split
                        .map_or(String::new(), |(j, _, _, _)| c.names[j].clone())
                })
                .collect(),
            e,
        ),
        (Kind::Tree { nodes }, "NodeClass") => {
            let texts = c.y.texts(&c.class_rows);
            cellstr(
                nodes
                    .iter()
                    .map(|n| texts[best_class(&n.scores)].clone())
                    .collect(),
                e,
            )
        }
        (Kind::Tree { nodes }, "NumNodes") => Ok(Value::Matrix(Matrix::scalar(nodes.len() as f64))),
        (Kind::Tree { nodes }, "Children") => {
            let mut data = vec![0.; 2 * nodes.len()];
            for (i, n) in nodes.iter().enumerate() {
                if let Some((_, _, l, r)) = n.split {
                    data[i] = (l + 1) as f64;
                    data[i + nodes.len()] = (r + 1) as f64;
                }
            }
            Ok(Value::Matrix(Matrix::from_column_vec(
                nodes.len(),
                2,
                data,
            )?))
        }
        (
            Kind::Svm {
                alpha,
                bias,
                kernel,
                ..
            },
            _,
        ) => {
            let ids: Vec<_> = (0..alpha.len()).filter(|&i| alpha[i] > 0.).collect();
            match name {
                "Alpha" => Ok(Value::Matrix(Matrix::from_column_vec(
                    ids.len(),
                    1,
                    ids.iter().map(|&i| alpha[i]).collect(),
                )?)),
                "Bias" => Ok(Value::Matrix(Matrix::scalar(*bias))),
                "SupportVectors" => {
                    let mut data = Vec::with_capacity(ids.len() * c.x.cols());
                    for j in 0..c.x.cols() {
                        for &i in &ids {
                            data.push((c.x.data()[i + j * c.x.rows()] - c.means[j]) / c.scales[j]);
                        }
                    }
                    Ok(Value::Matrix(Matrix::from_column_vec(
                        ids.len(),
                        c.x.cols(),
                        data,
                    )?))
                }
                "KernelParameters" => {
                    let mut fields = vec!["Function".to_string(), "Scale".into()];
                    let function = if kernel.name == "rbf" {
                        "gaussian"
                    } else {
                        &kernel.name
                    };
                    let mut slots = vec![
                        Arc::new(Array::Character(CharacterRow::from_text(
                            function, &e.cancel,
                        )?)),
                        Arc::new(Array::Numeric(Matrix::scalar(kernel.scale))),
                    ];
                    if kernel.name == "polynomial" {
                        fields.push("Order".into());
                        slots.push(Arc::new(Array::Numeric(Matrix::scalar(
                            kernel.order as f64,
                        ))));
                    }
                    Ok(Value::Container(Array::Struct(
                        crate::StructArray::from_slots(1, 1, fields, slots, &e.cancel)?,
                    )))
                }
                "Beta" if kernel.name == "linear" => {
                    let data = (0..c.x.cols())
                        .map(|j| {
                            ids.iter()
                                .map(|&i| {
                                    alpha[i]
                                        * if c.codes[i] == 1 { 1. } else { -1. }
                                        * (c.x.data()[i + j * c.x.rows()] - c.means[j])
                                        / c.scales[j]
                                        / kernel.scale
                                })
                                .sum()
                        })
                        .collect();
                    Ok(Value::Matrix(Matrix::from_column_vec(c.x.cols(), 1, data)?))
                }
                _ => Err(format!("{}: unknown property '{name}'", c.class())),
            }
        }
        (Kind::Partitioned { trained, .. }, "KFold") => {
            Ok(Value::Matrix(Matrix::scalar(trained.len() as f64)))
        }
        _ => Err(format!("{}: unknown property '{name}'", c.class())),
    }
}

pub(super) fn take_rows(x: &Matrix, ids: &[usize]) -> Result<Matrix> {
    let mut data = Vec::with_capacity(Matrix::checked_len(ids.len(), x.cols())?);
    for j in 0..x.cols() {
        for &i in ids {
            data.push(x.data()[i + j * x.rows()]);
        }
    }
    Matrix::from_column_vec(ids.len(), x.cols(), data)
}
pub(super) fn predictor_matrix(
    e: &Engine,
    v: &Value,
    names: Option<&[String]>,
    operation: &str,
) -> Result<(Matrix, Vec<String>)> {
    if let Value::Container(Array::Table(t)) = v {
        let columns: Vec<_> = if let Some(names) = names {
            names
                .iter()
                .map(|n| {
                    t.names()
                        .iter()
                        .position(|s| s == n)
                        .ok_or_else(|| format!("{operation}: missing predictor '{n}'"))
                })
                .collect::<Result<_>>()?
        } else {
            (0..t.names().len()).collect()
        };
        let mut data = Vec::new();
        let mut out_names = Vec::new();
        for i in columns {
            e.check_cancel()?;
            let m = Value::from(t.column(i).clone())
                .matrix(&e.cancel)
                .map_err(|_| {
                    format!("{operation}: table predictors must be real numeric columns")
                })?;
            if m.cols() != 1 || matches!(t.column(i), Array::Character(_)) {
                return Err(format!(
                    "{operation}: table predictors must be real numeric single-column variables"
                ));
            }
            e.preflight_elements(Matrix::checked_len(t.height(), out_names.len() + 1)?)?;
            data.extend_from_slice(m.data());
            out_names.push(t.names()[i].clone());
        }
        Ok((
            Matrix::from_column_vec(t.height(), out_names.len(), data)?,
            out_names,
        ))
    } else {
        if v.is_character() || v.is_nd() {
            return Err(format!(
                "{operation}: predictors must be a real numeric matrix"
            ));
        }
        let x = v
            .clone()
            .matrix(&e.cancel)
            .map_err(|_| format!("{operation}: predictors must be a real numeric matrix"))?;
        let names = (1..=x.cols()).map(|j| format!("x{j}")).collect();
        Ok((x, names))
    }
}
fn query_row(c: &Classifier, x: &Matrix, r: usize) -> Vec<f64> {
    (0..x.cols())
        .map(|j| (x.data()[r + j * x.rows()] - c.means[j]) / c.scales[j])
        .collect()
}
/// One minus the cosine of the angle between two rows.
pub(super) fn cosine_distance(a: &[f64], b: &[f64]) -> f64 {
    let (mut dot, mut aa, mut bb) = (0., 0., 0.);
    for (a, b) in a.iter().zip(b) {
        dot += a * b;
        aa += a * a;
        bb += b * b;
    }
    (1. - dot / (aa.sqrt() * bb.sqrt())).clamp(0., 2.)
}
/// Index of the largest score; the first class wins a tie.
fn best_class(scores: &[f64]) -> usize {
    (0..scores.len())
        .max_by(|&a, &b| scores[a].total_cmp(&scores[b]).then_with(|| b.cmp(&a)))
        .unwrap_or(0)
}
fn distance(c: &Classifier, q: &[f64], i: usize, metric: Metric) -> f64 {
    if metric == Metric::Cosine {
        return cosine_distance(q, &query_row(c, &c.x, i));
    }
    let mut d = 0.;
    for (j, &qj) in q.iter().enumerate() {
        let z = (qj - (c.x.data()[i + j * c.x.rows()] - c.means[j]) / c.scales[j]).abs();
        d = match metric {
            Metric::Cityblock => d + z,
            Metric::Chebychev => d.max(z),
            _ => d + z * z,
        };
    }
    d
}
/// Posterior probabilities from logarithms of unnormalised ones.
fn normalized(l: Vec<f64>) -> Vec<f64> {
    let mx = l.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let sum: f64 = l.iter().map(|v| (v - mx).exp()).sum();
    l.into_iter().map(|v| (v - mx).exp() / sum).collect()
}
pub(super) fn predict_rows(e: &Engine, c: &Classifier, x: &Matrix) -> Result<(Vec<usize>, Matrix)> {
    let classes = c.class_rows.len();
    let len = Matrix::checked_len(x.rows(), classes)?;
    e.preflight_elements(len.saturating_add(c.x.rows() * 2))?;
    if x.cols() != c.x.cols() || x.data().iter().any(|v| !v.is_finite()) {
        return Err(
            "predict: Xnew must be finite with the same number of columns as the training data"
                .into(),
        );
    }
    if (x.rows() as u128) * (c.x.rows() as u128) * (x.cols() as u128) > 200_000_000 {
        return Err("predict: comparison work limit exceeded; predict in smaller batches".into());
    }
    if let Kind::Advanced(m) = &c.kind {
        let scores = super::stats_models::ml::scores(e, m, x)?;
        if scores.data().iter().any(|v| !v.is_finite()) {
            return Err("predict: numerical overflow in scores".into());
        }
        let chosen = (0..x.rows())
            .map(|r| {
                let best = (0..classes)
                    .max_by(|&a, &b| {
                        scores.data()[r + a * x.rows()]
                            .total_cmp(&scores.data()[r + b * x.rows()])
                            .then_with(|| b.cmp(&a))
                    })
                    .unwrap();
                c.class_rows[best]
            })
            .collect();
        return Ok((chosen, scores));
    }
    let mut chosen = Vec::with_capacity(x.rows());
    let mut scores = vec![0.; len];
    for r in 0..x.rows() {
        e.check_cancel()?;
        let q = query_row(c, x, r);
        let s = match &c.kind {
            Kind::Knn {
                neighbors,
                metric,
                weight,
            } => {
                if *metric == Metric::Cosine && q.iter().all(|&z| z == 0.) {
                    return Err(
                        "predict: Distance 'cosine' needs rows with at least one nonzero predictor"
                            .into(),
                    );
                }
                let mut d: Vec<_> = (0..c.x.rows())
                    .map(|i| (distance(c, &q, i, *metric), i))
                    .collect();
                let order =
                    |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
                if *neighbors < d.len() {
                    d.select_nth_unstable_by(*neighbors, order);
                    d.truncate(*neighbors);
                }
                // The Euclidean metrics are compared as squares.
                let square = matches!(metric, Metric::Euclidean | Metric::Minkowski);
                let nearest = d.iter().map(|d| d.0).fold(f64::INFINITY, f64::min);
                let mut s = vec![0.; classes];
                for &(d, i) in &d {
                    // Votes relative to the nearest neighbour cannot overflow.
                    // A distance of zero outweighs every other neighbour.
                    let ratio = if d == nearest { 1. } else { nearest / d };
                    s[c.codes[i]] += match (weight, square) {
                        (VoteWeight::Equal, _) => 1. / *neighbors as f64,
                        (VoteWeight::Inverse, true) => ratio.sqrt(),
                        (VoteWeight::Inverse, false) | (VoteWeight::SquaredInverse, true) => ratio,
                        (VoteWeight::SquaredInverse, false) => ratio * ratio,
                    };
                }
                if *weight != VoteWeight::Equal {
                    let total: f64 = s.iter().sum();
                    s.iter_mut().for_each(|v| *v /= total);
                }
                s
            }
            Kind::NbKernel(d) => {
                normalized((0..classes).map(|k| d.log_joint(&c.x, &q, k)).collect())
            }
            Kind::Nb {
                means,
                vars,
                priors,
            } => {
                let l: Vec<_> = (0..classes)
                    .map(|k| {
                        priors[k].ln()
                            + q.iter()
                                .enumerate()
                                .map(|(j, &z)| {
                                    -0.5 * ((z - means[k][j]).powi(2) / vars[k][j]
                                        + vars[k][j].ln()
                                        + std::f64::consts::TAU.ln())
                                })
                                .sum::<f64>()
                    })
                    .collect();
                normalized(l)
            }
            Kind::Tree { nodes } => {
                let mut i = 0;
                while let Some((j, t, l, r)) = nodes[i].split {
                    i = if q[j] <= t { l } else { r };
                }
                nodes[i].scores.clone()
            }
            Kind::Svm {
                alpha,
                bias,
                kernel,
                ..
            } => {
                let mut f = *bias;
                for (i, &a) in alpha.iter().enumerate() {
                    if a == 0. {
                        continue;
                    }
                    let k = kernel.value(&q, &query_row(c, &c.x, i));
                    f += a * if c.codes[i] == 1 { 1. } else { -1. } * k;
                }
                vec![-f, f]
            }
            Kind::Advanced(_) => unreachable!(),
            Kind::Partitioned { .. } => {
                return Err("predict: use kfoldPredict for a partitioned model".into());
            }
        };
        if s.iter().any(|v| !v.is_finite()) {
            return Err("predict: numerical overflow in scores".into());
        }
        chosen.push(c.class_rows[best_class(&s)]);
        for k in 0..classes {
            scores[r + k * x.rows()] = s[k];
        }
    }
    Ok((chosen, Matrix::from_column_vec(x.rows(), classes, scores)?))
}
pub(super) fn classifier_predict(
    e: &mut Engine,
    c: &Classifier,
    args: &[Value],
) -> Result<Vec<Value>> {
    let [input] = args else {
        return Err("predict: expected model and Xnew".into());
    };
    let (x, _) = predictor_matrix(e, input, Some(&c.names), "predict")?;
    let (chosen, scores) = predict_rows(e, c, &x)?;
    let mut outputs = vec![c.y.values(&chosen, e)?, Value::Matrix(scores.clone())];
    if let Kind::Advanced(m) = &c.kind
        && let super::stats_models::ml::Model::Ecoc { learners, .. } = m.as_ref()
    {
        // Score of the positive class of every binary learner.
        let mut binary = Vec::with_capacity(x.rows() * learners.len());
        for learner in learners {
            let (_, s) = predict_rows(e, learner, &x)?;
            binary.extend_from_slice(&s.data()[x.rows()..2 * x.rows()]);
        }
        outputs.push(Value::Matrix(Matrix::from_column_vec(
            x.rows(),
            learners.len(),
            binary,
        )?));
    }
    if matches!(&c.kind,Kind::Advanced(m) if matches!(m.as_ref(),super::stats_models::ml::Model::Discriminant(_)))
    {
        outputs.push(Value::Matrix(Matrix::from_column_vec(
            scores.rows(),
            scores.cols(),
            scores.data().iter().map(|s| 1. - s).collect(),
        )?));
    }
    Ok(outputs)
}
pub(super) fn resub_loss(e: &mut Engine, c: &Classifier, args: &[Value]) -> Result<Value> {
    super::stats_models::metrics::call(e, c, "resubLoss", args)
}

pub(super) fn crossval(e: &mut Engine, c: &Classifier, args: &[Value]) -> Result<Value> {
    if matches!(c.kind, Kind::Partitioned { .. }) {
        return Err("crossval: model is already partitioned".into());
    }
    let n = c.x.rows();
    let partition = super::stats_models::partition::for_crossval(e, n, c.codes.clone(), args)?;
    if partition.n != n {
        return Err("crossval: CVPartition NumObservations does not match training rows".into());
    }
    let folds = partition.tests.len();
    if folds > 1000 || folds.saturating_mul(c.x.len()) > 8_000_000 {
        return Err("crossval: retained fold workspace limit exceeded".into());
    }
    e.preflight_elements(folds.saturating_mul(c.bytes().div_ceil(8)))?;
    let tests = partition.tests.clone();
    let mut trained = Vec::new();
    let mut retained = c.bytes();
    for test in &tests {
        e.check_cancel()?;
        let mut is_test = vec![false; n];
        for &i in test {
            is_test[i] = true;
        }
        let train: Vec<_> = (0..n).filter(|&i| partition.resub || !is_test[i]).collect();
        let model = super::stats_models::classifiers::train(
            e,
            take_rows(&c.x, &train)?,
            c.y.subset(&train)?,
            c.names.clone(),
            c.response.clone(),
            c.options.clone(),
        )
        .map_err(|s| format!("crossval: fold fitting failed: {s}"))?;
        retained = retained.saturating_add(model.bytes());
        if retained > 128 * 1024 * 1024 {
            return Err("crossval: retained model workspace exceeds 128 MiB".into());
        }
        e.preflight_elements(retained.div_ceil(8))?;
        trained.push(Arc::new(model));
    }
    let mut model = c.clone();
    model.kind = Kind::Partitioned {
        trained,
        test_indices: tests,
    };
    e.classifier_new(model)
}
fn fold_predictions(e: &Engine, c: &Classifier) -> Result<(Vec<Option<usize>>, Matrix)> {
    let Kind::Partitioned {
        trained,
        test_indices,
    } = &c.kind
    else {
        return Err("kfoldPredict: expected a ClassificationPartitionedModel".into());
    };
    let n = c.x.rows();
    let classes = c.class_rows.len();
    e.preflight_elements(Matrix::checked_len(n, classes)?)?;
    let mut chosen = vec![None; n];
    let mut scores = vec![f64::NAN; n * classes];
    let class_map: BTreeMap<_, _> = c
        .class_rows
        .iter()
        .enumerate()
        .map(|(k, &i)| (c.y.key(i), k))
        .collect();
    for (model, test) in trained.iter().zip(test_indices) {
        let (pred, s) = predict_rows(e, model, &take_rows(&c.x, test)?)?;
        for (r, &i) in test.iter().enumerate() {
            let k = class_map[&model.y.key(pred[r])];
            chosen[i] = Some(c.class_rows[k]);
            for j in 0..classes {
                scores[i + j * n] = 0.;
            }
            for (j, &row) in model.class_rows.iter().enumerate() {
                scores[i + class_map[&model.y.key(row)] * n] = s.data()[r + j * test.len()];
            }
        }
    }
    Ok((chosen, Matrix::from_column_vec(n, classes, scores)?))
}
pub(super) fn kfold_predict(e: &Engine, c: &Classifier, args: &[Value]) -> Result<Vec<Value>> {
    if !args.is_empty() {
        return Err("kfoldPredict: expected one partitioned model".into());
    }
    let (chosen, scores) = fold_predictions(e, c)?;
    Ok(vec![
        c.y.optional_values(&chosen, e)?,
        Value::Matrix(scores),
    ])
}
pub(super) fn kfold_loss(e: &Engine, c: &Classifier, args: &[Value]) -> Result<Value> {
    let loss = super::stats_models::metrics::loss_name(e, args, "kfoldLoss")?;
    let (chosen, scores) = fold_predictions(e, c)?;
    if matches!(loss.as_str(), "classiferror" | "mincost") {
        let mut count = 0;
        let mut bad = 0;
        for (i, p) in chosen.iter().enumerate() {
            if let Some(p) = p {
                count += 1;
                bad += usize::from(c.codes[*p] != c.codes[i]);
            }
        }
        return Ok(Value::Matrix(Matrix::scalar(bad as f64 / count as f64)));
    }
    super::stats_models::metrics::evaluate(e, c, &scores, &c.y, "kfoldLoss", &loss)
}

/// Object state (`ObjState::Ext`): this family's handle on the object table.
impl crate::engine::objects::SharedObjectState for Classifier {
    fn class_name(&self) -> &'static str {
        Classifier::class(self)
    }
    fn bytes(&self) -> usize {
        Classifier::bytes(self)
    }
    fn property(
        &self,
        e: &crate::engine::Engine,
        name: &str,
    ) -> crate::Result<crate::engine::Value> {
        property(e, self, name)
    }
    fn method(&self) -> Option<crate::engine::objects::ObjExtMethod> {
        Some(classifier_method)
    }
    fn predict_outputs(&self) -> Option<crate::engine::objects::ObjExtPredict> {
        Some(classifier_predict_outputs)
    }
    fn assign(&self) -> Option<crate::engine::objects::ObjExtAssign> {
        Some(classifier_assign)
    }
    fn member(&self) -> Option<crate::engine::objects::ObjExtMember> {
        // Only a property that is made of further model objects needs the hook.
        let Kind::Advanced(m) = &self.kind else {
            return None;
        };
        matches!(m.as_ref(), super::stats_models::ml::Model::Ecoc { .. })
            .then_some(ecoc_member as crate::engine::objects::ObjExtMember)
    }
    fn body(&self, _e: &crate::engine::Engine) -> String {
        Classifier::body(self)
    }
}

fn classifier_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    _out: &mut crate::engine::Execution,
) -> Result<Option<Option<Value>>> {
    let Some(c) = crate::engine::objects::obj_ext_any::<Arc<Classifier>>(e, id).cloned() else {
        return Ok(None);
    };
    if name == "crossval" {
        return crossval(e, &c, rest).map(|v| Some(Some(v)));
    }
    if name == "predict" {
        return classifier_predict(e, &c, rest).map(|mut v| Some(Some(v.remove(0))));
    }
    if matches!(
        name,
        "loss" | "margin" | "edge" | "oobLoss" | "predictorImportance"
    ) {
        return super::stats_models::metrics::call(e, &c, name, rest).map(|v| Some(Some(v)));
    }
    if name == "resubLoss" {
        return resub_loss(e, &c, rest).map(|v| Some(Some(v)));
    }
    if name == "kfoldPredict" {
        return kfold_predict(e, &c, rest).map(|mut v| Some(Some(v.remove(0))));
    }
    if name == "kfoldLoss" {
        return kfold_loss(e, &c, rest).map(|v| Some(Some(v)));
    }
    if matches!(name, "properties" | "fieldnames") {
        return property_names(e, &c).map(|v| Some(Some(v)));
    }
    if !matches!(
        name,
        "class"
            | "isa"
            | "isobject"
            | "isstruct"
            | "iscell"
            | "isnumeric"
            | "ischar"
            | "islogical"
            | "isfloat"
            | "isequal"
            | "disp"
            | "display"
            | "length"
            | "size"
            | "isempty"
            | "numel"
            | "ndims"
    ) {
        return Err(format!("{name}: unsupported operation on {}", c.class()));
    }
    Ok(None)
}

/// `m.BinaryLearners` makes one model object per binary learner; every other
/// name is an ordinary property.
fn ecoc_member(
    e: &mut Engine,
    id: u64,
    name: &str,
    args: Option<&[crate::syntax::Expr]>,
    out: &mut crate::engine::Execution,
) -> Result<Value> {
    let c = crate::engine::objects::obj_ext_any::<Arc<Classifier>>(e, id)
        .cloned()
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    let value = match &c.kind {
        Kind::Advanced(m) if name == "BinaryLearners" => {
            let super::stats_models::ml::Model::Ecoc { learners, .. } = m.as_ref() else {
                return Err(format!("{}: unknown property '{name}'", c.class()));
            };
            let mut cells = Vec::with_capacity(learners.len());
            for learner in learners {
                let mut model = (**learner).clone();
                model.names = c.names.clone();
                cells.push(Arc::new(e.classifier_new(model)?.array(&e.cancel)?));
            }
            Value::Container(Array::Cell(CellArray::from_shared(
                cells.len(),
                1,
                cells,
                &e.cancel,
            )?))
        }
        _ => property(e, &c, name)?,
    };
    match args {
        Some(args) if !args.is_empty() => e.index_value(value, args, out),
        _ => Ok(value),
    }
}

fn classifier_predict_outputs(
    e: &mut Engine,
    _model: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
) -> Result<Option<Vec<Value>>> {
    let Some(c) = crate::engine::objects::obj_ext_any::<Arc<Classifier>>(e, id).cloned() else {
        return Ok(None);
    };
    if name == "kfoldPredict" {
        kfold_predict(e, &c, rest).map(Some)
    } else {
        classifier_predict(e, &c, rest).map(Some)
    }
}

fn classifier_assign(
    e: &mut Engine,
    id: u64,
    name: &str,
    _steps: &[crate::syntax::PathStep],
    _value: Array,
    _out: &mut crate::engine::Execution,
) -> Result<()> {
    let c = crate::engine::objects::obj_ext_any::<Arc<Classifier>>(e, id)
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    Err(format!("{} property '{name}' is read-only.", c.class()))
}

pub(super) trait ClassifierObjectsExt {
    fn classifier_new(&mut self, c: Classifier) -> Result<Value>;
}

impl ClassifierObjectsExt for Engine {
    fn classifier_new(&mut self, c: Classifier) -> Result<Value> {
        crate::engine::objects::obj_new_ext(self, Box::new(Arc::new(c)))
    }
}
