//! The interface scale. Every length in the window is written for 100 % and
//! goes through [`px`]; what GPUI measures comes back through [`dp`].

use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{Pixels, Window};

/// The sizes Settings offers, in percent.
pub const SCALES: [u32; 4] = [100, 110, 125, 150];
/// The least room the pages need, before scaling.
pub const LEAST: (f32, f32) = (380.0, 520.0);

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
        assert_eq!(fitting(150, 456.0, 790.0), 1.2);
        assert_eq!(fitting(150, 300.0, 300.0), 1.0);
    }

    #[test]
    fn steps_stay_in_the_list() {
        assert_eq!((step(100, true), step(125, false)), (110, 110));
        assert_eq!((step(150, true), step(100, false)), (150, 100));
    }
}
