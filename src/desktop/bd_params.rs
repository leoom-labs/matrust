//! Generic block parameter dialog (stage 3 d): one non-modal window per Block
//! Diagram tool titled `"Block Parameters: <name>"`, built from
//! `LibBlock.params` (or mask parameters for masked blocks). Apply / OK emit
//! one `set_param` edit job with only the changed pairs via the b2 edit-job
//! path so undo and inline error reporting work through the engine.
use super::bd_canvas;
use super::bd_edit::{self, EditPlan};
use super::bd_restore;
use super::tokens;
use crate::egui::{self, RichText};
use matrust::blocksim::diagram::{MAX_VALUE, PortKind, PortRef};
use matrust::blocksim::library;
use matrust::blocksim::{BlockRec, Diagram};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Upper bound on user-defined mask fields built by the dialog.
const MAX_MASK_FIELDS: usize = 256;
/// Upper bound on 1-based `MaskValueString` slot numbers accepted by the dialog.
const MAX_MASK_SLOTS: usize = 1024;

fn valid_mask_slot(slot: usize) -> bool {
    (1..=MAX_MASK_SLOTS).contains(&slot) && slot - 1 < MAX_VALUE
}

/// Control kind rendered for a single parameter row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Checkbox,
    Choice(Vec<String>),
    SingleLine,
    Multiline,
}

/// One editable parameter field in the dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamField {
    /// Parameter name passed to `set_param` (or mask variable name for user-masked subsystems).
    pub name: String,
    /// Displayed label (parameter name, or mask prompt when present).
    pub label: String,
    /// Current edited text (`"on"` / `"off"` for checkboxes).
    pub value: String,
    /// Value last loaded from the diagram snapshot.
    pub original: String,
    pub kind: FieldKind,
    /// Raw mask-definition parameter tucked under the collapsed "Edit mask…" section.
    pub is_mask_meta: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubmitMode {
    Apply,
    Ok,
}

#[derive(Clone, Debug)]
enum ParamSource {
    /// Ordinary library block or masked library block (`LibBlock.params` / `BlockRec.params`).
    Direct,
    /// User-masked `SubSystem` (`Mask == 'on'` with valid `MaskVariables`):
    /// each field maps to a 1-based slot in `MaskValueString` (separated by `|`).
    UserMask {
        slots: Vec<usize>,
        original_mask_values: String,
    },
}

#[derive(Clone, Debug)]
struct DialogState {
    block_handle: u64,
    block_name: String,
    fields: Vec<ParamField>,
    source: ParamSource,
    search_dirs: Vec<PathBuf>,
    error: Option<String>,
    /// Indices into `fields` highlighted because the error text names them.
    error_fields: Vec<usize>,
    /// Per-field client-side validation errors shown next to the failing field.
    field_errors: Vec<(usize, String)>,
    pending: Option<SubmitMode>,
    /// `(param, submitted_text)` pairs queued as live tunes while running and
    /// not yet acknowledged by the worker.
    submitted_live: Vec<(String, String)>,
    #[cfg(test)]
    field_rects: Vec<egui::Rect>,
    #[cfg(test)]
    label_rects: Vec<egui::Rect>,
}

/// Action returned by [`BdParamsDialog::ui`] when the user commits changes.
pub enum ParamsAction {
    Submit(EditPlan),
    /// Live parameter tune submitted while a simulation is running.
    LiveTune {
        block_path: String,
        pairs: Vec<(String, String)>,
    },
    /// Rejected live submit (e.g. masked subsystem during a run).
    LiveError(String),
    /// User clicked "Open model" on a ModelReference block dialog.
    OpenModel(String),
}

/// Per-tool state for the generic Block Parameters dialog.
#[derive(Default)]
pub struct BdParamsDialog {
    state: Option<DialogState>,
    pub last_rect: Option<egui::Rect>,
    /// Screen rectangle of the edited block, set by the view each frame: the
    /// dialog opens on the side of the canvas away from it (S10).
    pub anchor: Option<egui::Rect>,
    /// The block the dialog was last placed for.
    placed_for: Option<u64>,
    /// The dialog has just opened: its size decides where it goes.
    unsettled: bool,
    /// The size it was last placed with; the first frames can still have the
    /// size of the dialog before.
    placed_size: Option<egui::Vec2>,
    /// The width it opened with.
    width: f32,
    /// Opened since the last frame: it shows its first field, wherever the
    /// dialog before was scrolled to.
    just_opened: bool,
}

/// The space between a dialog and its block.
const BLOCK_GAP: f32 = 12.;

/// The width for a dialog whose block is at `block`: `widest`, or less where
/// that lets it stand beside the block.
fn width_beside_block(area: egui::Rect, block: Option<egui::Rect>, widest: f32) -> f32 {
    const NARROWEST: f32 = 440.;
    let Some(block) = block else {
        return widest;
    };
    let room = (area.right() - block.right()).max(block.left() - area.left()) - 2. * BLOCK_GAP;
    if room < NARROWEST {
        return widest;
    }
    room.min(widest).floor()
}

/// The place for a dialog of `size` whose block is at `block`: `at`, unless it
/// covers the block; then beside, below or above it, where there is room.
fn place_off_block(
    area: egui::Rect,
    block: egui::Rect,
    size: egui::Vec2,
    at: egui::Pos2,
) -> egui::Pos2 {
    // The name of the block stands below it.
    let block = egui::Rect::from_min_max(block.min, block.max + egui::vec2(0., 20.));
    if !egui::Rect::from_min_size(at, size).intersects(block.expand(BLOCK_GAP * 0.5)) {
        return at;
    }
    let below = block.bottom() + BLOCK_GAP;
    let above = block.top() - BLOCK_GAP - size.y;
    let right = block.right() + BLOCK_GAP;
    let left = block.left() - BLOCK_GAP - size.x;
    if right + size.x <= area.right() {
        egui::pos2(right, at.y)
    } else if left >= area.left() {
        egui::pos2(left, at.y)
    } else if below + size.y <= area.bottom() {
        egui::pos2(at.x, below)
    } else if above >= area.top() {
        egui::pos2(at.x, above)
    } else {
        at
    }
}

/// Where the Block Parameters dialog of a block at `anchor` opens: the left
/// of the canvas (`left_x`) unless the block lies in the left half, then the
/// right edge, so the dialog does not cover the block it edits (S10).
pub(crate) fn dialog_x(
    canvas: egui::Rect,
    anchor: Option<egui::Rect>,
    width: f32,
    left_x: f32,
) -> f32 {
    match anchor {
        Some(a) if a.center().x < canvas.center().x => (canvas.right() - width - 12.0).max(left_x),
        _ => left_x,
    }
}

fn is_on_off(value: &str) -> bool {
    value.eq_ignore_ascii_case("on") || value.eq_ignore_ascii_case("off")
}

/// Splits a CamelCase / snake_case parameter identifier into a readable prompt,
/// preserving common acronyms (e.g., `MaxDataPoints` -> `Max data points`,
/// `ICPrevOutput` -> `IC prev output`).
pub fn split_camel_case(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for i in 0..chars.len() {
        let ch = chars[i];
        if ch == '_' || ch == '-' {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|k| chars[k]);
        let next = chars.get(i + 1).copied();
        let boundary = if let Some(p) = prev {
            (p.is_ascii_lowercase() && ch.is_ascii_uppercase())
                || (p.is_ascii_uppercase()
                    && ch.is_ascii_uppercase()
                    && next.is_some_and(|n| n.is_ascii_lowercase()))
                || (p.is_ascii_alphabetic() && ch.is_ascii_digit())
                || (p.is_ascii_digit() && ch.is_ascii_uppercase())
        } else {
            false
        };
        if boundary && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut out = String::new();
    for (idx, w) in words.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let is_acronym = w.len() >= 2
            && w.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        if is_acronym {
            out.push_str(w);
        } else if idx == 0 {
            let mut it = w.chars();
            if let Some(first) = it.next() {
                for up in first.to_uppercase() {
                    out.push(up);
                }
                for rest in it {
                    out.push(rest.to_ascii_lowercase());
                }
            }
        } else {
            for c in w.chars() {
                out.push(c.to_ascii_lowercase());
            }
        }
    }
    out
}

/// Human-readable dialog prompt for parameter `name` on `block`.
/// Uses a per-block prompt table for common blocks, a shared table for standard
/// Simulink parameter names, and falls back to splitting CamelCase.
pub fn param_label(block: &BlockRec, name: &str) -> String {
    let key = if block.mask_type.is_empty() {
        block.block_type.as_str()
    } else {
        block.mask_type.as_str()
    };
    let specific: Option<&'static str> = match (key, name) {
        // Gain
        ("Gain", "Gain") => Some("Gain"),
        ("Gain", "Multiplication") => Some("Multiplication"),
        // Integrator & Discrete-Time Integrator
        ("Integrator", "LimitOutput") | ("DiscreteIntegrator", "LimitOutput") => {
            Some("Limit output")
        }
        ("Integrator", "UpperSaturationLimit")
        | ("DiscreteIntegrator", "UpperSaturationLimit")
        | ("PID 1dof" | "PID 2dof", "UpperSaturationLimit") => Some("Upper saturation limit"),
        ("Integrator", "LowerSaturationLimit")
        | ("DiscreteIntegrator", "LowerSaturationLimit")
        | ("PID 1dof" | "PID 2dof", "LowerSaturationLimit") => Some("Lower saturation limit"),
        ("Integrator", "WrapState") => Some("Wrap state"),
        ("Integrator", "WrappedStateUpperValue") => Some("Upper wrap value"),
        ("Integrator", "WrappedStateLowerValue") => Some("Lower wrap value"),
        ("Integrator", "ShowSaturationPort") | ("DiscreteIntegrator", "ShowSaturationPort") => {
            Some("Show saturation port")
        }
        ("Integrator", "ShowStatePort") | ("DiscreteIntegrator", "ShowStatePort") => {
            Some("Show state port")
        }
        ("Integrator", "IgnoreLimit")
        | ("DiscreteIntegrator", "IgnoreLimit")
        | ("PID 1dof" | "PID 2dof", "IgnoreLimit") => Some("Ignore limit during linearization"),
        // Transfer Fcn & Discrete Transfer Fcn / Discrete Filter
        ("TransferFcn" | "DiscreteTransferFcn" | "DiscreteFilter", "Numerator") => {
            Some("Numerator coefficients")
        }
        ("TransferFcn" | "DiscreteTransferFcn" | "DiscreteFilter", "Denominator") => {
            Some("Denominator coefficients")
        }
        ("DiscreteTransferFcn" | "DiscreteFilter", "NumeratorSource") => Some("Numerator source"),
        ("DiscreteTransferFcn" | "DiscreteFilter", "DenominatorSource") => {
            Some("Denominator source")
        }
        ("DiscreteTransferFcn" | "DiscreteFilter", "InitialStatesSource") => {
            Some("Initial states source")
        }
        ("DiscreteTransferFcn" | "DiscreteFilter", "a0EqualsOne") => Some("Assume a0 = 1"),
        ("DiscreteFilter" | "DiscreteFir", "FilterStructure") => Some("Filter structure"),
        ("DiscreteFir", "CoefSource") => Some("Coefficient source"),
        ("DiscreteFir", "Coefficients") => Some("Coefficients"),
        // State-Space & Discrete State-Space
        ("StateSpace" | "DiscreteStateSpace", "A") => Some("A matrix"),
        ("StateSpace" | "DiscreteStateSpace", "B") => Some("B matrix"),
        ("StateSpace" | "DiscreteStateSpace", "C") => Some("C matrix"),
        ("StateSpace" | "DiscreteStateSpace", "D") => Some("D matrix"),
        ("StateSpace" | "DiscreteStateSpace", "InitialCondition") => Some("Initial conditions"),
        // PID Controller
        ("PID 1dof" | "PID 2dof", "Controller") => Some("Controller type"),
        ("PID 1dof" | "PID 2dof", "Form") => Some("Form"),
        ("PID 1dof" | "PID 2dof", "TimeDomain") => Some("Time domain"),
        ("PID 1dof" | "PID 2dof", "IntegratorMethod")
        | ("DiscreteIntegrator", "IntegratorMethod") => Some("Integrator method"),
        ("PID 1dof" | "PID 2dof", "FilterMethod") => Some("Filter method"),
        ("PID 1dof" | "PID 2dof", "P") => Some("Proportional (P)"),
        ("PID 1dof" | "PID 2dof", "I") => Some("Integral (I)"),
        ("PID 1dof" | "PID 2dof", "D") => Some("Derivative (D)"),
        ("PID 1dof" | "PID 2dof", "UseFilter") => Some("Use derivative filter"),
        ("PID 1dof" | "PID 2dof", "N") => Some("Filter coefficient (N)"),
        ("PID 1dof" | "PID 2dof", "InitialConditionForIntegrator") => {
            Some("Integrator initial condition")
        }
        ("PID 1dof" | "PID 2dof", "InitialConditionForFilter") => Some("Filter initial condition"),
        ("PID 1dof" | "PID 2dof", "LimitOutput") => Some("Limit output"),
        ("PID 1dof" | "PID 2dof", "AntiWindupMode") => Some("Anti-windup mode"),
        ("PID 1dof" | "PID 2dof", "Kb") => Some("Back-calculation coefficient (Kb)"),
        // Scope
        ("Scope", "NumInputPorts") => Some("Number of input ports"),
        ("Scope", "Floating") => Some("Floating scope"),
        ("Scope", "TimeRange") => Some("Time span"),
        ("Scope", "DataLogging") => Some("Log data to workspace"),
        ("Scope", "DataLoggingVariableName") => Some("Variable name"),
        ("Scope", "DataLoggingSaveFormat") => Some("Save format"),
        ("Scope", "DataLoggingLimitDataPoints") => Some("Limit data points"),
        ("Scope", "DataLoggingMaxPoints") => Some("Max data points"),
        ("Scope", "DataLoggingDecimateData") => Some("Decimate data"),
        ("Scope", "DataLoggingDecimation") => Some("Decimation"),
        // Constant
        ("Constant", "Value") => Some("Constant value"),
        ("Constant", "SamplingMode") => Some("Sampling mode"),
        ("Constant", "FramePeriod") => Some("Frame period"),
        // Step
        ("Step", "Time") => Some("Step time"),
        ("Step", "Before") => Some("Initial value"),
        ("Step", "After") => Some("Final value"),
        // Sine Wave
        ("Sin", "SineType") => Some("Sine type"),
        ("Sin", "TimeSource") | ("DiscretePulseGenerator", "TimeSource") => Some("Time source"),
        ("Sin", "Amplitude") | ("DiscretePulseGenerator", "Amplitude") => Some("Amplitude"),
        ("Sin", "Bias") => Some("Bias"),
        ("Sin", "Frequency") => Some("Frequency (rad/s)"),
        ("Sin", "Phase") => Some("Phase (rad)"),
        ("Sin", "Samples") => Some("Samples per period"),
        ("Sin", "Offset") => Some("Offset samples"),
        // Pulse Generator
        ("DiscretePulseGenerator", "PulseType") => Some("Pulse type"),
        ("DiscretePulseGenerator", "Period") => Some("Period"),
        ("DiscretePulseGenerator", "PulseWidth") => Some("Pulse width (%)"),
        ("DiscretePulseGenerator", "PhaseDelay") => Some("Phase delay"),
        // Saturation
        ("Saturate", "UpperLimit") => Some("Upper limit"),
        ("Saturate", "LowerLimit") => Some("Lower limit"),
        ("Saturate", "LinearizeAsGain") => Some("Treat as gain when linearizing"),
        // Switch
        ("Switch", "Criteria") => Some("Criteria for passing first input"),
        ("Switch", "Threshold") => Some("Threshold"),
        ("Switch", "AllowDiffInputSizes") => Some("Allow different data input sizes"),
        // Sum
        ("Sum", "IconShape") => Some("Icon shape"),
        ("Sum", "Inputs") => Some("List of signs"),
        ("Sum", "CollapseMode") | ("Product", "CollapseMode") => Some("Collapse mode"),
        ("Sum", "CollapseDim") | ("Product", "CollapseDim") => Some("Collapse dimension"),
        // Product
        ("Product", "Inputs") => Some("Number of inputs"),
        ("Product", "Multiplication") => Some("Multiplication"),
        // Discrete blocks
        ("DiscreteIntegrator", "gainval") => Some("Gain value"),
        ("DiscreteIntegrator", "InitialConditionSetting") => Some("Initial condition setting"),
        ("Delay", "DelayLengthSource") => Some("Delay length source"),
        ("Delay", "DelayLength") => Some("Delay length"),
        ("Delay", "DelayLengthUpperLimit") => Some("Delay length upper limit"),
        ("Delay", "UseCircularBuffer") => Some("Use circular buffer"),
        ("Delay", "PreventDirectFeedthrough") => Some("Prevent direct feedthrough"),
        ("Delay", "RemoveDelayLengthCheckInGeneratedCode") => Some("Remove delay length check"),
        ("Delay", "DiagnosticForDelayLength") => Some("Delay length diagnostic"),
        ("Delay", "ShowEnablePort") => Some("Show enable port"),
        ("First Order Transfer Fcn" | "Lead or Lag Compensator", "PoleZ") => Some("Pole (z)"),
        ("Lead or Lag Compensator", "ZeroZ") => Some("Zero (z)"),
        ("First Order Transfer Fcn" | "Lead or Lag Compensator", "ICPrevOutput") => {
            Some("Previous output initial condition")
        }
        ("Lead or Lag Compensator", "ICPrevInput") => Some("Previous input initial condition"),
        // Rate Transition & Memory
        ("RateTransition", "Integrity") => Some("Ensure data integrity during transfer"),
        ("RateTransition", "Deterministic") => Some("Ensure deterministic data transfer"),
        ("RateTransition", "X0") => Some("Initial conditions"),
        ("RateTransition", "OutPortSampleTimeOpt") => Some("Output port sample time options"),
        ("RateTransition", "OutPortSampleTimeMultiple") => Some("Sample time multiple"),
        ("RateTransition", "OutPortSampleTime") => Some("Output port sample time"),
        ("Memory", "X0") => Some("Initial condition"),
        // Integrator, Second-Order
        ("SecondOrderIntegrator", "ICSourceX") => Some("Initial condition source x"),
        ("SecondOrderIntegrator", "ICX") => Some("Initial condition x"),
        ("SecondOrderIntegrator", "ICSourceDXDT") => Some("Initial condition source dx/dt"),
        ("SecondOrderIntegrator", "ICDXDT") => Some("Initial condition dx/dt"),
        ("SecondOrderIntegrator", "LimitDXDT") => Some("Limit dx/dt"),
        ("SecondOrderIntegrator", "UpperLimitDXDT") => Some("Upper limit dx/dt"),
        ("SecondOrderIntegrator", "LowerLimitDXDT") => Some("Lower limit dx/dt"),
        ("SecondOrderIntegrator", "AbsoluteToleranceDXDT") => Some("Absolute tolerance dx/dt"),
        ("SecondOrderIntegrator", "StateNameDXDT") => Some("State name dx/dt"),
        ("SecondOrderIntegrator", "ReinitDXDTwhenXreachesSaturation") => {
            Some("Reinitialize dx/dt when x reaches saturation")
        }
        // Other blocks whose parameters have short or joined names
        ("PID 2dof", "b") => Some("Setpoint weight (b)"),
        ("PID 2dof", "c") => Some("Setpoint weight (c)"),
        ("XYGraph", "xmin") => Some("x-axis minimum"),
        ("XYGraph", "xmax") => Some("x-axis maximum"),
        ("XYGraph", "ymin") => Some("y-axis minimum"),
        ("XYGraph", "ymax") => Some("y-axis maximum"),
        ("XYGraph", "st") => Some("Sample time"),
        ("Band-Limited White Noise.", "Cov") => Some("Noise power"),
        ("Band-Limited White Noise.", "Ts") => Some("Sample time"),
        ("Compare To Constant", "const") => Some("Constant value"),
        ("Counter Limited" | "Interval Test", "uplimit") => Some("Upper limit"),
        ("Interval Test", "lowlimit") => Some("Lower limit"),
        ("Discrete Derivative", "gainval") => Some("Gain value"),
        ("Discrete Derivative", "ICPrevScaledInput") => {
            Some("Previous weighted input initial condition")
        }
        ("Difference", "ICPrevInput") => Some("Previous input initial condition"),
        ("Tapped Delay Line", "DelayOrder") => Some("Order output vector starting with"),
        ("Tapped Delay Line", "includeCurrent") => Some("Include current input in output vector"),
        ("SampleTimeMath", "TsampMathOp") => Some("Operation"),
        ("SampleTimeMath", "TsampMathImp") => Some("Implement using"),
        ("Polyval", "coefs") => Some("Polynomial coefficients"),
        ("Fcn", "Expr") => Some("Expression"),
        ("MATLABFcn", "MATLABFcn") => Some("MATLAB function"),
        ("MATLABFcn", "Output1D") => Some("Collapse 2-D results to 1-D"),
        ("ManualSwitch", "sw") => Some("Current setting"),
        ("ManualSwitch", "varsize") => Some("Allow different data input sizes"),
        ("WhileIterator", "MaxIters") => Some("Maximum number of iterations"),
        ("WhileIterator", "WhileBlockType") => Some("While loop type"),
        ("ArithShift", "BinPtShiftNumber") => Some("Binary points to shift"),
        ("ArithShift", "DiagnosticForOORShift") => Some("Diagnostic for out-of-range shift"),
        ("ArithShift", "CheckOORBitShift") => Some("Check for out-of-range bit shift"),
        _ => None,
    };
    if let Some(prompt) = specific {
        return prompt.to_string();
    }
    let shared: Option<&'static str> = match name {
        "ParamMin" => Some("Parameter minimum"),
        "ParamMax" => Some("Parameter maximum"),
        "ParamDataTypeStr" => Some("Parameter data type"),
        "OutMin" => Some("Output minimum"),
        "OutMax" => Some("Output maximum"),
        "OutDataTypeStr" => Some("Output data type"),
        "AccumDataTypeStr" => Some("Accumulator data type"),
        "LockScale" => Some("Lock output scaling"),
        "RndMeth" => Some("Rounding mode"),
        "SaturateOnIntegerOverflow" | "DoSatur" => Some("Saturate on integer overflow"),
        "SampleTime" => Some("Sample time"),
        "ZeroCross" => Some("Enable zero-crossing detection"),
        "VectorParams1D" => Some("Interpret vector parameters as 1-D"),
        "InputSameDT" => Some("Require all inputs to have same data type"),
        "ContinuousStateAttributes" => Some("State name"),
        "AbsoluteTolerance" => Some("Absolute tolerance"),
        "ExternalReset" => Some("External reset"),
        "InitialConditionSource" => Some("Initial condition source"),
        "InitialCondition" => Some("Initial condition"),
        "InitialStates" => Some("Initial states"),
        "InputProcessing" => Some("Input processing"),
        "StateName" => Some("State name"),
        "StateMustResolveToSignalObject" => Some("State must resolve to signal object"),
        "CodeGenStateStorageClass" => Some("State storage class"),
        "ParameterTunability" => Some("Parameter tunability"),
        "VariableName" => Some("Variable name"),
        "SaveFormat" => Some("Save format"),
        "Save2DSignal" => Some("Save 2-D signals as"),
        "MaxDataPoints" => Some("Limit data points to last"),
        "AllowDiffInputSizes" => Some("Allow different data input sizes"),
        "AllPortsSameDT" => Some("Require all inputs and output to have same data type"),
        "BreakpointDataTypeStr" => Some("Breakpoint data type"),
        "BreakpointsNumPoints" => Some("Breakpoints number of points"),
        "ExtrapMethod" => Some("Extrapolation method"),
        "FixptAsFi" => Some("Log fixed-point data as fi object"),
        "FractionDataTypeStr" => Some("Fraction data type"),
        "IndexDataTypeStr" => Some("Index data type"),
        "IntermediateResultsDataTypeStr" => Some("Intermediate results data type"),
        "InterpMethod" => Some("Interpolation method"),
        "LookUpMeth" => Some("Lookup method"),
        "NonVirtualBus" => Some("Output as nonvirtual bus"),
        "NumDelays" => Some("Number of delays"),
        "NumInputPorts" => Some("Number of input ports"),
        "NumInputs" => Some("Number of inputs"),
        "NumSelectionDims" => Some("Number of subtable selection dimensions"),
        "PropagateVarSize" => Some("Propagate sizes of variable-size signals"),
        "TableDataTypeStr" => Some("Table data type"),
        "TransDelayFeedthrough" => Some("Direct feedthrough of input during linearization"),
        "VarSizeSig" => Some("Variable-size signal"),
        "logicop" | "relop" => Some("Operator"),
        "samptime" | "tsamp" => Some("Sample time"),
        "vinit" => Some("Initial condition"),
        _ => None,
    };
    match shared {
        Some(prompt) => prompt.to_string(),
        None => split_camel_case(name),
    }
}

