//! Measures the delay to a virtual cable from the outside: it records the
//! cable's recording side, as Discord or OBS would, and finds yap's own output
//! in it. The delay is the time from a sample being captured to the cable
//! stamping it on its recording side, by both devices' timestamps.
//!
//! The render thread hands over a mono copy of what it plays and, per block,
//! when its first frame was captured. This thread does the rest, away from the
//! audio. It needs sound: silence or a muted output leaves the last result.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::HSTRING;

use crate::com::ComApartment;

/// Rate both sides are compared at. Voice has little above 6 kHz.
const ANALYSIS_RATE: f64 = 12_000.0;
/// Length of the piece of output looked for, in seconds.
const WINDOW: f64 = 0.06;
/// Longest delay looked for, in seconds.
const LONGEST: f64 = 0.3;
/// How old the piece of output is when it is looked for, so it has surely
/// reached the recording side.
const AGE: f64 = 0.8;
/// History kept on both sides, in seconds.
const HISTORY: f64 = 3.0;
/// Below this normalized correlation a match is taken for noise.
const CONFIDENT: f64 = 0.6;
/// Below this RMS the output is silence, as far as matching goes.
const QUIET: f64 = 1e-4;
/// Results whose median is published.
const KEPT: usize = 5;

/// One block of the output: where it starts among all frames handed over,
/// how long it is, and when its first frame was captured (QPC seconds).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Block {
    index: u64,
    frames: u32,
    captured: Option<f64>,
}

/// A block's start and capture time, kept while its samples are.
#[derive(Debug, Clone, Copy)]
struct Mark {
    index: u64,
    captured: f64,
}

/// The render thread's end. Never blocks. A block that does not fit is left
/// out whole, and the meter sees the gap from the next block's index.
pub(crate) struct MeterFeed {
    samples: Producer<f32>,
    blocks: Producer<Block>,
    pushed: u64,
}

pub(crate) struct MeterReader {
    samples: Consumer<f32>,
    blocks: Consumer<Block>,
}

pub(crate) fn meter_feed(rate: u32) -> (MeterFeed, MeterReader) {
    let (samples, sample_reader) = RingBuffer::new(rate as usize);
    let (blocks, block_reader) = RingBuffer::new(4096);
    (
        MeterFeed {
            samples,
            blocks,
            pushed: 0,
        },
        MeterReader {
            samples: sample_reader,
            blocks: block_reader,
        },
    )
}

impl MeterFeed {
    /// Hands over a block of stereo output whose first frame was captured at
    /// `captured` (seconds), if known. The meter gets what the cable gets: a
    /// `muted` block is handed over as silence, so it is never judged. The
    /// sound itself would be missed on the recording side every time.
    pub(crate) fn push(&mut self, stereo: &[f32], captured: Option<f64>, muted: bool) {
        let frames = stereo.len() / 2;
        let index = self.pushed;
        self.pushed += frames as u64;
        if frames == 0 || self.blocks.is_full() {
            return;
        }
        let Ok(mut chunk) = self.samples.write_chunk_uninit(frames) else {
            return;
        };
        let (first, second) = chunk.as_mut_slices();
        for (slot, frame) in first
            .iter_mut()
            .chain(second.iter_mut())
            .zip(stereo.as_chunks::<2>().0)
        {
            slot.write(if muted {
                0.0
            } else {
                0.5 * (frame[0] + frame[1])
            });
        }
        // SAFETY: every slot of the chunk was written above.
        unsafe { chunk.commit_all() };
        // Its samples are in, so the reader always finds them.
        let _ = self.blocks.push(Block {
            index,
            frames: frames as u32,
            captured,
        });
    }
}

impl MeterReader {
    /// Moves what arrived into `output`, starting over after a gap.
    fn take(&mut self, output: &mut History, marks: &mut VecDeque<Mark>) {
        while let Ok(block) = self.blocks.pop() {
            if block.index != output.end() {
                output.samples.clear();
                output.first = block.index;
                marks.clear();
            }
            let Ok(chunk) = self.samples.read_chunk(block.frames as usize) else {
                return; // Cannot happen: samples go in before their block.
            };
            let (first, second) = chunk.as_slices();
            output.samples.extend(first.iter().chain(second));
            chunk.commit_all();
            if let Some(captured) = block.captured {
                marks.push_back(Mark {
                    index: block.index,
                    captured,
                });
            }
        }
    }
}
#[cfg(test)]
impl MeterReader {
    /// Every sample handed over so far.
    pub(crate) fn drain(&mut self) -> Vec<f32> {
        let (mut output, mut marks) = (History::new(), VecDeque::new());
        self.take(&mut output, &mut marks);
        output.samples.into()
    }
}

