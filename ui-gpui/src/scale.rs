//! The interface scale. Every length in the window is written for 100 % and
//! goes through [`px`]; what GPUI measures comes back through [`dp`].

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use gpui::{Pixels, Window};

/// The sizes Settings offers, in percent.
pub const SCALES: [u32; 4] = [100, 110, 125, 150];
/// The least room the pages need, before scaling.
pub const LEAST: (f32, f32) = (330.0, 340.0);
/// A window smaller than this either way gets compact lists by itself.
const ROOMY: (f32, f32) = (600.0, 560.0);

static DENSE: AtomicBool = AtomicBool::new(false);

static SCALE: AtomicU32 = AtomicU32::new(1f32.to_bits());

pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

pub fn px(value: f32) -> Pixels {
    gpui::px(value * scale())
}

pub fn dp(value: Pixels) -> f32 {
    f32::from(value) / scale()
}

/// How tightly lists are set, as Settings offers it.
pub const DENSITIES: [&str; 3] = ["Automatic", "Roomy", "Compact"];

/// Whether lists are compact in this frame.
pub fn dense() -> bool {
    DENSE.load(Ordering::Relaxed)
}

/// One of two lengths: for roomy lists, or for compact ones.
pub fn pick(roomy: f32, compact: f32) -> f32 {
    if dense() { compact } else { roomy }
}

/// How tall the title bar is.
pub fn title_height() -> f32 {
    pick(50.0, 42.0)
}

/// Sets this frame's lists as chosen, for a window of this size.
pub fn set_density(choice: Option<&str>, width: f32, height: f32) {
    DENSE.store(wants_dense(choice, width, height), Ordering::Relaxed);
}

fn wants_dense(choice: Option<&str>, width: f32, height: f32) -> bool {
    match choice {
        Some("Compact") => true,
        Some("Roomy") => false,
        _ => width < ROOMY.0 || height < ROOMY.1,
    }
}

/// The chosen scale, as far as a window this large has room for it.
fn fitting(percent: u32, width: f32, height: f32) -> f32 {
    (percent as f32 / 100.0)
        .min(width / LEAST.0)
        .min(height / LEAST.1)
        .max(1.0)
}

/// Uses `percent` from this frame on.
pub fn apply(percent: u32, window: &mut Window) {
    let size = window.viewport_size();
    let scale = fitting(percent, f32::from(size.width), f32::from(size.height));
    SCALE.store(scale.to_bits(), Ordering::Relaxed);
    window.set_rem_size(gpui::px(16.0 * scale));
}

/// The offered size next to `percent`, larger or smaller.
pub fn step(percent: u32, larger: bool) -> u32 {
    let at = SCALES.iter().position(|s| *s >= percent).unwrap_or(0);
    let next = if larger { at + 1 } else { at.saturating_sub(1) };
    SCALES[next.min(SCALES.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_window_limits_the_scale() {
        assert_eq!(fitting(150, 1240.0, 790.0), 1.5);
        assert_eq!(fitting(150, 396.0, 790.0), 1.2);
        assert_eq!(fitting(150, 300.0, 300.0), 1.0);
    }

    #[test]
    fn lists_turn_compact_in_a_small_window_unless_told_otherwise() {
        assert!(!wants_dense(None, 1240.0, 790.0));
        assert!(wants_dense(None, 480.0, 790.0));
        assert!(wants_dense(None, 1240.0, 400.0));
        assert!(wants_dense(Some("Compact"), 1240.0, 790.0));
        assert!(!wants_dense(Some("Roomy"), 480.0, 400.0));
    }

    #[test]
    fn steps_stay_in_the_list() {
        assert_eq!((step(100, true), step(125, false)), (110, 110));
        assert_eq!((step(150, true), step(100, false)), (150, 100));
    }
}
