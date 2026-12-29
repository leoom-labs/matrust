//! The block library: one row per supported block with its library path, its
//! BlockType, its dialog parameters (names and default strings, in dialog
//! order, from each block's public reference page) and how many ports it has
//! for a given set of parameter values.
//!
//! Paths: `simulink/<sublibrary>/<block>` for every sublibrary listed on the
//! block's page, `simulink/Commonly Used Blocks/<block>` for the blocks in that
//! library, and `built-in/<BlockType>` for the unmasked blocks.

/// Inputs, outputs and state ports of a block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortCounts {
    pub inputs: usize,
    pub outputs: usize,
    pub state: usize,
}

/// How a block's port counts follow from its dialog parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortRule {
    Fixed(usize, usize),
    /// Sum: `Inputs` is a count or a sign list ("|++", "+-").
    Sum,
    /// Product: `Inputs` is a count or an operator list ("*/").
    Product,
    /// Integrator: ExternalReset adds the reset input, InitialConditionSource
    /// 'external' the x0 input, ShowSaturationPort an output, ShowStatePort the
    /// state port.
    Integrator,
    /// Scope: `NumInputPorts` inputs.
    Scope,
    /// Hit Crossing: the output port exists when ShowOutputPort is 'on'.
    HitCross,
    /// Lookup tables: `n` inputs per table dimension (NumberOfTableDimensions).
    TableDims(usize),
    /// Prelookup: index and fraction outputs, the index only on request.
    Prelookup,
    /// Direct Lookup Table (n-D): one index input per table dimension not
    /// taken whole (InputsSelectThisObjectFromTable), plus the table input.
    DirectLookup,
    // stage 2 r1
    /// Mux, Merge: one input per entry of `Inputs` (a count or a width list).
    InputList,
    /// Demux: one output per entry of `Outputs` (a count or a width list).
    OutputList,
    /// Multiport Switch: the control, `Inputs` data ports, and one more when
    /// DataPortForDefault is 'Additional data port'.
    MultiportSwitch,
    /// Selector (1) and Assignment (2): these inputs plus one per
    /// '(port)' entry of IndexOptions.
    Indexed(usize),
    /// Math Function: two inputs for `Operator` pow, hypot, rem and mod.
    MathFunction,
    /// Trigonometric Function: two inputs for atan2, two outputs for sincos.
    Trigonometry,
    /// MinMax: `Inputs` inputs.
    MinMax,
    /// Delay: u, then d (DelayLengthSource 'Input port'), the enable input
    /// (ShowEnablePort), the reset input (ExternalReset not 'None') and x0
    /// (InitialConditionSource 'Input port').
    Delay,
    // stage 2 k1
    /// Relational Operator: one input for isInf, isNaN and isFinite, else two.
    Relational,
    /// Logical Operator: one input for NOT, else `Inputs`.
    LogicalOperator,
    /// Bitwise Operator: one input for NOT or with UseBitMask, else
    /// `NumInputPorts`.
    Bitwise,
    /// Shift Arithmetic: the shift count is input 2 when
    /// BitShiftNumberSource is 'Input port'.
    ShiftArithmetic,
    // stage 2 m2
    /// Concatenate: `NumInputs` inputs.
    NumInputs,
    /// Complex to Real-Imag / Magnitude-Angle and back: two ports on the
    /// `inputs` side (else outputs) when `param` names both parts
    /// ('Real and imag', 'Magnitude and angle'), one otherwise.
    ComplexParts {
        param: &'static str,
        inputs: bool,
    },
    /// Find Nonzero Elements: one index output ('Linear indices') or one per
    /// input dimension ('Subscripts'), plus the values output on request.
    Find,
    // end stage 2 m2
    // stage 2 q1
    /// Reshape: a second (reference) input for OutputDimensionality
    /// 'Derive from reference input'.
    Reshape,
    // end stage 2 q1
    // stage 2 p2
    /// If: `NumInputs` inputs; one output per if / elseif condition, plus
    /// the else output when ShowElse is 'on'.
    If,
    /// Switch Case: one output per CaseConditions entry, plus the default
    /// output when ShowDefaultCase is 'on'.
    SwitchCase,
    /// For Iterator: the iteration output when ShowIterationPort is 'on',
    /// an input for IterationSource 'external'.
    ForIterator,
    /// While Iterator: cond, plus IC for WhileBlockType 'while'; the
    /// iteration output when ShowIterationPort is 'on'.
    WhileIterator,
    // stage 2 u1
    /// MATLAB Function: one input per argument and one output per result
    /// of the function declared in `Script`.
    MatlabFunction,
    // stage 2 b1
    /// Bus Creator: `Inputs` inputs (a count), one bus output.
    BusInputs,
    /// Bus Selector: one input, one output per name in `OutputSignals`, or
    /// one bus output when OutputAsBus is 'on'.
    BusOutputs,
    // stage 4 s4h
    /// Variant Source: N inputs (one per entry in `VariantControls`), 1 output.
    VariantInputs,
    /// Variant Sink: 1 input, N outputs (one per entry in `VariantControls`).
    VariantOutputs,
    // stage 4 s4i
    /// Model (ModelReference): port counts mirror the referenced model's root
    /// Inport and Outport counts (initially 0, 0; synced on `ModelName` change
    /// and file load).
    ModelReference,
    /// Level-2 MATLAB S-Function: one input and one output until the
    /// S-function's setup sets the ports (`set_block_port_counts`).
    MSFunction,
    // stage 5 s5a
    /// Stateflow Chart (`sflib/Chart`): port counts follow the chart's Input
    /// and Output data and events (`BlockRec::counts`).
    Chart,
}

/// One library block.
#[derive(Debug)]
pub struct LibBlock {
    /// The block's name in the library, also the default name of a copy.
    pub name: &'static str,
    /// Sublibraries of `simulink` that list the block.
    pub sublibraries: &'static [&'static str],
    pub block_type: &'static str,
    /// Nonempty for the masked blocks (their BlockType is 'SubSystem').
    pub mask_type: &'static str,
    /// Listed in `simulink/Commonly Used Blocks`.
    pub commonly_used: bool,
    pub params: &'static [(&'static str, &'static str)],
    pub ports: PortRule,
}

impl LibBlock {
    /// The first library path of the block (`simulink/Continuous/Integrator`,
    /// or `sflib/Chart` for Stateflow blocks).
    pub fn path(&self) -> String {
        if self.sublibraries == STATEFLOW {
            format!("sflib/{}", self.name)
        } else {
            format!("simulink/{}/{}", self.sublibraries[0], self.name)
        }
    }
}

const SOURCES: &[&str] = &["Sources"];
const SINKS: &[&str] = &["Sinks"];
const CONTINUOUS: &[&str] = &["Continuous"];
const DISCONTINUITIES: &[&str] = &["Discontinuities"];
const DISCRETE: &[&str] = &["Discrete"];
const MATH: &[&str] = &["Math Operations"];
const ROUTING: &[&str] = &["Signal Routing"];
const LOOKUP: &[&str] = &["Lookup Tables"];
const LOGIC: &[&str] = &["Logic and Bit Operations"]; // stage 2 k1
const USER_DEFINED: &[&str] = &["User-Defined Functions"]; // stage 2 u1
const STATEFLOW: &[&str] = &["Stateflow"]; // stage 5 s5a

macro_rules! params {
    ($($name:literal => $value:literal),* $(,)?) => { &[$(($name, $value)),*] };
}

