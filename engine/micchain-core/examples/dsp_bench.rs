use micchain_core::analysis::analysis;
use micchain_core::chain::{
    ChainConfig, ChainProcessor, EffectConfig, EffectKind, EqBand, EqShape,
};
use micchain_core::dsp::{InputChannels, from_stereo, to_stereo};
use micchain_core::pcm::SampleFormat;
use micchain_core::resample::{DriftResampler, TAPS};
use std::hint::black_box;
use std::time::Instant;

fn bench(name: &str, iters: usize, mut f: impl FnMut()) {
    // Warmup
    for _ in 0..(iters / 10).max(5) {
        f();
    }
    let start = Instant::now();
    for _ in 0..iters {
        f();
    }
    let elapsed = start.elapsed();
    let ns_per_iter = elapsed.as_nanos() as f64 / iters as f64;
    let us_per_iter = ns_per_iter / 1000.0;
    println!("{name:<48} {us_per_iter:>10.3} us/iter ({ns_per_iter:>10.1} ns)");
}

fn make_signal(frames: usize, amp: f32) -> Vec<f32> {
    (0..frames)
        .flat_map(|i| {
            let t = i as f32 / 48_000.0;
            let l = ((t * 440.0 * std::f32::consts::TAU).sin()
                + 0.4 * (t * 1850.0 * std::f32::consts::TAU).sin()
                + 0.2 * (t * 6200.0 * std::f32::consts::TAU).sin())
                * amp;
            let r = ((t * 443.0 * std::f32::consts::TAU).sin()
                + 0.4 * (t * 1855.0 * std::f32::consts::TAU).sin()
                + 0.2 * (t * 6190.0 * std::f32::consts::TAU).sin())
                * amp;
            [l, r]
        })
        .collect()
}

fn vocal_chain(dynamic_eq: bool) -> ChainConfig {
    let mut bands = vec![
        EqBand {
            shape: EqShape::LowCut,
            enabled: true,
            frequency_hz: 80.0,
            slope_db: 24.0,
            q: 0.707,
            ..Default::default()
        },
        EqBand {
            shape: EqShape::LowShelf,
            enabled: true,
            frequency_hz: 120.0,
            gain_db: 2.0,
            q: 0.707,
            ..Default::default()
        },
        EqBand {
            shape: EqShape::Bell,
            enabled: true,
            frequency_hz: 250.0,
            gain_db: -3.0,
            q: 2.2,
            ..Default::default()
        },
        EqBand {
            shape: EqShape::Bell,
            enabled: true,
            frequency_hz: 900.0,
            gain_db: 1.5,
            q: 1.4,
            ..Default::default()
        },
        EqBand {
            shape: EqShape::Bell,
            enabled: true,
            frequency_hz: 2800.0,
            gain_db: 3.0,
            q: 1.8,
            ..Default::default()
        },
        EqBand {
            shape: EqShape::Bell,
            enabled: true,
            frequency_hz: 6200.0,
            gain_db: -2.5,
            q: 4.5,
            ..Default::default()
        },
        EqBand {
            shape: EqShape::HighShelf,
            enabled: true,
            frequency_hz: 10000.0,
            gain_db: 2.5,
            q: 0.707,
            ..Default::default()
        },
        EqBand {
            shape: EqShape::HighCut,
            enabled: true,
            frequency_hz: 16000.0,
            slope_db: 18.0,
            q: 0.707,
            ..Default::default()
        },
    ];
    if dynamic_eq {
        for idx in [1, 2, 4, 5] {
            bands[idx].range_db = -6.0;
            bands[idx].threshold_db = -30.0;
        }
    }
    ChainConfig {
        bypassed: false,
        effects: vec![
            EffectConfig {
                kind: EffectKind::HighPass,
                enabled: true,
                frequency_hz: 75.0,
                slope_db: 24.0,
                q: 0.707,
                ..Default::default()
            },
            EffectConfig {
                kind: EffectKind::Equalizer,
                enabled: true,
                bands: Some(bands),
                ..Default::default()
            },
            EffectConfig {
                kind: EffectKind::Gate,
                enabled: true,
                threshold_db: -42.0,
                range_db: -40.0,
                hold_ms: 40.0,
                ..Default::default()
            },
            EffectConfig {
                kind: EffectKind::Compressor,
                enabled: true,
                threshold_db: -20.0,
                ratio: 4.0,
                knee_db: 6.0,
                gain_db: 4.0,
                mix: 85.0,
                ..Default::default()
            },
            EffectConfig {
                kind: EffectKind::Limiter,
                enabled: true,
                ceiling_db: -1.0,
                gain_db: 3.0,
                ..Default::default()
            },
        ],
    }
}

