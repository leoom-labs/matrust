//! App framework (docs/steps/apps.md). Every app is a tab of the Apps window
//! (its own native window in the separate layout) with three labelled areas:
//! INPUTS | main view | OUTPUT. One function builds the app's script: the app
//! runs that text privately (followed by read-only probe lines that fetch what
//! its view draws), Export runs the same text in the workspace and Generate
//! script saves it under a header. The UI only calls engine builtins.
use crate::theme::ThemedScrollArea;
use crate::toolkits::{Action, AppStatus};
use eframe::egui;
use matrust::{
    Array,
    engine::app_launchers::{Launch, Requests},
};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

#[path = "app_designer.rs"]
pub(crate) mod app_designer;
#[path = "basic_fitting.rs"]
pub(crate) mod basic_fitting;
#[path = "ber_analysis.rs"]
pub(crate) mod ber_analysis;
#[path = "camera_calibrator.rs"]
pub(crate) mod camera_calibrator;
#[path = "classification_learner.rs"]
pub(crate) mod classification_learner;
#[path = "color_thresholder.rs"]
pub(crate) mod color_thresholder;
#[path = "comparison_tool.rs"]
pub(crate) mod comparison_tool;
#[path = "control_system_designer.rs"]
pub(crate) mod control_system_designer;
#[path = "curve_fitter.rs"]
pub(crate) mod curve_fitter;
#[path = "data_cleaner.rs"]
pub(crate) mod data_cleaner;
#[path = "data_statistics.rs"]
pub(crate) mod data_statistics;
#[path = "dicom_browser.rs"]
pub(crate) mod dicom_browser;
#[path = "distribution_explorer.rs"]
pub(crate) mod distribution_explorer;
#[path = "distribution_fitter.rs"]
pub(crate) mod distribution_fitter;
#[path = "econometric_modeler.rs"]
pub(crate) mod econometric_modeler;
#[path = "filter_visualizer.rs"]
pub(crate) mod filter_visualizer;
#[path = "fuzzy_designer.rs"]
pub(crate) mod fuzzy_designer;
#[path = "image_batch_processor.rs"]
pub(crate) mod image_batch_processor;
#[path = "image_region_analyzer.rs"]
pub(crate) mod image_region_analyzer;
#[path = "image_segmenter.rs"]
pub(crate) mod image_segmenter;
#[path = "image_viewer.rs"]
pub(crate) mod image_viewer;
#[path = "import_tool.rs"]
pub(crate) mod import_tool;
#[path = "linear_system_analyzer.rs"]
pub(crate) mod linear_system_analyzer;
#[path = "model_reducer.rs"]
pub(crate) mod model_reducer;
#[path = "mpc_designer.rs"]
pub(crate) mod mpc_designer;
#[path = "multires_analyzer.rs"]
pub(crate) mod multires_analyzer;
#[path = "neural_net_apps.rs"]
pub(crate) mod neural_net_apps;
#[path = "optimize_app.rs"]
pub(crate) mod optimize_app;
#[path = "pde_modeler.rs"]
pub(crate) mod pde_modeler;
#[path = "pid_tuner.rs"]
pub(crate) mod pid_tuner;
#[path = "point_names.rs"]
mod point_names;
#[path = "profiler_app.rs"]
pub(crate) mod profiler_app;
#[path = "registration_estimator.rs"]
pub(crate) mod registration_estimator;
#[path = "regression_learner.rs"]
pub(crate) mod regression_learner;
#[path = "signal_analyzer.rs"]
pub(crate) mod signal_analyzer;
#[path = "solve_ode_app.rs"]
pub(crate) mod solve_ode_app;
#[path = "spline_tool.rs"]
pub(crate) mod spline_tool;
#[path = "system_identification.rs"]
pub(crate) mod system_identification;
pub(crate) mod video_viewer;
#[path = "volume_viewer.rs"]
pub(crate) mod volume_viewer;
#[path = "wave_plots.rs"]
pub(crate) mod wave_plots;
#[path = "waveform_generator.rs"]
pub(crate) mod waveform_generator;
#[path = "wavelet_denoiser.rs"]
pub(crate) mod wavelet_denoiser;
#[path = "wavelet_tf_analyzer.rs"]
pub(crate) mod wavelet_tf_analyzer;
#[path = "window_designer.rs"]
pub(crate) mod window_designer;

/// Apply each window's final request after any figure reveal in the same job.
pub(super) fn receive_launches(
    workspace: &mut crate::Workspace,
    requests: Requests,
    mut profiler_viewer: Option<matrust::Result<Array>>,
) {
    use matrust::session::ToolTab;
    let Requests {
        launches,
        mut image,
    } = requests;
    for launch in launches {
        match launch {
            Launch::App(ToolTab::ComparisonTool) => workspace.receive_comparison_tool(),
            Launch::App(ToolTab::VideoViewer) => workspace.receive_video_viewer(),
            Launch::App(ToolTab::DicomBrowser) => dicom_browser::receive_open(workspace),
            Launch::App(ToolTab::MpcDesigner) => mpc_designer::receive_open(workspace),
            Launch::App(ToolTab::FuzzyLogicDesigner) => fuzzy_designer::receive_open(workspace),
            Launch::App(ToolTab::RegistrationEstimator) => {
                registration_estimator::receive_open(workspace)
            }
            Launch::App(ToolTab::CameraCalibrator) => camera_calibrator::receive_open(workspace),
            Launch::App(ToolTab::VolumeViewer) => volume_viewer::receive_open(workspace),
            Launch::App(ToolTab::AppDesigner) => app_designer::receive_open(workspace),
            Launch::App(ToolTab::PdeModeler) => pde_modeler::receive_open(workspace),
            Launch::App(ToolTab::Profiler) => {
                if let Some(info) = profiler_viewer.take() {
                    profiler_app::receive_viewer(workspace, info);
                }
            }
            _ if workspace.worker.cancel.load(Ordering::Relaxed) => {}
            Launch::AppsHome => {
                workspace.toolkits.deselect_tool();
                workspace.apps_home = true;
                workspace.layout.toolstrip = matrust::session::ToolstripTab::Apps;
            }
            Launch::App(ToolTab::ImageViewer) => {
                if let Some(image) = image.take() {
                    image_viewer::open_call(&mut workspace.toolkits.apps.image, image);
                }
                workspace.open_app(crate::toolkits::Tool::App(AppKind::ImageViewer));
            }
            Launch::RandomSamples | Launch::App(ToolTab::DistributionExplorer) => {
                workspace.toolkits.apps.explorer.app.mode = if launch == Launch::RandomSamples {
                    distribution_explorer::Mode::Samples
                } else {
                    distribution_explorer::Mode::Explore
                };
                workspace.open_app(crate::toolkits::Tool::App(AppKind::DistributionExplorer));
            }
            Launch::App(tab) => {
                if let Some(kind) = AppKind::from_tab(tab) {
                    workspace.open_app(crate::toolkits::Tool::App(kind));
                }
            }
        }
    }
}

