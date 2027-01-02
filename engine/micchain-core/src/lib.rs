//! MicChain audio core.
//!
//! Device discovery and the live capture-to-render path. The DSP chain, plugin
//! hosting coordination and further sinks land here in later milestones (see
//! `docs/ARCHITECTURE.md`).

pub mod analysis;
pub mod app_output;
pub mod apps;
pub mod asio;
pub mod cable;
mod cable_meter;
pub mod cable_setup;
pub mod chain;
pub mod character;
mod com;
pub mod denoise;
pub mod devices;
pub mod dsp;
pub mod eq_scope;
pub mod gain_lock;
pub mod goxlr;
pub mod mix;
pub mod pacing;
pub mod passthrough;
pub mod pcm;
pub mod pitch;
pub mod resample;
pub mod saturation;
pub mod sound_check;
pub mod space;
pub mod tune;
pub mod windows_output;
