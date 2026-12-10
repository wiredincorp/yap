//! What yap adds to the processed microphone after the effects: soundboard
//! clips and other apps' sound.
//!
//! The control side talks to one process-wide [`Bus`]. The audio thread that
//! runs the chain holds the bus's [`Player`] through a [`Seat`] while it runs
//! and mixes after the chain, so the effects never touch these sounds. Every
//! buffer is allocated on the control side and moved in boxed; whatever the
//! audio thread is done with goes back through a ring to be freed there.
//!
//! Soundboard clips go to every output, the monitor included, so the user
//! hears what they play. Other apps' sound goes to the main output only: the
//! user already hears those apps, and a second, later copy would echo.
//!
//! The bus also carries the sound check (see [`crate::sound_check`]): the
//! player copies the processed microphone into a take, before the soundboard
//! is mixed in, and later plays the take to the monitor in place of the live
//! sound.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::dsp::ENGINE_CHANNELS;
use crate::sound_check::{CheckStatus, Phase, Take};

/// Clips that can play at once; the oldest stops for a new one past this.
pub const MAX_VOICES: usize = 16;
/// Apps whose sound can be mixed in at once.
pub const MAX_SOURCES: usize = 8;
const COMMANDS: usize = 64;
const RETIRED: usize = 128;

/// An app's sound is held this long before it plays, so the two clocks can drift.
const SOURCE_TARGET_MS: u32 = 40;
/// More than this waiting means the app's clock runs fast: skip back to the target.
const SOURCE_CEILING_MS: u32 = 160;
/// Fades at the edges of a clip and when it is stopped, so nothing clicks.
const FADE_MS: u32 = 5;

/// A decoded sound at one sample rate, as interleaved stereo.
#[derive(Clone)]
pub struct Clip {
    pub rate: u32,
    pub samples: Arc<[f32]>,
}

impl Clip {
    pub fn frames(&self) -> usize {
        self.samples.len() / ENGINE_CHANNELS
    }
}

struct Voice {
    key: u64,
    samples: Arc<[f32]>,
    rate: u32,
    start: usize,
    end: usize,
    pos: usize,
    gain: f32,
    /// Frames left of the fade-out after a stop.
    stopping: Option<usize>,
}

struct Source {
    key: u64,
    rate: u32,
    ring: Consumer<f32>,
    gain: Arc<AtomicU32>,
    level: Arc<AtomicU32>,
    primed: bool,
}

enum Command {
    Play(Box<Voice>),
    Stop(Option<u64>),
    Attach(Box<Source>),
    Detach(u64),
    /// Record a sound check into this take, replacing any other.
    CheckRecord(Box<Take>),
    /// Play the recorded take to the monitor.
    CheckPlay,
    /// Stop the sound check and let its take go.
    CheckStop,
}

