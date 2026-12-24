//! The programs that run now: their IDs, their parents and their names.
//!
//! yap asks for these several times a second while the mixer is open, and
//! about once a second in the background, so the asking has to be cheap.
//! Toolhelp has Windows gather every thread and handle count of every process
//! first, which takes tens of milliseconds of processor time on a busy PC.
//! Newer Windows has a list of just the IDs and names, a thousand times faster.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Foundation::{CloseHandle, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// A process from a snapshot: its parent and executable file name, lower case.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ProcessEntry {
    pub pid: u32,
    pub parent: u32,
    /// The app's: a helper has the name of the app it plays for.
    pub exe: String,
    /// Its own file name when it is such a helper.
    pub part: Option<String>,
}

impl ProcessEntry {
    fn new(pid: u32, parent: u32, name: &[u16]) -> Self {
        Self {
            pid,
            parent,
            exe: String::from_utf16_lossy(name).to_lowercase(),
            part: None,
        }
    }
}

/// Every process there is.
pub(crate) fn snapshot() -> Vec<ProcessEntry> {
    static MISSING: AtomicBool = AtomicBool::new(false);
    if !MISSING.load(Ordering::Relaxed) {
        if let Some(list) = basic() {
            return list;
        }
        MISSING.store(true, Ordering::Relaxed);
    }
    toolhelp()
}

/// `SystemBasicProcessInformation`: in Windows 11 since 24H2.
const BASIC: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(252);

/// `SYSTEM_BASICPROCESS_INFORMATION`. The name's text follows in the buffer.
#[repr(C)]
struct Basic {
    /// Bytes to the next one, 0 in the last.
    next: u32,
    pid: usize,
    parent: usize,
    sequence: u64,
    name: UNICODE_STRING,
}

/// `None` where Windows does not have this list.
fn basic() -> Option<Vec<ProcessEntry>> {
    // Of `u64`, for the alignment of what Windows writes.
    let mut buffer: Vec<u64> = vec![0; 8 << 10];
    let mut written = 0u32;
    // Processes can start between two tries, so there is room to spare.
    for _ in 0..4 {
        let size = size_of_val(&*buffer);
        // SAFETY: the buffer is as large as stated and outlives the call.
        let status = unsafe {
            NtQuerySystemInformation(
                BASIC,
                buffer.as_mut_ptr().cast::<c_void>(),
                size as u32,
                &mut written,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            let wanted = (written as usize).max(size) * 2;
            buffer = vec![0; wanted.div_ceil(size_of::<u64>())];
            continue;
        }
        status.ok().ok()?;
        return read_basic(&buffer, written as usize);
    }
    None
}

/// Reads the first `size` bytes of `buffer`, never outside them.
fn read_basic(buffer: &[u64], size: usize) -> Option<Vec<ProcessEntry>> {
    let start = buffer.as_ptr().cast::<u8>();
    let size = size.min(size_of_val(buffer));
    let mut list = Vec::with_capacity(size / 64);
    let mut at = 0;
    loop {
        if at % align_of::<Basic>() != 0 || at + size_of::<Basic>() > size {
            return None;
        }
        // SAFETY: inside the buffer and aligned, as checked above; every bit
        // pattern is a valid `Basic`.
        let entry = unsafe { &*start.add(at).cast::<Basic>() };
        let length = usize::from(entry.name.Length);
        let text = entry.name.Buffer.0.addr().wrapping_sub(start.addr());
        // The idle process has no name.
        let name: &[u16] = if entry.name.Buffer.is_null() || length == 0 {
            &[]
        } else if text % 2 == 0 && text.checked_add(length).is_some_and(|end| end <= size) {
            // SAFETY: inside the buffer and aligned, as checked just now.
            unsafe { std::slice::from_raw_parts(start.add(text).cast::<u16>(), length / 2) }
        } else {
            return None;
        };
        list.push(ProcessEntry::new(
            entry.pid as u32,
            entry.parent as u32,
            name,
        ));
        if entry.next == 0 {
            return Some(list);
        }
        at += entry.next as usize;
    }
}

fn toolhelp() -> Vec<ProcessEntry> {
    let mut list = Vec::new();
    // SAFETY: the snapshot handle is closed below; the entry is sized as required.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return list;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let length = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            list.push(ProcessEntry::new(
                entry.th32ProcessID,
                entry.th32ParentProcessID,
                &entry.szExeFile[..length],
            ));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_lists_have_this_process_and_its_parent() {
        let own = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let exe = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        let find = |list: Vec<ProcessEntry>| list.into_iter().find(|p| p.pid == own).unwrap();
        let slow = find(toolhelp());
        assert_eq!(slow.exe, exe);
        // Windows before 11 24H2 has only the slow one.
        if let Some(list) = basic() {
            assert!(list.len() > 5);
            assert_eq!(find(list), slow);
        }
        assert_eq!(find(snapshot()), slow);
    }

    #[test]
    fn a_damaged_list_is_refused() {
        let entry = |next: u32| {
            let mut words = vec![0u64; size_of::<Basic>() / 8];
            words[0] = u64::from(next);
            words[1] = 7;
            words
        };
        let size = size_of::<Basic>();
        let one = read_basic(&entry(0), size).unwrap();
        assert_eq!((one.len(), one[0].pid, &*one[0].exe), (1, 7, ""));
        // Cut short, past the end, unaligned, and a name that is elsewhere.
        assert!(read_basic(&entry(0), size - 8).is_none());
        assert!(read_basic(&entry(4096), size).is_none());
        assert!(read_basic(&entry(3), size).is_none());
        let mut elsewhere = entry(0);
        elsewhere[4] = 8;
        elsewhere[5] = 16;
        assert!(read_basic(&elsewhere, size).is_none());
    }
}
