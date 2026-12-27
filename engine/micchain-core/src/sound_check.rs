//! Sound check: a few seconds of the processed microphone, recorded and then
//! played back on the monitor, so the user hears themselves as others do.
//!
//! The control side allocates the whole recording before it starts
//! ([`Take::new`]) and hands it to the audio thread through the mix bus
//! (`mix::Bus::start_check`). The audio thread only copies the processed
//! microphone into it, and later copies it out to the monitor in place of the
//! live sound. When it is done with a take, the take goes back to the control
//! side to be freed there.
//!
//! A take can also come with its sound already in it, in two versions
//! ([`Take::of`]): playing goes from one to the other without losing its place.

use crate::dsp::ENGINE_CHANNELS;

/// How long a sound check records unless the client asks for another length.
pub const DEFAULT_SECONDS: f32 = 10.0;
/// The longest sound check: 30 s at 192 kHz is about 46 MB.
pub const MAX_SECONDS: f32 = 30.0;
/// The shortest sound check worth listening to.
pub const MIN_SECONDS: f32 = 1.0;
/// Fades at the start and end of the playback, so neither clicks.
const FADE_MS: u32 = 5;

/// Where a sound check is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No sound check has run since audio started.
    Idle,
    /// Copying the processed microphone into the take.
    Recording,
    /// The take is full and waits for the monitor to play it on.
    Recorded,
    /// The monitor plays the take instead of the live microphone.
    Playing,
    /// The take was played to the end.
    Done,
    /// Stopped early: asked to, or audio stopped or changed rate.
    Stopped,
}

impl Phase {
    pub(crate) fn to_bits(self) -> u32 {
        match self {
            Self::Idle => 0,
            Self::Recording => 1,
            Self::Recorded => 2,
            Self::Playing => 3,
            Self::Done => 4,
            Self::Stopped => 5,
        }
    }

    pub(crate) fn from_bits(bits: u32) -> Self {
        match bits {
            1 => Self::Recording,
            2 => Self::Recorded,
            3 => Self::Playing,
            4 => Self::Done,
            5 => Self::Stopped,
            _ => Self::Idle,
        }
    }

    /// Whether the check still has work to do (record, wait or play).
    pub fn is_active(self) -> bool {
        matches!(self, Self::Recording | Self::Recorded | Self::Playing)
    }
}

/// What the control side can see of a sound check.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CheckStatus {
    pub phase: Phase,
    /// Frames recorded while recording, frames played while playing.
    pub position: u64,
    /// The take's length in frames; 0 before the first check.
    pub frames: u64,
    /// The rate the take was recorded at.
    pub rate: u32,
    /// The loudest sample recorded so far, linear.
    pub peak: f32,
}

impl CheckStatus {
    pub fn seconds(&self) -> f64 {
        seconds(self.frames, self.rate)
    }

    pub fn position_seconds(&self) -> f64 {
        seconds(self.position, self.rate)
    }
}

fn seconds(frames: u64, rate: u32) -> f64 {
    if rate == 0 {
        0.0
    } else {
        frames as f64 / f64::from(rate)
    }
}

/// One recording, as interleaved stereo at one rate. All of its memory is
/// allocated and touched by [`Take::new`]; recording and playing only copy.
pub struct Take {
    rate: u32,
    samples: Box<[f32]>,
    /// The second version, as long as the first, or empty.
    other: Box<[f32]>,
    /// How much of the second version is heard.
    blend: f32,
    recorded: usize,
    played: usize,
    playing: bool,
    peak: f32,
}

impl Take {
    /// A take of `seconds` (clamped to [`MIN_SECONDS`]..=[`MAX_SECONDS`]) at
    /// `rate`. Call it on the control side: it allocates.
    pub fn new(rate: u32, seconds: f32) -> Self {
        let seconds = if seconds.is_finite() {
            seconds.clamp(MIN_SECONDS, MAX_SECONDS)
        } else {
            DEFAULT_SECONDS
        };
        let frames = ((f64::from(rate) * f64::from(seconds)).round() as usize).max(1);
        let len = frames * ENGINE_CHANNELS;
        // Written here rather than taken zeroed from the allocator, so every
        // page is in memory before the audio thread writes to it.
        let mut samples = Vec::with_capacity(len);
        samples.resize(len, 0.0f32);
        Self {
            rate,
            samples: samples.into_boxed_slice(),
            other: Box::default(),
            blend: 0.0,
            recorded: 0,
            played: 0,
            playing: false,
            peak: 0.0,
        }
    }

