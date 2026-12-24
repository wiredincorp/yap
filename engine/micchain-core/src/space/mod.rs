//! Reverb, delay and doubler: effects that add a sound of their own next to
//! the voice instead of changing it.
//!
//! They run as sends. The voice itself is never copied through them: each one
//! hears it, makes its wet sound, and that is added on top at the effect's
//! amount. So they add no delay, and at an amount of 0 the block leaves
//! bit for bit as it came. Effects that stand next to each other can also hear
//! the voice from before the first of them (see [`EffectConfig::parallel`]),
//! which keeps the echoes of a delay out of the reverb after it.
//!
//! A tail outlives an edit: the state moves to the new chain on the audio
//! thread and glides to the new settings. Nothing here allocates while it runs.
//!
//! [`EffectConfig::parallel`]: crate::chain::EffectConfig::parallel

mod delay;
mod doubler;
mod duck;
mod filter;
mod reverb;
#[cfg(test)]
mod tests;

pub use delay::{DelayConfig, Note};
pub use doubler::DoublerConfig;
pub use reverb::{ReverbConfig, ReverbStyle};

use crate::chain::MAX_BLOCK_FRAMES;
use delay::Delay;
use doubler::Doubler;
use reverb::Reverb;

/// Below this frequency the wet sound is the same on both sides, so it stays
/// firm and survives being played back in mono.
const MONO_BELOW_HZ: f32 = 180.0;

/// A value outside its range, as the message a client gets.
pub(crate) fn check(ranges: &[(&str, f32, f32, f32)]) -> Result<(), String> {
    for (name, value, min, max) in ranges {
        if !value.is_finite() || !(min..=max).contains(&value) {
            return Err(format!("{name} must be finite and between {min} and {max}"));
        }
    }
    Ok(())
}

/// What one of these effects is asked to be, worked out off the audio thread.
#[derive(Clone, Copy)]
pub(crate) enum Settings {
    Reverb(reverb::Settings),
    Delay(delay::Settings),
    Doubler(doubler::Settings),
}

impl Settings {
    pub fn reverb(config: &ReverbConfig, rate: u32) -> Self {
        Self::Reverb(reverb::Settings::new(config, rate))
    }

    pub fn delay(config: &DelayConfig, rate: u32) -> Self {
        Self::Delay(delay::Settings::new(config, rate))
    }

    pub fn doubler(config: &DoublerConfig, rate: u32) -> Self {
        Self::Doubler(doubler::Settings::new(config, rate))
    }

    /// Tells the kinds apart, from 0.
    pub fn kind(&self) -> u8 {
        match self {
            Self::Reverb(_) => 0,
            Self::Delay(_) => 1,
            Self::Doubler(_) => 2,
        }
    }
}

#[derive(Clone)]
enum Engine {
    Reverb(Box<Reverb>),
    Delay(Box<Delay>),
    Doubler(Box<Doubler>),
}

/// The running state of one of these effects.
#[derive(Clone)]
pub(crate) struct Space {
    engine: Engine,
    /// What it added to the last block, interleaved.
    wet: Box<[f32]>,
    /// The amount at the end of the last block; a change ramps from here.
    level: f32,
}

impl Space {
    pub fn new(settings: &Settings, rate: u32) -> Self {
        Self {
            engine: match settings {
                Settings::Reverb(s) => Engine::Reverb(Box::new(Reverb::new(s, rate))),
                Settings::Delay(s) => Engine::Delay(Box::new(Delay::new(s, rate))),
                Settings::Doubler(s) => Engine::Doubler(Box::new(Doubler::new(s, rate))),
            },
            wet: touched(MAX_BLOCK_FRAMES * 2),
            level: 0.0,
        }
    }

    /// Glides to other settings. Called on the audio thread.
    pub fn set(&mut self, settings: &Settings) {
        match (&mut self.engine, settings) {
            (Engine::Reverb(engine), Settings::Reverb(settings)) => engine.set(settings),
            (Engine::Delay(engine), Settings::Delay(settings)) => engine.set(settings),
            (Engine::Doubler(engine), Settings::Doubler(settings)) => engine.set(settings),
            _ => {}
        }
    }

