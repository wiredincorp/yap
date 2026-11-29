//! MicChain audio core.
//!
//! Device discovery and the live capture-to-render path. The DSP chain, plugin
//! hosting coordination and further sinks land here in later milestones (see
//! `docs/ARCHITECTURE.md`).

pub mod chain;
mod com;
pub mod devices;
pub mod dsp;
pub mod passthrough;

pub mod resample;
