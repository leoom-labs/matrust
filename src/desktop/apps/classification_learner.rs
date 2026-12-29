//! Classifier comparison built from public fit/predict/partition contracts.
//! One script implements validation, plots and the all-data fit. The UI reads
//! its outputs; each queued model runs in the framework's cancellable Runner.
use super::{App, AppKind, Outputs, Request, Runner, Snapshot, field, short};
use crate::egui;
use crate::toolkits::{Action, AppStatus};
use matrust::Array;
use std::collections::VecDeque;
use std::time::Instant;

pub const MAX_MODELS: usize = 32;
pub const MAX_ROWS: usize = 10_000;
pub const MAX_PREDICTORS: usize = 64;
pub const MAX_CLASSES: usize = 32;

/// The function that holds all of the script's work and its helper names.
const RUN: &str = "classificationLearnerRun";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    FineTree,
    MediumTree,
    CoarseTree,
    LinearDiscriminant,
    QuadraticDiscriminant,
    GaussianBayes,
    KernelBayes,
    LinearSvm,
    QuadraticSvm,
    CubicSvm,
    GaussianSvm,
    FineKnn,
    MediumKnn,
    CosineKnn,
    WeightedKnn,
    BaggedTrees,
    BoostedTrees,
    Logistic,
    Linear,
}
impl Preset {
    pub const ALL: [Self; 19] = [
        Self::FineTree,
        Self::MediumTree,
        Self::CoarseTree,
        Self::LinearDiscriminant,
        Self::QuadraticDiscriminant,
        Self::GaussianBayes,
        Self::KernelBayes,
        Self::LinearSvm,
        Self::QuadraticSvm,
        Self::CubicSvm,
        Self::GaussianSvm,
        Self::FineKnn,
        Self::MediumKnn,
        Self::CosineKnn,
        Self::WeightedKnn,
        Self::BaggedTrees,
        Self::BoostedTrees,
        Self::Logistic,
        Self::Linear,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::FineTree => "Fine tree",
            Self::MediumTree => "Medium tree",
            Self::CoarseTree => "Coarse tree",
            Self::LinearDiscriminant => "Linear discriminant",
            Self::QuadraticDiscriminant => "Quadratic discriminant",
            Self::GaussianBayes => "Gaussian naive Bayes",
            Self::KernelBayes => "Kernel naive Bayes",
            Self::LinearSvm => "Linear SVM",
            Self::QuadraticSvm => "Quadratic SVM",
            Self::CubicSvm => "Cubic SVM",
            Self::GaussianSvm => "Gaussian SVM",
            Self::FineKnn => "Fine KNN",
            Self::MediumKnn => "Medium KNN",
            Self::CosineKnn => "Cosine KNN",
            Self::WeightedKnn => "Weighted KNN",
            Self::BaggedTrees => "Bagged trees",
            Self::BoostedTrees => "Boosted trees",
            Self::Logistic => "Linear logistic",
            Self::Linear => "Linear margin",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub preset: Preset,
    pub parameter: String,
    pub leaf: String,
    pub scale: String,
    pub rate: String,
}
impl Model {
    pub fn new(preset: Preset) -> Self {
        let parameter = match preset {
            Preset::FineTree => "100",
            Preset::MediumTree => "20",
            Preset::CoarseTree => "4",
            Preset::MediumKnn | Preset::CosineKnn | Preset::WeightedKnn => "10",
            Preset::BaggedTrees | Preset::BoostedTrees => "30",
            Preset::Logistic | Preset::Linear => "0.01",
            Preset::LinearDiscriminant => "0",
            _ => "1",
        };
        Self {
            preset,
            parameter: parameter.into(),
            leaf: "1".into(),
            scale: "auto".into(),
            rate: "0.1".into(),
        }
    }
    fn parameter_label(&self) -> &'static str {
        match self.preset {
            Preset::FineTree | Preset::MediumTree | Preset::CoarseTree => "Maximum splits",
            Preset::FineKnn | Preset::MediumKnn | Preset::CosineKnn | Preset::WeightedKnn => {
                "Neighbors"
            }
            Preset::BaggedTrees | Preset::BoostedTrees => "Learning cycles",
            Preset::Logistic | Preset::Linear => "Regularization (lambda)",
            Preset::LinearDiscriminant => "Covariance shrinkage (gamma)",
            _ => "Box constraint",
        }
    }
    fn has_parameter(&self) -> bool {
        !matches!(
            self.preset,
            Preset::QuadraticDiscriminant | Preset::GaussianBayes | Preset::KernelBayes
        )
    }
    /// Whether the kernel has a scale of its own to choose.
    fn has_scale(&self) -> bool {
        matches!(
            self.preset,
            Preset::QuadraticSvm | Preset::CubicSvm | Preset::GaussianSvm
        )
    }
    /// The call that fits this model. Every margin and linear learner goes
    /// through `fitcecoc`: it takes two classes and more, and gives one score
    /// per class in the order of the classes.
    pub fn fit(&self, x: &str, y: &str) -> Result<String, String> {
        use Preset::*;
        // Typed numeric controls still go through the real single-expression parser.
        let p = numeric(&self.parameter, self.parameter_label(), 0., 20_000., false)?;
        let integer = |max| numeric(&self.parameter, self.parameter_label(), 1., max, true);
        let svm = |kernel: &str| -> Result<String, String> {
            let scale = if !self.has_scale() {
                String::new()
            } else if self.scale.trim() == "auto" {
                ", 'KernelScale', 'auto'".into()
            } else {
                let scale = numeric(&self.scale, "Kernel scale", f64::MIN_POSITIVE, 1e10, false)
                    .map_err(|e| format!("{e}, or auto"))?;
                format!(", 'KernelScale', {scale}")
            };
            Ok(format!(
                "fitcecoc({x}, {y}, 'Learners', templateSVM('KernelFunction', {kernel}, 'BoxConstraint', {p}{scale}))"
            ))
        };
        let linear = |learner: &str| {
            format!(
                "fitcecoc({x}, {y}, 'Learners', templateLinear('Learner', '{learner}', 'Lambda', {p}))"
            )
        };
        Ok(match self.preset {
            FineTree | MediumTree | CoarseTree => format!(
                "fitctree({x}, {y}, 'MaxNumSplits', {}, 'MinLeafSize', {})",
                integer(20_000.)?,
                numeric(&self.leaf, "Minimum leaf size", 1., 10_000., true)?
            ),
            LinearDiscriminant => format!(
                "fitcdiscr({x}, {y}, 'DiscrimType', 'linear', 'Gamma', {})",
                numeric(&self.parameter, "Covariance shrinkage", 0., 1., false)?
            ),
            QuadraticDiscriminant => {
                format!("fitcdiscr({x}, {y}, 'DiscrimType', 'quadratic')")
            }
            GaussianBayes => format!("fitcnb({x}, {y}, 'DistributionNames', 'normal')"),
            KernelBayes => format!("fitcnb({x}, {y}, 'DistributionNames', 'kernel')"),
            LinearSvm => svm("'linear'")?,
            QuadraticSvm => svm("'polynomial', 'PolynomialOrder', 2")?,
            CubicSvm => svm("'polynomial', 'PolynomialOrder', 3")?,
            GaussianSvm => svm("'gaussian'")?,
            FineKnn | MediumKnn => {
                format!("fitcknn({x}, {y}, 'NumNeighbors', {})", integer(10_000.)?)
            }
            CosineKnn => format!(
                "fitcknn({x}, {y}, 'NumNeighbors', {}, 'Distance', 'cosine')",
                integer(10_000.)?
            ),
            WeightedKnn => format!(
                "fitcknn({x}, {y}, 'NumNeighbors', {}, 'DistanceWeight', 'squaredinverse')",
                integer(10_000.)?
            ),
            BaggedTrees | BoostedTrees => format!(
                "fitcensemble({x}, {y}, 'Method', {}, 'NumLearningCycles', {}, 'LearnRate', {}, 'Learners', templateTree('MaxNumSplits', {}, 'MinLeafSize', {}))",
                if self.preset == BaggedTrees {
                    "'Bag'"
                } else {
                    BOOST
                },
                integer(1000.)?,
                numeric(&self.rate, "Learning rate", f64::MIN_POSITIVE, 1., false)?,
                if self.preset == BaggedTrees { 100 } else { 1 },
                numeric(&self.leaf, "Minimum leaf size", 1., 10_000., true)?
            ),
            Logistic => linear("logistic"),
            Linear => linear("svm"),
        })
    }
    /// The same call for the reader. The boosting method follows from the
    /// number of classes, which is known once the model is trained.
    fn call(&self, classes: Option<usize>) -> Option<String> {
        let call = self.fit("X", "Y").ok()?;
        if !call.contains(BOOST) {
            return Some(call);
        }
        let method = match classes? {
            2 => "'AdaBoostM1'",
            _ => "'AdaBoostM2'",
        };
        Some(call.replace(BOOST, method))
    }
}