const DATA_TYPE_OPTIONS: &[&str] = &[
    "Inherit: Same as input",
    "Inherit: Same as first input",
    "Inherit: Inherit via internal rule",
    "Inherit: auto",
    "double",
    "single",
    "boolean",
    "int8",
    "uint8",
    "int16",
    "uint16",
    "int32",
    "uint32",
    "int64",
    "uint64",
];

fn enum_choices(
    block: &BlockRec,
    name: &str,
    default_val: Option<&str>,
    current: &str,
) -> Option<Vec<String>> {
    let key = if block.mask_type.is_empty() {
        block.block_type.as_str()
    } else {
        block.mask_type.as_str()
    };
    let static_opts: Option<&'static [&'static str]> = match name {
        "RndMeth" => Some(&[
            "Ceiling",
            "Convergent",
            "Floor",
            "Nearest",
            "Round",
            "Simplest",
            "Zero",
        ]),
        "OutDataTypeStr" | "ParamDataTypeStr" | "AccumDataTypeStr" => Some(DATA_TYPE_OPTIONS),
        "Multiplication" => match key {
            "Gain" => Some(&[
                "Element-wise(K.*u)",
                "Matrix(K*u)",
                "Matrix(u*K)",
                "Matrix(K*u) (u vector)",
            ]),
            _ => Some(&["Element-wise(.*)", "Matrix(*)"]),
        },
        "Controller" => Some(&["P", "I", "PI", "PD", "PID"]),
        "Form" => Some(&["Parallel", "Ideal"]),
        "TimeDomain" => Some(&["Continuous-time", "Discrete-time"]),
        "IntegratorMethod" => match key {
            "DiscreteIntegrator" => Some(&[
                "Integration: Forward Euler",
                "Integration: Backward Euler",
                "Integration: Trapezoidal",
                "Accumulation: Forward Euler",
                "Accumulation: Backward Euler",
                "Accumulation: Trapezoidal",
            ]),
            _ => Some(&["Forward Euler", "Backward Euler", "Trapezoidal"]),
        },
        "FilterMethod" => Some(&["Forward Euler", "Backward Euler", "Trapezoidal"]),
        "AntiWindupMode" => Some(&["none", "back-calculation", "clamping"]),
        "ExternalReset" => match key {
            "DiscreteIntegrator" => Some(&[
                "none",
                "rising",
                "falling",
                "either",
                "level",
                "sampled level",
            ]),
            "Delay" | "DiscreteTransferFcn" | "DiscreteFilter" => {
                Some(&["None", "Rising", "Falling", "Either", "Level", "Level hold"])
            }
            _ => Some(&["none", "rising", "falling", "either", "level", "level hold"]),
        },
        "InitialConditionSource" => match key {
            "Delay" => Some(&["Dialog", "Input port"]),
            _ => Some(&["internal", "external"]),
        },
        "DataLoggingSaveFormat" => Some(&["Dataset", "Structure With Time", "Structure", "Array"]),
        "SaveFormat" => match key {
            "ToFile" => Some(&["Timeseries", "Array"]),
            _ => Some(&["Timeseries", "Structure With Time", "Structure", "Array"]),
        },
        "Save2DSignal" => Some(&[
            "3-D array (concatenate along third dimension)",
            "2-D array (concatenate along first dimension)",
        ]),
        "Criteria" => Some(&["u2 >= Threshold", "u2 > Threshold", "u2 ~= 0"]),
        "IconShape" => match key {
            "Logic" => Some(&["rectangular", "distinctive"]),
            _ => Some(&["round", "rectangular"]),
        },
        "CollapseMode" => Some(&["All dimensions", "Specified dimension"]),
        "SamplingMode" => Some(&["Sample based", "Frame based"]),
        "SineType" | "PulseType" => Some(&["Time based", "Sample based"]),
        "TimeSource" => Some(&["Use simulation time", "Use external signal"]),
        "HitCrossingDirection" => Some(&["either", "rising", "falling"]),
        "WaveForm" => Some(&["sine", "square", "sawtooth", "random"]),
        "Units" if key == "SignalGenerator" => Some(&["rad/sec", "Hertz"]),
        "OutputSignalType" | "SignalType" => Some(&["auto", "real", "complex"]),
        "Operator" => match key {
            "Trigonometry" => Some(&[
                "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh",
                "asinh", "acosh", "atanh", "sincos",
            ]),
            "Logic" => Some(&["AND", "OR", "NAND", "NOR", "XOR", "NXOR", "NOT"]),
            "RelationalOperator" => Some(&[
                "==", "~=", "<", "<=", ">=", ">", "isInf", "isNaN", "isFinite",
            ]),
            "Rounding" => Some(&["floor", "ceil", "round", "fix"]),
            "Sqrt" => Some(&["sqrt", "signedSqrt", "rSqrt"]),
            "Math" => Some(&[
                "exp",
                "log",
                "10^u",
                "log10",
                "magnitude^2",
                "square",
                "pow",
                "conj",
                "reciprocal",
                "hypot",
                "rem",
                "mod",
                "transpose",
                "hermitian",
            ]),
            _ => None,
        },
        "relop" => Some(&["==", "~=", "<", "<=", ">=", ">"]),
        "logicop" => Some(&["AND", "OR", "NAND", "NOR", "XOR", "NOT"]),
        "Function" if key == "MinMax" => Some(&["min", "max"]),
        "DelayLengthSource"
        | "NumeratorSource"
        | "DenominatorSource"
        | "InitialStatesSource"
        | "BitShiftNumberSource" => Some(&["Dialog", "Input port"]),
        "CoefSource" => Some(&["Dialog parameters", "Input port"]),
        "FilterStructure" => match key {
            "DiscreteFir" => Some(&[
                "Direct form",
                "Direct form symmetric",
                "Direct form antisymmetric",
                "Direct form transposed",
                "Lattice MA",
            ]),
            _ => Some(&[
                "Direct form II",
                "Direct form II transposed",
                "Direct form I",
                "Direct form I transposed",
            ]),
        },
        "ParameterTunability" => Some(&["Auto", "Tunable", "Optimized"]),
        "InitialConditionSetting" => Some(&["Auto", "State (most efficient)", "Output"]),
        "InputProcessing" => Some(&[
            "Elements as channels (sample based)",
            "Columns as channels (frame based)",
        ]),
        "DiagnosticForDelayLength"
        | "DiagnosticForDefault"
        | "DiagnosticForOORShift"
        | "DiagnosticForOutOfRangeInput"
        | "DiagnosticForDimensions" => Some(&["None", "Warning", "Error"]),
        "StatesWhenEnabling" | "OutputWhenDisabled" | "ResetStates" | "InitializeStates" => {
            Some(&["held", "reset"])
        }
        "Format" if key == "Display" => Some(&[
            "short",
            "long",
            "short_e",
            "long_e",
            "bank",
            "hex (Stored Integer)",
            "binary (Stored Integer)",
            "decimal (Stored Integer)",
            "octal (Stored Integer)",
        ]),
        "ShowPortLabels" => Some(&["FromPortIcon", "FromPortBlockName", "SignalName", "none"]),
        "Permissions" => Some(&["ReadWrite", "ReadOnly", "NoReadOrWrite"]),
        "SimulationMode" if key == "ModelReference" => {
            Some(&["Normal", "Accelerator", "Rapid Accelerator"])
        }
        "VariantControlMode" => Some(&["expression", "label"]),
        // Below, only what a run accepts: a block says "not supported yet" to
        // the other choices of its reference page.
        "OutPortSampleTimeOpt" => Some(&["Specify", "Inherit"]),
        "SampleTimeMode" => Some(&["inherited", "continuous"]),
        "OutputAfterFinalValue" => Some(&[
            "Extrapolation",
            "Setting to zero",
            "Holding final value",
            "Cyclic repetition",
        ]),
        "InterpMethod" if key != "Trigonometry" => {
            Some(&["Flat", "Nearest", "Linear point-slope", "Linear Lagrange"])
        }
        "ExtrapMethod" => Some(&["Clip", "Linear"]),
        "BreakpointsSpecification" => Some(&["Explicit values", "Even spacing"]),
        "IndexSearchMethod" => Some(&["Evenly spaced points", "Linear search", "Binary search"]),
        "OutputSelection" => Some(&["Index and fraction", "Index only"]),
        "InputsSelectThisObjectFromTable" => Some(&["Element", "Column", "2-D Matrix"]),
        "LookUpMeth" => match key {
            "Repeating Sequence Interpolated" => Some(&[
                "Interpolation-Use End Values",
                "Use Input Nearest",
                "Use Input Below",
                "Use Input Above",
            ]),
            _ => Some(&[
                "Interpolation-Extrapolation",
                "Interpolation-Use End Values",
                "Use Input Nearest",
                "Use Input Below",
                "Use Input Above",
            ]),
        },
        "DataPortOrder" => Some(&[
            "Zero-based contiguous",
            "One-based contiguous",
            "Specify indices",
        ]),
        "DataPortForDefault" => Some(&["Last data port", "Additional data port"]),
        "IndexMode" => Some(&["Zero-based", "One-based"]),
        "IndexOutputFormat" => Some(&["Linear indices", "Subscripts"]),
        "Mode" if key == "Concatenate" => Some(&["Vector", "Multidimensional array"]),
        "OutputDimensionality" => Some(&[
            "1-D array",
            "Column vector (2-D)",
            "Row vector (2-D)",
            "Customize",
            "Derive from reference input",
        ]),
        "Input" | "Output" => match key {
            "ComplexToRealImag" | "RealImagToComplex" => Some(&["Real and imag", "Real", "Imag"]),
            "ComplexToMagnitudeAngle" | "MagnitudeAngleToComplex" => {
                Some(&["Magnitude and angle", "Magnitude", "Angle"])
            }
            _ => None,
        },
        "AlgorithmType" => Some(&["Exact", "Newton-Raphson"]),
        "Constraint" if key == "AlgebraicConstraint" => Some(&["f(z) = 0", "f(z) = z"]),
        "Solver" if key == "AlgebraicConstraint" => Some(&["auto", "Line search"]),
        "TsampMathOp" => Some(&["+", "-", "*", "/", "Ts Only", "1/Ts Only"]),
        "DelayOrder" => Some(&["Oldest", "Newest"]),
        "ConvertRealWorld" => Some(&["Real World Value (RWV)", "Stored Integer (SI)"]),
        "BitMaskRealWorld" => Some(&["Stored Integer", "Real World Value"]),
        "BitShiftDirection" => Some(&["Left", "Right", "Bidirectional"]),
        "TagVisibility" => Some(&["local", "scoped", "global"]),
        "IconDisplay" => match key {
            "Goto" | "From" => Some(&["Tag", "Tag and signal name", "Signal name"]),
            _ => Some(&["Port number", "Signal name", "Port number and signal name"]),
        },
        "TriggerType" => Some(&["rising", "falling", "either"]),
        "VariableDelayType" => Some(&["Variable time delay", "Variable transport delay"]),
        "IterationSource" => Some(&["internal", "external"]),
        "WhileBlockType" => Some(&["while", "do-while"]),
        "ChartUpdate" => Some(&["Inherited", "Discrete", "Continuous"]),
        "NonTerminalUnstableBehavior" => Some(&["Throw Error", "Proceed"]),
        _ => None,
    };
    let opts = static_opts?;
    let mut out: Vec<String> = Vec::with_capacity(opts.len() + 2);
    let mut push_unique = |s: &str| {
        if !s.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(s)) {
            out.push(s.to_string());
        }
    };
    if let Some(def) = default_val {
        push_unique(def);
    }
    for &o in opts {
        push_unique(o);
    }
    push_unique(current);
    Some(out)
}