/// Samples with the index of the first one, trimmed to a length.
struct History {
    first: u64,
    samples: VecDeque<f32>,
}

impl History {
    fn new() -> Self {
        Self {
            first: 0,
            samples: VecDeque::new(),
        }
    }

    fn end(&self) -> u64 {
        self.first + self.samples.len() as u64
    }

    fn trim(&mut self, keep: usize) {
        while self.samples.len() > keep {
            self.samples.pop_front();
            self.first += 1;
        }
    }

    /// The signal at a fractional index, averaged over `span` samples to keep
    /// what is above the analysis rate out. `None` outside the history.
    fn at(&self, index: f64, span: usize) -> Option<f64> {
        let start = index - span as f64 / 2.0;
        if start < self.first as f64 || start + span as f64 + 1.0 >= self.end() as f64 {
            return None;
        }
        let base = (start.floor() as u64 - self.first) as usize;
        let part = start - start.floor();
        let mut sum = 0.0;
        for k in 0..span {
            let a = f64::from(self.samples[base + k]);
            let b = f64::from(self.samples[base + k + 1]);
            sum += a + (b - a) * part;
        }
        Some(sum / span as f64)
    }
}

/// Least-squares line through `(index, seconds)` stamps: `(seconds at index 0, seconds per sample)`.
fn clock_line(stamps: &VecDeque<(f64, f64)>) -> Option<(f64, f64)> {
    if stamps.len() < 8 {
        return None;
    }
    let n = stamps.len() as f64;
    let (mx, my) = stamps
        .iter()
        .fold((0.0, 0.0), |(x, y), s| (x + s.0 / n, y + s.1 / n));
    let (mut xy, mut xx) = (0.0, 0.0);
    for (x, y) in stamps {
        xy += (x - mx) * (y - my);
        xx += (x - mx) * (x - mx);
    }
    (xx > 0.0).then(|| {
        let slope = xy / xx;
        (my - slope * mx, slope)
    })
}

