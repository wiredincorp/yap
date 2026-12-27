//! What yap adds to the processed microphone after the effects: soundboard
//! clips, other apps' sound and a second input, each through a channel.
//!
//! A channel is a strip of the mixer: the soundboard, a group of apps or the
//! second input. Each has a level, a mute, a meter and, optionally, its own
//! chain of built-in effects. See `docs/adr/0001-mixer-channels.md`.
//!
//! The control side talks to one process-wide [`Bus`]. The audio thread that
//! runs the microphone chain holds the bus's [`Player`] through a [`Seat`]
//! while it runs and mixes the channels after the chain, so the microphone's
//! effects never touch these sounds. Every buffer, chain and channel is
//! allocated on the control side and moved in boxed; whatever the audio thread
//! is done with goes back through a ring to be freed there.
//!
//! There are two mixes: the stream (the main output) and the monitor (what
//! the user hears). The microphone and each channel have a level in each, so
//! music can go to the stream without echoing in the headphones, or the
//! reverse. By default the monitor hears the soundboard and the second input
//! but not app groups: the user already hears those apps, and a second, later
//! copy would echo. See `docs/adr/0002-monitor-and-stream-mix.md`.
//!
//! Besides those two the user can define up to [`MAX_MIXES`] more, such as
//! a chat mix and a recording, each heard by outputs of its own (roadmap F7).
//! A mix is a slot: the microphone and each channel have a level in it, an
//! atomic like the two above, 0 (not in it) until set. A mix is only worked
//! out while some output plays it (see [`Seat::mix_all`]).
//!
//! The bus also carries the sound check (see [`crate::sound_check`]): the
//! player copies the processed microphone into a take, before the channels
//! are mixed in, and later plays the take to the monitor in place of the live
//! sound.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::analysis::{AnalysisFrame, AnalysisTap, Analyzer, analysis};
use crate::chain::{self, ChainConfig, ChainProcessor, ChainUpdate};
use crate::dsp::ENGINE_CHANNELS;
use crate::sound_check::{CheckStatus, Phase, Take};

/// Clips that can play at once; the oldest stops for a new one past this.
pub const MAX_VOICES: usize = 16;
/// Apps (and inputs) whose sound can be mixed in at once.
pub const MAX_SOURCES: usize = 16;
/// Channels at once: the soundboard, app groups and the second input.
pub const MAX_CHANNELS: usize = 16;
/// The soundboard's channel; always there.
pub const SOUNDBOARD: u64 = 1;
/// The app group an app joins unless it is put in another; always there.
pub const APPS: u64 = 2;
/// The second input's channel, while it is set up.
pub const SECOND_INPUT: u64 = 3;
/// Mixes the user can define besides the stream and the monitor.
pub const MAX_MIXES: usize = 4;

/// Which mix a piece handed out by [`Seat::mix_all`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixOut {
    /// What the user hears.
    Monitor,
    /// A mix the user defined, by its slot (below [`MAX_MIXES`]).
    Extra(usize),
}

/// A level in a mix the user defined: finite and within 0 to 1.
fn send_level(level: f32) -> f32 {
    if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

const COMMANDS: usize = 64;
const RETIRED: usize = 128;
/// What a channel's chain hands back at most between two collections.
const CHAIN_RETIRED: usize = 16;
/// Frames a channel works on at once; longer blocks are mixed in pieces.
const CHANNEL_FRAMES: usize = chain::MAX_BLOCK_FRAMES;
/// A channel's chain keeps running this long after the channel goes quiet,
/// so a reverb or a compressor's release is not cut off.
const TAIL_MS: u32 = 1000;

/// An app's sound is held this long before it plays, so the two clocks can drift.
pub const SOURCE_TARGET_MS: u32 = 40;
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
    /// The channel it plays through.
    channel: u64,
    rate: u32,
    ring: Consumer<f32>,
    gain: Arc<AtomicU32>,
    level: Arc<AtomicU32>,
    primed: bool,
    /// Frames held back before it plays, so the clocks can drift.
    target: usize,
    /// More than this waiting means its clock runs fast: skip back to `target`.
    ceiling: usize,
}

/// How much of a sound each mix hears, linear, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixLevels {
    /// The stream: the main output, which other apps hear as a microphone.
    pub stream: f32,
    /// The monitor: what the user hears.
    pub monitor: f32,
}

impl MixLevels {
    /// In both mixes: the microphone, the soundboard and the second input.
    pub const BOTH: Self = Self {
        stream: 1.0,
        monitor: 1.0,
    };
    /// In the stream only: app groups, which the user already hears.
    pub const STREAM: Self = Self {
        stream: 1.0,
        monitor: 0.0,
    };