enum Retired {
    // Held only so they are freed on the control side.
    Voice(#[allow(dead_code)] Box<Voice>),
    Source(#[allow(dead_code)] Box<Source>),
    Take(#[allow(dead_code)] Box<Take>),
}

/// The control side of the mix. One per process: see [`Bus::get`].
pub struct Bus {
    commands: Mutex<Producer<Command>>,
    retired: Mutex<Consumer<Retired>>,
    player: Mutex<Option<Player>>,
    /// The running path's sample rate, or 0 while no path holds the player.
    rate: AtomicU32,
    /// Soundboard volume, linear, as `f32` bits.
    volume: AtomicU32,
    /// What plays: each slot's clip key (0 for none) and how far it is, 0 to 1.
    slots: [AtomicU64; MAX_VOICES],
    progress: [AtomicU32; MAX_VOICES],
    /// The sound check, as the player last left it: a [`Phase`] as bits,
    /// frames recorded or played, the take's length and rate, and its peak.
    check_phase: AtomicU32,
    check_position: AtomicU64,
    check_frames: AtomicU64,
    check_rate: AtomicU32,
    check_peak: AtomicU32,
}

/// An app's sound on its way in: the capture thread pushes interleaved stereo
/// at the rate it was attached with.
pub struct SourceInput {
    producer: Producer<f32>,
}

impl SourceInput {
    /// Pushes whole frames; what does not fit is dropped. Returns the frames pushed.
    pub fn push(&mut self, stereo: &[f32]) -> usize {
        let frames = stereo.len() / ENGINE_CHANNELS;
        let fit = (self.producer.slots() / ENGINE_CHANNELS).min(frames);
        if fit > 0
            && let Ok(mut chunk) = self.producer.write_chunk(fit * ENGINE_CHANNELS)
        {
            let (first, second) = chunk.as_mut_slices();
            let split = first.len();
            first.copy_from_slice(&stereo[..split]);
            second.copy_from_slice(&stereo[split..fit * ENGINE_CHANNELS]);
            chunk.commit_all();
        }
        fit
    }

    /// Pushes this many frames of silence (a packet Windows flagged silent).
    pub fn push_silence(&mut self, frames: usize) -> usize {
        let fit = (self.producer.slots() / ENGINE_CHANNELS).min(frames);
        if fit > 0
            && let Ok(mut chunk) = self.producer.write_chunk(fit * ENGINE_CHANNELS)
        {
            let (first, second) = chunk.as_mut_slices();
            first.fill(0.0);
            second.fill(0.0);
            chunk.commit_all();
        }
        fit
    }
}

/// The control side's view of an attached app: its volume and recent peak.
#[derive(Clone)]
pub struct SourceHandle {
    pub key: u64,
    pub rate: u32,
    gain: Arc<AtomicU32>,
    level: Arc<AtomicU32>,
}

impl SourceHandle {
    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.max(0.0).to_bits(), Ordering::Relaxed);
    }

    /// The highest peak since the last call, linear.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.level.swap(0, Ordering::Relaxed))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Bus {
    /// The process's bus.
    pub fn get() -> &'static Bus {
        static BUS: OnceLock<Bus> = OnceLock::new();
        BUS.get_or_init(|| {
            let (commands, inbox) = RingBuffer::new(COMMANDS);
            let (graveyard, retired) = RingBuffer::new(RETIRED);
            Bus {
                commands: Mutex::new(commands),
                retired: Mutex::new(retired),
                player: Mutex::new(Some(Player {
                    commands: inbox,
                    retired: graveyard,
                    voices: Vec::with_capacity(MAX_VOICES),
                    sources: Vec::with_capacity(MAX_SOURCES),
                    check: None,
                    rate: 0,
                })),
                rate: AtomicU32::new(0),
                volume: AtomicU32::new(1.0f32.to_bits()),
                slots: std::array::from_fn(|_| AtomicU64::new(0)),
                progress: std::array::from_fn(|_| AtomicU32::new(0)),
                check_phase: AtomicU32::new(Phase::Idle.to_bits()),
                check_position: AtomicU64::new(0),
                check_frames: AtomicU64::new(0),
                check_rate: AtomicU32::new(0),
                check_peak: AtomicU32::new(0),
            }
        })
    }

    /// The sample rate sounds must have to play now, or `None` while audio is stopped.
    pub fn rate(&self) -> Option<u32> {
        Some(self.rate.load(Ordering::Relaxed)).filter(|&rate| rate > 0)
    }

    fn send(&self, command: Command) -> Result<(), String> {
        self.collect();
        lock(&self.commands)
            .push(command)
            .map_err(|_| "too many sound requests at once; try again".to_owned())
    }

    /// Frees what the audio thread is done with.
    fn collect(&self) {
        let mut retired = lock(&self.retired);
        while retired.pop().is_ok() {}
    }

