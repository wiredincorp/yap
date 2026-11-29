//! Per-plugin crash containment.
//!
//! Two layers, so one misbehaving plugin never takes the rest of the chain
//! with it:
//!
//! 1. **Contained faults.** Every `process` call runs inside a structured
//!    exception handler (`guard.c`). An access violation or other SEH
//!    exception raised by the plugin ends that call only; the node marks the
//!    instance faulted, passes audio through from then on, and is never
//!    called again. The control side sees the fault and quarantines it.
//! 2. **Crash site.** Some failures cannot be caught in-process (`__fastfail`,
//!    `abort`, heap corruption detected later). Before calling into a plugin,
//!    the audio thread and the plugin thread record the instance in a small
//!    file-backed mapping. Its pages belong to the system file cache, so they
//!    survive the process dying. On the next start, the instance named there
//!    is quarantined and every other plugin runs again.

use std::ffi::c_void;
use std::fs::OpenOptions;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::PCWSTR;

use crate::warn;

/// File next to the settings that holds the crash site.
pub const CRASH_SITE_FILE: &str = "plugins-crash-site.bin";

const MAGIC: u64 = u64::from_le_bytes(*b"yapCSv1\0");
const SLOTS: usize = 4;
const BYTES: usize = SLOTS * 8;
const AUDIO: usize = 1;
const PLUGIN: usize = 2;

unsafe extern "C" {
    fn yap_guarded_process(
        process: *const c_void,
        this: *mut c_void,
        data: *mut c_void,
        result: *mut i32,
    ) -> u32;
}

/// Calls `process(this, data)` inside a structured exception handler.
/// `Ok` carries the function's result; `Err` the exception code that ended it.
///
/// # Safety
/// `process` must be a function with the `IAudioProcessor::process` signature
/// and `this`/`data` valid arguments for it.
pub(crate) unsafe fn guarded_process(
    process: *const c_void,
    this: *mut c_void,
    data: *mut c_void,
) -> Result<i32, u32> {
    let mut result = 0;
    // SAFETY: forwarded from the caller; the shim only calls `process`.
    match unsafe { yap_guarded_process(process, this, data, &mut result) } {
        0 => Ok(result),
        code => Err(code),
    }
}

/// Stable, non-zero key for an instance ID, as recorded in the crash site.
pub fn crash_key(id: &str) -> u64 {
    // FNV-1a, 64 bit.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash.max(1)
}

/// The instances that were inside a plugin call when the previous engine
/// ended (0: none).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LastCrashSite {
    pub audio: u64,
    pub plugin: u64,
}

impl LastCrashSite {
    pub fn is_empty(&self) -> bool {
        self.audio == 0 && self.plugin == 0
    }
}

/// Which plugin, if any, each plugin-calling thread is currently inside.
pub struct CrashSite {
    slots: *const AtomicU64,
    mapping: Option<(HANDLE, MEMORY_MAPPED_VIEW_ADDRESS)>,
    _memory: Option<Box<[AtomicU64; SLOTS]>>,
}

// SAFETY: the slots are atomics in memory owned by this value for its whole
// lifetime; the handles are only closed in Drop.
unsafe impl Send for CrashSite {}
// SAFETY: as above; all shared access goes through atomics.
unsafe impl Sync for CrashSite {}

impl CrashSite {
    /// A crash site that does not outlive the process (tests, ephemeral runs).
    pub fn in_memory() -> Arc<Self> {
        let memory = Box::new(std::array::from_fn(|_| AtomicU64::new(0)));
        Arc::new(Self {
            slots: memory.as_ptr(),
            mapping: None,
            _memory: Some(memory),
        })
    }

    /// Reads what the previous engine left in `folder`, then starts a fresh
    /// record there. Falls back to memory when the file cannot be mapped.
    pub fn open(folder: Option<&Path>) -> (Arc<Self>, LastCrashSite) {
        let Some(folder) = folder else {
            return (Self::in_memory(), LastCrashSite::default());
        };
        let path = folder.join(CRASH_SITE_FILE);
        let last = std::fs::read(&path)
            .ok()
            .and_then(|bytes| parse(&bytes))
            .unwrap_or_default();
        match Self::map(&path) {
            Ok(site) => (Arc::new(site), last),
            Err(error) => {
                warn!(
                    "could not map {}: {error}; plugin crashes will pause all plugins",
                    path.display()
                );
                (Self::in_memory(), last)
            }
        }
    }