fn is_mask_meta_param(name: &str) -> bool {
    matches!(
        name,
        "Mask"
            | "MaskType"
            | "MaskVariables"
            | "MaskValueString"
            | "MaskPromptString"
            | "MaskInitialization"
    )
}

fn is_int_enum_superclass(name: &str) -> bool {
    matches!(
        name.trim(),
        "Simulink.IntEnumType"
            | "int8"
            | "uint8"
            | "int16"
            | "uint16"
            | "int32"
            | "uint32"
            | "int64"
            | "uint64"
    )
}

fn enum_class_from_dtype(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("enum:") {
        let cls = trimmed[5..].trim();
        if !cls.is_empty() && cls != "Simulink.IntEnumType" {
            return Some(cls);
        }
    }
    None
}

fn class_file_candidates(dir: &Path, class_name: &str) -> Vec<PathBuf> {
    let parts: Vec<&str> = class_name.split('.').collect();
    let Some((&leaf, pkg)) = parts.split_last() else {
        return Vec::new();
    };
    let mut base = dir.to_path_buf();
    for p in pkg {
        base.push(format!("+{p}"));
    }
    vec![
        base.join(format!("{leaf}.m")),
        base.join(format!("@{leaf}")).join(format!("{leaf}.m")),
    ]
}

/// Resolves enumeration members (`["Class.Member", ...]`) for `class_name`
/// from `.m` classdef files in `search_dirs`.
pub fn resolve_enum_members(class_name: &str, search_dirs: &[PathBuf]) -> Option<Vec<String>> {
    if class_name.is_empty() || class_name == "Simulink.IntEnumType" {
        return None;
    }
    for dir in search_dirs {
        for path in class_file_candidates(dir, class_name) {
            let Ok(src) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(def) = matrust::syntax::parse_class_file(&src) else {
                continue;
            };
            if def.enumeration.is_empty() {
                continue;
            }
            let members: Vec<String> = def
                .enumeration
                .iter()
                .map(|m| format!("{class_name}.{}", m.name))
                .collect();
            return Some(members);
        }
    }
    None
}

/// Scans `search_dirs` (bounded per directory) for concrete integer-backed
/// enumeration classes (`Simulink.IntEnumType` / integer superclasses) and
/// returns `"Enum: <ClassName>"` options.
fn discover_enum_types(search_dirs: &[PathBuf]) -> Vec<String> {
    const MAX_FILES_PER_DIR: usize = 256;
    let mut out = Vec::new();
    for dir in search_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten().take(MAX_FILES_PER_DIR) {
            let path = entry.path();
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("m"))
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() > 256 * 1024 {
                continue;
            }
            let Ok(src) = std::fs::read_to_string(&path) else {
                continue;
            };
            if !matrust::syntax::is_class_file(&src) {
                continue;
            }
            let Ok(def) = matrust::syntax::parse_class_file(&src) else {
                continue;
            };
            if !def.enumeration.is_empty()
                && def
                    .superclasses
                    .iter()
                    .any(|(s, _)| is_int_enum_superclass(s))
            {
                let opt = format!("Enum: {}", def.name);
                if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&opt)) {
                    out.push(opt);
                }
            }
        }
    }
    out.sort();
    out
}

fn enum_constant_dtype_choices(current: &str, search_dirs: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let push_unique = |out: &mut Vec<String>, s: &str| {
        let s = s.trim();
        if !s.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(s)) {
            out.push(s.to_string());
        }
    };
    if enum_class_from_dtype(current).is_some() {
        push_unique(&mut out, current);
    }
    for opt in discover_enum_types(search_dirs) {
        push_unique(&mut out, &opt);
    }
    if out.is_empty() {
        push_unique(
            &mut out,
            if current.trim().is_empty() {
                "Enum: Simulink.IntEnumType"
            } else {
                current
            },
        );
    }
    out
}

fn enum_constant_value_kind(
    dtype_str: &str,
    current_val: &str,
    search_dirs: &[PathBuf],
) -> FieldKind {
    if let Some(cls) = enum_class_from_dtype(dtype_str)
        && let Some(mut members) = resolve_enum_members(cls, search_dirs)
    {
        let trimmed = current_val.trim();
        if !trimmed.is_empty() && !members.iter().any(|m| m == trimmed) {
            members.push(trimmed.to_string());
        }
        return FieldKind::Choice(members);
    }
    FieldKind::SingleLine
}

fn field_is_enabled(block: &BlockRec, fields: &[ParamField], name: &str) -> bool {
    let key = if block.mask_type.is_empty() {
        block.block_type.as_str()
    } else {
        block.mask_type.as_str()
    };
    let is_set = |param: &str, value: &str| -> bool {
        fields
            .iter()
            .find(|f| f.name == param)
            .is_some_and(|f| f.value.trim().eq_ignore_ascii_case(value))
    };
    let flag_on = |param: &str| is_set(param, "on");
    match (key, name) {
        (
            "Integrator" | "DiscreteIntegrator" | "PID 1dof" | "PID 2dof",
            "UpperSaturationLimit"
            | "LowerSaturationLimit"
            | "ShowSaturationPort"
            | "IgnoreLimit"
            | "AntiWindupMode",
        ) => flag_on("LimitOutput"),
        ("PID 1dof" | "PID 2dof", "Kb") => {
            flag_on("LimitOutput") && is_set("AntiWindupMode", "back-calculation")
        }
        ("Integrator", "WrappedStateUpperValue" | "WrappedStateLowerValue") => flag_on("WrapState"),
        ("RateTransition", "OutPortSampleTime") => is_set("OutPortSampleTimeOpt", "Specify"),
        ("RateTransition", "OutPortSampleTimeMultiple") => {
            is_set("OutPortSampleTimeOpt", "Multiple of input port sample time")
        }
        _ => true,
    }
}

fn field_kind_in(
    d: &Diagram,
    block_idx: usize,
    name: &str,
    default_val: Option<&str>,
    value: &str,
    search_dirs: &[PathBuf],
) -> FieldKind {
    let block = &d.blocks[block_idx];
    if block.mask_type == "Enumerated Constant" {
        if name == "OutDataTypeStr" {
            return FieldKind::Choice(enum_constant_dtype_choices(value, search_dirs));
        }
        if name == "Value" {
            let dt = block
                .param("OutDataTypeStr")
                .unwrap_or("Enum: Simulink.IntEnumType");
            return enum_constant_value_kind(dt, value, search_dirs);
        }
    }
    if name == "LabelModeActiveChoice" && bd_canvas::is_variant_subsystem(block) {
        let empty = BTreeMap::new();
        let choices = bd_canvas::variant_choices(d, block_idx, &empty);
        if !choices.is_empty() {
            let mut opts: Vec<String> = Vec::with_capacity(choices.len() + 1);
            for c in choices {
                let label = if c.control.trim().is_empty() {
                    c.name.trim().to_string()
                } else {
                    c.control.trim().to_string()
                };
                if !label.is_empty()
                    && !label.eq_ignore_ascii_case("(default)")
                    && !opts.contains(&label)
                {
                    opts.push(label);
                }
            }
            let cur = value.trim();
            if !cur.is_empty() && !opts.iter().any(|o| o == cur) {
                opts.push(cur.to_string());
            }
            if !opts.is_empty() {
                return FieldKind::Choice(opts);
            }
        }
    }
    field_kind(block, name, default_val, value)
}

fn field_kind(block: &BlockRec, name: &str, default_val: Option<&str>, value: &str) -> FieldKind {
    if (block.mask_type == "MATLAB Function" && name.eq_ignore_ascii_case("Script"))
        || value.contains('\n')
        || value.contains('\r')
    {
        FieldKind::Multiline
    } else if is_on_off(value) || default_val.is_some_and(is_on_off) {
        FieldKind::Checkbox
    } else if let Some(choices) = enum_choices(block, name, default_val, value) {
        FieldKind::Choice(choices)
    } else {
        FieldKind::SingleLine
    }
}

/// Whether parameter `name` on `block` expects a MATLAB expression value that
/// should be syntax-checked before Apply/OK submits it.
fn is_expression_param(block: &BlockRec, field: &ParamField) -> bool {
    if !matches!(field.kind, FieldKind::SingleLine) {
        return false;
    }
    let name = field.name.as_str();
    // Sign/operator lists validated by the engine in `set_param`.
    if name == "Inputs" && matches!(block.block_type.as_str(), "Sum" | "Product") {
        return false;
    }
    // Non-expression string, identifier, tag, or free-text parameters.
    !matches!(
        name,
        "VariableName"
            | "DataLoggingVariableName"
            | "StateName"
            | "ContinuousStateAttributes"
            | "GotoTag"
            | "OutputSignals"
            | "VariantControls"
            | "LabelModeActiveChoice"
            | "CodeGenStateStorageClass"
            | "Description"
            | "Tag"
            | "Comment"
            | "BlockDescription"
            | "AttributesFormatString"
            | "IfExpression"
            | "ElseIfExpressions"
            | "CaseConditions"
            | "IndexOptions"
            | "IndexParamArray"
            | "Operator"
            | "relop"
            | "logicop"
            | "BitMask"
            | "Constraint"
            | "Format"
            | "Script"
            | "ModelName"
            | "ModelNameDialog"
            | "ParameterArgumentValues"
            | "MaskType"
            | "MaskVariables"
            | "MaskValueString"
            | "MaskPromptString"
            | "MaskInitialization"
    )
}

fn allows_auto_keyword(name: &str) -> bool {
    matches!(
        name,
        "TimeRange" | "AbsoluteTolerance" | "RelTol" | "AbsTol" | "MaxStep" | "InitialStep"
    )
}

/// Checks for an unclosed bracket/paren/brace outside string literals.
fn missing_closing_delimiter(expr: &str) -> Option<char> {
    let mut stack: Vec<char> = Vec::new();
    let bytes = expr.as_bytes();
    let mut i = 0;
    let mut prev_can_transpose = false;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch == '"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_can_transpose = true;
            continue;
        }
        if ch == '\'' && !prev_can_transpose {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_can_transpose = true;
            continue;
        }
        match ch {
            '[' => {
                stack.push(']');
                prev_can_transpose = false;
            }
            '(' => {
                stack.push(')');
                prev_can_transpose = false;
            }
            '{' => {
                stack.push('}');
                prev_can_transpose = false;
            }
            ']' | ')' | '}' => {
                if stack.last() == Some(&ch) {
                    stack.pop();
                }
                prev_can_transpose = true;
            }
            _ => {
                prev_can_transpose =
                    ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' || ch == '\'';
            }
        }
        i += 1;
    }
    stack.pop()
}

fn clean_expr_error(err: &str) -> String {
    let trimmed = err.trim();
    if let Some(rest) = trimmed.strip_prefix("Line ")
        && let Some((_, after)) = rest.split_once(':')
    {
        let after = after.trim();
        if !after.is_empty() {
            return after.to_string();
        }
    }
    trimmed.to_string()
}

/// Validates a single dialog field value before Apply/OK commits it.
pub fn validate_param_field(block: &BlockRec, field: &ParamField) -> Result<(), String> {
    if !is_expression_param(block, field) {
        return Ok(());
    }
    let trimmed = field.value.trim();
    if trimmed.is_empty() {
        return Err("Enter a value (cannot be empty).".into());
    }
    if allows_auto_keyword(&field.name) && trimmed.eq_ignore_ascii_case("auto") {
        return Ok(());
    }
    matrust::syntax::parse_expression(trimmed)
        .map(|_| ())
        .map_err(|e| {
            let reason = if let Some(close) = missing_closing_delimiter(trimmed) {
                format!("missing {close}")
            } else {
                clean_expr_error(&e)
            };
            format!("Invalid expression: {reason}")
        })
}

/// Parses user-defined mask parameters on a masked `SubSystem` (`Mask == 'on'`,
/// empty `mask_type`, non-empty valid `MaskVariables`). Returns `None` for
/// unmasked subsystems, library masked blocks, or malformed `MaskVariables`.
fn parse_user_mask(block: &BlockRec) -> Option<(Vec<ParamField>, ParamSource)> {
    if block.block_type != "SubSystem" || !block.mask_type.is_empty() {
        return None;
    }
    if !block
        .param("Mask")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
    {
        return None;
    }
    let vars_text = block.param("MaskVariables").unwrap_or("");
    let mut parsed: Vec<(String, usize)> = Vec::new();
    for item in vars_text.split(';') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (name, at) = item.split_once('=')?;
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let slot: usize = at.trim().trim_start_matches(['@', '&']).parse().ok()?;
        if !valid_mask_slot(slot) || parsed.len() >= MAX_MASK_FIELDS {
            return None;
        }
        parsed.push((name.to_string(), slot));
    }
    if parsed.is_empty() {
        return None;
    }
    let raw_values = block.param("MaskValueString").unwrap_or("").to_string();
    if raw_values.len() > MAX_VALUE {
        return None;
    }
    let values: Vec<&str> = if raw_values.is_empty() {
        Vec::new()
    } else {
        raw_values.split('|').collect()
    };
    let prompts: Vec<&str> = block
        .param("MaskPromptString")
        .unwrap_or("")
        .split('|')
        .collect();
    let mut fields = Vec::with_capacity(parsed.len());
    let mut slots = Vec::with_capacity(parsed.len());
    for (name, slot) in parsed {
        let val = values.get(slot - 1).copied().unwrap_or("").to_string();
        let label = prompts
            .get(slot - 1)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(name.as_str())
            .to_string();
        let kind = if val.contains('\n') || val.contains('\r') {
            FieldKind::Multiline
        } else if is_on_off(&val) {
            FieldKind::Checkbox
        } else {
            FieldKind::SingleLine
        };
        fields.push(ParamField {
            name,
            label,
            original: val.clone(),
            value: val,
            kind,
            is_mask_meta: false,
        });
        slots.push(slot);
    }
    Some((
        fields,
        ParamSource::UserMask {
            slots,
            original_mask_values: raw_values,
        },
    ))
}

