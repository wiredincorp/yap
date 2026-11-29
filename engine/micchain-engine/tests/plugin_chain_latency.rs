//! M4 benchmark: reported latency and processing time of live VST3 nodes,
//! one plugin at a time and as a chain. Third-party binaries are never
//! committed, so this runs only when pointed at them
//! (`bench/plugin-chain-latency.ps1` does that and adds machine metadata):
//!
//! * `YAP_BENCH_PLUGINS` — `LABEL|PATH|CLASSID` entries separated by `;`.
//! * `YAP_BENCH_OUT` — where to write the JSON report.
//! * `YAP_BENCH_CONFIGS` — `RATE:FRAMES` pairs (default `48000:128,48000:480,192000:1024`).
//! * `YAP_BENCH_BLOCKS` — timed blocks per measurement (default 2000).
//!
//! Nodes are driven the way the capture thread drives them: interleaved
//! stereo, in place, on a thread registered with MMCSS "Pro Audio". The input
//! is a continuous 997 Hz, 0.1-amplitude tone. Time per block is wall-clock
//! around `process`, so preemption shows up in the tail. Reported latency is
//! what each plugin returns from `getLatencySamples` after processing is set
//! up; it is not a measured acoustic or round-trip latency.

use std::sync::Arc;
use std::time::Instant;

use micchain_core::chain::{MAX_BLOCK_FRAMES, PluginNode, PluginRef};
use micchain_engine::host::PluginHost;
use serde::Serialize;
use serde_json::json;
use tokio::sync::broadcast;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::core::w;

const WARMUP_BLOCKS: usize = 200;

