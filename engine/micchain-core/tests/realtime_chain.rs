use micchain_core::chain::{ChainConfig, ChainProcessor, EffectConfig, EffectKind};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Allocator;
thread_local! { static TRACK:Cell<bool>=const { Cell::new(false) }; }
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
// SAFETY: delegates every allocation/deallocation to System unchanged. The test
// records allocations only on the DSP test thread, excluding the test harness.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACK.try_with(Cell::get).unwrap_or(false) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

#[test]
fn live_processing_and_swaps_do_not_allocate() {
    let config = ChainConfig {
        bypassed: false,
        effects: [
            EffectKind::Gain,
            EffectKind::HighPass,
            EffectKind::Equalizer,
            EffectKind::Gate,
            EffectKind::Compressor,
            EffectKind::NoiseSuppression,
            EffectKind::Limiter,
        ]
        .map(|kind| EffectConfig {
            kind,
            ..Default::default()
        })
        .to_vec(),
    };
    let prepared = config.prepare(48_000).unwrap();
    let mut processor = ChainProcessor::new(prepared.clone(), 48_000);
    // A prepared chain is boxed, so its copies are made here, before tracking.
    let mut swaps: Vec<_> = (0..100).map(|_| prepared.clone()).collect();
    // Noise, so the suppressor's analysis, filter design and fades all run.
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let noise: Vec<f32> = (0..960 * 100)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / (1u64 << 24) as f32 * 0.2 - 0.1
        })
        .collect();
    let mut block = [0.25; 960];
    let mut resampler = micchain_core::resample::DriftResampler::new();
    let input = [0.25; 1024];
    TRACK.with(|track| track.set(true));
    for chunk in noise.as_chunks::<960>().0 {
        processor.replace(swaps.pop().unwrap());
        block.copy_from_slice(chunk);
        processor.process(&mut block);
        resampler.process(&input, &mut block);
    }
    TRACK.with(|track| track.set(false));
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), 0);
}