    /// Adds its sound to `block`. It hears `voice`, or the block itself
    /// without one; `key` is the voice that ducks it. All are interleaved
    /// stereo of the same length, at most [`MAX_BLOCK_FRAMES`] frames.
    pub fn run(&mut self, block: &mut [f32], voice: bool, key: &[f32], level: f32) {
        let wet = &mut self.wet[..block.len()];
        let heard = if voice { key } else { &*block };
        // One bad sample would go round in a tail for good.
        for (wet, sample) in wet.iter_mut().zip(heard) {
            *wet = if sample.is_finite() {
                sample.clamp(-16.0, 16.0)
            } else {
                0.0
            };
        }
        match &mut self.engine {
            Engine::Reverb(engine) => engine.process(wet, key),
            Engine::Delay(engine) => engine.process(wet, key),
            Engine::Doubler(engine) => engine.process(wet),
        }
        let frames = (block.len() / 2).max(1) as f32;
        let step = (level - self.level) / frames;
        let mut gain = self.level;
        for frame in wet.as_chunks_mut::<2>().0 {
            gain += step;
            *frame = [frame[0] * gain, frame[1] * gain];
        }
        self.level = level;
        self.add(block);
    }

    /// Adds what it made of the last block once more, for an outgoing chain
    /// that fades out while this state already belongs to the next one.
    pub fn add(&self, block: &mut [f32]) {
        for (sample, wet) in block.iter_mut().zip(&self.wet) {
            *sample += wet;
        }
    }
}

/// A zeroed buffer whose pages are already there, so the audio thread never
/// takes a page fault on first use.
fn touched(len: usize) -> Box<[f32]> {
    let mut buffer = vec![0.0f32; len].into_boxed_slice();
    for index in (0..len).step_by(512) {
        // SAFETY: in bounds; volatile so the zero store isn't elided.
        unsafe { std::ptr::write_volatile(buffer.as_mut_ptr().add(index), 0.0) };
    }
    buffer
}

/// The latest samples of one channel, in a ring of a power of two.
#[derive(Clone)]
struct Ring(Box<[f32]>);

impl Ring {
    /// Holds at least `longest` samples and what interpolation needs around them.
    fn new(longest: f32) -> Self {
        Self(touched((longest as usize + 8).next_power_of_two()))
    }

    #[inline(always)]
    fn put(&mut self, at: usize, sample: f32) {
        let mask = self.0.len() - 1;
        // A tail that fades for ever would otherwise end in subnormals, which
        // take the processor many times longer.
        self.0[at & mask] = if sample.abs() < 1e-18 { 0.0 } else { sample };
    }

    #[inline(always)]
    fn get(&self, at: usize) -> f32 {
        self.0[at & (self.0.len() - 1)]
    }

    /// Stores `samples` from position `at` on.
    #[inline(always)]
    fn put_all(&mut self, at: usize, samples: &[f32]) {
        let start = at & (self.0.len() - 1);
        let first = samples.len().min(self.0.len() - start);
        let settled = |x: &f32| if x.abs() < 1e-18 { 0.0 } else { *x };
        for (kept, sample) in self.0[start..start + first].iter_mut().zip(samples) {
            *kept = settled(sample);
        }
        for (kept, sample) in self.0.iter_mut().zip(&samples[first..]) {
            *kept = settled(sample);
        }
    }

    /// The samples from position `at` on.
    #[inline(always)]
    fn get_all<const N: usize>(&self, at: usize) -> [f32; N] {
        let start = at & (self.0.len() - 1);
        if let Some(whole) = self.0.get(start..start + N) {
            return std::array::from_fn(|index| whole[index]);
        }
        std::array::from_fn(|index| self.get(at.wrapping_add(index)))
    }

    /// The sample `delay` (at least 2) before position `at`, between samples
    /// by a cubic.
    #[inline(always)]
    fn read(&self, at: usize, delay: f32) -> f32 {
        let whole = delay as usize;
        let t = delay - whole as f32;
        let from = at.wrapping_sub(whole);
        let a = self.get(from.wrapping_add(1));
        let b = self.get(from);
        let c = self.get(from.wrapping_sub(1));
        let d = self.get(from.wrapping_sub(2));
        b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
    }
}
