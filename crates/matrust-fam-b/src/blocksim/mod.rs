//! Block-diagram simulation (Simulink-style models built with `new_system`,
//! `add_block`, `add_line`, ...). Design: docs/ref/blocksim-engine.md.
//!
//! Layers in this module: the string-valued [`diagram`] users edit, the block
//! [`library`] table, and the per-session [`registry`] of loaded diagrams;
//! [`compile`] turns a diagram into runtime [`blocks`] (the [`block`] trait
//! over [`signal`] values), [`solve`] steps them (solving the algebraic
//! loops with [`algloop`]) and [`output`] shapes what the sinks logged;
//! [`file`] reads and writes diagram files. No interpreter types here; the
//! MATLAB functions live in `engine/blocksim.rs` and
//! `engine/blocksim_input.rs`.
pub mod algloop;
pub mod block;
pub mod blocks;
pub mod compile;
pub mod diagram;
pub mod file;
pub mod library;
pub mod live;
pub mod mdl;
pub mod output;
pub mod registry;
pub mod signal;
pub mod slx;
pub mod solve;
pub mod stateflow;
pub mod workspace;

pub use diagram::{BlockRec, Diagram, Line, PortHandles, PortKind, PortRef};
pub use library::LibBlock;
pub use registry::Registry;
