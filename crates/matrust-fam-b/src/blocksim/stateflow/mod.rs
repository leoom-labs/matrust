//! Stateflow chart support for block-diagram simulation (stage 5).
//!
//! All submodules are declared up front in piece `s5a` so later parallel
//! stage-5 pieces populate their own files without `mod.rs` merge conflicts.
pub mod continuous;
pub mod events;
pub mod functions;
pub mod hierarchy;
pub mod junctions;
pub mod label;
pub mod model;
pub mod runtime;
pub mod slx;
pub mod temporal;

pub use label::{
    LabelError, OnTrigger, StateActionKind, StateLabel, StateSection, TextSpan, TransitionLabel,
    parse_state_label, parse_transition_label,
};
pub use model::{
    ActionLanguage, ChartModel, ChartUpdate, DataScope, DataUpdateMethod, Decomposition,
    EventScope, EventTrigger, JunctionType, SfData, SfEmFunction, SfEvent, SfFunction, SfId,
    SfJunction, SfState, SfTransition, UnstableBehavior,
};