    /// Each level made finite and kept within 0 to 1.
    pub fn clamped(self) -> Self {
        let clamp = |level: f32| {
            if level.is_finite() {
                level.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        Self {
            stream: clamp(self.stream),
            monitor: clamp(self.monitor),
        }
    }
}

/// Mix levels the control side stores and the audio thread loads, as `f32` bits.
struct MixControls {
    stream: AtomicU32,
    monitor: AtomicU32,
}

impl MixControls {
    fn new(levels: MixLevels) -> Self {
        let levels = levels.clamped();
        Self {
            stream: AtomicU32::new(levels.stream.to_bits()),
            monitor: AtomicU32::new(levels.monitor.to_bits()),
        }
    }

    fn store(&self, levels: MixLevels) {
        let levels = levels.clamped();
        self.stream
            .store(levels.stream.to_bits(), Ordering::Relaxed);
        self.monitor
            .store(levels.monitor.to_bits(), Ordering::Relaxed);
    }

    fn load(&self) -> MixLevels {
        MixLevels {
            stream: f32::from_bits(self.stream.load(Ordering::Relaxed)),
            monitor: f32::from_bits(self.monitor.load(Ordering::Relaxed)),
        }
    }
}

/// What the control side sets on a channel and reads back from it.
struct ChannelControls {
    /// Linear, as `f32` bits.
    gain: AtomicU32,
    muted: AtomicBool,
    /// Its level in each mix, after `gain`.
    mix: MixControls,
    /// Its level in each mix the user defined, by slot, as `f32` bits.
    sends: [AtomicU32; MAX_MIXES],
    /// The highest peak after the level since the last read, as `f32` bits.
    peak: AtomicU32,
}

/// The control side's view of a channel: its level, mute and meter.
#[derive(Clone)]
pub struct ChannelHandle {
    pub key: u64,
    controls: Arc<ChannelControls>,
}

impl ChannelHandle {
    pub fn set_gain(&self, gain: f32) {
        let gain = if gain.is_finite() { gain.max(0.0) } else { 0.0 };
        self.controls.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.controls.gain.load(Ordering::Relaxed))
    }

    pub fn set_muted(&self, muted: bool) {
        self.controls.muted.store(muted, Ordering::Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.controls.muted.load(Ordering::Relaxed)
    }

    /// Sets how much of the channel each mix hears (0 to 1), after its level.
    pub fn set_mix(&self, levels: MixLevels) {
        self.controls.mix.store(levels);
    }

    pub fn mix(&self) -> MixLevels {
        self.controls.mix.load()
    }

    /// Sets how much of the channel the user's mix in `slot` hears (0 to
    /// 1), after its level. A slot past [`MAX_MIXES`] is ignored.
    pub fn set_send(&self, slot: usize, level: f32) {
        if let Some(send) = self.controls.sends.get(slot) {
            send.store(send_level(level).to_bits(), Ordering::Relaxed);
        }
    }

    /// Its level in the user's mix in `slot`; 0 past [`MAX_MIXES`].
    pub fn send(&self, slot: usize) -> f32 {
        self.controls
            .sends
            .get(slot)
            .map_or(0.0, |send| f32::from_bits(send.load(Ordering::Relaxed)))
    }

    /// The highest peak since the last call, linear, after the level and mute.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.controls.peak.swap(0, Ordering::Relaxed))
    }
}

/// A chain update that travels boxed, so the audio thread can take the
/// update out and hand the empty box back instead of freeing it.
type PendingChain = Box<Option<ChainUpdate>>;

/// A channel as the audio thread holds it.
struct Channel {
    key: u64,
    controls: Arc<ChannelControls>,
    /// What plays into it during one piece, then its chain's output.
    buffer: Box<[f32]>,
    processor: Option<Box<ChainProcessor>>,
    /// The rate the chain was made for. At any other it is left out until
    /// the control side sends one for the new rate.
    chain_rate: u32,
    /// An edit waiting for the chain's crossfade to finish.
    pending: Option<PendingChain>,
    /// The level reached at the end of the last piece, so changes ramp.
    level: f32,
    /// The mix levels reached at the end of the last piece, likewise.
    sent: MixLevels,
    /// Its levels in the user's mixes reached at the end of the last piece.
    sent_extra: [f32; MAX_MIXES],
    /// Frames since something last played into it.
    quiet: usize,
    /// Something played into it in this piece.
    fed: bool,
    /// It has sound to add in this piece: fed, or its chain's tail.
    sounding: bool,
}

enum ChainMessage {
    /// A chain for a channel that has none at this rate.
    New(u32, Box<ChainProcessor>),
    /// An edit to the chain it has, crossfaded.
    Update(u32, PendingChain),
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
    AddChannel(Box<Channel>),
    RemoveChannel(u64),
    Chain(u64, ChainMessage),
    /// Copy what plays into a channel to this tap, replacing any other.
    Listen(u64, Box<AnalysisTap>),
    /// Copy nothing any more.
    ListenStop,
}

enum Retired {
    // Held only so they are freed on the control side.
    Voice(#[allow(dead_code)] Box<Voice>),
    Source(#[allow(dead_code)] Box<Source>),
    Take(#[allow(dead_code)] Box<Take>),
    Channel(#[allow(dead_code)] Box<Channel>),
    Processor(#[allow(dead_code)] Box<ChainProcessor>),
    Update(#[allow(dead_code)] PendingChain),
    Tap(#[allow(dead_code)] Box<AnalysisTap>),
}

/// The channel whose spectrum is worked out, for the mixer's key display.
struct Listening {
    key: u64,
    /// The rate the analyzer was made for, or 0 before there is one.
    rate: u32,
    analyzer: Option<Analyzer>,
}

/// A channel as the control side keeps it.
struct ChannelEntry {
    handle: ChannelHandle,
    chain: ChainConfig,
    /// The rate its chain was last sent at, or 0 while it has none.
    sent_rate: u32,
    /// Where its chain hands back what it is done with.
    retired: Option<Consumer<chain::Retired>>,
}

/// The control side of the mix. One per process: see [`Bus::get`].
pub struct Bus {
    commands: Mutex<Producer<Command>>,
    retired: Mutex<Consumer<Retired>>,
    player: Mutex<Option<Player>>,
    channels: Mutex<Vec<ChannelEntry>>,
    listening: Mutex<Option<Listening>>,
    /// The microphone's level in each mix.
    mic: MixControls,
    /// The microphone's level in each mix the user defined, as `f32` bits.
    mic_sends: [AtomicU32; MAX_MIXES],
    /// The running path's sample rate, or 0 while no path holds the player.
    rate: AtomicU32,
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
    /// Whether the second version of a take is heard.
    check_second: AtomicBool,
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
    pub channel: u64,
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

/// Whether a chain does anything: a channel without one needs no processor.
fn has_effects(chain: &ChainConfig) -> bool {
    !chain.bypassed && chain.effects.iter().any(|effect| effect.enabled)
}

fn new_channel(key: u64, mix: MixLevels, gain: f32) -> (Box<Channel>, ChannelHandle) {
    let mix = mix.clamped();
    let controls = Arc::new(ChannelControls {
        gain: AtomicU32::new(gain.to_bits()),
        muted: AtomicBool::new(false),
        mix: MixControls::new(mix),
        sends: std::array::from_fn(|_| AtomicU32::new(0)),
        peak: AtomicU32::new(0),
    });
    let channel = Box::new(Channel {
        key,
        controls: Arc::clone(&controls),
        buffer: vec![0.0; CHANNEL_FRAMES * ENGINE_CHANNELS].into_boxed_slice(),
        processor: None,
        chain_rate: 0,
        pending: None,
        level: gain,
        sent: mix,
        sent_extra: [0.0; MAX_MIXES],
        quiet: usize::MAX / 2,
        fed: false,
        sounding: false,
    });
    (channel, ChannelHandle { key, controls })
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    /// The process's bus.
    pub fn get() -> &'static Bus {
        static BUS: OnceLock<Bus> = OnceLock::new();
        BUS.get_or_init(Bus::new)
    }

    /// A bus of its own, with the soundboard and the default app group. The
    /// audio path uses [`Bus::get`]; tests make their own.
    pub fn new() -> Self {
        let (commands, inbox) = RingBuffer::new(COMMANDS);
        let (graveyard, retired) = RingBuffer::new(RETIRED);
        let mut channels = Vec::with_capacity(MAX_CHANNELS);
        let mut entries = Vec::with_capacity(MAX_CHANNELS);
        for (key, mix) in [(SOUNDBOARD, MixLevels::BOTH), (APPS, MixLevels::STREAM)] {
            let (channel, handle) = new_channel(key, mix, 1.0);
            channels.push(channel);
            entries.push(ChannelEntry {
                handle,
                chain: ChainConfig::default(),
                sent_rate: 0,
                retired: None,
            });
        }
        Bus {
            commands: Mutex::new(commands),
            retired: Mutex::new(retired),
            player: Mutex::new(Some(Player {
                commands: inbox,
                retired: graveyard,
                voices: Vec::with_capacity(MAX_VOICES),
                sources: Vec::with_capacity(MAX_SOURCES),
                channels,
                check: None,
                tap: None,
                rate: 0,
                heard: vec![0.0; CHANNEL_FRAMES * ENGINE_CHANNELS].into_boxed_slice(),
                extra: vec![0.0; MAX_MIXES * CHANNEL_FRAMES * ENGINE_CHANNELS].into_boxed_slice(),
                mic: MixLevels::BOTH,
                mic_extra: [0.0; MAX_MIXES],
            })),
            channels: Mutex::new(entries),
            listening: Mutex::new(None),
            mic: MixControls::new(MixLevels::BOTH),
            mic_sends: std::array::from_fn(|_| AtomicU32::new(0)),
            rate: AtomicU32::new(0),
            slots: std::array::from_fn(|_| AtomicU64::new(0)),
            progress: std::array::from_fn(|_| AtomicU32::new(0)),
            check_phase: AtomicU32::new(Phase::Idle.to_bits()),
            check_position: AtomicU64::new(0),
            check_frames: AtomicU64::new(0),
            check_rate: AtomicU32::new(0),
            check_peak: AtomicU32::new(0),
            check_second: AtomicBool::new(false),
        }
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

    /// Frees what the audio thread is done with. Asking what plays and sending
    /// a command do this too.
    pub fn collect(&self) {
        {
            let mut retired = lock(&self.retired);
            while retired.pop().is_ok() {}
        }
        for entry in lock(&self.channels).iter_mut() {
            if let Some(retired) = &mut entry.retired {
                while retired.pop().is_ok() {}
            }
        }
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

    /// The soundboard's level: its channel's.
    pub fn set_volume(&self, gain: f32) {
        if let Some(channel) = self.channel(SOUNDBOARD) {
            channel.set_gain(gain);
        }
    }

    pub fn volume(&self) -> f32 {
        self.channel(SOUNDBOARD)
            .map_or(1.0, |channel| channel.gain())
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

    /// Adds an app's sound at `rate` to the default app group.
    pub fn attach(&self, key: u64, rate: u32) -> Result<(SourceInput, SourceHandle), String> {
        self.attach_to(key, rate, APPS, SOURCE_TARGET_MS)
    }

    /// Adds a sound at `rate` to `channel` (the default app group when there
    /// is no such channel), held `target_ms` before it plays. Its capture
    /// thread pushes into the returned input; it plays only while the path
    /// runs at that rate.
    pub fn attach_to(
        &self,
        key: u64,
        rate: u32,
        channel: u64,
        target_ms: u32,
    ) -> Result<(SourceInput, SourceHandle), String> {
        // Half a second of room: far more than the mix ever leaves waiting.
        let capacity = (rate as usize / 2).max(1024) * ENGINE_CHANNELS;
        let (producer, ring) = RingBuffer::new(capacity);
        let gain = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let level = Arc::new(AtomicU32::new(0));
        let target = (rate as u64 * u64::from(target_ms.clamp(5, 200)) / 1000) as usize;
        self.send(Command::Attach(Box::new(Source {
            key,
            channel,
            rate,
            ring,
            gain: Arc::clone(&gain),
            level: Arc::clone(&level),
            primed: false,
            target,
            ceiling: target * 4,
        })))?;
        Ok((
            SourceInput { producer },
            SourceHandle {
                key,
                rate,
                channel,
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

    /// Hands over two versions of a sound, made at the running rate, to be
    /// played as a recorded take is. It replaces any check under way.
    pub fn offer_check(&self, rate: u32, first: Vec<f32>, second: Vec<f32>) -> Result<(), String> {
        if self.rate() != Some(rate) {
            return Err("audio was started again at another rate, so record again".into());
        }
        let take = Take::of(rate, first, second).ok_or("the two versions don't fit together")?;
        self.check_position.store(0, Ordering::Relaxed);
        self.check_frames
            .store(take.frames() as u64, Ordering::Relaxed);
        self.check_rate.store(rate, Ordering::Relaxed);
        self.check_peak.store(0, Ordering::Relaxed);
        self.set_check(Phase::Recorded);
        self.send(Command::CheckRecord(Box::new(take)))
            .inspect_err(|_| self.set_check(Phase::Stopped))
    }

    /// Lets the second version of a take be heard, or the first again.
    pub fn compare_check(&self, second: bool) {
        self.check_second.store(second, Ordering::Relaxed);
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
    /// The channel `key`, if there is one.
    pub fn channel(&self, key: u64) -> Option<ChannelHandle> {
        lock(&self.channels)
            .iter()
            .find(|entry| entry.handle.key == key)
            .map(|entry| entry.handle.clone())
    }

    /// The microphone's level in each mix.
    pub fn set_mic_mix(&self, levels: MixLevels) {
        self.mic.store(levels);
    }

    pub fn mic_mix(&self) -> MixLevels {
        self.mic.load()
    }

    /// The microphone's level in the user's mix in `slot` (0 to 1). A slot
    /// past [`MAX_MIXES`] is ignored.
    pub fn set_mic_send(&self, slot: usize, level: f32) {
        if let Some(send) = self.mic_sends.get(slot) {
            send.store(send_level(level).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn mic_send(&self, slot: usize) -> f32 {
        self.mic_sends
            .get(slot)
            .map_or(0.0, |send| f32::from_bits(send.load(Ordering::Relaxed)))
    }

    /// Takes every level out of the user's mix in `slot`, so a mix that
    /// takes the slot next starts from nothing.
    pub fn clear_slot(&self, slot: usize) {
        self.set_mic_send(slot, 0.0);
        for entry in lock(&self.channels).iter() {
            entry.handle.set_send(slot, 0.0);
        }
    }

    /// Adds channel `key`, heard in each mix at `mix`, or returns it (with
    /// its mix levels as they are) when it is there. A new channel has its
    /// levels before the audio thread sees it, so no mix hears it by mistake.
    pub fn add_channel(&self, key: u64, mix: MixLevels) -> Result<ChannelHandle, String> {
        if let Some(handle) = self.channel(key) {
            return Ok(handle);
        }
        if lock(&self.channels).len() >= MAX_CHANNELS {
            return Err(format!("yap mixes at most {MAX_CHANNELS} channels"));
        }
        let (channel, handle) = new_channel(key, mix, 1.0);
        self.send(Command::AddChannel(channel))?;
        lock(&self.channels).push(ChannelEntry {
            handle: handle.clone(),
            chain: ChainConfig::default(),
            sent_rate: 0,
            retired: None,
        });
        Ok(handle)
    }

    /// Removes channel `key`. The soundboard and the default app group stay;
    /// sounds still sent to a removed channel play through the default app group.
    pub fn remove_channel(&self, key: u64) {
        if key == SOUNDBOARD || key == APPS {
            return;
        }
        if self.send(Command::RemoveChannel(key)).is_ok() {
            lock(&self.channels).retain(|entry| entry.handle.key != key);
        }
    }

    /// Sets channel `key`'s chain (built-in effects; plugins pass through).
    /// It runs as soon as audio does, and follows the path to a new rate.
    pub fn set_channel_chain(&self, key: u64, chain: &ChainConfig) -> Result<(), String> {
        chain.validate()?;
        let rate = self.rate();
        let message = {
            let mut channels = lock(&self.channels);
            let entry = channels
                .iter_mut()
                .find(|entry| entry.handle.key == key)
                .ok_or("there is no such channel")?;
            entry.chain = chain.clone();
            match rate {
                Some(rate) => Self::chain_message(entry, rate)?,
                None => None,
            }
        };
        match message {
            Some(message) => self.send(Command::Chain(key, message)),
            None => Ok(()),
        }
    }

    /// Sends each channel's chain again when the path runs at another rate
    /// than it was made for. Call it now and then from the control side.
    pub fn refresh_chains(&self) {
        let Some(rate) = self.rate() else { return };
        let messages: Vec<(u64, ChainMessage)> = {
            let mut channels = lock(&self.channels);
            channels
                .iter_mut()
                .filter(|entry| entry.sent_rate != rate)
                .filter_map(|entry| {
                    Self::chain_message(entry, rate)
                        .ok()
                        .flatten()
                        .map(|message| (entry.handle.key, message))
                })
                .collect()
        };
        for (key, message) in messages {
            let _ = self.send(Command::Chain(key, message));
        }
    }

    /// Works out the spectrum of what plays into channel `key`, before its
    /// effects, level and mute, or of nothing. Read it with [`Bus::spectrum`].
    pub fn listen(&self, key: Option<u64>) {
        let mut listening = lock(&self.listening);
        if listening.as_ref().map(|l| l.key) == key {
            return;
        }
        *listening = key.map(|key| Listening {
            key,
            rate: 0,
            analyzer: None,
        });
        if key.is_none() {
            let _ = self.send(Command::ListenStop);
        }
    }

    /// Hands `read` the newest spectrum of the channel listened to, or `None`
    /// while there is none. Call it at the display rate.
    pub fn spectrum(&self, read: impl FnOnce(Option<&AnalysisFrame>)) {
        let mut listening = lock(&self.listening);
        let (Some(listening), Some(rate)) = (listening.as_mut(), self.rate()) else {
            return read(None);
        };
        if listening.rate != rate {
            let (tap, analyzer) = analysis(rate);
            if self
                .send(Command::Listen(listening.key, Box::new(tap)))
                .is_err()
            {
                return read(None);
            }
            listening.rate = rate;
            listening.analyzer = Some(analyzer);
        }
        read(listening.analyzer.as_mut().map(|a| a.update()));
    }

    /// What to send for `entry`'s chain at `rate`: a new processor when it
    /// has none at this rate, an edit when it has one, nothing when it has
    /// none and needs none.
    fn chain_message(entry: &mut ChannelEntry, rate: u32) -> Result<Option<ChainMessage>, String> {
        if entry.sent_rate == rate {
            let update: ChainUpdate = entry.chain.prepare(rate)?.into();
            return Ok(Some(ChainMessage::Update(rate, Box::new(Some(update)))));
        }
        if !has_effects(&entry.chain) {
            entry.sent_rate = 0;
            return Ok(None);
        }
        let (producer, consumer) = RingBuffer::new(CHAIN_RETIRED);
        let processor = ChainProcessor::new(entry.chain.prepare(rate)?, rate)
            .with_retired(producer)
            .with_scope(entry.handle.key);
        entry.sent_rate = rate;
        entry.retired = Some(consumer);
        Ok(Some(ChainMessage::New(rate, Box::new(processor))))
    }
}

/// The audio side of the bus. Only one thread holds it at a time.
// Boxed so voices, sources and channels move in and out of the audio thread
// without allocating or freeing there.
#[allow(clippy::vec_box)]
pub struct Player {
    commands: Consumer<Command>,
    retired: Producer<Retired>,
    voices: Vec<Box<Voice>>,
    sources: Vec<Box<Source>>,
    check: Option<Box<Take>>,
    channels: Vec<Box<Channel>>,
    /// The channel listened to and where its sound is copied.
    tap: Option<(u64, Box<AnalysisTap>)>,
    rate: u32,
    /// The monitor's mix of one piece, made with the player.
    heard: Box<[f32]>,
    /// The user's mixes of one piece, one after another by slot.
    extra: Box<[f32]>,
    /// The microphone's mix levels reached at the end of the last piece.
    mic: MixLevels,
    /// Its levels in the user's mixes reached at the end of the last piece.
    mic_extra: [f32; MAX_MIXES],
}

impl Player {
    fn retire(retired: &mut Producer<Retired>, item: Retired) {
        // A full ring frees here; the control side drains it on every request.
        let _ = retired.push(item);
    }

    fn take_commands(&mut self, bus: &Bus) {
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Play(voice) => {
                    if voice.rate != self.rate {
                        Self::retire(&mut self.retired, Retired::Voice(voice));
                        continue;
                    }
                    if self.voices.len() == MAX_VOICES {
                        let oldest = self.voices.remove(0);
                        Self::retire(&mut self.retired, Retired::Voice(oldest));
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
                        Self::retire(&mut self.retired, Retired::Source(old));
                    } else if self.sources.len() < MAX_SOURCES {
                        self.sources.push(source);
                    } else {
                        Self::retire(&mut self.retired, Retired::Source(source));
                    }
                }
                Command::Detach(key) => {
                    if let Some(index) = self.sources.iter().position(|s| s.key == key) {
                        let old = self.sources.swap_remove(index);
                        Self::retire(&mut self.retired, Retired::Source(old));
                    }
                }
                Command::CheckRecord(take) => {
                    if let Some(old) = self.check.take() {
                        Self::retire(&mut self.retired, Retired::Take(old));
                    }
                    if take.rate() == self.rate {
                        bus.set_check(if take.is_full() {
                            Phase::Recorded
                        } else {
                            Phase::Recording
                        });
                        self.check = Some(take);
                    } else {
                        Self::retire(&mut self.retired, Retired::Take(take));
                        bus.set_check(Phase::Stopped);
                    }
                }
                Command::CheckPlay => {
                    if let Some(take) = &mut self.check
                        && take.start_playing()
                    {
                        bus.check_position.store(0, Ordering::Relaxed);
                        bus.set_check(Phase::Playing);
                    }
                }
                Command::CheckStop => self.end_check(bus, Phase::Stopped),
                Command::AddChannel(channel) => {
                    if let Some(index) = self.channels.iter().position(|c| c.key == channel.key) {
                        let old = std::mem::replace(&mut self.channels[index], channel);
                        self.retire_channel(old);
                    } else if self.channels.len() < MAX_CHANNELS {
                        self.channels.push(channel);
                    } else {
                        self.retire_channel(channel);
                    }
                }
                Command::RemoveChannel(key) => {
                    if let Some(index) = self.channels.iter().position(|c| c.key == key) {
                        // `remove`, not `swap_remove`: the order is the mixing order.
                        let old = self.channels.remove(index);
                        self.retire_channel(old);
                    }
                }
                Command::Chain(key, message) => self.set_chain(key, message),
                Command::Listen(key, tap) => {
                    if let Some((_, old)) = self.tap.replace((key, tap)) {
                        Self::retire(&mut self.retired, Retired::Tap(old));
                    }
                }
                Command::ListenStop => {
                    if let Some((_, old)) = self.tap.take() {
                        Self::retire(&mut self.retired, Retired::Tap(old));
                    }
                }
            }
        }
    }

    fn retire_channel(&mut self, mut channel: Box<Channel>) {
        if let Some(processor) = channel.processor.take() {
            Self::retire(&mut self.retired, Retired::Processor(processor));
        }
        if let Some(pending) = channel.pending.take() {
            Self::retire(&mut self.retired, Retired::Update(pending));
        }
        Self::retire(&mut self.retired, Retired::Channel(channel));
    }

    fn set_chain(&mut self, key: u64, message: ChainMessage) {
        let rate = self.rate;
        let Some(channel) = self.channels.iter_mut().find(|c| c.key == key) else {
            match message {
                ChainMessage::New(_, processor) => {
                    Self::retire(&mut self.retired, Retired::Processor(processor));
                }
                ChainMessage::Update(_, update) => {
                    Self::retire(&mut self.retired, Retired::Update(update));
                }
            }
            return;
        };
        match message {
            ChainMessage::New(at, processor) if at == rate => {
                if let Some(old) = channel.processor.replace(processor) {
                    Self::retire(&mut self.retired, Retired::Processor(old));
                }
                channel.chain_rate = at;
                if let Some(old) = channel.pending.take() {
                    Self::retire(&mut self.retired, Retired::Update(old));
                }
            }
            ChainMessage::Update(at, update)
                if at == channel.chain_rate && channel.processor.is_some() =>
            {
                // A newer edit replaces one still waiting for its turn.
                if let Some(old) = channel.pending.replace(update) {
                    Self::retire(&mut self.retired, Retired::Update(old));
                }
            }
            ChainMessage::New(_, processor) => {
                Self::retire(&mut self.retired, Retired::Processor(processor));
            }
            ChainMessage::Update(_, update) => {
                Self::retire(&mut self.retired, Retired::Update(update));
            }
        }
    }

    /// Lets the sound check's take go, if there is one, ending in `phase`.
    fn end_check(&mut self, bus: &Bus, phase: Phase) {
        if let Some(take) = self.check.take() {
            Self::retire(&mut self.retired, Retired::Take(take));
            bus.set_check(phase);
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
        if !take.play(out, bus.check_second.load(Ordering::Relaxed)) {
            return false;
        }
        bus.check_position
            .store(take.played() as u64, Ordering::Relaxed);
        if take.finished() {
            self.end_check(bus, Phase::Done);
        }
        true
    }

    fn set_rate(&mut self, bus: &Bus, rate: u32) {
        if self.rate == rate {
            return;
        }
        self.rate = rate;
        // Clips were made for the old rate; apps are attached again and
        // chains sent again by the control side. Until then a channel's
        // chain made for another rate is left out (see `render`).
        while let Some(voice) = self.voices.pop() {
            Self::retire(&mut self.retired, Retired::Voice(voice));
        }
        // So was a sound check.
        self.end_check(bus, Phase::Stopped);
    }

    /// Makes the mixes from `stereo`, the processed microphone, and the
    /// channels, a piece at a time. The monitor's mix of each piece goes to
    /// `out` as [`MixOut::Monitor`] (`true` with the first piece), then the
    /// mix of each of the user's mixes whose bit is set in `wanted`, as
    /// [`MixOut::Extra`]; then the stream's mix replaces `stereo`. With
    /// `early` (the microphone as the monitor hears it, as long as `stereo`),
    /// the monitor's mix starts from it instead. The user's mixes start from
    /// the whole chain, as the stream does.
    fn mix(
        &mut self,
        bus: &Bus,
        stereo: &mut [f32],
        early: Option<&[f32]>,
        wanted: u32,
        out: &mut dyn FnMut(MixOut, &[f32], bool),
    ) {
        self.take_commands(bus);
        let mic = bus.mic.load().clamped();
        let mut mic_extra = [0.0f32; MAX_MIXES];
        for (level, send) in mic_extra.iter_mut().zip(&bus.mic_sends) {
            *level = send_level(f32::from_bits(send.load(Ordering::Relaxed)));
        }
        let mut first = true;
        const PIECE: usize = CHANNEL_FRAMES * ENGINE_CHANNELS;
        for (index, piece) in stereo.chunks_mut(PIECE).enumerate() {
            let len = piece.len();
            self.render(len);
            let targets = self.mix_targets();
            let sends = self.send_targets();

            // What you hear: the microphone (or its early copy) and each
            // channel at its monitor level.
            let heard = &mut self.heard[..len];
            let source = match early {
                Some(early) => &early[index * PIECE..index * PIECE + len],
                None => &*piece,
            };
            copy_ramped(heard, source, self.mic.monitor, mic.monitor);
            for (channel, target) in self.channels.iter().zip(&targets) {
                if channel.sounding {
                    add_ramped(
                        heard,
                        &channel.buffer[..len],
                        channel.sent.monitor,
                        target.monitor,
                    );
                }
            }
            out(MixOut::Monitor, heard, first);

            // Each of the user's mixes that some output plays: the whole
            // chain's microphone and each channel at its level in it.
            for slot in 0..MAX_MIXES {
                if wanted & (1 << slot) == 0 {
                    continue;
                }
                let mix = &mut self.extra[slot * PIECE..slot * PIECE + len];
                copy_ramped(mix, piece, self.mic_extra[slot], mic_extra[slot]);
                for (channel, target) in self.channels.iter().zip(&sends) {
                    if channel.sounding {
                        add_ramped(
                            mix,
                            &channel.buffer[..len],
                            channel.sent_extra[slot],
                            target[slot],
                        );
                    }
                }
                out(MixOut::Extra(slot), mix, first);
            }

            // What the stream hears, in place.
            scale_ramped(piece, self.mic.stream, mic.stream);
            for (channel, target) in self.channels.iter().zip(&targets) {
                if channel.sounding {
                    add_ramped(
                        piece,
                        &channel.buffer[..len],
                        channel.sent.stream,
                        target.stream,
                    );
                }
            }

            // A mix nobody plays jumps to its levels: nothing hears the step.
            self.mic = mic;
            self.mic_extra = mic_extra;
            for ((channel, target), send) in self.channels.iter_mut().zip(targets).zip(sends) {
                channel.sent = target;
                channel.sent_extra = send;
            }
            first = false;
        }
        self.report(bus);
    }

    /// Each channel's mix levels as the control side last set them, in the
    /// channels' order. A fixed array: nothing is allocated.
    fn mix_targets(&self) -> [MixLevels; MAX_CHANNELS] {
        let mut targets = [MixLevels::STREAM; MAX_CHANNELS];
        for (target, channel) in targets.iter_mut().zip(&self.channels) {
            *target = channel.controls.mix.load().clamped();
        }
        targets
    }

    /// Each channel's levels in the user's mixes, likewise.
    fn send_targets(&self) -> [[f32; MAX_MIXES]; MAX_CHANNELS] {
        let mut targets = [[0.0; MAX_MIXES]; MAX_CHANNELS];
        for (target, channel) in targets.iter_mut().zip(&self.channels) {
            for (level, send) in target.iter_mut().zip(&channel.controls.sends) {
                *level = send_level(f32::from_bits(send.load(Ordering::Relaxed)));
            }
        }
        targets
    }

    /// Fills each channel's buffer with `len` samples: what plays into it,
    /// through its chain, at its level.
    fn render(&mut self, len: usize) {
        let frames = len / ENGINE_CHANNELS;
        let rate = self.rate;
        for channel in &mut self.channels {
            channel.buffer[..len].fill(0.0);
            channel.fed = false;
        }
        if !self.voices.is_empty()
            && let Some(channel) = self.channels.iter_mut().find(|c| c.key == SOUNDBOARD)
        {
            mix_voices(
                &mut self.voices,
                &mut self.retired,
                rate,
                &mut channel.buffer[..len],
            );
            channel.fed = true;
        }
        for source in &mut self.sources {
            if source.rate != rate {
                continue;
            }
            let index = self
                .channels
                .iter()
                .position(|c| c.key == source.channel)
                .or_else(|| self.channels.iter().position(|c| c.key == APPS));
            let Some(channel) = index.map(|index| &mut self.channels[index]) else {
                continue;
            };
            if mix_source(source, &mut channel.buffer[..len]) {
                channel.fed = true;
            }
        }
        if let Some((key, tap)) = &mut self.tap
            && let Some(channel) = self.channels.iter().find(|c| c.key == *key)
        {
            tap.input(&channel.buffer[..len]);
        }
        let tail = (rate as usize * TAIL_MS as usize / 1000).max(1);
        for channel in &mut self.channels {
            channel.quiet = if channel.fed {
                0
            } else {
                channel.quiet.saturating_add(frames)
            };
            let buffer = &mut channel.buffer[..len];
            let mut sounding = channel.fed;
            if channel.chain_rate == rate
                && let Some(processor) = &mut channel.processor
            {
                if processor.can_update()
                    && let Some(mut pending) = channel.pending.take()
                {
                    if let Some(update) = pending.take() {
                        processor.apply(update);
                    }
                    let _ = self.retired.push(Retired::Update(pending));
                }
                if channel.quiet < tail || !processor.can_update() {
                    processor.process(buffer);
                    sounding = true;
                }
            }
            let target = if channel.controls.muted.load(Ordering::Relaxed) {
                0.0
            } else {
                f32::from_bits(channel.controls.gain.load(Ordering::Relaxed))
            };
            channel.sounding = sounding;
            if !sounding {
                channel.level = target;
                continue;
            }
            // The level ramps across the piece, so moving it never clicks.
            let step = (target - channel.level) / frames.max(1) as f32;
            let mut level = channel.level;
            let mut peak = 0.0f32;
            for frame in buffer.as_chunks_mut::<2>().0 {
                level += step;
                frame[0] *= level;
                frame[1] *= level;
                peak = peak.max(frame[0].abs()).max(frame[1].abs());
            }
            channel.level = target;
            channel
                .controls
                .peak
                .fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
    }

    /// Publishes which clips play and how far each is.
    fn report(&self, bus: &Bus) {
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
}

/// Adds the playing clips to `stereo`; finished ones are retired.
#[allow(clippy::vec_box)]
fn mix_voices(
    voices: &mut Vec<Box<Voice>>,
    retired: &mut Producer<Retired>,
    rate: u32,
    stereo: &mut [f32],
) {
    let fade = fade_frames(rate);
    let frames = stereo.len() / ENGINE_CHANNELS;
    let mut index = 0;
    while index < voices.len() {
        let voice = &mut voices[index];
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
            let gain = voice.gain * envelope;
            let at = voice.pos * ENGINE_CHANNELS;
            frame[0] += voice.samples[at] * gain;
            frame[1] += voice.samples[at + 1] * gain;
            voice.pos += 1;
        }
        if done || voice.pos >= voice.end {
            let voice = voices.remove(index);
            Player::retire(retired, Retired::Voice(voice));
        } else {
            index += 1;
        }
    }
}

/// Adds one source's waiting sound to `stereo`. Returns whether it played.
fn mix_source(source: &mut Source, stereo: &mut [f32]) -> bool {
    let frames = stereo.len() / ENGINE_CHANNELS;
    let mut available = source.ring.slots() / ENGINE_CHANNELS;
    if !source.primed {
        if available < source.target {
            return false;
        }
        source.primed = true;
    }
    if available > source.ceiling {
        let skip = available - source.target;
        if let Ok(chunk) = source.ring.read_chunk(skip * ENGINE_CHANNELS) {
            chunk.commit_all();
        }
        available = source.target;
    }
    let take = available.min(frames);
    if take < frames {
        // Ran dry: wait for a full cushion again before playing on.
        source.primed = false;
    }
    if take == 0 {
        return false;
    }
    let gain = f32::from_bits(source.gain.load(Ordering::Relaxed));
    let Ok(chunk) = source.ring.read_chunk(take * ENGINE_CHANNELS) else {
        return false;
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
    true
}

/// The gain for each frame of a piece of `frames`, moving in a straight line
/// from `start` (the last piece's end) to `end`.
fn ramp(start: f32, end: f32, frames: usize) -> impl Iterator<Item = f32> {
    let step = (end - start) / frames.max(1) as f32;
    (1..=frames).map(move |n| {
        if n == frames {
            end
        } else {
            start + step * n as f32
        }
    })
}

/// Writes `from` into `into` at a gain ramping from `start` to `end`. At a
/// steady 1 it is a copy, at a steady 0 silence.
fn copy_ramped(into: &mut [f32], from: &[f32], start: f32, end: f32) {
    if start == end {
        if end == 1.0 {
            into.copy_from_slice(from);
        } else if end == 0.0 {
            into.fill(0.0);
        } else {
            for (out, &sample) in into.iter_mut().zip(from) {
                *out = sample * end;
            }
        }
        return;
    }
    let frames = into.len() / ENGINE_CHANNELS;
    let pairs = into
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(from.as_chunks::<2>().0);
    for ((out, sample), gain) in pairs.zip(ramp(start, end, frames)) {
        out[0] = sample[0] * gain;
        out[1] = sample[1] * gain;
    }
}

/// Scales `buffer` in place by a gain ramping from `start` to `end`. A steady
/// 1 leaves it as it is, bit for bit.
fn scale_ramped(buffer: &mut [f32], start: f32, end: f32) {
    if start == end {
        if end != 1.0 {
            for sample in buffer.iter_mut() {
                *sample *= end;
            }
        }
        return;
    }
    let frames = buffer.len() / ENGINE_CHANNELS;
    for (frame, gain) in buffer
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(ramp(start, end, frames))
    {
        frame[0] *= gain;
        frame[1] *= gain;
    }
}

/// Adds `from` into `into` at a gain ramping from `start` to `end`. A steady
/// 0 adds nothing and costs nothing; a steady 1 is a plain add.
fn add_ramped(into: &mut [f32], from: &[f32], start: f32, end: f32) {
    if start == end {
        if end == 1.0 {
            for (out, &sample) in into.iter_mut().zip(from) {
                *out += sample;
            }
        } else if end != 0.0 {
            for (out, &sample) in into.iter_mut().zip(from) {
                *out += sample * end;
            }
        }
        return;
    }
    let frames = into.len() / ENGINE_CHANNELS;
    let pairs = into
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(from.as_chunks::<2>().0);
    for ((out, sample), gain) in pairs.zip(ramp(start, end, frames)) {
        out[0] += sample[0] * gain;
        out[1] += sample[1] * gain;
    }
}

fn fade_frames(rate: u32) -> usize {
    ((rate * FADE_MS / 1000) as usize).max(1)
}

/// What a running path holds while it runs: the bus's player, once free.
/// Dropping it hands the player back.
pub struct Seat {
    bus: &'static Bus,
    player: Option<Player>,
    rate: u32,
}

impl Seat {
    pub fn new(rate: u32) -> Self {
        Self::on(Bus::get(), rate)
    }

    /// A seat at `bus`, for tests with a bus of their own.
    pub fn on(bus: &'static Bus, rate: u32) -> Self {
        let mut seat = Self {
            bus,
            player: None,
            rate,
        };
        seat.claim();
        seat
    }

    /// Takes the player if no other path holds it. Never blocks.
    fn claim(&mut self) {
        if self.player.is_some() {
            return;
        }
        if let Ok(mut slot) = self.bus.player.try_lock()
            && let Some(mut player) = slot.take()
        {
            player.set_rate(self.bus, self.rate);
            self.bus.rate.store(self.rate, Ordering::Relaxed);
            self.player = Some(player);
        }
    }

    /// Records the processed block into a sound check, if one is recording.
    /// Call right after the effects, before [`Seat::mix`].
    pub fn record(&mut self, stereo: &[f32]) {
        self.claim();
        if let Some(player) = &mut self.player {
            player.take_commands(self.bus);
            player.record_check(self.bus, stereo);
        }
    }

    /// While a sound check plays, fills `out` (the same length as the
    /// processed block) with it and returns true: the monitor then hears
    /// `out` instead of the live sound. Call once per block, monitor or not,
    /// so playback keeps time.
    pub fn check_playback(&mut self, out: &mut [f32]) -> bool {
        match &mut self.player {
            Some(player) => player.play_check(self.bus, out),
            None => false,
        }
    }

    /// Makes the two mixes of the processed block and the channels. `monitor`
    /// gets the monitor's mix (in pieces, `true` with the first); the block
    /// becomes the stream's mix. Without the player the monitor gets the
    /// block as it is, and the block stays as it is.
    pub fn mix(&mut self, stereo: &mut [f32], monitor: impl FnMut(&[f32], bool)) {
        self.mix_heard(stereo, None, monitor);
    }

    /// Like [`Seat::mix`], but the monitor's mix starts from `early` (the
    /// microphone from an earlier point of the chain, as long as `stereo`)
    /// in place of the processed block. The block itself, which the stream
    /// hears, is mixed as [`Seat::mix`] mixes it.
    pub fn mix_heard(
        &mut self,
        stereo: &mut [f32],
        early: Option<&mut [f32]>,
        mut monitor: impl FnMut(&[f32], bool),
    ) {
        self.mix_all(stereo, early, 0, |_, piece, first| monitor(piece, first));
    }

    /// Like [`Seat::mix_heard`], and also makes each of the user's mixes
    /// whose slot's bit is set in `wanted`. `out` gets every piece with the
    /// mix it belongs to: the monitor's first, then the user's by slot.
    /// Without the player each wanted mix gets the block as it is, like the
    /// monitor: that lasts only an instant while another path restarts.
    pub fn mix_all(
        &mut self,
        stereo: &mut [f32],
        early: Option<&mut [f32]>,
        wanted: u32,
        mut out: impl FnMut(MixOut, &[f32], bool),
    ) {
        self.claim();
        match &mut self.player {
            Some(player) => player.mix(self.bus, stereo, early.as_deref(), wanted, &mut out),
            None => {
                out(
                    MixOut::Monitor,
                    early.map_or(&*stereo, |early| &*early),
                    true,
                );
                for slot in (0..MAX_MIXES).filter(|slot| wanted & (1 << slot) != 0) {
                    out(MixOut::Extra(slot), stereo, true);
                }
            }
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(mut player) = self.player.take() {
            let bus = self.bus;
            bus.rate.store(0, Ordering::Relaxed);
            while let Some(voice) = player.voices.pop() {
                Player::retire(&mut player.retired, Retired::Voice(voice));
            }
            player.end_check(bus, Phase::Stopped);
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

    fn new_bus() -> &'static Bus {
        Box::leak(Box::new(Bus::new()))
    }

    /// Runs one block of `frames` through the seat: what the main output and
    /// the monitor get.
    fn run(seat: &mut Seat, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let mut block = vec![0.0f32; frames * 2];
        let mut heard = Vec::with_capacity(frames * 2);
        seat.mix(&mut block, |piece, _| heard.extend_from_slice(piece));
        (block, heard)
    }

    fn gain_chain(gain_db: f32) -> ChainConfig {
        ChainConfig {
            bypassed: false,
            effects: vec![chain::EffectConfig {
                kind: chain::EffectKind::Gain,
                gain_db,
                ..chain::EffectConfig::default()
            }],
        }
    }

    #[test]
    fn the_bus_plays_clips_and_app_sound() {
        let bus = new_bus();
        assert!(bus.rate().is_none());
        let clip = Clip {
            rate: 48_000,
            samples: vec![0.25f32; 48_000 * 2].into(),
        };
        assert!(
            bus.play(1, &clip, 0, 48_000, 1.0).is_err(),
            "nothing plays while audio is stopped"
        );

        let mut seat = Seat::on(bus, 48_000);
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
        let (block, heard) = run(&mut seat, 512);
        // Fades in over 5 ms (240 frames), then plays at full level, on the
        // monitor too.
        assert!(block[0].abs() < 0.01);
        assert!((block[2 * 400] - 0.25).abs() < 1e-6);
        assert_eq!(heard, block);
        assert_eq!(bus.playing().len(), 1);
        assert_eq!(bus.playing()[0].0, 7);
        let (block, _) = run(&mut seat, 512);
        // 1,000 frames: it ended during the second block.
        assert!(block[2 * 500] == 0.0);
        assert!(bus.playing().is_empty());

        // Stopping fades out instead of cutting.
        bus.play(8, &clip, 0, 48_000, 1.0).unwrap();
        run(&mut seat, 512);
        bus.stop(None).unwrap();
        let (block, _) = run(&mut seat, 512);
        assert!(block[0] > 0.2 && block[2 * 300] == 0.0);
        assert!(bus.playing().is_empty());

        // App sound waits for its cushion, then plays at its gain, on the
        // main output only.
        let (mut input, handle) = bus.attach(3, 48_000).unwrap();
        handle.set_gain(0.5);
        input.push(&vec![0.5f32; 1_000 * 2]);
        let (block, _) = run(&mut seat, 512);
        assert!(block.iter().all(|&s| s == 0.0), "under the 40 ms cushion");
        input.push(&vec![0.5f32; 2_000 * 2]);
        let (block, heard) = run(&mut seat, 512);
        assert!(block.iter().all(|&s| (s - 0.25).abs() < 1e-6));
        assert!(heard.iter().all(|&s| s == 0.0), "the monitor would echo it");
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
        let seat = Seat::on(bus, 44_100);
        assert_eq!(bus.rate(), Some(44_100));
        drop(seat);
    }

    #[test]
    fn a_channel_can_be_listened_to_even_while_muted() {
        let bus = new_bus();
        let mut seat = Seat::on(bus, 48_000);
        let (mut input, _) = bus.attach(3, 48_000).unwrap();
        bus.channel(APPS).unwrap().set_muted(true);
        let loudest = |bus: &Bus| {
            let mut found = None;
            bus.spectrum(|frame| {
                found = frame.map(|f| {
                    (0..f.input.len())
                        .max_by(|a, b| f.input[*a].total_cmp(&f.input[*b]))
                        .map(|i| (crate::analysis::bin_frequency(i), f.input[i]))
                        .unwrap()
                });
            });
            found
        };
        assert!(loudest(bus).is_none(), "nothing is listened to yet");
        bus.listen(Some(APPS));
        loudest(bus);
        let tone: Vec<f32> = (0..9_600)
            .flat_map(|i| [(i as f32 * std::f32::consts::TAU * 440.0 / 48_000.0).sin() * 0.5; 2])
            .collect();
        let mut peak = None;
        for block in tone.chunks(480 * 2) {
            input.push(block);
            run(&mut seat, 480);
            peak = loudest(bus);
        }
        let (hz, db) = peak.unwrap();
        assert!(
            (hz / 440.0 - 1.0).abs() < 0.04 && db > -30.0,
            "{hz} Hz at {db} dB"
        );
        bus.listen(Some(SOUNDBOARD));
        loudest(bus);
        run(&mut seat, 480);
        assert!(loudest(bus).unwrap().1 < -100.0, "the soundboard is silent");
        bus.listen(None);
        assert!(loudest(bus).is_none());
    }

    #[test]
    fn a_channel_has_a_level_a_mute_and_a_meter() {
        let bus = new_bus();
        let mut seat = Seat::on(bus, 48_000);
        let (mut input, _) = bus.attach(3, 48_000).unwrap();
        input.push(&vec![0.5f32; 4_000 * 2]);
        let apps = bus.channel(APPS).unwrap();
        apps.set_gain(0.5);
        // The level ramps over the first block, then holds.
        let (block, _) = run(&mut seat, 256);
        assert!(block[0] > 0.25 && block[0] < 0.5, "ramping: {}", block[0]);
        assert!((block[511] - 0.25).abs() < 1e-6);
        apps.take_peak();
        let (block, _) = run(&mut seat, 256);
        assert!(block.iter().all(|&s| (s - 0.25).abs() < 1e-6));
        assert!((apps.take_peak() - 0.25).abs() < 1e-6);
        assert_eq!(apps.take_peak(), 0.0, "reading the meter clears it");

        // Muting fades out over one block too.
        apps.set_muted(true);
        run(&mut seat, 256);
        apps.take_peak();
        let (block, _) = run(&mut seat, 256);
        assert!(block.iter().all(|&s| s == 0.0));
        assert_eq!(apps.take_peak(), 0.0);

        // The soundboard's volume is its channel's level.
        bus.set_volume(0.5);
        assert_eq!(bus.channel(SOUNDBOARD).unwrap().gain(), 0.5);
        assert_eq!(bus.volume(), 0.5);
    }

    #[test]
    fn a_channel_runs_its_own_chain_and_follows_the_rate() {
        let bus = new_bus();
        // Set while audio is stopped: it starts with the path.
        bus.set_channel_chain(APPS, &gain_chain(-6.0206)).unwrap();
        let mut seat = Seat::on(bus, 48_000);
        bus.refresh_chains();
        let (mut input, _) = bus.attach(3, 48_000).unwrap();
        input.push(&vec![0.5f32; 8_000 * 2]);
        run(&mut seat, 256);
        let (block, _) = run(&mut seat, 256);
        assert!(
            block.iter().all(|&s| (s - 0.25).abs() < 1e-4),
            "halved by the chain: {}",
            block[0]
        );
        // An edit crossfades (5 ms), then holds.
        bus.set_channel_chain(APPS, &gain_chain(0.0)).unwrap();
        run(&mut seat, 512);
        let (block, _) = run(&mut seat, 256);
        assert!(block.iter().all(|&s| (s - 0.5).abs() < 1e-4));
        // A plugin or a bad value is refused.
        let mut bad = gain_chain(0.0);
        bad.effects[0].gain_db = 99.0;
        assert!(bus.set_channel_chain(APPS, &bad).is_err());
        assert!(bus.set_channel_chain(77, &gain_chain(0.0)).is_err());

        // At another rate the chain made for 48 kHz is left out until the
        // control side sends one for the new rate.
        bus.set_channel_chain(APPS, &gain_chain(-6.0206)).unwrap();
        drop(seat);
        let mut seat = Seat::on(bus, 44_100);
        let (mut input, _) = bus.attach(4, 44_100).unwrap();
        input.push(&vec![0.5f32; 8_000 * 2]);
        let (block, _) = run(&mut seat, 256);
        assert!(block.iter().all(|&s| (s - 0.5).abs() < 1e-4), "dry");
        bus.refresh_chains();
        run(&mut seat, 256);
        let (block, _) = run(&mut seat, 256);
        assert!(
            block.iter().all(|&s| (s - 0.25).abs() < 1e-4),
            "{}",
            block[0]
        );
    }

    #[test]
    fn the_second_input_is_monitored_and_groups_can_come_and_go() {
        let bus = new_bus();
        let mut seat = Seat::on(bus, 48_000);
        let input2 = bus.add_channel(SECOND_INPUT, MixLevels::BOTH).unwrap();
        assert_eq!(
            bus.add_channel(SECOND_INPUT, MixLevels::BOTH).unwrap().key,
            input2.key
        );
        let (mut voice, _) = bus.attach_to(10, 48_000, SECOND_INPUT, 10).unwrap();
        // 10 ms is 480 frames: a shorter cushion than an app's.
        voice.push(&vec![0.25f32; 600 * 2]);
        let (block, heard) = run(&mut seat, 256);
        assert!(block.iter().all(|&s| (s - 0.25).abs() < 1e-6));
        assert_eq!(heard, block, "the user hears the second input");
        bus.detach(10);

        // A group of its own; a sound in a group that goes away falls back to
        // the default group rather than going silent.
        let group = bus.add_channel(100, MixLevels::STREAM).unwrap();
        group.set_gain(0.5);
        let (mut app, _) = bus.attach_to(11, 48_000, 100, 40).unwrap();
        app.push(&vec![0.5f32; 4_000 * 2]);
        run(&mut seat, 256);
        let (block, heard) = run(&mut seat, 256);
        assert!(
            block.iter().all(|&s| (s - 0.25).abs() < 1e-6),
            "{}",
            block[0]
        );
        assert!(heard.iter().all(|&s| s == 0.0));
        bus.remove_channel(100);
        assert!(bus.channel(100).is_none());
        let (block, _) = run(&mut seat, 256);
        assert!(
            block.iter().all(|&s| (s - 0.5).abs() < 1e-6),
            "{}",
            block[0]
        );
        // The soundboard and the default group stay.
        bus.remove_channel(APPS);
        assert!(bus.channel(APPS).is_some());

        // Three are there: the soundboard, the default group and the input.
        for key in 200..200 + MAX_CHANNELS as u64 - 3 {
            bus.add_channel(key, MixLevels::STREAM).unwrap();
        }
        assert!(bus.add_channel(300, MixLevels::STREAM).is_err());
    }

    #[test]
    fn an_early_tap_reaches_the_monitor_with_the_monitored_channels_and_the_stream_is_unchanged() {
        let bus = new_bus();
        let mut seat = Seat::on(bus, 48_000);
        bus.add_channel(SECOND_INPUT, MixLevels::BOTH).unwrap();
        let (mut voice, _) = bus.attach_to(10, 48_000, SECOND_INPUT, 40).unwrap();
        let (mut app, _) = bus.attach_to(11, 48_000, APPS, 40).unwrap();
        // More than one piece, so each piece of the early copy is used in turn.
        let frames = CHANNEL_FRAMES + 100;
        voice.push(&vec![0.25f32; 3_000 * 2]);
        app.push(&vec![0.125f32; 3_000 * 2]);
        // The processed microphone, and the microphone from earlier in the chain.
        let mut block = vec![0.5f32; frames * 2];
        let mut early = vec![0.0625f32; frames * 2];
        let mut heard = Vec::new();
        let mut firsts = 0;
        seat.mix_heard(&mut block, Some(&mut early), |piece, first| {
            heard.extend_from_slice(piece);
            firsts += usize::from(first);
        });
        assert_eq!(firsts, 1);
        // The stream: the processed microphone and every channel.
        assert!(
            block.iter().all(|&s| (s - 0.875).abs() < 1e-6),
            "{}",
            block[0]
        );
        // The monitor: the early microphone and the monitored channel only.
        assert_eq!(heard.len(), block.len());
        assert!(
            heard.iter().all(|&s| (s - 0.3125).abs() < 1e-6),
            "{}",
            heard[0]
        );
        bus.detach(10);
        bus.detach(11);

        // Without a player, the monitor gets the early copy as it is.
        let other = new_bus();
        let mut held = Seat::on(other, 48_000);
        let mut idle = Seat::on(other, 48_000);
        let mut block = vec![0.5f32; 64];
        let mut early = vec![0.25f32; 64];
        let mut heard = Vec::new();
        idle.mix_heard(&mut block, Some(&mut early), |piece, _| {
            heard.extend_from_slice(piece)
        });
        assert!(heard.iter().all(|&s| s == 0.25));
        assert!(block.iter().all(|&s| s == 0.5));
        drop(idle);
        held.mix(&mut block, |_, _| {});
    }

    /// Runs a block of `frames` with the processed microphone at `mic`:
    /// what the stream and the monitor get.
    fn run_mic(seat: &mut Seat, frames: usize, mic: f32) -> (Vec<f32>, Vec<f32>) {
        run_with(seat, None, frames, mic)
    }

    /// Like [`run_mic`], first giving `app` as much sound as the block takes.
    fn run_with(
        seat: &mut Seat,
        app: Option<&mut SourceInput>,
        frames: usize,
        mic: f32,
    ) -> (Vec<f32>, Vec<f32>) {
        if let Some(app) = app {
            app.push(&vec![0.25f32; frames * 2]);
        }
        let mut block = vec![mic; frames * 2];
        let mut heard = Vec::with_capacity(frames * 2);
        seat.mix(&mut block, |piece, _| heard.extend_from_slice(piece));
        (block, heard)
    }

    fn all_near(samples: &[f32], value: f32) -> bool {
        samples.iter().all(|&s| (s - value).abs() < 1e-6)
    }

    /// What one block gives each mix: the stream, the monitor and each of
    /// the user's mixes in `wanted`, with how many pieces began a block.
    struct Mixed {
        stream: Vec<f32>,
        heard: Vec<f32>,
        extra: [Vec<f32>; MAX_MIXES],
        firsts: [usize; MAX_MIXES],
    }

    fn run_all(
        seat: &mut Seat,
        app: Option<&mut SourceInput>,
        frames: usize,
        mic: f32,
        wanted: u32,
    ) -> Mixed {
        if let Some(app) = app {
            app.push(&vec![0.25f32; frames * 2]);
        }
        let mut block = vec![mic; frames * 2];
        let mut heard = Vec::new();
        let mut extra: [Vec<f32>; MAX_MIXES] = Default::default();
        let mut firsts = [0; MAX_MIXES];
        seat.mix_all(
            &mut block,
            None,
            wanted,
            |which, piece, first| match which {
                MixOut::Monitor => heard.extend_from_slice(piece),
                MixOut::Extra(slot) => {
                    extra[slot].extend_from_slice(piece);
                    firsts[slot] += usize::from(first);
                }
            },
        );
        Mixed {
            stream: block,
            heard,
            extra,
            firsts,
        }
    }

    #[test]
    fn the_users_mixes_each_have_their_own_levels_and_cost_nothing_unplayed() {
        let bus = new_bus();
        let mut seat = Seat::on(bus, 48_000);
        let (mut app, _) = bus.attach(3, 48_000).unwrap();
        // Enough for the app's cushion, so it plays from the first block.
        app.push(&vec![0.25f32; 2_000 * 2]);
        let apps = bus.channel(APPS).unwrap();
        // A new mix hears nothing until its levels are set.
        assert_eq!(bus.mic_send(0), 0.0);
        assert_eq!(apps.send(0), 0.0);

        // Slot 0 is a chat mix: the voice alone. Slot 1 a recording: the
        // voice and the apps at half. Slot 2 is set but nothing plays it.
        bus.set_mic_send(0, 1.0);
        bus.set_mic_send(1, 1.0);
        apps.set_send(1, 0.5);
        bus.set_mic_send(2, 1.0);
        apps.set_send(2, 1.0);
        let wanted = 0b011;
        // The first block ramps up from nothing; after it, steady levels.
        run_all(&mut seat, Some(&mut app), 256, 0.5, wanted);
        let mixed = run_all(&mut seat, Some(&mut app), 256, 0.5, wanted);
        assert!(all_near(&mixed.stream, 0.75), "{}", mixed.stream[0]);
        assert!(all_near(&mixed.heard, 0.5), "{}", mixed.heard[0]);
        assert!(all_near(&mixed.extra[0], 0.5), "{}", mixed.extra[0][0]);
        assert!(all_near(&mixed.extra[1], 0.625), "{}", mixed.extra[1][0]);
        assert_eq!(mixed.extra[0].len(), 512);
        assert!(mixed.extra[2].is_empty() && mixed.extra[3].is_empty());
        assert_eq!(mixed.firsts, [1, 1, 0, 0]);

        // A change ramps across one block, so moving a fader never clicks.
        apps.set_send(0, 1.0);
        let mixed = run_all(&mut seat, Some(&mut app), 256, 0.5, wanted);
        let chat = &mixed.extra[0];
        assert!(chat[0] > 0.5 && chat[0] < 0.51, "ramping: {}", chat[0]);
        assert!((chat[511] - 0.75).abs() < 1e-6, "{}", chat[511]);
        // ...and leaves the other mixes alone.
        assert!(all_near(&mixed.stream, 0.75));
        assert!(all_near(&mixed.extra[1], 0.625));

        // A mix nobody played starts at its levels once an output plays it.
        let mixed = run_all(&mut seat, Some(&mut app), 256, 0.5, 0b100);
        assert!(all_near(&mixed.extra[2], 0.75), "{}", mixed.extra[2][0]);

        // Blocks longer than a piece are mixed in pieces; only the first
        // carries the block's start.
        let frames = CHANNEL_FRAMES * 2 + 10;
        let mixed = run_all(&mut seat, Some(&mut app), frames, 0.5, wanted);
        assert_eq!(mixed.extra[1].len(), frames * 2);
        assert_eq!(mixed.firsts, [1, 1, 0, 0]);
        assert!(all_near(&mixed.extra[1], 0.625));

        // Levels outside 0 to 1 are clamped; a slot past the last is ignored.
        apps.set_send(1, 7.0);
        bus.set_mic_send(1, f32::NAN);
        assert_eq!((apps.send(1), bus.mic_send(1)), (1.0, 0.0));
        apps.set_send(MAX_MIXES, 1.0);
        assert_eq!(apps.send(MAX_MIXES), 0.0);

        // Clearing a slot takes every level out of it, for the next mix.
        bus.clear_slot(2);
        assert_eq!((bus.mic_send(2), apps.send(2)), (0.0, 0.0));
        bus.detach(3);

        // Without a player, each wanted mix gets the block as it is.
        let other = new_bus();
        let mut held = Seat::on(other, 48_000);
        let mut idle = Seat::on(other, 48_000);
        let mut block = vec![0.5f32; 64];
        let mut got = Vec::new();
        idle.mix_all(&mut block, None, 0b1000, |which, piece, _| {
            got.push((which, piece[0]));
        });
        assert_eq!(got, [(MixOut::Monitor, 0.5), (MixOut::Extra(3), 0.5)]);
        drop(idle);
        held.mix(&mut block, |_, _| {});
    }

    #[test]
    fn each_mix_has_its_own_level_for_the_mic_and_every_channel() {
        let bus = new_bus();
        let mut seat = Seat::on(bus, 48_000);
        // The defaults are the fixed routing: the stream hears everything,
        // the monitor the mic and the soundboard but no app group.
        assert_eq!(bus.mic_mix(), MixLevels::BOTH);
        assert_eq!(bus.channel(SOUNDBOARD).unwrap().mix(), MixLevels::BOTH);
        assert_eq!(bus.channel(APPS).unwrap().mix(), MixLevels::STREAM);

        let (mut app, _) = bus.attach(3, 48_000).unwrap();
        app.push(&vec![0.25f32; 2_000 * 2]);
        let clip = Clip {
            rate: 48_000,
            samples: vec![0.125f32; 48_000 * 2].into(),
        };
        bus.play(1, &clip, 0, 48_000, 1.0).unwrap();
        // Past the clip's fade-in.
        run_with(&mut seat, Some(&mut app), 512, 0.5);
        let (stream, heard) = run_with(&mut seat, Some(&mut app), 256, 0.5);
        assert!(all_near(&stream, 0.875), "{}", stream[0]);
        assert!(all_near(&heard, 0.625), "{}", heard[0]);

        // Music to the monitor only, the soundboard to the stream at half,
        // and the voice out of the monitor: each mix on its own.
        let apps = bus.channel(APPS).unwrap();
        apps.set_mix(MixLevels {
            stream: 0.0,
            monitor: 1.0,
        });
        bus.channel(SOUNDBOARD).unwrap().set_mix(MixLevels {
            stream: 0.5,
            monitor: 1.0,
        });
        bus.set_mic_mix(MixLevels {
            stream: 1.0,
            monitor: 0.0,
        });
        // The change ramps over one block, so it never clicks.
        let (stream, heard) = run_with(&mut seat, Some(&mut app), 256, 0.5);
        assert!(
            stream[0] > 0.8 && stream[0] < 0.875,
            "ramping: {}",
            stream[0]
        );
        assert!((stream[511] - 0.5625).abs() < 1e-6, "{}", stream[511]);
        assert!((heard[511] - 0.375).abs() < 1e-6, "{}", heard[511]);
        let (stream, heard) = run_with(&mut seat, Some(&mut app), 256, 0.5);
        assert!(all_near(&stream, 0.5625), "{}", stream[0]);
        assert!(all_near(&heard, 0.375), "{}", heard[0]);

        // The voice out of the stream; levels outside 0 to 1 are clamped.
        bus.set_mic_mix(MixLevels {
            stream: -1.0,
            monitor: f32::NAN,
        });
        assert_eq!(
            bus.mic_mix(),
            MixLevels {
                stream: 0.0,
                monitor: 0.0
            }
        );
        apps.set_mix(MixLevels {
            stream: 3.0,
            monitor: 0.5,
        });
        assert_eq!(apps.mix().stream, 1.0);
        run_with(&mut seat, Some(&mut app), 256, 0.5);
        let (stream, heard) = run_with(&mut seat, Some(&mut app), 256, 0.5);
        assert!(all_near(&stream, 0.3125), "{}", stream[0]);
        assert!(all_near(&heard, 0.25), "{}", heard[0]);

        // The channel's own level still comes first, and the meter reads it
        // before either mix.
        apps.set_gain(0.5);
        run_with(&mut seat, Some(&mut app), 256, 0.0);
        apps.take_peak();
        let (stream, heard) = run_with(&mut seat, Some(&mut app), 256, 0.0);
        assert!(all_near(&stream, 0.1875), "{}", stream[0]);
        assert!(all_near(&heard, 0.1875), "{}", heard[0]);
        assert!((apps.take_peak() - 0.125).abs() < 1e-6);

        // A channel added with its levels is heard only where they say, from
        // its first block.
        bus.add_channel(
            SECOND_INPUT,
            MixLevels {
                stream: 0.0,
                monitor: 1.0,
            },
        )
        .unwrap();
        let (mut voice, _) = bus.attach_to(10, 48_000, SECOND_INPUT, 40).unwrap();
        voice.push(&vec![0.5f32; 2_000 * 2]);
        bus.detach(3);
        bus.stop(None).unwrap();
        run_mic(&mut seat, 256, 0.0);
        let (stream, heard) = run_mic(&mut seat, 256, 0.0);
        assert!(all_near(&stream, 0.0), "{}", stream[0]);
        assert!(all_near(&heard, 0.5), "{}", heard[0]);
    }

    #[test]
    fn ramps_end_on_their_target() {
        let mut buffer = vec![1.0f32; 8];
        scale_ramped(&mut buffer, 1.0, 0.0);
        assert_eq!(buffer, [0.75, 0.75, 0.5, 0.5, 0.25, 0.25, 0.0, 0.0]);
        let mut into = vec![0.0f32; 8];
        add_ramped(&mut into, &[1.0; 8], 0.0, 1.0);
        assert_eq!(into, [0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0]);
        copy_ramped(&mut into, &[2.0; 8], 0.5, 0.5);
        assert_eq!(into, [1.0; 8]);
        copy_ramped(&mut into, &[2.0; 8], 0.0, 0.0);
        assert_eq!(into, [0.0; 8]);
    }

    #[test]
    fn long_blocks_are_mixed_in_pieces() {
        let bus = new_bus();
        let mut seat = Seat::on(bus, 48_000);
        let mut block = vec![0.0f32; 3_000 * 2];
        let mut calls = Vec::new();
        seat.mix(&mut block, |piece, first| calls.push((piece.len(), first)));
        assert_eq!(
            calls,
            vec![(2048, true), (2048, false), (6_000 - 4096, false)]
        );
    }
}