    fn map(path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.set_len(BYTES as u64)?;
        // SAFETY: maps the file we just sized; the mapping keeps its own
        // reference to the file, so `file` may close afterwards.
        unsafe {
            let handle = CreateFileMappingW(
                HANDLE(file.as_raw_handle()),
                None,
                PAGE_READWRITE,
                0,
                BYTES as u32,
                PCWSTR::null(),
            )
            .map_err(std::io::Error::other)?;
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, BYTES);
            if view.Value.is_null() {
                let error = std::io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(error);
            }
            let slots = view.Value.cast::<AtomicU64>().cast_const();
            let site = Self {
                slots,
                mapping: Some((handle, view)),
                _memory: None,
            };
            site.slot(0).store(MAGIC, Ordering::Relaxed);
            for index in 1..SLOTS {
                site.slot(index).store(0, Ordering::Relaxed);
            }
            Ok(site)
        }
    }

    fn slot(&self, index: usize) -> &AtomicU64 {
        debug_assert!(index < SLOTS);
        // SAFETY: `slots` points at SLOTS initialized, aligned atomics that
        // live as long as self (a page-aligned view or a boxed array).
        unsafe { &*self.slots.add(index) }
    }

    /// The audio thread is about to call the plugin with this key. Real-time
    /// safe: one store into memory that is already mapped.
    #[inline]
    pub(crate) fn enter_audio(&self, key: u64) {
        self.slot(AUDIO).store(key, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn leave_audio(&self) {
        self.slot(AUDIO).store(0, Ordering::Relaxed);
    }

    /// Records the plugin thread as inside a call to instance `id` until the
    /// returned scope ends. Scopes nest; the outer one is restored.
    pub(crate) fn plugin_scope(self: &Arc<Self>, id: &str) -> PluginScope {
        self.plugin_key_scope(crash_key(id))
    }

    pub(crate) fn plugin_key_scope(self: &Arc<Self>, key: u64) -> PluginScope {
        let previous = self.slot(PLUGIN).swap(key, Ordering::Relaxed);
        PluginScope {
            site: Arc::clone(self),
            previous,
        }
    }

    /// Current record, for tests.
    pub fn current(&self) -> LastCrashSite {
        LastCrashSite {
            audio: self.slot(AUDIO).load(Ordering::Relaxed),
            plugin: self.slot(PLUGIN).load(Ordering::Relaxed),
        }
    }
}

impl Drop for CrashSite {
    fn drop(&mut self) {
        if let Some((handle, view)) = self.mapping.take() {
            // A clean end: nothing is in flight.
            self.slot(AUDIO).store(0, Ordering::Relaxed);
            self.slot(PLUGIN).store(0, Ordering::Relaxed);
            // SAFETY: the view and handle were created by `map` and are owned here.
            unsafe {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(handle);
            }
        }
    }
}

pub(crate) struct PluginScope {
    site: Arc<CrashSite>,
    previous: u64,
}

impl Drop for PluginScope {
    fn drop(&mut self) {
        self.site
            .slot(PLUGIN)
            .store(self.previous, Ordering::Relaxed);
    }
}

fn parse(bytes: &[u8]) -> Option<LastCrashSite> {
    let word = |index: usize| -> Option<u64> {
        Some(u64::from_le_bytes(
            bytes.get(index * 8..index * 8 + 8)?.try_into().ok()?,
        ))
    };
    (word(0)? == MAGIC).then_some(())?;
    Some(LastCrashSite {
        audio: word(AUDIO)?,
        plugin: word(PLUGIN)?,
    })
}

/// A readable description of a structured exception code.
pub fn describe_exception(code: u32) -> String {
    let name = match code {
        0xC000_0005 => "access violation",
        0xC000_001D => "illegal instruction",
        0xC000_0094 => "integer division by zero",
        0xC000_0095 => "integer overflow",
        0xC000_00FD => "stack overflow",
        0xC000_0096 => "privileged instruction",
        0xC000_0006 => "in-page error",
        0xE06D_7363 => "unhandled C++ exception",
        0x8000_0003 => "breakpoint",
        _ => "exception",
    };
    format!("{name} 0x{code:08X}")
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" fn faulty(_this: *mut c_void, _data: *mut c_void) -> i32 {
        // An address no process maps: the store raises an access violation.
        // SAFETY: deliberately invalid; the guard under test contains it.
        unsafe { std::ptr::write_volatile(std::ptr::without_provenance_mut::<u32>(16), 1) };
        0
    }

    unsafe extern "system" fn fine(_this: *mut c_void, data: *mut c_void) -> i32 {
        data as usize as i32
    }

    #[test]
    fn the_guard_contains_an_access_violation_and_passes_results_through() {
        // SAFETY: both functions have the expected shape.
        unsafe {
            assert_eq!(
                guarded_process(
                    fine as *const c_void,
                    std::ptr::null_mut(),
                    7 as *mut c_void
                ),
                Ok(7)
            );
            assert_eq!(
                guarded_process(
                    faulty as *const c_void,
                    std::ptr::null_mut(),
                    std::ptr::null_mut()
                ),
                Err(0xC000_0005)
            );
            // The thread is still usable afterwards.
            assert_eq!(
                guarded_process(
                    fine as *const c_void,
                    std::ptr::null_mut(),
                    3 as *mut c_void
                ),
                Ok(3)
            );
        }
    }

    #[test]
    fn the_crash_site_survives_in_its_file_and_is_reset_on_open() {
        let folder = std::env::temp_dir().join(format!(
            "yap-crash-site-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        let (site, last) = CrashSite::open(Some(&folder));
        assert!(last.is_empty());
        site.enter_audio(crash_key("a"));
        let scope = site.plugin_scope("b");
        {
            let _inner = site.plugin_scope("c");
            assert_eq!(site.current().plugin, crash_key("c"));
        }
        assert_eq!(site.current().plugin, crash_key("b"));
        // What another process would read if this one died right now.
        let bytes = std::fs::read(folder.join(CRASH_SITE_FILE)).unwrap();
        assert_eq!(
            parse(&bytes),
            Some(LastCrashSite {
                audio: crash_key("a"),
                plugin: crash_key("b"),
            })
        );
        // Simulate the crash: the record is left as it is.
        std::mem::forget(scope);
        std::mem::forget(site);
        let (site, last) = CrashSite::open(Some(&folder));
        assert_eq!(last.audio, crash_key("a"));
        assert_eq!(last.plugin, crash_key("b"));
        assert!(site.current().is_empty(), "a new run starts clean");
        drop(site);
        let (_site, last) = CrashSite::open(Some(&folder));
        assert!(last.is_empty(), "a clean exit leaves nothing behind");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn keys_are_stable_and_never_zero() {
        assert_eq!(crash_key("p1"), crash_key("p1"));
        assert_ne!(crash_key("p1"), crash_key("p2"));
        assert_ne!(crash_key(""), 0);
        assert_eq!(
            describe_exception(0xC000_0005),
            "access violation 0xC0000005"
        );
    }
}