fn build_fields(
    d: &Diagram,
    idx: usize,
    search_dirs: &[PathBuf],
) -> (Vec<ParamField>, ParamSource) {
    let block = &d.blocks[idx];
    if let Some(masked) = parse_user_mask(block) {
        return masked;
    }
    let hide_mask_meta = block.block_type == "SubSystem" && block.mask_type.is_empty();
    let is_model_ref = block.block_type == "ModelReference";
    let mut fields = Vec::new();
    if let Some(row) = block.library_row() {
        for &(name, default_val) in row.params {
            if is_model_ref && name == "ModelNameDialog" {
                continue;
            }
            let current = if is_model_ref && name == "ModelName" {
                block
                    .param("ModelName")
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| block.param("ModelNameDialog"))
                    .unwrap_or(default_val)
                    .to_string()
            } else {
                block.param(name).unwrap_or(default_val).to_string()
            };
            let kind = field_kind_in(d, idx, name, Some(default_val), &current, search_dirs);
            fields.push(ParamField {
                name: name.to_string(),
                label: param_label(block, name),
                original: current.clone(),
                value: current,
                kind,
                is_mask_meta: hide_mask_meta && is_mask_meta_param(name),
            });
        }
    } else {
        for (name, current) in &block.params {
            if is_model_ref && name == "ModelNameDialog" {
                continue;
            }
            let kind = field_kind_in(d, idx, name, None, current, search_dirs);
            fields.push(ParamField {
                name: name.clone(),
                label: param_label(block, name),
                original: current.clone(),
                value: current.clone(),
                kind,
                is_mask_meta: hide_mask_meta && is_mask_meta_param(name),
            });
        }
    }
    (fields, ParamSource::Direct)
}

/// Builds a single `set_param(block, k1, v1, ...)` edit plan and its undo
/// inverse for the changed `(name, old_value, new_value)` tuples, including
/// any wires and signal properties removed when a port-count parameter shrinks.
pub fn plan_set_params(
    d: &Diagram,
    idx: usize,
    changed: &[(String, String, String)],
) -> Option<EditPlan> {
    if changed.is_empty() || idx >= d.blocks.len() {
        return None;
    }
    let block = &d.blocks[idx];
    let block_path = d.block_path(idx);
    let path = bd_edit::matlab_char(&block_path);
    let mut fwd = Vec::with_capacity(1 + changed.len() * 2);
    let mut undo_pairs = Vec::with_capacity(1 + changed.len() * 2);
    fwd.push(path.clone());
    undo_pairs.push(path);
    for (name, _, new_val) in changed {
        fwd.push(bd_edit::matlab_char(name));
        fwd.push(bd_edit::matlab_char(new_val));
    }
    // Reverse pair order in Undo so intermediate port counts revisit the exact
    // forward states in reverse and never drop surviving ports on multi-param edits.
    for (name, old_val, _) in changed.iter().rev() {
        undo_pairs.push(bd_edit::matlab_char(name));
        undo_pairs.push(bd_edit::matlab_char(old_val));
    }

    // Track the minimum port counts reached across the forward parameter updates
    // so any port (and its wires / signal properties) dropped by `resize_ports`
    // is restored in the same undo transaction.
    let have_in = block.ports.inport.len();
    let have_out = block.ports.outport.len();
    let have_state = block.ports.state.len();
    let mut min_in = have_in;
    let mut min_out = have_out;
    let mut min_state = have_state;
    let rule = block.rule();
    let mut trial = block.params.clone();
    for (name, _, new_val) in changed {
        if let Some(k) = trial.iter().position(|(k, _)| k.eq_ignore_ascii_case(name)) {
            trial[k].1 = new_val.clone();
            if library::is_port_param(rule, &trial[k].0)
                && let Ok(counts) = library::port_counts(rule, &trial)
            {
                min_in = min_in.min(counts.inputs);
                min_out = min_out.min(counts.outputs);
                min_state = min_state.min(counts.state);
            }
        }
    }

    let mut undo = vec![format!("set_param({});", undo_pairs.join(", "))];
    if library::ports_kept_on_block(rule) {
        // Another used model or S-function can have fewer ports; only the
        // engine finds out, so undo brings back whatever is missing then.
        undo.extend(bd_restore::with_lines_statement(d, idx));
        undo.extend(bd_edit::restore_block_signals(block, &block_path));
    }
    for (kind, min_n, have_n) in [
        (PortKind::Outport, min_out, have_out),
        (PortKind::State, min_state, have_state),
    ] {
        for port in (min_n + 1)..=have_n {
            let props = d.signal(PortRef {
                block: idx,
                port,
                kind,
            });
            if let Some(stmt) = bd_edit::restore_signal_stmt(&block_path, kind, port, &props) {
                undo.push(stmt);
            }
        }
    }
    if min_in < have_in || min_out < have_out || min_state < have_state {
        let is_dropped = |p: &PortRef| -> bool {
            p.block == idx
                && match p.kind {
                    PortKind::Inport => p.port > min_in,
                    PortKind::Outport => p.port > min_out,
                    PortKind::State => p.port > min_state,
                }
        };
        let mut restored_lines: Vec<(PortRef, PortRef)> = Vec::new();
        for line in &d.lines {
            for &dst in &line.dsts {
                if (is_dropped(&line.src) || is_dropped(&dst))
                    && !restored_lines.contains(&(line.src, dst))
                {
                    restored_lines.push((line.src, dst));
                }
            }
        }
        for (src, dst) in restored_lines {
            let sb = &d.blocks[src.block];
            let db = &d.blocks[dst.block];
            let sys = bd_edit::matlab_char(&bd_edit::system_path(&d.name, &sb.parent));
            let s = bd_edit::matlab_char(&bd_edit::port_spec(&sb.name, src.kind, src.port));
            let t = bd_edit::matlab_char(&bd_edit::port_spec(&db.name, dst.kind, dst.port));
            undo.push(format!("add_line({sys}, {s}, {t});"));
        }
    }

    Some(EditPlan {
        model: d.name.clone(),
        forward: vec![format!("set_param({});", fwd.join(", "))],
        undo,
        label: "Block Parameters".into(),
        is_save: false,
        select_added: None,
    })
}

/// Returns indices of fields whose parameter name appears in `err`.
/// Matches quoted names (`'Param'` / `"Param"`) first; if none match, falls
/// back to word-boundary matches (for names of length >= 2, e.g. `Script`).
fn find_error_fields(fields: &[ParamField], err: &str) -> Vec<usize> {
    // Skip a leading "Error in '<block path>': " prefix so a block whose name
    // happens to equal a parameter name is not matched via its own path.
    let body = err
        .strip_prefix("Error in '")
        .and_then(|rest| rest.split_once("': "))
        .map_or(err, |(_, after)| after);
    let lower = body.to_ascii_lowercase();

    let quoted: Vec<usize> = fields
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            let n = f.name.to_ascii_lowercase();
            lower.contains(&format!("'{n}'")) || lower.contains(&format!("\"{n}\""))
        })
        .map(|(i, _)| i)
        .collect();
    if !quoted.is_empty() {
        return quoted;
    }

    fields
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            f.name.len() >= 2 && contains_word_ci(&lower, &f.name.to_ascii_lowercase())
        })
        .map(|(i, _)| i)
        .collect()
}

