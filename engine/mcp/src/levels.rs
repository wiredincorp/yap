//! Reads the engine's level meters for a few seconds, out of the memory it
//! shares with yap's window. Only numbers: there is no sound in it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows::core::HSTRING;

use crate::engine::Engine;

const EVERY: Duration = Duration::from_millis(50);
const PREFIX: &str = r"Local\MicChain.Meters.v1.";

#[repr(C)]
struct Block {
    magic: u32,
    version: u32,
    sequence: AtomicU64,
    values: [AtomicU64; 12],
}

struct Meters {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// SAFETY: a read-only view of atomics that is unmapped once, on drop.
unsafe impl Send for Meters {}
// SAFETY: as above; nothing in it is changed through a shared reference.
unsafe impl Sync for Meters {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Reading {
    input: f32,
    output: f32,
    latency_ms: f32,
    running: bool,
}

impl Meters {
    fn open(name: &str) -> Result<Self, String> {
        if !name.starts_with(PREFIX) {
            return Err("yap's meters have a name yap-mcp doesn't know".into());
        }
        // SAFETY: maps memory for reading only, as long as the block is, and
        // looks at its head before it is used. Windows aligns views to a page.
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name))
                .map_err(|e| format!("yap's meters can't be read: {e}"))?;
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, size_of::<Block>());
            let meters = Self { handle, view };
            if view.Value.is_null() {
                return Err("yap's meters can't be read".into());
            }
            let block = meters.block();
            if (block.magic, block.version) != (0x4d43_4d32, 1) {
                return Err("yap's meters are of another version".into());
            }
            Ok(meters)
        }
    }

    fn block(&self) -> &Block {
        // SAFETY: mapped and checked in `open`, until this is dropped.
        unsafe { &*self.view.Value.cast::<Block>() }
    }

    /// `None` if it was being written every time.
    fn read(&self) -> Option<Reading> {
        let block = self.block();
        (0..8).find_map(|_| {
            let before = block.sequence.load(Ordering::Acquire);
            let slot = |index: usize| block.values[index].load(Ordering::Acquire);
            let float = |index| f32::from_bits(slot(index) as u32);
            let reading = Reading {
                input: float(7),
                output: float(8),
                latency_ms: float(9),
                running: slot(11) != 0,
            };
            let whole = before.is_multiple_of(2)
                && block.sequence.load(Ordering::Acquire) == before
                && reading.input.is_finite()
                && reading.output.is_finite();
            whole.then_some(reading)
        })
    }
}

impl Drop for Meters {
    fn drop(&mut self) {
        // SAFETY: what `open` got, each given back once.
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

fn db(peak: f32) -> Option<f64> {
    (peak > 1e-6).then(|| (f64::from(peak).log10() * 200.0).round() / 10.0)
}

fn summary(mut peaks: Vec<f32>) -> Value {
    peaks.sort_by(f32::total_cmp);
    let at = |share: f64| peaks.get(((peaks.len().max(1) - 1) as f64 * share) as usize);
    let of = |share| at(share).copied().and_then(db);
    json!({
        "peakDbfs": of(1.0), "typicalPeakDbfs": of(0.5), "quietestDbfs": of(0.0),
        "atFullScale": peaks.iter().any(|p| *p >= 0.999),
    })
}

pub async fn measure(engine: &Engine, seconds: f64) -> Result<Value, String> {
    // Held open, so the engine and its meters stay there meanwhile.
    let mut session = engine.connect().await?;
    let place = session.call("meters.open", Value::Null).await?;
    let meters = Meters::open(place["name"].as_str().unwrap_or_default())?;
    if !meters.read().is_some_and(|r| r.running) {
        return Err("yap's audio is stopped, so there are no levels".into());
    }
    let (mut input, mut output, mut latency) = (Vec::new(), Vec::new(), None);
    let end = tokio::time::Instant::now() + Duration::from_secs_f64(seconds);
    while tokio::time::Instant::now() < end {
        if let Some(reading) = meters.read().filter(|r| r.running) {
            input.push(reading.input);
            output.push(reading.output);
            latency = Some((f64::from(reading.latency_ms) * 10.0).round() / 10.0);
        }
        tokio::time::sleep(EVERY).await;
    }
    Ok(json!({
        "seconds": seconds, "readings": input.len(), "delayMs": latency,
        "microphone": summary(input), "afterEffects": summary(output),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use micchain_core::passthrough::PassthroughStats;
    use micchain_engine::{meters::MeterMemory, pipe::PipeSecurity};

    #[test]
    fn reads_what_the_engine_writes() {
        let mut memory = MeterMemory::create(&PipeSecurity::current_user_only().unwrap()).unwrap();
        let meters = Meters::open(&memory.descriptor().name).unwrap();
        assert!(!meters.read().unwrap().running);
        memory.publish(Some(&PassthroughStats {
            capture_frames: 1,
            render_frames: 1,
            capture_glitches: 0,
            dropped_frames: 0,
            underruns: 0,
            underrun_frames: 0,
            buffered_frames: 0,
            render_padding_frames: 0,
            input_peak: 0.5,
            output_peak: 0.25,
            latency_ms: 12.5,
            latency_measured: false,
            input_ms: 0.0,
            output_ms: 0.0,
            cable_measured: false,
            cable_heard: 0,
            cable_missed: 0,
            chain_updates: 0,
        }));
        let reading = meters.read().unwrap();
        assert_eq!((reading.input, reading.output), (0.5, 0.25));
        assert_eq!((reading.latency_ms, reading.running), (12.5, true));
        assert!(Meters::open("Local\\something-else").is_err());
    }

    #[test]
    fn a_summary_is_in_decibels() {
        let out = summary(vec![0.1, 1.0, 0.1, 0.0]);
        assert_eq!(out["peakDbfs"], json!(0.0));
        assert_eq!(out["typicalPeakDbfs"], json!(-20.0));
        assert_eq!(
            (&out["quietestDbfs"], &out["atFullScale"]),
            (&Value::Null, &json!(true))
        );
        assert_eq!(summary(vec![])["peakDbfs"], Value::Null);
    }
}
