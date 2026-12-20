//! Simulink `.slx` (OPC ZIP + XML) codec for `blocksim::Diagram`.
//!
//! - [`opc`]: bounded classic single-disk ZIP reader/writer, canonical OPC
//!   part-name validation, bounded cancellable UTF-8 XML parser, and strict
//!   XML 1.0 emitter.
//! - [`write`]: `.slx` writer (`to_slx_bytes`, `save_file`) emitting OPC
//!   `[Content_Types].xml`, `_rels/.rels`, `simulink/configSetInfo.xml`,
//!   `simulink/configSet0.xml`, `simulink/blockdiagram.xml`, and optional
//!   `simulink/modelworkspace.xml`.
//! - [`read`]: `.slx` reader (`from_slx_bytes`, `load_file`) importing OPC
//!   packages directly into `blocksim::Diagram`.
pub(crate) mod common;
pub mod opc;
pub mod read;
pub mod write;

pub use read::{from_slx_bytes, load_file};
pub use write::{save_file, to_slx_bytes};