/// The batch-1 apps. Only built apps reach the toolstrip, menus and the Apps
/// home; the others are listed so sessions and plans can name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppKind {
    CurveFitter,
    SignalAnalyzer,
    ImportTool,
    PidTuner,
    ControlSystemDesigner,
    LinearSystemAnalyzer,
    DistributionFitter,
    DistributionExplorer,
    DataCleaner,
    Optimize,
    SolveOde,
    BasicFitting,
    DataStatistics,
    WindowDesigner,
    SplineTool,
    ClassificationLearner,
    RegressionLearner,
    ImageSegmenter,
    ImageRegionAnalyzer,
    ColorThresholder,
    ImageViewer,
    VideoViewer,
    ImageBatchProcessor,
    ModelReducer,
    SystemIdentification,
    FilterVisualizer,
    WaveletDenoiser,
    MultiresAnalyzer,
    WaveletTfAnalyzer,
    ComparisonTool,
    Profiler,
    NeuralNetFitting,
    NeuralNetPatternRecognition,
    NeuralNetClustering,
    NeuralNetTimeSeries,
    FuzzyLogicDesigner,
    BitErrorRateAnalysis,
    WirelessWaveformGenerator,
    EconometricModeler,
    MpcDesigner,
    DicomBrowser,
    RegistrationEstimator,
    CameraCalibrator,
    VolumeViewer,
    AppDesigner,
    PdeModeler,
}
impl AppKind {
    pub const ALL: [Self; 46] = [
        Self::CurveFitter,
        Self::SignalAnalyzer,
        Self::ImportTool,
        Self::PidTuner,
        Self::ControlSystemDesigner,
        Self::LinearSystemAnalyzer,
        Self::DistributionFitter,
        Self::DistributionExplorer,
        Self::DataCleaner,
        Self::Optimize,
        Self::SolveOde,
        Self::BasicFitting,
        Self::DataStatistics,
        Self::WindowDesigner,
        Self::SplineTool,
        Self::ClassificationLearner,
        Self::RegressionLearner,
        Self::ImageSegmenter,
        Self::ImageRegionAnalyzer,
        Self::ColorThresholder,
        Self::ImageViewer,
        Self::VideoViewer,
        Self::ImageBatchProcessor,
        Self::ModelReducer,
        Self::SystemIdentification,
        Self::FilterVisualizer,
        Self::WaveletDenoiser,
        Self::MultiresAnalyzer,
        Self::WaveletTfAnalyzer,
        Self::ComparisonTool,
        Self::Profiler,
        Self::NeuralNetFitting,
        Self::NeuralNetPatternRecognition,
        Self::NeuralNetClustering,
        Self::NeuralNetTimeSeries,
        Self::FuzzyLogicDesigner,
        Self::BitErrorRateAnalysis,
        Self::WirelessWaveformGenerator,
        Self::EconometricModeler,
        Self::MpcDesigner,
        Self::DicomBrowser,
        Self::RegistrationEstimator,
        Self::CameraCalibrator,
        Self::VolumeViewer,
        Self::AppDesigner,
        Self::PdeModeler,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::ComparisonTool => "Comparison Tool",
            Self::ColorThresholder => "Color Thresholder",
            Self::BasicFitting => "Basic Fitting",
            Self::CurveFitter => "Curve Fitter",
            Self::SignalAnalyzer => "Signal Analyzer",
            Self::ImportTool => "Import Tool",
            Self::PidTuner => "PID Tuner",
            Self::ControlSystemDesigner => "Control System Designer",
            Self::LinearSystemAnalyzer => "Linear System Analyzer",
            Self::DistributionFitter => "Distribution Fitter",
            Self::DistributionExplorer => "Probability Distributions",
            Self::DataCleaner => "Data Cleaner",
            Self::Optimize => "Optimize",
            Self::SolveOde => "Solve ODE",
            Self::DataStatistics => "Data Statistics",
            Self::ImageViewer => "Image Viewer",
            Self::VideoViewer => "Video Viewer",
            Self::RegressionLearner => "Regression Learner",
            Self::WindowDesigner => "Window Designer",
            Self::SplineTool => "Spline Tool",
            Self::ClassificationLearner => "Classification Learner",
            Self::ImageSegmenter => "Image Segmenter",
            Self::ImageRegionAnalyzer => "Image Region Analyzer",
            Self::ImageBatchProcessor => "Image Batch Processor",
            Self::ModelReducer => "Model Reducer",
            Self::SystemIdentification => "System Identification",
            Self::FilterVisualizer => "Filter Visualization",
            Self::WaveletDenoiser => "Wavelet Signal Denoiser",
            Self::MultiresAnalyzer => "Signal Multiresolution Analyzer",
            Self::WaveletTfAnalyzer => "Wavelet Time-Frequency Analyzer",
            Self::Profiler => "Profiler",
            Self::NeuralNetFitting => "Neural Net Fitting",
            Self::NeuralNetPatternRecognition => "Neural Net Pattern Recognition",
            Self::NeuralNetClustering => "Neural Net Clustering",
            Self::NeuralNetTimeSeries => "Neural Net Time Series",
            Self::FuzzyLogicDesigner => "Fuzzy Logic Designer",
            Self::BitErrorRateAnalysis => "Bit Error Rate Analysis",
            Self::WirelessWaveformGenerator => "Wireless Waveform Generator",
            Self::EconometricModeler => "Econometric Modeler",
            Self::MpcDesigner => "MPC Designer",
            Self::DicomBrowser => "DICOM Browser",
            Self::RegistrationEstimator => "Registration Estimator",
            Self::CameraCalibrator => "Camera Calibrator",
            Self::VolumeViewer => "Volume Viewer",
            Self::AppDesigner => "App Designer",
            Self::PdeModeler => "PDE Modeler",
        }
    }
    /// One line for the Apps home.
    pub fn detail(self) -> &'static str {
        match self {
            Self::DicomBrowser => "Scan image series, inspect frames and export DICOM volumes.",
            Self::RegistrationEstimator => {
                "Align a moving image with a fixed image and compare registration runs."
            }
            Self::VolumeViewer => {
                "Render workspace and DICOM volumes and explore orthogonal slices."
            }
            Self::AppDesigner => {
                "Build graphical MATLAB apps on a grid canvas and write component callbacks."
            }
            Self::PdeModeler => {
                "Solve 2-D elliptic, parabolic, hyperbolic and eigenvalue PDEs on drawn domains."
            }
            Self::CameraCalibrator => {
                "Calibrate camera intrinsics, extrinsics and lens distortion from checkerboard images."
            }
            Self::MpcDesigner => {
                "Configure predictive controllers, signal roles, weights and constraints."
            }
            Self::EconometricModeler => {
                "Prepare time series and retain reproducible stationarity and dependence diagnostics."
            }
            Self::BitErrorRateAnalysis => {
                "Compare theoretical and simulated error rates with reproducible datasets."
            }
            Self::WirelessWaveformGenerator => {
                "Build, impair and inspect seeded wireless waveforms."
            }
            Self::ComparisonTool => "Compare text, MAT variables and files in folders.",
            Self::Profiler => "Inspect function calls, timings and source line costs.",
            Self::FuzzyLogicDesigner => {
                "Build fuzzy systems and inspect rules, memberships and surfaces."
            }
            Self::NeuralNetFitting => "Train a shallow network to predict numeric responses.",
            Self::NeuralNetPatternRecognition => "Train a shallow network to recognize classes.",
            Self::NeuralNetClustering => "Group samples with a self-organizing map.",
            Self::NeuralNetTimeSeries => "Train delay networks and predict future responses.",
            Self::ClassificationLearner => {
                "Train and compare classifiers with reproducible validation."
            }
            Self::ColorThresholder => "Select image pixels with colour channel ranges.",
            Self::VideoViewer => "Play and inspect video files and workspace sequences.",
            Self::ImageViewer => {
                "Inspect pixels, crop images, adjust contrast and measure distances."
            }
            Self::RegressionLearner => "Compare regression models with reproducible validation.",
            Self::BasicFitting => "Fit polynomials and interpolants to plotted lines.",
            Self::CurveFitter => "Fit curves and surfaces to workspace data.",
            Self::SignalAnalyzer => "Explore signals in time and frequency.",
            Self::ImportTool => "Read text and spreadsheet files into variables.",
            Self::PidTuner => "Tune P, I, PI, PD and PID controllers for a plant model.",
            Self::ControlSystemDesigner => {
                "Shape a compensator on root locus, Bode and Nichols editors."
            }
            Self::LinearSystemAnalyzer => {
                "Compare time and frequency responses of LTI models side by side."
            }
            Self::DistributionFitter => "Fit probability distributions to data and compare them.",
            Self::DistributionExplorer => "Explore pdf and cdf shapes and draw random samples.",
            Self::DataStatistics => "Summarize plotted lines and workspace vectors.",
            Self::SplineTool => "Construct, smooth and compare splines from workspace data.",
            Self::WindowDesigner => {
                "Compare spectral windows and measure their frequency responses."
            }
            Self::DataCleaner => {
                "Fill or remove missing values and outliers, smooth, normalize and retime tables."
            }
            Self::Optimize => {
                "Minimize functions, solve equations and fit models with the solvers."
            }
            Self::SolveOde => "Solve initial value problems y' = f(t, y) and plot the solution.",
            Self::ImageSegmenter => {
                "Build a binary mask of an image from threshold, region and morphology steps."
            }
            Self::ImageRegionAnalyzer => {
                "Measure, sort and filter the connected regions of a binary image."
            }
            Self::ImageBatchProcessor => {
                "Run one image function over every file of a folder and collect the results."
            }
            Self::ModelReducer => {
                "Reduce the order of an LTI model and compare it with the original."
            }
            Self::SystemIdentification => {
                "Estimate and validate dynamic models from measured input and output data."
            }
            Self::FilterVisualizer => {
                "Compare magnitude, phase, delay, time responses and pole-zero plots of filters."
            }
            Self::WaveletDenoiser => {
                "Remove noise from a signal with wavelet thresholds and compare the results."
            }
            Self::MultiresAnalyzer => {
                "Split a signal into wavelet, EMD, VMD or EWT components and rebuild it."
            }
            Self::WaveletTfAnalyzer => {
                "Scalograms with cwt or wsst, and region reconstruction with the inverse."
            }
        }
    }
    /// Apps with a UI.
    pub fn is_built(self) -> bool {
        matches!(
            self,
            Self::BasicFitting
                | Self::CurveFitter
                | Self::SignalAnalyzer
                | Self::ImportTool
                | Self::PidTuner
                | Self::ControlSystemDesigner
                | Self::LinearSystemAnalyzer
                | Self::DistributionFitter
                | Self::DistributionExplorer
                | Self::DataCleaner
                | Self::Optimize
                | Self::SolveOde
                | Self::DataStatistics
                | Self::WindowDesigner
                | Self::SplineTool
                | Self::ClassificationLearner
                | Self::RegressionLearner
                | Self::ImageSegmenter
                | Self::ImageRegionAnalyzer
                | Self::ColorThresholder
                | Self::VideoViewer
                | Self::ImageViewer
                | Self::ImageBatchProcessor
                | Self::ModelReducer
                | Self::SystemIdentification
                | Self::FilterVisualizer
                | Self::WaveletDenoiser
                | Self::MultiresAnalyzer
                | Self::WaveletTfAnalyzer
                | Self::ComparisonTool
                | Self::Profiler
                | Self::NeuralNetFitting
                | Self::NeuralNetPatternRecognition
                | Self::NeuralNetClustering
                | Self::NeuralNetTimeSeries
                | Self::FuzzyLogicDesigner
                | Self::BitErrorRateAnalysis
                | Self::WirelessWaveformGenerator
                | Self::EconometricModeler
                | Self::MpcDesigner
                | Self::DicomBrowser
                | Self::RegistrationEstimator
                | Self::CameraCalibrator
                | Self::VolumeViewer
                | Self::AppDesigner
                | Self::PdeModeler
        )
    }
    pub fn built() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|kind| kind.is_built())
    }
    pub fn tab(self) -> matrust::session::ToolTab {
        use matrust::session::ToolTab;
        match self {
            Self::ComparisonTool => ToolTab::ComparisonTool,
            Self::ColorThresholder => ToolTab::ColorThresholder,
            Self::BasicFitting => ToolTab::BasicFitting,
            Self::CurveFitter => ToolTab::CurveFitter,
            Self::SignalAnalyzer => ToolTab::SignalAnalyzer,
            Self::ImportTool => ToolTab::ImportTool,
            Self::PidTuner => ToolTab::PidTuner,
            Self::ControlSystemDesigner => ToolTab::ControlSystemDesigner,
            Self::LinearSystemAnalyzer => ToolTab::LinearSystemAnalyzer,
            Self::DistributionFitter => ToolTab::DistributionFitter,
            Self::DistributionExplorer => ToolTab::DistributionExplorer,
            Self::DataCleaner => ToolTab::DataCleaner,
            Self::Optimize => ToolTab::Optimize,
            Self::SolveOde => ToolTab::SolveOde,
            Self::DataStatistics => ToolTab::DataStatistics,
            Self::ImageViewer => ToolTab::ImageViewer,
            Self::VideoViewer => ToolTab::VideoViewer,
            Self::RegressionLearner => ToolTab::RegressionLearner,
            Self::WindowDesigner => ToolTab::WindowDesigner,
            Self::SplineTool => ToolTab::SplineTool,
            Self::ClassificationLearner => ToolTab::ClassificationLearner,
            Self::ImageSegmenter => ToolTab::ImageSegmenter,
            Self::ImageRegionAnalyzer => ToolTab::ImageRegionAnalyzer,
            Self::ImageBatchProcessor => ToolTab::ImageBatchProcessor,
            Self::ModelReducer => ToolTab::ModelReducer,
            Self::SystemIdentification => ToolTab::SystemIdentification,
            Self::FilterVisualizer => ToolTab::FilterVisualizer,
            Self::WaveletDenoiser => ToolTab::WaveletDenoiser,
            Self::MultiresAnalyzer => ToolTab::MultiresAnalyzer,
            Self::WaveletTfAnalyzer => ToolTab::WaveletTfAnalyzer,
            Self::Profiler => ToolTab::Profiler,
            Self::NeuralNetFitting => ToolTab::NeuralNetFitting,
            Self::NeuralNetPatternRecognition => ToolTab::NeuralNetPatternRecognition,
            Self::NeuralNetClustering => ToolTab::NeuralNetClustering,
            Self::NeuralNetTimeSeries => ToolTab::NeuralNetTimeSeries,
            Self::FuzzyLogicDesigner => ToolTab::FuzzyLogicDesigner,
            Self::BitErrorRateAnalysis => ToolTab::BitErrorRateAnalysis,
            Self::WirelessWaveformGenerator => ToolTab::WirelessWaveformGenerator,
            Self::EconometricModeler => ToolTab::EconometricModeler,
            Self::MpcDesigner => ToolTab::MpcDesigner,
            Self::DicomBrowser => ToolTab::DicomBrowser,
            Self::RegistrationEstimator => ToolTab::RegistrationEstimator,
            Self::CameraCalibrator => ToolTab::CameraCalibrator,
            Self::VolumeViewer => ToolTab::VolumeViewer,
            Self::AppDesigner => ToolTab::AppDesigner,
            Self::PdeModeler => ToolTab::PdeModeler,
        }
    }
    pub fn from_tab(tab: matrust::session::ToolTab) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.tab() == tab)
    }
    /// Suggested file name of a generated script.
    #[cfg_attr(test, allow(dead_code))]
    fn script_file(self) -> &'static str {
        match self {
            Self::ComparisonTool => "comparison.m",
            Self::ColorThresholder => "createMask.m",
            Self::BasicFitting => "basic_fitting.m",
            Self::CurveFitter => "curve_fit.m",
            Self::SignalAnalyzer => "signal_analysis.m",
            Self::ImportTool => "import_data.m",
            Self::PidTuner => "pid_tuning.m",
            Self::ControlSystemDesigner => "control_design.m",
            Self::LinearSystemAnalyzer => "linear_system_analysis.m",
            Self::DistributionFitter => "distribution_fit.m",
            Self::DistributionExplorer => "probability_distributions.m",
            Self::DataCleaner => "data_cleaning.m",
            Self::Optimize => "optimization.m",
            Self::SolveOde => "solve_ode.m",
            Self::DataStatistics => "data_statistics.m",
            Self::ImageViewer => "image_viewer.m",
            Self::VideoViewer => "video_viewer.m",
            Self::RegressionLearner => "regression_learner.m",
            Self::WindowDesigner => "window_design.m",
            Self::SplineTool => "spline_tool.m",
            Self::ClassificationLearner => "classification_learner.m",
            Self::ImageSegmenter => "segment_image.m",
            Self::ImageRegionAnalyzer => "image_regions.m",
            Self::ImageBatchProcessor => "batch_process_images.m",
            Self::ModelReducer => "model_reduction.m",
            Self::SystemIdentification => "system_identification.m",
            Self::FilterVisualizer => "filter_visualization.m",
            Self::WaveletDenoiser => "wavelet_denoise.m",
            Self::MultiresAnalyzer => "multiresolution_analysis.m",
            Self::WaveletTfAnalyzer => "wavelet_time_frequency.m",
            Self::Profiler => "profile_code.m",
            Self::NeuralNetFitting => "neural_fitting.m",
            Self::NeuralNetPatternRecognition => "neural_pattern.m",
            Self::NeuralNetClustering => "neural_clustering.m",
            Self::NeuralNetTimeSeries => "neural_time_series.m",
            Self::FuzzyLogicDesigner => "fuzzy_design.m",
            Self::BitErrorRateAnalysis => "ber_analysis.m",
            Self::WirelessWaveformGenerator => "wireless_waveform.m",
            Self::EconometricModeler => "econometric_modeler.m",
            Self::MpcDesigner => "mpc_designer.m",
            Self::DicomBrowser => "dicom_browser.m",
            Self::RegistrationEstimator => "register_images.m",
            Self::CameraCalibrator => "camera_calibrator.m",
            Self::VolumeViewer => "volume_viewer.m",
            Self::AppDesigner => "app1.m",
            Self::PdeModeler => "pde_modeler.m",
        }
    }
}

// ---------------------------------------------------------------------------
// Private runs

/// Values a run leaves, by name.
pub type Outputs = BTreeMap<String, Array>;

/// One private run: the inputs become workspace variables of a fresh Engine,
/// `code` runs, and `outputs` are read back.
pub struct Request {
    pub key: u64,
    pub inputs: Vec<(String, Array)>,
    pub code: String,
    pub outputs: Vec<String>,
}

/// Runs `request` in `engine`; the error is the engine's own message.
pub fn run(engine: &mut matrust::Engine, request: Request) -> Result<Outputs, String> {
    for (name, array) in request.inputs {
        engine.insert_array(&name, array)?;
    }
    engine.execute(&request.code)?;
    request
        .outputs
        .into_iter()
        .map(|name| match engine.array(&name) {
            Some(array) => Ok((name, array)),
            None => Err(format!("The app's script did not create {name}")),
        })
        .collect()
}

/// A private script task that may also prepare a UI-independent view model.
pub(crate) type RunnerTask =
    Box<dyn FnOnce(&mut matrust::Engine) -> Result<Outputs, String> + Send>;

struct Pending {
    /// Still the job for the current request; a retired job's result,
    /// cancelled or not, is dropped even if its key is asked for again.
    current: bool,
    cancel: Arc<AtomicBool>,
    receive: mpsc::Receiver<Result<Outputs, String>>,
    thread: std::thread::JoinHandle<()>,
}

/// Computes off the UI thread with a private Engine, like the Filter
/// Designer preview: one job at a time, a new key cancels the running job
/// and starts when it has stopped, and a finished job repaints.
#[derive(Default)]
pub struct Runner {
    key: Option<u64>,
    queued: Option<RunnerTask>,
    pending: Option<Pending>,
    result: Option<Result<Outputs, String>>,
    /// Folder the run's Engine starts in (its function files are found);
    /// None keeps the process folder.
    folder: Option<PathBuf>,
    /// How long the window may rest while a job runs; None is 50 ms. For an
    /// app that draws at times of its own anyway.
    pub(crate) rest: Option<std::time::Duration>,
}
impl Runner {
    /// The folder later runs start in.
    pub fn set_folder(&mut self, folder: Option<&std::path::Path>) {
        if self.folder.as_deref() != folder {
            self.stop();
            self.folder = folder.map(std::path::Path::to_path_buf);
        }
    }
    /// Asks for `request`'s result. The current key keeps its run or result.
    pub fn submit(&mut self, ctx: &egui::Context, request: Request) {
        if self.key == Some(request.key) {
            self.poll(ctx);
            return;
        }
        let key = request.key;
        self.submit_task(ctx, key, Box::new(move |engine| run(engine, request)));
    }
    /// Same scheduling, cancellation and stale-result rules as script requests.
    pub(crate) fn submit_task(&mut self, ctx: &egui::Context, key: u64, task: RunnerTask) {
        if self.key != Some(key) {
            self.retire();
            self.key = Some(key);
            self.result = None;
            self.queued = Some(task);
        }
        self.poll(ctx);
    }
    /// Collects a finished job and starts the queued one.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.thread.is_finished())
        {
            let pending = self.pending.take().unwrap();
            if pending.current {
                self.result = Some(
                    pending
                        .receive
                        .try_recv()
                        .unwrap_or_else(|_| Err("The app's worker stopped".into())),
                );
            }
            let _ = pending.thread.join();
        }
        if self.pending.is_none()
            && let Some(request) = self.queued.take()
        {
            let mut engine = matrust::Engine::with_limits(matrust::engine::Limits::local());
            if let Some(folder) = &self.folder {
                // A missing folder keeps the process folder.
                let _ = engine.set_file_directory(folder);
            }
            let cancel = engine.cancellation();
            let (send, receive) = mpsc::sync_channel(1);
            let context = ctx.clone();
            let thread = std::thread::spawn(move || {
                let _ = send.send(request(&mut engine));
                context.request_repaint();
            });
            self.pending = Some(Pending {
                current: true,
                cancel,
                receive,
                thread,
            });
        }
        if self.pending.is_some() {
            let rest = std::time::Duration::from_millis(50);
            ctx.request_repaint_after(self.rest.unwrap_or(rest));
        }
    }
    /// Cancels the running job and drops its result.
    fn retire(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.cancel.store(true, Ordering::Relaxed);
            pending.current = false;
        }
    }
    /// Cancels and forgets the current key, so asking for it again reruns
    /// instead of returning the cancelled job's error.
    pub fn stop(&mut self) {
        self.retire();
        self.key = None;
        self.queued = None;
        self.result = None;
    }
    pub fn key(&self) -> Option<u64> {
        self.key
    }
    /// The finished result for the current key.
    pub fn result(&self) -> Option<&Result<Outputs, String>> {
        self.result.as_ref()
    }
    pub fn running(&self) -> bool {
        self.pending.is_some() || self.queued.is_some()
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        self.retire();
        if let Some(pending) = self.pending.take() {
            let _ = pending.thread.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Workspace snapshot

/// The apps' copy of the workspace variables (shared storage, no data
/// copies). Each variable has a version that changes with its value, so a
/// run is redone only when an input it reads changed.
#[derive(Default)]
pub struct Snapshot {
    vars: BTreeMap<String, (Array, u64)>,
    next: u64,
    /// The desktop's current folder, where function files are found.
    pub folder: Option<PathBuf>,
    /// Whether the last command of the desktop ended with an error.
    pub failed: bool,
}
impl Snapshot {
    pub fn sync(&mut self, vars: &BTreeMap<String, Array>) {
        let unchanged = self.vars.len() == vars.len()
            && self
                .vars
                .iter()
                .zip(vars)
                .all(|((a, (x, _)), (b, y))| a == b && x.same_snapshot(y));
        if unchanged {
            return;
        }
        let mut next = self.next;
        let synced = vars
            .iter()
            .map(|(name, array)| {
                let version = match self.vars.get(name) {
                    Some((old, version)) if old.same_snapshot(array) => *version,
                    _ => {
                        next += 1;
                        next
                    }
                };
                (name.clone(), (array.clone(), version))
            })
            .collect();
        self.vars = synced;
        self.next = next;
    }
    pub fn get(&self, name: &str) -> Option<&Array> {
        self.vars.get(name).map(|(array, _)| array)
    }
    pub fn version(&self, name: &str) -> Option<u64> {
        self.vars.get(name).map(|(_, version)| *version)
    }
    pub fn contains(&self, name: &str) -> bool {
        self.vars.contains_key(name)
    }
    /// Every variable, by name.
    pub fn variables(&self) -> impl Iterator<Item = (&str, &Array)> {
        self.vars
            .iter()
            .map(|(name, (array, _))| (name.as_str(), array))
    }
    /// The desktop's current folder (None in headless runs).
    pub fn folder(&self) -> Option<&std::path::Path> {
        self.folder.as_deref()
    }
    pub fn set_folder(&mut self, folder: Option<PathBuf>) {
        self.folder = folder;
    }
    /// Variables holding a tf, zpk or ss model, with that class.
    pub fn lti_models(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.vars.iter().filter_map(|(name, (array, _))| {
            matrust::engine::lti_class(array)
                .filter(|class| matches!(*class, "tf" | "zpk" | "ss"))
                .map(|class| (name.as_str(), class))
        })
    }
}

/// `base`, else `base1`, `base2`, ...: the first name `taken` refuses.
pub fn unused_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    (1..)
        .map(|n| format!("{base}{n}"))
        .find(|name| !taken(name))
        .unwrap()
}

/// A number written so the engine reads back the same double.
pub fn number(v: f64) -> String {
    if v.fract() == 0. && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v:?}")
    }
}