/// The variable of the script that holds the boosting method.
const BOOST: &str = "boostMethod";

fn numeric(text: &str, what: &str, min: f64, max: f64, integer: bool) -> Result<String, String> {
    let text = text.trim();
    super::single_expression(text).map_err(|e| format!("{what}: {e}"))?;
    let value: f64 = text
        .parse()
        .map_err(|_| format!("{what}: enter a number"))?;
    if !value.is_finite() || value < min || value > max || (integer && value.fract() != 0.) {
        // The smallest number stands for "above 0"; written out it has 300 zeros.
        let range = if min == f64::MIN_POSITIVE {
            format!("above 0, at most {max}")
        } else {
            format!("from {min} to {max}")
        };
        return Err(format!(
            "{what}: enter {} {range}",
            if integer { "an integer" } else { "a number" }
        ));
    }
    Ok(super::number(value))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validation {
    KFold,
    Holdout,
    Resubstitution,
}
impl Validation {
    pub fn label(self) -> &'static str {
        match self {
            Self::KFold => "K-fold cross-validation",
            Self::Holdout => "Holdout",
            Self::Resubstitution => "Resubstitution",
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub table: bool,
    pub x: String,
    pub y: String,
    pub response: String,
    pub predictors: Vec<String>,
    pub validation: Validation,
    pub folds: String,
    pub holdout: String,
    pub seed: String,
    pub standardize: bool,
    pub pca: bool,
    pub variance: String,
}
impl Default for Spec {
    fn default() -> Self {
        Self {
            table: false,
            x: "X".into(),
            y: "Y".into(),
            response: String::new(),
            predictors: Vec::new(),
            validation: Validation::KFold,
            folds: "5".into(),
            holdout: "25".into(),
            seed: "42".into(),
            standardize: false,
            pca: false,
            variance: "95".into(),
        }
    }
}
impl Spec {
    fn description(&self) -> String {
        match self.validation {
            Validation::KFold => format!("{} folds", self.folds),
            Validation::Holdout => format!("{}% holdout", self.holdout),
            Validation::Resubstitution => "Resubstitution".into(),
        }
    }
    /// The name of a predictor on an axis: its table variable, else its number.
    fn predictor(&self, index: usize) -> String {
        match self.predictors.get(index) {
            Some(name) if self.table => name.clone(),
            _ => format!("Predictor {}", index + 1),
        }
    }
    fn inputs(&self, ws: &Snapshot) -> Result<Vec<String>, String> {
        if self.table && self.x.is_empty() {
            return Err("Choose a workspace table".into());
        }
        let expressions: Vec<&str> = if self.table {
            vec![&self.x]
        } else {
            vec![&self.x, &self.y]
        };
        let mut names = Vec::new();
        for text in expressions {
            if text.len() > 4096 || text.trim().is_empty() {
                return Err("Choose data and response expressions (up to 4096 characters)".into());
            }
            super::single_expression(text)?;
            for name in super::optimize_app::identifiers(text) {
                if ws.contains(&name) && !names.contains(&name) {
                    if name == RUN {
                        return Err(
                            "This input name is reserved by the generated script; choose another variable"
                                .into(),
                        );
                    }
                    names.push(name);
                }
            }
        }
        Ok(names)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Models,
    Scatter,
    Confusion,
    Roc,
}
impl View {
    pub const ALL: [Self; 4] = [Self::Models, Self::Scatter, Self::Confusion, Self::Roc];
    pub fn label(self) -> &'static str {
        match self {
            Self::Models => "Models",
            Self::Scatter => "Scatter",
            Self::Confusion => "Confusion matrix",
            Self::Roc => "ROC",
        }
    }
}

#[derive(Clone)]
pub struct ResultView {
    pub accuracy: f64,
    pub cost: f64,
    pub dropped: usize,
    pub classes: Vec<String>,
    pub confusion: Vec<f64>,
    pub precision: Vec<f64>,
    pub recall: Vec<f64>,
    pub auc: Vec<f64>,
    pub roc: Vec<Vec<[f64; 2]>>,
    pub x: Vec<f64>,
    pub rows: usize,
    pub cols: usize,
    pub actual: Vec<f64>,
    pub predicted: Vec<f64>,
    /// The last warning of the fits.
    pub warning: Option<String>,
}
fn values(outputs: &Outputs, name: &str) -> Result<Vec<f64>, String> {
    outputs
        .get(name)
        .and_then(Array::as_numeric)
        .map(|m| m.data().to_vec())
        .ok_or_else(|| format!("Classification Learner: missing {name}"))
}
fn labels(array: &Array) -> Vec<String> {
    match array {
        Array::Numeric(m) => m.data().iter().map(|v| short(*v)).collect(),
        Array::Logical(m) => m.data().iter().map(|v| (*v != 0).to_string()).collect(),
        Array::Typed(m) => (0..m.len()).map(|i| short(m.real(i))).collect(),
        Array::Categorical(c) => (0..c.len()).map(|i| c.text(i).to_owned()).collect(),
        Array::Str(s) => s
            .data()
            .iter()
            .map(|v| v.as_ref().map_or(String::new(), |s| s.to_string()))
            .collect(),
        Array::Cell(c) => (0..c.len())
            .map(|i| {
                c.get_linear(i).map_or_else(
                    |_| "?".into(),
                    |a| match a.as_ref() {
                        Array::Character(c) => String::from_utf16_lossy(c.units()),
                        _ => "?".into(),
                    },
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}
/// The end of a message about a result that has a warning. Its text stands under
/// the results; the status line has no room for it.
const SAID: &str = " · with a warning";
fn said(result: &ResultView) -> &'static str {
    match result.warning {
        Some(_) => SAID,
        None => "",
    }
}
impl ResultView {
    pub fn from_outputs(outputs: &Outputs) -> Result<Self, String> {
        let scalar = |name| {
            values(outputs, name)?
                .first()
                .copied()
                .ok_or_else(|| format!("Empty {name}"))
        };
        let classes = labels(outputs.get("clClasses").ok_or("Missing class names")?);
        let roc_x = values(outputs, "clRocX")?;
        let roc_y = values(outputs, "clRocY")?;
        let roc_len = values(outputs, "clRocLen")?;
        let capacity = outputs["clRocX"].rows();
        let roc = roc_len
            .iter()
            .enumerate()
            .map(|(k, n)| {
                (0..*n as usize)
                    .map(|i| [roc_x[i + k * capacity], roc_y[i + k * capacity]])
                    .collect()
            })
            .collect();
        let x = outputs
            .get("clX")
            .and_then(Array::as_numeric)
            .ok_or("Missing predictors")?;
        Ok(Self {
            accuracy: scalar("clAccuracy")?,
            cost: scalar("clCost")?,
            dropped: scalar("clDropped")? as usize,
            classes,
            confusion: values(outputs, "clConfusion")?,
            precision: values(outputs, "clPrecision")?,
            recall: values(outputs, "clRecall")?,
            auc: values(outputs, "clAuc")?,
            roc,
            x: x.data().to_vec(),
            rows: x.rows(),
            cols: x.cols(),
            actual: values(outputs, "clY")?,
            predicted: values(outputs, "clPred")?,
            warning: super::run_warning(outputs, WARNING),
        })
    }
}
/// What a preview reads: the variable and the field of the function's third
/// output that it takes.
const PROBE: [(&str, &str); 16] = [
    ("clAccuracy", "Accuracy"),
    ("clCost", "Cost"),
    ("clDropped", "Dropped"),
    ("clClasses", "Classes"),
    ("clConfusion", "Confusion"),
    ("clPrecision", "Precision"),
    ("clRecall", "Recall"),
    ("clAuc", "AUC"),
    ("clRocX", "RocX"),
    ("clRocY", "RocY"),
    ("clRocLen", "RocLength"),
    ("clX", "X"),
    ("clY", "Y"),
    ("clPred", "Predicted"),
    ("clFoldId", "Fold"),
    ("clScores", "Scores"),
];
const WARNING: &str = "clWarning";
fn probe_names() -> Vec<String> {
    let names = PROBE.iter().map(|(name, _)| *name);
    names.chain([WARNING]).map(str::to_owned).collect()
}

#[derive(Clone)]
pub struct Row {
    pub model: Model,
    pub result: Option<ResultView>,
    pub error: Option<String>,
    pub seconds: Option<f64>,
    applied: Option<Spec>,
    fitted: Option<Model>,
    versions: Vec<(String, u64)>,
    /// Whether the data, the settings or the model changed since the training.
    outdated: bool,
}
impl Row {
    fn new(preset: Preset) -> Self {
        Self {
            model: Model::new(preset),
            result: None,
            error: None,
            seconds: None,
            applied: None,
            fitted: None,
            versions: Vec::new(),
            outdated: false,
        }
    }
    /// Whether the model was trained with other data, settings or options
    /// than the inputs show now.
    fn changed(&self, spec: &Spec, ws: &Snapshot) -> bool {
        self.applied.as_ref().is_some_and(|applied| {
            applied != spec
                || self.fitted.as_ref() != Some(&self.model)
                || self.versions.iter().any(|(n, v)| ws.version(n) != Some(*v))
        })
    }
    /// Whether the shown result came with a warning.
    fn warned(&self) -> bool {
        self.result.as_ref().is_some_and(|r| r.warning.is_some())
    }
    /// Whether the user stopped the last training; nothing went wrong then.
    fn stopped(&self) -> bool {
        self.error.as_deref() == Some(STOPPED)
    }
}
const STOPPED: &str = "Stopped";

pub struct ClassificationLearner {
    pub spec: Spec,
    pub models: Vec<Row>,
    pub selected: usize,
    pub preset: Preset,
    pub view: View,
    pub sort_accuracy: bool,
    pub row_percent: bool,
    pub axes: [usize; 2],
    pub model_name: String,
    pub predictions_name: String,
    pub export_predictions: bool,
    pub message: String,
    /// The result of the last Export or saved script, until the next training.
    note: Option<(String, AppStatus)>,
    /// The data expression of the other kind of input, matrix or table.
    other_x: String,
    pub(super) saving: bool,
    own: super::Exports,
    runner: Runner,
    queue: VecDeque<usize>,
    active: Option<(usize, Instant, Spec, Model)>,
    training_ws: Snapshot,
    training_spec: Spec,
    training_versions: Vec<(String, u64)>,
    serial: u64,
    pub stopped: bool,
}
impl Default for ClassificationLearner {
    fn default() -> Self {
        Self {
            spec: Spec::default(),
            models: Vec::new(),
            selected: 0,
            preset: Preset::MediumTree,
            view: View::Models,
            sort_accuracy: false,
            row_percent: false,
            axes: [0, 1],
            model_name: "trainedModel".into(),
            predictions_name: "validationPredictions".into(),
            export_predictions: false,
            message: String::new(),
            note: None,
            other_x: String::new(),
            saving: false,
            own: super::Exports::default(),
            runner: Runner::default(),
            queue: VecDeque::new(),
            active: None,
            training_ws: Snapshot::default(),
            training_spec: Spec::default(),
            training_versions: Vec::new(),
            serial: 0,
            stopped: false,
        }
    }
}

impl ClassificationLearner {
    pub fn add(&mut self, preset: Preset) {
        if self.models.len() < MAX_MODELS {
            self.models.push(Row::new(preset));
            self.selected = self.models.len() - 1;
        }
    }
    pub fn running(&self) -> bool {
        self.active.is_some() || !self.queue.is_empty() || self.runner.running()
    }
    pub fn train(&mut self, ws: &Snapshot, all: bool) {
        self.stop();
        self.stopped = false;
        self.message.clear();
        self.note = None;
        self.training_spec = self.spec.clone();
        self.training_versions = self
            .spec
            .inputs(ws)
            .unwrap_or_default()
            .into_iter()
            .map(|n| {
                let v = ws.version(&n).unwrap_or(0);
                (n, v)
            })
            .collect();
        let vars = ws
            .variables()
            .map(|(n, a)| (n.to_owned(), a.clone()))
            .collect();
        self.training_ws.sync(&vars);
        self.training_ws.set_folder(ws.folder.clone());
        self.runner.set_folder(ws.folder());
        self.queue = if all {
            (0..self.models.len()).collect()
        } else if self.selected < self.models.len() {
            VecDeque::from([self.selected])
        } else {
            VecDeque::new()
        };
    }
    pub fn stop(&mut self) {
        if let Some((index, _, _, _)) = self.active.take() {
            self.models[index].error = Some(STOPPED.into());
        }
        self.queue.clear();
        self.runner.stop();
        self.stopped = true;
    }
    /// Advance at most one model per frame; errors never discard earlier plots.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        self.runner.poll(ctx);
        if self.active.is_some()
            && let Some(result) = self.runner.result()
        {
            let parsed = result
                .as_ref()
                .map_err(Clone::clone)
                .and_then(ResultView::from_outputs);
            let (index, start, spec, model) = self.active.take().unwrap();
            let row = &mut self.models[index];
            row.seconds = Some(start.elapsed().as_secs_f64());
            match parsed {
                Ok(result) => {
                    self.message = format!(
                        "{}: {:.2}% accuracy · {} missing responses dropped",
                        model.preset.label(),
                        result.accuracy,
                        result.dropped
                    ) + said(&result);
                    row.result = Some(result);
                    row.error = None;
                    row.versions = self.training_versions.clone();
                    row.applied = Some(spec);
                    row.fitted = Some(model);
                }
                Err(error) => {
                    self.message = error.clone();
                    row.error = Some(error);
                }
            }
            self.runner.stop();
        }
        if self.active.is_none()
            && let Some(index) = self.queue.pop_front()
        {
            let spec = self.training_spec.clone();
            let model = self.models[index].model.clone();
            self.serial += 1;
            let request = preview_text(&spec, &model, &self.training_ws).and_then(|code| {
                let inputs = spec
                    .inputs(&self.training_ws)?
                    .into_iter()
                    .map(|name| {
                        self.training_ws
                            .get(&name)
                            .cloned()
                            .map(|a| (name, a))
                            .ok_or("Missing input".into())
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(Request {
                    key: self.serial,
                    inputs,
                    code,
                    outputs: probe_names(),
                })
            });
            match request {
                Ok(request) => {
                    self.models[index].error = None;
                    self.active = Some((index, Instant::now(), spec, model));
                    self.runner.submit(ctx, request);
                }
                Err(error) => {
                    self.message = error.clone();
                    self.models[index].error = Some(error);
                    ctx.request_repaint();
                }
            }
        }
    }
    pub fn status(&self) -> (String, AppStatus) {
        if self.active.is_some() || !self.queue.is_empty() {
            return (
                format!(
                    "Classification Learner: training · {} queued",
                    self.queue.len()
                ),
                AppStatus::Plain,
            );
        }
        if let Some(note) = &self.note {
            return note.clone();
        }
        let failed = self.models.iter().rev().filter(|r| !r.stopped());
        if let Some(error) = failed.filter_map(|r| r.error.as_ref()).next() {
            return (format!("Classification Learner: {error}"), AppStatus::Error);
        }
        if self.stopped {
            return ("Classification Learner: stopped".into(), AppStatus::Plain);
        }
        if !self.message.is_empty() {
            return (
                self.message.clone(),
                if self.message.contains(SAID) {
                    AppStatus::Plain
                } else {
                    AppStatus::Success
                },
            );
        }
        (
            if self.models.is_empty() {
                "Classification Learner: choose data and train a model".into()
            } else {
                "Classification Learner".into()
            },
            AppStatus::Plain,
        )
    }
    pub(super) fn set_saving(&mut self, saving: bool, message: String) {
        self.saving = saving;
        self.note = (!message.is_empty()).then_some((message, AppStatus::Plain));
    }
    /// What to do before there is a model to export. A request, not an error.
    fn request(&self, ws: &Snapshot) -> Option<&'static str> {
        let Some(row) = self.current() else {
            return Some("Add a model, then train it");
        };
        if row.applied.is_none() {
            return (row.error.is_none() || row.stopped()).then_some("Train the selected model");
        }
        if row.stopped() {
            return Some("Train the selected model again");
        }
        (row.error.is_none() && row.changed(&self.spec, ws))
            .then_some("Inputs changed. Train again before exporting")
    }
    fn current(&self) -> Option<&Row> {
        self.models.get(self.selected)
    }
    fn good(&self) -> Option<&ResultView> {
        self.current()?.result.as_ref()
    }
    pub fn names(&self, ws: &Snapshot, spec: &Spec) -> Result<Vec<String>, String> {
        let mut names = vec![self.model_name.trim().to_owned()];
        if self.export_predictions {
            names.push(self.predictions_name.trim().to_owned());
        }
        let inputs = spec.inputs(ws)?;
        for (i, name) in names.iter().enumerate() {
            super::single_expression(name)?;
            super::check_export_name(name)?;
            if !matrust::files::valid_name(name) || name == "end" || name == RUN {
                return Err(
                    "Choose output names distinct from the generated script variables".into(),
                );
            }
            if names[..i].contains(name) || inputs.contains(name) {
                return Err("Output names must differ and must not replace inputs".into());
            }
        }
        Ok(names)
    }
    pub fn export(&mut self, ws: &Snapshot) -> Option<Action> {
        let script = self.script(ws).ok()?;
        let names = self.exported(ws);
        let action = Action::ExportScript(super::all_or_nothing(&script, &names));
        self.note = Some((self.own.started(names, ws), AppStatus::Plain));
        Some(action)
    }
    pub fn generate(&self, ws: &Snapshot, time: u64) -> Option<Action> {
        self.script(ws).ok().map(|script| {
            Action::SaveAppScript(
                AppKind::ClassificationLearner,
                super::saved_script(AppKind::ClassificationLearner, time, &script),
            )
        })
    }
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Snapshot,
        busy: bool,
        action: &mut Option<Action>,
    ) {
        self.refresh(ui.ctx());
        if let Some((text, good)) = self.own.publish(ui, ws, busy)
            && let Some(note) = &mut self.note
            && note.0.starts_with(super::WRITING)
        {
            let status = if good {
                AppStatus::Success
            } else {
                AppStatus::Error
            };
            *note = (text, status);
        }
        for row in &mut self.models {
            row.outdated = row.changed(&self.spec, ws);
        }
        let ready = !busy && !self.saving && !self.running() && self.script(ws).is_ok();
        let mut click = None;
        super::three_areas(
            ui,
            AppKind::ClassificationLearner,
            "VALIDATION",
            |ui, area| match area {
                super::Area::Inputs => self.inputs_ui(ui, ws),
                super::Area::Main => self.main_ui(ui),
                super::Area::Output => {
                    super::result_block(ui, &self.results());
                    if let Some(warning) = self.good().and_then(|r| r.warning.as_ref()) {
                        super::warning_line(ui, warning);
                    }
                    ui.add_space(crate::tokens::S);
                    self.names_ui(ui, ws);
                    ui.add_space(crate::tokens::S);
                    click = super::output_buttons(ui, ready);
                }
            },
        );
        match click {
            Some(super::OutputClick::Export) => *action = self.export(ws),
            Some(super::OutputClick::Script) => *action = self.generate(ws, super::now()),
            None => {}
        }
    }
}

/// The script of Export and Generate script: one call that gives the outputs
/// the user chose, then the function that does the work.
pub fn script_text(
    spec: &Spec,
    model: &Model,
    ws: &Snapshot,
    name: &str,
    predictions: Option<&str>,
) -> Result<String, String> {
    let inputs = spec.inputs(ws)?;
    let mut output_names = vec![name];
    if let Some(predictions) = predictions {
        output_names.push(predictions);
    }
    for (i, output) in output_names.iter().enumerate() {
        super::single_expression(output)?;
        super::check_export_name(output)?;
        if !matrust::files::valid_name(output)
            || *output == "end"
            || *output == RUN
            || inputs.iter().any(|n| n.as_str() == *output)
            || output_names[..i].contains(output)
        {
            return Err(
                "Output names must be valid and distinct from inputs and script variables".into(),
            );
        }
    }
    let outputs = match predictions {
        Some(predictions) => format!("[{name}, {predictions}]"),
        None => name.to_owned(),
    };
    program(spec, model, ws, &outputs, "")
}

/// The script of the preview: the same function, whose third output holds the
/// validation results that the app shows.
pub fn preview_text(spec: &Spec, model: &Model, ws: &Snapshot) -> Result<String, String> {
    let reads: String = std::iter::once(format!("{WARNING} = lastwarn;\n"))
        .chain(
            PROBE
                .iter()
                .map(|(name, field)| format!("{name} = clResult.{field};\n")),
        )
        .collect();
    program(
        spec,
        model,
        ws,
        "[clModel, clPredictions, clResult]",
        &reads,
    )
}

/// The sole program builder. All validation work and the final all-data fit
/// are in one local function, so preview, export and saved scripts compute the
/// same and leave no helper names behind.
fn program(
    spec: &Spec,
    model: &Model,
    ws: &Snapshot,
    outputs: &str,
    after: &str,
) -> Result<String, String> {
    let seed = numeric(&spec.seed, "Seed", 0., u32::MAX as f64, true)?;
    let variance = if spec.pca {
        numeric(
            &spec.variance,
            "Explained variance (%)",
            f64::MIN_POSITIVE,
            100.,
            false,
        )?
    } else {
        "100".into()
    };
    let fit = model.fit("trainX", "y(trainRows)")?;
    let final_fit = model.fit("finalX", "labels")?;
    let (x, y) = if spec.table {
        let Some(Array::Table(table)) = ws.get(spec.x.trim()) else {
            return Err("Choose a workspace table".into());
        };
        if !table.names().contains(&spec.response) || spec.predictors.is_empty() {
            return Err("Choose a response and tick numeric predictors".into());
        }
        let mut columns = Vec::new();
        for col in &spec.predictors {
            super::single_expression(col)?;
            if !matrust::files::valid_name(col) || col == &spec.response {
                return Err(
                    "Predictors must be numeric variables distinct from the response".into(),
                );
            }
            let i = table.index_of(col).ok_or("Predictor no longer exists")?;
            if !numeric_array(table.column(i)) || table.column(i).cols() != 1 {
                return Err("Tick scalar numeric table variables".into());
            }
            columns.push(format!("{}.{}", spec.x.trim(), col));
        }
        super::single_expression(&spec.response)?;
        if !matrust::files::valid_name(&spec.response) {
            return Err("Invalid response variable".into());
        }
        (
            format!("[{}]", columns.join(" ")),
            format!("{}.{}", spec.x.trim(), spec.response),
        )
    } else {
        (
            format!("({})", spec.x.trim()),
            format!("({})", spec.y.trim()),
        )
    };
    // Known arrays get an early bound as well as the script's dynamic guard.
    if let Some(a) = ws.get(spec.x.trim())
        && (a.rows() > MAX_ROWS || (!spec.table && a.cols() > MAX_PREDICTORS))
    {
        return Err(format!(
            "Data limit: {MAX_ROWS} rows and {MAX_PREDICTORS} predictors"
        ));
    }
    let partition = match spec.validation {
        Validation::KFold => format!(
            "partition = cvpartition(y, 'KFold', {});",
            numeric(&spec.folds, "Folds", 2., 100., true)?
        ),
        Validation::Holdout => format!(
            "partition = cvpartition(y, 'Holdout', {} / 100);",
            numeric(&spec.holdout, "Holdout (%)", 0.01, 99.99, false)?
        ),
        Validation::Resubstitution => "partition = cvpartition(y, 'Resubstitution');".into(),
    };
    let mut out = format!(
        r#"% {}: {}
% Validation fits preprocessing on training rows only. Rows without a response
% are left out. Validation predictions have one entry per evaluated row.
{outputs} = {RUN}({x}, {y});
{after}
function [model, predictions, result] = {RUN}(X, labels)
assert(isnumeric(X) || islogical(X), 'Predictors must be numeric');
assert(ismatrix(X), 'Predictors must be a matrix');
assert(isvector(labels), 'Response must be a label vector');
labels = labels(:);
assert(size(X,1) == numel(labels), 'Predictor and response row counts must match');
assert(size(X,1) <= {MAX_ROWS} && size(X,2) <= {MAX_PREDICTORS} && size(X,2) > 0, 'Data exceeds app limits');
if isa(labels, 'logical')
    keep = true(size(labels));
else
    keep = ~ismissing(labels);
end
X = double(X(keep,:));
labels = labels(keep);
assert(all(isfinite(X(:))), 'Predictors must be finite');
groups = labels;
if isa(labels, 'string'), groups = cellstr(labels); end
[~, firstRows, y] = unique(groups);
classes = labels(firstRows);
y = double(y(:));
n = size(X,1);
c = numel(classes);
assert(c >= 2 && c <= {MAX_CLASSES}, 'Classification requires 2 to {MAX_CLASSES} classes');
{boost}rng({seed});
{partition}
predicted = NaN(n,1);
scores = NaN(n,c);
foldId = zeros(n,1);
for fold = 1:partition.NumTestSets
    trainRows = training(partition, fold);
    testRows = test(partition, fold);
    assert(numel(unique(y(trainRows))) == c, 'Every training fold must contain every class');
    trainX = X(trainRows,:);
    testX = X(testRows,:);
"#,
        model.preset.label(),
        spec.description(),
        boost = if fit.contains(BOOST) {
            format!("{BOOST} = 'AdaBoostM2';\nif c == 2, {BOOST} = 'AdaBoostM1'; end\n")
        } else {
            String::new()
        }
    );
    out += &preprocess(spec, "trainX", Some("testX"), &variance, "    ");
    out += &format!(
        r#"    fitted = {fit};
    [foldPredicted, foldScores] = predict(fitted, testX);
    predicted(testRows) = foldPredicted;
    scores(testRows,:) = foldScores;
    foldId(testRows) = fold;
end
evaluated = ~isnan(predicted);
truth = y(evaluated);
guess = predicted(evaluated);
wrong = sum(truth ~= guess);
accuracy = 100*(1 - wrong/numel(truth));
confusion = confusionmat(truth, guess, 'Order', (1:c)');
areas = NaN(c,1);
rocX = NaN(n+1,c);
rocY = NaN(n+1,c);
rocLength = zeros(c,1);
for k = 1:c
    if any(truth == k) && any(truth ~= k)
        [falseRate, trueRate, ~, areas(k)] = perfcurve(truth, scores(evaluated,k), k);
        rocLength(k) = numel(falseRate);
        rocX(1:rocLength(k),k) = falseRate;
        rocY(1:rocLength(k),k) = trueRate;
    end
end
% The final model uses every retained response, independently of validation.
finalX = X;
"#
    );
    out += &preprocess(spec, "finalX", None, &variance, "");
    if spec.standardize || spec.pca {
        out += &format!("final = {final_fit};\n");
        if !spec.standardize {
            out += "mu = zeros(1,size(X,2)); sigma = ones(1,size(X,2));\n";
        }
        if !spec.pca {
            out += "center = zeros(1,size(X,2)); coefficients = eye(size(X,2));\n";
        }
        let mut transform = "newX".to_owned();
        if spec.standardize {
            transform = format!("bsxfun(@rdivide, bsxfun(@minus, {transform}, mu), sigma)");
        }
        if spec.pca {
            transform = format!("bsxfun(@minus, {transform}, center)*coefficients");
        }
        out += &format!(
            r#"model.ClassificationModel = final;
model.PredictorMean = mu; model.PredictorScale = sigma;
model.PCACenter = center; model.PCACoefficients = coefficients;
model.predictFcn = @(newX) predict(final, {transform});
"#
        );
    } else {
        out += &format!("model = {final_fit};\n");
    }
    out += r#"predictions = classes(guess);
result.Accuracy = accuracy; result.Cost = wrong; result.Dropped = sum(~keep);
result.Classes = classes; result.Confusion = confusion;
result.Precision = diag(confusion)./sum(confusion,1)';
result.Recall = diag(confusion)./sum(confusion,2);
result.AUC = areas; result.RocX = rocX; result.RocY = rocY; result.RocLength = rocLength;
result.X = X; result.Y = y; result.Predicted = predicted;
result.Fold = foldId; result.Scores = scores;
% Confusion counts: rows are actual classes, columns are predictions.
figure; imagesc(confusion); xlabel('Predicted class'); ylabel('Actual class');
title(sprintf('Validation counts, accuracy %.2f %%', accuracy));
for i = 1:c
    for j = 1:c
        text(j, i, num2str(confusion(i,j)));
    end
end
figure; hold on;
for k = 1:c
    plot(rocX(1:rocLength(k),k), rocY(1:rocLength(k),k));
end
plot([0 1], [0 1], '--', 'Color', [0.5 0.5 0.5]);
xlabel('False positive rate'); ylabel('True positive rate'); title('One versus rest ROC'); hold off;
end
"#;
    Ok(out)
}
fn preprocess(
    spec: &Spec,
    train: &str,
    test: Option<&str>,
    variance: &str,
    indent: &str,
) -> String {
    let mut lines = Vec::new();
    let standard = |x: &str| format!("{x} = bsxfun(@rdivide, bsxfun(@minus, {x}, mu), sigma);");
    let project = |x: &str| format!("{x} = bsxfun(@minus, {x}, center)*coefficients;");
    if spec.standardize {
        lines.push(format!("mu = mean({train},1);"));
        lines.push(format!("sigma = std({train},0,1);"));
        lines.push("sigma(sigma == 0) = 1;".into());
        lines.extend(std::iter::once(train).chain(test).map(standard));
    }
    if spec.pca {
        lines.push(format!(
            "[coefficients, ~, ~, ~, explained, center] = pca({train});"
        ));
        lines.push(format!(
            "components = find(cumsum(explained) >= {variance}, 1);"
        ));
        lines.push("if isempty(components), components = size(coefficients,2); end".into());
        lines.push("coefficients = coefficients(:,1:components);".into());
        lines.extend(std::iter::once(train).chain(test).map(project));
    }
    lines
        .iter()
        .map(|line| format!("{indent}{line}\n"))
        .collect()
}
fn numeric_array(a: &Array) -> bool {
    matches!(a, Array::Numeric(_) | Array::Typed(_) | Array::Logical(_)) && !a.is_nd()
}

impl App for ClassificationLearner {
    fn kind(&self) -> AppKind {
        AppKind::ClassificationLearner
    }
    fn script(&self, ws: &Snapshot) -> Result<String, String> {
        if let Some(request) = self.request(ws) {
            return Err(request.into());
        }
        let row = self.current().ok_or("Add a model, then train it")?;
        let (Some(spec), Some(model), None) = (&row.applied, &row.fitted, &row.error) else {
            return Err("The selected model failed. Fix its inputs and train again".into());
        };
        let names = self.names(ws, spec)?;
        script_text(spec, model, ws, &names[0], names.get(1).map(String::as_str))
    }
    fn inputs(&self) -> Vec<String> {
        self.current()
            .map(|r| r.versions.iter().map(|(n, _)| n.clone()).collect())
            .unwrap_or_default()
    }
    fn execution_script(&self, ws: &Snapshot) -> Result<String, String> {
        self.script(ws)?;
        let row = self.current().ok_or("Add a model, then train it")?;
        let (Some(spec), Some(model)) = (&row.applied, &row.fitted) else {
            return Err("Train the selected model".into());
        };
        preview_text(spec, model, ws)
    }
    fn probe(&self, _ws: &Snapshot) -> (String, Vec<String>) {
        (String::new(), probe_names())
    }
    fn receive(&mut self, outputs: &Outputs) -> Result<(), String> {
        let result = ResultView::from_outputs(outputs)?;
        if let Some(row) = self.models.get_mut(self.selected) {
            row.result = Some(result);
        }
        Ok(())
    }
    fn inputs_ui(&mut self, ui: &mut egui::Ui, ws: &Snapshot) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.running() && !self.models.is_empty(),
                    egui::Button::new("Train selected"),
                )
                .clicked()
            {
                self.train(ws, false);
            }
            if ui
                .add_enabled(
                    !self.running() && !self.models.is_empty(),
                    egui::Button::new("Train all"),
                )
                .clicked()
            {
                self.train(ws, true);
            }
            if ui
                .add_enabled(self.running(), egui::Button::new("Stop"))
                .clicked()
            {
                self.stop();
            }
        });
        ui.add_space(crate::tokens::S);
        // Freeze editable controls while a batch is queued; Stop is always live.
        let editable = !self.running();
        ui.add_enabled_ui(editable, |ui| {
            let table = self.spec.table;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.spec.table, false, "Matrix");
                ui.selectable_value(&mut self.spec.table, true, "Table");
            });
            if table != self.spec.table {
                std::mem::swap(&mut self.spec.x, &mut self.other_x);
            }
            if self.spec.table {
                let old = self.spec.x.clone();
                let tables = super::curve_fitter::tables(ws);
                super::take_only(&mut self.spec.x, tables.iter().map(|(name, _)| name));
                field(ui, "Workspace table", |ui| {
                    egui::ComboBox::from_id_salt("cl_table")
                        .selected_text(super::table_choice(&self.spec.x, tables.is_empty()))
                        .show_ui(ui, |ui| {
                            for (n, _) in &tables {
                                ui.selectable_value(&mut self.spec.x, n.clone(), n);
                            }
                        });
                });
                if old != self.spec.x {
                    self.spec.predictors.clear();
                    self.spec.response.clear();
                }
                if let Some(Array::Table(table)) = ws.get(&self.spec.x) {
                    field(ui, "Response", |ui| {
                        egui::ComboBox::from_id_salt("cl_response")
                            .selected_text(super::choice(&self.spec.response))
                            .show_ui(ui, |ui| {
                                for n in table.names() {
                                    ui.selectable_value(&mut self.spec.response, n.clone(), n);
                                }
                            });
                    });
                    ui.label("Numeric predictors");
                    for (n, a) in table.names().iter().zip(table.columns()) {
                        if n == &self.spec.response {
                            self.spec.predictors.retain(|p| p != n);
                            continue;
                        }
                        if numeric_array(a) && a.cols() == 1 {
                            let mut chosen = self.spec.predictors.contains(n);
                            if ui.checkbox(&mut chosen, n).changed() {
                                if chosen {
                                    self.spec.predictors.push(n.clone());
                                } else {
                                    self.spec.predictors.retain(|p| p != n);
                                }
                            }
                        }
                    }
                }
            } else {
                expression_field(ui, "Predictor matrix X", &mut self.spec.x);
                expression_field(ui, "Response vector Y", &mut self.spec.y);
            }
            field(ui, "Validation", |ui| {
                egui::ComboBox::from_id_salt("cl_validation")
                    .selected_text(self.spec.validation.label())
                    .show_ui(ui, |ui| {
                        for v in [
                            Validation::KFold,
                            Validation::Holdout,
                            Validation::Resubstitution,
                        ] {
                            ui.selectable_value(&mut self.spec.validation, v, v.label());
                        }
                    });
            });
            match self.spec.validation {
                Validation::KFold => expression_field(ui, "Folds", &mut self.spec.folds),
                Validation::Holdout => expression_field(ui, "Holdout (%)", &mut self.spec.holdout),
                Validation::Resubstitution => {}
            }
            expression_field(ui, "Random seed", &mut self.spec.seed);
            ui.checkbox(&mut self.spec.standardize, "Standardize predictors");
            ui.checkbox(&mut self.spec.pca, "PCA within each training fold");
            if self.spec.pca {
                expression_field(ui, "Explained variance (%)", &mut self.spec.variance);
            }
            ui.add_space(crate::tokens::S);
            field(ui, "Model preset", |ui| {
                egui::ComboBox::from_id_salt("cl_preset")
                    .selected_text(self.preset.label())
                    .show_ui(ui, |ui| {
                        for p in Preset::ALL {
                            ui.selectable_value(&mut self.preset, p, p.label());
                        }
                    });
            });
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.models.len() < MAX_MODELS,
                        egui::Button::new("Add model"),
                    )
                    .clicked()
                {
                    self.add(self.preset);
                }
                if ui
                    .add_enabled(!self.models.is_empty(), egui::Button::new("Remove"))
                    .clicked()
                {
                    self.models.remove(self.selected.min(self.models.len() - 1));
                    self.selected = self.selected.min(self.models.len().saturating_sub(1));
                }
            });
            if let Some(row) = self.models.get_mut(self.selected) {
                ui.label(row.model.preset.label());
                if row.model.has_parameter() {
                    let label = row.model.parameter_label();
                    expression_field(ui, label, &mut row.model.parameter);
                }
                if matches!(
                    row.model.preset,
                    Preset::FineTree
                        | Preset::MediumTree
                        | Preset::CoarseTree
                        | Preset::BaggedTrees
                        | Preset::BoostedTrees
                ) {
                    expression_field(ui, "Minimum leaf size", &mut row.model.leaf);
                }
                if row.model.has_scale() {
                    expression_field(ui, "Kernel scale", &mut row.model.scale);
                }
                if row.model.preset == Preset::BoostedTrees {
                    expression_field(ui, "Learning rate", &mut row.model.rate);
                }
                super::expression_message(ui, row.model.fit("X", "Y").map(|_| ()));
            }
        });
    }
    fn main_caption(&self) -> &'static str {
        "VALIDATION"
    }
    fn main_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for v in View::ALL {
                if crate::tokens::tab(ui, self.view == v, v.label()).clicked() {
                    self.view = v;
                }
            }
        });
        ui.add_space(crate::tokens::S);
        if self.view == View::Models {
            ui.checkbox(&mut self.sort_accuracy, "Sort by accuracy");
            let mut order: Vec<usize> = (0..self.models.len()).collect();
            if self.sort_accuracy {
                order.sort_by(|a, b| {
                    self.models[*b]
                        .result
                        .as_ref()
                        .map_or(f64::NEG_INFINITY, |r| r.accuracy)
                        .total_cmp(
                            &self.models[*a]
                                .result
                                .as_ref()
                                .map_or(f64::NEG_INFINITY, |r| r.accuracy),
                        )
                });
            }
            let best = self
                .models
                .iter()
                .filter(|r| r.error.is_none())
                .filter_map(|r| r.result.as_ref().map(|r| r.accuracy))
                .max_by(f64::total_cmp);
            egui::Grid::new("cl_models")
                .striped(true)
                .spacing(egui::vec2(crate::tokens::S, crate::tokens::S))
                .show(ui, |ui| {
                    for title in ["Model", "Accuracy (%)", "Time (s)", "Status"] {
                        ui.label(title);
                    }
                    ui.end_row();
                    for i in order {
                        let row = &self.models[i];
                        let name = format!(
                            "{}{}",
                            row.model.preset.label(),
                            if row.error.is_none()
                                && row
                                    .result
                                    .as_ref()
                                    .is_some_and(|r| Some(r.accuracy) == best)
                            {
                                " · best"
                            } else {
                                ""
                            }
                        );
                        if ui.selectable_label(self.selected == i, name).clicked() {
                            self.selected = i;
                        }
                        ui.label(
                            row.result
                                .as_ref()
                                .map_or("—".into(), |r| format!("{:.2}", r.accuracy)),
                        );
                        ui.label(row.seconds.map_or("—".into(), short));
                        let active = self.active.as_ref().is_some_and(|a| a.0 == i);
                        ui.label(if active {
                            "Training"
                        } else if self.queue.contains(&i) {
                            "Queued"
                        } else if let Some(e) = &row.error {
                            e
                        } else if row.outdated {
                            "Out of date"
                        } else if row.warned() {
                            "Trained with a warning"
                        } else if row.result.is_some() {
                            "Trained"
                        } else {
                            "Ready"
                        });
                        ui.end_row();
                    }
                });
            if self.models.is_empty() {
                crate::tokens::helper(ui, "Add a preset in Inputs, then train selected models.");
            }
            return;
        }
        if self.good().is_none() {
            crate::tokens::helper(ui, "Train a model to view its validation results.");
            return;
        }
        if self.current().is_some_and(|r| r.error.is_some()) {
            crate::tokens::helper(ui, "Showing the last successful result.");
        }
        let height = ui.available_height().max(120.);
        let p = crate::tokens::palette(ui.ctx());
        match self.view {
            View::Scatter => {
                let row = &self.models[self.selected];
                let Some(r) = &row.result else { return };
                let name = |j: usize| {
                    row.applied
                        .as_ref()
                        .map_or_else(|| format!("Predictor {}", j + 1), |spec| spec.predictor(j))
                };
                for (axis, label) in ["Horizontal", "Vertical"].into_iter().enumerate() {
                    self.axes[axis] = self.axes[axis].min(r.cols.saturating_sub(1));
                    egui::ComboBox::from_id_salt(("cl_axis", axis))
                        .selected_text(format!("{label}: {}", name(self.axes[axis])))
                        .show_ui(ui, |ui| {
                            for j in 0..r.cols {
                                ui.selectable_value(&mut self.axes[axis], j, name(j));
                            }
                        });
                }
                let bad: Vec<usize> = (0..r.rows)
                    .filter(|i| r.predicted[*i].is_finite() && r.actual[*i] != r.predicted[*i])
                    .collect();
                scatter_legend(ui, &r.classes, !bad.is_empty());
                let at = |i: usize| self.axes.map(|axis| r.x[i + axis * r.rows]);
                chart(
                    "cl_scatter",
                    ui.available_height().max(80.),
                    &name(self.axes[0]),
                    &name(self.axes[1]),
                )
                .show(ui, |plot| {
                    for k in 0..r.classes.len() {
                        let points: Vec<_> = (0..r.rows)
                            .filter(|i| r.actual[*i] == (k + 1) as f64)
                            .take(5000)
                            .map(at)
                            .collect();
                        plot.points(
                            egui_plot::Points::new(&r.classes[k], points)
                                .radius(MARKER)
                                .shape(marker(k))
                                .color(crate::response_plot::series_color(k)),
                        );
                    }
                    plot.points(
                        egui_plot::Points::new(
                            MISCLASSIFIED,
                            bad.iter().copied().map(at).collect::<Vec<_>>(),
                        )
                        .shape(egui_plot::MarkerShape::Cross)
                        .color(p.text)
                        .radius(CROSS),
                    );
                });
            }
            View::Confusion => {
                ui.checkbox(&mut self.row_percent, "Row-normalized (%)");
                let r = self.good().unwrap();
                let n = r.classes.len();
                egui::Grid::new("cl_confusion")
                    .spacing(egui::vec2(crate::tokens::S, crate::tokens::S))
                    .show(ui, |ui| {
                        ui.label("Actual / predicted");
                        for name in &r.classes {
                            ui.label(name);
                        }
                        ui.end_row();
                        for i in 0..n {
                            ui.label(&r.classes[i]);
                            let sum = (0..n).map(|j| r.confusion[i + j * n]).sum::<f64>();
                            for j in 0..n {
                                let count = r.confusion[i + j * n];
                                let value = if self.row_percent {
                                    if sum > 0. {
                                        100. * count / sum
                                    } else {
                                        f64::NAN
                                    }
                                } else {
                                    count
                                };
                                let tint = if sum > 0. { (count / sum) as f32 } else { 0. };
                                egui::Frame::new()
                                    .fill(p.surface_sunken.lerp_to_gamma(p.accent_fill, tint * 0.6))
                                    .inner_margin(crate::tokens::S)
                                    .show(ui, |ui| {
                                        ui.label(short(value));
                                    });
                            }
                            ui.end_row();
                        }
                    });
            }
            View::Roc => {
                let r = self.good().unwrap();
                let legend = super::ChartLegend::new(ui, "cl_curves");
                let chart_shown = chart(
                    "cl_roc",
                    height,
                    "False positive rate",
                    "True positive rate",
                )
                .legend(legend.place())
                .show(ui, |plot| {
                    let name = |k: usize| format!("{} · AUC {}", r.classes[k], short(r.auc[k]));
                    let colour = crate::response_plot::series_color;
                    legend.list(
                        plot,
                        std::iter::once(("Chance".to_owned(), p.text_muted))
                            .chain((0..r.roc.len()).map(|k| (name(k), colour(k)))),
                    );
                    // A guess at random: as many false alarms as hits.
                    plot.line(
                        egui_plot::Line::new("Chance", vec![[0., 0.], [1., 1.]])
                            .color(p.text_muted)
                            .width(1.)
                            .style(egui_plot::LineStyle::dashed_dense())
                            .allow_hover(false),
                    );
                    for (k, curve) in r.roc.iter().enumerate() {
                        plot.line(
                            egui_plot::Line::new(name(k), curve.clone())
                                .color(colour(k))
                                // The colours start again after the last one.
                                .style(if k < matrust::plot::COLORS.len() {
                                    egui_plot::LineStyle::Solid
                                } else {
                                    egui_plot::LineStyle::dashed_dense()
                                }),
                        );
                    }
                });
                legend.settle(ui, &chart_shown.transform);
            }
            View::Models => {}
        }
    }
    fn results(&self) -> Vec<(&'static str, String)> {
        let Some(r) = self.good() else {
            return vec![("Selected model", "No trained model".into())];
        };
        let row = self.current().unwrap();
        vec![
            (
                "Selected model",
                row.fitted
                    .as_ref()
                    .unwrap_or(&row.model)
                    .preset
                    .label()
                    .into(),
            ),
            ("Accuracy", format!("{:.2}%", r.accuracy)),
            ("Misclassification cost", short(r.cost)),
            (
                "Validation",
                row.applied
                    .as_ref()
                    .map_or_else(|| "—".into(), Spec::description),
            ),
            ("Missing responses dropped", r.dropped.to_string()),
        ]
    }
    fn names_ui(&mut self, ui: &mut egui::Ui, ws: &Snapshot) {
        if let Some(r) = self.good() {
            ui.label("Class · precision · recall");
            for (k, name) in r.classes.iter().enumerate() {
                ui.label(format!(
                    "{name} · {} · {}",
                    short(r.precision[k]),
                    short(r.recall[k])
                ));
            }
        }
        if let Some(row) = self.current() {
            let model = row.fitted.as_ref().unwrap_or(&row.model);
            if let Some(call) = model.call(row.result.as_ref().map(|r| r.classes.len())) {
                crate::tokens::helper(ui, call);
            }
            if let Some(spec) = &row.applied {
                let pca = if spec.pca {
                    format!("PCA {}%", spec.variance)
                } else {
                    "no PCA".into()
                };
                let standard = if spec.standardize {
                    "standardized"
                } else {
                    "not standardized"
                };
                crate::tokens::helper(ui, format!("Seed {} · {standard} · {pca}", spec.seed));
            }
        }
        ui.add_space(crate::tokens::S);
        super::name_field(ui, "Model name", &mut self.model_name, ws);
        ui.checkbox(
            &mut self.export_predictions,
            "Export validation predictions",
        );
        if self.export_predictions {
            super::name_field(ui, "Predictions name", &mut self.predictions_name, ws);
        }
        match self.request(ws) {
            Some(request) => {
                crate::tokens::helper(ui, request);
            }
            None => super::expression_message(ui, self.script(ws).map(|_| ())),
        }
    }
    fn exported(&self, ws: &Snapshot) -> Vec<String> {
        self.current()
            .and_then(|r| r.applied.as_ref())
            .and_then(|s| self.names(ws, s).ok())
            .unwrap_or_default()
    }
    fn summary(&self) -> Option<String> {
        self.good().map(|r| {
            format!(
                "{:.2}% accuracy · {} missing responses dropped",
                r.accuracy, r.dropped
            ) + said(r)
        })
    }
}
fn expression_field(ui: &mut egui::Ui, label: &str, text: &mut String) {
    field(ui, label, |ui| {
        ui.add(
            crate::tokens::input(egui::TextEdit::singleline(text).char_limit(4096))
                .desired_width(ui.available_width()),
        );
        super::expression_message(ui, super::single_expression(text));
    });
}
fn chart<'a>(id: &str, height: f32, x: &str, y: &str) -> egui_plot::Plot<'a> {
    crate::response_plot::new_plot(id.to_owned())
        .height(height)
        .allow_scroll(false)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_boxed_zoom(false)
        .show_background(false)
        // The steps of this data are often just below the usual 60 points, and
        // then one single number is left on the axis.
        .custom_x_axes(vec![
            egui_plot::AxisHints::new_x().label_spacing(44.0..=44.0),
        ])
        .x_axis_label(x)
        .y_axis_label(y)
}
const MISCLASSIFIED: &str = "Misclassified";
/// The size of a class marker, and of the cross over a misclassified point.
const MARKER: f32 = 3.;
const CROSS: f32 = 6.;

