//! Checks the input channel modes on a real microphone.
//!
//! `channel_probe` lists the recording endpoints. `channel_probe INPUT
//! [--seconds N] [--no-asio]` records INPUT (an endpoint ID or a unique part
//! of its name) through the microphone path, switches the input channel mode
//! live every N seconds (default 3), and prints the left and right peaks
//! leaving the effect chain, which is what the output, the virtual cable and
//! the monitor get. The output stays muted throughout, so nothing is heard.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use micchain_core::cable::CableDelay;
use micchain_core::chain::{
    ChainConfig, ChainUpdate, EffectConfig, EffectKind, MAX_EFFECTS, PluginNode, PluginRef,
    SlotChange,
};
use micchain_core::devices::{DataFlow, DeviceService};
use micchain_core::dsp::InputChannels;
use micchain_core::passthrough::{Passthrough, PassthroughConfig};

/// Peaks of each side and of their difference, as `f32` bits.
#[derive(Default)]
struct Peaks {
    left: AtomicU32,
    right: AtomicU32,
    difference: AtomicU32,
}

impl Peaks {
    fn take(&self) -> (f32, f32, f32) {
        let read = |slot: &AtomicU32| f32::from_bits(slot.swap(0, Ordering::Relaxed));
        (read(&self.left), read(&self.right), read(&self.difference))
    }
}

/// Sits at the end of the chain and only measures.
struct Probe(Arc<Peaks>);

impl PluginNode for Probe {
    fn process(&mut self, stereo: &mut [f32]) {
        let (mut left, mut right, mut difference) = (0.0f32, 0.0f32, 0.0f32);
        for &[l, r] in stereo.as_chunks::<2>().0 {
            left = left.max(l.abs());
            right = right.max(r.abs());
            difference = difference.max((l - r).abs());
        }
        self.0.left.fetch_max(left.to_bits(), Ordering::Relaxed);
        self.0.right.fetch_max(right.to_bits(), Ordering::Relaxed);
        self.0
            .difference
            .fetch_max(difference.to_bits(), Ordering::Relaxed);
    }
}

fn db(level: f32) -> String {
    if level <= 0.0 {
        "  -inf".into()
    } else {
        format!("{:6.1}", 20.0 * level.log10())
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let devices = match DeviceService::start(|| {}).and_then(|service| service.list()) {
        Ok(devices) => devices,
        Err(error) => {
            eprintln!("could not list devices: {error}");
            return ExitCode::FAILURE;
        }
    };
    let inputs: Vec<_> = devices
        .into_iter()
        .filter(|device| device.flow == DataFlow::Capture)
        .collect();
    let Some(wanted) = args.first() else {
        for device in &inputs {
            println!("{}  {}", device.id, device.name);
        }
        return ExitCode::SUCCESS;
    };
    let matches: Vec<_> = inputs
        .iter()
        .filter(|device| device.id == *wanted || device.name.contains(wanted.as_str()))
        .collect();
    let input = match matches.as_slice() {
        [one] => one.id.clone(),
        [] => {
            eprintln!("no recording endpoint matches '{wanted}'");
            return ExitCode::FAILURE;
        }
        _ => {
            eprintln!("several recording endpoints match '{wanted}'");
            return ExitCode::FAILURE;
        }
    };
    let seconds: u64 = args
        .iter()
        .position(|arg| arg == "--seconds")
        .and_then(|at| args.get(at + 1))
        .and_then(|value| value.parse().ok())
        .unwrap_or(3);

    let chain = ChainConfig {
        bypassed: false,
        effects: vec![EffectConfig {
            kind: EffectKind::Plugin,
            plugin: Some(PluginRef {
                id: "probe".into(),
                path: "probe".into(),
                class_id: "0123456789ABCDEF0123456789ABCDEF".into(),
                ..Default::default()
            }),
            ..Default::default()
        }],
    };
    let config = PassthroughConfig {
        chain: chain.clone(),
        capture_device: Some(input),
        render_device: None,
        loopback: false,
        input_channels: InputChannels::Stereo,
        low_latency: true,
        exclusive_capture: false,
        exclusive_render: false,
        asio: !args.iter().any(|arg| arg == "--no-asio"),
        asio_driver: None,
        asio_long_buffer: false,
        direct_monitor: None,
        asio_buffer: Default::default(),
        margin_ms: None,
        cable_delay: CableDelay::Estimate,
        gain: 0.0,
        muted: true,
    };
    let peaks = Arc::new(Peaks::default());
    let probe = Arc::clone(&peaks);
    let path = match Passthrough::start_with(
        config,
        |error| eprintln!("path failed: {error}"),
        move |rate| {
            let prepared = chain.prepare_with(rate, |_| Some(0))?;
            let mut slots: [SlotChange; MAX_EFFECTS] = Default::default();
            slots[0] = SlotChange::Set(Box::new(Probe(probe)));
            Ok(ChainUpdate {
                chain: prepared,
                slots,
            })
        },
    ) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("could not start: {error}");
            return ExitCode::FAILURE;
        }
    };
    let info = path.info();
    println!(
        "'{}' ({} channels, {}) -> '{}' muted, at {} Hz",
        info.capture.device_name,
        info.capture.channels,
        info.capture
            .asio_driver
            .as_deref()
            .map_or_else(|| "WASAPI".to_owned(), |driver| format!("ASIO: {driver}")),
        info.render.device_name,
        info.sample_rate,
    );
    println!("mode            left dBFS  right dBFS  max |L-R| dBFS");
    for mode in [
        InputChannels::Stereo,
        InputChannels::Single(0),
        InputChannels::Single(1),
        InputChannels::Mix,
    ] {
        path.set_input_channels(mode);
        // Let the switch land before measuring.
        std::thread::sleep(Duration::from_millis(200));
        peaks.take();
        std::thread::sleep(Duration::from_secs(seconds.max(1)));
        let (left, right, difference) = peaks.take();
        println!(
            "{:<14}  {}     {}      {}",
            format!("{mode:?}"),
            db(left),
            db(right),
            db(difference)
        );
        if path.has_failed() {
            eprintln!("the path failed");
            return ExitCode::FAILURE;
        }
    }
    let stats = path.stats();
    println!(
        "captured {} frames · gaps {} · dropped {}",
        stats.capture_frames, stats.capture_glitches, stats.dropped_frames
    );
    ExitCode::SUCCESS
}
