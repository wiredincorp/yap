//! The shortest way to the user's own headphones: the monitor's sound goes
//! out through the same ASIO driver the microphone comes in through, in the
//! very buffer the driver is asking for. There is no queue, no second clock
//! and no Windows mixer in between, so it is as late as the driver itself.

use std::sync::atomic::Ordering;

use super::{Shared, asio, open_endpoint};
use crate::com::{ComApartment, friendly_name};
use crate::dsp::{ENGINE_CHANNELS, OutputLimiter};

/// How long the sound takes to come up, go away or change its level. A block
/// can be a sixth of a millisecond, far too short to fade over.
const FADE_MS: u32 = 5;

/// The monitor while it plays through the driver. Owned by the driver's
/// thread; made on the control side, so nothing is allocated there.
pub(super) struct DirectOut {
    block: Vec<f32>,
    filled: usize,
    /// The gain now, on its way to the one asked for.
    level: f32,
    step: f32,
    leaving: bool,
    limiter: OutputLimiter,
}

impl DirectOut {
    pub(super) fn new(frames: usize, rate: u32) -> Self {
        Self {
            block: vec![0.0; frames * ENGINE_CHANNELS],
            filled: 0,
            level: 0.0,
            step: 1000.0 / (FADE_MS * rate.max(1)) as f32,
            leaving: false,
            limiter: OutputLimiter::new(rate),
        }
    }

    /// Goes on at the level `other` had, so one can replace another.
    pub(super) fn go_on_from(&mut self, other: &Self) {
        self.level = other.level;
    }

    /// Takes the next piece of the block that is about to play.
    pub(super) fn push(&mut self, stereo: &[f32]) {
        let room = &mut self.block[self.filled..];
        let fits = stereo.len().min(room.len());
        room[..fits].copy_from_slice(&stereo[..fits]);
        self.filled += fits;
    }

    pub(super) fn leave(&mut self) {
        self.leaving = true;
    }

    /// It was asked to leave and has faded out.
    pub(super) fn left(&self) -> bool {
        self.leaving && self.level == 0.0
    }

    /// Fills the driver's outputs, one slice for each side.
    pub(super) fn play(&mut self, outputs: &mut [&mut [f32]], shared: &Shared) {
        let filled = std::mem::take(&mut self.filled);
        let target = if self.leaving || shared.is_muted() {
            0.0
        } else {
            f32::from_bits(shared.gain_bits.load(Ordering::Relaxed))
        };
        let block = &mut self.block[..filled];
        let mut peak = 0.0f32;
        for frame in block.as_chunks_mut::<ENGINE_CHANNELS>().0 {
            self.level += (target - self.level).clamp(-self.step, self.step);
            for sample in frame {
                *sample *= self.level;
                peak = peak.max(sample.abs());
            }
        }
        let peak = self.limiter.process(block, ENGINE_CHANNELS, peak);
        for (side, output) in outputs.iter_mut().take(ENGINE_CHANNELS).enumerate() {
            for (out, frame) in output
                .iter_mut()
                .zip(block.as_chunks::<ENGINE_CHANNELS>().0)
            {
                *out = frame[side];
            }
        }
        Shared::note_peak(&shared.output_peak_bits, peak);
        shared
            .render_frames
            .fetch_add((filled / ENGINE_CHANNELS) as u64, Ordering::Relaxed);
    }
}

/// The driver's outputs that belong to the playback endpoint `device_id`, and
/// the endpoint's name. `Err` says why the monitor can't go out this way.
pub(super) fn outputs(
    device_id: &str,
    driver: &asio::DriverEntry,
    available: &[asio::ChannelEntry],
) -> Result<(Vec<i32>, String), String> {
    let name = {
        let _apartment = ComApartment::enter_single_threaded()?;
        let device = open_endpoint(windows::Win32::Media::Audio::eRender, Some(device_id))
            .map_err(|error| error.to_string())?;
        friendly_name(&device).unwrap_or_default()
    };
    let own = asio::driver_for_endpoint(&name, &asio::drivers())
        .is_some_and(|own| own.name == driver.name);
    pair(&name, own, available).map(|pair| (pair, name))
}