fn main() {
    const RATE: u32 = 48_000;
    const FRAMES: usize = 480; // 10 ms block
    let loud_src = make_signal(FRAMES, 0.35);
    let quiet_src = make_signal(FRAMES, 0.005);
    let mut buf = vec![0.0f32; FRAMES * 2];

    println!("=== MicChain Rust Core Benchmarks (480 frames = 10ms @ 48 kHz) ===");

    // 1. Full vocal chain (static EQ)
    let cfg_static = vocal_chain(false);
    let mut proc_static = ChainProcessor::new(cfg_static.prepare(RATE).unwrap(), RATE);
    bench("chain_full_vocal_static_480f", 5000, || {
        buf.copy_from_slice(&loud_src);
        proc_static.process(black_box(&mut buf));
    });

    // 2. Full vocal chain (4 dynamic EQ bands modulating)
    let cfg_dyn = vocal_chain(true);
    let mut proc_dyn = ChainProcessor::new(cfg_dyn.prepare(RATE).unwrap(), RATE);
    let mut dyn_toggle = false;
    bench("chain_full_vocal_dynamic_eq_480f", 3000, || {
        dyn_toggle = !dyn_toggle;
        let src = if dyn_toggle { &loud_src } else { &quiet_src };
        buf.copy_from_slice(src);
        proc_dyn.process(black_box(&mut buf));
    });

    // 2b. Noise suppression on a mono mic (noise plus a tone, so the filter
    // keeps being rebuilt), at 48 and 96 kHz. 10 ms blocks; at 96 kHz a
    // block is 960 frames.
    for rate in [48_000u32, 96_000] {
        let frames = rate as usize / 100;
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let source: Vec<f32> = (0..frames * 200)
            .flat_map(|i| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let noise = (state >> 40) as f32 / (1u64 << 24) as f32 * 0.02 - 0.01;
                let tone = 0.1
                    * (i as f32 * 220.0 / rate as f32 * std::f32::consts::TAU).sin()
                    * if (i / (rate as usize / 4)).is_multiple_of(2) {
                        1.0
                    } else {
                        0.0
                    };
                let sample = noise + tone;
                [sample, sample]
            })
            .collect();
        // Zero delay (the default), then inline mode.
        for (inline, name) in [(false, ""), (true, "_inline")] {
            let cfg_ns = ChainConfig {
                bypassed: false,
                effects: vec![EffectConfig {
                    kind: EffectKind::NoiseSuppression,
                    inline,
                    ..Default::default()
                }],
            };
            let mut proc_ns = ChainProcessor::new(cfg_ns.prepare(rate).unwrap(), rate);
            let mut block = vec![0.0f32; frames * 2];
            let mut offset = 0;
            bench(
                &format!("stage_noise_suppression{name}_10ms_{}k", rate / 1000),
                2000,
                || {
                    block.copy_from_slice(&source[offset..offset + frames * 2]);
                    offset = (offset + frames * 2) % source.len();
                    proc_ns.process(black_box(&mut block));
                },
            );
        }
    }

    // 2b'. High quality noise suppression. The audio thread's share (inline
    // RNNoise, the delay and the handover) runs on a copy without the
    // service, so only that is timed. The model's share runs on the service
    // thread: timed through the same stream, per 10 ms of audio, at 48 kHz
    // and at 44.1 kHz (with the conversions to and from 48 kHz).
    {
        let rate = 48_000u32;
        let frames = 480;
        let cfg_hq = ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                kind: EffectKind::NoiseSuppression,
                high_quality: true,
                ..Default::default()
            }],
        };
        let mut proc_hq = ChainProcessor::new(cfg_hq.prepare(rate).unwrap().clone(), rate);
        let mut block = make_signal(frames, 0.1);
        bench(
            "stage_noise_suppression_high_quality_audio_thread_10ms_48k",
            2000,
            || {
                proc_hq.process(black_box(&mut block));
            },
        );
        let started = Instant::now();
        let model = micchain_core::denoise::deep::load_model().expect("the model loads");
        println!(
            "{:<48} {:>10.1} ms",
            "deepfilternet_model_load",
            started.elapsed().as_secs_f64() * 1000.0
        );
        for rate in [48_000u32, 44_100] {
            let frames = rate as usize / 100;
            let mut stream = micchain_core::denoise::deep::Stream::new(model.clone(), rate);
            let mut state = 0x2545_F491_4F6C_DD1Du64;
            let source: Vec<f32> = (0..frames * 100)
                .map(|i| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let noise = (state >> 40) as f32 / (1u64 << 24) as f32 * 0.02 - 0.01;
                    noise + 0.1 * (i as f32 * 220.0 / rate as f32 * std::f32::consts::TAU).sin()
                })
                .collect();
            let mut offset = 0;
            bench(
                &format!("deepfilternet_service_10ms_{:.1}k", rate as f32 / 1000.0),
                1000,
                || {
                    stream
                        .incoming
                        .extend_from_slice(&source[offset..offset + frames]);
                    offset = (offset + frames) % source.len();
                    stream.run();
                    black_box(&stream.outgoing);
                    stream.outgoing.clear();
                },
            );
        }
    }

    // 2c. A voice-aware gate with no noise suppression before it: it runs
    // its own copy of RNNoise's analysis.
    for voice_aware in [false, true] {
        let cfg_gate = ChainConfig {
            bypassed: false,
            effects: vec![EffectConfig {
                voice_aware,
                ..cfg_static.effects[2].clone()
            }],
        };
        let mut proc_gate = ChainProcessor::new(cfg_gate.prepare(RATE).unwrap(), RATE);
        bench(
            if voice_aware {
                "stage_gate_voice_aware_own_check_480f"
            } else {
                "stage_gate_480f"
            },
            5000,
            || {
                buf.copy_from_slice(&loud_src);
                proc_gate.process(black_box(&mut buf));
            },
        );
    }

    // 3. 8-band static EQ alone
    let cfg_eq = ChainConfig {
        bypassed: false,
        effects: vec![cfg_static.effects[1].clone()],
    };
    let mut proc_eq = ChainProcessor::new(cfg_eq.prepare(RATE).unwrap(), RATE);
    bench("stage_eq_8band_static_480f", 10000, || {
        buf.copy_from_slice(&loud_src);
        proc_eq.process(black_box(&mut buf));
    });

    // 4. 8-band dynamic EQ alone (actively moving)
    let cfg_eq_dyn = ChainConfig {
        bypassed: false,
        effects: vec![cfg_dyn.effects[1].clone()],
    };
    let mut proc_eq_dyn = ChainProcessor::new(cfg_eq_dyn.prepare(RATE).unwrap(), RATE);
    bench("stage_eq_8band_dynamic_480f", 5000, || {
        dyn_toggle = !dyn_toggle;
        let src = if dyn_toggle { &loud_src } else { &quiet_src };
        buf.copy_from_slice(src);
        proc_eq_dyn.process(black_box(&mut buf));
    });

    // 5. Compressor below threshold (idle/quiet)
    let cfg_comp = ChainConfig {
        bypassed: false,
        effects: vec![EffectConfig {
            kind: EffectKind::Compressor,
            enabled: true,
            threshold_db: -18.0,
            ratio: 4.0,
            knee_db: 6.0,
            gain_db: 3.0,
            mix: 100.0,
            ..Default::default()
        }],
    };
    let mut proc_comp_quiet = ChainProcessor::new(cfg_comp.prepare(RATE).unwrap(), RATE);
    bench("stage_compressor_below_thresh_480f", 10000, || {
        buf.copy_from_slice(&quiet_src);
        proc_comp_quiet.process(black_box(&mut buf));
    });

    // 6. Compressor above threshold (compressing)
    let mut proc_comp_loud = ChainProcessor::new(cfg_comp.prepare(RATE).unwrap(), RATE);
    bench("stage_compressor_compressing_480f", 10000, || {
        buf.copy_from_slice(&loud_src);
        proc_comp_loud.process(black_box(&mut buf));
    });

    // 7. Gate + Limiter
    let cfg_gl = ChainConfig {
        bypassed: false,
        effects: vec![
            EffectConfig {
                kind: EffectKind::Gate,
                enabled: true,
                threshold_db: -42.0,
                ..Default::default()
            },
            EffectConfig {
                kind: EffectKind::Limiter,
                enabled: true,
                ceiling_db: -1.0,
                gain_db: 2.0,
                ..Default::default()
            },
        ],
    };
    let mut proc_gl = ChainProcessor::new(cfg_gl.prepare(RATE).unwrap(), RATE);
    bench("stage_gate_and_limiter_480f", 10000, || {
        buf.copy_from_slice(&loud_src);
        proc_gl.process(black_box(&mut buf));
    });

    // 8. ChainConfig::prepare
    bench("chain_prepare_full_vocal", 5000, || {
        black_box(cfg_dyn.prepare(RATE).unwrap());
    });

    // 9. DriftResampler::new & process
    bench("resampler_new", 200, || {
        black_box(DriftResampler::new());
    });
    let mut resampler = DriftResampler::new();
    resampler.set_ratio(1.00037);
    let resample_in = make_signal(FRAMES + TAPS + 16, 0.3);
    let mut resample_out = vec![0.0f32; FRAMES * 2];
    bench("resampler_process_drift_480f", 10000, || {
        black_box(resampler.process(black_box(&resample_in), black_box(&mut resample_out)));
    });

    let mut resampler_unity = DriftResampler::new();
    bench("resampler_process_unity_480f", 10000, || {
        black_box(resampler_unity.process(black_box(&resample_in), black_box(&mut resample_out)));
    });

    // 10. Analyzer::update (4096-pt pre + post FFT)
    let (tap, mut analyzer) = analysis(RATE);
    let mut tap_proc = ChainProcessor::new(
        ChainConfig {
            bypassed: true,
            effects: vec![],
        }
        .prepare(RATE)
        .unwrap(),
        RATE,
    )
    .with_analysis(tap);
    let block_1600 = make_signal(1600, 0.3);
    let mut tap_buf = block_1600.clone();
    bench("analyzer_update_pre_post_4096fft", 1000, || {
        tap_buf.copy_from_slice(&block_1600);
        tap_proc.process(&mut tap_buf);
        black_box(analyzer.update());
    });

    // 11. dsp::to_stereo & from_stereo
    let mut out_stereo = vec![0.0f32; FRAMES * 2];
    bench("dsp_to_stereo_2ch_480f", 50000, || {
        black_box(to_stereo(
            black_box(&loud_src),
            2,
            InputChannels::Stereo,
            black_box(&mut out_stereo),
        ));
    });
    bench("dsp_from_stereo_2ch_ramp_480f", 50000, || {
        black_box(from_stereo(
            black_box(&loud_src),
            black_box(&mut out_stereo),
            2,
            0.8,
            1.0,
        ));
    });

    // 12. pcm Float32 & Int24 read/write
    let mut raw_f32 = vec![0u8; FRAMES * 2 * 4];
    let mut raw_i24 = vec![0u8; FRAMES * 2 * 3];
    bench("pcm_f32_write_and_read_480f", 50000, || {
        SampleFormat::Float32.write(black_box(&loud_src), black_box(&mut raw_f32));
        SampleFormat::Float32.read(black_box(&raw_f32), black_box(&mut out_stereo));
    });
    bench("pcm_i24_write_and_read_480f", 20000, || {
        SampleFormat::Int24.write(black_box(&loud_src), black_box(&mut raw_i24));
        SampleFormat::Int24.read(black_box(&raw_i24), black_box(&mut out_stereo));
    });
}
