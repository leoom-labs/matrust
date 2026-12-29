//! Apps menu commands. The desktop worker collects requests during a job.
//! Only imtool/imageViewer take inputs: their image travels as a separate
//! pending payload next to the (cheap, `Copy`) launch records.
use super::host_io::ToolTab;
use super::{Engine, Execution, Value};
use crate::{Array, Result};
use std::{cell::RefCell, marker::PhantomData, path::PathBuf, rc::Rc};

/// Initial zoom of the Image Viewer (imtool 'InitialMagnification').
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Magnification {
    /// 100 % when the image fits the view, else fit (the imtool default).
    Adaptive,
    Fit,
    /// Percent of the image's pixel size.
    Percent(f64),
}

#[derive(Clone, Debug)]
pub enum ImageSource {
    /// The call's array (shared storage, never a workspace variable).
    Array(Array),
    /// A resolved image file; the viewer reads it (and its colormap) itself.
    File(PathBuf),
}

/// imtool(...) / imageViewer(...) arguments, checked at the call.
#[derive(Clone, Debug)]
pub struct ImageLaunch {
    pub source: ImageSource,
    /// Colormap of an indexed image (X,cmap or 'Colormap' with X), m-by-3 double.
    pub map: Option<Array>,
    /// 'Colormap' for a one-plane intensity image, m-by-3 double.
    pub colormap: Option<Array>,
    /// Display range of a one-plane intensity image; None = class range.
    pub display_range: Option<[f64; 2]>,
    pub magnification: Magnification,
    /// 'Interpolation','bilinear' (the viewer always draws nearest pixels).
    pub bilinear: bool,
}

/// Everything one job asked of the desktop windows, in order of last use.
#[derive(Debug, Default)]
pub struct Requests {
    pub launches: Vec<Launch>,
    /// Payload of the last Image Viewer launch with inputs; a later launch
    /// without inputs keeps it.
    pub image: Option<ImageLaunch>,
}

impl std::ops::Deref for Requests {
    type Target = [Launch];
    fn deref(&self) -> &[Launch] {
        &self.launches
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    App(ToolTab),
    RandomSamples,
    AppsHome,
}

impl Launch {
    pub(super) fn for_name(name: &str) -> Option<Self> {
        let tab = match name {
            "signalAnalyzer" => ToolTab::SignalAnalyzer,
            "fvtool" => ToolTab::FilterVisualizer,
            "windowDesigner" => ToolTab::WindowDesigner,
            "signalMultiresolutionAnalyzer" => ToolTab::MultiresAnalyzer,
            "waveletSignalDenoiser" => ToolTab::WaveletDenoiser,
            "waveletTimeFrequencyAnalyzer" => ToolTab::WaveletTfAnalyzer,
            "pidTuner" => ToolTab::PidTuner,
            "controlSystemDesigner" => ToolTab::ControlSystemDesigner,
            "linearSystemAnalyzer" => ToolTab::LinearSystemAnalyzer,
            "modelReducer" => ToolTab::ModelReducer,
            "systemIdentification" => ToolTab::SystemIdentification,
            "curveFitter" | "cftool" => ToolTab::CurveFitter,
            "splineTool" => ToolTab::SplineTool,
            "distributionFitter" => ToolTab::DistributionFitter,
            "disttool" | "randtool" => ToolTab::DistributionExplorer,
            "classificationLearner" => ToolTab::ClassificationLearner,
            "regressionLearner" => ToolTab::RegressionLearner,
            "imageViewer" | "imtool" => ToolTab::ImageViewer,
            "imageSegmenter" => ToolTab::ImageSegmenter,
            "colorThresholder" => ToolTab::ColorThresholder,
            "imageRegionAnalyzer" => ToolTab::ImageRegionAnalyzer,
            "imageBatchProcessor" => ToolTab::ImageBatchProcessor,
            "dataCleaner" => ToolTab::DataCleaner,
            "uiimport" => ToolTab::ImportTool,
            _ => return None,
        };
        Some(if name == "randtool" {
            Self::RandomSamples
        } else {
            Self::App(tab)
        })
    }

