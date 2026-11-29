//! Control-pipe naming and access control.
//!
//! The pipe is per logon session and only the user who started the engine (and
//! the system account) can open it. Without the explicit ACL, the default
//! descriptor would let other users on the machine read from it.

use std::ffi::c_void;
use std::io;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

/// The pipe for this logon session, for example `\\.\pipe\MicChain.Engine.v2.s1`.
/// The UI computes the same name from its own session ID.
pub fn default_pipe_name() -> String {
    let mut session = 0u32;
    // SAFETY: plain query about the current process. On failure the session
    // stays 0, which still yields a usable name.
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
    }
    format!(r"\\.\pipe\MicChain.Engine.v2.s{session}")
}

/// A security descriptor granting pipe access to the current user and the
/// system account only.
pub struct PipeSecurity {
    descriptor: PSECURITY_DESCRIPTOR,
}

// SAFETY: the descriptor is an immutable, self-contained block of memory that
// is only read after construction and freed once, on drop.
unsafe impl Send for PipeSecurity {}
unsafe impl Sync for PipeSecurity {}

impl PipeSecurity {
    pub fn current_user_only() -> io::Result<Self> {
        let sid = current_user_sid()?;
        // D:P       protected DACL (nothing inherited)
        // GA to the user and to SY (LocalSystem); everyone else gets nothing.
        let sddl = HSTRING::from(format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is a valid NUL-terminated string and `descriptor`
        // receives a LocalAlloc'd block that `Drop` frees.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(io::Error::other)?;
        Ok(Self { descriptor })
    }

    /// Creates one server instance of `pipe_name` with this descriptor.
    ///
    /// `first` must be `true` for the first instance only: it makes creation
    /// fail if any process already serves that name, so the engine can never
    /// silently join a pipe someone else created.
    pub(crate) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: false.into(),
        }
    }

    pub fn create_instance(&self, pipe_name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: `attributes` is a valid SECURITY_ATTRIBUTES for the duration
        // of the call and points at a descriptor owned by `self`.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    pipe_name,
                    (&raw mut attributes).cast::<c_void>(),
                )
        }
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        // SAFETY: frees the block allocated by the SDDL conversion.
        unsafe {
            LocalFree(Some(HLOCAL(self.descriptor.0)));
        }
    }
}

fn current_user_sid() -> io::Result<String> {
    // SAFETY: standard token query. The buffer is sized by the first call and
    // is 8-byte aligned (`u64`), which satisfies TOKEN_USER. The SID string is
    // LocalAlloc'd by the system and freed here.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(io::Error::other)?;

        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        let queried = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        queried.map_err(io::Error::other)?;

        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(io::Error::other)?;
        let sid = text.to_string().map_err(io::Error::other);
        LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_pipe_name_is_scoped_to_the_session() {
        let name = default_pipe_name();
        let session = name
            .strip_prefix(r"\\.\pipe\MicChain.Engine.v2.s")
            .expect("has the expected prefix");
        assert!(session.parse::<u32>().is_ok());
    }

    #[test]
    fn the_current_user_has_a_well_formed_sid() {
        assert!(current_user_sid().unwrap().starts_with("S-1-"));
    }
}
