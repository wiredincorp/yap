//! Tune: keeps singing on the right notes.
//!
//! The correction itself is not part of this repository. It is a module of
//! its own, `yap_tune.dll`, that yap's installer puts next to the engine.
//! Without it everything here still builds and runs: [`available`] says no,
//! the app doesn't offer Tune, and a chain that has it passes the voice on.
//!
//! This file is the interface to that module, and the live reading that the
//! editor shows ([`scope`]).

use std::ffi::c_void;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// The version of the interface below. Any change to it needs a new one, in
/// the module too.
const VERSION: u32 = 2;
const MODULE: &str = "yap_tune.dll";

/// The slowest correction, in milliseconds.
pub const SLOWEST_MS: f32 = 200.0;
/// The twelve notes: bit 0 is C, bit 11 is B.
pub const ALL_NOTES: u16 = 0x0fff;

/// What a key is made of. Only a name to the engine: `notes` says which notes
/// count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scale {
    Major,
    Minor,
    MajorPentatonic,
    MinorPentatonic,
    Blues,
    #[default]
    Chromatic,
}

/// The settings of a Tune effect. How much it corrects is the effect's `mix`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct TuneConfig {
    /// How long it takes to pull the voice to the note; 0 is at once.
    pub speed_ms: f32,
    /// The key the notes were chosen from: semitones above C, and its scale.
    pub tonic: u8,
    pub scale: Scale,
    /// The notes it pulls to, one bit each.
    pub notes: u16,
    /// Notes that pass as they are sung.
    pub through: u16,
    /// The user hears a quick version, and everyone else a careful one that
    /// is 20 ms later and surer of every note.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub two_versions: bool,
}

impl Default for TuneConfig {
    fn default() -> Self {
        Self {
            speed_ms: 12.0,
            tonic: 0,
            scale: Scale::Chromatic,
            notes: ALL_NOTES,
            through: 0,
            two_versions: false,
        }
    }
}

impl TuneConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !self.speed_ms.is_finite() || !(0.0..=SLOWEST_MS).contains(&self.speed_ms) {
            return Err(format!("speedMs must be between 0 and {SLOWEST_MS}"));
        }
        if self.tonic > 11 {
            return Err("tonic must be between 0 and 11".into());
        }
        if self.notes > ALL_NOTES || self.through > ALL_NOTES {
            return Err("a set of notes has twelve bits".into());
        }
        Ok(())
    }
}

#[repr(C)]
struct RawSettings {
    speed_ms: f32,
    amount: f32,
    reference_hz: f32,
    notes: u16,
    through: u16,
}

/// What the voice is doing now. Pitches are in semitones, where A4 is 69.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    pub sung: f32,
    pub heard: f32,
    /// How late the voice comes out now.
    pub delay_ms: f32,
    pub note: i32,
    /// [`QUIET`], [`NO_PITCH`], [`TUNED`] or [`THROUGH`].
    pub state: u32,
}

pub const QUIET: u32 = 0;
/// A breath, an S or a click: left alone.
pub const NO_PITCH: u32 = 1;
pub const TUNED: u32 = 2;
pub const THROUGH: u32 = 3;

/// The functions of the module.
struct Module {
    /// Both take the sample rate, and whether it is the careful version.
    fixed_delay: unsafe extern "C" fn(u32, u32) -> u32,
    create: unsafe extern "C" fn(u32, u32) -> *mut c_void,
    destroy: unsafe extern "C" fn(*mut c_void),
    set: unsafe extern "C" fn(*mut c_void, *const RawSettings),
    process: unsafe extern "C" fn(*mut c_void, *mut f32, usize),
    reading: unsafe extern "C" fn(*const c_void, *mut Reading),
}

