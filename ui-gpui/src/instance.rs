//! One yap at a time: a second start brings the open window forward. The tray
//! icon, which belongs to the engine, relies on that.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE,
    SetForegroundWindow, ShowWindow,
};
use windows::core::{BOOL, HSTRING, PWSTR};

/// Whether this is the first yap on `pipe`. Holds the claim until the process ends.
pub fn claim(pipe: &str) -> bool {
    let name = format!(
        "Local\\yap-window-{}",
        pipe.rsplit('\\').next().unwrap_or(pipe)
    );
    // SAFETY: a named mutex that is never closed, so it lasts as long as the process.
    unsafe {
        match CreateMutexW(None, false, &HSTRING::from(name)) {
            Ok(mutex) if GetLastError() == ERROR_ALREADY_EXISTS => {
                let _ = CloseHandle(mutex);
                false
            }
            _ => true,
        }
    }
}

/// Brings the other yap's window forward. It may still be opening.
pub fn show_other() {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let mut found = HWND::default();
        // SAFETY: the callback only runs during the call, while `found` lives.
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&raw mut found as isize));
            if !found.is_invalid() {
                if IsIconic(found).as_bool() {
                    let _ = ShowWindow(found, SW_RESTORE);
                }
                let _ = SetForegroundWindow(found);
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn exe_of(pid: u32) -> Option<String> {
    // SAFETY: a query-only handle, closed here, and a buffer of the given size.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        let read = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        read.ok()?;
        Some(String::from_utf16_lossy(&buffer[..length as usize]).to_lowercase())
    }
}

/// Stops at the visible window titled "yap" of another process of this program.
unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` is the HWND in `show_other`, which outlives this call.
    unsafe {
        let mut title = [0u16; 8];
        let length = GetWindowTextW(window, &mut title) as usize;
        if !IsWindowVisible(window).as_bool() || String::from_utf16_lossy(&title[..length]) != "yap"
        {
            return true.into();
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let own = GetCurrentProcessId();
        if pid == own || exe_of(pid) != exe_of(own) {
            return true.into();
        }
        *(found.0 as *mut HWND) = window;
        false.into()
    }
}
