//! MicChain engine process library: the control protocol, the named-pipe
//! server that exposes the audio core to the UI and other local clients, and
//! the controller that keeps the microphone path running.

pub mod app_output;
pub mod app_strips;
pub mod audio;
pub mod channels;
pub mod compat;
pub mod diagnostics;
pub mod level_check;
pub mod log;
pub mod once;
pub mod patience;
pub mod pipe;
pub mod protocol;
pub mod routing;
pub mod same_app;
pub mod server;
pub mod settings;
pub mod soak;
pub mod sounds;
pub mod tray;
pub mod voice_work;

pub mod meters;
pub mod presets;

pub mod host;
pub mod hotkeys;
pub mod plugin_chain;
pub mod plugin_probe;
pub mod plugins;
mod processes;
pub(crate) mod vst2;