#[cfg(not(test))]
fn load() -> Option<Module> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::core::{PCSTR, PCWSTR};

    // Only ever the file beside the engine, never one from a search path.
    let path = std::env::current_exe().ok()?.with_file_name(MODULE);
    if !path.is_file() {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a full path that ends in a zero. The module is never unloaded,
    // so its functions stay valid.
    let module =
        unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .ok()?;
    let find = |name: &'static [u8]| {
        debug_assert!(name.ends_with(b"\0"));
        // SAFETY: the name ends in a zero.
        unsafe { GetProcAddress(module, PCSTR(name.as_ptr())) }
    };
    // The type each is turned into is the one its field declares.
    #[allow(clippy::missing_transmute_annotations)]
    // SAFETY: the module's own `lib.rs` declares these types, and the version
    // is checked before any of the others is called.
    unsafe {
        type Found = unsafe extern "system" fn() -> isize;
        use std::mem::transmute;
        let version: unsafe extern "C" fn() -> u32 =
            transmute::<Found, _>(find(b"yap_tune_version\0")?);
        if version() != VERSION {
            return None;
        }
        Some(Module {
            fixed_delay: transmute::<Found, _>(find(b"yap_tune_fixed_delay\0")?),
            create: transmute::<Found, _>(find(b"yap_tune_create\0")?),
            destroy: transmute::<Found, _>(find(b"yap_tune_destroy\0")?),
            set: transmute::<Found, _>(find(b"yap_tune_set\0")?),
            process: transmute::<Found, _>(find(b"yap_tune_process\0")?),
            reading: transmute::<Found, _>(find(b"yap_tune_reading\0")?),
        })
    }
}

fn module() -> Option<&'static Module> {
    static MODULE: OnceLock<Option<Module>> = OnceLock::new();
    MODULE.get_or_init(load).as_ref()
}

/// Whether the module is there. The first call loads it, so that is never
/// made on the audio thread.
pub fn available() -> bool {
    module().is_some()
}

/// What Tune always holds the voice back by, in samples. While it moves a
/// note, the quick version adds half a period of the voice on average; see
/// [`usual_delay_ms`]. The careful one goes as much to either side of this.
pub fn fixed_delay_samples(sample_rate: u32, careful: bool) -> u32 {
    // SAFETY: takes numbers and only returns one.
    module().map_or(0, |module| unsafe {
        (module.fixed_delay)(sample_rate, u32::from(careful))
    })
}

/// One voice being corrected.
pub(crate) struct Tuner {
    module: &'static Module,
    state: *mut c_void,
    sample_rate: u32,
    config: TuneConfig,
    amount: f32,
}

// SAFETY: the state belongs to this value alone and has no ties to a thread.
unsafe impl Send for Tuner {}

impl Tuner {
    /// Allocates; not for the audio thread. `None` without the module.
    pub fn new(sample_rate: u32, config: TuneConfig, amount: f32) -> Option<Self> {
        let module = module()?;
        // SAFETY: any rate is fine.
        let state = unsafe { (module.create)(sample_rate, u32::from(config.two_versions)) };
        if state.is_null() {
            return None;
        }
        let mut tuner = Self {
            module,
            state,
            sample_rate,
            config,
            amount,
        };
        tuner.set(config, amount);
        Some(tuner)
    }

    /// Which of the two it is stays as it was made.
    pub fn is_careful(&self) -> bool {
        self.config.two_versions
    }

    /// `amount` goes from 0 to 1.
    pub fn set(&mut self, config: TuneConfig, amount: f32) {
        (self.config, self.amount) = (config, amount);
        let raw = RawSettings {
            speed_ms: config.speed_ms,
            amount,
            reference_hz: 440.0,
            notes: config.notes,
            through: config.through,
        };
        // SAFETY: the state is this value's own, and `raw` outlives the call.
        unsafe { (self.module.set)(self.state, &raw) };
    }

    /// Goes on as another one was, with this one's settings: what an edit of
    /// the chain does, so the voice never restarts.
    pub fn take_over(&mut self, running: &mut Self) {
        if self.sample_rate != running.sample_rate || self.is_careful() != running.is_careful() {
            return;
        }
        std::mem::swap(&mut self.state, &mut running.state);
        self.set(self.config, self.amount);
    }