/// About five significant digits for the Output block.
pub fn short(v: f64) -> String {
    if v.is_nan() {
        return "—".into();
    }
    if v.is_infinite() {
        return if v > 0. { "Inf" } else { "-Inf" }.into();
    }
    if v == 0. {
        return "0".into();
    }
    let magnitude = v.abs().log10().floor();
    if !(-3. ..5.).contains(&magnitude) {
        return format!("{v:.4e}");
    }
    let decimals = (4. - magnitude).max(0.) as usize;
    let text = format!("{v:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// "1 point", "3 points".
pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// A value and its interval as one text. Where the column is too narrow for
/// both, the line breaks before the interval, never inside it.
pub fn estimate(value: f64, interval: &str) -> String {
    format!("{}  {}", short(value), interval.replace(' ', "\u{a0}"))
}

/// An axis number with the decimals the axis step needs. Large and tiny ones
/// get an exponent ("2e19"), never twenty digits.
pub fn tick(mark: egui_plot::GridMark) -> String {
    let decimals = crate::response_plot::step_decimals(mark.step_size);
    if decimals > 6 || mark.value.abs() >= 1e6 {
        crate::bd_scope::format_axis_tick(mark)
    } else {
        format!("{:.*}", decimals, mark.value)
    }
}

/// Header of a saved script: which app and when (UTC).
pub fn script_header(kind: AppKind, unix_seconds: u64) -> String {
    let (year, month, day, hour, minute, _) = matrust::bench::utc_parts(unix_seconds);
    format!(
        "% {} (MatRust app), generated {year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC.\n\
         % Running this script reproduces the app's result.\n",
        kind.label()
    )
}

/// The saved script: the header, then the app's script unchanged.
pub fn saved_script(kind: AppKind, unix_seconds: u64, script: &str) -> String {
    format!("{}{script}", script_header(kind, unix_seconds))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------------------
// The app contract and its host

/// One app on the framework.
pub(crate) trait App {
    fn kind(&self) -> AppKind;
    /// The script that every output uses, with the user's output names; the
    /// error says what to fix in the inputs.
    fn script(&self, ws: &Snapshot) -> Result<String, String>;
    /// Prompt shown while a preview is waiting for its initial input.
    fn idle_hint(&self) -> Option<&'static str> {
        None
    }
    /// Validate controls that remain editable while waiting for the initial input.
    fn validate_idle_inputs(&self, _ws: &Snapshot) -> Result<(), String> {
        Ok(())
    }
    /// Invocation plus the same function text for apps that save a callable function.
    fn execution_script(&self, ws: &Snapshot) -> Result<String, String> {
        self.script(ws)
    }
    /// Some viewers export a small snapshot alongside their reproducing call.
    fn export_code(&self, ws: &Snapshot) -> Result<String, String> {
        self.execution_script(ws)
    }
    /// The message of `script` when the user only has to go on, as with a new
    /// step that waits for a click. Like the request of the untouched app it is
    /// no mistake.
    fn asks(&self) -> Option<String> {
        None
    }
    /// Workspace variables the script reads.
    fn inputs(&self) -> Vec<String>;
    /// Arrays the private run reads that are not workspace variables (name,
    /// array, version); never part of an export.
    fn private_inputs(&self) -> Vec<(String, Array, u64)> {
        Vec::new()
    }
    /// Graphics setup for a figure companion in its private Engine only.
    fn preview_setup(&self) -> String {
        String::new()
    }
    /// Private lines after the script that compute what the view draws (they
    /// only read the script's variables) and the names they leave.
    fn probe(&self, ws: &Snapshot) -> (String, Vec<String>);
    /// A successful private run of the current script; an error is shown
    /// in the status line.
    fn receive(&mut self, outputs: &Outputs) -> Result<(), String>;
    /// Apps with engine view models can prepare them on the same worker.
    fn submit(&self, runner: &mut Runner, ctx: &egui::Context, request: Request) {
        runner.submit(ctx, request);
    }
    /// The workspace variables that still hold what this app exported, once
    /// per frame before `prepare`.
    fn own_exports(&mut self, _names: Vec<String>) {}
    /// Called once per frame before the script is built.
    fn prepare(&mut self, _ws: &Snapshot) {}
    /// Private lines before the script, never exported or saved (for
    /// example the private engine's current folder).
    fn prelude(&self, _ws: &Snapshot) -> String {
        String::new()
    }
    fn inputs_ui(&mut self, ui: &mut egui::Ui, ws: &Snapshot);
    /// Caption of the main view.
    fn main_caption(&self) -> &'static str;
    fn main_ui(&mut self, ui: &mut egui::Ui);
    /// Rows of the Output column's result block.
    fn results(&self) -> Vec<(&'static str, String)>;
    /// The height of the Output column above `names_ui`, told before it.
    fn above_names(&mut self, _height: f32) {}
    /// Editable output names, under the result block.
    fn names_ui(&mut self, ui: &mut egui::Ui, ws: &Snapshot);
    /// Output names the export creates (for its message).
    fn exported(&self, ws: &Snapshot) -> Vec<String>;
    /// Status bar text of a successful run.
    fn summary(&self) -> Option<String>;
    /// False when the run ended without finding what it looked for: the
    /// status line then keeps the plain colour.
    fn reached(&self) -> bool {
        true
    }
    /// Caption of the Export button.
    fn export_label(&self) -> &'static str {
        "Export to workspace"
    }
}

/// Runs an app: keeps its private run in step with the inputs, lays out the
/// three areas and turns the Output buttons into actions.
pub(crate) struct Host<A: App> {
    pub app: A,
    runner: Runner,
    delivered: Option<u64>,
    script_error: Option<String>,
    run_error: Option<String>,
    /// What the untouched app asks for: a request, not a mistake.
    requests: std::sync::Arc<[String]>,
    pub message: String,
    /// The message of the last Export and the run it was made from (unknown
    /// until the Export is done).
    exported: Option<(String, Option<u64>)>,
    saving: bool,
    own: Exports,
}
impl<A: App> Host<A> {
    pub fn new(app: A) -> Self {
        Self {
            requests: {
                let nothing = Snapshot::default();
                [app.execution_script(&nothing), app.script(&nothing)]
                    .into_iter()
                    .filter_map(Result::err)
                    .collect()
            },
            app,
            runner: Runner::default(),
            delivered: None,
            script_error: None,
            run_error: None,
            message: String::new(),
            exported: None,
            saving: false,
            own: Exports::default(),
        }
    }
    /// The message of an Export goes as soon as the app works on something
    /// else: the names in it no longer stand for what the app shows.
    fn age_message(&mut self, run: Option<u64>) {
        let Some((message, of)) = &mut self.exported else {
            return;
        };
        if *message != self.message {
            self.exported = None;
        } else if self.own.running.is_none() {
            // The Export itself may change the names the app proposes next.
            match of {
                None => *of = Some(run.unwrap_or_default()),
                Some(of) if Some(*of) != run => {
                    self.message.clear();
                    self.exported = None;
                }
                Some(_) => {}
            }
        }
    }
    /// The private run for the current inputs: the script, then the probe.
    pub fn request(&self, ws: &Snapshot) -> Result<Request, String> {
        let script = self.app.execution_script(ws)?;
        let (probe, outputs) = self.app.probe(ws);
        let inputs = self
            .app
            .inputs()
            .into_iter()
            .map(|name| match ws.get(&name) {
                Some(array) => Ok((name, array.clone())),
                None => Err(format!("Workspace variable {name} does not exist")),
            })
            .collect::<Result<Vec<_>, String>>()?;
        let private = self.app.private_inputs();
        // The probe runs before the script's local functions, which end it.
        let (body, functions) = split_local_functions(&script);
        let setup = self.app.preview_setup();
        let prelude = self.app.prelude(ws);
        let code = format!("{setup}{prelude}{body}{probe}{functions}");
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        code.hash(&mut hasher);
        self.runner.folder.hash(&mut hasher);
        for (name, _) in &inputs {
            name.hash(&mut hasher);
            ws.version(name).hash(&mut hasher);
        }
        let mut inputs = inputs;
        for (name, array, version) in private {
            (&name, version).hash(&mut hasher);
            inputs.push((name, array));
        }
        Ok(Request {
            key: hasher.finish(),
            inputs,
            code,
            outputs,
        })
    }
    /// Starts the run the inputs need and delivers a finished one.
    pub fn refresh(&mut self, ctx: &egui::Context, ws: &Snapshot) {
        self.tell_exports(ws);
        self.app.prepare(ws);
        if self.app.idle_hint().is_some() {
            self.runner.stop();
            self.runner.poll(ctx);
            self.delivered = None;
            self.script_error = self.app.validate_idle_inputs(ws).err();
            self.run_error = None;
            return;
        }
        let request = self.request(ws);
        self.age_message(request.as_ref().ok().map(|r| r.key));
        match request {
            Ok(request) => {
                self.script_error = None;
                self.app.submit(&mut self.runner, ctx, request);
            }
            Err(error) => {
                self.runner.stop();
                self.script_error = Some(error);
                self.runner.poll(ctx);
            }
        }
        if self.runner.key() != self.delivered
            && let Some(result) = self.runner.result()
        {
            self.delivered = self.runner.key();
            self.run_error = match result {
                Ok(outputs) => self.app.receive(outputs).err(),
                Err(error) => Some(error.clone()),
            };
        }
    }
    pub fn running(&self) -> bool {
        self.runner.running()
    }
    /// Private runs start in `folder`, so function files there are found.
    pub fn set_folder(&mut self, folder: Option<&std::path::Path>) {
        if self.runner.folder.as_deref() != folder {
            self.delivered = None;
            self.run_error = None;
        }
        self.runner.set_folder(folder);
    }
    pub fn status(&self) -> (String, AppStatus) {
        if let Some(error) = &self.script_error {
            let status = if self.requests.contains(error) || self.app.asks().as_ref() == Some(error)
            {
                AppStatus::Plain
            } else {
                AppStatus::Error
            };
            return (error.clone(), status);
        }
        if let Some(hint) = self.app.idle_hint() {
            return (hint.to_owned(), AppStatus::Plain);
        }
        if self.runner.running() && self.runner.result().is_none() {
            return (
                format!("{}: computing…", self.app.kind().label()),
                AppStatus::Plain,
            );
        }
        if let Some(error) = &self.run_error {
            return (error.clone(), AppStatus::Error);
        }
        match self.app.summary() {
            Some(text) if self.app.reached() => (text, AppStatus::Success),
            Some(text) => (text, AppStatus::Plain),
            None => (self.app.kind().label().to_owned(), AppStatus::Plain),
        }
    }
    /// Export and Generate script need an idle workspace and a successful
    /// run of the current script, so they reproduce what the app shows.
    fn ready(&self, ws: &Snapshot, busy: bool) -> bool {
        !busy
            && !self.saving
            && self.script_error.is_none()
            && self.run_error.is_none()
            && !self.running()
            && self.runner.result().is_some_and(Result::is_ok)
            && self.app.script(ws).is_ok()
    }
    /// The Export action: the app's script, run in the workspace. If it
    /// fails, the exported names get their earlier values back (or are
    /// cleared) and the error is shown, so a failed Export writes no outputs.
    pub fn export(&mut self, ws: &Snapshot) -> Option<Action> {
        let script = match self.app.export_code(ws) {
            Ok(script) => script,
            Err(error) => {
                self.message = error;
                return None;
            }
        };
        let names = self.app.exported(ws);
        let helpers = helper_names(&script, &names, ws);
        let action = Action::ExportScript(wrap_export(&script, &names, &helpers));
        self.message = self.own.started(names, ws);
        self.exported = Some((self.message.clone(), None));
        Some(action)
    }
    /// Tells the widgets of this frame what is a request and which variables
    /// are the app's own. An app that draws its panels itself calls it first.
    fn publish(&mut self, ui: &egui::Ui, ws: &Snapshot, busy: bool) {
        if let Some((text, _)) = self.own.publish(ui, ws, busy)
            && self.message.starts_with(WRITING)
        {
            self.message = text;
            self.exported = Some((self.message.clone(), None));
        }
        ui.data_mut(|d| d.insert_temp(requests_id(), self.requests.clone()));
    }
    /// Tells the app which variables are its own. An app with its own
    /// `refresh` calls it there.
    fn tell_exports(&mut self, ws: &Snapshot) {
        self.app.own_exports(self.own.written(ws));
    }
    /// The Generate script action: header plus the same script.
    pub fn generate(&mut self, ws: &Snapshot, unix_seconds: u64) -> Option<Action> {
        let script = self.app.script(ws).ok()?;
        let kind = self.app.kind();
        Some(Action::SaveAppScript(
            kind,
            saved_script(kind, unix_seconds, &script),
        ))
    }
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        ws: &Snapshot,
        busy: bool,
        action: &mut Option<Action>,
    ) {
        self.publish(ui, ws, busy);
        self.refresh(ui.ctx(), ws);
        let ready = self.ready(ws, busy);
        let kind = self.app.kind();
        let caption = self.app.main_caption();
        let mut clicked = None;
        three_areas(ui, kind, caption, |ui, area| match area {
            Area::Inputs => self.app.inputs_ui(ui, ws),
            Area::Main => self.app.main_ui(ui),
            Area::Output => {
                result_block(ui, &self.app.results());
                ui.add_space(crate::tokens::M);
                let above = ui.cursor().top() - ui.min_rect().top();
                self.app.above_names(above);
                // A new result can have more or fewer rows.
                steady(ui, "names", |ui| {
                    self.app.names_ui(ui, ws);
                    ui.add_space(crate::tokens::S);
                    clicked = output_buttons_labelled(ui, ready, self.app.export_label());
                    if !self.message.is_empty() {
                        ui.add_space(crate::tokens::S);
                        crate::tokens::helper(ui, &self.message);
                    }
                });
            }
        });
        *action = match clicked {
            Some(OutputClick::Export) => self.export(ws),
            Some(OutputClick::Script) => self.generate(ws, now()),
            None => action.take(),
        };
    }
}

// ---------------------------------------------------------------------------
// Charts

/// The legend of an app's chart. It stands in the top right corner; when the
/// chart's own curves run through it and another corner is free, it moves
/// there, and stays until curves reach it again.
pub struct ChartLegend {
    id: egui::Id,
    corner: egui_plot::Corner,
    /// The share of the chart's width it needs beside the curves, once they
    /// ran through every corner.
    room: f32,
    /// The first and the last value of the curves, told by [`Self::beside`].
    ends: std::cell::Cell<Option<[f64; 2]>>,
    /// Shapes on the layer before the chart was drawn.
    before: usize,
}
impl ChartLegend {
    /// The gap egui_plot leaves between the frame and the legend.
    const PAD: f32 = 4.;

    pub fn new(ui: &egui::Ui, salt: impl Hash + std::fmt::Debug) -> Self {
        let id = ui.id().with(("chart_legend", salt));
        let (corner, room) = ui
            .data(|d| d.get_temp(id))
            .unwrap_or((egui_plot::Corner::RightTop, 0.));
        Self {
            id,
            corner,
            room,
            ends: Default::default(),
            before: ui
                .ctx()
                .graphics(|g| g.get(ui.layer_id()).map_or(0, |l| l.all_entries().len())),
        }
    }
    /// The names stand in the order of the curves, not of the alphabet.
    pub fn place(&self) -> egui_plot::Legend {
        egui_plot::Legend::default()
            .position(self.corner)
            .follow_insertion_order(true)
    }
    /// Lists `entries` from the top down in every corner. Called before the
    /// first curve of a plot with more than two or three: egui_plot
    /// fills a legend in a bottom corner from below, so there the names go in
    /// the other way round, on lines without points.
    pub fn list(
        &self,
        plot_ui: &mut egui_plot::PlotUi<'_>,
        entries: impl DoubleEndedIterator<Item = (String, egui::Color32)>,
    ) {
        use egui_plot::Corner;
        if matches!(self.corner, Corner::LeftBottom | Corner::RightBottom) {
            for (name, colour) in entries.rev() {
                // Not `line`, which leaves out one without points.
                plot_ui.add(egui_plot::Line::new(name, Vec::<[f64; 2]>::new()).color(colour));
            }
        }
    }
    /// For a chart whose curves can take all four corners: where the legend
    /// has none left, the axis runs on past `x`, the first and the last value
    /// of the curves, and the legend stands beside them.
    pub fn beside<'a>(&self, plot: egui_plot::Plot<'a>, x: [f64; 2]) -> egui_plot::Plot<'a> {
        // egui_plot leaves this share of the axis free before and after the data.
        const MARGIN: f64 = 0.05;
        self.ends.set(Some(x));
        // The axis gets 2.5 times as long at most.
        let share = (1. + 2. * MARGIN) * (1. - f64::from(self.room)) - MARGIN;
        let span = (x[1] - x[0]) / share.max(0.4);
        if self.room > 0. && span > x[1] - x[0] {
            plot.include_x(x[0] + span)
        } else {
            plot
        }
    }
    /// After the chart is drawn: picks the corner for the next frame.
    pub fn settle(self, ui: &egui::Ui, transform: &egui_plot::PlotTransform) {
        use egui_plot::Corner;
        let frame = *transform.frame();
        // A panel may cut a little off the chart; egui_plot draws in what is left.
        let clip = frame.intersect(ui.clip_rect());
        let area = frame.shrink(Self::PAD);
        let align = |corner: Corner| match corner {
            Corner::LeftTop => egui::Align2::LEFT_TOP,
            Corner::RightTop => egui::Align2::RIGHT_TOP,
            Corner::LeftBottom => egui::Align2::LEFT_BOTTOM,
            Corner::RightBottom => egui::Align2::RIGHT_BOTTOM,
        };
        let next = ui.ctx().graphics(|graphics| {
            let shapes: Vec<_> = graphics
                .get(ui.layer_id())?
                .all_entries()
                .skip(self.before)
                .collect();
            // egui_plot draws the legend last, outside the chart's clip.
            let last = shapes.iter().rposition(|s| s.clip_rect == clip)?;
            let at = |rect: egui::Rect| align(self.corner).pos_in_rect(&rect);
            let legend = shapes[last + 1..].iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if at(r.rect).distance(at(area)) < 2. * Self::PAD => {
                    Some(r.rect.size())
                }
                _ => None,
            })?;
            let covered = |corner: Corner| {
                let spot = align(corner).align_size_within_rect(legend, area);
                shapes[..=last]
                    .iter()
                    .filter(|s| s.clip_rect == clip)
                    .any(|s| crosses(&s.shape, spot, frame))
            };
            if !covered(self.corner) {
                return None;
            }
            let free = [
                Corner::RightTop,
                Corner::LeftTop,
                Corner::RightBottom,
                Corner::LeftBottom,
            ]
            .into_iter()
            .find(|corner| !covered(*corner));
            let room = (legend.x + 3. * Self::PAD) / frame.width().max(1.);
            // In a part of the chart that somebody zoomed in on, the curves may
            // take corners that are free in the whole chart.
            let bounds = transform.bounds();
            let whole = self
                .ends
                .get()
                .is_none_or(|[first, last]| bounds.min()[0] <= first && last <= bounds.max()[0]);
            free.map(|corner| (corner, self.room))
                .or((whole && room > self.room).then_some((Corner::RightTop, room)))
        });
        if let Some(next) = next {
            ui.data_mut(|d| d.insert_temp(self.id, next));
            ui.ctx().request_repaint();
        }
    }
}