fn contains_word_ci(haystack_lower: &str, needle_lower: &str) -> bool {
    let bytes = haystack_lower.as_bytes();
    let mut start = 0;
    while let Some(rel) = haystack_lower[start..].find(needle_lower) {
        let pos = start + rel;
        let end = pos + needle_lower.len();
        let before_ok = pos == 0 || !is_ident_byte(bytes[pos - 1]);
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

impl DialogState {
    fn from_block(d: &Diagram, idx: usize, search_dirs: Vec<PathBuf>) -> Self {
        let block = &d.blocks[idx];
        let (fields, source) = build_fields(d, idx, &search_dirs);
        Self {
            block_handle: block.handle.to_bits(),
            block_name: block.name.clone(),
            fields,
            source,
            search_dirs,
            error: None,
            error_fields: Vec::new(),
            field_errors: Vec::new(),
            pending: None,
            submitted_live: Vec::new(),
            #[cfg(test)]
            field_rects: Vec::new(),
            #[cfg(test)]
            label_rects: Vec::new(),
        }
    }

    fn has_unsaved_changes(&self) -> bool {
        self.fields.iter().any(|f| f.value != f.original)
    }

    fn reload_from(&mut self, d: &Diagram, idx: usize) {
        let block = &d.blocks[idx];
        let (fields, source) = build_fields(d, idx, &self.search_dirs);
        self.block_name = block.name.clone();
        self.fields = fields;
        self.source = source;
        self.error = None;
        self.error_fields.clear();
        self.field_errors.clear();
        self.pending = None;
        self.submitted_live.clear();
        #[cfg(test)]
        {
            self.field_rects.clear();
            self.label_rects.clear();
        }
    }

    fn build_edit_plan(&self, d: &Diagram, idx: usize) -> Option<EditPlan> {
        let block = d.blocks.get(idx)?;
        match &self.source {
            ParamSource::Direct => {
                let changed: Vec<(String, String, String)> = self
                    .fields
                    .iter()
                    .filter_map(|f| {
                        let current = block.param(&f.name).unwrap_or(&f.original);
                        if f.value != current {
                            Some((f.name.clone(), current.to_string(), f.value.clone()))
                        } else {
                            None
                        }
                    })
                    .collect();
                plan_set_params(d, idx, &changed)
            }
            ParamSource::UserMask {
                slots,
                original_mask_values,
            } => {
                if !self.has_unsaved_changes() {
                    return None;
                }
                let current_raw = block
                    .param("MaskValueString")
                    .unwrap_or(original_mask_values);
                let mut parts: Vec<String> = if current_raw.is_empty() {
                    Vec::new()
                } else {
                    current_raw.split('|').map(str::to_string).collect()
                };
                let max_slot = slots.iter().copied().max().unwrap_or(0);
                if !valid_mask_slot(max_slot) {
                    return None;
                }
                if parts.len() < max_slot {
                    parts.resize(max_slot, String::new());
                }
                for (field, &slot) in self.fields.iter().zip(slots) {
                    parts[slot - 1] = field.value.clone();
                }
                let next_raw = parts.join("|");
                if next_raw == current_raw {
                    return None;
                }
                let changed = vec![(
                    "MaskValueString".to_string(),
                    current_raw.to_string(),
                    next_raw,
                )];
                plan_set_params(d, idx, &changed)
            }
        }
    }
}

impl BdParamsDialog {
    /// Handle bits of the block whose dialog is open.
    pub fn block_handle(&self) -> Option<u64> {
        self.state.as_ref().map(|st| st.block_handle)
    }

    /// Whether the dialog is currently open.
    pub fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// True when the dialog is open and `pos` lies inside its rendered rectangle.
    pub fn contains_point(&self, pos: egui::Pos2) -> bool {
        self.state.is_some() && self.last_rect.is_some_and(|r| r.contains(pos))
    }

    /// Opens (or switches) the dialog to block `idx` of `d`.
    #[cfg(test)]
    pub fn open(&mut self, d: &Diagram, idx: usize) {
        self.open_with_dirs(d, idx, &[]);
    }

    /// Opens (or switches) the dialog to block `idx` of `d`, searching
    /// `search_dirs` (plus the model file's directory) for enum class files.
    pub fn open_with_dirs(&mut self, d: &Diagram, idx: usize, search_dirs: &[PathBuf]) {
        if idx < d.blocks.len() {
            let mut dirs: Vec<PathBuf> = Vec::with_capacity(search_dirs.len() + 1);
            if let Some(dir) = d.file.as_ref().and_then(|p| p.parent()) {
                dirs.push(dir.to_path_buf());
            }
            for dir in search_dirs {
                if !dirs.contains(dir) {
                    dirs.push(dir.clone());
                }
            }
            self.state = Some(DialogState::from_block(d, idx, dirs));
            self.just_opened = true;
        }
    }

    /// Closes the dialog without submitting any edit job.
    pub fn close(&mut self) {
        self.state = None;
        self.last_rect = None;
    }

    /// Updates dialog state after an edit job succeeded.
    pub fn sync_after_edit(&mut self, d: &Diagram, from_params: bool) {
        let Some(st) = &mut self.state else {
            return;
        };
        let Some(idx) = d.block_by_handle(f64::from_bits(st.block_handle)) else {
            self.state = None;
            return;
        };
        let block = &d.blocks[idx];
        if from_params {
            match st.pending.take() {
                Some(SubmitMode::Ok) => {
                    self.state = None;
                }
                Some(SubmitMode::Apply) | None => {
                    st.reload_from(d, idx);
                }
            }
        } else {
            st.block_name = block.name.clone();
            if st.pending.is_none() && st.error.is_none() && !st.has_unsaved_changes() {
                st.reload_from(d, idx);
            }
        }
    }

    /// Updates dialog state after a non-edit snapshot refresh.
    pub fn sync_from_snapshot(&mut self, d: &Diagram) {
        self.sync_after_edit(d, false);
    }

    /// Records an engine error from a parameter edit job, keeping the dialog
    /// open and preserving the user's typed values.
    pub fn on_edit_error(&mut self, err: String) {
        if let Some(st) = &mut self.state {
            st.pending = None;
            st.error_fields = find_error_fields(&st.fields, &err);
            st.error = Some(err);
        }
    }

    /// Acknowledges any live tunes the solver actually applied for the open
    /// block, updating each field's baseline (`original`) to the applied text.
    pub fn sync_live_tunes(&mut self, d: &Diagram, live: &matrust::blocksim::live::Live) {
        let Some(st) = &mut self.state else {
            return;
        };
        let Some(idx) = d.block_by_handle(f64::from_bits(st.block_handle)) else {
            return;
        };
        let block_path = d.block_path(idx);
        let applied = live.applied_tunes_snapshot();
        for (bp, param, text) in applied {
            if bp != block_path {
                continue;
            }
            if let Some(f) = st
                .fields
                .iter_mut()
                .find(|f| f.name.eq_ignore_ascii_case(&param))
            {
                let matched_submitted = st
                    .submitted_live
                    .iter()
                    .find(|(p, _)| p.eq_ignore_ascii_case(&param))
                    .is_some_and(|(_, s)| *s == f.value);
                f.original = text.clone();
                if matched_submitted {
                    f.value = text;
                }
            }
            st.submitted_live
                .retain(|(p, _)| !p.eq_ignore_ascii_case(&param));
        }
    }

    /// Surfaces a refused live tune error inline when it targets the open block.
    pub fn on_live_tune_error(&mut self, d: &Diagram, err: &str) {
        let Some(st) = &mut self.state else {
            return;
        };
        let Some(idx) = d.block_by_handle(f64::from_bits(st.block_handle)) else {
            return;
        };
        let block_path = d.block_path(idx);
        if err.contains(&block_path) {
            st.error_fields = find_error_fields(&st.fields, err);
            st.error = Some(err.to_string());
        }
    }

    /// Reconciles any queued live tunes that never ran (for example, when Stop
    /// was pressed while paused) or were refused when the simulation ends.
    pub fn reconcile_after_run(
        &mut self,
        d: &Diagram,
        live: Option<&matrust::blocksim::live::Live>,
    ) {
        if let Some(live) = live {
            self.sync_live_tunes(d, live);
        }
        let Some(st) = &mut self.state else {
            return;
        };
        if st.submitted_live.is_empty() {
            return;
        }
        for (param, submitted) in st.submitted_live.drain(..) {
            if let Some(f) = st
                .fields
                .iter_mut()
                .find(|f| f.name.eq_ignore_ascii_case(&param))
                && f.value == submitted
            {
                f.value = f.original.clone();
            }
        }
    }

    /// Renders the non-modal dialog window if open (stopped mode).
    #[cfg(test)]
    pub fn ui(&mut self, ctx: &egui::Context, d: &Diagram, busy: bool) -> Option<ParamsAction> {
        self.ui_with_live_in(ctx, ctx.content_rect(), d, busy, false)
    }

    /// Renders the non-modal dialog window constrained below the toolbar (using
    /// `canvas_rect` to keep toolbar controls reachable) and auto-sized in height
    /// to fit its current block's fields.
    #[cfg(test)]
    pub fn ui_with_live_in(
        &mut self,
        ctx: &egui::Context,
        canvas_rect: egui::Rect,
        d: &Diagram,
        busy: bool,
        live_running: bool,
    ) -> Option<ParamsAction> {
        self.ui_with_context(ctx, canvas_rect, d, busy, live_running, None)
    }

    /// Renders the non-modal dialog window with optional workspace variables
    /// (for resolving active Variant Subsystem choices).
    pub fn ui_with_context(
        &mut self,
        ctx: &egui::Context,
        canvas_rect: egui::Rect,
        d: &Diagram,
        busy: bool,
        live_running: bool,
        base_vars: Option<&BTreeMap<String, matrust::Array>>,
    ) -> Option<ParamsAction> {
        let shown = self.last_rect.take();
        self.state.as_ref()?;
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.state = None;
            return None;
        }
        let block_idx = {
            let st = self.state.as_ref()?;
            let Some(idx) = d.block_by_handle(f64::from_bits(st.block_handle)) else {
                self.state = None;
                return None;
            };
            idx
        };

        let p = tokens::palette(ctx);
        let block = &d.blocks[block_idx];
        let title = format!("Block Parameters: {}", self.state.as_ref()?.block_name);
        let block_type = bd_canvas::type_label(block).to_string();
        let is_model_ref = block.block_type == "ModelReference";
        let is_variant = bd_canvas::is_variant_subsystem(block);
        let empty_vars = BTreeMap::new();
        let variant_list = if is_variant {
            bd_canvas::variant_choices(d, block_idx, base_vars.unwrap_or(&empty_vars))
        } else {
            Vec::new()
        };
        let screen = ctx.content_rect();
        let work_top = canvas_rect.top().clamp(screen.top(), screen.bottom());
        let work_area = egui::Rect::from_min_max(
            egui::pos2(screen.left(), work_top),
            egui::pos2(screen.right(), screen.bottom().max(work_top + 1.0)),
        );
        let max_w = (work_area.width() - 24.0).clamp(260.0, 680.0);
        let min_w = 340.0_f32.min(max_w);
        let default_w = 500.0_f32.clamp(min_w, max_w);
        let default_x = (canvas_rect.left() + 12.0)
            .min((work_area.right() - default_w - 8.0).max(work_area.left() + 8.0))
            .max(work_area.left() + 8.0);
        let default_x = dialog_x(canvas_rect, self.anchor, default_w, default_x);
        let default_pos = egui::pos2(default_x, work_area.top() + 8.0);
        let handle = self.state.as_ref()?.block_handle;
        let first_show = self.placed_for != Some(handle);
        let just_opened = std::mem::take(&mut self.just_opened);
        self.placed_for = Some(handle);
        let scroll_max_h = (work_area.height() - 140.0).clamp(120.0, 380.0);

        let mut window_open = true;
        let mut clicked_ok = false;
        let mut clicked_apply = false;
        let mut clicked_cancel = false;
        let mut clicked_open_model: Option<String> = None;

        // Every block has its own window: egui measures a new one before it
        // draws it, and does not take over the size of the dialog before.
        let id = egui::Id::new(("bd_block_params_dialog", handle));
        let shown = shown.or_else(|| ctx.memory(|m| m.area_rect(id)));
        let place = |shown: Option<egui::Rect>| match (shown, self.anchor) {
            (Some(shown), Some(block)) => {
                place_off_block(work_area, block, shown.size(), default_pos)
            }
            _ => default_pos,
        };
        let mut window = egui::Window::new(title)
            .id(id)
            .open(&mut window_open)
            .collapsible(false)
            .auto_sized()
            .constrain_to(work_area)
            .default_pos(default_pos);
        // egui puts a window that is dragged by its title bar back to its old
        // place, whatever `current_pos` says: not movable while it is placed.
        if first_show {
            window = window.current_pos(place(shown)).movable(false);
            self.unsettled = true;
            self.placed_size = None;
            self.width = width_beside_block(work_area, self.anchor, max_w);
        } else if self.unsettled
            && let Some(size) = shown.map(|shown| shown.size())
        {
            window = window.current_pos(place(shown)).movable(false);
            self.unsettled = self.placed_size.replace(size) != Some(size);
        }
        if self.unsettled {
            ctx.request_repaint();
        }
        // The contents fill the width they are given.
        let width = self.width.clamp(min_w, max_w);
        let resp = window.min_width(width).max_width(width).show(ctx, |ui| {
            let st = self.state.as_mut().unwrap();
            ui.spacing_mut().item_spacing = egui::vec2(tokens::S, tokens::S);
            ui.label(
                RichText::new(&block_type)
                    .size(tokens::CAPTION)
                    .color(p.text_muted),
            );
            ui.add_space(tokens::XS);

            let has_primary = st.fields.iter().any(|f| !f.is_mask_meta);
            let has_mask_meta = st.fields.iter().any(|f| f.is_mask_meta);

            if st.fields.is_empty() && variant_list.is_empty() {
                ui.label(RichText::new("No parameters").color(p.text_muted));
            } else {
                let error_fields = &st.error_fields;
                let mut field_errors = std::mem::take(&mut st.field_errors);
                let mut edited_indices: Vec<usize> = Vec::new();
                #[cfg(test)]
                {
                    st.field_rects.clear();
                    st.field_rects.resize(st.fields.len(), egui::Rect::NOTHING);
                    st.label_rects.clear();
                    st.label_rects.resize(st.fields.len(), egui::Rect::NOTHING);
                }
                let enabled_flags: Vec<bool> = st
                    .fields
                    .iter()
                    .map(|f| field_is_enabled(block, &st.fields, &f.name))
                    .collect();
                let label_font = egui::TextStyle::Body.resolve(ui.style());
                let max_label_w = st
                    .fields
                    .iter()
                    .filter(|f| !f.is_mask_meta && f.kind != FieldKind::Multiline)
                    .map(|f| {
                        ui.painter()
                            .layout_no_wrap(f.label.clone(), label_font.clone(), p.text)
                            .size()
                            .x
                    })
                    .fold(140.0_f32, f32::max)
                    .min(240.0);

                let mut scroll = egui::ScrollArea::vertical();
                if just_opened {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll
                    .max_height(scroll_max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if !variant_list.is_empty() {
                            ui.label(
                                RichText::new("VARIANT CHOICES")
                                    .font(super::panels::caption_semibold(ui))
                                    .color(p.text_muted),
                            );
                            egui::Frame::new()
                                .fill(p.surface_sunken)
                                .stroke(egui::Stroke::new(1.0, p.hairline))
                                .corner_radius(tokens::CONTROL_RADIUS)
                                .inner_margin(egui::Margin::same(tokens::S as i8))
                                .show(ui, |ui| {
                                    egui::Grid::new("bd_variant_choices_grid")
                                        .num_columns(3)
                                        .spacing([tokens::M, tokens::XS])
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("Choice")
                                                    .size(tokens::CAPTION)
                                                    .color(p.text_muted)
                                                    .strong(),
                                            );
                                            ui.label(
                                                RichText::new("Condition")
                                                    .size(tokens::CAPTION)
                                                    .color(p.text_muted)
                                                    .strong(),
                                            );
                                            ui.label(
                                                RichText::new("State")
                                                    .size(tokens::CAPTION)
                                                    .color(p.text_muted)
                                                    .strong(),
                                            );
                                            ui.end_row();
                                            for ch in &variant_list {
                                                let name_rt = if ch.active {
                                                    RichText::new(&ch.name).color(p.text).strong()
                                                } else {
                                                    RichText::new(&ch.name).color(p.text_muted)
                                                };
                                                ui.label(name_rt);
                                                let cond = if ch.control.trim().is_empty() {
                                                    "\u{2014}"
                                                } else {
                                                    ch.control.trim()
                                                };
                                                ui.label(RichText::new(cond).color(if ch.active {
                                                    p.text
                                                } else {
                                                    p.text_muted
                                                }));
                                                if ch.active {
                                                    ui.label(
                                                        RichText::new("Active")
                                                            .color(p.accent)
                                                            .strong(),
                                                    );
                                                } else {
                                                    ui.label(
                                                        RichText::new("Inactive")
                                                            .color(p.text_muted),
                                                    );
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });
                            ui.add_space(tokens::S);
                        }

                        let primary_indices: Vec<usize> = st
                            .fields
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| !f.is_mask_meta)
                            .map(|(i, _)| i)
                            .collect();
                        if has_primary {
                            render_param_indices(
                                ui,
                                "primary",
                                &primary_indices,
                                &mut st.fields,
                                &enabled_flags,
                                error_fields,
                                &field_errors,
                                &mut edited_indices,
                                #[cfg(test)]
                                &mut st.field_rects,
                                #[cfg(test)]
                                &mut st.label_rects,
                                max_label_w,
                                p,
                            );
                        }

                        if has_mask_meta {
                            ui.add_space(tokens::XS);
                            let mask_indices: Vec<usize> = st
                                .fields
                                .iter()
                                .enumerate()
                                .filter(|(_, f)| f.is_mask_meta)
                                .map(|(i, _)| i)
                                .collect();
                            egui::CollapsingHeader::new("Edit mask\u{2026}")
                                .id_salt(("bd_edit_mask_section", st.block_handle))
                                .default_open(false)
                                .show(ui, |ui| {
                                    render_param_indices(
                                        ui,
                                        "mask_meta",
                                        &mask_indices,
                                        &mut st.fields,
                                        &enabled_flags,
                                        error_fields,
                                        &field_errors,
                                        &mut edited_indices,
                                        #[cfg(test)]
                                        &mut st.field_rects,
                                        #[cfg(test)]
                                        &mut st.label_rects,
                                        max_label_w,
                                        p,
                                    );
                                });
                        }
                    });
                if !edited_indices.is_empty() {
                    // Refresh Enumerated Constant Value dropdown if OutDataTypeStr changed.
                    if block.mask_type == "Enumerated Constant"
                        && edited_indices
                            .iter()
                            .any(|&i| st.fields.get(i).is_some_and(|f| f.name == "OutDataTypeStr"))
                        && let Some(dt_val) = st
                            .fields
                            .iter()
                            .find(|f| f.name == "OutDataTypeStr")
                            .map(|f| f.value.clone())
                        && let Some(val_field) = st.fields.iter_mut().find(|f| f.name == "Value")
                    {
                        let new_kind =
                            enum_constant_value_kind(&dt_val, &val_field.value, &st.search_dirs);
                        if let FieldKind::Choice(ref opts) = new_kind
                            && !opts.is_empty()
                            && (val_field.value.trim().is_empty()
                                || !opts.iter().any(|o| o == val_field.value.trim()))
                        {
                            val_field.value = opts[0].clone();
                        }
                        val_field.kind = new_kind;
                    }
                    field_errors.retain(|(idx, _)| !edited_indices.contains(idx));
                    st.error_fields.retain(|idx| !edited_indices.contains(idx));
                    if field_errors.is_empty() && st.error_fields.is_empty() {
                        st.error = None;
                    }
                }
                st.field_errors = field_errors;
            }

            if let Some(err) = &st.error {
                ui.add_space(tokens::XS);
                ui.label(RichText::new(err).color(p.error));
            }

            ui.add_space(tokens::XS);
            ui.separator();
            let can_submit = (live_running || !busy) && st.pending.is_none();
            let ref_model_name = if is_model_ref {
                st.fields
                    .iter()
                    .find(|f| f.name == "ModelName")
                    .map(|f| f.value.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .or_else(|| bd_canvas::referenced_model_name(block))
            } else {
                None
            };
            ui.horizontal(|ui| {
                if is_model_ref {
                    let enabled = !busy && ref_model_name.is_some();
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new("Open model")
                                .min_size(egui::vec2(88., tokens::CONTROL)),
                        )
                        .on_hover_text("Open the referenced model in Block Diagram")
                        .clicked()
                        && let Some(name) = ref_model_name.clone()
                    {
                        clicked_open_model = Some(name);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = tokens::S;
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(64., tokens::CONTROL)))
                        .clicked()
                    {
                        clicked_cancel = true;
                    }
                    if ui
                        .add_enabled(
                            can_submit,
                            egui::Button::new("Apply").min_size(egui::vec2(64., tokens::CONTROL)),
                        )
                        .clicked()
                    {
                        clicked_apply = true;
                    }
                    let ok_btn = if can_submit {
                        egui::Button::new(RichText::new("OK").color(p.on_accent))
                            .fill(p.accent_fill)
                            .stroke(egui::Stroke::NONE)
                    } else {
                        egui::Button::new(RichText::new("OK").color(p.text_disabled))
                            .fill(p.surface)
                            .stroke(egui::Stroke::new(1., p.border))
                    }
                    .corner_radius(tokens::CONTROL_RADIUS)
                    .min_size(egui::vec2(64., tokens::CONTROL));
                    if ui.add_enabled(can_submit, ok_btn).clicked() {
                        clicked_ok = true;
                    }
                });
            });
        });

        self.last_rect = resp.map(|r| r.response.rect);

        if let Some(model_name) = clicked_open_model {
            return Some(ParamsAction::OpenModel(model_name));
        }

        if !window_open || clicked_cancel {
            self.state = None;
            return None;
        }
        if clicked_ok || clicked_apply {
            let mode = if clicked_ok {
                SubmitMode::Ok
            } else {
                SubmitMode::Apply
            };
            let st = self.state.as_mut()?;
            // Validate changed enabled expression fields before submitting or closing.
            let block = &d.blocks[block_idx];
            let mut validation_errors: Vec<(usize, String)> = Vec::new();
            for (idx, f) in st.fields.iter().enumerate() {
                if !field_is_enabled(block, &st.fields, &f.name) {
                    continue;
                }
                let changed = match &st.source {
                    ParamSource::Direct => {
                        let current = block.param(&f.name).unwrap_or(&f.original);
                        f.value != current || f.value != f.original
                    }
                    ParamSource::UserMask { .. } => f.value != f.original,
                };
                if changed && let Err(msg) = validate_param_field(block, f) {
                    validation_errors.push((idx, msg));
                }
            }
            if !validation_errors.is_empty() {
                st.error_fields = validation_errors.iter().map(|(i, _)| *i).collect();
                st.field_errors = validation_errors;
                st.error = None;
                return None;
            }
            st.field_errors.clear();
            if live_running {
                match &st.source {
                    ParamSource::Direct => {
                        let pairs: Vec<(String, String)> = st
                            .fields
                            .iter()
                            .filter(|f| f.value != f.original)
                            .map(|f| (f.name.clone(), f.value.clone()))
                            .collect();
                        if !pairs.is_empty() {
                            for (param, value) in &pairs {
                                if let Some(slot) = st
                                    .submitted_live
                                    .iter_mut()
                                    .find(|(p, _)| p.eq_ignore_ascii_case(param))
                                {
                                    slot.1 = value.clone();
                                } else {
                                    st.submitted_live.push((param.clone(), value.clone()));
                                }
                            }
                            let block_path = d.block_path(block_idx);
                            if mode == SubmitMode::Ok {
                                self.state = None;
                            }
                            return Some(ParamsAction::LiveTune { block_path, pairs });
                        }
                    }
                    ParamSource::UserMask { .. } => {
                        let msg = "Masked subsystem parameters cannot be tuned while the simulation is running.".to_string();
                        st.error = Some(msg.clone());
                        return Some(ParamsAction::LiveError(msg));
                    }
                }
                st.error = None;
                st.error_fields.clear();
                if mode == SubmitMode::Ok {
                    self.state = None;
                }
                return None;
            }
            if let Some(plan) = st.build_edit_plan(d, block_idx) {
                st.pending = Some(mode);
                return Some(ParamsAction::Submit(plan));
            }
            st.error = None;
            st.error_fields.clear();
            if mode == SubmitMode::Ok {
                self.state = None;
            }
        }
        None
    }

    #[cfg(test)]
    pub fn title(&self) -> Option<String> {
        self.state
            .as_ref()
            .map(|st| format!("Block Parameters: {}", st.block_name))
    }

    #[cfg(test)]
    pub fn fields(&self) -> &[ParamField] {
        self.state.as_ref().map_or(&[], |st| st.fields.as_slice())
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.state.as_ref().and_then(|st| st.error.as_deref())
    }

    #[cfg(test)]
    pub fn field_error(&self, name: &str) -> Option<&str> {
        let st = self.state.as_ref()?;
        let idx = st.fields.iter().position(|f| f.name == name)?;
        st.field_errors
            .iter()
            .find(|(i, _)| *i == idx)
            .map(|(_, msg)| msg.as_str())
    }

    #[cfg(test)]
    pub fn highlighted_field_names(&self) -> Vec<&str> {
        let Some(st) = &self.state else {
            return Vec::new();
        };
        st.error_fields
            .iter()
            .filter_map(|&i| st.fields.get(i).map(|f| f.name.as_str()))
            .collect()
    }

    #[cfg(test)]
    pub fn field_rect(&self, name: &str) -> Option<egui::Rect> {
        let st = self.state.as_ref()?;
        let idx = st.fields.iter().position(|f| f.name == name)?;
        st.field_rects.get(idx).copied()
    }

    #[cfg(test)]
    pub fn label_rect(&self, name: &str) -> Option<egui::Rect> {
        let st = self.state.as_ref()?;
        let idx = st.fields.iter().position(|f| f.name == name)?;
        st.label_rects.get(idx).copied()
    }

    #[cfg(test)]
    pub fn is_field_enabled(&self, d: &Diagram, name: &str) -> bool {
        let Some(st) = &self.state else {
            return false;
        };
        let Some(idx) = d.block_by_handle(f64::from_bits(st.block_handle)) else {
            return false;
        };
        field_is_enabled(&d.blocks[idx], &st.fields, name)
    }

    #[cfg(test)]
    pub fn set_field_value(&mut self, name: &str, value: &str) -> bool {
        let Some(st) = &mut self.state else {
            return false;
        };
        if let Some(f) = st.fields.iter_mut().find(|f| f.name == name) {
            f.value = value.to_string();
            return true;
        }
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn render_param_indices(
    ui: &mut egui::Ui,
    salt: &str,
    indices: &[usize],
    fields: &mut [ParamField],
    enabled_flags: &[bool],
    error_fields: &[usize],
    field_errors: &[(usize, String)],
    edited_indices: &mut Vec<usize>,
    #[cfg(test)] field_rects: &mut [egui::Rect],
    #[cfg(test)] label_rects: &mut [egui::Rect],
    min_label_w: f32,
    p: &tokens::Palette,
) {
    let mut pos = 0;
    while pos < indices.len() {
        let idx = indices[pos];
        if fields[idx].kind == FieldKind::Multiline {
            let enabled = enabled_flags[idx];
            let field_err = field_errors
                .iter()
                .find(|(e_idx, _)| *e_idx == idx)
                .map(|(_, msg)| msg.as_str());
            let has_err = error_fields.contains(&idx) || field_err.is_some();
            let f = &mut fields[idx];
            let label_color = if has_err {
                p.error
            } else if !enabled {
                p.text_disabled
            } else {
                p.text
            };
            let mut label = RichText::new(&f.label).color(label_color);
            if has_err {
                label = label.strong();
            }
            let lresp = ui.label(label);
            let resp = ui
                .add_enabled_ui(enabled, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut f.value)
                            .id_salt(("bd_param_field", idx))
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(6)
                            .desired_width(f32::INFINITY),
                    )
                })
                .inner;
            if resp.changed() {
                edited_indices.push(idx);
            }
            #[cfg(test)]
            {
                field_rects[idx] = resp.rect;
                label_rects[idx] = lresp.rect;
            }
            let _ = lresp;
            if has_err {
                paint_error_outline(ui, resp.rect, p.error);
            }
            if let Some(msg) = field_err {
                ui.add(
                    egui::Label::new(RichText::new(msg).size(tokens::CAPTION).color(p.error))
                        .wrap(),
                );
            }
            pos += 1;
        } else {
            let group_start = pos;
            while pos < indices.len() && fields[indices[pos]].kind != FieldKind::Multiline {
                pos += 1;
            }
            let group = &indices[group_start..pos];
            let avail_w = ui.available_width();
            let label_font = egui::TextStyle::Body.resolve(ui.style());
            let group_label_w = group
                .iter()
                .map(|&idx| {
                    ui.painter()
                        .layout_no_wrap(fields[idx].label.clone(), label_font.clone(), p.text)
                        .size()
                        .x
                })
                .fold(min_label_w, f32::max);
            let field_w = (avail_w - group_label_w - tokens::S).max(120.0);
            egui::Grid::new(("bd_params_grid", salt, group_start))
                .num_columns(2)
                .spacing([tokens::S, tokens::S])
                .min_col_width(group_label_w)
                .show(ui, |ui| {
                    for &idx in group {
                        let enabled = enabled_flags[idx];
                        let field_err = field_errors
                            .iter()
                            .find(|(e_idx, _)| *e_idx == idx)
                            .map(|(_, msg)| msg.as_str());
                        let has_err = error_fields.contains(&idx) || field_err.is_some();
                        let f = &mut fields[idx];
                        let label_color = if has_err {
                            p.error
                        } else if !enabled {
                            p.text_disabled
                        } else {
                            p.text
                        };
                        let mut label = RichText::new(&f.label).color(label_color);
                        if has_err {
                            label = label.strong();
                        }
                        let lresp = ui.label(label);
                        let resp = ui
                            .add_enabled_ui(enabled, |ui| match &f.kind {
                                FieldKind::Checkbox => {
                                    let mut checked = f.value.eq_ignore_ascii_case("on");
                                    let r = ui.checkbox(&mut checked, "");
                                    if r.changed() {
                                        f.value = if checked { "on".into() } else { "off".into() };
                                        edited_indices.push(idx);
                                    }
                                    r
                                }
                                FieldKind::Choice(options) => {
                                    let before = f.value.clone();
                                    let combo =
                                        egui::ComboBox::from_id_salt(("bd_param_choice", idx))
                                            .width(field_w)
                                            .selected_text(&f.value)
                                            .show_ui(ui, |ui| {
                                                for opt in options {
                                                    ui.selectable_value(
                                                        &mut f.value,
                                                        opt.clone(),
                                                        opt,
                                                    );
                                                }
                                            });
                                    if f.value != before {
                                        edited_indices.push(idx);
                                    }
                                    combo.response
                                }
                                FieldKind::SingleLine => {
                                    let r = ui.add(tokens::input(
                                        egui::TextEdit::singleline(&mut f.value)
                                            .id_salt(("bd_param_field", idx))
                                            .desired_width(field_w),
                                    ));
                                    if r.changed() {
                                        edited_indices.push(idx);
                                    }
                                    r
                                }
                                FieldKind::Multiline => unreachable!(),
                            })
                            .inner;
                        #[cfg(test)]
                        {
                            field_rects[idx] = resp.rect;
                            label_rects[idx] = lresp.rect;
                        }
                        let _ = lresp;
                        if has_err {
                            paint_error_outline(ui, resp.rect, p.error);
                        }
                        ui.end_row();
                        if let Some(msg) = field_err {
                            ui.label("");
                            ui.add(
                                egui::Label::new(
                                    RichText::new(msg).size(tokens::CAPTION).color(p.error),
                                )
                                .wrap(),
                            );
                            ui.end_row();
                        }
                    }
                });
        }
    }
}