/// The stage-1 blocks. Defaults are the dialog values on each block's public
/// reference page (https://www.mathworks.com/help/simulink/slref/<block>.html).
pub static LIBRARY: &[LibBlock] = &[
    LibBlock {
        name: "Constant",
        sublibraries: SOURCES,
        block_type: "Constant",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Value" => "1",
            "VectorParams1D" => "on",
            "SamplingMode" => "Sample based",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit from 'Constant value'",
            "LockScale" => "off",
            "SampleTime" => "inf",
            "FramePeriod" => "inf",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Clock",
        sublibraries: SOURCES,
        block_type: "Clock",
        mask_type: "",
        commonly_used: false,
        params: params!["DisplayTime" => "off", "Decimation" => "10"],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Step",
        sublibraries: SOURCES,
        block_type: "Step",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Time" => "1",
            "Before" => "0",
            "After" => "1",
            "SampleTime" => "0",
            "VectorParams1D" => "on",
            "ZeroCross" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Ramp",
        sublibraries: SOURCES,
        block_type: "Ramp",
        mask_type: "",
        commonly_used: false,
        params: params![
            "slope" => "1",
            "start" => "0",
            "InitialOutput" => "0",
            "VectorParams1D" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Sine Wave",
        sublibraries: SOURCES,
        block_type: "Sin",
        mask_type: "",
        commonly_used: false,
        params: params![
            "SineType" => "Time based",
            "TimeSource" => "Use simulation time",
            "Amplitude" => "1",
            "Bias" => "0",
            "Frequency" => "1",
            "Phase" => "0",
            "Samples" => "10",
            "Offset" => "0",
            "SampleTime" => "0",
            "VectorParams1D" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Pulse Generator",
        sublibraries: SOURCES,
        block_type: "DiscretePulseGenerator",
        mask_type: "",
        commonly_used: false,
        params: params![
            "PulseType" => "Time based",
            "TimeSource" => "Use simulation time",
            "Amplitude" => "1",
            "Period" => "10",
            "PulseWidth" => "5",
            "PhaseDelay" => "0",
            "SampleTime" => "1",
            "VectorParams1D" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Gain",
        sublibraries: MATH,
        block_type: "Gain",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Gain" => "1",
            "Multiplication" => "Element-wise(K.*u)",
            "ParamMin" => "[]",
            "ParamMax" => "[]",
            "ParamDataTypeStr" => "Inherit: Same as input",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // Public Unary Minus and Bias block reference pages (real double runtime).
    LibBlock {
        name: "Unary Minus",
        sublibraries: MATH,
        block_type: "UnaryMinus",
        mask_type: "",
        commonly_used: false,
        params: params!["SaturateOnIntegerOverflow" => "off", "SampleTime" => "-1"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Bias",
        sublibraries: MATH,
        block_type: "Bias",
        mask_type: "",
        commonly_used: false,
        params: params!["Bias" => "0.0", "SaturateOnIntegerOverflow" => "off"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Sum",
        sublibraries: MATH,
        block_type: "Sum",
        mask_type: "",
        commonly_used: true,
        params: params![
            "IconShape" => "round",
            "Inputs" => "|++",
            "CollapseMode" => "All dimensions",
            "CollapseDim" => "1",
            "InputSameDT" => "off",
            "AccumDataTypeStr" => "Inherit: Inherit via internal rule",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Sum,
    },
    LibBlock {
        name: "Product",
        sublibraries: MATH,
        block_type: "Product",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Inputs" => "2",
            "Multiplication" => "Element-wise(.*)",
            "CollapseMode" => "All dimensions",
            "CollapseDim" => "1",
            "InputSameDT" => "off",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Zero",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Product,
    },
    LibBlock {
        name: "Abs",
        sublibraries: MATH,
        block_type: "Abs",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ZeroCross" => "on",
            "SampleTime" => "-1",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Zero",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Sign",
        sublibraries: MATH,
        block_type: "Signum",
        mask_type: "",
        commonly_used: false,
        params: params!["ZeroCross" => "on", "SampleTime" => "-1"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Saturation",
        sublibraries: DISCONTINUITIES,
        block_type: "Saturate",
        mask_type: "",
        commonly_used: true,
        params: params![
            "UpperLimit" => "0.5",
            "LowerLimit" => "-0.5",
            "LinearizeAsGain" => "on",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Switch",
        sublibraries: ROUTING,
        block_type: "Switch",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Criteria" => "u2 >= Threshold",
            "Threshold" => "0",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
            "InputSameDT" => "off",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "AllowDiffInputSizes" => "off",
        ],
        ports: PortRule::Fixed(3, 1),
    },
    LibBlock {
        name: "Relay",
        sublibraries: DISCONTINUITIES,
        block_type: "Relay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "OnSwitchValue" => "eps",
            "OffSwitchValue" => "eps",
            "OnOutputValue" => "1",
            "OffOutputValue" => "0",
            "InputProcessing" => "Elements as channels (sample based)",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: All ports same datatype",
            "LockScale" => "off",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Hit Crossing",
        sublibraries: DISCONTINUITIES,
        block_type: "HitCross",
        mask_type: "",
        commonly_used: false,
        params: params![
            "HitCrossingOffset" => "0",
            "HitCrossingDirection" => "either",
            "ShowOutputPort" => "on",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::HitCross,
    },
    LibBlock {
        name: "Integrator",
        sublibraries: CONTINUOUS,
        block_type: "Integrator",
        mask_type: "",
        commonly_used: true,
        params: params![
            "ExternalReset" => "none",
            "InitialConditionSource" => "internal",
            "InitialCondition" => "0",
            "LimitOutput" => "off",
            "UpperSaturationLimit" => "inf",
            "LowerSaturationLimit" => "-inf",
            "WrapState" => "off",
            "WrappedStateUpperValue" => "pi",
            "WrappedStateLowerValue" => "-pi",
            "ShowSaturationPort" => "off",
            "ShowStatePort" => "off",
            "AbsoluteTolerance" => "auto",
            "IgnoreLimit" => "off",
            "ZeroCross" => "on",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Integrator,
    },
    LibBlock {
        name: "Derivative",
        sublibraries: CONTINUOUS,
        block_type: "Derivative",
        mask_type: "",
        commonly_used: false,
        params: params!["CoefficientInTFapproximation" => "inf"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Transfer Fcn",
        sublibraries: CONTINUOUS,
        block_type: "TransferFcn",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Numerator" => "[1]",
            "Denominator" => "[1 1]",
            "ParameterTunability" => "Auto",
            "AbsoluteTolerance" => "auto",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "State-Space",
        sublibraries: CONTINUOUS,
        block_type: "StateSpace",
        mask_type: "",
        commonly_used: false,
        params: params![
            "A" => "1",
            "B" => "1",
            "C" => "1",
            "D" => "1",
            "InitialCondition" => "0",
            "ParameterTunability" => "Auto",
            "AbsoluteTolerance" => "auto",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Zero-Pole",
        sublibraries: CONTINUOUS,
        block_type: "ZeroPole",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Zeros" => "[1]",
            "Poles" => "[0 -1]",
            "Gain" => "[1]",
            "AbsoluteTolerance" => "auto",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Transport Delay",
        sublibraries: CONTINUOUS,
        block_type: "TransportDelay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DelayTime" => "1",
            "InitialOutput" => "0",
            "BufferSize" => "1024",
            "FixedBuffer" => "off",
            "TransDelayFeedthrough" => "off",
            "PadeOrder" => "0",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "PID Controller",
        sublibraries: CONTINUOUS,
        block_type: "SubSystem",
        mask_type: "PID 1dof",
        commonly_used: false,
        params: params![
            "Controller" => "PID",
            "Form" => "Parallel",
            "TimeDomain" => "Continuous-time",
            "SampleTime" => "-1",
            "IntegratorMethod" => "Forward Euler",
            "FilterMethod" => "Forward Euler",
            "P" => "1",
            "I" => "1",
            "D" => "0",
            "UseFilter" => "on",
            "N" => "100",
            "InitialConditionSource" => "internal",
            "InitialConditionForIntegrator" => "0",
            "InitialConditionForFilter" => "0",
            "ExternalReset" => "none",
            "IgnoreLimit" => "off",
            "ZeroCross" => "on",
            "LimitOutput" => "off",
            "UpperSaturationLimit" => "inf",
            "LowerSaturationLimit" => "-inf",
            "AntiWindupMode" => "none",
            "Kb" => "1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Unit Delay",
        sublibraries: DISCRETE,
        block_type: "UnitDelay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "InitialCondition" => "0",
            "InputProcessing" => "Elements as channels (sample based)",
            "SampleTime" => "-1",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
            "CodeGenStateStorageClass" => "Auto",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "In1",
        sublibraries: &["Sources", "Ports & Subsystems"],
        block_type: "Inport",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Port" => "1",
            "IconDisplay" => "Port number",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: auto",
            "LockScale" => "off",
            "Unit" => "inherit",
            "PortDimensions" => "-1",
            "VarSizeSig" => "Inherit",
            "SampleTime" => "-1",
            "SignalType" => "auto",
            "BusOutputAsStruct" => "off",
            "Interpolate" => "on",
            "LatchByDelayingOutsideSignal" => "off",
            "LatchInputForFeedbackSignals" => "off",
            "OutputFunctionCallInputs" => "off",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Out1",
        sublibraries: &["Sinks", "Ports & Subsystems"],
        block_type: "Outport",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Port" => "1",
            "IconDisplay" => "Port number",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: auto",
            "LockScale" => "off",
            "Unit" => "inherit",
            "PortDimensions" => "-1",
            "VarSizeSig" => "Inherit",
            "SampleTime" => "-1",
            "SignalType" => "auto",
            "BusOutputAsStruct" => "off",
            "EnsureOutportIsVirtual" => "off",
            "InitialOutput" => "[]",
            "OutputWhenDisabled" => "held",
            "MustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Fixed(1, 0),
    },
    LibBlock {
        name: "Scope",
        sublibraries: SINKS,
        block_type: "Scope",
        mask_type: "",
        commonly_used: true,
        params: params![
            "NumInputPorts" => "1",
            "Floating" => "off",
            "TimeRange" => "auto",
            "SampleTime" => "-1",
            "DataLogging" => "off",
            "DataLoggingVariableName" => "ScopeData",
            "DataLoggingSaveFormat" => "Dataset",
            "DataLoggingLimitDataPoints" => "on",
            "DataLoggingMaxPoints" => "5000",
            "DataLoggingDecimateData" => "off",
            "DataLoggingDecimation" => "2",
        ],
        ports: PortRule::Scope,
    },
    LibBlock {
        name: "To Workspace",
        sublibraries: SINKS,
        block_type: "ToWorkspace",
        mask_type: "",
        commonly_used: false,
        params: params![
            "VariableName" => "simout",
            "MaxDataPoints" => "inf",
            "Decimation" => "1",
            "SampleTime" => "-1",
            "SaveFormat" => "Timeseries",
            "Save2DSignal" => "3-D array (concatenate along third dimension)",
            "FixptAsFi" => "off",
        ],
        ports: PortRule::Fixed(1, 0),
    },
    LibBlock {
        name: "From Workspace",
        sublibraries: SOURCES,
        block_type: "FromWorkspace",
        mask_type: "",
        commonly_used: false,
        params: params![
            "VariableName" => "simin",
            "OutDataTypeStr" => "Inherit: auto",
            "SampleTime" => "0",
            "Interpolate" => "on",
            "ZeroCross" => "on",
            "OutputAfterFinalValue" => "Extrapolation",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Terminator",
        sublibraries: SINKS,
        block_type: "Terminator",
        mask_type: "",
        commonly_used: true,
        params: &[],
        ports: PortRule::Fixed(1, 0),
    },
    // stage 2 e1
    LibBlock {
        name: "Stop Simulation",
        sublibraries: SINKS,
        block_type: "StopSimulation",
        mask_type: "",
        commonly_used: false,
        params: &[],
        ports: PortRule::Fixed(1, 0),
    },
    // stage 2 e2
    LibBlock {
        name: "Data Type Conversion",
        sublibraries: &["Signal Attributes"],
        block_type: "DataTypeConversion",
        mask_type: "",
        commonly_used: false,
        params: params![
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via back propagation",
            "LockScale" => "off",
            "ConvertRealWorld" => "Real World Value (RWV)",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Ground",
        sublibraries: SOURCES,
        block_type: "Ground",
        mask_type: "",
        commonly_used: true,
        params: &[],
        ports: PortRule::Fixed(0, 1),
    },
    // The PID Controller with TimeDomain 'Discrete-time' (same MaskType).
    LibBlock {
        name: "Discrete PID Controller",
        sublibraries: DISCRETE,
        block_type: "SubSystem",
        mask_type: "PID 1dof",
        commonly_used: false,
        params: params![
            "Controller" => "PID",
            "Form" => "Parallel",
            "TimeDomain" => "Discrete-time",
            "SampleTime" => "-1",
            "IntegratorMethod" => "Forward Euler",
            "FilterMethod" => "Forward Euler",
            "P" => "1",
            "I" => "1",
            "D" => "0",
            "UseFilter" => "on",
            "N" => "100",
            "InitialConditionSource" => "internal",
            "InitialConditionForIntegrator" => "0",
            "InitialConditionForFilter" => "0",
            "ExternalReset" => "none",
            "IgnoreLimit" => "off",
            "ZeroCross" => "on",
            "LimitOutput" => "off",
            "UpperSaturationLimit" => "inf",
            "LowerSaturationLimit" => "-inf",
            "AntiWindupMode" => "none",
            "Kb" => "1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // Integrator page, "Integrator Limited": the Integrator with Limit output
    // on and the saturation limits 1 and 0.
    LibBlock {
        name: "Integrator Limited",
        sublibraries: CONTINUOUS,
        block_type: "Integrator",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ExternalReset" => "none",
            "InitialConditionSource" => "internal",
            "InitialCondition" => "0",
            "LimitOutput" => "on",
            "UpperSaturationLimit" => "1",
            "LowerSaturationLimit" => "0",
            "WrapState" => "off",
            "WrappedStateUpperValue" => "pi",
            "WrappedStateLowerValue" => "-pi",
            "ShowSaturationPort" => "off",
            "ShowStatePort" => "off",
            "AbsoluteTolerance" => "auto",
            "IgnoreLimit" => "off",
            "ZeroCross" => "on",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Integrator,
    },
    LibBlock {
        name: "Trigonometric Function",
        sublibraries: MATH,
        block_type: "Trigonometry",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Operator" => "sin",
            "ApproximationMethod" => "None",
            "InterpMethod" => "Linear point-slope",
            "NumberOfIterations" => "11",
            "AngleUnit" => "radian",
            "NumberOfDataPoints" => "16",
            "OutputSignalType" => "auto",
            "RemoveProtectionAgainstOutOfRangeInput" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Trigonometry,
    },
    LibBlock {
        name: "Algebraic Constraint",
        sublibraries: MATH,
        block_type: "AlgebraicConstraint",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Constraint" => "f(z) = 0",
            "Solver" => "auto",
            "Tolerance" => "auto",
            "InitialGuess" => "0",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // stage 2 src: Sources and Sinks (docs/tasks/2026-12-11-blocksim2-src.md).
    LibBlock {
        name: "Digital Clock",
        sublibraries: SOURCES,
        block_type: "DigitalClock",
        mask_type: "",
        commonly_used: false,
        params: params!["SampleTime" => "1"],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Signal Generator",
        sublibraries: SOURCES,
        block_type: "SignalGenerator",
        mask_type: "",
        commonly_used: false,
        params: params![
            "WaveForm" => "sine",
            "TimeSource" => "Use simulation time",
            "Amplitude" => "1",
            "Frequency" => "1",
            "Units" => "rad/sec",
            "VectorParams1D" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Chirp Signal",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "chirp",
        commonly_used: false,
        params: params!["f1" => "0.1", "T" => "100", "f2" => "1", "VectorParams1D" => "on"],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Random Number",
        sublibraries: SOURCES,
        block_type: "RandomNumber",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Mean" => "0",
            "Variance" => "1",
            "Seed" => "0",
            "SampleTime" => "0.1",
            "VectorParams1D" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Uniform Random Number",
        sublibraries: SOURCES,
        block_type: "UniformRandomNumber",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Minimum" => "-1",
            "Maximum" => "1",
            "Seed" => "0",
            "SampleTime" => "0.1",
            "VectorParams1D" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Band-Limited White Noise",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "Band-Limited White Noise.",
        commonly_used: false,
        params: params![
            "Cov" => "[0.1]",
            "Ts" => "0.1",
            "seed" => "[23341]",
            "VectorParams1D" => "on",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Repeating Sequence",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "Repeating table",
        commonly_used: false,
        params: params!["rep_seq_t" => "[0 2]", "rep_seq_y" => "[0 2]"],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Repeating Sequence Stair",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "Repeating Sequence Stair",
        commonly_used: false,
        params: params!["OutValues" => "[3 1 4 2 1].'", "tsamp" => "-1"],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Repeating Sequence Interpolated",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "Repeating Sequence Interpolated",
        commonly_used: false,
        params: params![
            "OutValues" => "[3 1 4 2 1].'",
            "TimeValues" => "[0 0.1 0.5 0.6 1].'",
            "LookUpMeth" => "Interpolation-Use End Values",
            "tsamp" => "0.01",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Counter Free-Running",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "Counter Free-Running",
        commonly_used: false,
        params: params!["NumBits" => "16", "tsamp" => "-1"],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Counter Limited",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "Counter Limited",
        commonly_used: false,
        params: params!["uplimit" => "7", "tsamp" => "-1"],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Display",
        sublibraries: SINKS,
        block_type: "Display",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Format" => "short",
            "Decimation" => "1",
            "Floating" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 0),
    },
    // A Scope with Floating 'on': no window, it records nothing (no UI here).
    LibBlock {
        name: "Floating Scope",
        sublibraries: SINKS,
        block_type: "Scope",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumInputPorts" => "1",
            "Floating" => "on",
            "TimeRange" => "auto",
            "SampleTime" => "-1",
            "DataLogging" => "off",
            "DataLoggingVariableName" => "ScopeData",
            "DataLoggingSaveFormat" => "Dataset",
            "DataLoggingLimitDataPoints" => "on",
            "DataLoggingMaxPoints" => "5000",
            "DataLoggingDecimateData" => "off",
            "DataLoggingDecimation" => "2",
        ],
        ports: PortRule::Scope,
    },
    // stage 3 e
    LibBlock {
        name: "XY Graph",
        sublibraries: SINKS,
        block_type: "XYGraph",
        mask_type: "",
        commonly_used: false,
        params: params![
            "xmin" => "-1",
            "xmax" => "1",
            "ymin" => "-1",
            "ymax" => "1",
            "st" => "-1",
        ],
        ports: PortRule::Fixed(2, 0),
    },
    // end stage 3 e
    // end stage 2 src
    // stage 2 x1
    LibBlock {
        name: "Saturation Dynamic",
        sublibraries: DISCONTINUITIES,
        block_type: "SubSystem",
        mask_type: "Saturation Dynamic",
        commonly_used: false,
        params: params![
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as second input",
            "RndMeth" => "Floor",
            "DoSatur" => "off",
        ],
        ports: PortRule::Fixed(3, 1),
    },
    LibBlock {
        name: "Dead Zone",
        sublibraries: DISCONTINUITIES,
        block_type: "DeadZone",
        mask_type: "",
        commonly_used: false,
        params: params![
            "LowerValue" => "-0.5",
            "UpperValue" => "0.5",
            "SaturateOnIntegerOverflow" => "on",
            "LinearizeAsGain" => "on",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Dead Zone Dynamic",
        sublibraries: DISCONTINUITIES,
        block_type: "SubSystem",
        mask_type: "Dead Zone Dynamic",
        commonly_used: false,
        params: params![],
        ports: PortRule::Fixed(3, 1),
    },
    LibBlock {
        name: "Rate Limiter",
        sublibraries: DISCONTINUITIES,
        block_type: "RateLimiter",
        mask_type: "",
        commonly_used: false,
        params: params![
            "RisingSlewLimit" => "1",
            "FallingSlewLimit" => "-1",
            "SampleTimeMode" => "inherited",
            "InitialCondition" => "0",
            "LinearizeAsGain" => "on",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Rate Limiter Dynamic",
        sublibraries: DISCONTINUITIES,
        block_type: "SubSystem",
        mask_type: "Rate Limiter Dynamic",
        commonly_used: false,
        params: params![],
        ports: PortRule::Fixed(3, 1),
    },
    LibBlock {
        name: "Quantizer",
        sublibraries: DISCONTINUITIES,
        block_type: "Quantizer",
        mask_type: "",
        commonly_used: false,
        params: params![
            "QuantizationInterval" => "0.5",
            "LinearizeAsGain" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Backlash",
        sublibraries: DISCONTINUITIES,
        block_type: "Backlash",
        mask_type: "",
        commonly_used: false,
        params: params![
            "BacklashWidth" => "1",
            "InitialOutput" => "0",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Coulomb & Viscous Friction",
        sublibraries: DISCONTINUITIES,
        block_type: "SubSystem",
        mask_type: "Coulombic and Viscous Friction",
        commonly_used: false,
        params: params!["offset" => "[1 3 2 0]", "gain" => "1"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Wrap To Zero",
        sublibraries: DISCONTINUITIES,
        block_type: "SubSystem",
        mask_type: "Wrap To Zero",
        commonly_used: false,
        params: params!["Threshold" => "255"],
        ports: PortRule::Fixed(1, 1),
    },
    // end stage 2 x1
    // stage 2 l1: Lookup Tables. The three Lookup Table rows share BlockType
    // 'Lookup_n-D' (NumberOfTableDimensions tells them apart) and the same
    // parameter names, so a saved 2-D or n-D block loads through the 1-D row.
    LibBlock {
        name: "1-D Lookup Table",
        sublibraries: LOOKUP,
        block_type: "Lookup_n-D",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumberOfTableDimensions" => "1",
            "DataSpecification" => "Table and breakpoints",
            "LookupTableObject" => "",
            "TableSource" => "Dialog",
            "Table" => "tanh([-5:5])",
            "BreakpointsSpecification" => "Explicit values",
            "BreakpointsForDimension1" => "[-5:5]",
            "BreakpointsForDimension1FirstPoint" => "1",
            "BreakpointsForDimension1Spacing" => "1",
            "BreakpointsForDimension2" => "[1:3]",
            "BreakpointsForDimension2FirstPoint" => "1",
            "BreakpointsForDimension2Spacing" => "1",
            "BreakpointsForDimension3" => "[1:3]",
            "BreakpointsForDimension3FirstPoint" => "1",
            "BreakpointsForDimension3Spacing" => "1",
            "InterpMethod" => "Linear point-slope",
            "ExtrapMethod" => "Linear",
            "UseLastTableValue" => "off",
            "DiagnosticForOutOfRangeInput" => "None",
            "RemoveProtectionInput" => "off",
            "IndexSearchMethod" => "Binary search",
            "BeginIndexSearchUsingPreviousIndexResult" => "off",
            "UseOneInputPortForAllInputData" => "off",
            "SampleTime" => "-1",
            "TableDataTypeStr" => "Inherit: Same as output",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Simplest",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::TableDims(1),
    },
    LibBlock {
        name: "2-D Lookup Table",
        sublibraries: LOOKUP,
        block_type: "Lookup_n-D",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumberOfTableDimensions" => "2",
            "DataSpecification" => "Table and breakpoints",
            "LookupTableObject" => "",
            "TableSource" => "Dialog",
            "Table" => "[4 5 6;16 19 20;10 18 23]",
            "BreakpointsSpecification" => "Explicit values",
            "BreakpointsForDimension1" => "[1:3]",
            "BreakpointsForDimension1FirstPoint" => "1",
            "BreakpointsForDimension1Spacing" => "1",
            "BreakpointsForDimension2" => "[1:3]",
            "BreakpointsForDimension2FirstPoint" => "1",
            "BreakpointsForDimension2Spacing" => "1",
            "BreakpointsForDimension3" => "[1:3]",
            "BreakpointsForDimension3FirstPoint" => "1",
            "BreakpointsForDimension3Spacing" => "1",
            "InterpMethod" => "Linear point-slope",
            "ExtrapMethod" => "Linear",
            "UseLastTableValue" => "off",
            "DiagnosticForOutOfRangeInput" => "None",
            "RemoveProtectionInput" => "off",
            "IndexSearchMethod" => "Binary search",
            "BeginIndexSearchUsingPreviousIndexResult" => "off",
            "UseOneInputPortForAllInputData" => "off",
            "SampleTime" => "-1",
            "TableDataTypeStr" => "Inherit: Same as output",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Simplest",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::TableDims(1),
    },
    LibBlock {
        name: "n-D Lookup Table",
        sublibraries: LOOKUP,
        block_type: "Lookup_n-D",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumberOfTableDimensions" => "3",
            "DataSpecification" => "Table and breakpoints",
            "LookupTableObject" => "",
            "TableSource" => "Dialog",
            "Table" => "reshape(repmat([4 5 6;16 19 20;10 18 23],1,2),[3,3,2])",
            "BreakpointsSpecification" => "Explicit values",
            "BreakpointsForDimension1" => "[10,20,30]",
            "BreakpointsForDimension1FirstPoint" => "1",
            "BreakpointsForDimension1Spacing" => "1",
            "BreakpointsForDimension2" => "[400 6400 12000]",
            "BreakpointsForDimension2FirstPoint" => "1",
            "BreakpointsForDimension2Spacing" => "1",
            "BreakpointsForDimension3" => "[0 10]",
            "BreakpointsForDimension3FirstPoint" => "1",
            "BreakpointsForDimension3Spacing" => "1",
            "InterpMethod" => "Linear point-slope",
            "ExtrapMethod" => "Linear",
            "UseLastTableValue" => "off",
            "DiagnosticForOutOfRangeInput" => "None",
            "RemoveProtectionInput" => "off",
            "IndexSearchMethod" => "Binary search",
            "BeginIndexSearchUsingPreviousIndexResult" => "off",
            "UseOneInputPortForAllInputData" => "off",
            "SampleTime" => "-1",
            "TableDataTypeStr" => "Inherit: Same as output",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Simplest",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::TableDims(1),
    },
    LibBlock {
        name: "Prelookup",
        sublibraries: LOOKUP,
        block_type: "PreLookup",
        mask_type: "",
        commonly_used: false,
        params: params![
            "BreakpointsSpecification" => "Explicit values",
            "BreakpointsDataSource" => "Dialog",
            "BreakpointsData" => "[10:10:110]",
            "BreakpointsFirstPoint" => "10",
            "BreakpointsSpacing" => "10",
            "BreakpointsNumPoints" => "11",
            "IndexSearchMethod" => "Binary search",
            "BeginIndexSearchUsingPreviousIndexResult" => "off",
            "OutputSelection" => "Index and fraction",
            "ExtrapMethod" => "Linear",
            "UseLastBreakpoint" => "off",
            "DiagnosticForOutOfRangeInput" => "None",
            "RemoveProtectionInput" => "off",
            "SampleTime" => "-1",
            "BreakpointDataTypeStr" => "Inherit: Same as input",
            "IndexDataTypeStr" => "uint32",
            "FractionDataTypeStr" => "double",
            "LockScale" => "off",
            "RndMeth" => "Zero",
        ],
        ports: PortRule::Prelookup,
    },
    LibBlock {
        name: "Interpolation Using Prelookup",
        sublibraries: LOOKUP,
        block_type: "Interpolation_n-D",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumberOfTableDimensions" => "2",
            "TableSpecification" => "Explicit values",
            "TableSource" => "Dialog",
            "Table" => "sqrt([1:11]' * [1:11])",
            "InterpMethod" => "Linear point-slope",
            "ExtrapMethod" => "Linear",
            "ValidIndexMayReachLast" => "off",
            "DiagnosticForOutOfRangeInput" => "None",
            "RemoveProtectionIndex" => "off",
            "NumSelectionDims" => "0",
            "RequireIndexFractionAsBus" => "off",
            "SampleTime" => "-1",
            "TableDataTypeStr" => "Inherit: Same as output",
            "OutDataTypeStr" => "Inherit: Inherit via back propagation",
            "LockScale" => "off",
            "RndMeth" => "Simplest",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::TableDims(2),
    },
    LibBlock {
        name: "Direct Lookup Table (n-D)",
        sublibraries: LOOKUP,
        block_type: "LookupNDDirect",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumberOfTableDimensions" => "2",
            "InputsSelectThisObjectFromTable" => "Element",
            "TableIsInput" => "off",
            "Table" => "[4 5 6;16 19 20;10 18 23]",
            "DiagnosticForOutOfRangeInput" => "Warning",
            "SampleTime" => "-1",
            "TableMin" => "[]",
            "TableMax" => "[]",
            "TableDataTypeStr" => "Inherit: Inherit from 'Table data'",
            "LockScale" => "off",
        ],
        ports: PortRule::DirectLookup,
    },
    // A masked block: inputs x, xdat, ydat.
    LibBlock {
        name: "1-D Lookup Table Dynamic",
        sublibraries: LOOKUP,
        block_type: "SubSystem",
        mask_type: "Lookup Table Dynamic",
        commonly_used: false,
        params: params![
            "LookUpMeth" => "Interpolation-Extrapolation",
            "OutDataTypeStr" => "fixdt('double')",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "DoSatur" => "off",
        ],
        ports: PortRule::Fixed(3, 1),
    },
    // stage 2 r1
    LibBlock {
        name: "Multiport Switch",
        sublibraries: ROUTING,
        block_type: "MultiPortSwitch",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DataPortOrder" => "One-based contiguous",
            "Inputs" => "2",
            "DataPortForDefault" => "Last data port",
            "DiagnosticForDefault" => "Error",
            "InputSameDT" => "off",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
            "AllowDiffInputSizes" => "off",
        ],
        ports: PortRule::MultiportSwitch,
    },
    LibBlock {
        name: "Mux",
        sublibraries: ROUTING,
        block_type: "Mux",
        mask_type: "",
        commonly_used: true,
        params: params!["Inputs" => "2", "DisplayOption" => "bar"],
        ports: PortRule::InputList,
    },
    LibBlock {
        name: "Demux",
        sublibraries: ROUTING,
        block_type: "Demux",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Outputs" => "2",
            "DisplayOption" => "bar",
            "BusSelectionMode" => "off",
        ],
        ports: PortRule::OutputList,
    },
    LibBlock {
        name: "Selector",
        sublibraries: ROUTING,
        block_type: "Selector",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumberOfDimensions" => "1",
            "IndexMode" => "One-based",
            "IndexOptions" => "Index vector (dialog)",
            "Indices" => "1",
            "OutputSizes" => "1",
            "InputPortWidth" => "1",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Indexed(1),
    },
    LibBlock {
        name: "Assignment",
        sublibraries: ROUTING,
        block_type: "Assignment",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumberOfDimensions" => "1",
            "IndexMode" => "One-based",
            "OutputInitialize" => "Initialize using input port <Y0>",
            "IndexOptions" => "Index vector (dialog)",
            "Indices" => "1",
            "OutputSizes" => "1",
            "DiagnosticForDimensions" => "Error",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Indexed(2),
    },
    LibBlock {
        name: "Index Vector",
        sublibraries: ROUTING,
        block_type: "MultiPortSwitch",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DataPortOrder" => "Zero-based contiguous",
            "Inputs" => "1",
            "DataPortForDefault" => "Last data port",
            "DiagnosticForDefault" => "Error",
            "InputSameDT" => "off",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
            "AllowDiffInputSizes" => "off",
        ],
        ports: PortRule::MultiportSwitch,
    },
    LibBlock {
        name: "Merge",
        sublibraries: ROUTING,
        block_type: "Merge",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Inputs" => "2",
            "InitialOutput" => "[]",
            "AllowUnequalInputPortWidths" => "off",
            "InputPortOffsets" => "[]",
        ],
        ports: PortRule::InputList,
    },
    // end stage 2 r1
    // stage 2 m1
    LibBlock {
        name: "Divide",
        sublibraries: MATH,
        block_type: "Product",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Inputs" => "*/",
            "Multiplication" => "Element-wise(.*)",
            "CollapseMode" => "All dimensions",
            "CollapseDim" => "1",
            "InputSameDT" => "off",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Zero",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Product,
    },
    LibBlock {
        name: "Math Function",
        sublibraries: MATH,
        block_type: "Math",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Operator" => "exp",
            "OutputSignalType" => "auto",
            "SampleTime" => "-1",
            "AlgorithmType" => "Exact",
            "Iterations" => "3",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "on",
        ],
        ports: PortRule::MathFunction,
    },
    LibBlock {
        name: "Sqrt",
        sublibraries: MATH,
        block_type: "Sqrt",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Operator" => "sqrt",
            "OutputSignalType" => "auto",
            "SampleTime" => "-1",
            "AlgorithmType" => "Exact",
            "Iterations" => "3",
            "IntermediateResultsDataTypeStr" => "Inherit: Inherit via internal rule",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Signed Sqrt",
        sublibraries: MATH,
        block_type: "Sqrt",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Operator" => "signedSqrt",
            "OutputSignalType" => "auto",
            "SampleTime" => "-1",
            "AlgorithmType" => "Exact",
            "Iterations" => "3",
            "IntermediateResultsDataTypeStr" => "Inherit: Inherit via internal rule",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Reciprocal Sqrt",
        sublibraries: MATH,
        block_type: "Sqrt",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Operator" => "rSqrt",
            "OutputSignalType" => "auto",
            "SampleTime" => "-1",
            "AlgorithmType" => "Exact",
            "Iterations" => "3",
            "IntermediateResultsDataTypeStr" => "Inherit: Inherit via internal rule",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Same as first input",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Rounding Function",
        sublibraries: MATH,
        block_type: "Rounding",
        mask_type: "",
        commonly_used: false,
        params: params!["Operator" => "floor", "SampleTime" => "-1"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "MinMax",
        sublibraries: MATH,
        block_type: "MinMax",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Function" => "min",
            "Inputs" => "1",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
            "InputSameDT" => "on",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::MinMax,
    },
    LibBlock {
        name: "MinMax Running Resettable",
        sublibraries: MATH,
        block_type: "SubSystem",
        mask_type: "MinMax Running Resettable",
        commonly_used: false,
        params: params!["Function" => "min", "vinit" => "0.0"],
        ports: PortRule::Fixed(2, 1),
    },
    LibBlock {
        name: "Polynomial",
        sublibraries: MATH,
        block_type: "Polyval",
        mask_type: "",
        commonly_used: false,
        params: params![
            "coefs" => "[+2.081618890e-019, -1.441693666e-014, +4.719686976e-010, -8.536869453e-006, +1.621573104e-001, -8.087801117e+001]",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // stage 2 q2
    LibBlock {
        name: "Weighted Sample Time Math",
        sublibraries: MATH,
        block_type: "SampleTimeMath",
        mask_type: "",
        commonly_used: false,
        params: params![
            "TsampMathOp" => "+",
            "weightValue" => "1.0",
            "TsampMathImp" => "Online Calculations",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // end stage 2 q2
    // stage 2 r2: Signal Routing and Signal Attributes (docs/tasks/2026-12-11-blocksim2-r2.md).
    LibBlock {
        name: "Goto",
        sublibraries: ROUTING,
        block_type: "Goto",
        mask_type: "",
        commonly_used: false,
        params: params![
            "GotoTag" => "A",
            "IconDisplay" => "Tag",
            "TagVisibility" => "local",
        ],
        ports: PortRule::Fixed(1, 0),
    },
    LibBlock {
        name: "From",
        sublibraries: ROUTING,
        block_type: "From",
        mask_type: "",
        commonly_used: false,
        params: params![
            "GotoTag" => "A",
            "IconDisplay" => "Tag",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Goto Tag Visibility",
        sublibraries: ROUTING,
        block_type: "GotoTagVisibility",
        mask_type: "",
        commonly_used: false,
        params: params![
            "GotoTag" => "A",
        ],
        ports: PortRule::Fixed(0, 0),
    },
    LibBlock {
        name: "Data Store Memory",
        sublibraries: ROUTING,
        block_type: "DataStoreMemory",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DataStoreName" => "A",
            "InitialValue" => "0",
            "OutDataTypeStr" => "Inherit: auto",
            "SignalType" => "auto",
        ],
        ports: PortRule::Fixed(0, 0),
    },
    LibBlock {
        name: "Data Store Read",
        sublibraries: ROUTING,
        block_type: "DataStoreRead",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DataStoreName" => "A",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "Data Store Write",
        sublibraries: ROUTING,
        block_type: "DataStoreWrite",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DataStoreName" => "A",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 0),
    },
    LibBlock {
        name: "IC",
        sublibraries: &["Signal Attributes"],
        block_type: "InitialCondition",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Value" => "1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Signal Specification",
        sublibraries: &["Signal Attributes"],
        block_type: "SignalSpecification",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Dimensions" => "-1",
            "VarSizeSig" => "Inherit",
            "SignalType" => "auto",
            "SampleTime" => "-1",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: auto",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Width",
        sublibraries: &["Signal Attributes"],
        block_type: "Width",
        mask_type: "",
        commonly_used: false,
        params: params![
            "OutputDataTypeScalingMode" => "Choose intrinsic data type",
            "DataType" => "double",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Probe",
        sublibraries: &["Signal Attributes"],
        block_type: "Probe",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ProbeWidth" => "on",
            "ProbeSampleTime" => "on",
            "ProbeComplexSignal" => "on",
            "ProbeSignalDimensions" => "off",
            "ProbeFramedSignal" => "off",
        ],
        ports: PortRule::Fixed(1, 3),
    },
    LibBlock {
        name: "Rate Transition",
        sublibraries: &["Signal Attributes"],
        block_type: "RateTransition",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Integrity" => "on",
            "Deterministic" => "on",
            "X0" => "0",
            "OutPortSampleTimeOpt" => "Specify",
            "OutPortSampleTimeMultiple" => "1",
            "OutPortSampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // end stage 2 r2
    // stage 2 p1: Ports & Subsystems (docs/tasks/2026-12-11-blocksim2-p1.md).
    LibBlock {
        name: "Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: true,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Atomic Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "on",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Enabled Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Triggered Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Enabled and Triggered Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Enable",
        sublibraries: &["Ports & Subsystems"],
        block_type: "EnablePort",
        mask_type: "",
        commonly_used: false,
        params: params![
            "StatesWhenEnabling" => "held",
            "PropagateVarSize" => "Only when enabling",
            "ShowOutputPort" => "off",
            "ZeroCross" => "on",
        ],
        ports: PortRule::Fixed(0, 0),
    },
    LibBlock {
        name: "Trigger",
        sublibraries: &["Ports & Subsystems"],
        block_type: "TriggerPort",
        mask_type: "",
        commonly_used: false,
        params: params![
            "TriggerType" => "rising",
            "StatesWhenEnabling" => "inherit",
            "ShowOutputPort" => "off",
            "OutputDataType" => "auto",
            "SampleTimeType" => "triggered",
            "SampleTime" => "1",
            "ZeroCross" => "on",
            "InitialTriggerSignalState" => "compatibility (no trigger on first evaluation)",
        ],
        ports: PortRule::Fixed(0, 0),
    },
    LibBlock {
        name: "Action Port",
        sublibraries: &["Ports & Subsystems"],
        block_type: "ActionPort",
        mask_type: "",
        commonly_used: false,
        params: params![
            "InitializeStates" => "held",
            "PropagateVarSize" => "during execution",
        ],
        ports: PortRule::Fixed(0, 0),
    },
    // end stage 2 p1
    // stage 2 p2: Function-Call, If, Switch Case, For / While Iterator
    // (docs/tasks/2026-12-11-blocksim2-p2.md). The subsystem rows copy as
    // In1 -> Out1; their Trigger (TriggerType 'function-call'), Action Port
    // or iterator block is added inside.
    LibBlock {
        name: "Function-Call Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "If Action Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Switch Case Action Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "For Iterator Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "While Iterator Subsystem",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "off",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Function-Call Generator",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SubSystem",
        mask_type: "Function-Call Generator",
        commonly_used: false,
        params: params![
            "sample_time" => "1",
            "numberOfIterations" => "1",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "If",
        sublibraries: &["Ports & Subsystems"],
        block_type: "If",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumInputs" => "1",
            "IfExpression" => "u1 > 0",
            "ElseIfExpressions" => "",
            "ShowElse" => "on",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::If,
    },
    LibBlock {
        name: "Switch Case",
        sublibraries: &["Ports & Subsystems"],
        block_type: "SwitchCase",
        mask_type: "",
        commonly_used: false,
        params: params![
            "CaseConditions" => "{1}",
            "ShowDefaultCase" => "on",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::SwitchCase,
    },
    LibBlock {
        name: "For Iterator",
        sublibraries: &["Ports & Subsystems"],
        block_type: "ForIterator",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ResetStates" => "held",
            "IterationSource" => "internal",
            "IterationLimit" => "5",
            "ExternalIncrement" => "off",
            "ShowIterationPort" => "on",
            "IndexMode" => "One-based",
            "IterationVariableDataType" => "int32",
        ],
        ports: PortRule::ForIterator,
    },
    LibBlock {
        name: "While Iterator",
        sublibraries: &["Ports & Subsystems"],
        block_type: "WhileIterator",
        mask_type: "",
        commonly_used: false,
        params: params![
            "MaxIters" => "5",
            "WhileBlockType" => "do-while",
            "ResetStates" => "held",
            "ShowIterationPort" => "off",
            "OutputPortDataType" => "int32",
        ],
        ports: PortRule::WhileIterator,
    },
    // end stage 2 p2
    // stage 2 d1
    // Delay and its two presets (Enabled Delay, Resettable Delay pages).
    LibBlock {
        name: "Delay",
        sublibraries: DISCRETE,
        block_type: "Delay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DelayLengthSource" => "Dialog",
            "DelayLength" => "2",
            "DelayLengthUpperLimit" => "100",
            "InitialConditionSource" => "Dialog",
            "InitialCondition" => "0.0",
            "ExternalReset" => "None",
            "InputProcessing" => "Elements as channels (sample based)",
            "UseCircularBuffer" => "off",
            "PreventDirectFeedthrough" => "off",
            "RemoveDelayLengthCheckInGeneratedCode" => "off",
            "DiagnosticForDelayLength" => "None",
            "SampleTime" => "-1",
            "ShowEnablePort" => "off",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Delay,
    },
    // Enabled Delay: the Delay with ShowEnablePort on.
    LibBlock {
        name: "Enabled Delay",
        sublibraries: DISCRETE,
        block_type: "Delay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DelayLengthSource" => "Dialog",
            "DelayLength" => "2",
            "DelayLengthUpperLimit" => "100",
            "InitialConditionSource" => "Dialog",
            "InitialCondition" => "0.0",
            "ExternalReset" => "None",
            "InputProcessing" => "Elements as channels (sample based)",
            "UseCircularBuffer" => "off",
            "PreventDirectFeedthrough" => "off",
            "RemoveDelayLengthCheckInGeneratedCode" => "off",
            "DiagnosticForDelayLength" => "None",
            "SampleTime" => "-1",
            "ShowEnablePort" => "on",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Delay,
    },
    // Resettable Delay: x0 from an input port, reset on a rising edge.
    LibBlock {
        name: "Resettable Delay",
        sublibraries: DISCRETE,
        block_type: "Delay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "DelayLengthSource" => "Dialog",
            "DelayLength" => "2",
            "DelayLengthUpperLimit" => "100",
            "InitialConditionSource" => "Input port",
            "InitialCondition" => "0.0",
            "ExternalReset" => "Rising",
            "InputProcessing" => "Elements as channels (sample based)",
            "UseCircularBuffer" => "off",
            "PreventDirectFeedthrough" => "off",
            "RemoveDelayLengthCheckInGeneratedCode" => "off",
            "DiagnosticForDelayLength" => "None",
            "SampleTime" => "-1",
            "ShowEnablePort" => "off",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Delay,
    },
    LibBlock {
        name: "Discrete FIR Filter",
        sublibraries: DISCRETE,
        block_type: "DiscreteFir",
        mask_type: "",
        commonly_used: false,
        params: params![
            "CoefSource" => "Dialog parameters",
            "FilterStructure" => "Direct form",
            "Coefficients" => "[0.5 0.5]",
            "InputProcessing" => "Elements as channels (sample based)",
            "InitialStates" => "0",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Zero-Order Hold",
        sublibraries: DISCRETE,
        block_type: "ZeroOrderHold",
        mask_type: "",
        commonly_used: false,
        params: params![
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Memory",
        sublibraries: DISCRETE,
        block_type: "Memory",
        mask_type: "",
        commonly_used: false,
        params: params![
            "X0" => "0",
            "InheritSampleTime" => "off",
            "LinearizeMemory" => "off",
            "LinearizeAsDelay" => "off",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // The masked Discrete blocks (MaskType as in the Simulink library).
    LibBlock {
        name: "Tapped Delay",
        sublibraries: DISCRETE,
        block_type: "SubSystem",
        mask_type: "Tapped Delay Line",
        commonly_used: false,
        params: params![
            "vinit" => "0.0",
            "samptime" => "-1",
            "NumDelays" => "4",
            "DelayOrder" => "Oldest",
            "includeCurrent" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Discrete Derivative",
        sublibraries: DISCRETE,
        block_type: "SubSystem",
        mask_type: "Discrete Derivative",
        commonly_used: false,
        params: params![
            "gainval" => "1.0",
            "ICPrevScaledInput" => "0.0",
            "InputProcessing" => "Elements as channels (sample based)",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "DoSatur" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Difference",
        sublibraries: DISCRETE,
        block_type: "SubSystem",
        mask_type: "Difference",
        commonly_used: false,
        params: params![
            "ICPrevInput" => "0.0",
            "InputProcessing" => "Elements as channels (sample based)",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "DoSatur" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Transfer Fcn First Order",
        sublibraries: DISCRETE,
        block_type: "SubSystem",
        mask_type: "First Order Transfer Fcn",
        commonly_used: false,
        params: params![
            "PoleZ" => "0.95",
            "ICPrevOutput" => "0.0",
            "RndMeth" => "Floor",
            "DoSatur" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Transfer Fcn Lead or Lag",
        sublibraries: DISCRETE,
        block_type: "SubSystem",
        mask_type: "Lead or Lag Compensator",
        commonly_used: false,
        params: params![
            "PoleZ" => "0.95",
            "ZeroZ" => "0.75",
            "ICPrevInput" => "0.0",
            "ICPrevOutput" => "0.0",
            "RndMeth" => "Floor",
            "DoSatur" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // stage 2 d2
    LibBlock {
        name: "Discrete-Time Integrator",
        sublibraries: DISCRETE,
        block_type: "DiscreteIntegrator",
        mask_type: "",
        commonly_used: true,
        params: params![
            "IntegratorMethod" => "Integration: Forward Euler",
            "gainval" => "1.0",
            "ExternalReset" => "none",
            "InitialConditionSource" => "internal",
            "InitialCondition" => "0",
            "InitialConditionSetting" => "Auto",
            "SampleTime" => "1",
            "LimitOutput" => "off",
            "UpperSaturationLimit" => "inf",
            "LowerSaturationLimit" => "-inf",
            "ShowSaturationPort" => "off",
            "ShowStatePort" => "off",
            "IgnoreLimit" => "off",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Integrator,
    },
    LibBlock {
        name: "Discrete Transfer Fcn",
        sublibraries: DISCRETE,
        block_type: "DiscreteTransferFcn",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumeratorSource" => "Dialog",
            "Numerator" => "[1]",
            "DenominatorSource" => "Dialog",
            "Denominator" => "[1 0.5]",
            "InitialStatesSource" => "Dialog",
            "InitialStates" => "0",
            "ExternalReset" => "None",
            "InputProcessing" => "Elements as channels (sample based)",
            "a0EqualsOne" => "off",
            "SampleTime" => "1",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Discrete State-Space",
        sublibraries: DISCRETE,
        block_type: "DiscreteStateSpace",
        mask_type: "",
        commonly_used: false,
        params: params![
            "A" => "1",
            "B" => "1",
            "C" => "1",
            "D" => "1",
            "InitialCondition" => "0",
            "SampleTime" => "1",
            "StateName" => "",
            "StateMustResolveToSignalObject" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Discrete Zero-Pole",
        sublibraries: DISCRETE,
        block_type: "DiscreteZeroPole",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Zeros" => "[1]",
            "Poles" => "[0 0.5]",
            "Gain" => "1",
            "SampleTime" => "1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // end stage 2 d2
    // stage 2 q1
    LibBlock {
        name: "Discrete Filter",
        sublibraries: DISCRETE,
        block_type: "DiscreteFilter",
        mask_type: "",
        commonly_used: false,
        params: params![
            "FilterStructure" => "Direct form II",
            "NumeratorSource" => "Dialog",
            "Numerator" => "[1]",
            "DenominatorSource" => "Dialog",
            "Denominator" => "[1 0.5]",
            "InitialStatesSource" => "Dialog",
            "InitialStates" => "0",
            "ExternalReset" => "None",
            "InputProcessing" => "Elements as channels (sample based)",
            "a0EqualsOne" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // end stage 2 q1
    // stage 2 c1: Continuous (docs/tasks/2026-12-11-blocksim2-c1.md).
    LibBlock {
        // Library name of the Second-Order Integrator reference page.
        name: "Integrator, Second-Order",
        sublibraries: CONTINUOUS,
        block_type: "SecondOrderIntegrator",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ICSourceX" => "internal",
            "ICX" => "0",
            "LimitX" => "off",
            "UpperLimitX" => "inf",
            "LowerLimitX" => "-inf",
            "WrapX" => "off",
            "WrappedUpperValueX" => "pi",
            "WrappedLowerValueX" => "-pi",
            "AbsoluteToleranceX" => "auto",
            "StateNameX" => "''",
            "ICSourceDXDT" => "internal",
            "ICDXDT" => "0",
            "LimitDXDT" => "off",
            "UpperLimitDXDT" => "inf",
            "LowerLimitDXDT" => "-inf",
            "AbsoluteToleranceDXDT" => "auto",
            "StateNameDXDT" => "''",
            "ExternalReset" => "none",
            "ZeroCross" => "on",
            "ReinitDXDTwhenXreachesSaturation" => "off",
            "IgnoreStateLimitsAndResetForLinearization" => "off",
            "ShowOutput" => "both",
        ],
        ports: PortRule::Fixed(1, 2),
    },
    // Variable Time Delay and Variable Transport Delay share BlockType
    // 'VariableTransportDelay'; VariableDelayType picks the mode.
    LibBlock {
        name: "Variable Time Delay",
        sublibraries: CONTINUOUS,
        block_type: "VariableTransportDelay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "VariableDelayType" => "Variable time delay",
            "MaximumDelay" => "10",
            "InitialOutput" => "0",
            "MaximumPoints" => "1024",
            "FixedBuffer" => "off",
            "ZeroDelay" => "off",
            "TransDelayFeedthrough" => "off",
            "PadeOrder" => "0",
            "AbsoluteTolerance" => "auto",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Fixed(2, 1),
    },
    LibBlock {
        name: "Variable Transport Delay",
        sublibraries: CONTINUOUS,
        block_type: "VariableTransportDelay",
        mask_type: "",
        commonly_used: false,
        params: params![
            "VariableDelayType" => "Variable transport delay",
            "MaximumDelay" => "10",
            "InitialOutput" => "0",
            "MaximumPoints" => "1024",
            "FixedBuffer" => "off",
            "ZeroDelay" => "off",
            "TransDelayFeedthrough" => "off",
            "PadeOrder" => "0",
            "AbsoluteTolerance" => "auto",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Fixed(2, 1),
    },
    LibBlock {
        name: "PID Controller (2DOF)",
        sublibraries: CONTINUOUS,
        block_type: "SubSystem",
        mask_type: "PID 2dof",
        commonly_used: false,
        params: params![
            "Controller" => "PID",
            "Form" => "Parallel",
            "TimeDomain" => "Continuous-time",
            "SampleTime" => "-1",
            "IntegratorMethod" => "Forward Euler",
            "FilterMethod" => "Forward Euler",
            "P" => "1",
            "I" => "1",
            "D" => "0",
            "UseFilter" => "on",
            "N" => "100",
            "b" => "1",
            "c" => "1",
            "InitialConditionSource" => "internal",
            "InitialConditionForIntegrator" => "0",
            "InitialConditionForFilter" => "0",
            "ExternalReset" => "none",
            "IgnoreLimit" => "off",
            "ZeroCross" => "on",
            "LimitOutput" => "off",
            "UpperSaturationLimit" => "inf",
            "LowerSaturationLimit" => "-inf",
            "AntiWindupMode" => "none",
            "Kb" => "1",
        ],
        ports: PortRule::Fixed(2, 1),
    },
    LibBlock {
        name: "Descriptor State-Space",
        sublibraries: CONTINUOUS,
        block_type: "DescriptorStateSpace",
        mask_type: "",
        commonly_used: false,
        params: params![
            "A" => "1",
            "B" => "1",
            "C" => "1",
            "D" => "1",
            "E" => "1",
            "InitialCondition" => "0",
            "DirectFeedthrough" => "True",
            "AbsoluteTolerance" => "auto",
            "ContinuousStateAttributes" => "''",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "First Order Hold",
        sublibraries: &["Discrete", "Continuous"],
        block_type: "FirstOrderHold",
        mask_type: "",
        commonly_used: false,
        // stage 2 q2: the current block's dialog; SampleTime -1 (the input's
        // sample time) unless a legacy model sets a period.
        params: params![
            "InitialOutput" => "0",
            "OutputAlgorithm" => "Slow (Avoid Overshoot)",
            "ErrorTolerance" => "inf",
            "AllowContinuousInput" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // end stage 2 c1
    // stage 2 k1: Logic and Bit Operations (docs/tasks/2026-12-11-blocksim2-k1.md).
    // Logical Operator's dialog default 'Logical (see Configuration
    // Parameters: ...)' is boolean under the default configuration; the
    // compiler's type rules do not read that text yet, so it is 'boolean'.
    LibBlock {
        name: "Relational Operator",
        sublibraries: LOGIC,
        block_type: "RelationalOperator",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Operator" => "<=",
            "InputSameDT" => "on",
            "OutDataTypeStr" => "boolean",
            "ZeroCross" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Relational,
    },
    LibBlock {
        name: "Logical Operator",
        sublibraries: LOGIC,
        block_type: "Logic",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Operator" => "AND",
            "Inputs" => "2",
            "IconShape" => "rectangular",
            "AllPortsSameDT" => "off",
            "OutDataTypeStr" => "boolean",
            "SampleTime" => "-1",
        ],
        ports: PortRule::LogicalOperator,
    },
    LibBlock {
        name: "Compare To Constant",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Compare To Constant",
        commonly_used: false,
        params: params![
            "relop" => "<=",
            "const" => "3.0",
            "OutDataTypeStr" => "boolean",
            "ZeroCross" => "on",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Compare To Zero",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Compare To Zero",
        commonly_used: false,
        params: params![
            "relop" => "<=",
            "OutDataTypeStr" => "boolean",
            "ZeroCross" => "on",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Interval Test",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Interval Test",
        commonly_used: false,
        params: params![
            "IntervalClosedRight" => "on",
            "uplimit" => "0.5",
            "IntervalClosedLeft" => "on",
            "lowlimit" => "-0.5",
            "OutDataTypeStr" => "boolean",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Interval Test Dynamic",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Interval Test Dynamic",
        commonly_used: false,
        params: params![
            "IntervalClosedRight" => "on",
            "IntervalClosedLeft" => "on",
            "OutDataTypeStr" => "boolean",
        ],
        ports: PortRule::Fixed(3, 1),
    },
    LibBlock {
        name: "Detect Change",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Detect Change",
        commonly_used: false,
        params: params!["vinit" => "0"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Detect Increase",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Detect Increase",
        commonly_used: false,
        params: params!["vinit" => "0.0"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Detect Decrease",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Detect Decrease",
        commonly_used: false,
        params: params!["vinit" => "0.0"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Detect Rise Positive",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Detect Rise Positive",
        commonly_used: false,
        params: params!["vinit" => "0"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Detect Rise Nonnegative",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Detect Rise Nonnegative",
        commonly_used: false,
        params: params!["vinit" => "0"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Detect Fall Negative",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Detect Fall Negative",
        commonly_used: false,
        params: params!["vinit" => "0"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Detect Fall Nonpositive",
        sublibraries: LOGIC,
        block_type: "SubSystem",
        mask_type: "Detect Fall Nonpositive",
        commonly_used: false,
        params: params!["vinit" => "0"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Combinatorial Logic",
        sublibraries: LOGIC,
        block_type: "CombinatorialLogic",
        mask_type: "",
        commonly_used: false,
        params: params![
            "TruthTable" => "[0 0;0 1;0 1;1 0;0 1;1 0;1 0;1 1]",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Bitwise Operator",
        sublibraries: LOGIC,
        block_type: "S-Function",
        mask_type: "Bitwise Operator",
        commonly_used: false,
        params: params![
            "logicop" => "AND",
            "UseBitMask" => "on",
            "NumInputPorts" => "1",
            "BitMask" => "bin2dec('11011001')",
            "BitMaskRealWorld" => "Stored Integer",
        ],
        ports: PortRule::Bitwise,
    },
    LibBlock {
        name: "Shift Arithmetic",
        sublibraries: LOGIC,
        block_type: "ArithShift",
        mask_type: "",
        commonly_used: false,
        params: params![
            "BitShiftNumberSource" => "Dialog",
            "BitShiftDirection" => "Right",
            "BitShiftNumber" => "8",
            "BinPtShiftNumber" => "0",
            "DiagnosticForOORShift" => "Error",
            "CheckOORBitShift" => "off",
        ],
        ports: PortRule::ShiftArithmetic,
    },
    // end stage 2 k1
    // stage 2 m2: Math vector blocks (docs/tasks/2026-12-11-blocksim2-m2.md).
    LibBlock {
        name: "Dot Product",
        sublibraries: MATH,
        block_type: "DotProduct",
        mask_type: "",
        commonly_used: false,
        params: params![
            "InputSameDT" => "on",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(2, 1),
    },
    // Product of Elements and Sum of Elements: one-input presets of Product
    // and Sum (simulated by math::Product / math::Sum).
    LibBlock {
        name: "Product of Elements",
        sublibraries: MATH,
        block_type: "Product",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Inputs" => "*",
            "Multiplication" => "Element-wise(.*)",
            "CollapseMode" => "All dimensions",
            "CollapseDim" => "1",
            "InputSameDT" => "off",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Product,
    },
    LibBlock {
        name: "Sum of Elements",
        sublibraries: MATH,
        block_type: "Sum",
        mask_type: "",
        commonly_used: false,
        params: params![
            "IconShape" => "rectangular",
            "Inputs" => "+",
            "CollapseMode" => "All dimensions",
            "CollapseDim" => "1",
            "InputSameDT" => "off",
            "AccumDataTypeStr" => "Inherit: Inherit via internal rule",
            "OutMin" => "[]",
            "OutMax" => "[]",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "LockScale" => "off",
            "RndMeth" => "Floor",
            "SaturateOnIntegerOverflow" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Sum,
    },
    LibBlock {
        name: "Matrix Concatenate",
        sublibraries: MATH,
        block_type: "Concatenate",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumInputs" => "2",
            "Mode" => "Multidimensional array",
            "ConcatenateDimension" => "2",
        ],
        ports: PortRule::NumInputs,
    },
    LibBlock {
        name: "Vector Concatenate",
        sublibraries: MATH,
        block_type: "Concatenate",
        mask_type: "",
        commonly_used: false,
        params: params![
            "NumInputs" => "2",
            "Mode" => "Vector",
            "ConcatenateDimension" => "1",
        ],
        ports: PortRule::NumInputs,
    },
    LibBlock {
        name: "Reshape",
        sublibraries: MATH,
        block_type: "Reshape",
        mask_type: "",
        commonly_used: false,
        params: params![
            "OutputDimensionality" => "1-D array",
            "OutputDimensions" => "[1,1]",
        ],
        ports: PortRule::Reshape,
    },
    LibBlock {
        name: "Permute Dimensions",
        sublibraries: MATH,
        block_type: "Permute",
        mask_type: "",
        commonly_used: false,
        params: params!["Order" => "[2 1]"],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Find Nonzero Elements",
        sublibraries: MATH,
        block_type: "Find",
        mask_type: "",
        commonly_used: false,
        params: params![
            "IndexOutputFormat" => "Linear indices",
            "NumberOfInputDimensions" => "1",
            "IndexMode" => "Zero-based",
            "ShowOutputPortForNonzeroInputValues" => "off",
            "OutDataTypeStr" => "Inherit: Inherit via internal rule",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Find,
    },
    LibBlock {
        name: "Complex to Real-Imag",
        sublibraries: MATH,
        block_type: "ComplexToRealImag",
        mask_type: "",
        commonly_used: false,
        params: params!["Output" => "Real and imag", "SampleTime" => "-1"],
        ports: PortRule::ComplexParts {
            param: "Output",
            inputs: false,
        },
    },
    LibBlock {
        name: "Real-Imag to Complex",
        sublibraries: MATH,
        block_type: "RealImagToComplex",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Input" => "Real and imag",
            "ConstantPart" => "0",
            "SampleTime" => "-1",
        ],
        ports: PortRule::ComplexParts {
            param: "Input",
            inputs: true,
        },
    },
    LibBlock {
        name: "Complex to Magnitude-Angle",
        sublibraries: MATH,
        block_type: "ComplexToMagnitudeAngle",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Output" => "Magnitude and angle",
            "ApproximationMethod" => "None",
            "NumberOfIterations" => "11",
            "ScaleReciprocalGainFactor" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::ComplexParts {
            param: "Output",
            inputs: false,
        },
    },
    LibBlock {
        name: "Magnitude-Angle to Complex",
        sublibraries: MATH,
        block_type: "MagnitudeAngleToComplex",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Input" => "Magnitude and angle",
            "ConstantPart" => "0",
            "ApproximationMethod" => "None",
            "NumberOfIterations" => "11",
            "ScaleReciprocalGainFactor" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::ComplexParts {
            param: "Input",
            inputs: true,
        },
    },
    // end stage 2 m2
    // stage 2 u1: User-Defined Functions (docs/tasks/2026-12-11-blocksim2-u1.md).
    LibBlock {
        name: "Fcn",
        sublibraries: USER_DEFINED,
        block_type: "Fcn",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Expr" => "sin(u(1)*exp(2.3*(-u(2))))",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Interpreted MATLAB Function",
        sublibraries: USER_DEFINED,
        block_type: "MATLABFcn",
        mask_type: "",
        commonly_used: false,
        params: params![
            "MATLABFcn" => "sin",
            "OutputDimensions" => "-1",
            "OutputSignalType" => "auto",
            "Output1D" => "on",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    // The code of a MATLAB Function block is its 'Script' parameter (set
    // with set_param; the Stateflow API is not supported).
    LibBlock {
        name: "MATLAB Function",
        sublibraries: USER_DEFINED,
        block_type: "SubSystem",
        mask_type: "MATLAB Function",
        commonly_used: false,
        params: params![
            "Script" => "function y = fcn(u)\n\ny = u;\n",
            "SampleTime" => "-1",
        ],
        ports: PortRule::MatlabFunction,
    },
    // Level-2 MATLAB S-Function (fix lines 12-20): the ports come from the
    // S-function's setup, run when FunctionName or Parameters change.
    LibBlock {
        name: "Level-2 MATLAB S-Function",
        sublibraries: USER_DEFINED,
        block_type: "M-S-Function",
        mask_type: "",
        commonly_used: false,
        params: params![
            "FunctionName" => "mlfile",
            "Parameters" => "",
        ],
        ports: PortRule::MSFunction,
    },
    // end stage 2 u1
    // stage 2 b1: virtual buses (docs/tasks/blocksim-stage-2-b1-bus-141939-notes.md).
    LibBlock {
        name: "Bus Creator",
        sublibraries: ROUTING,
        block_type: "BusCreator",
        mask_type: "",
        commonly_used: true,
        params: params![
            "Inputs" => "2",
            "OutDataTypeStr" => "Inherit: auto",
            "NonVirtualBus" => "off",
        ],
        ports: PortRule::BusInputs,
    },
    LibBlock {
        name: "Bus Selector",
        sublibraries: ROUTING,
        block_type: "BusSelector",
        mask_type: "",
        commonly_used: true,
        params: params![
            "OutputSignals" => "signal1,signal2",
            "OutputAsBus" => "off",
        ],
        ports: PortRule::BusOutputs,
    },
    // end stage 2 b1
    // stage 3 g
    LibBlock {
        name: "Slider Gain",
        sublibraries: MATH,
        block_type: "SubSystem",
        mask_type: "Slider Gain",
        commonly_used: false,
        params: params![
            "Gain" => "1",
            "Low" => "0",
            "High" => "2",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Manual Switch",
        sublibraries: ROUTING,
        block_type: "ManualSwitch",
        mask_type: "",
        commonly_used: false,
        params: params![
            "sw" => "1",
            "varsize" => "off",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(2, 1),
    },
    // end stage 3 g
    // stage 4 s4h
    LibBlock {
        name: "Variant Subsystem",
        sublibraries: &["Ports & Subsystems", "Signal Routing"],
        block_type: "SubSystem",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ShowPortLabels" => "FromPortIcon",
            "Permissions" => "ReadWrite",
            "TreatAsAtomicUnit" => "off",
            "Mask" => "off",
            "MaskType" => "",
            "MaskVariables" => "",
            "MaskValueString" => "",
            "MaskPromptString" => "",
            "MaskInitialization" => "",
            "Variant" => "on",
            "VariantControlMode" => "expression",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::Fixed(1, 1),
    },
    LibBlock {
        name: "Variant Source",
        sublibraries: ROUTING,
        block_type: "VariantSource",
        mask_type: "",
        commonly_used: false,
        params: params![
            "VariantControlMode" => "expression",
            "VariantControls" => "{'V == 1', 'V == 2'}",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::VariantInputs,
    },
    LibBlock {
        name: "Variant Sink",
        sublibraries: ROUTING,
        block_type: "VariantSink",
        mask_type: "",
        commonly_used: false,
        params: params![
            "VariantControlMode" => "expression",
            "VariantControls" => "{'V == 1', 'V == 2'}",
            "LabelModeActiveChoice" => "",
            "AllowZeroActiveVariantControls" => "off",
        ],
        ports: PortRule::VariantOutputs,
    },
    // end stage 4 s4h
    // stage 4 s4f
    LibBlock {
        name: "From File",
        sublibraries: SOURCES,
        block_type: "FromFile",
        mask_type: "",
        commonly_used: false,
        params: params![
            "FileName" => "untitled.mat",
            "OutDataTypeStr" => "Inherit: auto",
            "SampleTime" => "0",
            "Interpolate" => "on",
            "ZeroCross" => "on",
            "OutputAfterFinalValue" => "Extrapolation",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    LibBlock {
        name: "To File",
        sublibraries: SINKS,
        block_type: "ToFile",
        mask_type: "",
        commonly_used: false,
        params: params![
            "Filename" => "untitled.mat",
            "MatrixName" => "ans",
            "SaveFormat" => "Timeseries",
            "Decimation" => "1",
            "SampleTime" => "-1",
        ],
        ports: PortRule::Fixed(1, 0),
    },
    // end stage 4 s4f
    // stage 4 s4g
    LibBlock {
        name: "Enumerated Constant",
        sublibraries: SOURCES,
        block_type: "SubSystem",
        mask_type: "Enumerated Constant",
        commonly_used: false,
        params: params![
            "OutDataTypeStr" => "Enum: Simulink.IntEnumType",
            "Value" => "",
            "SampleTime" => "inf",
        ],
        ports: PortRule::Fixed(0, 1),
    },
    // end stage 4 s4g
    // stage 4 s4i
    LibBlock {
        name: "Model",
        sublibraries: &["Ports & Subsystems"],
        block_type: "ModelReference",
        mask_type: "",
        commonly_used: false,
        params: params![
            "ModelName" => "",
            "ModelNameDialog" => "",
            "ParameterArgumentValues" => "",
            "SimulationMode" => "Normal",
        ],
        ports: PortRule::ModelReference,
    },
    // end stage 4 s4i
    // stage 5 s5a
    LibBlock {
        name: "Chart",
        sublibraries: STATEFLOW,
        block_type: "SubSystem",
        mask_type: "Stateflow",
        commonly_used: false,
        params: params![
            "ChartUpdate" => "Inherited",
            "SampleTime" => "-1",
            "ActionLanguage" => "MATLAB",
            "ExecuteAtInitialization" => "off",
            "EnableZeroCrossing" => "on",
            "EnableNonTerminalStates" => "off",
            "NonTerminalMaxIterations" => "1000",
            "NonTerminalUnstableBehavior" => "Throw Error",
        ],
        ports: PortRule::Chart,
    },
    // end stage 5 s5a
];

/// The library row of a source path. Accepts `simulink/<sublibrary>/<name>`,
/// `simulink/Commonly Used Blocks/<name>`, `sflib/<name>` and `built-in/<BlockType>`.
pub fn lookup(path: &str) -> Result<&'static LibBlock, String> {
    let found = if let Some(name) = path.strip_prefix("sflib/") {
        LIBRARY
            .iter()
            .find(|b| b.sublibraries == STATEFLOW && b.name == name)
    } else if let Some(rest) = path.strip_prefix("simulink/") {
        rest.split_once('/').and_then(|(sub, name)| {
            LIBRARY.iter().find(|b| {
                b.name == name
                    && (b.sublibraries.contains(&sub)
                        || (b.commonly_used && sub == "Commonly Used Blocks"))
            })
        })
    } else if let Some(kind) = path.strip_prefix("built-in/") {
        LIBRARY
            .iter()
            .find(|b| b.mask_type.is_empty() && b.block_type == kind)
    } else {
        None
    };
    found.ok_or_else(|| format!("There is no block named '{path}' in the library."))
}

/// The library row of a block in a diagram.
pub fn row_for(block_type: &str, mask_type: &str) -> Option<&'static LibBlock> {
    LIBRARY
        .iter()
        .find(|b| b.block_type == block_type && b.mask_type == mask_type)
}

fn param<'a>(params: &'a [(String, String)], name: &str) -> &'a str {
    params
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// A positive whole count written as text ("3"), bounded to keep diagrams small.
fn count_text(text: &str) -> Option<usize> {
    let t = text.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok().filter(|n| (1..=MAX_PORTS).contains(n))
}

/// Upper bound on the ports of one block.
pub const MAX_PORTS: usize = 1024;

/// Number of inputs of a Sum `Inputs` string: a count, or the number of '+'
/// and '-' signs ('|' is a spacer).
pub fn sum_inputs(text: &str) -> Result<usize, String> {
    signed_inputs(text, "+-", "|")
        .ok_or_else(|| format!("Invalid setting '{text}' for parameter 'Inputs' of a Sum block: use a number of inputs or a list of + and - signs, optionally with | spacers."))
}

/// Number of inputs of a Product `Inputs` string: a count, or the number of
/// '*' and '/' operators.
pub fn product_inputs(text: &str) -> Result<usize, String> {
    signed_inputs(text, "*/", "").ok_or_else(|| {
        format!("Invalid setting '{text}' for parameter 'Inputs' of a Product block: use a number of inputs or a list of * and / operators.")
    })
}

fn signed_inputs(text: &str, signs: &str, spacers: &str) -> Option<usize> {
    if let Some(n) = count_text(text) {
        return Some(n);
    }
    let t = text.trim();
    if t.is_empty() || !t.chars().all(|c| signs.contains(c) || spacers.contains(c)) {
        return None;
    }
    let n = t.chars().filter(|c| signs.contains(*c)).count();
    (1..=MAX_PORTS).contains(&n).then_some(n)
}

/// The block's port counts for these parameter values.
pub fn port_counts(rule: PortRule, params: &[(String, String)]) -> Result<PortCounts, String> {
    let on = |name: &str| param(params, name).eq_ignore_ascii_case("on");
    Ok(match rule {
        PortRule::Fixed(inputs, outputs) => PortCounts {
            inputs,
            outputs,
            state: 0,
        },
        PortRule::Sum => PortCounts {
            inputs: sum_inputs(param(params, "Inputs"))?,
            outputs: 1,
            state: 0,
        },
        PortRule::Product => PortCounts {
            inputs: product_inputs(param(params, "Inputs"))?,
            outputs: 1,
            state: 0,
        },
        PortRule::Integrator => {
            let reset = param(params, "ExternalReset");
            if !matches!(
                reset,
                "none" | "rising" | "falling" | "either" | "level" | "level hold" | "sampled level"
            ) {
                return Err(format!(
                    "Invalid setting '{reset}' for parameter 'ExternalReset': use 'none', 'rising', 'falling', 'either', 'level', 'level hold' or 'sampled level'."
                ));
            }
            let source = param(params, "InitialConditionSource");
            if !matches!(source, "internal" | "external") {
                return Err(format!(
                    "Invalid setting '{source}' for parameter 'InitialConditionSource': use 'internal' or 'external'."
                ));
            }
            PortCounts {
                inputs: 1 + usize::from(reset != "none") + usize::from(source == "external"),
                outputs: 1 + usize::from(on("ShowSaturationPort")),
                state: usize::from(on("ShowStatePort")),
            }
        }
        PortRule::Scope => PortCounts {
            inputs: count_text(param(params, "NumInputPorts")).ok_or_else(|| {
                format!(
                    "Invalid setting '{}' for parameter 'NumInputPorts': use a positive whole number.",
                    param(params, "NumInputPorts")
                )
            })?,
            outputs: 0,
            state: 0,
        },
        PortRule::HitCross => PortCounts {
            inputs: 1,
            outputs: usize::from(on("ShowOutputPort")),
            state: 0,
        },
        PortRule::TableDims(per_dim) => PortCounts {
            inputs: per_dim * table_dims(params)?,
            outputs: 1,
            state: 0,
        },
        PortRule::Prelookup => PortCounts {
            inputs: 1,
            outputs: if param(params, "OutputSelection") == "Index only" { 1 } else { 2 },
            state: 0,
        },
        PortRule::DirectLookup => {
            let whole = match param(params, "InputsSelectThisObjectFromTable") {
                "Element" => 0,
                "Column" => 1,
                "2-D Matrix" => 2,
                other => {
                    return Err(format!(
                        "Invalid setting '{other}' for parameter 'InputsSelectThisObjectFromTable': use 'Element', 'Column' or '2-D Matrix'."
                    ));
                }
            };
            let n = table_dims(params)?;
            if n <= whole {
                return Err(format!(
                    "A table of {n} dimensions has no inputs left after selecting a whole '{}'.",
                    param(params, "InputsSelectThisObjectFromTable")
                ));
            }
            PortCounts {
                inputs: n - whole + usize::from(on("TableIsInput")),
                outputs: 1,
                state: 0,
            }
        }
        // stage 2 r1
        PortRule::InputList => PortCounts {
            inputs: list_count(param(params, "Inputs"), "Inputs")?,
            outputs: 1,
            state: 0,
        },
        PortRule::OutputList => PortCounts {
            inputs: 1,
            outputs: list_count(param(params, "Outputs"), "Outputs")?,
            state: 0,
        },
        PortRule::MultiportSwitch => {
            let text = param(params, "Inputs");
            let data = count_text(text).ok_or_else(|| {
                format!("Invalid setting '{text}' for parameter 'Inputs': use a positive whole number of data ports.")
            })?;
            PortCounts {
                inputs: 1
                    + data
                    + usize::from(
                        param(params, "DataPortForDefault")
                            .eq_ignore_ascii_case("Additional data port"),
                    ),
                outputs: 1,
                state: 0,
            }
        }
        PortRule::Indexed(fixed) => PortCounts {
            inputs: fixed
                + param(params, "IndexOptions")
                    .to_ascii_lowercase()
                    .matches("(port)")
                    .count(),
            outputs: 1,
            state: 0,
        },
        PortRule::MathFunction => PortCounts {
            inputs: if matches!(
                param(params, "Operator").trim().to_ascii_lowercase().as_str(),
                "pow" | "hypot" | "rem" | "mod"
            ) {
                2
            } else {
                1
            },
            outputs: 1,
            state: 0,
        },
        PortRule::Trigonometry => {
            let op = param(params, "Operator").trim().to_ascii_lowercase();
            PortCounts {
                inputs: 1 + usize::from(op == "atan2"),
                outputs: 1 + usize::from(op == "sincos"),
                state: 0,
            }
        }
        PortRule::MinMax => PortCounts {
            inputs: count_text(param(params, "Inputs")).ok_or_else(|| {
                format!(
                    "Invalid setting '{}' for parameter 'Inputs' of a MinMax block: use a positive whole number.",
                    param(params, "Inputs")
                )
            })?,
            outputs: 1,
            state: 0,
        },
        // stage 2 k1
        PortRule::Relational => PortCounts {
            inputs: if matches!(
                param(params, "Operator").trim().to_ascii_lowercase().as_str(),
                "isinf" | "isnan" | "isfinite"
            ) {
                1
            } else {
                2
            },
            outputs: 1,
            state: 0,
        },
        PortRule::LogicalOperator => PortCounts {
            inputs: if param(params, "Operator").trim().eq_ignore_ascii_case("NOT") {
                1
            } else {
                logic_inputs(param(params, "Inputs"), "Inputs")?
            },
            outputs: 1,
            state: 0,
        },
        PortRule::Bitwise => PortCounts {
            inputs: if param(params, "logicop").trim().eq_ignore_ascii_case("NOT")
                || on("UseBitMask")
            {
                1
            } else {
                logic_inputs(param(params, "NumInputPorts"), "NumInputPorts")?
            },
            outputs: 1,
            state: 0,
        },
        PortRule::ShiftArithmetic => PortCounts {
            inputs: 1 + usize::from(
                param(params, "BitShiftNumberSource")
                    .trim()
                    .eq_ignore_ascii_case("Input port"),
            ),
            outputs: 1,
            state: 0,
        },
        // end stage 2 k1
        // stage 2 p2
        PortRule::If => PortCounts {
            inputs: count_text(param(params, "NumInputs")).ok_or_else(|| {
                format!(
                    "Invalid setting '{}' for parameter 'NumInputs' of an If block: use a positive whole number.",
                    param(params, "NumInputs")
                )
            })?,
            outputs: 1
                + super::blocks::p2::split_list(param(params, "ElseIfExpressions")).len()
                + usize::from(on("ShowElse")),
            state: 0,
        },
        PortRule::SwitchCase => PortCounts {
            inputs: 1,
            outputs: super::blocks::p2::case_entries(param(params, "CaseConditions")).len()
                + usize::from(on("ShowDefaultCase")),
            state: 0,
        },
        PortRule::ForIterator => PortCounts {
            inputs: usize::from(param(params, "IterationSource").eq_ignore_ascii_case("external")),
            outputs: usize::from(on("ShowIterationPort")),
            state: 0,
        },
        PortRule::WhileIterator => PortCounts {
            inputs: 1 + usize::from(param(params, "WhileBlockType").eq_ignore_ascii_case("while")),
            outputs: usize::from(on("ShowIterationPort")),
            state: 0,
        },
        // stage 2 b1
        PortRule::BusInputs => PortCounts {
            inputs: count_text(param(params, "Inputs")).ok_or_else(|| {
                format!(
                    "Invalid setting '{}' for parameter 'Inputs' of a Bus Creator block: use a positive whole number of inputs.",
                    param(params, "Inputs")
                )
            })?,
            outputs: 1,
            state: 0,
        },
        PortRule::BusOutputs => PortCounts {
            inputs: 1,
            outputs: if on("OutputAsBus") {
                1
            } else {
                bus_selection(param(params, "OutputSignals"))?.len()
            },
            state: 0,
        },
        PortRule::Delay => {
            let is = |name: &str, value: &str| param(params, name).eq_ignore_ascii_case(value);
            PortCounts {
                inputs: 1
                    + usize::from(is("DelayLengthSource", "Input port"))
                    + usize::from(on("ShowEnablePort"))
                    + usize::from(!is("ExternalReset", "None"))
                    + usize::from(is("InitialConditionSource", "Input port")),
                outputs: 1,
                state: 0,
            }
        }
        // stage 2 m2
        PortRule::NumInputs => PortCounts {
            inputs: count_text(param(params, "NumInputs")).ok_or_else(|| {
                format!(
                    "Invalid setting '{}' for parameter 'NumInputs': use a positive whole number of inputs.",
                    param(params, "NumInputs")
                )
            })?,
            outputs: 1,
            state: 0,
        },
        PortRule::ComplexParts { param: name, inputs } => {
            let n = 1 + usize::from(param(params, name).to_ascii_lowercase().contains(" and "));
            if inputs {
                PortCounts { inputs: n, outputs: 1, state: 0 }
            } else {
                PortCounts { inputs: 1, outputs: n, state: 0 }
            }
        }
        PortRule::Reshape => PortCounts {
            inputs: if param(params, "OutputDimensionality")
                .eq_ignore_ascii_case("Derive from reference input")
            {
                2
            } else {
                1
            },
            outputs: 1,
            state: 0,
        },
        PortRule::Find => {
            let indices = if param(params, "IndexOutputFormat").eq_ignore_ascii_case("Subscripts") {
                let text = param(params, "NumberOfInputDimensions");
                count_text(text).filter(|n| *n <= 32).ok_or_else(|| {
                    format!(
                        "Invalid setting '{text}' for parameter 'NumberOfInputDimensions': use a whole number from 1 to 32."
                    )
                })?
            } else {
                1
            };
            PortCounts {
                inputs: 1,
                outputs: indices + usize::from(on("ShowOutputPortForNonzeroInputValues")),
                state: 0,
            }
        }
        // end stage 2 m2
        // stage 2 u1
        PortRule::MatlabFunction => {
            let sig = super::blocks::u1::signature(param(params, "Script"))?;
            PortCounts {
                inputs: sig.inputs.len(),
                outputs: sig.outputs.len(),
                state: 0,
            }
        }
        // stage 4 s4h
        PortRule::VariantInputs => PortCounts {
            inputs: super::blocks::s4_variant::parse_variant_controls(param(
                params,
                "VariantControls",
            ))?
            .len(),
            outputs: 1,
            state: 0,
        },
        PortRule::VariantOutputs => PortCounts {
            inputs: 1,
            outputs: super::blocks::s4_variant::parse_variant_controls(param(
                params,
                "VariantControls",
            ))?
            .len(),
            state: 0,
        },
        // stage 4 s4i
        PortRule::ModelReference => PortCounts {
            inputs: 0,
            outputs: 0,
            state: 0,
        },
        PortRule::MSFunction => PortCounts {
            inputs: 1,
            outputs: 1,
            state: 0,
        },
        // stage 5 s5a
        PortRule::Chart => PortCounts {
            inputs: 0,
            outputs: 0,
            state: 0,
        },
    })
}

// stage 2 k1
/// A port count written as text ("2"): Logical / Bitwise Operator inputs.
fn logic_inputs(text: &str, name: &str) -> Result<usize, String> {
    count_text(text).ok_or_else(|| {
        format!("Invalid setting '{text}' for parameter '{name}': use a positive whole number of input ports.")
    })
}

/// Number of ports of a Mux/Merge `Inputs` or Demux `Outputs` text: a count
/// ("3") or a bracketed width list ("[2 -1 3]").
fn list_count(text: &str, name: &str) -> Result<usize, String> {
    if let Some(n) = count_text(text) {
        return Ok(n);
    }
    let bad = || {
        format!(
            "Invalid setting '{text}' for parameter '{name}': use a number of ports or a list of port widths."
        )
    };
    let inner = text
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or_else(bad)?;
    let entries: Vec<&str> = inner
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|e| !e.is_empty())
        .collect();
    if entries.is_empty()
        || entries.len() > MAX_PORTS
        || !entries
            .iter()
            .all(|e| *e == "-1" || count_text(e).is_some())
    {
        return Err(bad());
    }
    Ok(entries.len())
}

/// Whether the parameters alone do not tell the ports: they come from another
/// file (the used model, the S-function) or from the chart, and the placed
/// block keeps them as its port handles.
pub fn ports_kept_on_block(rule: PortRule) -> bool {
    matches!(
        rule,
        PortRule::ModelReference | PortRule::MSFunction | PortRule::Chart
    )
}

/// Parameters whose value changes the port counts.
pub fn is_port_param(rule: PortRule, name: &str) -> bool {
    match rule {
        PortRule::Fixed(..) => false,
        PortRule::Sum | PortRule::Product => name == "Inputs",
        PortRule::Integrator => matches!(
            name,
            "ExternalReset" | "InitialConditionSource" | "ShowSaturationPort" | "ShowStatePort"
        ),
        PortRule::Scope => name == "NumInputPorts",
        PortRule::HitCross => name == "ShowOutputPort",
        PortRule::TableDims(_) => name == "NumberOfTableDimensions",
        PortRule::Prelookup => name == "OutputSelection",
        PortRule::DirectLookup => matches!(
            name,
            "NumberOfTableDimensions" | "InputsSelectThisObjectFromTable" | "TableIsInput"
        ),
        PortRule::InputList => name == "Inputs",
        PortRule::OutputList => name == "Outputs",
        PortRule::MultiportSwitch => matches!(name, "Inputs" | "DataPortForDefault"),
        PortRule::Indexed(_) => name == "IndexOptions",
        PortRule::MathFunction | PortRule::Trigonometry => name == "Operator",
        PortRule::MinMax => name == "Inputs",
        PortRule::Delay => matches!(
            name,
            "DelayLengthSource" | "ShowEnablePort" | "ExternalReset" | "InitialConditionSource"
        ),
        // stage 2 k1
        PortRule::Relational => name == "Operator",
        PortRule::LogicalOperator => matches!(name, "Operator" | "Inputs"),
        PortRule::Bitwise => matches!(name, "logicop" | "UseBitMask" | "NumInputPorts"),
        PortRule::ShiftArithmetic => name == "BitShiftNumberSource",
        // stage 2 m2
        PortRule::NumInputs => name == "NumInputs",
        PortRule::ComplexParts { param, .. } => name == param,
        PortRule::Reshape => name == "OutputDimensionality",
        PortRule::Find => matches!(
            name,
            "IndexOutputFormat" | "NumberOfInputDimensions" | "ShowOutputPortForNonzeroInputValues"
        ),
        // end stage 2 m2
        // stage 2 p2
        PortRule::If => matches!(name, "NumInputs" | "ElseIfExpressions" | "ShowElse"),
        PortRule::SwitchCase => matches!(name, "CaseConditions" | "ShowDefaultCase"),
        PortRule::ForIterator => matches!(name, "IterationSource" | "ShowIterationPort"),
        PortRule::WhileIterator => matches!(name, "WhileBlockType" | "ShowIterationPort"),
        PortRule::MatlabFunction => name == "Script", // stage 2 u1
        PortRule::BusInputs => name == "Inputs",
        PortRule::BusOutputs => matches!(name, "OutputSignals" | "OutputAsBus"),
        // stage 4 s4h
        PortRule::VariantInputs | PortRule::VariantOutputs => name == "VariantControls",
        // stage 4 s4i
        PortRule::ModelReference | PortRule::MSFunction => false,
        // stage 5 s5a
        PortRule::Chart => false,
    }
}

/// The names a Bus Selector `OutputSignals` text selects: comma-separated,
/// each a dot-separated path into the bus ("a", "inner.b").
pub fn bus_selection(text: &str) -> Result<Vec<&str>, String> {
    let names: Vec<&str> = text.split(',').map(str::trim).collect();
    let valid = |n: &str| {
        n.split('.').all(|part| {
            let mut c = part.chars();
            c.next().is_some_and(|c| c.is_ascii_alphabetic())
                && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    if names.len() > MAX_PORTS || !names.iter().all(|n| valid(n)) {
        return Err(format!(
            "Invalid setting '{text}' for parameter 'OutputSignals': use comma-separated signal names of the input bus, with '.' into a nested bus (e.g. 'a,inner.b')."
        ));
    }
    Ok(names)
}

/// NumberOfTableDimensions of a lookup block: 1 to 30 (quotes allowed).
fn table_dims(params: &[(String, String)]) -> Result<usize, String> {
    let text = param(params, "NumberOfTableDimensions");
    text.trim()
        .trim_matches('\'')
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=30).contains(n))
        .ok_or_else(|| {
            format!("Invalid setting '{text}' for parameter 'NumberOfTableDimensions': use a whole number from 1 to 30.")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(params: &[(&str, &str)]) -> Vec<(String, String)> {
        params
            .iter()
            .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn sum_and_product_input_strings() {
        assert_eq!(sum_inputs("|++"), Ok(2));
        assert_eq!(sum_inputs("+-+"), Ok(3));
        assert_eq!(sum_inputs("3"), Ok(3));
        assert!(sum_inputs("+x").is_err());
        assert!(sum_inputs("|").is_err());
        assert_eq!(product_inputs("2"), Ok(2));
        assert_eq!(product_inputs("*/"), Ok(2));
        assert!(product_inputs("0").is_err());
    }

    #[test]
    fn integrator_ports_follow_its_options() {
        let row = lookup("simulink/Continuous/Integrator").unwrap();
        let mut p = owned(row.params);
        assert_eq!(
            port_counts(row.ports, &p).unwrap(),
            PortCounts {
                inputs: 1,
                outputs: 1,
                state: 0
            }
        );
        for (name, value) in [
            ("ExternalReset", "rising"),
            ("InitialConditionSource", "external"),
            ("ShowStatePort", "on"),
            ("ShowSaturationPort", "on"),
        ] {
            p.iter_mut().find(|(n, _)| n == name).unwrap().1 = value.into();
        }
        assert_eq!(
            port_counts(row.ports, &p).unwrap(),
            PortCounts {
                inputs: 3,
                outputs: 2,
                state: 1
            }
        );
    }

    #[test]
    fn paths_resolve_and_unknown_paths_are_named() {
        assert_eq!(
            lookup("simulink/Commonly Used Blocks/Gain")
                .unwrap()
                .block_type,
            "Gain"
        );
        assert_eq!(lookup("built-in/Integrator").unwrap().name, "Integrator");
        assert_eq!(lookup("simulink/Sinks/Out1").unwrap().block_type, "Outport");
        assert_eq!(lookup("built-in/SubSystem").unwrap().name, "Subsystem");
        let e = lookup("simulink/Math Operations/Gainz").unwrap_err();
        assert!(e.contains("simulink/Math Operations/Gainz"), "{e}");
        assert!(lookup("simulink/Commonly Used Blocks/Clock").is_err());
    }

    #[test]
    fn every_row_has_unique_names_and_valid_default_ports() {
        for (i, row) in LIBRARY.iter().enumerate() {
            assert!(LIBRARY[..i].iter().all(|r| r.name != row.name));
            port_counts(row.ports, &owned(row.params)).unwrap();
            assert_eq!(lookup(&row.path()).unwrap().name, row.name);
        }
        assert_eq!(LIBRARY.len(), 180);
    }

    #[test]
    fn integrator_limited_is_the_integrator_with_limits_on() {
        let row = lookup("simulink/Continuous/Integrator Limited").unwrap();
        let base = lookup("simulink/Continuous/Integrator").unwrap();
        assert_eq!((row.block_type, row.ports), (base.block_type, base.ports));
        let differing: Vec<_> = row
            .params
            .iter()
            .zip(base.params)
            .filter(|(a, b)| a != b)
            .map(|(a, _)| *a)
            .collect();
        assert_eq!(
            differing,
            [
                ("LimitOutput", "on"),
                ("UpperSaturationLimit", "1"),
                ("LowerSaturationLimit", "0")
            ]
        );
        assert_eq!(row.params.len(), base.params.len());
        // A block type alone names the plain Integrator.
        assert_eq!(lookup("built-in/Integrator").unwrap().name, "Integrator");
    }
}
