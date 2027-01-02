//! Which output device one app plays to: the per-app choice in Windows'
//! Settings › Sound › Volume mixer.
//!
//! Windows has no documented API for it. Like EarTrumpet, yap uses the
//! interface the Settings page itself uses: the activation factory of
//! `Windows.Media.Internal.AudioPolicyConfig`. Its layout has changed before
//! (Windows 10 build 21390 gave it a new IID), so a Windows update can break
//! it again. That is why the engine never calls this module itself: it runs
//! `yap-engine --app-output` in a child process for each change, and a child
//! that fails, or crashes in a changed interface, only turns the feature off
//! with an error (see the engine's `app_output`).
//!
//! The choice is persisted by Windows for the app (it outlives the process),
//! so whoever sets it must also put it back. Every call runs on the calling
//! thread, which must not be an audio thread.

use std::ffi::c_void;

use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Media::Audio::{eConsole, eMultimedia, eRender};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::core::HSTRING;

use policy::IAudioPolicyConfigFactory;

use crate::com::ComApartment;

/// The WinRT class whose activation factory holds the per-app defaults.
const POLICY_CLASS: &str = "Windows.Media.Internal.AudioPolicyConfig";
/// MMDevice IDs appear in this API as device interface paths.
const DEVICE_PREFIX: &str = r"\\?\SWD#MMDEVAPI#";
/// `DEVINTERFACE_AUDIO_RENDER`.
const RENDER_SUFFIX: &str = "#{e6327cad-dcec-4949-ae8a-991e976a79d2}";

/// The interface path Windows wants for the playback endpoint `id` (an
/// MMDevice ID such as `{0.0.0.00000000}.{guid}`).
pub fn interface_path(id: &str) -> String {
    format!("{DEVICE_PREFIX}{id}{RENDER_SUFFIX}")
}

/// The MMDevice ID inside an interface path, or the text as it is when it is
/// not one.
pub fn endpoint_id(path: &str) -> String {
    let id = path.strip_prefix(DEVICE_PREFIX).unwrap_or(path);
    match id.len().checked_sub(RENDER_SUFFIX.len()) {
        Some(at) if id.is_char_boundary(at) && id[at..].eq_ignore_ascii_case(RENDER_SUFFIX) => {
            id[..at].to_owned()
        }
        _ => id.to_owned(),
    }
}

/// Why the per-app output could not be read or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppOutputError {
    /// Windows doesn't offer the interface, or not in the form yap knows: a
    /// Windows update may have changed it. Nothing was changed.
    Unavailable(String),
    /// None of the processes has sound open, so Windows has nothing to keep
    /// the choice for yet. Trying again once the app plays works.
    NoSession,
    /// Windows refused the change, or accepted it and didn't keep it.
    Failed(String),
}

impl std::fmt::Display for AppOutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) | Self::Failed(message) => f.write_str(message),
            Self::NoSession => f.write_str("the app has no sound open yet"),
        }
    }
}

/// The factory, or why Windows does not offer it.
fn factory() -> Result<IAudioPolicyConfigFactory, AppOutputError> {
    // SAFETY: plain activation by class name; the caller holds a COM apartment.
    unsafe { RoGetActivationFactory(&HSTRING::from(POLICY_CLASS)) }.map_err(|error| {
        AppOutputError::Unavailable(format!(
            "this version of Windows doesn't offer per-app output in the form yap knows ({})",
            error.message()
        ))
    })
}

fn apartment() -> Result<ComApartment, AppOutputError> {
    ComApartment::enter().map_err(AppOutputError::Failed)
}

/// What a failed call means: Windows answers `E_INVALIDARG` for a process
/// with no audio session.
fn failure(error: &windows::core::Error, what: &str) -> AppOutputError {
    if error.code() == E_INVALIDARG {
        AppOutputError::NoSession
    } else {
        AppOutputError::Failed(format!("{what}: {}", error.message()))
    }
}