    /// Plays `clip` from frame `start` to frame `end` (clamped to the clip) at
    /// `gain`. A clip of another rate than the running path's is refused:
    /// see [`Bus::rate`].
    pub fn play(
        &self,
        key: u64,
        clip: &Clip,
        start: usize,
        end: usize,
        gain: f32,
    ) -> Result<(), String> {
        let rate = self.rate().ok_or("start audio to play sounds")?;
        if clip.rate != rate {
            return Err(format!(
                "the sound is at {} Hz but audio runs at {rate} Hz",
                clip.rate
            ));
        }
        let end = end.min(clip.frames());
        let start = start.min(end);
        if start == end {
            return Err("the sound is empty".to_owned());
        }
        self.send(Command::Play(Box::new(Voice {
            key,
            samples: Arc::clone(&clip.samples),
            rate,
            start,
            end,
            pos: start,
            gain: gain.max(0.0),
            stopping: None,
        })))
    }

    /// Stops the clip `key`, or every clip, with a short fade.
    pub fn stop(&self, key: Option<u64>) -> Result<(), String> {
        self.send(Command::Stop(key))
    }

    pub fn set_volume(&self, gain: f32) {
        self.volume
            .store(gain.max(0.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    /// The clips playing, with how far each is (0 to 1).
    pub fn playing(&self) -> Vec<(u64, f32)> {
        self.collect();
        self.slots
            .iter()
            .zip(&self.progress)
            .filter_map(|(slot, progress)| {
                let key = slot.load(Ordering::Relaxed);
                (key != 0).then(|| (key, f32::from_bits(progress.load(Ordering::Relaxed))))
            })
            .collect()
    }

    /// Adds an app's sound at `rate`. Its capture thread pushes into the
    /// returned input; it plays only while the path runs at that rate.
    pub fn attach(&self, key: u64, rate: u32) -> Result<(SourceInput, SourceHandle), String> {
        // Half a second of room: far more than the mix ever leaves waiting.
        let capacity = (rate as usize / 2).max(1024) * ENGINE_CHANNELS;
        let (producer, ring) = RingBuffer::new(capacity);
        let gain = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let level = Arc::new(AtomicU32::new(0));
        self.send(Command::Attach(Box::new(Source {
            key,
            rate,
            ring,
            gain: Arc::clone(&gain),
            level: Arc::clone(&level),
            primed: false,
        })))?;
        Ok((
            SourceInput { producer },
            SourceHandle {
                key,
                rate,
                gain,
                level,
            },
        ))
    }

    /// Removes an app's sound.
    pub fn detach(&self, key: u64) {
        let _ = self.send(Command::Detach(key));
    }

    /// Starts a sound check of `seconds` (see [`Take::new`]) at the running
    /// rate, replacing any check under way. The whole take is allocated here,
    /// before the audio thread sees it.
    pub fn start_check(&self, seconds: f32) -> Result<(), String> {
        let rate = self.rate().ok_or("start audio to run a sound check")?;
        let take = Take::new(rate, seconds);
        self.check_position.store(0, Ordering::Relaxed);
        self.check_frames
            .store(take.frames() as u64, Ordering::Relaxed);
        self.check_rate.store(rate, Ordering::Relaxed);
        self.check_peak.store(0, Ordering::Relaxed);
        self.set_check(Phase::Recording);
        self.send(Command::CheckRecord(Box::new(take)))
            .inspect_err(|_| self.set_check(Phase::Stopped))
    }

    /// Plays the recorded take to the monitor. The audio thread ignores it
    /// unless a full take waits ([`Phase::Recorded`]).
    pub fn play_check(&self) -> Result<(), String> {
        self.send(Command::CheckPlay)
    }

    /// Stops the sound check, if one runs.
    pub fn stop_check(&self) -> Result<(), String> {
        self.send(Command::CheckStop)
    }

    fn set_check(&self, phase: Phase) {
        self.check_phase.store(phase.to_bits(), Ordering::Relaxed);
    }

    /// Where the sound check is.
    pub fn check(&self) -> CheckStatus {
        self.collect();
        CheckStatus {
            phase: Phase::from_bits(self.check_phase.load(Ordering::Relaxed)),
            position: self.check_position.load(Ordering::Relaxed),
            frames: self.check_frames.load(Ordering::Relaxed),
            rate: self.check_rate.load(Ordering::Relaxed),
            peak: f32::from_bits(self.check_peak.load(Ordering::Relaxed)),
        }
    }
}

/// The audio side of the bus. Only one thread holds it at a time.
// Boxed so voices and sources move in and out of the audio thread without
// allocating or freeing there.
#[allow(clippy::vec_box)]
pub struct Player {
    commands: Consumer<Command>,
    retired: Producer<Retired>,
    voices: Vec<Box<Voice>>,
    sources: Vec<Box<Source>>,
    check: Option<Box<Take>>,
    rate: u32,
}

impl Player {
    fn retire(&mut self, item: Retired) {
        // A full ring frees here; the control side drains it on every request.
        let _ = self.retired.push(item);
    }

    fn take_commands(&mut self) {
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Play(voice) => {
                    if voice.rate != self.rate {
                        self.retire(Retired::Voice(voice));
                        continue;
                    }
                    if self.voices.len() == MAX_VOICES {
                        let oldest = self.voices.remove(0);
                        self.retire(Retired::Voice(oldest));
                    }
                    self.voices.push(voice);
                }
                Command::Stop(key) => {
                    let fade = fade_frames(self.rate);
                    for voice in &mut self.voices {
                        if key.is_none_or(|key| key == voice.key) && voice.stopping.is_none() {
                            voice.stopping = Some(fade);
                        }
                    }
                }
                Command::Attach(source) => {
                    if let Some(index) = self.sources.iter().position(|s| s.key == source.key) {
                        let old = std::mem::replace(&mut self.sources[index], source);
                        self.retire(Retired::Source(old));
                    } else if self.sources.len() < MAX_SOURCES {
                        self.sources.push(source);
                    } else {
                        self.retire(Retired::Source(source));
                    }
                }
                Command::Detach(key) => {
                    if let Some(index) = self.sources.iter().position(|s| s.key == key) {
                        let old = self.sources.swap_remove(index);
                        self.retire(Retired::Source(old));
                    }
                }
                Command::CheckRecord(take) => {
                    let bus = Bus::get();
                    if let Some(old) = self.check.take() {
                        self.retire(Retired::Take(old));
                    }
                    if take.rate() == self.rate {
                        self.check = Some(take);
                        bus.set_check(Phase::Recording);
                    } else {
                        self.retire(Retired::Take(take));
                        bus.set_check(Phase::Stopped);
                    }
                }
                Command::CheckPlay => {
                    if let Some(take) = &mut self.check
                        && take.start_playing()
                    {
                        Bus::get().check_position.store(0, Ordering::Relaxed);
                        Bus::get().set_check(Phase::Playing);
                    }
                }
                Command::CheckStop => self.end_check(Phase::Stopped),
            }
        }
    }

    /// Lets the sound check's take go, if there is one, ending in `phase`.
    fn end_check(&mut self, phase: Phase) {
        if let Some(take) = self.check.take() {
            self.retire(Retired::Take(take));
            Bus::get().set_check(phase);
        }
    }

    /// Copies the processed block into a take that is recording.
    fn record_check(&mut self, bus: &Bus, stereo: &[f32]) {
        let Some(take) = &mut self.check else { return };
        if take.is_playing() || take.is_full() {
            return;
        }
        let full = take.record(stereo);
        bus.check_position
            .store(take.recorded() as u64, Ordering::Relaxed);
        bus.check_peak
            .store(take.peak().to_bits(), Ordering::Relaxed);
        if full {
            bus.set_check(Phase::Recorded);
        }
    }

    /// Fills `out` from a take that is playing; false when none is.
    fn play_check(&mut self, bus: &Bus, out: &mut [f32]) -> bool {
        let Some(take) = &mut self.check else {
            return false;
        };
        if !take.play(out) {
            return false;
        }
        bus.check_position
            .store(take.played() as u64, Ordering::Relaxed);
        if take.finished() {
            self.end_check(Phase::Done);
        }
        true
    }

    fn set_rate(&mut self, rate: u32) {
        if self.rate == rate {
            return;
        }
        self.rate = rate;
        // Clips were made for the old rate; apps are attached again by the control side.
        while let Some(voice) = self.voices.pop() {
            self.retire(Retired::Voice(voice));
        }
        // So was a sound check.
        self.end_check(Phase::Stopped);
    }

    /// Adds the playing clips to `stereo`.
    fn mix_sounds(&mut self, bus: &Bus, stereo: &mut [f32]) {
        self.take_commands();
        let volume = bus.volume();
        let fade = fade_frames(self.rate);
        let frames = stereo.len() / ENGINE_CHANNELS;
        let mut index = 0;
        while index < self.voices.len() {
            let voice = &mut self.voices[index];
            let mut done = false;
            for frame in stereo.as_chunks_mut::<2>().0.iter_mut().take(frames) {
                if voice.pos >= voice.end {
                    done = true;
                    break;
                }
                let into = voice.pos - voice.start;
                let left = voice.end - voice.pos;
                let mut envelope = (into.min(left) as f32 / fade as f32).min(1.0);
                if let Some(remaining) = voice.stopping.as_mut() {
                    if *remaining == 0 {
                        done = true;
                        break;
                    }
                    envelope *= *remaining as f32 / fade as f32;
                    *remaining -= 1;
                }
                let gain = voice.gain * volume * envelope;
                let at = voice.pos * ENGINE_CHANNELS;
                frame[0] += voice.samples[at] * gain;
                frame[1] += voice.samples[at + 1] * gain;
                voice.pos += 1;
            }
            if done || voice.pos >= voice.end {
                let voice = self.voices.remove(index);
                self.retire(Retired::Voice(voice));
            } else {
                index += 1;
            }
        }
        for (slot, (key, progress)) in bus.slots.iter().zip(&bus.progress).enumerate() {
            match self.voices.get(slot) {
                Some(voice) => {
                    key.store(voice.key, Ordering::Relaxed);
                    let length = (voice.end - voice.start).max(1) as f32;
                    progress.store(
                        ((voice.pos - voice.start) as f32 / length).to_bits(),
                        Ordering::Relaxed,
                    );
                }
                None => key.store(0, Ordering::Relaxed),
            }
        }
    }

    /// Adds the apps' sound to `stereo`.
    fn mix_apps(&mut self, stereo: &mut [f32]) {
        let frames = stereo.len() / ENGINE_CHANNELS;
        let rate = self.rate;
        for source in &mut self.sources {
            if source.rate != rate {
                continue;
            }
            let mut available = source.ring.slots() / ENGINE_CHANNELS;
            let target = (rate * SOURCE_TARGET_MS / 1000) as usize;
            if !source.primed {
                if available < target {
                    continue;
                }
                source.primed = true;
            }
            let ceiling = (rate * SOURCE_CEILING_MS / 1000) as usize;
            if available > ceiling {
                let skip = available - target;
                if let Ok(chunk) = source.ring.read_chunk(skip * ENGINE_CHANNELS) {
                    chunk.commit_all();
                }
                available = target;
            }
            let take = available.min(frames);
            if take < frames {
                // Ran dry: wait for a full cushion again before playing on.
                source.primed = false;
            }
            if take == 0 {
                continue;
            }
            let gain = f32::from_bits(source.gain.load(Ordering::Relaxed));
            let Ok(chunk) = source.ring.read_chunk(take * ENGINE_CHANNELS) else {
                continue;
            };
            let (first, second) = chunk.as_slices();
            let mut peak = 0.0f32;
            for (out, &sample) in stereo.iter_mut().zip(first.iter().chain(second)) {
                peak = peak.max(sample.abs());
                *out += sample * gain;
            }
            chunk.commit_all();
            source
                .level
                .fetch_max((peak * gain).to_bits(), Ordering::Relaxed);
        }
    }
}

fn fade_frames(rate: u32) -> usize {
    ((rate * FADE_MS / 1000) as usize).max(1)
}

/// What a running path holds while it runs: the bus's player, once free.
/// Dropping it hands the player back.
pub struct Seat {
    player: Option<Player>,
    rate: u32,
}

impl Seat {
    pub fn new(rate: u32) -> Self {
        let mut seat = Self { player: None, rate };
        seat.claim();
        seat
    }