struct Entry {
    label: String,
    plugin: PluginRef,
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
struct Timing {
    blocks: usize,
    budget_us: f64,
    mean_us: f64,
    p50_us: f64,
    p95_us: f64,
    p99_us: f64,
    max_us: f64,
    /// Mean processing time over the block's real-time duration.
    mean_load: f64,
    /// Blocks that took longer than their real-time duration.
    over_budget: usize,
}

fn timing(mut samples: Vec<f64>, budget_us: f64) -> Timing {
    let blocks = samples.len();
    let mean_us = samples.iter().sum::<f64>() / blocks as f64;
    let over_budget = samples.iter().filter(|&&us| us > budget_us).count();
    samples.sort_by(f64::total_cmp);
    let at = |q: f64| samples[((blocks - 1) as f64 * q).round() as usize];
    Timing {
        blocks,
        budget_us,
        mean_us,
        p50_us: at(0.50),
        p95_us: at(0.95),
        p99_us: at(0.99),
        max_us: samples[blocks - 1],
        mean_load: mean_us / budget_us,
        over_budget,
    }
}

struct Run {
    timing: Timing,
    output_rms: f64,
    finite: bool,
}

/// Processes `blocks` timed blocks through `nodes` in order, on an MMCSS
/// thread, and hands the nodes back.
fn run(
    mut nodes: Vec<Box<dyn PluginNode>>,
    rate: u32,
    frames: usize,
    blocks: usize,
) -> (Vec<Box<dyn PluginNode>>, Run) {
    std::thread::spawn(move || {
        let mut task = 0u32;
        // SAFETY: registers this thread with MMCSS; reverted below.
        let mmcss = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok();
        let step = 2.0 * std::f64::consts::PI * 997.0 / f64::from(rate);
        let mut phase = 0.0f64;
        let mut block = vec![0.0f32; frames * 2];
        let mut samples = Vec::with_capacity(blocks);
        let (mut sum, mut count, mut finite) = (0.0f64, 0usize, true);
        for index in 0..WARMUP_BLOCKS + blocks {
            for frame in block.as_chunks_mut::<2>().0 {
                let value = (0.1 * phase.sin()) as f32;
                frame[0] = value;
                frame[1] = value;
                phase = (phase + step) % (2.0 * std::f64::consts::PI);
            }
            let started = Instant::now();
            for node in &mut nodes {
                node.process(&mut block);
            }
            let elapsed = started.elapsed();
            if index >= WARMUP_BLOCKS {
                samples.push(elapsed.as_secs_f64() * 1e6);
                for &value in &block {
                    finite &= value.is_finite();
                    sum += f64::from(value) * f64::from(value);
                }
                count += block.len();
            }
        }
        if let Some(handle) = mmcss {
            // SAFETY: the handle registered above, on this thread.
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
        }
        let budget_us = frames as f64 / f64::from(rate) * 1e6;
        (
            nodes,
            Run {
                timing: timing(samples, budget_us),
                output_rms: (sum / count as f64).sqrt(),
                finite,
            },
        )
    })
    .join()
    .expect("processing does not panic")
}

fn entries(spec: &str) -> Vec<Entry> {
    spec.split(';')
        .filter(|entry| !entry.trim().is_empty())
        .enumerate()
        .map(|(index, entry)| {
            let mut parts = entry.splitn(3, '|');
            let label = parts.next().expect("label").trim().to_owned();
            let path = parts.next().expect("LABEL|PATH|CLASSID").trim();
            let class = parts.next().expect("LABEL|PATH|CLASSID").trim();
            Entry {
                plugin: PluginRef {
                    id: format!("bench{index}"),
                    path: path.into(),
                    class_id: class.into(),
                    name: label.clone(),
                    ..Default::default()
                },
                label,
            }
        })
        .collect()
}

fn configs() -> Vec<(u32, usize)> {
    std::env::var("YAP_BENCH_CONFIGS")
        .unwrap_or_else(|_| "48000:128,48000:480,192000:1024".into())
        .split(',')
        .map(|pair| {
            let (rate, frames) = pair.trim().split_once(':').expect("RATE:FRAMES");
            let frames: usize = frames.parse().expect("frames");
            assert!(
                frames > 0 && frames <= MAX_BLOCK_FRAMES,
                "1..={MAX_BLOCK_FRAMES} frames"
            );
            (rate.parse().expect("rate"), frames)
        })
        .collect()
}

#[tokio::test]
async fn plugin_chain_latency_and_processing_time() {
    let (Ok(spec), Ok(out)) = (
        std::env::var("YAP_BENCH_PLUGINS"),
        std::env::var("YAP_BENCH_OUT"),
    ) else {
        eprintln!("YAP_BENCH_PLUGINS/YAP_BENCH_OUT not set; skipping");
        return;
    };
    let blocks: usize = std::env::var("YAP_BENCH_BLOCKS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(2000);
    let entries = entries(&spec);
    assert!(!entries.is_empty(), "no plugins given");
    let (events, _receiver) = broadcast::channel::<Arc<str>>(256);
    let host = PluginHost::start(events).expect("plugin thread starts");
    // What loading reports, before any processing setup.
    let mut at_load = Vec::new();
    for entry in &entries {
        let loaded = host
            .load(entry.plugin.clone())
            .await
            .unwrap_or_else(|error| panic!("{} loads: {error}", entry.label));
        at_load.push(loaded.latency_samples);
    }

    let mut results = Vec::new();
    for (rate, frames) in configs() {
        let mut plugins = Vec::new();
        let mut latencies = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let id = &entry.plugin.id;
            let node = host.node(id, rate).await.expect("node");
            // Loading an existing instance reads its values after setup.
            let latency = host
                .load(entry.plugin.clone())
                .await
                .expect("loaded")
                .latency_samples;
            latencies.push(latency);
            let (nodes, alone) = run(vec![node], rate, frames, blocks);
            assert!(alone.finite, "{} produced non-finite output", entry.label);
            drop(nodes);
            plugins.push(json!({
                "label": entry.label,
                "path": entry.plugin.path,
                "classId": entry.plugin.class_id,
                "reportedLatencySamples": latency,
                "reportedLatencyMs": f64::from(latency) * 1000.0 / f64::from(rate),
                "latencySamplesAtLoad": at_load[index],
                "outputRms": alone.output_rms,
                "processing": alone.timing,
            }));
        }

        // The whole chain, in the given order, one block at a time.
        let mut nodes = Vec::new();
        for entry in &entries {
            nodes.push(host.node(&entry.plugin.id, rate).await.expect("node"));
        }
        let (nodes, chain) = run(nodes, rate, frames, blocks);
        assert!(chain.finite, "the chain produced non-finite output");
        drop(nodes);
        let summed: u32 = latencies.iter().sum();
        let sum_of_means: f64 = plugins
            .iter()
            .map(|p| p["processing"]["meanUs"].as_f64().unwrap())
            .sum();
        eprintln!(
            "{rate} Hz / {frames} frames: chain latency {summed} samples ({:.2} ms), chain mean {:.1} us of {:.0} us (p99 {:.1}, max {:.1})",
            f64::from(summed) * 1000.0 / f64::from(rate),
            chain.timing.mean_us,
            chain.timing.budget_us,
            chain.timing.p99_us,
            chain.timing.max_us
        );
        results.push(json!({
            "sampleRate": rate,
            "blockFrames": frames,
            "plugins": plugins,
            "chain": {
                "order": entries.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
                "summedReportedLatencySamples": summed,
                "summedReportedLatencyMs": f64::from(summed) * 1000.0 / f64::from(rate),
                "outputRms": chain.output_rms,
                "processing": chain.timing,
                "sumOfIndividualMeansUs": sum_of_means,
            },
        }));
    }
    host.shutdown().await;

    let report = json!({
        "engineVersion": env!("CARGO_PKG_VERSION"),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "warmupBlocks": WARMUP_BLOCKS,
        "timedBlocks": blocks,
        "input": "997 Hz sine, 0.1 amplitude, both channels, continuous phase",
        "thread": "dedicated thread registered with MMCSS Pro Audio; wall-clock per process() call",
        "results": results,
    });
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).expect("report written");
    eprintln!("wrote {out}");
}