/// The output app `pid` is set to play to, or `None` when it follows the
/// Windows default. Reading changes nothing.
pub fn app_output(pid: u32) -> Result<Option<String>, AppOutputError> {
    let _apartment = apartment()?;
    let factory = factory()?;
    read(&factory, pid)
}

fn read(factory: &IAudioPolicyConfigFactory, pid: u32) -> Result<Option<String>, AppOutputError> {
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: `raw` receives an HSTRING (or null) that is owned by us below.
    unsafe { factory.GetPersistedDefaultAudioEndpoint(pid, eRender, eMultimedia, &mut raw) }
        .ok()
        .map_err(|error| failure(&error, "Windows didn't say where the app plays"))?;
    // SAFETY: an HSTRING is a single handle; a null one is the empty string.
    let text: HSTRING = unsafe { std::mem::transmute::<*mut c_void, HSTRING>(raw) };
    let text = text.to_string_lossy();
    Ok((!text.is_empty()).then(|| endpoint_id(&text)))
}

/// An app whose output was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    /// The process that had sound open.
    pub pid: u32,
    /// The output it was set to until now; `None` when it followed the
    /// Windows default.
    pub before: Option<String>,
}

/// Sends an app to playback endpoint `device`, or back to the Windows default
/// when `None`. Windows keeps the choice for the program, not the process,
/// and only through a process that has sound open, so `pids` are tried in
/// order until one has. Reads the setting back, so a Windows that accepts the
/// call and ignores it is caught.
pub fn set_app_output(pids: &[u32], device: Option<&str>) -> Result<Changed, AppOutputError> {
    let _apartment = apartment()?;
    let factory = factory()?;
    let path = device.map(|id| HSTRING::from(interface_path(id)));
    let empty = HSTRING::new();
    let handle = path.as_ref().unwrap_or(&empty);
    for &pid in pids {
        let before = match read(&factory, pid) {
            Err(AppOutputError::NoSession) => continue,
            before => before?,
        };
        let mut result = Ok(());
        for role in [eMultimedia, eConsole] {
            // SAFETY: the handle is borrowed for the call; Windows copies it.
            result = unsafe {
                factory.SetPersistedDefaultAudioEndpoint(
                    pid,
                    eRender,
                    role,
                    std::mem::transmute_copy::<HSTRING, *mut c_void>(handle),
                )
            }
            .ok()
            .map_err(|error| failure(&error, "Windows didn't change the app's output"));
            if result.is_err() {
                break;
            }
        }
        match result {
            Err(AppOutputError::NoSession) => continue,
            Err(error) => return Err(error),
            Ok(()) => {}
        }
        let now = read(&factory, pid)?;
        let kept = match (device, now.as_deref()) {
            (None, None) => true,
            (Some(wanted), Some(now)) => wanted.eq_ignore_ascii_case(now),
            _ => false,
        };
        return if kept {
            Ok(Changed { pid, before })
        } else {
            Err(AppOutputError::Failed(
                "Windows accepted the change but didn't keep it".to_owned(),
            ))
        };
    }
    Err(AppOutputError::NoSession)
}

/// `IAudioPolicyConfigFactory` from Windows 10 build 21390 on. Only the slot
/// order matters for the methods yap never calls: they take no arguments in
/// this declaration and must not be called.
#[allow(non_snake_case)]
mod policy {
    use std::ffi::c_void;

    use windows::Win32::Media::Audio::{EDataFlow, ERole};
    use windows::core::{HRESULT, IUnknown, IUnknown_Vtbl, interface};