fn paint_error_outline(ui: &egui::Ui, rect: egui::Rect, color: egui::Color32) {
    ui.painter().rect_stroke(
        rect,
        tokens::CONTROL_RADIUS as f32,
        egui::Stroke::new(1.5, color),
        egui::StrokeKind::Outside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd_canvas;
    use crate::bd_view::BdView;
    use eframe::egui::{Pos2, Rect, Vec2};
    use matrust::BlocksimExt;
    use matrust::Engine;
    use matrust::blocksim::library::LIBRARY;

    fn engine(script: &str) -> Engine {
        let mut e = Engine::default();
        e.execute(script)
            .unwrap_or_else(|err| panic!("{script}: {err}"));
        e
    }

    fn view_of(e: &mut Engine, m: &str) -> BdView {
        let mut v = BdView::default();
        v.open = true;
        v.show_model(m);
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        v
    }

    fn frame(
        ctx: &egui::Context,
        v: &mut BdView,
        events: Vec<egui::Event>,
        size: Vec2,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        )
    }

    fn drain_edits(e: &mut Engine, v: &mut BdView) -> Vec<Vec<String>> {
        let mut sent = Vec::new();
        while let Some((model, stmts)) = v.take_pending_edit() {
            let res = crate::worker::run_block_diagram_edit(e, &model, &stmts);
            sent.push(stmts);
            let rev = e.blocksim_snapshot(None, 0).revision;
            v.receive_edit(res, rev);
        }
        sent
    }

    fn text_center(out: &egui::FullOutput, target: &str) -> Option<Pos2> {
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == target => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
    }

    fn rendered_texts(out: &egui::FullOutput) -> Vec<String> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect()
    }

    fn click_btn(pos: Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn click_button(ctx: &egui::Context, v: &mut BdView, size: Vec2, label: &str) {
        let mut out = frame(ctx, v, vec![], size);
        let pos = text_center(&out, label).unwrap_or_else(|| {
            // A newly opened egui::Window sizes on its first frame and paints on the second.
            out = frame(ctx, v, vec![], size);
            text_center(&out, label).unwrap_or_else(|| {
                panic!("button {label:?} not found in {:?}", rendered_texts(&out))
            })
        });
        frame(ctx, v, vec![egui::Event::PointerMoved(pos)], size);
        frame(
            ctx,
            v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
    }

    fn block_center(v: &BdView, name: &str) -> Pos2 {
        let d = v.diagram.as_ref().unwrap();
        let rect = v.canvas_rect.unwrap();
        let blocks = bd_canvas::system_blocks(d, &v.parent());
        let i = d.block_in(&v.parent(), name).unwrap();
        let c = bd_canvas::shown_rect(d, &blocks, i).center();
        v.camera.to_screen(rect.min, [c.x as f64, c.y as f64])
    }

    fn get_param_text(e: &mut Engine, block: &str, param: &str) -> String {
        e.execute(&format!(
            "p_out = get_param({}, {});",
            bd_edit::matlab_char(block),
            bd_edit::matlab_char(param)
        ))
        .unwrap();
        match e.workspace().get("p_out").unwrap() {
            matrust::Array::Character(c) => String::from_utf16_lossy(c.units()),
            other => panic!("expected char array for {block}/{param}, got {other:?}"),
        }
    }

    /// Fault 347: raw parameter names as labels, and text to type where the
    /// block knows two choices.
    #[test]
    fn the_rate_transition_dialog_has_readable_labels_and_a_list() {
        let mut e = engine(
            "new_system('m'); add_block('simulink/Signal Attributes/Rate Transition','m/B');",
        );
        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let mut dialog = BdParamsDialog::default();
        dialog.open(&d, d.block_index("B").unwrap());
        let labels: Vec<&str> = dialog.fields().iter().map(|f| &*f.label).collect();
        assert_eq!(
            labels,
            [
                "Ensure data integrity during transfer",
                "Ensure deterministic data transfer",
                "Initial conditions",
                "Output port sample time options",
                "Sample time multiple",
                "Output port sample time",
            ]
        );
        assert_eq!(
            dialog.fields()[3].kind,
            FieldKind::Choice(vec!["Specify".into(), "Inherit".into()])
        );
        let block = &d.blocks[0];
        let enabled = |fields: &[ParamField]| {
            ["OutPortSampleTimeMultiple", "OutPortSampleTime"]
                .map(|name| field_is_enabled(block, fields, name))
        };
        let mut fields = dialog.fields().to_vec();
        assert_eq!(enabled(&fields), [false, true]);
        fields[3].value = "Inherit".into();
        assert_eq!(enabled(&fields), [false, false]);
    }

    /// A list offers nothing the block calls an invalid setting.
    #[test]
    fn every_choice_of_a_list_is_a_setting_of_the_block() {
        let mut e = Engine::default();
        let mut wrong = Vec::new();
        for row in LIBRARY {
            e.execute(&format!(
                "bdclose('all'); new_system('m'); add_block({}, 'm/B');",
                bd_edit::matlab_char(&row.path())
            ))
            .unwrap();
            let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
            let (fields, _) = build_fields(&d, d.block_index("B").unwrap(), &[]);
            for field in &fields {
                let FieldKind::Choice(choices) = &field.kind else {
                    continue;
                };
                if field.name.ends_with("DataTypeStr") || field.name == "RndMeth" {
                    continue;
                }
                for choice in choices {
                    let value = bd_edit::matlab_char(choice);
                    let set = format!("set_param('m/B','{}',{value});", field.name);
                    let refused = |err: &String| {
                        err.contains("invalid setting") || err.contains(&format!("not '{choice}'"))
                    };
                    if let Err(err) = e.execute(&format!("{set} sim('m',0);"))
                        && refused(&err)
                    {
                        wrong.push(format!("{}: {err}", row.name));
                    }
                }
                let back = bd_edit::matlab_char(&field.value);
                let _ = e.execute(&format!("set_param('m/B','{}',{back});", field.name));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn bd_d_every_library_block_dialog_opens() {
        assert!(!LIBRARY.is_empty());
        let mut e = Engine::default();
        let size = Vec2::new(900., 700.);
        for row in LIBRARY {
            e.execute(&format!(
                "bdclose('all'); new_system('m'); add_block({}, 'm/B');",
                bd_edit::matlab_char(&row.path())
            ))
            .unwrap_or_else(|err| panic!("add_block {} failed: {err}", row.path()));
            let d = e
                .blocksim_snapshot(Some("m"), 0)
                .diagram
                .expect("fresh diagram snapshot");
            let idx = d.block_index("B").expect("added block B");
            let mut dlg = BdParamsDialog::default();
            dlg.open(&d, idx);
            assert!(dlg.is_open(), "dialog must open for {}", row.name);
            assert_eq!(dlg.title().as_deref(), Some("Block Parameters: B"));
            let expected_len = if row.block_type == "ModelReference" {
                row.params
                    .iter()
                    .filter(|(n, _)| *n != "ModelNameDialog")
                    .count()
            } else {
                row.params.len()
            };
            assert_eq!(
                dlg.fields().len(),
                expected_len,
                "field count mismatch for {}",
                row.name
            );
            let ctx = egui::Context::default();
            let _ = crate::headless::run(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
                |root| {
                    let _ = dlg.ui(root, &d, false);
                },
            );
            // Second pass paints the freshly sized egui::Window.
            let out = crate::headless::run(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
                |root| {
                    let _ = dlg.ui(root, &d, false);
                },
            );
            let texts = rendered_texts(&out);
            assert!(
                texts.iter().any(|t| t == "Block Parameters: B"),
                "missing title for {}: {texts:?}",
                row.name
            );
            if row.params.is_empty() {
                assert!(
                    texts.iter().any(|t| t == "No parameters"),
                    "missing 'No parameters' body for {}: {texts:?}",
                    row.name
                );
            }
        }
    }

    #[test]
    fn bd_d_on_off_param_renders_checkbox_and_toggles() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Continuous/Integrator','m/I','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("I").unwrap();
        v.params.open(&d, idx);

        let lim = v
            .params
            .fields()
            .iter()
            .find(|f| f.name == "LimitOutput")
            .expect("LimitOutput field");
        assert_eq!(lim.kind, FieldKind::Checkbox);
        assert_eq!(lim.value, "off");

        let ic = v
            .params
            .fields()
            .iter()
            .find(|f| f.name == "InitialCondition")
            .expect("InitialCondition field");
        assert_eq!(ic.kind, FieldKind::SingleLine);

        // Render and click the checkbox on the LimitOutput row.
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let check_pos = v
            .params
            .field_rect("LimitOutput")
            .expect("LimitOutput checkbox rect")
            .center();
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(check_pos)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(check_pos, egui::PointerButton::Primary, true),
                click_btn(check_pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
        assert_eq!(
            v.params
                .fields()
                .iter()
                .find(|f| f.name == "LimitOutput")
                .unwrap()
                .value,
            "on",
            "clicking checkbox toggles 'off' to 'on'"
        );

        click_button(&ctx, &mut v, size, "Apply");
        let sent = drain_edits(&mut e, &mut v);
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0],
            vec!["set_param('m/I', 'LimitOutput', 'on');".to_string()]
        );
        assert_eq!(get_param_text(&mut e, "m/I", "LimitOutput"), "on");
    }

    #[test]
    fn bd_d_apply_gain_persists_and_rereads_snapshot() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Open by double-clicking the Gain block.
        let pos = block_center(&v, "G");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pos)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
        assert!(v.params.is_open());
        assert_eq!(v.params.title().as_deref(), Some("Block Parameters: G"));

        assert!(v.params.set_field_value("Gain", "42"));
        click_button(&ctx, &mut v, size, "Apply");
        let sent = drain_edits(&mut e, &mut v);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0], vec!["set_param('m/G', 'Gain', '42');".to_string()]);
        assert_eq!(get_param_text(&mut e, "m/G", "Gain"), "42");
        // Apply keeps the dialog open and re-reads the new snapshot baseline.
        assert!(v.params.is_open());
        let gain_field = v.params.fields().iter().find(|f| f.name == "Gain").unwrap();
        assert_eq!(gain_field.value, "42");
        assert_eq!(gain_field.original, "42");
    }

    #[test]
    fn bd_d_only_changed_pairs_are_sent_in_single_set_param() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        v.params.open(&d, d.block_index("G").unwrap());
        assert_eq!(v.params.fields().len(), 12);

        // Change two fields out of 12; leave the other 10 untouched.
        assert!(v.params.set_field_value("Gain", "3.5"));
        assert!(v.params.set_field_value("SaturateOnIntegerOverflow", "on"));

        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "Apply");
        let sent = drain_edits(&mut e, &mut v);
        assert_eq!(sent.len(), 1, "one edit job");
        assert_eq!(sent[0].len(), 1, "one set_param statement");
        assert_eq!(
            sent[0][0],
            "set_param('m/G', 'Gain', '3.5', 'SaturateOnIntegerOverflow', 'on');"
        );
        // Clicking Apply again with no further changes sends nothing.
        click_button(&ctx, &mut v, size, "Apply");
        assert!(drain_edits(&mut e, &mut v).is_empty());
    }

    #[test]
    fn bd_d_bad_value_keeps_dialog_open_with_inline_error_and_highlight() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Sum','m/Add','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let before_rev = v.revision;
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("Add").unwrap();
        let old_inputs = d.blocks[idx].param("Inputs").unwrap().to_string();
        v.params.open(&d, idx);

        // Invalid Sum Inputs string triggers an engine error in set_param.
        assert!(v.params.set_field_value("Inputs", "+x"));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "OK");
        let sent = drain_edits(&mut e, &mut v);
        assert_eq!(sent.len(), 1);

        // Dialog stays open, typed value preserved, error text inline, field highlighted.
        assert!(v.params.is_open(), "dialog stays open on error");
        let err = v.params.error().expect("engine error stored in dialog");
        assert!(err.contains("Inputs"), "unexpected error: {err}");
        assert_eq!(v.params.highlighted_field_names(), vec!["Inputs"]);
        assert_eq!(
            v.params
                .fields()
                .iter()
                .find(|f| f.name == "Inputs")
                .unwrap()
                .value,
            "+x",
            "typed value stays intact"
        );
        // Snapshot and engine remain unchanged.
        assert_eq!(v.revision, before_rev);
        assert_eq!(
            v.diagram.as_ref().unwrap().blocks[idx].param("Inputs"),
            Some(old_inputs.as_str())
        );
        assert_eq!(get_param_text(&mut e, "m/Add", "Inputs"), old_inputs);
        assert!(v.error.is_none(), "error stays inline inside the dialog");

        // Error text renders inside the dialog window.
        let out = frame(&ctx, &mut v, vec![], size);
        let texts = rendered_texts(&out);
        assert!(
            texts.iter().any(|t| t.contains("Invalid setting '+x'")),
            "inline error must be rendered: {texts:?}"
        );
    }

    #[test]
    fn bd_d_cancel_and_escape_close_without_job() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("G").unwrap();
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);

        // Edit and click Cancel -> closes without queueing a job.
        v.params.open(&d, idx);
        assert!(v.params.set_field_value("Gain", "999"));
        click_button(&ctx, &mut v, size, "Cancel");
        assert!(!v.params.is_open());
        assert!(v.take_pending_edit().is_none());
        assert_eq!(get_param_text(&mut e, "m/G", "Gain"), "1");

        // Reopen, edit, and press Escape -> closes without queueing a job.
        v.params.open(&d, idx);
        assert!(v.params.set_field_value("Gain", "888"));
        frame(&ctx, &mut v, vec![], size);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
            size,
        );
        assert!(!v.params.is_open());
        assert!(v.take_pending_edit().is_none());
        assert_eq!(get_param_text(&mut e, "m/G", "Gain"), "1");
    }

    #[test]
    fn bd_d_subsystem_double_click_opens_subsystem_not_params() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[100 100 180 150]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        let pos = block_center(&v, "Sub");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pos)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
        assert_eq!(v.path, ["Sub"], "double-click still enters Subsystem");
        assert!(
            !v.params.is_open(),
            "double-click on Subsystem must not open Block Parameters"
        );
    }

    #[test]
    fn bd_d_matlab_function_script_is_multiline_and_applies() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/User-Defined Functions/MATLAB Function','m/Fn','Position',[100 100 180 150]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("Fn").unwrap();
        v.params.open(&d, idx);

        let script = v
            .params
            .fields()
            .iter()
            .find(|f| f.name == "Script")
            .expect("Script field");
        assert_eq!(script.kind, FieldKind::Multiline);
        let ts = v
            .params
            .fields()
            .iter()
            .find(|f| f.name == "SampleTime")
            .expect("SampleTime field");
        assert_eq!(ts.kind, FieldKind::SingleLine);

        // Apply a new multi-line script with two inputs -> ports update too.
        let next_script = "function y = fcn(a, b)\ny = a + b;\n";
        assert!(v.params.set_field_value("Script", next_script));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "Apply");
        let sent = drain_edits(&mut e, &mut v);
        assert_eq!(sent.len(), 1);
        assert_eq!(get_param_text(&mut e, "m/Fn", "Script"), next_script);
        let d_after = v.diagram.as_ref().unwrap();
        assert_eq!(
            bd_canvas::port_counts(&d_after.blocks[d_after.block_index("Fn").unwrap()]),
            (2, 1, 0)
        );
    }

    #[test]
    fn bd_d_undo_restores_previous_parameter_values() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Gain','2','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        v.params.open(&d, d.block_index("G").unwrap());
        assert!(v.params.set_field_value("Gain", "15"));

        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "OK");
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        assert!(!v.params.is_open());
        assert_eq!(get_param_text(&mut e, "m/G", "Gain"), "15");
        assert!(v.can_undo());

        // Ctrl+Z restores Gain back to '2'.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        assert_eq!(get_param_text(&mut e, "m/G", "Gain"), "2");
        let d_back = v.diagram.as_ref().unwrap();
        assert_eq!(
            d_back.blocks[d_back.block_index("G").unwrap()].param("Gain"),
            Some("2")
        );
    }

    #[test]
    fn bd_d_open_triggers_enter_and_context_menu() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[80 100 130 140]); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[240 100 320 150]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // 1. Select Sub and press Enter -> opens Block Parameters for Sub.
        let sub_pos = block_center(&v, "Sub");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(sub_pos)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(sub_pos, egui::PointerButton::Primary, true),
                click_btn(sub_pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
        assert_eq!(v.selected_block_names(), ["Sub"]);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(v.params.title().as_deref(), Some("Block Parameters: Sub"));
        v.params.close();
        frame(&ctx, &mut v, vec![], size);

        // 2. Right-click G -> context menu "Block Parameters" opens dialog for G.
        let g_pos = block_center(&v, "G");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(g_pos)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(g_pos, egui::PointerButton::Secondary, true),
                click_btn(g_pos, egui::PointerButton::Secondary, false),
            ],
            size,
        );
        let menu_out = frame(&ctx, &mut v, vec![], size);
        let item_pos = text_center(&menu_out, "Block Parameters").unwrap_or_else(|| {
            panic!(
                "context menu missing 'Block Parameters': {:?}",
                rendered_texts(&menu_out)
            )
        });
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(item_pos)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(item_pos, egui::PointerButton::Primary, true),
                click_btn(item_pos, egui::PointerButton::Primary, false),
            ],
            size,
        );
        assert!(v.params.is_open());
        assert_eq!(v.params.title().as_deref(), Some("Block Parameters: G"));
    }

    #[test]
    fn bd_d_no_params_block_shows_no_parameters_body() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sinks/Terminator','m/T','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        v.params.open(&d, d.block_index("T").unwrap());
        assert!(v.params.fields().is_empty());

        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        let out = frame(&ctx, &mut v, vec![], size);
        let texts = rendered_texts(&out);
        assert!(
            texts.iter().any(|t| t == "No parameters"),
            "missing 'No parameters' in {texts:?}"
        );
        // OK closes cleanly without any edit job.
        click_button(&ctx, &mut v, size, "OK");
        assert!(!v.params.is_open());
        assert!(v.take_pending_edit().is_none());
    }

    #[test]
    fn bd_d_port_count_param_updates_block_ports() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Sum','m/S','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("S").unwrap();
        assert_eq!(bd_canvas::port_counts(&d.blocks[idx]), (2, 1, 0));

        v.params.open(&d, idx);
        assert!(v.params.set_field_value("Inputs", "|+++-"));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "OK");
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        assert!(!v.params.is_open());

        let d_after = v.diagram.as_ref().unwrap();
        assert_eq!(
            bd_canvas::port_counts(&d_after.blocks[d_after.block_index("S").unwrap()]),
            (4, 1, 0)
        );
        assert_eq!(get_param_text(&mut e, "m/S", "Inputs"), "|+++-");
    }

    #[test]
    fn bd_d_masked_blocks_show_mask_params_and_apply() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Continuous/PID Controller','m/PID','Position',[80 100 140 140]); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[220 100 300 150]); \
             set_param('m/Sub','Mask','on','MaskVariables','k=@1;bias=@2;', \
                       'MaskPromptString','Scale k|Offset','MaskValueString','4|1.5');",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();

        // 1. Library masked block (PID Controller) shows its mask parameters (P, I, D, N, ...).
        v.params.open(&d, d.block_index("PID").unwrap());
        let pid_names: Vec<&str> = v.params.fields().iter().map(|f| f.name.as_str()).collect();
        assert!(pid_names.contains(&"P") && pid_names.contains(&"I") && pid_names.contains(&"D"));
        assert!(v.params.set_field_value("P", "2.5"));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "OK");
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        assert_eq!(get_param_text(&mut e, "m/PID", "P"), "2.5");

        // 2. User-masked Subsystem shows its mask variables and writes MaskValueString.
        let d = v.diagram.clone().unwrap();
        v.params.open(&d, d.block_index("Sub").unwrap());
        assert_eq!(v.params.fields().len(), 2);
        assert_eq!(v.params.fields()[0].name, "k");
        assert_eq!(v.params.fields()[0].label, "Scale k");
        assert_eq!(v.params.fields()[0].value, "4");
        assert_eq!(v.params.fields()[1].name, "bias");
        assert_eq!(v.params.fields()[1].label, "Offset");
        assert_eq!(v.params.fields()[1].value, "1.5");

        assert!(v.params.set_field_value("k", "10"));
        click_button(&ctx, &mut v, size, "OK");
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        assert_eq!(get_param_text(&mut e, "m/Sub", "MaskValueString"), "10|1.5");
    }

    #[test]
    fn bd_d_multiline_for_any_value_with_newline_and_quoting() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G''1','Position',[100 100 140 140]); \
             set_param('m/G''1','Gain',['1', char(10), '+ 2']);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("G'1").unwrap();
        v.params.open(&d, idx);

        let gain = v.params.fields().iter().find(|f| f.name == "Gain").unwrap();
        assert_eq!(gain.kind, FieldKind::Multiline);
        assert_eq!(gain.value, "1\n+ 2");

        assert!(v.params.set_field_value("Gain", "3\n+ 4"));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "OK");
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        assert_eq!(get_param_text(&mut e, "m/G'1", "Gain"), "3\n+ 4");
    }

    #[test]
    fn bd_fxr_b_7_undo_port_reduction_restores_wire_and_signals() {
        use matrust::blocksim::diagram::{PortKind, PortRef};

        let mut e = engine(
            "new_system('m'); \
             set_param('m','StopTime','1','SolverType','Fixed-step','FixedStep','0.5'); \
             add_block('simulink/Sources/Constant','m/C1','Value','3','Position',[0 40 30 70]); \
             add_block('simulink/Sources/Constant','m/C2','Value','7','Position',[0 100 30 130]); \
             add_block('simulink/Math Operations/Sum','m/Sum','Inputs','++','Position',[100 60 140 110]); \
             add_block('simulink/Sinks/Out1','m/Out1','Position',[200 70 230 100]); \
             add_line('m','C1/1','Sum/1'); \
             add_line('m','C2/1','Sum/2'); \
             add_line('m','Sum/1','Out1/1');",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let sum_idx = d.block_index("Sum").unwrap();
        v.params.open(&d, sum_idx);
        assert!(v.params.set_field_value("Inputs", "+"));

        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "OK");
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        let d_reduced = v.diagram.as_ref().unwrap();
        assert_eq!(d_reduced.lines.len(), 2, "C2 -> Sum/2 wire dropped");

        // Undo via Ctrl+Z must restore Sum Inputs '++' AND the C2 -> Sum/2 wire.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v).len(), 1);
        let d_back = v.diagram.as_ref().unwrap();
        let sum_back = d_back.block_index("Sum").unwrap();
        assert_eq!(d_back.blocks[sum_back].ports.inport.len(), 2);
        assert!(
            d_back
                .line_into(PortRef {
                    block: sum_back,
                    port: 2,
                    kind: PortKind::Inport,
                })
                .is_some(),
            "Undo after reducing Sum Inputs must restore the wire to port 2"
        );
        e.execute("out = sim('m'); y = out.yout{1}.Values.Data(end);")
            .unwrap();
        let ws = e.workspace();
        let matrust::Array::Numeric(y) = ws.get("y").unwrap() else {
            panic!("expected numeric y");
        };
        assert!(
            (y.data()[0] - 10.0).abs() < 1e-12,
            "expected 3 + 7 = 10 after Undo, got {}",
            y.data()[0]
        );

        // Output and state port reductions must also restore signal Name and DataLogging.
        let mut e2 = engine(
            "new_system('m2'); \
             add_block('simulink/Sources/Constant','m2/C','Value','[1 2]'); \
             add_block('simulink/Signal Routing/Demux','m2/D','Outputs','2'); \
             add_block('simulink/Continuous/Integrator','m2/I','ShowStatePort','on'); \
             add_block('simulink/Sinks/Scope','m2/S1'); \
             add_block('simulink/Sinks/Scope','m2/S2'); \
             add_line('m2','C/1','D/1'); \
             add_line('m2','D/2','S1/1'); \
             add_line('m2','I/State','S2/1'); \
             set_param(get_param('m2/D','PortHandles').Outport(2),'Name','d2','DataLogging','on'); \
             set_param(get_param('m2/I','PortHandles').State(1),'Name','ist','DataLogging','on');",
        );
        let mut v2 = view_of(&mut e2, "m2");
        let d2 = v2.diagram.clone().unwrap();
        v2.params.open(&d2, d2.block_index("D").unwrap());
        assert!(v2.params.set_field_value("Outputs", "1"));
        click_button(&ctx, &mut v2, size, "OK");
        assert_eq!(drain_edits(&mut e2, &mut v2).len(), 1);
        frame(
            &ctx,
            &mut v2,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e2, &mut v2).len(), 1);
        let d2_back = v2.diagram.as_ref().unwrap();
        let demux_p2 = PortRef {
            block: d2_back.block_index("D").unwrap(),
            port: 2,
            kind: PortKind::Outport,
        };
        assert!(d2_back.line_from(demux_p2).is_some());
        let sig_d2 = d2_back.signal(demux_p2);
        assert_eq!(sig_d2.name, "d2");
        assert!(sig_d2.logged);

        let d2 = v2.diagram.clone().unwrap();
        v2.params.open(&d2, d2.block_index("I").unwrap());
        assert!(v2.params.set_field_value("ShowStatePort", "off"));
        click_button(&ctx, &mut v2, size, "OK");
        assert_eq!(drain_edits(&mut e2, &mut v2).len(), 1);
        frame(
            &ctx,
            &mut v2,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e2, &mut v2).len(), 1);
        let d2_back = v2.diagram.as_ref().unwrap();
        let st_p1 = PortRef {
            block: d2_back.block_index("I").unwrap(),
            port: 1,
            kind: PortKind::State,
        };
        assert!(d2_back.line_from(st_p1).is_some());
        let sig_st = d2_back.signal(st_p1);
        assert_eq!(sig_st.name, "ist");
        assert!(sig_st.logged);
    }

    #[test]
    fn bd_fxr_b_12_oversized_mask_slot_rejected_without_panic() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[100 100 180 150]); \
             set_param('m/Sub','Mask','on','MaskVariables','k=@18446744073709551615;');",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("Sub").unwrap();
        v.params.open(&d, idx);

        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        // Before the fix, 'k' is accepted as a UserMask field and Apply panics with capacity overflow.
        if v.params.set_field_value("k", "42") {
            click_button(&ctx, &mut v, size, "Apply");
        }
        assert!(
            v.params.fields().iter().any(|f| f.name == "MaskVariables"),
            "oversized mask slot must fall back to raw Subsystem parameters"
        );
        assert!(
            !v.params.fields().iter().any(|f| f.name == "k"),
            "oversized mask slot must not build a UserMask field"
        );

        // Also reject slots exceeding MAX_VALUE or too many mask fields without huge allocation.
        e.execute("set_param('m/Sub','MaskVariables','k=@65537;');")
            .unwrap();
        let d2 = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        v.params.open(&d2, d2.block_index("Sub").unwrap());
        assert!(
            v.params.fields().iter().any(|f| f.name == "MaskVariables"),
            "slot exceeding max encoded mask length must be rejected"
        );

        let many: String = (1..=300).map(|i| format!("v{i}=@{i};")).collect();
        e.execute(&format!(
            "set_param('m/Sub','MaskVariables',{});",
            bd_edit::matlab_char(&many)
        ))
        .unwrap();
        let d3 = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        v.params.open(&d3, d3.block_index("Sub").unwrap());
        assert!(
            v.params.fields().iter().any(|f| f.name == "MaskVariables"),
            "mask with >256 fields must be rejected before building dialog"
        );
    }

    #[test]
    fn bd_u1_m2_s6_params_opens_below_toolbar_and_resizes_to_content() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Continuous/PID Controller','m/PID','Position',[80 80 140 120]); \
             add_block('simulink/Continuous/Transfer Fcn','m/Plant','Position',[200 80 260 120]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(1024., 700.);
        frame(&ctx, &mut v, vec![], size);
        let canvas = v.canvas_rect.expect("canvas_rect");

        // Open tall PID Controller dialog first.
        let d = v.diagram.clone().unwrap();
        v.params.open(&d, d.block_index("PID").unwrap());
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let pid_rect = v.params.last_rect.expect("PID dialog rect");
        assert!(
            pid_rect.top() >= canvas.top() - 0.5,
            "Block Parameters dialog top ({}) must sit below toolbar (canvas top {})",
            pid_rect.top(),
            canvas.top()
        );

        // Close and open short Transfer Fcn dialog -> height must shrink to fit its content.
        v.params.close();
        frame(&ctx, &mut v, vec![], size);
        v.params.open(&d, d.block_index("Plant").unwrap());
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let tf_rect = v.params.last_rect.expect("Transfer Fcn dialog rect");
        assert!(
            tf_rect.top() >= canvas.top() - 0.5,
            "Transfer Fcn dialog top ({}) must sit below toolbar (canvas top {})",
            tf_rect.top(),
            canvas.top()
        );
        assert!(
            tf_rect.height() + 40.0 < pid_rect.height(),
            "short Transfer Fcn dialog ({}) must shrink significantly below tall PID dialog ({})",
            tf_rect.height(),
            pid_rect.height()
        );
    }

    #[test]
    fn bd_u2_s1_readable_prompts_and_enum_dropdowns() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[40 40 100 80]); \
             add_block('simulink/Continuous/PID Controller','m/PID','Position',[140 40 200 80]); \
             add_block('simulink/Continuous/Integrator','m/I','Position',[240 40 300 80]); \
             add_block('simulink/Continuous/Transfer Fcn','m/TF','Position',[340 40 400 80]); \
             add_block('simulink/Continuous/State-Space','m/SS','Position',[440 40 500 80]); \
             add_block('simulink/Sinks/Scope','m/Sc','Position',[540 40 600 80]); \
             add_block('simulink/Discrete/Discrete-Time Integrator','m/DTI','Position',[40 140 100 180]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();

        // Gain: readable prompts + Choice dropdowns for Multiplication, RndMeth, ParamDataTypeStr.
        v.params.open(&d, d.block_index("G").unwrap());
        let g_fields = v.params.fields();
        fn find<'a>(fields: &'a [ParamField], name: &str) -> &'a ParamField {
            fields
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("missing field {name}"))
        }
        assert_eq!(find(g_fields, "ParamMin").label, "Parameter minimum");
        assert_eq!(find(g_fields, "RndMeth").label, "Rounding mode");
        assert_eq!(
            find(g_fields, "SaturateOnIntegerOverflow").label,
            "Saturate on integer overflow"
        );
        match &find(g_fields, "Multiplication").kind {
            FieldKind::Choice(opts) => {
                assert!(opts.iter().any(|o| o == "Element-wise(K.*u)"));
                assert!(opts.iter().any(|o| o == "Matrix(K*u)"));
            }
            other => panic!("Multiplication must be Choice, got {other:?}"),
        }
        match &find(g_fields, "RndMeth").kind {
            FieldKind::Choice(opts) => {
                assert!(opts.iter().any(|o| o == "Floor"));
                assert!(opts.iter().any(|o| o == "Nearest"));
                assert!(opts.iter().any(|o| o == "Zero"));
            }
            other => panic!("RndMeth must be Choice, got {other:?}"),
        }
        assert!(matches!(
            find(g_fields, "ParamDataTypeStr").kind,
            FieldKind::Choice(_)
        ));
        assert!(matches!(
            find(g_fields, "OutDataTypeStr").kind,
            FieldKind::Choice(_)
        ));

        // PID Controller: readable prompts matching PID Tuner + Choice dropdowns.
        v.params.open(&d, d.block_index("PID").unwrap());
        let pid_fields = v.params.fields();
        assert_eq!(find(pid_fields, "Controller").label, "Controller type");
        assert_eq!(find(pid_fields, "P").label, "Proportional (P)");
        assert_eq!(find(pid_fields, "TimeDomain").label, "Time domain");
        match &find(pid_fields, "Controller").kind {
            FieldKind::Choice(opts) => {
                assert!(opts.iter().any(|o| o == "PID"));
                assert!(opts.iter().any(|o| o == "PI"));
            }
            other => panic!("Controller must be Choice, got {other:?}"),
        }
        assert!(matches!(
            find(pid_fields, "Form").kind,
            FieldKind::Choice(_)
        ));
        assert!(matches!(
            find(pid_fields, "TimeDomain").kind,
            FieldKind::Choice(_)
        ));

        // Integrator, Transfer Fcn, State-Space, Scope, Discrete-Time Integrator.
        v.params.open(&d, d.block_index("I").unwrap());
        let i_fields = v.params.fields();
        assert_eq!(find(i_fields, "ExternalReset").label, "External reset");
        assert!(matches!(
            find(i_fields, "ExternalReset").kind,
            FieldKind::Choice(_)
        ));
        assert!(matches!(
            find(i_fields, "InitialConditionSource").kind,
            FieldKind::Choice(_)
        ));

        v.params.open(&d, d.block_index("TF").unwrap());
        assert_eq!(
            find(v.params.fields(), "Numerator").label,
            "Numerator coefficients"
        );

        v.params.open(&d, d.block_index("SS").unwrap());
        assert_eq!(find(v.params.fields(), "A").label, "A matrix");

        v.params.open(&d, d.block_index("Sc").unwrap());
        assert_eq!(
            find(v.params.fields(), "DataLoggingVariableName").label,
            "Variable name"
        );
        assert!(matches!(
            find(v.params.fields(), "DataLoggingSaveFormat").kind,
            FieldKind::Choice(_)
        ));

        v.params.open(&d, d.block_index("DTI").unwrap());
        assert_eq!(
            find(v.params.fields(), "IntegratorMethod").label,
            "Integrator method"
        );
        assert!(matches!(
            find(v.params.fields(), "IntegratorMethod").kind,
            FieldKind::Choice(_)
        ));

        // CamelCase fallback splits unknown names cleanly.
        assert_eq!(split_camel_case("CustomLimitValue"), "Custom limit value");
        assert_eq!(split_camel_case("ICPrevOutput"), "IC prev output");

        // Rendering the dialog paints the readable labels without raw names.
        v.params.open(&d, d.block_index("G").unwrap());
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![], Vec2::new(900., 700.));
        let out = frame(&ctx, &mut v, vec![], Vec2::new(900., 700.));
        let texts = rendered_texts(&out);
        assert!(texts.iter().any(|t| t == "Rounding mode"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "RndMeth"), "{texts:?}");
    }

    #[test]
    fn bd_u2_s2_param_validation_rejects_bad_expr_without_applying() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[80 80 140 120]);",
        );
        let mut v = view_of(&mut e, "m");
        let before_rev = v.revision;
        let d = v.diagram.clone().unwrap();
        let idx = d.block_index("G").unwrap();
        v.params.open(&d, idx);

        // Type invalid MATLAB expression `[1 2` in Gain and click OK.
        assert!(v.params.set_field_value("Gain", "[1 2"));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        click_button(&ctx, &mut v, size, "OK");

        // Must NOT submit an edit job, must keep dialog open, highlight Gain, and show inline error.
        assert!(
            v.take_pending_edit().is_none(),
            "invalid MATLAB expression must not be applied"
        );
        assert!(v.params.is_open(), "dialog stays open on validation error");
        assert_eq!(v.params.highlighted_field_names(), vec!["Gain"]);
        let ferr = v
            .params
            .field_error("Gain")
            .expect("field error next to Gain");
        assert!(ferr.contains("Invalid expression"), "got: {ferr}");
        assert_eq!(v.revision, before_rev);
        assert_eq!(get_param_text(&mut e, "m/G", "Gain"), "1");

        // Error message renders inline inside the dialog.
        let out = frame(&ctx, &mut v, vec![], size);
        let texts = rendered_texts(&out);
        assert!(
            texts.iter().any(|t| t.contains("Invalid expression")),
            "inline validation error must render: {texts:?}"
        );

        // Fix the expression to valid MATLAB `2*3` and click OK -> submits and closes cleanly.
        assert!(v.params.set_field_value("Gain", "2*3"));
        click_button(&ctx, &mut v, size, "OK");
        let sent = drain_edits(&mut e, &mut v);
        assert_eq!(sent.len(), 1);
        assert!(!v.params.is_open());
        assert_eq!(get_param_text(&mut e, "m/G", "Gain"), "2*3");
    }

    #[test]
    fn bd_u3_s2_subsystem_variant_and_model_dialogs() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[40 40 120 90]); \
             add_block('simulink/Ports & Subsystems/Model','m/Ref','ModelName','plant','Position',[160 40 240 90]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);

        // Plain Subsystem: raw mask fields are hidden under collapsed "Edit mask…",
        // and ShowPortLabels / Permissions are Choice dropdowns.
        v.params.open(&d, d.block_index("Sub").unwrap());
        let fields = v.params.fields();
        for mask_param in [
            "Mask",
            "MaskType",
            "MaskVariables",
            "MaskValueString",
            "MaskPromptString",
            "MaskInitialization",
        ] {
            let f = fields
                .iter()
                .find(|f| f.name == mask_param)
                .unwrap_or_else(|| panic!("expected mask meta field {mask_param}"));
            assert!(
                f.is_mask_meta,
                "{mask_param} must be marked is_mask_meta so it stays hidden by default"
            );
        }
        assert!(matches!(
            fields
                .iter()
                .find(|f| f.name == "ShowPortLabels")
                .unwrap()
                .kind,
            FieldKind::Choice(_)
        ));
        assert!(matches!(
            fields
                .iter()
                .find(|f| f.name == "Permissions")
                .unwrap()
                .kind,
            FieldKind::Choice(_)
        ));
        frame(&ctx, &mut v, vec![], size);
        let out = frame(&ctx, &mut v, vec![], size);
        let texts = rendered_texts(&out);
        assert!(
            texts.iter().any(|t| t == "Edit mask\u{2026}"),
            "Edit mask… section must be offered: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "Mask variables"),
            "raw mask fields must be collapsed by default: {texts:?}"
        );

        // ModelReference: one model-name field (no ModelNameDialog) + SimulationMode dropdown.
        v.params.open(&d, d.block_index("Ref").unwrap());
        let ref_fields = v.params.fields();
        assert!(ref_fields.iter().any(|f| f.name == "ModelName"));
        assert!(
            !ref_fields.iter().any(|f| f.name == "ModelNameDialog"),
            "Model dialog must not duplicate ModelNameDialog"
        );
        assert!(matches!(
            ref_fields
                .iter()
                .find(|f| f.name == "SimulationMode")
                .unwrap()
                .kind,
            FieldKind::Choice(_)
        ));
    }

    #[test]
    fn bd_u3_s3_enumerated_constant_dialog_dropdowns() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("TrafficLight.m"),
            "classdef TrafficLight < Simulink.IntEnumType\n\
             enumeration\n\
                 Red(0)\n\
                 Yellow(1)\n\
                 Green(2)\n\
             end\n\
             end\n",
        )
        .unwrap();
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Enumerated Constant','m/EC','Position',[40 40 120 90]); \
             set_param('m/EC','OutDataTypeStr','Enum: TrafficLight','Value','TrafficLight.Green');",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let dirs = vec![dir.path().to_path_buf()];
        v.params
            .open_with_dirs(&d, d.block_index("EC").unwrap(), &dirs);

        let dt = v
            .params
            .fields()
            .iter()
            .find(|f| f.name == "OutDataTypeStr")
            .unwrap();
        match &dt.kind {
            FieldKind::Choice(opts) => {
                assert!(
                    opts.iter().any(|o| o == "Enum: TrafficLight"),
                    "enum data type must be listed: {opts:?}"
                );
                assert!(
                    opts.iter().all(|o| o.starts_with("Enum:")),
                    "Enumerated Constant must not list non-enum data types: {opts:?}"
                );
            }
            other => panic!("OutDataTypeStr must be Choice, got {other:?}"),
        }
        let val = v
            .params
            .fields()
            .iter()
            .find(|f| f.name == "Value")
            .unwrap();
        match &val.kind {
            FieldKind::Choice(members) => {
                assert_eq!(
                    members,
                    &vec![
                        "TrafficLight.Red".to_string(),
                        "TrafficLight.Yellow".to_string(),
                        "TrafficLight.Green".to_string(),
                    ]
                );
            }
            other => panic!("Value must be Choice of enum members, got {other:?}"),
        }
    }

    #[test]
    fn bd_u3_n6_n7_n15_params_width_missing_bracket_alignment_and_integrator_disabled() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[40 40 100 80]); \
             add_block('simulink/Continuous/Integrator','m/I','Position',[140 40 200 80]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let ctx = egui::Context::default();
        let size = Vec2::new(960., 700.);

        // N6 + N7: Gain dialog fields exceed old 220 px fixed width, `[1 2` reports "missing ]",
        // and the "Gain" label stays vertically aligned with its input box.
        v.params.open(&d, d.block_index("G").unwrap());
        assert!(v.params.set_field_value("Gain", "[1 2"));
        click_button(&ctx, &mut v, size, "OK");
        let ferr = v.params.field_error("Gain").expect("Gain error");
        assert!(
            ferr.contains("missing ]"),
            "expected 'missing ]' for `[1 2`, got: {ferr}"
        );
        frame(&ctx, &mut v, vec![], size);
        let gain_rect = v.params.field_rect("Gain").expect("Gain field rect");
        let label_rect = v.params.label_rect("Gain").expect("Gain label rect");
        assert!(
            gain_rect.width() > 220.0,
            "dialog input must use available dialog width (>220 px), got {}",
            gain_rect.width()
        );
        assert!(
            (label_rect.center().y - gain_rect.center().y).abs() <= 4.0,
            "Gain label center y ({}) must align with field center y ({})",
            label_rect.center().y,
            gain_rect.center().y
        );

        // N15 (old N15): Integrator saturation & wrap limit fields disabled while checkboxes are off.
        v.params.open(&d, d.block_index("I").unwrap());
        assert!(!v.params.is_field_enabled(&d, "UpperSaturationLimit"));
        assert!(!v.params.is_field_enabled(&d, "LowerSaturationLimit"));
        assert!(!v.params.is_field_enabled(&d, "WrappedStateUpperValue"));
        assert!(!v.params.is_field_enabled(&d, "WrappedStateLowerValue"));

        assert!(v.params.set_field_value("LimitOutput", "on"));
        assert!(v.params.is_field_enabled(&d, "UpperSaturationLimit"));
        assert!(v.params.is_field_enabled(&d, "LowerSaturationLimit"));
        assert!(!v.params.is_field_enabled(&d, "WrappedStateUpperValue"));

        assert!(v.params.set_field_value("WrapState", "on"));
        assert!(v.params.is_field_enabled(&d, "WrappedStateUpperValue"));
        assert!(v.params.is_field_enabled(&d, "WrappedStateLowerValue"));
    }

    #[test]
    fn bd_u4_n6_dialog_fields_reach_right_edge_minus_padding() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/Damper','Gain','damping','Position',[40 40 100 80]); \
             add_block('simulink/Sources/Enumerated Constant','m/EC','OutDataTypeStr','Enum: TrafficLight','Value','TrafficLight.Green','Position',[140 40 200 80]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let ctx = egui::Context::default();
        let size = Vec2::new(960., 700.);

        // Gain dialog (scrollable): both SingleLine (Gain) and Choice (Multiplication) reach the right edge.
        v.params.open(&d, d.block_index("Damper").unwrap());
        for _ in 0..3 {
            frame(&ctx, &mut v, vec![], size);
        }
        let dlg = v.params.last_rect.expect("Gain dialog rect");
        let gain_r = v.params.field_rect("Gain").expect("Gain rect");
        let mult_r = v.params.field_rect("Multiplication").expect("Mult rect");
        let gain_gap = dlg.right() - gain_r.right();
        let mult_gap = dlg.right() - mult_r.right();
        assert!(
            (4.0..=28.0).contains(&gain_gap),
            "Gain field right edge ({}) should sit near dialog right ({}) minus padding/scrollbar, gap={gain_gap}",
            gain_r.right(),
            dlg.right()
        );
        assert!(
            (4.0..=28.0).contains(&mult_gap),
            "Multiplication combo right edge ({}) should sit near dialog right ({}) minus padding/scrollbar, gap={mult_gap}",
            mult_r.right(),
            dlg.right()
        );
        assert!(
            (gain_r.right() - mult_r.right()).abs() <= 4.0,
            "SingleLine ({}) and ComboBox ({}) right edges should align",
            gain_r.right(),
            mult_r.right()
        );

        // Enumerated Constant dialog (short, non-scrolling): fields reach dialog right edge minus 8 px padding.
        v.params.open(&d, d.block_index("EC").unwrap());
        for _ in 0..3 {
            frame(&ctx, &mut v, vec![], size);
        }
        let ec_dlg = v.params.last_rect.expect("EC dialog rect");
        let dt_r = v
            .params
            .field_rect("OutDataTypeStr")
            .expect("OutDataTypeStr rect");
        let st_r = v.params.field_rect("SampleTime").expect("SampleTime rect");
        let dt_gap = ec_dlg.right() - dt_r.right();
        let st_gap = ec_dlg.right() - st_r.right();
        assert!(
            (6.0..=12.0).contains(&dt_gap),
            "EC OutDataTypeStr gap from dialog right should be ~8 px, got {dt_gap} (field={}, dlg={})",
            dt_r.right(),
            ec_dlg.right()
        );
        assert!(
            (6.0..=12.0).contains(&st_gap),
            "EC SampleTime gap from dialog right should be ~8 px, got {st_gap} (field={}, dlg={})",
            st_r.right(),
            ec_dlg.right()
        );
    }
}

#[cfg(test)]
mod dialog_x_tests {
    use super::dialog_x;
    use eframe::egui::{Rect, pos2, vec2};

    /// S10 (UI review 2): the dialog opens away from the block it edits.
    #[test]
    fn s10_params_dialog_opens_away_from_its_block() {
        let canvas = Rect::from_min_max(pos2(0., 60.), pos2(1024., 700.));
        let left_x = 12.;
        // A block on the right: the dialog stays at the left.
        let right_block = Rect::from_min_size(pos2(700., 300.), vec2(60., 40.));
        assert_eq!(dialog_x(canvas, Some(right_block), 500., left_x), 12.);
        // A block on the left: the dialog moves to the right edge, clear of it.
        let left_block = Rect::from_min_size(pos2(80., 300.), vec2(60., 40.));
        let x = dialog_x(canvas, Some(left_block), 500., left_x);
        assert_eq!(x, 1024. - 500. - 12.);
        assert!(x > left_block.right());
        // No block known: the old default.
        assert_eq!(dialog_x(canvas, None, 500., left_x), 12.);
    }
}