/// Whether a drawn curve, marker, bar or label reaches into `spot`; the lines
/// of the grid and shaded ranges, which run across the whole frame, do not
/// count.
fn crosses(shape: &egui::Shape, spot: egui::Rect, frame: egui::Rect) -> bool {
    match shape {
        egui::Shape::Noop => false,
        // The chart's own background, or a range shaded from edge to edge.
        egui::Shape::Rect(r)
            if r.rect.height() >= frame.height() - 1. || r.rect.width() >= frame.width() - 1. =>
        {
            false
        }
        egui::Shape::Vec(shapes) => shapes.iter().any(|s| crosses(s, spot, frame)),
        egui::Shape::LineSegment { points: [a, b], .. } => {
            let across = (a.y == b.y && (a.x - b.x).abs() >= frame.width() - 1.)
                || (a.x == b.x && (a.y - b.y).abs() >= frame.height() - 1.);
            !across && segment_enters(*a, *b, spot)
        }
        egui::Shape::Path(path) => path
            .points
            .windows(2)
            .any(|pair| segment_enters(pair[0], pair[1], spot)),
        other => other.visual_bounding_rect().intersects(spot),
    }
}

/// Whether the segment a-b has a point in `r` (Liang-Barsky clipping).
fn segment_enters(a: egui::Pos2, b: egui::Pos2, r: egui::Rect) -> bool {
    let d = b - a;
    let (mut from, mut to) = (0.0_f32, 1.0_f32);
    for (p, q) in [
        (-d.x, a.x - r.min.x),
        (d.x, r.max.x - a.x),
        (-d.y, a.y - r.min.y),
        (d.y, r.max.y - a.y),
    ] {
        if p == 0. {
            if q < 0. {
                return false;
            }
        } else if p < 0. {
            from = from.max(q / p);
        } else {
            to = to.min(q / p);
        }
    }
    from <= to
}

// ---------------------------------------------------------------------------
// Layout

/// The model an app works on: the chosen one, or the first of the workspace as
/// long as nothing was chosen or the chosen one is gone. An app that stays open
/// from one project to the next then starts with a model that exists.
pub(crate) fn keep_model(chosen: &mut String, ws: &Snapshot) {
    if (chosen.is_empty() || !ws.contains(chosen))
        && let Some((name, _)) = ws.lti_models().next()
    {
        *chosen = name.to_owned();
    }
}

/// Width of the Inputs and Output columns.
pub const COLUMN: f32 = 280.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Inputs,
    Main,
    Output,
}

fn caption(ui: &mut egui::Ui, text: &str) {
    let p = crate::tokens::palette(ui.ctx());
    ui.label(
        egui::RichText::new(text)
            .font(crate::panels::caption_semibold(ui))
            .color(p.text_muted),
    );
    ui.add_space(crate::tokens::S);
}

/// Apps with a table in OUTPUT: the user can drag that column wider.
fn has_output_table(kind: AppKind) -> bool {
    matches!(
        kind,
        AppKind::ImageRegionAnalyzer | AppKind::ImageBatchProcessor | AppKind::SystemIdentification
    )
}

/// INPUTS (280 px, scrolls) | main view (fills) | OUTPUT (280 px). A host
/// too narrow for three areas puts OUTPUT under the main view.
pub fn three_areas(
    ui: &mut egui::Ui,
    kind: AppKind,
    main_caption: &str,
    mut add: impl FnMut(&mut egui::Ui, Area),
) {
    areas(ui, kind, main_caption, None, &mut |ui, part| {
        if let Part::Area(area) = part {
            add(ui, area);
        }
    });
}

/// What [`three_areas_with_foot`] asks an app to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Area(Area),
    /// The foot of INPUTS: the button that starts the work, and its results.
    Foot,
}

/// `three_areas` for apps whose INPUTS are longer than most windows: the foot
/// stands under the inputs and does not scroll away with them.
pub fn three_areas_with_foot(
    ui: &mut egui::Ui,
    kind: AppKind,
    main_caption: &str,
    mut add: impl FnMut(&mut egui::Ui, Part),
) {
    // The height the foot had: the inputs above it end there.
    let height = egui::Id::new(("app_area", kind.label(), "foot"));
    areas(ui, kind, main_caption, Some(height), &mut add);
}

/// A column lower than this scrolls as a whole, the foot with it.
const FOOT_COLUMN: f32 = 360.;

fn areas(
    ui: &mut egui::Ui,
    kind: AppKind,
    main_caption: &str,
    foot: Option<egui::Id>,
    add: &mut dyn FnMut(&mut egui::Ui, Part),
) {
    use crate::panels::PaneBorder;
    use egui::emath::GuiRounding;
    let ctx = ui.ctx().clone();
    let p = crate::tokens::palette(&ctx);
    let id = |part: &str| egui::Id::new(("app_area", kind.label(), part.to_owned()));
    let frame = egui::Frame::new()
        .fill(p.surface_sunken)
        .inner_margin(crate::tokens::L as i8);
    const MAIN: f32 = 360.;
    let narrow = ui.available_width() < 2. * COLUMN + MAIN;
    egui::Panel::left(id("inputs"))
        .exact_size(COLUMN)
        .resizable(false)
        .frame(frame)
        .show_pane(ui, |ui| {
            let column = ui.available_rect_before_wrap();
            let fixed = foot.filter(|_| column.height() >= FOOT_COLUMN);
            let known = fixed.and_then(|foot| ui.data(|d| d.get_temp::<f32>(foot)));
            let inputs_height = column.height() - known.unwrap_or(0.);
            egui::ScrollArea::vertical()
                .id_salt(id("inputs_scroll"))
                .max_height(inputs_height)
                .auto_shrink([false, false])
                .show_viewport_themed(ui, |ui, viewport| {
                    ui.spacing_mut().interact_size.y = crate::tokens::CONTROL;
                    caption(ui, "INPUTS");
                    add(ui, Part::Area(Area::Inputs));
                    if foot.is_some() && fixed.is_none() {
                        ui.add_space(crate::tokens::S);
                        add(ui, Part::Foot);
                    }
                    if ui.rect_contains_pointer(ui.clip_rect()) {
                        for (key, direction) in
                            [(egui::Key::PageDown, -1.), (egui::Key::PageUp, 1.)]
                        {
                            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                                ui.scroll_with_delta(egui::vec2(0., direction * viewport.height()));
                            }
                        }
                    }
                });
            let Some(foot) = fixed else {
                return;
            };
            let top = egui::pos2(column.left(), column.top() + inputs_height);
            // As much room as the column has: the foot is measured, not cut.
            let place = egui::Rect::from_min_size(top, column.size());
            let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
                ui.spacing_mut().interact_size.y = crate::tokens::CONTROL;
                ui.separator();
                add(ui, Part::Foot);
            });
            let height = shown.response.rect.height();
            if known.is_none_or(|known| (known - height).abs() > 0.1) {
                // Drawn again before anyone sees it: the inputs would end in
                // the wrong place.
                ui.data_mut(|d| d.insert_temp(foot, height));
                ui.ctx().request_discard("the foot of the inputs changed");
                ui.ctx().request_repaint();
            }
        });
    if narrow {
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(id("compact_scroll"))
                .auto_shrink([false, false])
                .show_themed(ui, |ui| {
                    caption(ui, main_caption);
                    let size = egui::vec2(ui.available_width(), 320.);
                    ui.allocate_ui(size, |ui| {
                        ui.set_min_size(size);
                        add(ui, Part::Area(Area::Main));
                    });
                    ui.add_space(crate::tokens::L);
                    caption(ui, "OUTPUT");
                    add(ui, Part::Area(Area::Output));
                });
        });
        return;
    }
    let output = egui::Panel::right(id("output")).exact_size(COLUMN);
    let output = if has_output_table(kind) {
        let widest = (ui.available_width() - MAIN).max(COLUMN);
        output.size_range(COLUMN..=widest).resizable(true)
    } else {
        output.resizable(false)
    };
    output.frame(frame).show_pane(ui, |ui| {
        // The scroll area lays its content out on whole screen pixels. At
        // 125 % the column starts between two, so the content came out a
        // fraction wider than the column: enough for a scroll bar.
        let column = ui
            .available_rect_before_wrap()
            .round_to_pixels(ui.pixels_per_point());
        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
            // A vertical-only ScrollArea expands horizontally to its widest widget.
            // Keep the viewport fixed even for intrinsically wide output tables.
            egui::ScrollArea::both()
                .id_salt(id("output_scroll"))
                .auto_shrink([false, false])
                .show_themed(ui, |ui| {
                    ui.spacing_mut().interact_size.y = crate::tokens::CONTROL;
                    caption(ui, "OUTPUT");
                    add(ui, Part::Area(Area::Output));
                });
        });
    });
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        caption(ui, main_caption);
        add(ui, Part::Area(Area::Main));
    });
}