    /// Argument errors come first, so -batch reports them before the
    /// missing desktop.
    pub(super) fn open(
        self,
        e: &mut Engine,
        name: &str,
        args: &[Value],
        outputs: usize,
        out: &mut Execution,
    ) -> Result<()> {
        let image = match self {
            _ if args.is_empty() => None,
            Self::App(ToolTab::ImageViewer) => Some(e.image_viewer_launch(name, args, out)?),
            _ => {
                return Err(format!(
                    "{name} with arguments is not supported; call {name} with no inputs"
                ));
            }
        };
        if outputs != 0 {
            return Err(format!("{name}: expected no outputs"));
        }
        self.record_with(image)
            .then_some(())
            .ok_or_else(|| format!("{name} requires the desktop"))
    }

    fn window(self) -> Option<ToolTab> {
        match self {
            Self::App(tab) => Some(tab),
            Self::RandomSamples => Some(ToolTab::DistributionExplorer),
            Self::AppsHome => None,
        }
    }

    /// Payload-bearing presentation hooks keep their own latest payload. Record
    /// their position alongside ordinary commands so the desktop can replay both.
    pub fn record(self) -> bool {
        self.record_with(None)
    }

    fn record_with(self, image: Option<ImageLaunch>) -> bool {
        PENDING.with_borrow_mut(|pending| {
            let Some(requests) = pending else {
                return false;
            };
            // At most one pending request per window, in order of last use.
            requests
                .launches
                .retain(|old| old.window() != self.window());
            requests.launches.push(self);
            // A later imtool with no inputs keeps the viewer's current image,
            // including one queued earlier in this job.
            if self == Self::App(ToolTab::ImageViewer) && image.is_some() {
                requests.image = image;
            }
            true
        })
    }
}

/// App commands whose own presentation hook carries the launch payload.
const HOOK_LAUNCHERS: &[&str] = &[
    "nnstart",
    "nftool",
    "nprtool",
    "nctool",
    "ntstool",
    "bertool",
    "wirelessWaveformGenerator",
    "econometricModeler",
    "fuzzyLogicDesigner",
    "mpcDesigner",
    "appdesigner",
    "implay",
    "dicomBrowser",
    "registrationEstimator",
    "cameraCalibrator",
    "volumeViewer",
    "pdeModeler",
];

pub(super) fn is_hook_launcher(name: &str) -> bool {
    HOOK_LAUNCHERS.contains(&name)
}

/// A hook launcher called by name or handle with nargout = 0: the same hook,
/// argument guards and errors as the plain statement.
pub(super) fn open_hook(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<()> {
    e.check_cancel()?;
    #[cfg(target_arch = "wasm32")]
    if super::browser::file_command(name, Some(args)) {
        return Err(super::browser::NO_FILES.into());
    }
    // These check the class and shape of their inputs themselves.
    if !matches!(name, "dicomBrowser" | "volumeViewer" | "pdeModeler") {
        super::nd::guard(name, args)?;
        super::string_class::guard(name, args)?;
    }
    match name {
        "bertool" | "wirelessWaveformGenerator" => super::comm_app_hooks::open(name, args.len(), 0),
        "appdesigner" => super::app_designer_model::hooks::open(e, args, 0),
        "dicomBrowser"
        | "registrationEstimator"
        | "cameraCalibrator"
        | "volumeViewer"
        | "pdeModeler" => {
            (super::hooks::hooks().graphics_fam_c.fl2_run)(e, name, args, 0, out).map(drop)
        }
        _ => (super::hooks::hooks().open_fam_app)(e, name, args, 0, out)?
            .map(drop)
            .ok_or_else(|| format!("Unknown app: {name}")),
    }
}

thread_local! { static PENDING: RefCell<Option<Requests>> = const { RefCell::new(None) }; }

/// Scoped to the desktop worker thread, like the other app presentation hooks.
pub struct Presentation {
    previous: Option<Requests>,
    thread: PhantomData<Rc<()>>,
}

pub fn present() -> Presentation {
    Presentation {
        previous: PENDING.replace(Some(Requests::default())),
        thread: PhantomData,
    }
}

impl Presentation {
    pub fn take(&self) -> Requests {
        PENDING.with_borrow_mut(|pending| std::mem::take(pending.as_mut().unwrap()))
    }
}

impl Drop for Presentation {
    fn drop(&mut self) {
        PENDING.set(self.previous.take());
    }
}
