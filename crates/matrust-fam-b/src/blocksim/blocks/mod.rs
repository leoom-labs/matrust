//! The simulated blocks, one file per library, and the dialog-parameter
//! reader they are built with. Behaviour follows each block's public
//! reference page (https://www.mathworks.com/help/simulink/slref/<block>.html).
pub mod a1;
pub mod b1;
pub mod c1;
pub mod continuous;
pub mod d1;
pub mod d2;
pub mod discontinuities;
pub mod discrete;
pub mod e1;
pub mod e2;
pub mod interactive;
pub mod k1;
pub mod l1;
pub mod linear;
pub mod m1;
pub mod m2;
pub mod math;
pub mod msfcn;
pub mod p1;
pub mod p2;
pub mod pid;
pub mod r1;
pub mod r2;
// stage 4 s4f
pub mod s4_file;
// stage 4 s4g
pub mod s4_enum;
// stage 4 s4h
pub mod s4_variant;
// stage 4 s4i
pub mod s4_modelref;
// stage 5 s5a
pub mod s5_chart;
pub mod sinks;
pub mod sources;
pub mod src;
pub mod u1;
pub mod x1;

use super::block::{R, SampleTime, SimBlock};
use super::diagram::BlockRec;
use super::signal::{Dims, Signal};
use crate::Matrix;

/// Evaluates dialog text in the base workspace.
pub type Eval<'a> = dyn FnMut(&str) -> Result<Matrix, String> + 'a;

/// Evaluates dialog text within a specific subsystem workspace scope (`""` for
/// the root model, or a key in [`super::diagram::Diagram::scoped_workspaces`]).
pub type ScopedEval<'a> = dyn FnMut(&str, &str) -> Result<Matrix, String> + 'a;

/// Reads the dialog parameters of one block.
pub struct Params<'a, 'e> {
    pub rec: &'a BlockRec,
    eval: &'a mut Eval<'e>,
}

impl<'a, 'e> Params<'a, 'e> {
    pub fn new(rec: &'a BlockRec, eval: &'a mut Eval<'e>) -> Self {
        Self { rec, eval }
    }

