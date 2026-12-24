//! Checks a loopback path (the headphone path) on real endpoints.
//!
//! `loopback_probe` lists the playback endpoints. `loopback_probe SOURCE
//! OUTPUT [--seconds N]` captures what Windows plays to SOURCE and plays it,
//! muted, on OUTPUT, then prints the path's counters once a second. Both are
//! playback endpoint IDs, or a unique part of their names. The output stays
//! muted throughout, so nothing is heard.

use std::process::ExitCode;
use std::time::Duration;

use micchain_core::cable::CableDelay;
use micchain_core::chain::{ChainConfig, EffectConfig, EffectKind};
use micchain_core::devices::{DataFlow, DeviceService};
use micchain_core::dsp::InputChannels;
use micchain_core::passthrough::{Passthrough, PassthroughConfig};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let devices = match DeviceService::start(|| {}).and_then(|service| service.list()) {
        Ok(devices) => devices,
        Err(error) => {
            eprintln!("could not list devices: {error}");
            return ExitCode::FAILURE;
        }
    };
    let outputs: Vec<_> = devices
        .into_iter()
        .filter(|device| device.flow == DataFlow::Render)
        .collect();
    if args.len() < 2 {
        for device in &outputs {
            println!("{}  {}", device.id, device.name);
        }
        return ExitCode::SUCCESS;
    }
    let find = |wanted: &str| {
        let matches: Vec<_> = outputs
            .iter()
            .filter(|device| device.id == wanted || device.name.contains(wanted))
            .collect();
        match matches.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => Err(format!("no playback endpoint matches '{wanted}'")),
            _ => Err(format!("several playback endpoints match '{wanted}'")),
        }
    };
    let (source, output) = match (find(&args[0]), find(&args[1])) {
        (Ok(source), Ok(output)) => (source, output),
        (Err(error), _) | (_, Err(error)) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let seconds: u64 = args
        .iter()
        .position(|arg| arg == "--seconds")
        .and_then(|at| args.get(at + 1))
        .and_then(|value| value.parse().ok())
        .unwrap_or(5);

    let config = PassthroughConfig {
        chain: Default::default(),
        capture_device: Some(source),
        render_device: Some(output),
        loopback: true,
        input_channels: InputChannels::Stereo,
        low_latency: true,
        exclusive_capture: false,
        exclusive_render: false,
        asio: false,
        asio_driver: None,
        asio_long_buffer: false,
        direct_monitor: None,
        asio_buffer: Default::default(),
        margin_ms: None,
        cable_delay: CableDelay::Estimate,
        gain: 0.0,
        muted: true,
    };
    let mut path = match Passthrough::start(config, |error| eprintln!("path failed: {error}")) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("could not start: {error}");
            return ExitCode::FAILURE;
        }
    };
    let info = path.info();
    println!(
        "'{}' -> '{}' at {} Hz; capture period {} frames, output period {}",
        info.capture.device_name,
        info.render.device_name,
        info.sample_rate,
        info.capture.period_frames,
        info.render.period_frames
    );
    let eq = ChainConfig {
        bypassed: false,
        effects: vec![EffectConfig {
            kind: EffectKind::Equalizer,
            frequency_hz: 1000.0,
            gain_db: -6.0,
            ..Default::default()
        }],
    };
    if let Err(error) = path.set_chain(&eq) {
        eprintln!("could not apply EQ: {error}");
        return ExitCode::FAILURE;
    }
    for _ in 0..seconds.max(1) {
        std::thread::sleep(Duration::from_secs(1));
        let stats = path.stats();
        println!(
            "captured {} · played {} · gaps {} · dropped {} · underruns {} · latency {:.1} ms{}",
            stats.capture_frames,
            stats.render_frames,
            stats.capture_glitches,
            stats.dropped_frames,
            stats.underruns,
            stats.latency_ms,
            if stats.latency_measured {
                ""
            } else {
                " (estimate)"
            },
        );
        if path.has_failed()
            || stats.capture_frames == 0
            || stats.render_frames == 0
            || stats.chain_updates == 0
        {
            eprintln!("the headphone path did not process the live EQ edit");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