    /// A full take of two versions of the same interleaved stereo sound.
    /// `None` when they differ in length or are longer than a check may be.
    pub fn of(rate: u32, first: Vec<f32>, second: Vec<f32>) -> Option<Self> {
        let frames = first.len() / ENGINE_CHANNELS;
        let most = f64::from(rate) * f64::from(MAX_SECONDS) + 1.0;
        if frames == 0
            || first.len() != second.len()
            || !first.len().is_multiple_of(ENGINE_CHANNELS)
            || frames as f64 > most
        {
            return None;
        }
        Some(Self {
            rate,
            samples: first.into_boxed_slice(),
            other: second.into_boxed_slice(),
            blend: 0.0,
            recorded: frames,
            played: 0,
            playing: false,
            peak: 0.0,
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The take's length in frames.
    pub fn frames(&self) -> usize {
        self.samples.len() / ENGINE_CHANNELS
    }

    pub fn recorded(&self) -> usize {
        self.recorded
    }

    pub fn played(&self) -> usize {
        self.played
    }

    pub fn peak(&self) -> f32 {
        self.peak
    }

    pub fn is_full(&self) -> bool {
        self.recorded >= self.frames()
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Copies as much of the interleaved stereo block as still fits. Returns
    /// whether the take is now full. Real-time safe.
    pub fn record(&mut self, stereo: &[f32]) -> bool {
        if self.playing {
            return self.is_full();
        }
        let room = self.frames() - self.recorded;
        let take = (stereo.len() / ENGINE_CHANNELS).min(room);
        if take > 0 {
            let at = self.recorded * ENGINE_CHANNELS;
            let block = &stereo[..take * ENGINE_CHANNELS];
            self.samples[at..at + block.len()].copy_from_slice(block);
            let peak = block.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
            self.peak = self.peak.max(peak);
            self.recorded += take;
        }
        self.is_full()
    }

    /// Starts playing a full take from its start. Returns false, and changes
    /// nothing, while it is still recording or already playing.
    pub fn start_playing(&mut self) -> bool {
        if !self.is_full() || self.playing {
            return false;
        }
        self.playing = true;
        self.played = 0;
        true
    }

    /// Fills the interleaved stereo `out` with the next part of the take, and
    /// silence past its end; from its second version, if it has one, with
    /// `second`. Returns false, leaving `out` alone, when the take is not
    /// playing. Real-time safe.
    pub fn play(&mut self, out: &mut [f32], second: bool) -> bool {
        if !self.playing {
            return false;
        }
        let frames = self.frames();
        let fade = ((self.rate * FADE_MS / 1000) as usize).max(1);
        let target = f32::from(u8::from(second && !self.other.is_empty()));
        let step = 1.0 / fade as f32;
        if self.played == 0 {
            self.blend = target;
        }
        for frame in out.as_chunks_mut::<2>().0 {
            if self.played >= frames {
                *frame = [0.0, 0.0];
                continue;
            }
            let left = frames - self.played;
            let envelope = (self.played.min(left - 1) as f32 / fade as f32).min(1.0);
            let at = self.played * ENGINE_CHANNELS;
            self.blend += (target - self.blend).clamp(-step, step);
            for (side, slot) in frame.iter_mut().enumerate() {
                let first = self.samples[at + side];
                let sound = match self.other.get(at + side) {
                    Some(other) => first + (other - first) * self.blend,
                    None => first,
                };
                *slot = sound * envelope;
            }
            self.played += 1;
        }
        true
    }

    /// Whether playback reached the end.
    pub fn finished(&self) -> bool {
        self.playing && self.played >= self.frames()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_holds_its_whole_length_before_it_records() {
        let take = Take::new(48_000, 10.0);
        assert_eq!(take.frames(), 480_000);
        assert_eq!(take.samples.len(), 960_000);
        assert_eq!(take.recorded(), 0);
        assert!(!take.is_full());
        assert_eq!(Take::new(48_000, 0.0).frames(), 48_000, "at least a second");
        assert_eq!(Take::new(48_000, 600.0).frames(), 48_000 * 30, "at most 30");
        assert_eq!(Take::new(48_000, f32::NAN).frames(), 480_000);
    }

    #[test]
    fn recording_copies_until_full_and_keeps_the_peak() {
        let mut take = Take::new(1_000, 1.0);
        let block: Vec<f32> = (0..600).flat_map(|n| [n as f32 / 1000.0, -0.5]).collect();
        assert!(!take.record(&block));
        assert_eq!(take.recorded(), 600);
        assert!(take.record(&block), "400 more fill it");
        assert_eq!(take.recorded(), 1_000);
        assert_eq!(take.samples[2 * 599], 0.599);
        assert_eq!(take.samples[2 * 600], 0.0, "the second block starts over");
        assert_eq!(take.samples[2 * 999], 0.399);
        assert!((take.peak() - 0.599).abs() < 1e-6);
        // A full take ignores more.
        assert!(take.record(&[9.0, 9.0]));
        assert_eq!(take.samples[1999], -0.5);
    }

    #[test]
    fn only_a_full_take_plays() {
        let mut take = Take::new(1_000, 1.0);
        take.record(&[0.5; 200]);
        assert!(!take.start_playing(), "still recording");
        let mut out = [7.0f32; 8];
        assert!(!take.play(&mut out, false));
        assert_eq!(out, [7.0; 8], "untouched while not playing");
    }

    #[test]
    fn playback_fades_in_plays_through_and_ends_in_silence() {
        // 1 kHz: the fade is 5 frames.
        let mut take = Take::new(1_000, 1.0);
        take.record(&[0.5; 2_000]);
        assert!(take.start_playing());
        assert!(!take.start_playing(), "already playing");
        let mut out = vec![1.0f32; 2 * 600];
        assert!(take.play(&mut out, false));
        assert_eq!(out[0], 0.0, "fades in");
        assert!(out[2] > 0.0 && out[2] < 0.5);
        assert_eq!(out[2 * 100], 0.5);
        assert_eq!(take.played(), 600);
        assert!(!take.finished());
        let mut out = vec![1.0f32; 2 * 600];
        assert!(take.play(&mut out, false));
        assert_eq!(out[2 * 300], 0.5);
        assert_eq!(out[2 * 399], 0.0, "fades out to the last frame");
        assert!(out[2 * 400..].iter().all(|&s| s == 0.0), "then silence");
        assert!(take.finished());
    }

    #[test]
    fn two_versions_switch_in_place_without_a_jump() {
        let rate = 1_000;
        assert!(Take::of(rate, vec![0.1; 8], vec![0.1; 6]).is_none());
        assert!(Take::of(rate, vec![], vec![]).is_none());
        assert!(Take::of(rate, vec![0.0; 62_000 * 2], vec![0.0; 62_000 * 2]).is_none());
        let mut take = Take::of(rate, vec![0.2; 2_000], vec![0.6; 2_000]).unwrap();
        assert!(take.is_full(), "there is nothing to record");
        assert!(take.start_playing());
        let mut out = [0.0f32; 200];
        assert!(take.play(&mut out, false));
        assert_eq!(out[199], 0.2);
        assert!(take.play(&mut out, true));
        let largest = out
            .windows(3)
            .map(|w| (w[2] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(largest < 0.09, "a jump of {largest}");
        assert!((out[199] - 0.6).abs() < 1e-6);
        assert_eq!(take.played(), 200, "it keeps its place");
    }

    #[test]
    fn phases_survive_their_bits() {
        for phase in [
            Phase::Idle,
            Phase::Recording,
            Phase::Recorded,
            Phase::Playing,
            Phase::Done,
            Phase::Stopped,
        ] {
            assert_eq!(Phase::from_bits(phase.to_bits()), phase);
        }
        assert!(Phase::Recorded.is_active());
        assert!(!Phase::Done.is_active());
    }
}