fn pair(name: &str, own: bool, available: &[asio::ChannelEntry]) -> Result<Vec<i32>, String> {
    if !own {
        return Err("your headphones and microphone are not on the same interface".into());
    }
    let first = super::first_channel(name, available);
    if first + ENGINE_CHANNELS > available.len() {
        return Err("the ASIO driver has no outputs for your headphones".into());
    }
    Ok((first..first + ENGINE_CHANNELS).map(|c| c as i32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// Plays `blocks` blocks of eight frames of a steady tone.
    fn play(out: &mut DirectOut, shared: &Shared, value: f32, blocks: usize) -> Vec<f32> {
        let mut played = Vec::new();
        for _ in 0..blocks {
            // The mixer may hand a block over in pieces.
            out.push(&[value; 6]);
            out.push(&[value; 10]);
            let (mut left, mut right) = ([9.0f32; 8], [9.0f32; 8]);
            out.play(&mut [&mut left, &mut right], shared);
            assert_eq!(left, right);
            played.extend_from_slice(&left);
        }
        played
    }

    fn steepest(sound: &[f32]) -> f32 {
        sound
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn it_comes_up_changes_level_and_leaves_without_a_click() {
        let shared = Shared::new(1.0, false);
        let mut out = DirectOut::new(8, RATE);
        let up = play(&mut out, &shared, 0.5, 60);
        assert!(up[0] < 0.01 && up[479] == 0.5);
        shared.gain_bits.store(0.5f32.to_bits(), Ordering::Relaxed);
        let down = play(&mut out, &shared, 0.5, 60);
        assert_eq!(down[479], 0.25);
        shared.muted.store(true, Ordering::Relaxed);
        assert_eq!(play(&mut out, &shared, 0.5, 60)[479], 0.0);
        shared.muted.store(false, Ordering::Relaxed);
        let back = play(&mut out, &shared, 0.5, 60);
        out.leave();
        assert!(!out.left());
        let gone = play(&mut out, &shared, 0.5, 60);
        assert!(out.left());
        for part in [up, down, back, gone] {
            assert!(steepest(&part) < 0.004, "{}", steepest(&part));
        }
        assert_eq!(shared.render_frames.load(Ordering::Relaxed), 5 * 480);
    }

    #[test]
    fn it_never_plays_louder_than_the_interface_can() {
        let shared = Shared::new(4.0, false);
        let mut out = DirectOut::new(8, RATE);
        let played = play(&mut out, &shared, 0.9, 200);
        assert!(played.iter().all(|x| x.abs() <= 1.0));
    }

    #[test]
    fn a_new_one_goes_on_at_the_level_of_the_old() {
        let shared = Shared::new(1.0, false);
        let mut old = DirectOut::new(8, RATE);
        play(&mut old, &shared, 0.5, 60);
        let mut new = DirectOut::new(8, RATE);
        new.go_on_from(&old);
        assert_eq!(play(&mut new, &shared, 0.5, 1)[0], 0.5);
    }

    #[test]
    fn headphones_find_their_outputs_on_the_same_interface_only() {
        let named = |names: &[&str]| -> Vec<asio::ChannelEntry> {
            names
                .iter()
                .map(|name| asio::ChannelEntry {
                    name: (*name).to_owned(),
                    ..Default::default()
                })
                .collect()
        };
        let evo = named(&[
            "Main Output 1 (L)",
            "Main Output 2 (R)",
            "Line 3",
            "Line 4",
            "Loop-back 1 (L)",
            "Loop-back 2 (R)",
        ]);
        let found = |name| pair(name, true, &evo);
        assert_eq!(found("Main Output 1/2 (2- Audient EVO8)"), Ok(vec![0, 1]));
        assert_eq!(found("Line 3/4 (Audient EVO8)"), Ok(vec![2, 3]));
        assert_eq!(found("Loop-back 1/2 (Audient EVO8)"), Ok(vec![4, 5]));
        assert_eq!(found("Speakers (Audient EVO8)"), Ok(vec![0, 1]));
        assert!(pair("Speakers (Realtek)", false, &evo).is_err());
        assert!(pair("Speakers (Mono thing)", true, &named(&["Out 1"])).is_err());
    }
}
