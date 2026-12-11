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
    // Voice-aware gates: one with its own voice check before the suppressor,
    // one that hears the suppressor's after it.
    let mut config = config;
    let voice_gate = EffectConfig {
        kind: EffectKind::Gate,
        voice_aware: true,
        ..Default::default()
    };
    config.effects.insert(0, voice_gate.clone());
    config.effects.insert(7, voice_gate);
    let prepared = config.prepare(48_000).unwrap();
    // Noise suppression in inline mode, to switch to and from.
    let mut inline = config.clone();
    for effect in &mut inline.effects {
        effect.inline = effect.kind == EffectKind::NoiseSuppression;
    }
    let inline = inline.prepare(48_000).unwrap();
    let mut processor = ChainProcessor::new(prepared.clone(), 48_000);
    // A prepared chain is boxed, so its copies are made here, before tracking.
    // Pairs of each mode: same-layout swaps and mode switches.
    let mut swaps: Vec<_> = (0..100)
        .map(|index| {
            if index % 4 < 2 {
                prepared.clone()
            } else {
                inline.clone()
            }
        })
        .collect();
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

#[test]
fn a_sound_check_records_and_plays_back_without_allocating() {
    use micchain_core::mix::{Bus, Seat};
    use micchain_core::sound_check::Phase;

    let bus = Bus::get();
    let mut seat = Seat::new(48_000);
    // The control side allocates the whole take here.
    bus.start_check(1.0).unwrap();
    let block = [0.25f32; 960];
    let mut out = [0.0f32; 960];
    let mut run = |seat: &mut Seat| {
        TRACK.with(|track| track.set(true));
        for _ in 0..110 {
            seat.record(&block);
            seat.check_playback(&mut out);
        }
        TRACK.with(|track| track.set(false));
    };
    run(&mut seat);
    assert_eq!(bus.check().phase, Phase::Recorded);
    bus.play_check().unwrap();
    run(&mut seat);
    assert_eq!(bus.check().phase, Phase::Done);
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), 0);
    drop(seat);
}

#[test]
fn every_mix_is_made_without_allocating() {
    use micchain_core::mix::{Bus, MAX_MIXES, MixLevels, MixOut, SECOND_INPUT, Seat};

    let bus: &'static Bus = Box::leak(Box::new(Bus::new()));
    let mut seat = Seat::on(bus, 48_000);
    // Everything the audio thread will use is made here, on the control side.
    let second = bus.add_channel(SECOND_INPUT, MixLevels::BOTH).unwrap();
    let (mut app, _) = bus.attach(7, 48_000).unwrap();
    for slot in 0..MAX_MIXES {
        bus.set_mic_send(slot, 1.0);
        second.set_send(slot, 0.5);
    }
    let sound = vec![0.25f32; 48_000 * 2];
    // Longer than a piece, so it is mixed in several.
    let mut block = vec![0.25f32; 2_048 * 2];
    let mut heard = 0.0f32;
    TRACK.with(|track| track.set(true));
    for round in 0..50 {
        app.push(&sound[..block.len()]);
        // Faders move while it runs: each is a store, and ramps.
        bus.set_mic_send(round % MAX_MIXES, (round % 3) as f32 / 2.0);
        seat.mix_all(&mut block, None, (1 << MAX_MIXES) - 1, |which, piece, _| {
            if let MixOut::Extra(_) = which {
                heard = heard.max(piece[0]);
            }
        });
    }
    TRACK.with(|track| track.set(false));
    assert!(heard > 0.0);
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), 0);
    bus.detach(7);
}