    pub fn process(&mut self, stereo: &mut [f32]) {
        // SAFETY: the state is this value's own, and the block holds two
        // samples for each frame.
        unsafe { (self.module.process)(self.state, stereo.as_mut_ptr(), stereo.len() / 2) };
    }

    pub fn reading(&self) -> Reading {
        let mut reading = Reading::default();
        // SAFETY: as above.
        unsafe { (self.module.reading)(self.state, &mut reading) };
        reading
    }
}

impl Clone for Tuner {
    /// Another one with the same settings and no history.
    fn clone(&self) -> Self {
        Self::new(self.sample_rate, self.config, self.amount).expect("the module is loaded")
    }
}

impl Drop for Tuner {
    fn drop(&mut self) {
        // SAFETY: `new` made it, and nothing uses it after this.
        unsafe { (self.module.destroy)(self.state) };
    }
}

pub mod scope {
    //! What the editor on screen shows of one Tune effect: a few points for
    //! each tenth of a second. Like [`crate::eq_scope`], there is one, and the
    //! audio thread writes only while someone looks.

    use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

    use super::{Reading, TUNED};

    /// What the chain of the user's own quick version is called here.
    pub(crate) const HEARD: u64 = u64::MAX - 2;

    /// How far apart the points are, in milliseconds.
    pub const EVERY_MS: u32 = 30;
    /// The points kept: more than are ever asked for at once.
    const RING: usize = 256;
    /// Points still written after someone looked: about a second.
    const KEEPS_ON: usize = 34;

    struct Probe {
        chain: AtomicU64,
        stage: AtomicUsize,
        left: AtomicUsize,
        /// Frames since the last point.
        since: AtomicU32,
        written: AtomicU32,
        /// State, note, what was sung and what came out.
        points: [[AtomicU32; 4]; RING],
        /// How late the microphone's voice usually is for others, and in the
        /// quick version for the user, in milliseconds.
        usual: [AtomicU32; 2],
    }

    static PROBE: Probe = Probe {
        chain: AtomicU64::new(0),
        stage: AtomicUsize::new(0),
        left: AtomicUsize::new(0),
        since: AtomicU32::new(0),
        written: AtomicU32::new(0),
        points: [const { [const { AtomicU32::new(0) }; 4] }; RING],
        usual: [const { AtomicU32::new(0) }; 2],
    };

    /// Called on the audio thread after every block.
    #[inline]
    pub(crate) fn note(key: u64, stage: usize, reading: Reading, frames: usize, rate: u32) {
        let whose = match key {
            crate::eq_scope::MIC => Some(&PROBE.usual[0]),
            HEARD => Some(&PROBE.usual[1]),
            _ => None,
        };
        if let Some(slot) = whose
            && reading.state == TUNED
        {
            let usual = f32::from_bits(slot.load(Ordering::Relaxed));
            // Two seconds of singing settle it.
            let share = (frames as f32 / rate as f32 / 2.0).min(1.0);
            // So far off, it is the other version now.
            let next = if usual == 0.0 || (usual - reading.delay_ms).abs() > 12.0 {
                reading.delay_ms
            } else {
                usual + (reading.delay_ms - usual) * share
            };
            slot.store(next.to_bits(), Ordering::Relaxed);
        }
        let left = PROBE.left.load(Ordering::Relaxed);
        if left == 0
            || PROBE.chain.load(Ordering::Relaxed) != key
            || PROBE.stage.load(Ordering::Relaxed) != stage
        {
            return;
        }
        let every = rate * EVERY_MS / 1000;
        let since = PROBE.since.load(Ordering::Relaxed) + frames as u32;
        if since < every {
            PROBE.since.store(since, Ordering::Relaxed);
            return;
        }
        PROBE
            .since
            .store((since - every).min(every), Ordering::Relaxed);
        PROBE.left.store(left - 1, Ordering::Relaxed);
        let at = PROBE.written.load(Ordering::Relaxed);
        let point = &PROBE.points[at as usize % RING];
        for (slot, value) in point.iter().zip([
            reading.state,
            reading.note as u32,
            reading.sung.to_bits(),
            reading.heard.to_bits(),
        ]) {
            slot.store(value, Ordering::Relaxed);
        }
        PROBE.written.store(at.wrapping_add(1), Ordering::Release);
    }

