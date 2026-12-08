//! Small COM helpers shared by the device and audio threads.

use std::fmt;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::IMMDevice;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    STGM_READ,
};
use windows::core::PWSTR;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;

/// Balances `CoInitializeEx` with `CoUninitialize` for the current thread.
pub(crate) struct ComApartment {
    owned: bool,
}

impl ComApartment {
    pub(crate) fn enter() -> Result<Self, String> {
        // SAFETY: plain COM initialization for the current thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { owned: true })
        } else if hr == RPC_E_CHANGED_MODE {
            // The thread already belongs to another apartment; use it as is.
            Ok(Self { owned: false })
        } else {
            Err(format!("CoInitializeEx failed: {}", hr.message()))
        }
    }

    /// A single-threaded apartment, as ASIO drivers expect. Fails when the
    /// thread already belongs to the multithreaded one.
    pub(crate) fn enter_single_threaded() -> Result<Self, String> {
        // SAFETY: plain COM initialization for the current thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self { owned: true })
        } else {
            Err(format!("CoInitializeEx failed: {}", hr.message()))
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: matches the successful CoInitializeEx in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Frees a `CoTaskMemAlloc` allocation when dropped.
pub(crate) struct CoTaskMem<T>(pub(crate) *mut T);

impl<T> Drop for CoTaskMem<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from a COM API that allocates with CoTaskMemAlloc.
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }
}

pub(crate) fn endpoint_id(device: &IMMDevice) -> Option<String> {
    // SAFETY: GetId returns a CoTaskMemAlloc'd, NUL-terminated string.
    unsafe {
        let raw: PWSTR = device.GetId().ok()?;
        let _free = CoTaskMem(raw.0);
        raw.to_string().ok()
    }
}

pub(crate) fn friendly_name(device: &IMMDevice) -> Option<String> {
    // SAFETY: COM calls on the calling thread; the PROPVARIANT frees itself on drop.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let name = value.to_string();
        (!name.is_empty()).then_some(name)
    }
}

/// Formats a Windows error with its HRESULT, which is what people search for.
pub(crate) fn describe(error: &windows::core::Error) -> impl fmt::Display + '_ {
    struct Described<'a>(&'a windows::core::Error);
    impl fmt::Display for Described<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{} (0x{:08X})", self.0.message(), self.0.code().0 as u32)
        }
    }
    Described(error)
}