    #[interface("ab3d4648-e242-459f-b02f-541c70306324")]
    pub unsafe trait IAudioPolicyConfigFactory: IUnknown {
        // IInspectable.
        fn GetIids(&self) -> HRESULT;
        fn GetRuntimeClassName(&self) -> HRESULT;
        fn GetTrustLevel(&self) -> HRESULT;
        fn add_CtxVolumeChange(&self) -> HRESULT;
        fn remove_CtxVolumeChanged(&self) -> HRESULT;
        fn add_RingerVibrateStateChanged(&self) -> HRESULT;
        fn remove_RingerVibrateStateChange(&self) -> HRESULT;
        fn SetVolumeGroupGainForId(&self) -> HRESULT;
        fn GetVolumeGroupGainForId(&self) -> HRESULT;
        fn GetActiveVolumeGroupForEndpointId(&self) -> HRESULT;
        fn GetVolumeGroupsForEndpoint(&self) -> HRESULT;
        fn GetCurrentVolumeContext(&self) -> HRESULT;
        fn SetVolumeGroupMuteForId(&self) -> HRESULT;
        fn GetVolumeGroupMuteForId(&self) -> HRESULT;
        fn SetRingerVibrateState(&self) -> HRESULT;
        fn GetRingerVibrateState(&self) -> HRESULT;
        fn SetPreferredChatApplication(&self) -> HRESULT;
        fn ResetPreferredChatApplication(&self) -> HRESULT;
        fn GetPreferredChatApplication(&self) -> HRESULT;
        fn GetCurrentChatApplications(&self) -> HRESULT;
        fn add_ChatContextChanged(&self) -> HRESULT;
        fn remove_ChatContextChanged(&self) -> HRESULT;
        pub fn SetPersistedDefaultAudioEndpoint(
            &self,
            pid: u32,
            flow: EDataFlow,
            role: ERole,
            device: *mut c_void,
        ) -> HRESULT;
        pub fn GetPersistedDefaultAudioEndpoint(
            &self,
            pid: u32,
            flow: EDataFlow,
            role: ERole,
            device: *mut *mut c_void,
        ) -> HRESULT;
        fn ClearAllPersistedApplicationDefaultEndpoints(&self) -> HRESULT;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_ids_round_trip_through_interface_paths() {
        let id = "{0.0.0.00000000}.{5b2e1f3a-0000-4c1d-9a7e-1234567890ab}";
        let path = interface_path(id);
        assert_eq!(
            path,
            r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{5b2e1f3a-0000-4c1d-9a7e-1234567890ab}#{e6327cad-dcec-4949-ae8a-991e976a79d2}"
        );
        assert_eq!(endpoint_id(&path), id);
        assert_eq!(endpoint_id(&path.to_uppercase()), id.to_uppercase());
        // Text that is not a path stays as it is.
        assert_eq!(endpoint_id(id), id);
        assert_eq!(endpoint_id(""), "");
        assert_eq!(endpoint_id("#{x}"), "#{x}");
    }

    /// Reads (never sets) this test process's own choice, once it has a
    /// session that never plays. A Windows without the interface, or a
    /// machine without an output, must fail with a message, not crash.
    #[test]
    fn reading_this_process_works_or_fails_cleanly() {
        use windows::Win32::Media::Audio::{
            AUDCLNT_SHAREMODE_SHARED, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
        };
        use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
        let _apartment = ComApartment::enter().unwrap();
        // Without a session Windows has nothing to answer for.
        assert!(matches!(
            app_output(std::process::id()),
            Err(AppOutputError::NoSession | AppOutputError::Unavailable(_))
        ));
        // SAFETY: COM calls on this thread; the client is initialized and never started.
        let session = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .and_then(|devices| devices.GetDefaultAudioEndpoint(eRender, eConsole))
                .and_then(|device| device.Activate::<IAudioClient>(CLSCTX_ALL, None))
                .and_then(|client| {
                    let format = client.GetMixFormat()?;
                    client
                        .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, format, None)
                        .map(|()| client)
                })
        };
        let Ok(_session) = session else {
            eprintln!("no playback device to open a session on");
            return;
        };
        match app_output(std::process::id()) {
            Ok(device) => assert!(device.is_none_or(|id| !id.is_empty())),
            Err(AppOutputError::Unavailable(message)) => {
                eprintln!("per-app output unavailable here: {message}");
            }
            Err(error) => panic!("reading failed: {error}"),
        }
        // No process to try changes nothing.
        assert!(matches!(
            set_app_output(&[], Some("x")),
            Err(AppOutputError::NoSession | AppOutputError::Unavailable(_))
        ));
    }
}