    /// The points written since `after`, oldest first, and what to pass next
    /// time. Another effect than last time starts afresh.
    pub fn read(chain: u64, stage: usize, after: Option<u32>) -> (Vec<Reading>, u32) {
        let another = PROBE.chain.swap(chain, Ordering::Relaxed) != chain
            || PROBE.stage.swap(stage, Ordering::Relaxed) != stage;
        PROBE.left.store(KEEPS_ON, Ordering::Relaxed);
        let end = PROBE.written.load(Ordering::Acquire);
        let new = match after {
            Some(after) if !another => end.wrapping_sub(after),
            _ => 0,
        };
        // Half of the ring is far from where the audio thread writes.
        let new = if new as usize > RING {
            0
        } else {
            new.min(RING as u32 / 2)
        };
        let points = (0..new).map(|back| {
            let point = &PROBE.points[end.wrapping_sub(new - back) as usize % RING];
            let [state, note, sung, heard] =
                [0, 1, 2, 3].map(|i: usize| point[i].load(Ordering::Relaxed));
            Reading {
                state,
                note: note as i32,
                sung: f32::from_bits(sung),
                heard: f32::from_bits(heard),
                delay_ms: 0.0,
            }
        });
        (points.collect(), end)
    }

    /// How late the microphone's voice usually comes out of Tune, from what
    /// was sung lately; 0 until something was.
    pub fn usual_delay_ms() -> f32 {
        f32::from_bits(PROBE.usual[0].load(Ordering::Relaxed))
    }

    /// The same for the quick version the user hears of two.
    pub fn usual_heard_ms() -> f32 {
        f32::from_bits(PROBE.usual[1].load(Ordering::Relaxed))
    }
}
pub use scope::{usual_delay_ms, usual_heard_ms};

/// Stands in for the module in this crate's tests: turns the voice around
/// and counts the blocks it has heard, so a restart shows.
#[cfg(test)]
fn load() -> Option<Module> {
    struct Fake {
        /// The careful one is twice as loud, so a test can tell.
        loud: f32,
        amount: f32,
        blocks: i32,
    }
    extern "C" fn fixed_delay(rate: u32, careful: u32) -> u32 {
        if careful == 0 { 6 } else { rate / 50 }
    }
    extern "C" fn create(_: u32, careful: u32) -> *mut c_void {
        let fake = Fake {
            loud: 1.0 + careful as f32,
            amount: 0.0,
            blocks: 0,
        };
        Box::into_raw(Box::new(fake)).cast()
    }
    unsafe extern "C" fn destroy(fake: *mut c_void) {
        drop(unsafe { Box::from_raw(fake.cast::<Fake>()) });
    }
    unsafe extern "C" fn set(fake: *mut c_void, settings: *const RawSettings) {
        unsafe { (*fake.cast::<Fake>()).amount = (*settings).amount };
    }
    unsafe extern "C" fn process(fake: *mut c_void, stereo: *mut f32, frames: usize) {
        let fake = unsafe { &mut *fake.cast::<Fake>() };
        fake.blocks += 1;
        for sample in unsafe { std::slice::from_raw_parts_mut(stereo, frames * 2) } {
            *sample *= -fake.amount * fake.loud;
        }
    }
    unsafe extern "C" fn reading(fake: *const c_void, reading: *mut Reading) {
        let note = unsafe { (*fake.cast::<Fake>()).blocks };
        unsafe {
            reading.write(Reading {
                sung: 57.4,
                heard: 57.0,
                delay_ms: 3.0,
                note,
                state: TUNED,
            })
        };
    }
    let _ = (MODULE, VERSION);
    Some(Module {
        fixed_delay,
        create,
        destroy,
        set,
        process,
        reading,
    })
}
