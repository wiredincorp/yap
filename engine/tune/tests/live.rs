//! What the audio thread must never do: ask for memory.

mod common;
use common::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use yap_tune::{Settings, Tuner, Version};

struct Allocator;
thread_local! { static TRACK: Cell<bool> = const { Cell::new(false) }; }
static ASKED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: hands everything to System unchanged.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACK.try_with(Cell::get).unwrap_or(false) {
            ASKED.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if TRACK.try_with(Cell::get).unwrap_or(false) {
            ASKED.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

#[test]
fn it_never_asks_for_memory_while_it_runs() {
    for version in [Version::Quick, Version::Careful] {
        never_asks(version);
    }
}

fn never_asks(version: Version) {
    for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        // From the lowest voice to the highest, with silence in between.
        let mut left = sing(rate, 3.0, 0, |t| {
            if t % 0.5 < 0.1 {
                f64::NAN
            } else {
                36.0 + 14.0 * t
            }
        });
        let (voice, mut right) = (left.clone(), left.clone());
        let mut tuner = Tuner::new(rate as u32, version);
        let mut settings = Settings::default();
        TRACK.with(|track| track.set(true));
        let sizes = [8, 1, 64, 480, 3];
        let (mut at, mut turn) = (0, 0);
        while at < left.len() {
            let end = (at + sizes[turn % sizes.len()]).min(left.len());
            settings.speed_ms = (turn % 200) as f32;
            settings.amount = (turn % 7) as f32 / 6.0;
            settings.notes = (turn % 4096) as u16;
            settings.through = (turn % 5) as u16;
            tuner.set(settings);
            tuner.process(&mut left[at..end], Some(&mut right[at..end]));
            std::hint::black_box(tuner.reading());
            (at, turn) = (end, turn + 1);
        }
        TRACK.with(|track| track.set(false));
        assert_eq!(ASKED.load(Ordering::Relaxed), 0, "at {rate} Hz");
        let sung = voice.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        let bad = left
            .iter()
            .position(|s| !s.is_finite() || s.abs() > sung * 1.5);
        assert_eq!(
            bad.map(|i| (i, left[i])),
            None,
            "at {rate} Hz, sung up to {sung}"
        );
        assert_eq!(left, right);
    }
}