/// A part whose fields keep the keys while something above it comes or goes.
/// egui numbers the widgets of a panel, and a field without a name of its own
/// becomes another one, without the keys, when a line appears before it.
pub fn steady<R>(ui: &mut egui::Ui, salt: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = ui.id().with(("steady", salt));
    ui.scope_builder(egui::UiBuilder::new().id(id), add).inner
}

/// Where the button went down, in the frame in which a drag starts. egui calls
/// it a drag after 6 points or 0.8 s, and a quick pull is far away by then, so
/// what was taken hold of lies here and not under the pointer.
pub(crate) fn drag_origin(response: &egui::Response) -> Option<egui::Pos2> {
    let from = |i: &egui::InputState| i.pointer.press_origin().or(i.pointer.interact_pos());
    response.drag_started().then(|| response.ctx.input(from))?
}

/// The tabs over a main view. Tabs have no frame, so the space between them
/// is what tells one caption from the next.
pub fn tab_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(crate::tokens::L, crate::tokens::XS);
        add(ui);
    });
}

/// The Output column's result text: label and value per row.
/// The last warning of a private run, read from `lastwarn` into `name`.
/// The run has its own engine, so nobody sees the warning unless the app says it.
fn run_warning(outputs: &Outputs, name: &str) -> Option<String> {
    match outputs.get(name) {
        Some(Array::Character(text)) if !text.units().is_empty() => {
            Some(String::from_utf16_lossy(text.units()))
        }
        _ => None,
    }
}
/// The warning of a run under its results.
fn warning_line(ui: &mut egui::Ui, warning: &str) {
    let color = crate::tokens::palette(ui.ctx()).warning;
    ui.add_space(crate::tokens::S);
    ui.add(
        egui::Label::new(egui::RichText::new(format!("Warning: {warning}")).color(color)).wrap(),
    );
}
pub fn result_block(ui: &mut egui::Ui, rows: &[(&'static str, String)]) {
    let p = crate::tokens::palette(ui.ctx());
    let width = ui.available_width();
    let content_width = (width - crate::tokens::S).max(1.);
    let font = egui::FontSelection::Default.resolve(ui.style());
    // Leave room for actual values. When both columns contain long text,
    // reserve half for the value and wrap the label within the rest.
    let mut reserved = 0.0_f32;
    for (_, value) in rows {
        reserved = reserved.max(
            ui.painter()
                .layout_no_wrap(value.clone(), font.clone(), p.text)
                .size()
                .x,
        );
        if reserved >= content_width / 2. {
            reserved = content_width / 2.;
            break;
        }
    }
    let label_limit = content_width - reserved;
    let painter = ui.painter().clone();
    let texts = |limit: f32, color: egui::Color32, texts: &mut dyn Iterator<Item = &str>| {
        texts
            .map(|text| painter.layout(text.into(), font.clone(), color, limit))
            .collect::<Vec<_>>()
    };
    let labels = texts(label_limit, p.text_muted, &mut rows.iter().map(|r| r.0));
    let label_width = labels.iter().map(|l| l.size().x).fold(0., f32::max).ceil();
    let value_width = (content_width - label_width).max(1.);
    let values = texts(value_width, p.text, &mut rows.iter().map(|r| r.1.as_str()));
    // A grid places its columns and rows by what it held the frame before.
    // Another shape is another grid, so new labels never lie over the values:
    // egui sizes a new grid before it shows it.
    let lines = |(label, value): (&Arc<egui::Galley>, &Arc<egui::Galley>)| {
        label.rows.len().max(value.rows.len())
    };
    let heights: Vec<_> = labels.iter().zip(&values).map(lines).collect();
    let shape = (label_width as usize, heights);
    egui::Grid::new(ui.id().with(("result_block", shape)))
        .num_columns(2)
        .min_col_width(0.)
        .max_col_width(width)
        .spacing(egui::vec2(crate::tokens::S, crate::tokens::XS))
        .show(ui, |ui| {
            for (label, value) in labels.into_iter().zip(values) {
                ui.label(label);
                ui.label(value);
                ui.end_row();
            }
        });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputClick {
    Export,
    Script,
}

/// "Export to workspace" and "Generate script".
#[allow(dead_code)]
pub fn output_buttons(ui: &mut egui::Ui, ready: bool) -> Option<OutputClick> {
    output_buttons_labelled(ui, ready, "Export to workspace")
}

/// The Output buttons with the app's caption for Export.
pub fn output_buttons_labelled(
    ui: &mut egui::Ui,
    ready: bool,
    export: &str,
) -> Option<OutputClick> {
    const WAIT: &str = "Available once the current inputs computed without an error \
                        and no command is running";
    let wide = egui::vec2(ui.available_width(), crate::tokens::CONTROL);
    let mut clicked = None;
    if ui
        .add_enabled(ready, egui::Button::new(export).min_size(wide))
        .on_disabled_hover_text(WAIT)
        .clicked()
    {
        clicked = Some(OutputClick::Export);
    }
    if ui
        .add_enabled(ready, egui::Button::new("Generate script").min_size(wide))
        .on_disabled_hover_text(WAIT)
        .clicked()
    {
        clicked = Some(OutputClick::Script);
    }
    clicked
}

/// One labelled input row: label above, control below.
pub fn field(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.label(label);
    add(ui);
    ui.add_space(crate::tokens::S);
}

/// Takes the only entry of a list when nothing is chosen yet.
pub fn take_only<'a>(chosen: &mut String, mut names: impl Iterator<Item = &'a String>) {
    if chosen.is_empty()
        && let (Some(only), None) = (names.next(), names.next())
    {
        chosen.clone_from(only);
    }
}
/// The text of a list of variables: the chosen one, or what to do.
pub fn choice(chosen: &str) -> &str {
    if chosen.is_empty() {
        "Choose a variable"
    } else {
        chosen
    }
}
/// The same for the list of workspace tables; `none` when there are none.
pub fn table_choice(chosen: &str, none: bool) -> &str {
    match chosen {
        "" if none => "No table in the workspace",
        "" => "Choose a table",
        chosen => chosen,
    }
}

/// Validate a field in the same assignment context as generated scripts. The
/// closing delimiter and semicolon must survive parsing: comments and statement
/// separators cannot escape into the rest of the script.
pub(crate) fn single_expression(text: &str) -> Result<(), String> {
    use matrust::syntax::StatementKind;
    if text.trim().is_empty() {
        return Err("Enter a variable name or expression".into());
    }
    let script = format!("app_expression = ({text});");
    let statements =
        matrust::syntax::parse(&script).map_err(|e| format!("Use exactly one expression: {e}"))?;
    if let [statement] = statements.as_slice()
        && let StatementKind::Evaluate(evaluation) = &statement.kind
        && evaluation.targets == [Some("app_expression".into())]
        && evaluation.quiet
    {
        return Ok(());
    }
    Err("Use exactly one expression".into())
}

/// Every app uses this check for names written by Export, including setup names.
pub(crate) fn check_export_name(name: &str) -> Result<(), String> {
    if matches!(
        name,
        "mrexp_old" | "mrexp_had" | "matrust_export_error" | "mrexp_complete"
    ) {
        return Err(format!(
            "{name} is reserved by workspace export; choose another name"
        ));
    }
    Ok(())
}

/// Whether somebody writes in a field of the panel that `ui` belongs to.
fn writing(ui: &egui::Ui) -> bool {
    let ctx = ui.ctx();
    ctx.memory(|m| m.focused()).is_some_and(|focused| {
        egui::text_edit::TextEditState::load(ctx, focused).is_some()
            && ctx.read_response(focused).is_some_and(|field| {
                field.layer_id == ui.layer_id() && ui.clip_rect().intersects(field.rect)
            })
    })
}

/// A field-local validation message, sharing the app's normal error styling.
/// What the untouched app asks for is no mistake and stays muted.
///
/// Half a number is no mistake yet. While somebody writes, no message comes
/// up and none goes away: it would move the field under the hand. The verdict
/// follows as soon as the field is left. Call this with `Ok` too: the widgets
/// after it then keep their ids, and with them the keys, whether it says
/// something or not.
pub(crate) fn expression_message(ui: &mut egui::Ui, result: Result<(), String>) {
    let place = ui.next_auto_id().with("message");
    let stood = ui.data(|d| d.get_temp::<(String, f32)>(place));
    let error = result.err();
    let writing = writing(ui);
    if writing && error.as_ref() != stood.as_ref().map(|(text, _)| text) {
        match stood {
            Some((_, height)) => {
                ui.allocate_space(egui::vec2(0., height));
            }
            None => ui.skip_ahead_auto_ids(1),
        }
        return;
    }
    let Some(error) = error else {
        if stood.is_some() {
            ui.data_mut(|d| d.remove::<(String, f32)>(place));
        }
        ui.skip_ahead_auto_ids(1);
        return;
    };
    let p = crate::tokens::palette(ui.ctx());
    let request = ui
        .data(|d| d.get_temp::<std::sync::Arc<[String]>>(requests_id()))
        .is_some_and(|requests| requests.contains(&error));
    let line = ui.label(
        egui::RichText::new(&error)
            .size(crate::tokens::CAPTION)
            .color(if request { p.text_muted } else { p.error }),
    );
    if !writing {
        ui.data_mut(|d| d.insert_temp(place, (error, line.rect.height())));
    }
}

/// The start of what an app says while its Export runs.
pub(crate) const WRITING: &str = "Writing ";

/// The workspace variables an app exported. Exporting them again replaces
/// nothing of the user's.
#[derive(Default)]
pub(crate) struct Exports {
    /// Names of a running Export and the workspace's version before it.
    running: Option<(Vec<String>, u64)>,
    /// Exported names with the version that was written.
    names: BTreeMap<String, u64>,
}
impl Exports {
    /// Returns what the app says until the script has ended.
    pub fn started(&mut self, names: Vec<String>, ws: &Snapshot) -> String {
        let text = format!("{WRITING}{} to the workspace…", names.join(", "));
        self.running = Some((names, ws.next));
        text
    }
    /// The names whose value in the workspace is the one an Export wrote,
    /// also while its script still runs.
    fn written(&self, ws: &Snapshot) -> Vec<String> {
        let running = self.running.iter().flat_map(|(names, before)| {
            names
                .iter()
                .filter(move |name| ws.version(name).is_some_and(|v| v > *before))
        });
        self.names
            .iter()
            .filter(|(name, version)| ws.version(name) == Some(**version))
            .map(|(name, _)| name)
            .chain(running)
            .cloned()
            .collect()
    }
    /// A finished Export adds its names; a value that came from elsewhere
    /// since then drops out. The name fields of this frame read the list.
    /// In the frame after the script has ended: what the app says now, and
    /// whether the variables are there.
    pub fn publish(&mut self, ui: &egui::Ui, ws: &Snapshot, busy: bool) -> Option<(String, bool)> {
        let mut said = None;
        if !busy && let Some((names, before)) = self.running.take() {
            // A failed Export leaves the workspace as it was, see `execute_export`.
            let there = names.iter().any(|name| ws.contains(name));
            said = Some(if ws.failed || !there {
                let text = "The export failed. The Command Window says why.";
                (text.to_owned(), false)
            } else {
                let text = format!("Exported {} to the workspace", names.join(", "));
                self.names.extend(names.into_iter().filter_map(|name| {
                    let version = ws.version(&name)?;
                    (version > before).then_some((name, version))
                }));
                (text, true)
            });
        }
        self.names
            .retain(|name, version| ws.version(name) == Some(*version));
        let own: std::sync::Arc<[String]> = self.written(ws).into();
        ui.data_mut(|d| d.insert_temp(own_names_id(), own));
        said
    }
}

fn requests_id() -> egui::Id {
    egui::Id::new("app_requests")
}

fn own_names_id() -> egui::Id {
    egui::Id::new("app_own_names")
}

/// Whether an Export to `name` would replace a variable that the app shown
/// now did not write itself.
pub fn replaces_variable(ui: &egui::Ui, name: &str, ws: &Snapshot) -> bool {
    ws.contains(name)
        && !ui
            .data(|d| d.get_temp::<std::sync::Arc<[String]>>(own_names_id()))
            .is_some_and(|own| own.iter().any(|n| n == name))
}

/// An editable output name; shows whether it is valid or replaces a variable.
pub fn name_field(ui: &mut egui::Ui, label: &str, name: &mut String, ws: &Snapshot) {
    let p = crate::tokens::palette(ui.ctx());
    ui.label(label);
    ui.add(
        crate::tokens::input(egui::TextEdit::singleline(name).char_limit(63))
            .desired_width(ui.available_width()),
    );
    if !matrust::files::valid_name(name) {
        ui.label(
            egui::RichText::new("Use a valid variable name")
                .size(crate::tokens::CAPTION)
                .color(p.error),
        );
    } else if let Err(error) = check_export_name(name) {
        ui.label(
            egui::RichText::new(error)
                .size(crate::tokens::CAPTION)
                .color(p.error),
        );
    } else if replaces_variable(ui, name, ws) {
        ui.label(
            egui::RichText::new(format!("Replaces the workspace variable {name}"))
                .size(crate::tokens::CAPTION)
                .color(p.warning),
        );
    } else {
        // The fields after this one keep their ids without the line too.
        ui.skip_ahead_auto_ids(1);
    }
    ui.add_space(crate::tokens::XS);
}

// ---------------------------------------------------------------------------
// The apps of the Apps window

type SaveRequest = (AppKind, String, Option<Array>, Option<(String, Array)>);

/// Open apps, their state, and the workspace view they share.
pub struct Apps {
    pub basic: Host<basic_fitting::BasicFitting>,
    open: Vec<AppKind>,
    pub curve: Host<curve_fitter::CurveFitter>,
    pub pid: Host<pid_tuner::PidTuner>,
    pub signal: Host<signal_analyzer::SignalAnalyzer>,
    pub import: Host<import_tool::ImportTool>,
    pub control: Host<control_system_designer::ControlSystemDesigner>,
    pub lsa: Host<linear_system_analyzer::LinearSystemAnalyzer>,
    pub distribution: Host<distribution_fitter::DistributionFitter>,
    pub explorer: Host<distribution_explorer::DistributionExplorer>,
    pub cleaner: Host<data_cleaner::DataCleaner>,
    pub optimize: Host<optimize_app::Optimize>,
    pub ode: Host<solve_ode_app::SolveOde>,
    pub statistics: Host<data_statistics::DataStatistics>,
    pub image: Host<image_viewer::ImageViewer>,
    pub video: Host<video_viewer::VideoViewer>,
    pub window: Host<window_designer::WindowDesigner>,
    pub spline: Host<spline_tool::SplineTool>,
    pub color: Host<color_thresholder::ColorThresholder>,
    pub classification: classification_learner::ClassificationLearner,
    pub regression: Host<regression_learner::RegressionLearner>,
    pub segmenter: Host<image_segmenter::ImageSegmenter>,
    pub region: Host<image_region_analyzer::ImageRegionAnalyzer>,
    pub batch: image_batch_processor::ImageBatchProcessor,
    pub reducer: Host<model_reducer::ModelReducer>,
    pub sysid: Host<system_identification::SystemIdentification>,
    pub filter: Host<filter_visualizer::FilterVisualizer>,
    pub wavelet: Host<wavelet_denoiser::WaveletDenoiser>,
    pub mra: Host<multires_analyzer::MultiresAnalyzer>,
    pub wavelet_tf: Host<wavelet_tf_analyzer::WaveletTfAnalyzer>,
    pub comparison: Host<comparison_tool::ComparisonTool>,
    pub fuzzy: Host<fuzzy_designer::FuzzyDesigner>,
    pub ber: Host<ber_analysis::BerAnalysis>,
    pub waveform: Host<waveform_generator::WaveformGenerator>,
    pub profiler: Host<profiler_app::Profiler>,
    pub neural_fitting: Host<neural_net_apps::NeuralNet>,
    pub neural_pattern: Host<neural_net_apps::NeuralNet>,
    pub neural_clustering: Host<neural_net_apps::NeuralNet>,
    pub neural_time_series: Host<neural_net_apps::NeuralNet>,
    pub mpc: Host<mpc_designer::MpcDesigner>,
    pub dicom: Host<dicom_browser::DicomBrowser>,
    pub registration: Host<registration_estimator::RegistrationEstimator>,
    pub camera_calibrator: Host<camera_calibrator::CameraCalibrator>,
    pub volume_viewer: Host<volume_viewer::VolumeViewer>,
    pub app_designer: app_designer::AppDesigner,
    pub pde_modeler: Host<pde_modeler::PdeModeler>,
    pub econ_modeler: Host<econometric_modeler::EconometricModeler>,
    pub workspace: Snapshot,
    /// A Generate script click waiting for its file name.
    save_request: Option<SaveRequest>,
    /// The app whose script the worker is saving.
    saving: Option<AppKind>,
    /// Headless tests choose the file instead of the dialog.
    #[cfg(test)]
    pub test_save_path: Option<PathBuf>,
    #[cfg(test)]
    pub test_save_cancelled: bool,
    /// Headless tests answer the Import Tool's file picker: the answer and
    /// how often the picker was shown.
    #[cfg(test)]
    pub test_pick: Option<PathBuf>,
    #[cfg(test)]
    pub test_picks: usize,
}
impl Default for Apps {
    fn default() -> Self {
        Self {
            open: Vec::new(),
            basic: Host::new(basic_fitting::BasicFitting::default()),
            curve: Host::new(curve_fitter::CurveFitter::default()),
            pid: Host::new(pid_tuner::PidTuner::default()),
            signal: Host::new(signal_analyzer::SignalAnalyzer::default()),
            import: Host::new(import_tool::ImportTool::default()),
            control: Host::new(control_system_designer::ControlSystemDesigner::default()),
            lsa: Host::new(linear_system_analyzer::LinearSystemAnalyzer::default()),
            distribution: Host::new(distribution_fitter::DistributionFitter::default()),
            explorer: Host::new(distribution_explorer::DistributionExplorer::default()),
            cleaner: Host::new(data_cleaner::DataCleaner::default()),
            optimize: Host::new(optimize_app::Optimize::default()),
            ode: Host::new(solve_ode_app::SolveOde::default()),
            statistics: Host::new(data_statistics::DataStatistics::default()),
            image: Host::new(image_viewer::ImageViewer::default()),
            video: Host::new(video_viewer::VideoViewer::default()),
            window: Host::new(window_designer::WindowDesigner::default()),
            spline: Host::new(spline_tool::SplineTool::default()),
            color: Host::new(color_thresholder::ColorThresholder::default()),
            classification: classification_learner::ClassificationLearner::default(),
            regression: Host::new(regression_learner::RegressionLearner::default()),
            segmenter: Host::new(image_segmenter::ImageSegmenter::default()),
            region: Host::new(image_region_analyzer::ImageRegionAnalyzer::default()),
            batch: image_batch_processor::ImageBatchProcessor::default(),
            reducer: Host::new(model_reducer::ModelReducer::default()),
            sysid: Host::new(system_identification::SystemIdentification::default()),
            filter: Host::new(filter_visualizer::FilterVisualizer::default()),
            wavelet: Host::new(wavelet_denoiser::WaveletDenoiser::default()),
            mra: Host::new(multires_analyzer::MultiresAnalyzer::default()),
            wavelet_tf: Host::new(wavelet_tf_analyzer::WaveletTfAnalyzer::default()),
            comparison: Host::new(comparison_tool::ComparisonTool::default()),
            fuzzy: Host::new(fuzzy_designer::FuzzyDesigner::default()),
            ber: Host::new(ber_analysis::BerAnalysis::default()),
            waveform: Host::new(waveform_generator::WaveformGenerator::default()),
            profiler: Host::new(profiler_app::Profiler::default()),
            neural_fitting: Host::new(neural_net_apps::NeuralNet::new(
                neural_net_apps::Mode::Fitting,
            )),
            neural_pattern: Host::new(neural_net_apps::NeuralNet::new(
                neural_net_apps::Mode::PatternRecognition,
            )),
            neural_clustering: Host::new(neural_net_apps::NeuralNet::new(
                neural_net_apps::Mode::Clustering,
            )),
            neural_time_series: Host::new(neural_net_apps::NeuralNet::new(
                neural_net_apps::Mode::TimeSeries,
            )),
            mpc: Host::new(mpc_designer::MpcDesigner::default()),
            dicom: Host::new(dicom_browser::DicomBrowser::default()),
            registration: Host::new(registration_estimator::RegistrationEstimator::default()),
            camera_calibrator: Host::new(camera_calibrator::CameraCalibrator::default()),
            volume_viewer: Host::new(volume_viewer::VolumeViewer::default()),
            app_designer: app_designer::AppDesigner::default(),
            pde_modeler: Host::new(pde_modeler::PdeModeler::default()),
            econ_modeler: Host::new(econometric_modeler::EconometricModeler::default()),
            workspace: Snapshot::default(),
            save_request: None,
            saving: None,
            #[cfg(test)]
            test_save_path: None,
            #[cfg(test)]
            test_save_cancelled: false,
            #[cfg(test)]
            test_pick: None,
            #[cfg(test)]
            test_picks: 0,
        }
    }
}
impl Apps {
    pub fn is_open(&self, kind: AppKind) -> bool {
        self.open.contains(&kind)
    }
    pub fn any_open(&self) -> bool {
        !self.open.is_empty()
    }
    pub fn open(&mut self, kind: AppKind) {
        if kind.is_built() && !self.is_open(kind) {
            self.open.push(kind);
        }
    }
    /// Closing keeps the app's inputs for the next open; its run stops.
    pub fn close(&mut self, kind: AppKind) {
        self.open.retain(|k| *k != kind);
        match kind {
            AppKind::MpcDesigner => mpc_designer::stop(&mut self.mpc),
            AppKind::DicomBrowser => dicom_browser::stop(&mut self.dicom),
            AppKind::RegistrationEstimator => registration_estimator::close(&mut self.registration),
            AppKind::CameraCalibrator => camera_calibrator::close(&mut self.camera_calibrator),
            AppKind::VolumeViewer => volume_viewer::close(&mut self.volume_viewer),
            AppKind::AppDesigner => {
                self.app_designer.leaving = None;
                self.app_designer.placing = None;
                self.app_designer.dragging = None;
            }
            AppKind::PdeModeler => pde_modeler::close(&mut self.pde_modeler),
            AppKind::EconometricModeler => econometric_modeler::stop(&mut self.econ_modeler),
            AppKind::CurveFitter => {
                self.curve.runner.stop();
                self.curve.app.stop();
            }
            AppKind::FuzzyLogicDesigner => fuzzy_designer::stop(&mut self.fuzzy),
            AppKind::BitErrorRateAnalysis => {
                self.ber.runner.stop();
                self.ber.app.running = false;
            }
            AppKind::WirelessWaveformGenerator => {
                self.waveform.runner.stop();
                self.waveform.app.running = false;
            }
            AppKind::ComparisonTool => self.comparison.runner.stop(),
            AppKind::NeuralNetFitting => self.neural_fitting.runner.stop(),
            AppKind::NeuralNetPatternRecognition => self.neural_pattern.runner.stop(),
            AppKind::NeuralNetClustering => self.neural_clustering.runner.stop(),
            AppKind::NeuralNetTimeSeries => self.neural_time_series.runner.stop(),
            AppKind::Profiler => {
                self.profiler.runner.stop();
                self.profiler.app.stop();
            }
            AppKind::BasicFitting => self.basic.runner.stop(),
            AppKind::PidTuner => self.pid.runner.stop(),
            AppKind::SignalAnalyzer => self.signal.runner.stop(),
            AppKind::ImportTool => self.import.runner.stop(),
            AppKind::ControlSystemDesigner => self.control.runner.stop(),
            AppKind::LinearSystemAnalyzer => {
                self.lsa.runner.stop();
                self.lsa.app.stop();
            }
            AppKind::DistributionFitter => self.distribution.runner.stop(),
            AppKind::DistributionExplorer => self.explorer.runner.stop(),
            AppKind::DataCleaner => self.cleaner.runner.stop(),
            AppKind::Optimize => {
                self.optimize.runner.stop();
                self.optimize.app.running = false;
            }
            AppKind::SolveOde => self.ode.runner.stop(),
            AppKind::DataStatistics => self.statistics.runner.stop(),
            AppKind::RegressionLearner => self.regression.app.stop(),
            AppKind::ImageViewer => self.image.runner.stop(),
            AppKind::VideoViewer => video_viewer::stop(&mut self.video),
            AppKind::WindowDesigner => self.window.runner.stop(),
            AppKind::SplineTool => self.spline.runner.stop(),
            AppKind::ColorThresholder => self.color.runner.stop(),
            AppKind::ClassificationLearner => self.classification.stop(),
            AppKind::ImageSegmenter => self.segmenter.runner.stop(),
            AppKind::ImageRegionAnalyzer => self.region.runner.stop(),
            AppKind::ImageBatchProcessor => self.batch.close(),
            AppKind::ModelReducer => {
                self.reducer.runner.stop();
                self.reducer.app.stop();
            }
            AppKind::SystemIdentification => self.sysid.runner.stop(),
            AppKind::FilterVisualizer => self.filter.runner.stop(),
            AppKind::WaveletDenoiser => self.wavelet.runner.stop(),
            AppKind::MultiresAnalyzer => self.mra.runner.stop(),
            AppKind::WaveletTfAnalyzer => self.wavelet_tf.runner.stop(),
        }
    }
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        kind: AppKind,
        busy: bool,
        action: &mut Option<Action>,
    ) {
        // Nothing said about the app drawn before holds for this one.
        ui.data_mut(|d| {
            d.remove::<std::sync::Arc<[String]>>(own_names_id());
            d.remove::<std::sync::Arc<[String]>>(requests_id());
        });
        match kind {
            AppKind::DicomBrowser => {
                dicom_browser::show(&mut self.dicom, ui, &self.workspace, busy, action)
            }
            AppKind::RegistrationEstimator => registration_estimator::show(
                &mut self.registration,
                ui,
                &self.workspace,
                busy,
                action,
            ),
            AppKind::VolumeViewer => {
                volume_viewer::show(&mut self.volume_viewer, ui, &self.workspace, busy, action)
            }
            AppKind::AppDesigner => self.app_designer.show(ui, busy, action),
            AppKind::PdeModeler => {
                pde_modeler::show(&mut self.pde_modeler, ui, &self.workspace, busy, action)
            }
            AppKind::CameraCalibrator => camera_calibrator::show(
                &mut self.camera_calibrator,
                ui,
                &self.workspace,
                busy,
                action,
            ),
            AppKind::MpcDesigner => {
                mpc_designer::show(&mut self.mpc, ui, &self.workspace, busy, action)
            }
            AppKind::EconometricModeler => {
                econometric_modeler::show(&mut self.econ_modeler, ui, &self.workspace, busy, action)
            }
            AppKind::ComparisonTool => {
                comparison_tool::show(&mut self.comparison, ui, &self.workspace, busy, action)
            }
            AppKind::ClassificationLearner => {
                self.classification.show(ui, &self.workspace, busy, action)
            }
            AppKind::BasicFitting => {
                basic_fitting::show(&mut self.basic, ui, &self.workspace, busy, action)
            }
            AppKind::RegressionLearner => {
                regression_learner::show(&mut self.regression, ui, &self.workspace, busy, action)
            }
            AppKind::BitErrorRateAnalysis => {
                ber_analysis::show(&mut self.ber, ui, &self.workspace, busy, action)
            }
            AppKind::WirelessWaveformGenerator => {
                waveform_generator::show(&mut self.waveform, ui, &self.workspace, busy, action)
            }
            AppKind::FuzzyLogicDesigner => {
                fuzzy_designer::show(&mut self.fuzzy, ui, &self.workspace, busy, action);
            }
            AppKind::Profiler => {
                profiler_app::show(&mut self.profiler, ui, &self.workspace, busy, action);
            }
            AppKind::CurveFitter => self.curve.show(ui, &self.workspace, busy, action),
            AppKind::NeuralNetFitting => {
                neural_net_apps::show(&mut self.neural_fitting, ui, &self.workspace, busy, action)
            }
            AppKind::NeuralNetPatternRecognition => {
                neural_net_apps::show(&mut self.neural_pattern, ui, &self.workspace, busy, action)
            }
            AppKind::NeuralNetClustering => neural_net_apps::show(
                &mut self.neural_clustering,
                ui,
                &self.workspace,
                busy,
                action,
            ),
            AppKind::NeuralNetTimeSeries => neural_net_apps::show(
                &mut self.neural_time_series,
                ui,
                &self.workspace,
                busy,
                action,
            ),
            AppKind::PidTuner => self.pid.show(ui, &self.workspace, busy, action),
            AppKind::SignalAnalyzer => self.signal.show(ui, &self.workspace, busy, action),
            AppKind::VideoViewer => {
                video_viewer::show(&mut self.video, ui, &self.workspace, busy, action)
            }
            AppKind::ImageViewer => {
                image_viewer::show(&mut self.image, ui, &self.workspace, busy, action)
            }
            AppKind::WindowDesigner => self.window.show(ui, &self.workspace, busy, action),
            AppKind::SplineTool => {
                self.spline.app.running = self.spline.running();
                self.spline.show(ui, &self.workspace, busy, action)
            }
            AppKind::ColorThresholder => {
                color_thresholder::show(&mut self.color, ui, &self.workspace, busy, action)
            }
            AppKind::ImportTool => self.import.show(ui, &self.workspace, busy, action),
            AppKind::ControlSystemDesigner => self.control.show(ui, &self.workspace, busy, action),
            AppKind::LinearSystemAnalyzer => self.lsa.show(ui, &self.workspace, busy, action),
            AppKind::DistributionFitter => {
                self.distribution.show(ui, &self.workspace, busy, action)
            }
            AppKind::DistributionExplorer => {
                distribution_explorer::show(&mut self.explorer, ui, &self.workspace, busy, action)
            }
            AppKind::DataCleaner => self.cleaner.show(ui, &self.workspace, busy, action),
            AppKind::Optimize => {
                self.optimize.set_folder(self.workspace.folder.as_deref());
                self.optimize.app.running = self.optimize.running();
                self.optimize.show(ui, &self.workspace, busy, action)
            }
            AppKind::SolveOde => {
                // The view offers Stop and a stiffness hint while solving.
                let running = self.ode.running();
                self.ode.app.set_running(running);
                self.ode.show(ui, &self.workspace, busy, action)
            }
            AppKind::DataStatistics => {
                data_statistics::show(&mut self.statistics, ui, &self.workspace, busy, action)
            }
            AppKind::ImageSegmenter => {
                // The Inputs column offers Stop while the steps compute.
                self.segmenter.app.running = self.segmenter.running();
                self.segmenter.show(ui, &self.workspace, busy, action)
            }
            AppKind::ImageRegionAnalyzer => {
                self.region.app.running = self.region.running();
                self.region.show(ui, &self.workspace, busy, action)
            }
            AppKind::ImageBatchProcessor => self.batch.show(ui, &self.workspace, busy, action),
            AppKind::ModelReducer => {
                // The Inputs column offers Stop while the reductions compute.
                self.reducer.app.running = self.reducer.running();
                self.reducer.show(ui, &self.workspace, busy, action)
            }
            AppKind::SystemIdentification => {
                // The main view offers Stop while the models are estimated.
                self.sysid.app.running = self.sysid.running();
                self.sysid.show(ui, &self.workspace, busy, action)
            }
            AppKind::FilterVisualizer => {
                filter_visualizer::show(&mut self.filter, ui, &self.workspace, busy, action)
            }
            AppKind::WaveletDenoiser => {
                // The Inputs column offers Stop while the signal is denoised.
                self.wavelet.app.running = self.wavelet.running();
                self.wavelet.show(ui, &self.workspace, busy, action)
            }
            AppKind::MultiresAnalyzer => {
                // The main view offers Stop while the decomposition runs.
                self.mra.app.running = self.mra.running();
                self.mra.show(ui, &self.workspace, busy, action)
            }
            AppKind::WaveletTfAnalyzer => {
                // The Inputs column offers Stop while the transform computes.
                self.wavelet_tf.app.running = self.wavelet_tf.running();
                self.wavelet_tf.show(ui, &self.workspace, busy, action);
                if std::mem::take(&mut self.wavelet_tf.app.stop_requested) {
                    self.wavelet_tf.runner.stop();
                }
            }
        }
    }
    pub fn status(&self, kind: AppKind) -> Option<(String, AppStatus)> {
        match kind {
            AppKind::MpcDesigner => Some(self.mpc.status()),
            AppKind::DicomBrowser => Some(self.dicom.status()),
            AppKind::RegistrationEstimator => Some(self.registration.status()),
            AppKind::CameraCalibrator => Some(self.camera_calibrator.status()),
            AppKind::VolumeViewer => Some(self.volume_viewer.status()),
            AppKind::AppDesigner => None,
            AppKind::PdeModeler => Some(self.pde_modeler.status()),
            AppKind::EconometricModeler => Some(self.econ_modeler.status()),
            AppKind::ComparisonTool => Some(self.comparison.status()),
            AppKind::FuzzyLogicDesigner => Some(self.fuzzy.status()),
            AppKind::BitErrorRateAnalysis => Some(self.ber.status()),
            AppKind::WirelessWaveformGenerator => Some(self.waveform.status()),
            AppKind::Profiler => Some(self.profiler.status()),
            AppKind::NeuralNetFitting => Some(self.neural_fitting.status()),
            AppKind::NeuralNetPatternRecognition => Some(self.neural_pattern.status()),
            AppKind::NeuralNetClustering => Some(self.neural_clustering.status()),
            AppKind::NeuralNetTimeSeries => Some(self.neural_time_series.status()),
            AppKind::BasicFitting => Some(self.basic.status()),
            AppKind::CurveFitter => Some(self.curve.status()),
            AppKind::PidTuner => Some(self.pid.status()),
            AppKind::SignalAnalyzer => Some(self.signal.status()),
            AppKind::ImportTool => Some(self.import.status()),
            AppKind::ControlSystemDesigner => Some(self.control.status()),
            AppKind::LinearSystemAnalyzer => Some(self.lsa.status()),
            AppKind::DistributionFitter => Some(self.distribution.status()),
            AppKind::DistributionExplorer => Some(self.explorer.status()),
            AppKind::DataCleaner => Some(self.cleaner.status()),
            AppKind::Optimize => Some(self.optimize.status()),
            AppKind::SolveOde => Some(self.ode.status()),
            AppKind::DataStatistics => Some(self.statistics.status()),
            AppKind::RegressionLearner => Some(regression_learner::status(&self.regression)),
            AppKind::ImageViewer => Some(self.image.status()),
            AppKind::VideoViewer => Some(self.video.status()),
            AppKind::WindowDesigner => Some(self.window.status()),
            AppKind::SplineTool => Some(self.spline.status()),
            AppKind::ColorThresholder => Some(self.color.status()),
            AppKind::ClassificationLearner => Some(self.classification.status()),
            AppKind::ImageSegmenter => Some(self.segmenter.status()),
            AppKind::ImageRegionAnalyzer => Some(self.region.status()),
            AppKind::ImageBatchProcessor => Some(self.batch.status()),
            AppKind::ModelReducer => Some(self.reducer.status()),
            AppKind::SystemIdentification => Some(self.sysid.status()),
            AppKind::FilterVisualizer => Some(self.filter.status()),
            AppKind::WaveletDenoiser => Some(self.wavelet.status()),
            AppKind::MultiresAnalyzer => Some(self.mra.status()),
            AppKind::WaveletTfAnalyzer => Some(self.wavelet_tf.status()),
        }
    }
    /// The Apps action row: the app's last message (its commands live in OUTPUT).
    pub fn commands(&mut self, ui: &mut egui::Ui, kind: AppKind) {
        let message = match kind {
            AppKind::MpcDesigner => self.mpc.message.as_str(),
            AppKind::DicomBrowser => self.dicom.message.as_str(),
            AppKind::RegistrationEstimator => self.registration.message.as_str(),
            AppKind::CameraCalibrator => self.camera_calibrator.message.as_str(),
            AppKind::VolumeViewer => "",
            AppKind::AppDesigner => "",
            AppKind::PdeModeler => self.pde_modeler.message.as_str(),
            AppKind::EconometricModeler => self.econ_modeler.message.as_str(),
            AppKind::ComparisonTool => self.comparison.message.as_str(),
            AppKind::FuzzyLogicDesigner => self.fuzzy.message.as_str(),
            AppKind::BitErrorRateAnalysis => self.ber.message.as_str(),
            AppKind::WirelessWaveformGenerator => self.waveform.message.as_str(),
            AppKind::Profiler => self.profiler.message.as_str(),
            AppKind::NeuralNetFitting => self.neural_fitting.message.as_str(),
            AppKind::NeuralNetPatternRecognition => self.neural_pattern.message.as_str(),
            AppKind::NeuralNetClustering => self.neural_clustering.message.as_str(),
            AppKind::NeuralNetTimeSeries => self.neural_time_series.message.as_str(),
            AppKind::BasicFitting => self.basic.message.as_str(),
            AppKind::CurveFitter => self.curve.message.as_str(),
            AppKind::PidTuner => self.pid.message.as_str(),
            AppKind::SignalAnalyzer => self.signal.message.as_str(),
            AppKind::ImportTool => self.import.message.as_str(),
            AppKind::ControlSystemDesigner => self.control.message.as_str(),
            AppKind::LinearSystemAnalyzer => self.lsa.message.as_str(),
            AppKind::DistributionFitter => self.distribution.message.as_str(),
            AppKind::DistributionExplorer => self.explorer.message.as_str(),
            AppKind::DataCleaner => self.cleaner.message.as_str(),
            AppKind::Optimize => self.optimize.message.as_str(),
            AppKind::SolveOde => self.ode.message.as_str(),
            AppKind::DataStatistics => self.statistics.message.as_str(),
            // Shown once: below the buttons of OUTPUT, or in the status line.
            AppKind::RegressionLearner | AppKind::ClassificationLearner => "",
            AppKind::ImageViewer => self.image.message.as_str(),
            AppKind::VideoViewer => self.video.message.as_str(),
            AppKind::WindowDesigner => self.window.message.as_str(),
            AppKind::SplineTool => self.spline.message.as_str(),
            AppKind::ColorThresholder => self.color.message.as_str(),
            AppKind::ImageSegmenter => self.segmenter.message.as_str(),
            AppKind::ImageRegionAnalyzer => self.region.message.as_str(),
            AppKind::ImageBatchProcessor => self.batch.message.as_str(),
            AppKind::ModelReducer => self.reducer.message.as_str(),
            AppKind::SystemIdentification => self.sysid.message.as_str(),
            AppKind::FilterVisualizer => self.filter.message.as_str(),
            AppKind::WaveletDenoiser => self.wavelet.message.as_str(),
            AppKind::MultiresAnalyzer => self.mra.message.as_str(),
            AppKind::WaveletTfAnalyzer => self.wavelet_tf.message.as_str(),
        };
        let p = crate::tokens::palette(ui.ctx());
        ui.add(egui::Label::new(egui::RichText::new(message).color(p.text_muted)).truncate());
    }
    fn set_saving(&mut self, kind: AppKind, saving: bool, message: String) {
        match kind {
            AppKind::DicomBrowser => {
                self.dicom.saving = saving;
                self.dicom.message = message;
            }
            AppKind::RegistrationEstimator => {
                self.registration.saving = saving;
                self.registration.message = message;
            }
            AppKind::VolumeViewer => {
                self.volume_viewer.saving = saving;
                self.volume_viewer.message = message;
            }
            AppKind::AppDesigner => {
                self.app_designer.saving = saving;
                if saving {
                    self.app_designer.set_notice(message);
                } else if !message.is_empty() {
                    self.app_designer.set_error(message);
                }
            }
            AppKind::PdeModeler => {
                self.pde_modeler.saving = saving;
                self.pde_modeler.message = message;
            }
            AppKind::CameraCalibrator => {
                self.camera_calibrator.saving = saving;
                self.camera_calibrator.message = message;
            }
            AppKind::MpcDesigner => {
                self.mpc.saving = saving;
                self.mpc.message = message;
            }
            AppKind::EconometricModeler => {
                self.econ_modeler.saving = saving;
                self.econ_modeler.message = message;
            }
            AppKind::ComparisonTool => {
                self.comparison.saving = saving;
                self.comparison.message = message;
            }
            AppKind::NeuralNetFitting => {
                self.neural_fitting.saving = saving;
                self.neural_fitting.message = message;
            }
            AppKind::NeuralNetPatternRecognition => {
                self.neural_pattern.saving = saving;
                self.neural_pattern.message = message;
            }
            AppKind::NeuralNetClustering => {
                self.neural_clustering.saving = saving;
                self.neural_clustering.message = message;
            }
            AppKind::NeuralNetTimeSeries => {
                self.neural_time_series.saving = saving;
                self.neural_time_series.message = message;
            }
            AppKind::BitErrorRateAnalysis => {
                self.ber.saving = saving;
                self.ber.message = message;
            }
            AppKind::WirelessWaveformGenerator => {
                self.waveform.saving = saving;
                self.waveform.message = message;
            }
            AppKind::FuzzyLogicDesigner => {
                self.fuzzy.saving = saving;
                self.fuzzy.message = message;
            }
            AppKind::Profiler => {
                self.profiler.saving = saving;
                self.profiler.message = message;
            }
            AppKind::ColorThresholder => {
                self.color.saving = saving;
                self.color.message = message;
            }
            AppKind::ClassificationLearner => self.classification.set_saving(saving, message),
            AppKind::BasicFitting => {
                self.basic.saving = saving;
                self.basic.message = message;
            }
            AppKind::RegressionLearner => {
                self.regression.saving = saving;
                self.regression.message = message;
            }
            AppKind::VideoViewer => {
                self.video.saving = saving;
                self.video.message = message;
            }
            AppKind::ImageViewer => {
                self.image.saving = saving;
                self.image.message = message;
            }
            AppKind::SplineTool => {
                self.spline.saving = saving;
                self.spline.message = message;
            }
            AppKind::WindowDesigner => {
                self.window.saving = saving;
                self.window.message = message;
            }
            AppKind::CurveFitter => {
                self.curve.saving = saving;
                self.curve.message = message;
            }
            AppKind::PidTuner => {
                self.pid.saving = saving;
                self.pid.message = message;
            }
            AppKind::SignalAnalyzer => {
                self.signal.saving = saving;
                self.signal.message = message;
            }
            AppKind::ImportTool => {
                self.import.saving = saving;
                self.import.message = message;
            }
            AppKind::ControlSystemDesigner => {
                self.control.saving = saving;
                self.control.message = message;
            }
            AppKind::LinearSystemAnalyzer => {
                self.lsa.saving = saving;
                self.lsa.message = message;
            }
            AppKind::DistributionFitter => {
                self.distribution.saving = saving;
                self.distribution.message = message;
            }
            AppKind::DistributionExplorer => {
                self.explorer.saving = saving;
                self.explorer.message = message;
            }
            AppKind::DataStatistics => {
                self.statistics.saving = saving;
                self.statistics.message = message;
            }
            AppKind::DataCleaner => {
                self.cleaner.saving = saving;
                self.cleaner.message = message;
            }
            AppKind::Optimize => {
                self.optimize.saving = saving;
                self.optimize.message = message;
            }
            AppKind::SolveOde => {
                self.ode.saving = saving;
                self.ode.message = message;
            }
            AppKind::ImageSegmenter => {
                self.segmenter.saving = saving;
                self.segmenter.message = message;
            }
            AppKind::ImageRegionAnalyzer => {
                self.region.saving = saving;
                self.region.message = message;
            }
            AppKind::ImageBatchProcessor => {
                self.batch.saving = saving;
                self.batch.message = message;
            }
            AppKind::ModelReducer => {
                self.reducer.saving = saving;
                self.reducer.message = message;
            }
            AppKind::SystemIdentification => {
                self.sysid.saving = saving;
                self.sysid.message = message;
            }
            AppKind::FilterVisualizer => {
                self.filter.saving = saving;
                self.filter.message = message;
            }
            AppKind::WaveletDenoiser => {
                self.wavelet.saving = saving;
                self.wavelet.message = message;
            }
            AppKind::MultiresAnalyzer => {
                self.mra.saving = saving;
                self.mra.message = message;
            }
            AppKind::WaveletTfAnalyzer => {
                self.wavelet_tf.saving = saving;
                self.wavelet_tf.message = message;
            }
        }
    }
    /// The app whose save just finished, if the finished save was an app's.
    pub fn take_saving(&mut self) -> Option<AppKind> {
        self.saving.take()
    }
}

// ---------------------------------------------------------------------------
// Desktop glue: workspace view and Generate script

impl crate::Workspace {
    /// Keeps the open apps' view of the workspace current.
    pub(super) fn sync_app_workspace(&mut self) {
        if self.toolkits.apps.any_open() {
            self.toolkits.apps.workspace.sync(&self.variables);
            self.toolkits
                .apps
                .workspace
                .set_folder(Some(self.folder.clone()));
            self.toolkits.apps.basic.app.sync_figures(&self.all_figures);
            if self.toolkits.apps.is_open(AppKind::DataStatistics) {
                self.toolkits
                    .apps
                    .statistics
                    .app
                    .sync_figures(&self.all_figures);
            }
        }
    }

    /// Generate script: the file name is chosen at the end of the frame.
    pub(super) fn queue_app_script_save(&mut self, kind: AppKind, script: String) {
        self.queue_app_script_save_with_volume(kind, script, None, None);
    }

    pub(super) fn queue_app_script_save_with_volume(
        &mut self,
        kind: AppKind,
        script: String,
        volume: Option<Array>,
        labels: Option<(String, Array)>,
    ) {
        if self.busy || self.toolkits.apps.saving.is_some() {
            self.toolkits.apps.set_saving(
                kind,
                false,
                "Wait for the running command to finish, then generate the script".into(),
            );
            return;
        }
        self.toolkits.apps.save_request = Some((kind, script, volume, labels));
    }

    /// Asks for the file and saves through the worker (`atomic_write`), the
    /// Filter Designer's path.
    pub(super) fn finish_app_script_save(&mut self, ctx: &egui::Context) {
        if ctx.will_discard() {
            return;
        }
        let Some((kind, script, volume, labels)) = self.toolkits.apps.save_request.take() else {
            return;
        };
        if self.busy {
            return;
        }
        let chosen_report = if kind == AppKind::ComparisonTool {
            self.toolkits.apps.comparison.app.report_path.take()
        } else if kind == AppKind::AppDesigner {
            let save_as = std::mem::take(&mut self.toolkits.apps.app_designer.save_as_requested);
            if let Some(pending) = self.toolkits.apps.app_designer.pending_save_path.take() {
                let resolved = if pending.is_absolute() {
                    pending
                } else {
                    self.folder.join(pending)
                };
                Some(resolved)
            } else if save_as {
                None
            } else {
                self.toolkits.apps.app_designer.file_path.clone()
            }
        } else {
            None
        };
        let report = kind == AppKind::ComparisonTool && chosen_report.is_some();
        let path = if let Some(path) = chosen_report {
            path
        } else if kind == AppKind::AppDesigner {
            match self.pick_app_designer_save_path() {
                Ok(Some(path)) => path,
                Ok(None) => {
                    self.toolkits.apps.app_designer.on_save_cancelled();
                    return;
                }
                Err(reason) => {
                    let default_path = self.folder.join(format!(
                        "{}.m",
                        self.toolkits.apps.app_designer.model.class_name
                    ));
                    self.toolkits
                        .apps
                        .app_designer
                        .open_save_path_fallback(default_path, reason);
                    return;
                }
            }
        } else if let Some(path) = self.pick_app_script_path(kind) {
            path
        } else {
            return;
        };
        let script = if kind == AppKind::AppDesigner {
            match app_designer::prepare_save_code(&mut self.toolkits.apps.app_designer, &path) {
                Ok(code) => code,
                Err(err) => {
                    self.toolkits.apps.app_designer.on_save_error(err);
                    return;
                }
            }
        } else {
            script
        };
        self.submit(crate::worker::Job::SaveDesign(Box::new(
            crate::designer_output::Save {
                script,
                path,
                volume,
                labels,
            },
        )));
        if self.busy {
            self.toolkits.apps.saving = Some(kind);
            if report {
                self.toolkits
                    .apps
                    .set_saving(kind, true, "Saving the comparison report…".into());
                self.status = "Saving the comparison report…".into();
            } else {
                self.toolkits
                    .apps
                    .set_saving(kind, true, "Saving the script…".into());
                self.status = format!("Saving the {} script…", kind.label());
            }
        } else {
            let error = self.status.clone();
            self.toolkits.apps.set_saving(kind, false, error);
        }
    }

    /// The worker finished saving an app's script.
    pub(super) fn complete_app_script_save(
        &mut self,
        kind: AppKind,
        result: matrust::Result<PathBuf>,
    ) {
        if result.is_ok() {
            self.refresh_folder();
        }
        if kind == AppKind::ComparisonTool {
            self.toolkits.apps.comparison.run_error = result.as_ref().err().cloned();
        }
        if kind == AppKind::AppDesigner {
            match result {
                Ok(path) => {
                    self.toolkits.apps.app_designer.on_saved(path.clone());
                    self.status = self.toolkits.apps.app_designer.message.clone();
                    let run_after =
                        std::mem::take(&mut self.toolkits.apps.app_designer.run_after_save);
                    let leave_after = self.toolkits.apps.app_designer.leave_after_save.take();
                    if run_after {
                        let class_name = self.toolkits.apps.app_designer.model.class_name.clone();
                        let dir = path
                            .parent()
                            .map(std::path::Path::to_path_buf)
                            .unwrap_or_else(|| self.folder.clone());
                        self.submit(crate::worker::Job::ScriptInFolder(class_name.clone(), dir));
                        self.toolkits.apps.app_designer.starting = self.busy.then_some(class_name);
                    }
                    match leave_after {
                        Some(app_designer::Leaving::Close) => {
                            self.close_tool_tab(crate::toolkits::Tool::App(AppKind::AppDesigner));
                        }
                        Some(app_designer::Leaving::Replace(launch)) => {
                            self.toolkits.apps.app_designer.open_launch(*launch);
                        }
                        None => {}
                    }
                }
                Err(error) => {
                    self.status = error.clone();
                    self.toolkits.apps.app_designer.on_save_error(error);
                }
            }
            return;
        }
        let message = match result {
            Ok(path) => format!("Saved {}", crate::path_label::display(&path)),
            Err(error) => error,
        };
        self.status = message.clone();
        self.toolkits.apps.set_saving(kind, false, message);
    }

    /// The file for the app; `None` when the dialog was cancelled, and the reason
    /// when none could be opened.
    fn pick_app_designer_save_path(&mut self) -> Result<Option<PathBuf>, String> {
        #[cfg(test)]
        {
            if std::mem::take(&mut self.toolkits.apps.test_save_cancelled) {
                return Ok(None);
            }
            self.toolkits
                .apps
                .test_save_path
                .take()
                .map(Some)
                .ok_or_else(|| "no native save dialog available".to_string())
        }
        #[cfg(not(test))]
        {
            let name = format!("{}.m", self.toolkits.apps.app_designer.model.class_name);
            let picked = crate::file_dialogs::FileDialog::new()
                .add_filter("MATLAB script (*.m)", &["m"])
                .add_filter("MatRust script (*.mr)", &["mr"])
                .set_directory(&self.folder)
                .set_file_name(&name)
                .save_file();
            if picked.is_none() && crate::file_dialogs::take_missing() {
                return Err("zenity and the desktop portal are missing".into());
            }
            Ok(picked)
        }
    }

    fn pick_app_script_path(&mut self, kind: AppKind) -> Option<PathBuf> {
        #[cfg(test)]
        {
            let _ = kind;
            self.toolkits.apps.test_save_path.take()
        }
        #[cfg(not(test))]
        {
            let default_name = if kind == AppKind::AppDesigner {
                format!("{}.m", self.toolkits.apps.app_designer.model.class_name)
            } else {
                kind.script_file().to_string()
            };
            crate::file_dialogs::FileDialog::new()
                .add_filter("MATLAB script (*.m)", &["m"])
                .add_filter("MatRust script (*.mr)", &["mr"])
                .set_directory(&self.folder)
                .set_file_name(&default_name)
                .save_file()
        }
    }
}

/// Export's desktop transaction. A return or cancellation can bypass a script's
/// catch block, so only publish the candidate after an appended completion mark.
/// Engine snapshots share immutable array storage, as Filter Designer Apply does.
/// Export puts variables into the workspace; the drawing lines of a script are
/// for the saved file, so the open figures stay as they are.
pub(crate) fn execute_export(
    engine: &mut matrust::Engine,
    script: &str,
) -> matrust::Result<matrust::Execution> {
    let figure = engine.figure.clone();
    let others = engine.other_figures.clone();
    let current = engine.current_figure;
    execute_export_then(engine, script, |candidate| {
        candidate.figure = figure;
        candidate.other_figures = others;
        candidate.current_figure = current;
        candidate.take_closed_figures();
        candidate.take_figure_file_events();
        Ok(())
    })
}

/// The same transaction for "Apply to figure": the drawing is published too.
pub(crate) fn execute_apply(
    engine: &mut matrust::Engine,
    script: &str,
) -> matrust::Result<matrust::Execution> {
    execute_export_then(engine, script, |_| Ok(()))
}

/// Attach any captured workspace data to the candidate before publishing it.
fn execute_export_then(
    engine: &mut matrust::Engine,
    script: &str,
    finish: impl FnOnce(&mut matrust::Engine) -> matrust::Result<()>,
) -> matrust::Result<matrust::Execution> {
    let mut candidate = engine.clone();
    candidate.remove_array("mrexp_complete");
    let (body, functions) = script_sections(script);
    let output = candidate.execute(&format!("{body}\nmrexp_complete = 1;\n{functions}"))?;
    matrust::dsp::check_cancel(&engine.cancellation())?;
    if !candidate.contains_array("mrexp_complete") {
        return Err("Export stopped before completing; workspace restored".into());
    }
    candidate.remove_array("mrexp_complete");
    finish(&mut candidate)?;
    matrust::dsp::check_cancel(&engine.cancellation())?;
    *engine = candidate;
    Ok(output)
}

/// `script` wrapped so that an error restores every name in `exported` to
/// its value before the run (or clears it when it did not exist), then
/// rethrows. The error stays in `matrust_export_error`.
pub(crate) fn all_or_nothing(script: &str, exported: &[String]) -> String {
    wrap_export(script, exported, &[])
}

/// `all_or_nothing` that also clears the variables in `helpers`, after a good
/// run and after an error.
pub(crate) fn wrap_export(script: &str, exported: &[String], helpers: &[String]) -> String {
    if exported.is_empty() {
        return script.to_string();
    }
    let (script, definitions) = script_sections(script);
    let n = exported.len();
    let mut out = format!("mrexp_had = false(1, {n}); mrexp_old = cell(1, {n});\n");
    for (i, name) in exported.iter().enumerate() {
        let k = i + 1;
        out += &format!(
            "if exist('{name}', 'var') == 1, mrexp_had({k}) = true; mrexp_old{{{k}}} = {name}; end\n"
        );
    }
    out += "try\n";
    out += script.trim_end();
    // Some scripts already end with their own `clear`: do not say it twice.
    let cleared: Vec<&str> = script
        .trim_end()
        .lines()
        .next_back()
        .and_then(|line| line.strip_prefix("clear "))
        .map(|names| names.split_whitespace().collect())
        .unwrap_or_default();
    let left: Vec<&str> = helpers
        .iter()
        .map(String::as_str)
        .filter(|name| !cleared.contains(name))
        .collect();
    out += "\n";
    if !left.is_empty() {
        out += &format!("clear {}\n", left.join(" "));
    }
    out += "catch matrust_export_error\n";
    if !helpers.is_empty() {
        out += &format!("clear {}\n", helpers.join(" "));
    }
    for (i, name) in exported.iter().enumerate() {
        let k = i + 1;
        out += &format!(
            "if mrexp_had({k}), {name} = mrexp_old{{{k}}}; elseif exist('{name}', 'var') == 1, clear {name}; end\n"
        );
    }
    out += "clear mrexp_had mrexp_old\nrethrow(matrust_export_error)\nend\nclear mrexp_had mrexp_old\n";
    out += &definitions;
    out
}

/// The variables a script sets besides the exported ones. Only the exported
/// ones may stay in the workspace after Export. A name the workspace held
/// before is the user's and is not in the list.
pub(crate) fn helper_names(script: &str, exported: &[String], ws: &Snapshot) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    if let Ok(statements) = matrust::syntax::parse(script) {
        assigned_names(&statements, &mut names);
    }
    names.retain(|name| !exported.contains(name) && !ws.contains(name));
    names.into_iter().collect()
}

