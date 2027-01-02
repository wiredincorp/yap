//! Windows' default playback device: reading it and, when the user asked
//! for it, moving it.
//!
//! The headphone path captures a virtual cable by loopback, so apps only go
//! through it while they play to that cable. With the user's consent yap makes
//! the cable the Windows default output while the path runs and puts the old
//! default back when it stops.
//!
//! Reading uses the documented MMDevice API. Setting a default has no
//! documented API; it goes through IPolicyConfig, the interface the Windows
//! Sound control panel itself uses (as does the app's cable setup). Every call
//! runs on the calling thread, which must not be an audio thread.

use windows::Win32::Media::Audio::{
    ERole, IMMDeviceEnumerator, MMDeviceEnumerator, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, PCWSTR};

pub(crate) use policy::IPolicyConfig;

use crate::com::{ComApartment, endpoint_id, friendly_name};

/// The default playback devices for the two places Windows lets the user
/// choose one: everything (console and multimedia) and calls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderDefaults {
    pub everything: Option<String>,
    pub communications: Option<String>,
}

/// Which default to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderRole {
    /// The "Default Device" in Sound settings: console and multimedia.
    Everything,
    /// The "Default Communication Device".
    Communications,
}

/// Windows' current default playback devices.
pub fn render_defaults() -> Result<RenderDefaults, String> {
    let _apartment = ComApartment::enter()?;
    // SAFETY: COM is initialized on this thread for the lifetime of `_apartment`.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|error| format!("the device list is unavailable: {}", error.message()))?;
    let read = |role: ERole| {
        // Fails with E_NOTFOUND when there is no playback device at all.
        // SAFETY: COM call on the thread that created `enumerator`.
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) }.ok()?;
        endpoint_id(&device)
    };
    Ok(RenderDefaults {
        everything: read(eConsole),
        communications: read(eCommunications),
    })
}

/// What Windows calls the device `id`, such as "Chat (TC-HELICON GoXLR)".
/// `None` when it is gone.
pub fn device_name(id: &str) -> Option<String> {
    let _apartment = ComApartment::enter().ok()?;
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: COM is initialized on this thread for the lifetime of
    // `_apartment`; `wide` is NUL-terminated and outlives the call.
    let device = unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        enumerator.GetDevice(PCWSTR(wide.as_ptr())).ok()?
    };
    friendly_name(&device)
}

/// Makes `id` the Windows default playback device for `role`.
pub fn set_render_default(id: &str, role: RenderRole) -> Result<(), String> {
    let _apartment = ComApartment::enter()?;
    // SAFETY: COM is initialized on this thread for the lifetime of `_apartment`.
    let policy: IPolicyConfig =
        unsafe { CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }.map_err(|error| {
            format!(
                "Windows sound settings are unavailable: {}",
                error.message()
            )
        })?;
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    let roles: &[ERole] = match role {
        RenderRole::Everything => &[eConsole, eMultimedia],
        RenderRole::Communications => &[eCommunications],
    };
    for &role in roles {
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        unsafe { policy.SetDefaultEndpoint(PCWSTR(wide.as_ptr()), role) }
            .ok()
            .map_err(|error| format!("Windows did not change its output: {}", error.message()))?;
    }
    Ok(())
}

pub(crate) const POLICY_CONFIG_CLIENT: GUID =
    GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

#[allow(non_snake_case)]
mod policy {
    use windows::Win32::Media::Audio::{ERole, WAVEFORMATEX};
    use windows::core::{HRESULT, IUnknown, IUnknown_Vtbl, PCWSTR, interface};

    /// Only the slot order matters here; the methods yap never calls take no
    /// arguments in this declaration and must not be called.
    #[interface("F8679F50-850A-41CF-9C72-430F290290C8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self) -> HRESULT;
        fn GetDeviceFormat(&self) -> HRESULT;
        fn ResetDeviceFormat(&self) -> HRESULT;
        pub fn SetDeviceFormat(
            &self,
            id: PCWSTR,
            device: *const WAVEFORMATEX,
            mix: *const WAVEFORMATEX,
        ) -> HRESULT;
        fn GetProcessingPeriod(&self) -> HRESULT;
        fn SetProcessingPeriod(&self) -> HRESULT;
        fn GetShareMode(&self) -> HRESULT;
        fn SetShareMode(&self) -> HRESULT;
        fn GetPropertyValue(&self) -> HRESULT;
        fn SetPropertyValue(&self) -> HRESULT;
        pub fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
        pub fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
    }
}