/// Finds `output` (on the analysis grid, starting at the first sample's
/// capture time) in `recording` (on the same grid, from that time on).
/// Returns the delay in seconds and how sure the match is.
fn find(output: &[f64], recording: &[f64]) -> Option<(f64, f64)> {
    let energy: f64 = output.iter().map(|v| v * v).sum();
    let lags = recording.len().checked_sub(output.len())?;
    let mut window: f64 = recording[..output.len()].iter().map(|v| v * v).sum();
    let mut scores = Vec::with_capacity(lags + 1);
    for lag in 0..=lags {
        if lag > 0 {
            let (gone, came) = (recording[lag - 1], recording[lag + output.len() - 1]);
            window = (window - gone * gone + came * came).max(0.0);
        }
        let dot: f64 = output
            .iter()
            .zip(&recording[lag..])
            .map(|(a, b)| a * b)
            .sum();
        scores.push(dot / (energy * window).sqrt().max(1e-30));
    }
    let (best, &score) = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    // Between grid points, from the parabola through the peak.
    let shift = match (best.checked_sub(1), scores.get(best + 1)) {
        (Some(before), Some(&after)) => {
            let before = scores[before];
            let curve = before - 2.0 * score + after;
            if curve < 0.0 {
                0.5 * (before - after) / curve
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    Some(((best as f64 + shift) / ANALYSIS_RATE, score))
}

/// Records `recording_id` until `done`, and calls `publish` with the delay in
/// milliseconds whenever a new median is known. `judged` hears about every
/// moment yap played sound: the delay in seconds when that sound was found on
/// the recording side, `None` when it was not (the cable is muted, broken or
/// not the one other apps record). That is what "Discord can hear you" means.
pub(crate) fn run(
    recording_id: &str,
    rate: f64,
    reader: &mut MeterReader,
    done: impl Fn() -> bool,
    publish: impl Fn(f32),
    judged: impl Fn(Option<f64>),
) {
    let Ok(_apartment) = ComApartment::enter() else {
        return;
    };
    // SAFETY: COM is initialized on this thread for the lifetime of
    // `_apartment`; every object below is used and released on it. Buffers
    // are read between GetBuffer and ReleaseBuffer only.
    unsafe {
        let open = || -> windows::core::Result<(IAudioClient, IAudioCaptureClient, u32, usize)> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = enumerator.GetDevice(&HSTRING::from(recording_id))?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = client.GetMixFormat()?;
            let (mix_rate, channels, bits) = (
                (*mix).nSamplesPerSec,
                usize::from((*mix).nChannels),
                (*mix).wBitsPerSample,
            );
            let result = if bits == 32 {
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, mix, None)
            } else {
                Err(windows::core::Error::empty())
            };
            CoTaskMemFree(Some(mix.cast()));
            result?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok((client, capture, mix_rate, channels))
        };
        let Ok((client, capture, recording_rate, channels)) = open() else {
            return;
        };
        let recording_rate = f64::from(recording_rate);
        let (mut output, mut recording) = (History::new(), History::new());
        let mut marks: VecDeque<Mark> = VecDeque::new();
        let mut stamps: VecDeque<(f64, f64)> = VecDeque::new();
        let mut results: VecDeque<f64> = VecDeque::new();
        let mut last_look = Instant::now();

        while !done() {
            std::thread::sleep(Duration::from_millis(10));
            // The recording side.
            while capture.GetNextPacketSize().unwrap_or(0) > 0 {
                let (mut data, mut frames, mut flags, mut qpc) =
                    (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                if capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))
                    .is_err()
                {
                    break;
                }
                if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && qpc != 0 {
                    stamps.push_back((recording.end() as f64, qpc as f64 / 1e7));
                }
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    recording
                        .samples
                        .extend(std::iter::repeat_n(0.0, frames as usize));
                } else {
                    let all =
                        std::slice::from_raw_parts(data.cast::<f32>(), frames as usize * channels);
                    recording.samples.extend(all.iter().step_by(channels));
                }
                let _ = capture.ReleaseBuffer(frames);
            }
            recording.trim((recording_rate * HISTORY) as usize);
            while stamps
                .front()
                .is_some_and(|(at, _)| *at < recording.first as f64)
            {
                stamps.pop_front();
            }

            reader.take(&mut output, &mut marks);

            output.trim((rate * HISTORY) as usize);
            while marks.front().is_some_and(|m| m.index < output.first) {
                marks.pop_front();
            }

            if last_look.elapsed() < Duration::from_secs(1) {
                continue;
            }
            last_look = Instant::now();
            let Some(now) = crate::asio::now_100ns().map(|t| t as f64 / 1e7) else {
                continue;
            };
            let Some(line) = clock_line(&stamps) else {
                continue;
            };
            let Some(&mark) = marks.iter().rev().find(|m| m.captured < now - AGE) else {
                continue;
            };
            let Some(found) = look(&output, &recording, mark, line, rate, recording_rate) else {
                continue;
            };
            judged(found);
            let Some(delay) = found else { continue };
            results.push_back(delay);
            if results.len() > KEPT {
                results.pop_front();
            }
            let mut sorted: Vec<f64> = results.iter().copied().collect();
            sorted.sort_by(f64::total_cmp);
            publish((sorted[sorted.len() / 2] * 1000.0) as f32);
        }
        let _ = client.Stop();
    }
}