fn assigned_names(
    statements: &[matrust::syntax::Statement],
    names: &mut std::collections::BTreeSet<String>,
) {
    use matrust::syntax::StatementKind as Kind;
    for statement in statements {
        match &statement.kind {
            Kind::Evaluate(e) => {
                names.extend(e.targets.iter().flatten().cloned());
                names.extend(e.indexed_target.iter().map(|(name, _)| name.clone()));
                names.extend(e.path_target.iter().map(|(name, _)| name.clone()));
            }
            Kind::For { name, body, .. } | Kind::ParFor { name, body, .. } => {
                names.insert(name.clone());
                assigned_names(body, names);
            }
            Kind::While { body, .. } | Kind::SerialBlock { body, .. } => {
                assigned_names(body, names);
            }
            Kind::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    assigned_names(&branch.body, names);
                }
                assigned_names(otherwise, names);
            }
            Kind::Switch {
                cases, otherwise, ..
            } => {
                for case in cases {
                    assigned_names(&case.body, names);
                }
                assigned_names(otherwise, names);
            }
            Kind::Try {
                body,
                error,
                handler,
            } => {
                assigned_names(body, names);
                names.extend(error.iter().cloned());
                assigned_names(handler, names);
            }
            Kind::Declaration { .. }
            | Kind::Function(_)
            | Kind::Break
            | Kind::Continue
            | Kind::Return => (),
        }
    }
}