    /// Takes the player if no other path holds it. Never blocks.
    fn claim(&mut self) {
        if self.player.is_some() {
            return;
        }
        let bus = Bus::get();
        if let Ok(mut slot) = bus.player.try_lock()
            && let Some(mut player) = slot.take()
        {
            player.set_rate(self.rate);
            bus.rate.store(self.rate, Ordering::Relaxed);
            self.player = Some(player);
        }
    }

    /// Records the processed block into a sound check, if one is recording.
    /// Call right after the effects, before [`Seat::sounds`].
    pub fn record(&mut self, stereo: &[f32]) {
        self.claim();
        if let Some(player) = &mut self.player {
            player.take_commands();
            player.record_check(Bus::get(), stereo);
        }
    }

    /// While a sound check plays, fills `out` (the same length as the
    /// processed block) with it and returns true: the monitor then hears
    /// `out` instead of the live sound. Call once per block, monitor or not,
    /// so playback keeps time.
    pub fn check_playback(&mut self, out: &mut [f32]) -> bool {
        match &mut self.player {
            Some(player) => player.play_check(Bus::get(), out),
            None => false,
        }
    }

    /// Adds the soundboard to the processed block. Call before [`Seat::apps`].
    pub fn sounds(&mut self, stereo: &mut [f32]) {
        self.claim();
        if let Some(player) = &mut self.player {
            player.mix_sounds(Bus::get(), stereo);
        }
    }

