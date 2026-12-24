use micchain_core::chain::{ChainConfig, ChainProcessor, EffectConfig, EffectKind, MonitorTap};
use micchain_core::tune::TuneConfig;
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
fn both_versions_of_tune_run_and_switch_without_allocating() {
    let config = |two_versions| ChainConfig {
        bypassed: false,
        effects: vec![
            EffectConfig {
                kind: EffectKind::Gate,
                ..Default::default()
            },
            EffectConfig {
                kind: EffectKind::Tune,
                tune: Some(TuneConfig {
                    two_versions,
                    ..Default::default()
                }),
                ..Default::default()
            },
            EffectConfig {
                kind: EffectKind::Compressor,
                ..Default::default()
            },
        ],
    };
    let mut swaps: Vec<_> = (0..200)
        .map(|index| config(index % 4 < 2).prepare(48_000).unwrap())
        .collect();
    let (retired, _kept) = rtrb::RingBuffer::new(1_000);
    let mut processor = ChainProcessor::new(config(false).prepare(48_000).unwrap(), 48_000)
        .with_scope(micchain_core::eq_scope::MIC)
        .with_retired(retired);
    let (mut block, mut early) = ([0.0f32; 512], [0.0f32; 512]);
    let mut time = 0;
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    TRACK.with(|track| track.set(true));
    while let Some(next) = swaps.pop() {
        processor.replace(next);
        for frame in block.as_chunks_mut::<2>().0 {
            *frame = [(time as f32 * 0.03).sin() * 0.2; 2];
            time += 1;
        }
        processor.process_with_monitor(&mut block, Some(MonitorTap::FullChain), &mut early);
    }
    TRACK.with(|track| track.set(false));
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), before);
    // As loud as the same sound gets without Tune.
    let mut plain = config(true);
    plain.effects[1].enabled = false;
    let mut plain = ChainProcessor::new(plain.prepare(48_000).unwrap(), 48_000);
    let mut same = [0.0f32; 512];
    let loudest = |block: &[f32]| block.iter().fold(0.0f32, |most, v| most.max(v.abs()));
    for start in 0..200 {
        for (index, frame) in same.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *frame = [((start * 256 + index) as f32 * 0.03).sin() * 0.2; 2];
        }
        plain.process(&mut same);
    }
    let (heard, sent, same) = (loudest(&early), loudest(&block), loudest(&same));
    eprintln!("heard {heard}, sent {sent}, without Tune {same}");
    assert!(heard > same * 0.7, "the user hears it: {heard} of {same}");
}

#[test]
fn the_vocal_effects_do_not_allocate() {
    use micchain_core::character::Character;
    let effect = |kind, parallel| EffectConfig {
        kind,
        parallel,
        mix: 40.0,
        ..Default::default()
    };
    let one = ChainConfig {
        bypassed: false,
        effects: vec![
            EffectConfig {
                character: Character::Smooth,
                ..effect(EffectKind::Compressor, false)
            },
            effect(EffectKind::Saturation, false),
            effect(EffectKind::Doubler, false),
            effect(EffectKind::Delay, true),
            effect(EffectKind::Reverb, true),
            effect(EffectKind::Limiter, false),
        ],
    };
    // Values that glide, another style, another order, and one less.
    let mut two = one.clone();
    two.effects[4].reverb = Some(micchain_core::space::ReverbConfig {
        style: micchain_core::space::ReverbStyle::Hall,
        size: 90.0,
        pre_delay_ms: 80.0,
        ..Default::default()
    });
    let mut three = two.clone();
    three.effects.swap(2, 4);
    let mut four = one.clone();
    four.effects.remove(3);
    let prepared = [one, two, three, four].map(|c| c.prepare(48_000).unwrap());
    let mut processor = ChainProcessor::new(prepared[0].clone(), 48_000);
    let mut swaps: Vec<_> = (0..200).map(|i| prepared[i % 4].clone()).collect();
    let mut block = [0.0f32; 960];
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    TRACK.with(|track| track.set(true));
    for index in 0..200 {
        for (at, sample) in block.iter_mut().enumerate() {
            *sample = ((index * 960 + at) as f32 * 0.013).sin() * 0.2;
        }
        // Without a return queue the replaced chain is freed here, which only
        // counts allocations.
        processor.replace(swaps.pop().unwrap());
        processor.process(&mut block);
    }
    TRACK.with(|track| track.set(false));
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), before);
}

#[test]
fn high_quality_noise_suppression_hands_audio_over_without_allocating() {
    let config = ChainConfig {
        bypassed: false,
        effects: vec![EffectConfig {
            kind: EffectKind::NoiseSuppression,
            high_quality: true,
            ..Default::default()
        }],
    };
    let mut processor = ChainProcessor::new(config.prepare(48_000).unwrap(), 48_000);
    // Range edits keep the running path; their fresh ones are made here.
    let mut edits: Vec<_> = (0..20)
        .map(|index| {
            let mut edit = config.clone();
            edit.effects[0].range_db = if index % 2 == 0 { -24.0 } else { -100.0 };
            edit.prepare(48_000).unwrap()
        })
        .collect();
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1u64 << 24) as f32 * 0.2 - 0.1
    };
    // In real time, until the model has played for a second: the service
    // thread loads it and allocates, the audio thread doesn't.
    let started = std::time::Instant::now();
    let mut clock = std::time::Instant::now();
    let mut played = 0;
    let mut block = [0.0f32; 960];
    for index in 0.. {
        assert!(started.elapsed().as_secs() < 120, "the model never played");
        if index % 50 == 25
            && let Some(edit) = edits.pop()
        {
            TRACK.with(|track| track.set(true));
            processor.replace(edit);
            TRACK.with(|track| track.set(false));
        }
        block.fill_with(&mut noise);
        TRACK.with(|track| track.set(true));
        processor.process(&mut block);
        let playing = processor
            .high_quality_path()
            .is_some_and(|path| path.model_playing());
        TRACK.with(|track| track.set(false));
        if playing {
            played += 1;
            if played == 100 {
                break;
            }
        }
        clock += std::time::Duration::from_millis(10);
        if let Some(wait) = clock.checked_duration_since(std::time::Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    assert!(block.iter().all(|v| v.is_finite()));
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