/// Local functions belong at the script's top level, outside Export's try/catch.
/// The parser supplies byte ranges, so quoted text/comments cannot be mistaken
/// for declarations. Non-function code stays byte-for-byte unchanged.
fn script_sections(script: &str) -> (String, String) {
    let Ok(statements) = matrust::syntax::parse(script) else {
        return (script.into(), String::new());
    };
    let mut body = script.as_bytes().to_vec();
    let mut definitions = String::new();
    for statement in statements {
        if matches!(statement.kind, matrust::syntax::StatementKind::Function(_)) {
            definitions.push_str(&script[statement.span.clone()]);
            definitions.push('\n');
            for byte in &mut body[statement.span] {
                if *byte != b'\n' && *byte != b'\r' {
                    *byte = b' ';
                }
            }
        }
    }
    (
        String::from_utf8(body).expect("replacing complete parsed statements preserves UTF-8"),
        definitions,
    )
}

/// A script split before its local functions: the first line that starts
/// with `function` and everything after it (empty when there are none).
pub(crate) fn split_local_functions(script: &str) -> (&str, &str) {
    let mut start = 0;
    for line in script.split_inclusive('\n') {
        let word = line
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next();
        if word == Some("function") {
            return script.split_at(start);
        }
        start += line.len();
    }
    (script, "")
}