/// Shape of class `i`. Five shapes and seven colours give every class of the
/// limit its own pair; the cross stays free for misclassified points.
fn marker(i: usize) -> egui_plot::MarkerShape {
    use egui_plot::MarkerShape;
    [
        MarkerShape::Circle,
        MarkerShape::Square,
        MarkerShape::Diamond,
        MarkerShape::Up,
        MarkerShape::Down,
    ][i % 5]
}

/// The legend of the scatter plot, above it: the points reach every corner.
/// It shows the markers as the plot draws them.
fn scatter_legend(ui: &mut egui::Ui, classes: &[String], bad: bool) {
    let p = crate::tokens::palette(ui.ctx());
    let entries = classes
        .iter()
        .enumerate()
        .map(|(k, name)| {
            let color = crate::response_plot::series_color(k);
            (name.as_str(), marker(k), color, MARKER)
        })
        .chain(bad.then_some((MISCLASSIFIED, egui_plot::MarkerShape::Cross, p.text, CROSS)));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(crate::tokens::L, 0.);
        for (name, shape, color, radius) in entries {
            let text = ui.painter().layout_no_wrap(
                name.to_owned(),
                egui::FontId::proportional(crate::tokens::BODY),
                p.text,
            );
            let picture = egui::vec2(12., crate::tokens::ROW);
            let size = egui::vec2(picture.x + crate::tokens::XS + text.size().x, picture.y);
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
            let center = egui::Rect::from_min_size(rect.min, picture).center();
            draw_marker(ui.painter(), center, shape, color, radius);
            let at = egui::pos2(
                rect.right() - text.size().x,
                rect.center().y - text.size().y / 2.,
            );
            ui.painter().galley(at, text, p.text);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, name));
        }
    });
}