    /// Adds the apps' sound to the processed block.
    pub fn apps(&mut self, stereo: &mut [f32]) {
        if let Some(player) = &mut self.player {
            player.mix_apps(stereo);
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(mut player) = self.player.take() {
            let bus = Bus::get();
            bus.rate.store(0, Ordering::Relaxed);
            while let Some(voice) = player.voices.pop() {
                player.retire(Retired::Voice(voice));
            }
            player.end_check(Phase::Stopped);
            for (key, _) in bus.slots.iter().zip(&bus.progress) {
                key.store(0, Ordering::Relaxed);
            }
            *lock(&bus.player) = Some(player);
        }
    }
}

/// Converts interleaved audio of any channel count to stereo: mono to both
/// sides, more than two channels by their first two.
pub fn to_stereo(samples: &[f32], channels: usize) -> Vec<f32> {
    match channels {
        0 => Vec::new(),
        1 => samples.iter().flat_map(|&s| [s, s]).collect(),
        2 => samples.to_vec(),
        n => samples
            .chunks_exact(n)
            .flat_map(|frame| [frame[0], frame[1]])
            .collect(),
    }
}

/// Resamples interleaved stereo from `from` Hz to `to` Hz with a windowed
/// sinc, for clips prepared ahead of playing (not real-time).
pub fn resample(stereo: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 || to == 0 {
        return stereo.to_vec();
    }
    const ZEROS: f64 = 16.0;
    let frames = stereo.len() / ENGINE_CHANNELS;
    let ratio = f64::from(to) / f64::from(from);
    // Below the lower Nyquist frequency, with a little room for the window's slope.
    let cutoff = ratio.min(1.0) * 0.94;
    let half = (ZEROS / cutoff).ceil() as i64;
    let out_frames = ((frames as f64) * ratio).round() as usize;
    let mut out = vec![0.0f32; out_frames * ENGINE_CHANNELS];
    for (n, frame) in out
        .as_chunks_mut::<ENGINE_CHANNELS>()
        .0
        .iter_mut()
        .enumerate()
    {
        let t = n as f64 / ratio;
        let centre = t.floor() as i64;
        let (mut left, mut right, mut weight) = (0.0f64, 0.0f64, 0.0f64);
        for k in (centre - half + 1)..=(centre + half) {
            if k < 0 || k as usize >= frames {
                continue;
            }
            let x = t - k as f64;
            let arg = x * cutoff;
            let sinc = if arg.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * arg).sin() / (std::f64::consts::PI * arg)
            };
            // Blackman window over the kernel's span.
            let w = x / (half as f64);
            if w.abs() >= 1.0 {
                continue;
            }
            let window = 0.42
                + 0.5 * (std::f64::consts::PI * w).cos()
                + 0.08 * (2.0 * std::f64::consts::PI * w).cos();
            let tap = sinc * window;
            let at = k as usize * ENGINE_CHANNELS;
            left += f64::from(stereo[at]) * tap;
            right += f64::from(stereo[at + 1]) * tap;
            weight += tap;
        }
        // Normalising by the taps' sum keeps the level exact, edges included.
        if weight.abs() > 1e-9 {
            frame[0] = (left / weight) as f32;
            frame[1] = (right / weight) as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f64, seconds: f64) -> Vec<f32> {
        let frames = (f64::from(rate) * seconds) as usize;
        (0..frames)
            .flat_map(|n| {
                let s = (2.0 * std::f64::consts::PI * hz * n as f64 / f64::from(rate)).sin() as f32
                    * 0.5;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn resampling_keeps_length_and_level() {
        let input = tone(48_000, 1_000.0, 0.5);
        let output = resample(&input, 48_000, 96_000);
        assert_eq!(output.len(), input.len() * 2);
        let peak = output[2000..output.len() - 2000]
            .iter()
            .fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.01, "peak {peak}");
        let down = resample(&input, 48_000, 44_100);
        assert_eq!(
            down.len() / 2,
            (24_000.0f64 * 44_100.0 / 48_000.0).round() as usize
        );
        let peak = down[2000..down.len() - 2000]
            .iter()
            .fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.01, "peak {peak}");
    }

    #[test]
    fn mono_and_surround_become_stereo() {
        assert_eq!(to_stereo(&[0.1, 0.2], 1), vec![0.1, 0.1, 0.2, 0.2]);
        assert_eq!(
            to_stereo(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6], 3),
            vec![0.1, 0.2, 0.4, 0.5]
        );
    }