    /// The dialog text of a parameter.
    pub fn text(&self, name: &str) -> R<&'a str> {
        self.rec.param(name).ok_or_else(|| {
            format!(
                "the {} block has no parameter '{name}'",
                self.rec.block_type
            )
        })
    }

    /// The parameter evaluated in the base workspace: a real 2-D array.
    pub fn value(&mut self, name: &str) -> R<Signal> {
        let text = self.text(name)?;
        let m = (self.eval)(text)
            .map_err(|e| format!("parameter '{name}' ('{text}') cannot be evaluated: {e}"))?;
        if m.is_nd() {
            return Err(format!(
                "parameter '{name}' ('{text}') must have at most two dimensions"
            ));
        }
        Ok(Signal {
            rows: m.rows(),
            cols: m.cols(),
            data: m.data().to_vec(),
            im: Vec::new(),
        })
    }

    /// A parameter that may be complex (poles, zeros): its real and its
    /// imaginary parts, both of the size of the value.
    pub fn complex(&mut self, name: &str) -> R<(Signal, Signal)> {
        let text = self.text(name)?;
        let mut part = |function: &str| -> R<Signal> {
            let m = (self.eval)(&format!("{function}({text})"))
                .map_err(|e| format!("parameter '{name}' ('{text}') cannot be evaluated: {e}"))?;
            Ok(Signal {
                rows: m.rows(),
                cols: m.cols(),
                data: m.data().to_vec(),
                im: Vec::new(),
            })
        };
        Ok((part("real")?, part("imag")?))
    }

    /// A parameter that must not be empty.
    pub fn nonempty(&mut self, name: &str) -> R<Signal> {
        let v = self.value(name)?;
        if v.is_empty() {
            return Err(format!("parameter '{name}' must not be empty"));
        }
        Ok(v)
    }

    /// A parameter that must be nonempty and finite.
    pub fn finite(&mut self, name: &str) -> R<Signal> {
        let v = self.nonempty(name)?;
        if v.data.iter().any(|x| !x.is_finite()) {
            return Err(format!("parameter '{name}' must be finite"));
        }
        Ok(v)
    }

    pub fn scalar(&mut self, name: &str) -> R<f64> {
        let v = self.value(name)?;
        match v.data.as_slice() {
            [x] => Ok(*x),
            _ => Err(format!("parameter '{name}' must be a scalar")),
        }
    }

    /// An 'on'/'off' parameter.
    pub fn flag(&self, name: &str) -> R<bool> {
        let text = self.text(name)?.trim();
        if text.eq_ignore_ascii_case("on") {
            Ok(true)
        } else if text.eq_ignore_ascii_case("off") {
            Ok(false)
        } else {
            Err(format!(
                "parameter '{name}' must be 'on' or 'off', not '{text}'"
            ))
        }
    }

    /// Index of the parameter's text in `options` (case-insensitive).
    pub fn choice(&self, name: &str, options: &[&str]) -> R<usize> {
        let text = self.text(name)?.trim();
        options
            .iter()
            .position(|o| o.eq_ignore_ascii_case(text))
            .ok_or_else(|| {
                format!(
                    "invalid setting '{text}' for parameter '{name}': use {}",
                    options
                        .iter()
                        .map(|o| format!("'{o}'"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    }

    pub fn sample_time(&mut self, name: &str) -> R<SampleTime> {
        let v = self.value(name)?;
        SampleTime::from_param(&v.data).map_err(|e| format!("parameter '{name}': {e}"))
    }

    /// Fails unless the parameter still has its library default (for the
    /// options a later piece adds).
    pub fn default_only(&self, name: &str) -> R<()> {
        let text = self.text(name)?.trim();
        let default = self
            .rec
            .library_row()
            .and_then(|row| row.params.iter().find(|(n, _)| *n == name))
            .map_or("", |(_, v)| *v);
        if text.eq_ignore_ascii_case(default) {
            return Ok(());
        }
        Err(format!(
            "'{name}' = '{text}' is not supported yet (only '{default}')"
        ))
    }

    /// Dimensions of a parameter value under the block's VectorParams1D
    /// setting (blocks without the setting treat vectors as 1-D).
    pub fn vector_1d(&self) -> R<bool> {
        match self.rec.param("VectorParams1D") {
            Some(_) => self.flag("VectorParams1D"),
            None => Ok(true),
        }
    }
}

/// The common dimensions of parameter values and input dimensions after
/// scalar expansion.
pub fn common_dims(params: &[&Signal], vector_1d: bool, inputs: &[Dims]) -> R<Dims> {
    super::signal::expand_all(
        params
            .iter()
            .map(|p| Dims::of_param(p.rows, p.cols, vector_1d))
            .chain(inputs.iter().copied()),
    )
}

/// Builds the runtime block of a diagram block. Library blocks without a
/// runtime yet are refused by name.
pub fn build(p: &mut Params) -> R<Box<dyn SimBlock>> {
    let rec = p.rec;
    Ok(match (rec.block_type.as_str(), rec.mask_type.as_str()) {
        ("Constant", "") => Box::new(sources::Constant::new(p)?),
        ("Clock", "") => Box::new(sources::Clock),
        ("Step", "") => Box::new(sources::Step::new(p)?),
        ("Ramp", "") => Box::new(sources::Ramp::new(p)?),
        ("Sin", "") => Box::new(sources::SineWave::new(p)?),
        ("DiscretePulseGenerator", "") => Box::new(sources::PulseGenerator::new(p)?),
        ("Ground", "") => Box::new(sources::Ground),
        ("FromWorkspace", "") => Box::new(sources::FromWorkspace::new(p)?),
        ("Inport", "") => Box::new(sources::Inport::new(p)?),
        ("Gain", "") => Box::new(math::Gain::new(p)?),
        ("UnaryMinus", "") => Box::new(math::UnaryMinus::new(p)?),
        ("Bias", "") => Box::new(math::Bias::new(p)?),
        ("Sum", "") => Box::new(math::Sum::new(p)?),
        ("Product", "") => Box::new(math::Product::new(p)?),
        ("Abs", "") => Box::new(math::Elementwise::new(p, math::Op::Abs)?),
        ("Signum", "") => Box::new(math::Elementwise::new(p, math::Op::Sign)?),
        ("Saturate", "") => Box::new(discontinuities::Saturation::new(p)?),
        ("Relay", "") => Box::new(discontinuities::Relay::new(p)?),
        ("HitCross", "") => Box::new(discontinuities::HitCrossing::new(p)?),
        ("Switch", "") => Box::new(math::Switch::new(p)?),
        ("Integrator", "") => Box::new(continuous::Integrator::new(p)?),
        ("UnitDelay", "") => Box::new(discrete::UnitDelay::new(p)?),
        ("Outport", "") => Box::new(sinks::Outport::new(p)?),
        ("ToWorkspace", "") => Box::new(sinks::ToWorkspace::new(p)?),
        ("Scope", "") => Box::new(sinks::Ignore::scope(p)?),
        ("Terminator", "") => Box::new(sinks::Ignore::terminator()),
        ("StateSpace", "") => Box::new(linear::Linear::state_space(p)?),
        ("TransferFcn", "") => Box::new(linear::Linear::transfer_fcn(p)?),
        ("ZeroPole", "") => Box::new(linear::Linear::zero_pole(p)?),
        ("Derivative", "") => Box::new(linear::Derivative::new(p)?),
        ("TransportDelay", "") => Box::new(linear::TransportDelay::new(p)?),
        ("SubSystem", "PID 1dof") => Box::new(pid::Pid::new(p)?),
        ("AlgebraicConstraint", "") => Box::new(math::AlgebraicConstraint::new(p)?),
        // stage 2 e1
        ("StopSimulation", "") => Box::<e1::StopSimulation>::default(),
        // stage 2 src
        ("DigitalClock", "") => Box::new(src::DigitalClock::new(p)?),
        ("SignalGenerator", "") => Box::new(src::SignalGenerator::new(p)?),
        ("SubSystem", "chirp") => Box::new(src::Chirp::new(p)?),
        ("RandomNumber", "") => Box::new(src::Noise::random_number(p)?),
        ("UniformRandomNumber", "") => Box::new(src::Noise::uniform(p)?),
        ("SubSystem", "Band-Limited White Noise.") => Box::new(src::Noise::band_limited(p)?),
        ("SubSystem", "Repeating table") => Box::new(src::RepeatingSequence::new(p)?),
        ("SubSystem", "Repeating Sequence Stair") => Box::new(src::RepeatingSequenceStair::new(p)?),
        ("SubSystem", "Repeating Sequence Interpolated") => {
            Box::new(src::RepeatingSequenceInterpolated::new(p)?)
        }
        ("SubSystem", "Counter Free-Running") => Box::new(src::Counter::free_running(p)?),
        ("SubSystem", "Counter Limited") => Box::new(src::Counter::limited(p)?),
        ("Display", "") => Box::new(src::Display::new(p)?),
        ("XYGraph", "") => Box::new(sinks::XyGraph::new(p)?),
        // end stage 2 src
        // stage 2 x1
        ("SubSystem", "Saturation Dynamic") => Box::new(x1::SaturationDynamic::new(p)?),
        ("DeadZone", "") => Box::new(x1::DeadZone::new(p)?),
        ("SubSystem", "Dead Zone Dynamic") => Box::new(x1::DeadZoneDynamic),
        ("RateLimiter", "") => Box::new(x1::RateLimiter::new(p)?),
        ("SubSystem", "Rate Limiter Dynamic") => Box::new(x1::RateLimiterDynamic::new(p)?),
        ("Quantizer", "") => Box::new(x1::Quantizer::new(p)?),
        ("Backlash", "") => Box::new(x1::Backlash::new(p)?),
        ("SubSystem", "Coulombic and Viscous Friction") => Box::new(x1::CoulombFriction::new(p)?),
        ("SubSystem", "Wrap To Zero") => Box::new(x1::WrapToZero::new(p)?),
        // end stage 2 x1
        // stage 2 l1
        ("Lookup_n-D", "") => Box::new(l1::LookupNd::new(p)?),
        ("PreLookup", "") => Box::new(l1::Prelookup::new(p)?),
        ("Interpolation_n-D", "") => Box::new(l1::InterpPrelookup::new(p)?),
        ("LookupNDDirect", "") => Box::new(l1::DirectLookup::new(p)?),
        ("SubSystem", "Lookup Table Dynamic") => Box::new(l1::LookupDynamic::new(p)?),
        // stage 2 r1
        ("MultiPortSwitch", "") => Box::new(r1::MultiportSwitch::new(p)?),
        ("Mux", "") => Box::new(r1::Mux::new(p)?),
        ("Demux", "") => Box::new(r1::Demux::new(p)?),
        ("Selector", "") => Box::new(r1::Selector::new(p)?),
        ("Assignment", "") => Box::new(r1::Assignment::new(p)?),
        ("Merge", "") => Box::new(r1::Merge::new(p)?),
        // end stage 2 r1
        // stage 2 m1
        ("Math", "") => Box::new(m1::MathFunction::new(p)?),
        ("Trigonometry", "") => m1::trigonometry(p)?,
        ("Sqrt", "") => Box::new(m1::Sqrt::new(p)?),
        ("Rounding", "") => Box::new(m1::Rounding::new(p)?),
        ("MinMax", "") => Box::new(m1::MinMax::new(p)?),
        ("SubSystem", "MinMax Running Resettable") => Box::new(m1::MinMaxRunning::new(p)?),
        ("Polyval", "") => Box::new(m1::Polynomial::new(p)?),
        // stage 2 q2
        ("SampleTimeMath", "") => Box::new(m1::WeightedSampleTimeMath::new(p)?),
        // stage 2 r2 (Data Store Read/Write, Signal Specification, Probe and
        // Rate Transition are built by r2::Links in compile)
        ("Goto", "") => Box::new(r2::Goto::new(p)?),
        ("From", "") => Box::new(r2::From::new(p)?),
        ("GotoTagVisibility", "") => Box::new(r2::Declaration::tag_visibility(p)?),
        ("InitialCondition", "") => Box::new(r2::InitialCondition::new(p)?),
        ("Width", "") => Box::new(r2::Width::new(p)?),
        // end stage 2 r2
        // stage 2 p1
        ("p1.CondOut", "") => Box::new(p1::CondOut::new(p)?),
        ("EnablePort" | "TriggerPort" | "ActionPort", "") => {
            return Err(format!(
                "an {} block works only inside a subsystem{}",
                rec.block_type,
                if rec.block_type == "ActionPort" {
                    " driven by an If or Switch Case block (not supported yet)"
                } else {
                    ""
                }
            ));
        }
        // end stage 2 p1
        // stage 2 p2
        ("If", "") => Box::new(p2::If::new(p)?),
        ("SwitchCase", "") => Box::new(p2::SwitchCase::new(p)?),
        ("SubSystem", "Function-Call Generator") => Box::new(p2::FunctionCallGenerator::new(p)?),
        ("ForIterator" | "WhileIterator", "") => {
            return Err(format!(
                "a {} block works only inside a subsystem",
                rec.block_type
            ));
        }
        // end stage 2 p2
        // stage 2 d1
        ("Delay", "") => Box::new(d1::Delay::new(p)?),
        ("DiscreteFir", "") => Box::new(d1::Fir::new(p)?),
        ("ZeroOrderHold", "") => Box::new(d1::ZeroOrderHold::new(p)?),
        ("Memory", "") => Box::new(d1::Memory::new(p)?),
        ("SubSystem", "Tapped Delay Line") => Box::new(d1::TappedDelay::new(p)?),
        ("SubSystem", "Discrete Derivative") => Box::new(d1::Recursive::derivative(p)?),
        ("SubSystem", "Difference") => Box::new(d1::Recursive::difference(p)?),
        ("SubSystem", "First Order Transfer Fcn") => Box::new(d1::Recursive::first_order(p)?),
        ("SubSystem", "Lead or Lag Compensator") => Box::new(d1::Recursive::lead_lag(p)?),
        // stage 2 e2
        ("DataTypeConversion", "") => Box::new(e2::DataTypeConversion::new(p)?),
        // stage 2 d2
        ("DiscreteIntegrator", "") => Box::new(d2::DiscreteIntegrator::new(p)?),
        ("DiscreteTransferFcn", "") => Box::new(d2::DiscreteLinear::transfer_fcn(p)?),
        ("DiscreteStateSpace", "") => Box::new(d2::DiscreteLinear::state_space(p)?),
        ("DiscreteZeroPole", "") => Box::new(d2::DiscreteLinear::zero_pole(p)?),
        // end stage 2 d2
        // stage 2 q1
        ("DiscreteFilter", "") => Box::new(d2::DiscreteLinear::filter(p)?),
        // end stage 2 q1
        // stage 2 c1
        ("SecondOrderIntegrator", "") => Box::new(c1::SecondOrderIntegrator::new(p)?),
        ("VariableTransportDelay", "") => Box::new(c1::VariableDelay::new(p)?),
        ("SubSystem", "PID 2dof") => Box::new(c1::Pid2dof::new(p)?),
        ("DescriptorStateSpace", "") => Box::new(c1::DescriptorStateSpace::new(p)?),
        ("FirstOrderHold", "") => Box::new(c1::FirstOrderHold::new(p)?),
        // end stage 2 c1
        // stage 2 k1
        ("RelationalOperator", "") => Box::new(k1::Compare::relational(p)?),
        ("SubSystem", "Compare To Constant") => Box::new(k1::Compare::to_constant(p)?),
        ("SubSystem", "Compare To Zero") => Box::new(k1::Compare::to_zero(p)?),
        ("Logic", "") => Box::new(k1::LogicalOperator::new(p)?),
        ("SubSystem", "Interval Test") => Box::new(k1::IntervalTest::fixed(p)?),
        ("SubSystem", "Interval Test Dynamic") => Box::new(k1::IntervalTest::dynamic(p)?),
        ("SubSystem", "Detect Change") => Box::new(k1::Detect::new(p, k1::DetectKind::Change)?),
        ("SubSystem", "Detect Increase") => Box::new(k1::Detect::new(p, k1::DetectKind::Increase)?),
        ("SubSystem", "Detect Decrease") => Box::new(k1::Detect::new(p, k1::DetectKind::Decrease)?),
        ("SubSystem", "Detect Rise Positive") => {
            Box::new(k1::Detect::new(p, k1::DetectKind::RisePositive)?)
        }
        ("SubSystem", "Detect Rise Nonnegative") => {
            Box::new(k1::Detect::new(p, k1::DetectKind::RiseNonnegative)?)
        }
        ("SubSystem", "Detect Fall Negative") => {
            Box::new(k1::Detect::new(p, k1::DetectKind::FallNegative)?)
        }
        ("SubSystem", "Detect Fall Nonpositive") => {
            Box::new(k1::Detect::new(p, k1::DetectKind::FallNonpositive)?)
        }
        ("CombinatorialLogic", "") => Box::new(k1::CombinatorialLogic::new(p)?),
        ("S-Function", "Bitwise Operator") => Box::new(k1::BitwiseOperator::new(p)?),
        ("ArithShift", "") => Box::new(k1::ShiftArithmetic::new(p)?),
        // end stage 2 k1
        // stage 2 m2 (Product of Elements and Sum of Elements are Product
        // and Sum rows)
        ("DotProduct", "") => Box::new(m2::DotProduct::new(p)?),
        ("Concatenate", "") => Box::new(m2::Concatenate::new(p)?),
        ("Reshape", "") => Box::new(m2::Reshape::new(p)?),
        ("Permute", "") => Box::new(m2::Permute::new(p)?),
        ("Find", "") => Box::new(m2::Find::new(p)?),
        ("ComplexToRealImag", "") => Box::new(m2::ComplexParts::real_imag(p)?),
        ("ComplexToMagnitudeAngle", "") => Box::new(m2::ComplexParts::magnitude_angle(p)?),
        ("RealImagToComplex", "") => m2::to_complex(p, false)?,
        ("MagnitudeAngleToComplex", "") => m2::to_complex(p, true)?,
        // end stage 2 m2
        // stage 2 u1
        ("Fcn", "") => Box::new(u1::Fcn::new(p)?),
        ("MATLABFcn", "") => Box::new(u1::Interpreted::new(p)?),
        ("M-S-Function", "") => Box::new(msfcn::MSFunction::new(p)?),
        ("SubSystem", "MATLAB Function") => Box::new(u1::MatlabFunction::new(p)?),
        // end stage 2 u1
        // stage 2 b1 (virtual buses; compile wires them with b1::resolve_buses)
        ("BusCreator", "") => Box::new(b1::BusCreator::new(p)?),
        ("BusSelector", "") => Box::new(b1::BusSelector::new(p)?),
        // end stage 2 b1
        // stage 3 g
        ("SubSystem", "Slider Gain") => Box::new(interactive::SliderGain::new(p)?),
        ("ManualSwitch", "") => Box::new(interactive::ManualSwitch::new(p)?),
        // end stage 3 g
        // stage 4 s4h
        ("VariantSource" | "VariantSink", "") => {
            return Err(format!(
                "a {} block must be resolved during model compilation",
                rec.block_type
            ));
        }
        // end stage 4 s4h
        // stage 4 s4f
        ("FromFile", "") => Box::new(s4_file::FromFile::new(p)?),
        ("ToFile", "") => Box::new(s4_file::ToFile::new(p)?),
        // end stage 4 s4f
        // stage 4 s4g
        ("SubSystem", "Enumerated Constant") => Box::new(s4_enum::EnumeratedConstant::new(p)?),
        // end stage 4 s4g
        // stage 4 s4i
        ("ModelReference", "") => {
            return Err("a Model block must be expanded before compilation".into());
        }
        // end stage 4 s4i
        // stage 5 s5a
        ("SubSystem", "Stateflow") => Box::new(s5_chart::ChartBlock::new(p)?),
        // end stage 5 s5a
        (kind, mask) => {
            return Err(format!(
                "Block type '{}' is not simulated yet",
                if mask.is_empty() { kind } else { mask }
            ));
        }
    })
}

#[cfg(test)]
pub(crate) mod testing {
    //! Builds one library block with literal dialog values and steps it.
    use super::*;
    use crate::blocksim::block::Ctx;
    use crate::blocksim::library;

    /// Evaluates the numeric literals tests use: a number, or a bracketed
    /// list with ';' between rows.
    pub fn literal(text: &str) -> Result<Matrix, String> {
        let t = text.trim();
        let number = |s: &str| -> Result<f64, String> {
            match s {
                "inf" => Ok(f64::INFINITY),
                "-inf" => Ok(f64::NEG_INFINITY),
                "pi" => Ok(std::f64::consts::PI),
                _ => s.parse().map_err(|_| format!("Undefined variable '{s}'.")),
            }
        };
        let Some(inner) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
            return Ok(Matrix::scalar(number(t)?));
        };
        let rows: Vec<Vec<f64>> = inner
            .split(';')
            .map(|r| r.split_whitespace().map(number).collect())
            .collect::<Result<_, _>>()?;
        let rows: Vec<Vec<f64>> = rows.into_iter().filter(|r| !r.is_empty()).collect();
        let cols = rows.first().map_or(0, Vec::len);
        let mut data = Vec::new();
        for c in 0..cols {
            for r in &rows {
                data.push(r[c]);
            }
        }
        Matrix::from_column_vec(rows.len(), cols, data)
    }

    /// The library block at `path` with some dialog values replaced.
    pub fn block(path: &str, set: &[(&str, &str)]) -> R<Box<dyn SimBlock>> {
        let row = library::lookup(path)?;
        let mut rec = BlockRec::from_library(row, row.name);
        for (name, value) in set {
            let i = rec
                .param_index(name)
                .unwrap_or_else(|| panic!("no parameter {name}"));
            rec.params[i].1 = (*value).to_string();
        }
        let mut eval = literal;
        build(&mut Params::new(&rec, &mut eval))
    }

    /// Output 0 of a stateless block for the given inputs at time `t`.
    pub fn output(b: &mut dyn SimBlock, t: f64, inputs: &[&[f64]]) -> Vec<f64> {
        output_as(
            b,
            t,
            &inputs
                .iter()
                .map(|u| (Dims::Vector(u.len()), *u))
                .collect::<Vec<_>>(),
        )
    }

    /// As [`output`], with the dimensions of each input given.
    pub fn output_as(b: &mut dyn SimBlock, t: f64, inputs: &[(Dims, &[f64])]) -> Vec<f64> {
        let dims: Vec<Dims> = inputs.iter().map(|(d, _)| *d).collect();
        let out = b.dims(&dims).unwrap();
        let store: Vec<Vec<Signal>> = vec![
            inputs
                .iter()
                .map(|(d, u)| Signal {
                    rows: d.rows(),
                    cols: d.cols(),
                    data: u.to_vec(),
                    im: Vec::new(),
                })
                .collect(),
        ];
        let ins: Vec<(usize, usize)> = (0..inputs.len()).map(|i| (0, i)).collect();
        let mut outs: Vec<Signal> = out.iter().map(|d| Signal::zeros(*d)).collect();
        let mut xd = vec![0.; b.n_dstates()];
        let mut xc = vec![0.; b.n_cstates()];
        b.init(&mut xc, &mut xd);
        let mut c = Ctx::new(t, true, &xc, &mut xd, &store, &ins, &mut outs);
        b.outputs(&mut c).unwrap();
        outs.first().map(|s| s.data.clone()).unwrap_or_default()
    }
}