/// One marker with the outline that egui_plot gives it.
fn draw_marker(
    painter: &egui::Painter,
    center: egui::Pos2,
    shape: egui_plot::MarkerShape,
    color: egui::Color32,
    radius: f32,
) {
    use egui_plot::MarkerShape;
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let wide = 0.5 * 3_f32.sqrt();
    let corners: &[[f32; 2]] = match shape {
        MarkerShape::Square => &[[-half, half], [-half, -half], [half, -half], [half, half]],
        MarkerShape::Diamond => &[[0., 1.], [-1., 0.], [0., -1.], [1., 0.]],
        MarkerShape::Up => &[[0., -1.], [wide, 0.5], [-wide, 0.5]],
        MarkerShape::Down => &[[0., 1.], [-wide, -0.5], [wide, -0.5]],
        MarkerShape::Cross => {
            let stroke = egui::Stroke::new(radius / 5., color);
            let (a, b) = (egui::vec2(half, half), egui::vec2(half, -half));
            for d in [a * radius, b * radius] {
                painter.line_segment([center - d, center + d], stroke);
            }
            return;
        }
        _ => {
            painter.circle_filled(center, radius, color);
            return;
        }
    };
    let points = corners
        .iter()
        .map(|[x, y]| center + radius * egui::vec2(*x, *y))
        .collect();
    painter.add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}
