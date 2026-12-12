//! High quality noise suppression with its model on the service thread, in
//! real time.
//!
//! This is the only test in its binary, and cargo runs test binaries one at a
//! time. Whether the service keeps up depends on the CPU it gets, and beside
//! the crate's other tests (some of which use the same service thread) a small
//! machine fell behind now and then. The thread that stands in for the device
//! runs as "Pro Audio", as the engine's audio threads do.

use micchain_core::denoise::{Suppressor, high_quality_delay_samples};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    AVRT_PRIORITY_CRITICAL, AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
    AvSetMmThreadPriority,
};
use windows::core::w;

#[path = "../src/denoise/test_signals.rs"]
mod signals;
use signals::{lag, rms, syllables, white_noise};

/// Registers the calling thread as the engine registers its audio threads.
struct ProAudio(HANDLE);

impl ProAudio {
    fn enter() -> Option<Self> {
        let mut task = 0u32;
        // SAFETY: plain registration of the current thread. Failure only means
        // the thread keeps normal priority.
        unsafe {
            let handle = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task).ok()?;
            let _ = AvSetMmThreadPriority(handle, AVRT_PRIORITY_CRITICAL);
            Some(Self(handle))
        }
    }
}

impl Drop for ProAudio {
    fn drop(&mut self) {
        // SAFETY: handle returned by AvSetMmThreadCharacteristicsW on this thread.
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}

/// High quality mode fed in real time: syllables, then white noise. Returns
/// the output, the input and how often the service fell behind once the
/// model played.
fn high_quality_run(seconds: usize) -> (Vec<f64>, Vec<f64>, u32) {
    let rate = 48_000u32;
    let mut input = syllables(seconds, 0.3);
    input.extend(white_noise(input.len(), 3).iter().map(|v| v * 0.01));
    let mut suppressor = Suppressor::new(rate);
    suppressor.set_range_db(-100.0);
    suppressor.prepare_high_quality();
    suppressor.set_high_quality(true);

    let _priority = ProAudio::enter();

    // Hiss until the model plays, then the test signal; every 10 ms block
    // takes 10 ms, as on a device.
    let started = std::time::Instant::now();
    let block = 480;
    let warm: Vec<f64> = white_noise(block, 5).iter().map(|v| v * 0.01).collect();
    let mut clock = std::time::Instant::now();
    let pace = |clock: &mut std::time::Instant| {
        *clock += std::time::Duration::from_millis(10);
        if let Some(wait) = clock.checked_duration_since(std::time::Instant::now()) {
            std::thread::sleep(wait);
        }
    };
    while !suppressor.high_quality_path().unwrap().model_playing() {
        assert!(started.elapsed().as_secs() < 120, "the model never played");
        let (mut left, mut right) = (warm.clone(), warm.clone());
        suppressor.process(&mut left, &mut right);
        pace(&mut clock);
    }
    let before = suppressor.high_quality_path().unwrap().fell_behind();
    let (mut left, mut right) = (input.clone(), input.clone());
    for (l, r) in left.chunks_mut(block).zip(right.chunks_mut(block)) {
        suppressor.process(l, r);
        pace(&mut clock);
    }
    assert_eq!(left, right, "a mono input stays mono");
    let path = suppressor.high_quality_path().unwrap();
    assert!(!path.failed());
    (left, input, path.fell_behind() - before)
}

#[test]
fn high_quality_mode_plays_the_model_on_time_and_removes_hiss() {
    let rate = 48_000usize;
    let seconds = 3;
    let (output, input, fell_behind) = high_quality_run(seconds);
    let delay = high_quality_delay_samples(48_000) as usize;
    // A debug build runs the model about ten times slower.
    if !cfg!(debug_assertions) {
        assert_eq!(fell_behind, 0, "the service kept up");
    }
    // The voice comes out exactly the reported delay later.
    let voice = &input[..seconds * rate];
    let found = lag(voice, &output, rate..voice.len() - 2 * delay, 2 * delay);
    assert_eq!(found, delay, "{found} samples, not {delay}");
    // The model removes steady hiss: 34 dB here, where inline RNNoise
    // takes 27 dB off a recorded voice's pauses.
    let hiss = (seconds + 1) * rate..input.len() - delay;
    let removed = 20.0 * (rms(&input[hiss.clone()]) / rms(&output[hiss.start + delay..])).log10();
    eprintln!("high quality: hiss {removed:.1} dB down, {fell_behind} fall-behinds");
    assert!(removed > 30.0, "hiss: {removed:.1} dB");
}