/// One attempt at the piece of output starting at `mark`: `None` when there
/// is nothing to judge (silence, or not enough history), `Some(None)` when
/// the sound was not found on the recording side, else its delay in seconds.
fn look(
    output: &History,
    recording: &History,
    mark: Mark,
    (zero, step): (f64, f64),
    rate: f64,
    recording_rate: f64,
) -> Option<Option<f64>> {
    let output_span = (rate / ANALYSIS_RATE).round().max(1.0) as usize;
    let recording_span = (recording_rate / ANALYSIS_RATE).round().max(1.0) as usize;
    let length = (WINDOW * ANALYSIS_RATE) as usize;
    let piece: Vec<f64> = (0..length)
        .map(|k| {
            output.at(
                mark.index as f64 + k as f64 * rate / ANALYSIS_RATE,
                output_span,
            )
        })
        .collect::<Option<_>>()?;
    let rms = (piece.iter().map(|v| v * v).sum::<f64>() / length as f64).sqrt();
    if rms < QUIET {
        return None;
    }
    let searched = length + (LONGEST * ANALYSIS_RATE) as usize;
    let heard: Vec<f64> = (0..searched)
        .map(|n| {
            let seconds = mark.captured + n as f64 / ANALYSIS_RATE;
            recording.at((seconds - zero) / step, recording_span)
        })
        .collect::<Option<_>>()?;
    let (delay, score) = find(&piece, &heard)?;
    Some((score >= CONFIDENT).then_some(delay))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noise that repeats only after a long time.
    fn noise(length: usize, seed: u64) -> Vec<f64> {
        let mut state = seed;
        (0..length)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                (state >> 33) as f64 / f64::from(1u32 << 31) - 0.5
            })
            .collect()
    }

    #[test]
    fn a_piece_is_found_where_it_was_put_to_a_fraction_of_a_sample() {
        let signal = noise(6_000, 7);
        let piece = signal[1_000..1_720].to_vec();
        // The recording starts at the piece's capture time; it arrives 41.25 samples later.
        let recording: Vec<f64> = (0..(720 + 3_600))
            .map(|n| {
                let at = 1_000.0 + n as f64 - 41.25;
                let (i, part) = (at.floor() as usize, at - at.floor());
                signal[i] + (signal[i + 1] - signal[i]) * part
            })
            .collect();
        let (delay, score) = find(&piece, &recording).unwrap();
        // White noise loses some of itself to the interpolation.
        assert!(score > 0.9, "{score}");
        assert!(
            (delay * ANALYSIS_RATE - 41.25).abs() < 0.2,
            "{}",
            delay * ANALYSIS_RATE
        );
    }

    #[test]
    fn unrelated_sound_is_not_a_match() {
        let piece = noise(720, 1);
        let other = noise(4_320, 2);
        let (_, score) = find(&piece, &other).unwrap();
        assert!(score < CONFIDENT, "{score}");
    }

    #[test]
    fn a_block_the_meter_had_no_room_for_starts_its_history_over() {
        let (mut feed, mut reader) = meter_feed(8);
        let (mut output, mut marks) = (History::new(), VecDeque::new());
        feed.push(&[1.0; 12], Some(1.0), false);
        // No room: left out whole, but counted.
        feed.push(&[2.0; 12], Some(2.0), false);
        reader.take(&mut output, &mut marks);
        assert_eq!((output.first, output.end()), (0, 6));
        feed.push(&[3.0; 4], None, false);
        reader.take(&mut output, &mut marks);
        assert_eq!((output.first, output.end()), (12, 14));
        assert_eq!(output.samples, [3.0, 3.0]);
        assert!(marks.is_empty());
        feed.push(&[4.0; 4], Some(4.0), false);
        reader.take(&mut output, &mut marks);
        assert_eq!((output.first, output.end()), (12, 16));
        assert_eq!(marks.iter().map(|m| m.index).collect::<Vec<_>>(), [14]);
    }

    #[test]
    fn a_muted_block_reaches_the_meter_as_silence() {
        let (mut feed, mut reader) = meter_feed(64);
        feed.push(&[0.5; 8], Some(1.0), true);
        feed.push(&[0.5; 8], Some(2.0), false);
        assert_eq!(reader.drain(), [0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 0.5]);
    }

    /// yap's output and the cable's recording side on one 12 kHz clock:
    /// the recording side gets the output `delay` samples later, scaled.
    fn sides(delay: usize, scale: f64, loud: bool) -> (History, History) {
        let signal = noise(8_000, 11);
        let mut output = History::new();
        output
            .samples
            .extend(signal.iter().map(|v| if loud { *v as f32 } else { 0.0 }));
        let mut recording = History::new();
        recording.samples.extend(std::iter::repeat_n(0.0, delay));
        recording
            .samples
            .extend(signal.iter().map(|v| (v * scale) as f32));
        (output, recording)
    }

    #[test]
    fn sound_on_the_recording_side_counts_as_heard_and_silence_there_as_missed() {
        // Not at the very start: reading a sample averages around it.
        let mark = Mark {
            index: 100,
            captured: 100.0 / ANALYSIS_RATE,
        };
        let clock = (0.0, 1.0 / ANALYSIS_RATE);
        let (output, recording) = sides(240, 0.5, true);
        let heard = look(
            &output,
            &recording,
            mark,
            clock,
            ANALYSIS_RATE,
            ANALYSIS_RATE,
        );
        let delay = heard.expect("judged").expect("heard");
        assert!((delay - 0.02).abs() < 0.001, "{delay}");
        // A muted cable: yap played sound, nothing arrived.
        let (output, recording) = sides(240, 0.0, true);
        assert_eq!(
            look(
                &output,
                &recording,
                mark,
                clock,
                ANALYSIS_RATE,
                ANALYSIS_RATE
            ),
            Some(None)
        );
        // yap silent: nothing to judge.
        let (output, recording) = sides(240, 0.5, false);
        assert_eq!(
            look(
                &output,
                &recording,
                mark,
                clock,
                ANALYSIS_RATE,
                ANALYSIS_RATE
            ),
            None
        );
    }

    #[test]
    fn history_reads_between_samples_and_refuses_beyond_its_ends() {
        let mut history = History::new();
        history.samples.extend([0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        history.first = 10;
        assert_eq!(history.at(12.5, 1), Some(2.0));
        assert_eq!(history.at(9.0, 1), None);
        assert_eq!(history.at(16.0, 1), None);
        history.trim(4);
        assert_eq!((history.first, history.end()), (12, 16));
    }
}
