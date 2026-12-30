//! Whether things move into place or are simply there. Levels and progress
//! are not animations: they show what is happening, and always move.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// The setting. Without one, yap does as Windows does.
pub const SETTING: &str = "Animations";

static STILL: AtomicBool = AtomicBool::new(false);

/// Whether things move in this frame.
pub fn on() -> bool {
    !STILL.load(Ordering::Relaxed)
}

/// Uses the choice from this frame on.
pub fn apply(choice: Option<bool>) {
    STILL.store(!wanted(choice), Ordering::Relaxed);
}

/// Whether things should move: as chosen, or as in Windows.
pub fn wanted(choice: Option<bool>) -> bool {
    choice.unwrap_or_else(windows_animates)
}

/// "Animation effects" in Windows' own settings.
fn windows_animates() -> bool {
    let mut on = windows::core::BOOL::from(true);
    // SAFETY: this setting is one BOOL, which `on` is, and it outlives the call.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || on.as_bool()
}

/// How far something that began at `since` and takes `seconds` has come, 0 to 1.
pub fn progress(since: Instant, seconds: f32) -> f32 {
    if on() {
        (since.elapsed().as_secs_f32() / seconds).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Quick at first, then gently into its place.
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_goes_before_what_windows_does() {
        assert!(wanted(Some(true)));
        assert!(!wanted(Some(false)));
        assert_eq!(wanted(None), windows_animates());
    }

    #[test]
    fn easing_starts_and_ends_in_place() {
        assert_eq!((ease_out(-1.0), ease_out(0.0)), (0.0, 0.0));
        assert_eq!((ease_out(1.0), ease_out(9.0)), (1.0, 1.0));
        assert!(ease_out(0.3) > 0.3);
    }
}