    /// One test drives the process-wide bus, so nothing else races for its player.
    #[test]
    fn the_bus_plays_clips_and_app_sound() {
        let bus = Bus::get();
        assert!(bus.rate().is_none());
        let clip = Clip {
            rate: 48_000,
            samples: vec![0.25f32; 48_000 * 2].into(),
        };
        assert!(
            bus.play(1, &clip, 0, 48_000, 1.0).is_err(),
            "nothing plays while audio is stopped"
        );

        let mut seat = Seat::new(48_000);
        assert_eq!(bus.rate(), Some(48_000));
        let other = Clip {
            rate: 44_100,
            ..clip.clone()
        };
        assert!(
            bus.play(2, &other, 0, 1000, 1.0).is_err(),
            "a clip at another rate is refused"
        );

        bus.play(7, &clip, 0, 1_000, 1.0).unwrap();
        let mut block = vec![0.0f32; 512 * 2];
        seat.sounds(&mut block);
        // Fades in over 5 ms (240 frames), then plays at full level.
        assert!(block[0].abs() < 0.01);
        assert!((block[2 * 400] - 0.25).abs() < 1e-6);
        assert_eq!(bus.playing().len(), 1);
        assert_eq!(bus.playing()[0].0, 7);
        let mut block = vec![0.0f32; 512 * 2];
        seat.sounds(&mut block);
        // 1,000 frames: it ended during the second block.
        assert!(block[2 * 500] == 0.0);
        assert!(bus.playing().is_empty());

        // Stopping fades out instead of cutting.
        bus.play(8, &clip, 0, 48_000, 1.0).unwrap();
        let mut block = vec![0.0f32; 512 * 2];
        seat.sounds(&mut block);
        bus.stop(None).unwrap();
        let mut block = vec![0.0f32; 512 * 2];
        seat.sounds(&mut block);
        assert!(block[0] > 0.2 && block[2 * 300] == 0.0);
        assert!(bus.playing().is_empty());

        // App sound waits for its cushion, then plays at its gain.
        let (mut input, handle) = bus.attach(3, 48_000).unwrap();
        handle.set_gain(0.5);
        input.push(&vec![0.5f32; 1_000 * 2]);
        let mut block = vec![0.0f32; 512 * 2];
        seat.sounds(&mut block);
        seat.apps(&mut block);
        assert!(block.iter().all(|&s| s == 0.0), "under the 40 ms cushion");
        input.push(&vec![0.5f32; 2_000 * 2]);
        seat.apps(&mut block);
        assert!(block.iter().all(|&s| (s - 0.25).abs() < 1e-6));
        assert!((handle.take_peak() - 0.25).abs() < 1e-6);
        bus.detach(3);

        // A sound check records the processed block, waits, then plays it
        // to the monitor in place of the live sound.
        assert_eq!(bus.check().phase, Phase::Idle);
        bus.start_check(1.0).unwrap();
        assert_eq!(bus.check().frames, 48_000);
        let block = vec![0.25f32; 512 * 2];
        let mut out = vec![0.0f32; 512 * 2];
        let mut blocks = 0;
        while bus.check().phase == Phase::Recording {
            seat.record(&block);
            assert!(
                !seat.check_playback(&mut out),
                "nothing plays while recording"
            );
            blocks += 1;
            assert!(blocks <= 94, "48,000 frames take 94 blocks");
        }
        let status = bus.check();
        assert_eq!(status.phase, Phase::Recorded);
        assert_eq!(status.position, 48_000);
        assert!((status.peak - 0.25).abs() < 1e-6);
        assert!((status.seconds() - 1.0).abs() < 1e-9);
        seat.record(&block);
        assert!(!seat.check_playback(&mut out), "it waits for the monitor");
        bus.play_check().unwrap();
        seat.record(&block);
        assert!(seat.check_playback(&mut out));
        assert_eq!(bus.check().phase, Phase::Playing);
        assert_eq!(bus.check().position, 512);
        assert!((out[2 * 400] - 0.25).abs() < 1e-6);
        blocks = 1;
        while bus.check().phase == Phase::Playing {
            seat.record(&block);
            assert!(seat.check_playback(&mut out));
            blocks += 1;
            assert!(blocks <= 94);
        }
        assert_eq!(bus.check().phase, Phase::Done);
        assert!(!seat.check_playback(&mut out), "the live sound is back");

        // Stopping ends it early; so does audio stopping.
        bus.start_check(1.0).unwrap();
        seat.record(&block);
        bus.stop_check().unwrap();
        seat.record(&block);
        assert_eq!(bus.check().phase, Phase::Stopped);
        bus.start_check(1.0).unwrap();
        seat.record(&block);
        assert_eq!(bus.check().position, 512);

        drop(seat);
        assert_eq!(bus.check().phase, Phase::Stopped);
        assert!(bus.start_check(1.0).is_err(), "needs running audio");
        assert!(bus.rate().is_none());
        // The player is back for the next path.
        let seat = Seat::new(44_100);
        assert_eq!(bus.rate(), Some(44_100));
        drop(seat);
    }
}
