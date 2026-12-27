//! A second named pipe next to the engine's, for what only this window knows:
//! the soundboard, hotkeys, themes and how yap looks. `yap-mcp` uses it.
//!
//! Like the engine's pipe it is there for the same Windows user on this PC
//! only, and speaks JSON lines: `{"id": 1, "method": "window.state"}`. What
//! comes in is answered by [`crate::requests`] on the window's own thread.

use std::io;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, FlushFileBuffers, PIPE_ACCESS_DUPLEX,
    ReadFile, WriteFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

/// Clients at once; more wait.
const CLIENTS: u32 = 4;
/// The longest line taken: an EQ profile is the largest thing there is.
const LONGEST: usize = 128 << 10;
/// How long the window may take. It is busy while a dialog of it is open.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Request {
    pub method: String,
    pub params: Value,
    pub answer: Sender<Result<Value, String>>,
}

#[derive(Deserialize)]
struct Line {
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

struct Security(PSECURITY_DESCRIPTOR);

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: the block the conversion below allocated.
        unsafe {
            LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

/// Only this user and Windows itself, as for the engine's pipe.
fn this_user_only() -> io::Result<Security> {
    // SAFETY: a plain token query into a buffer of the size it asked for,
    // aligned for TOKEN_USER; what the system allocated is freed.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(io::Error::other)?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        let asked = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        asked.map_err(io::Error::other)?;
        let mut text = PWSTR::null();
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(io::Error::other)?;
        let sid = text.to_string().map_err(io::Error::other);
        LocalFree(Some(HLOCAL(text.0.cast())));
        let rules = HSTRING::from(format!("D:P(A;;GA;;;{})(A;;GA;;;SY)", sid?));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &rules,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(io::Error::other)?;
        Ok(Security(descriptor))
    }
}

struct Pipe(HANDLE);

// SAFETY: a handle that one thread at a time uses.
unsafe impl Send for Pipe {}

impl Drop for Pipe {
    fn drop(&mut self) {
        // SAFETY: a pipe handle of our own.
        unsafe {
            let _ = DisconnectNamedPipe(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// `None` while all of them are taken.
fn instance(name: &str, security: &Security, first: bool) -> io::Result<Option<Pipe>> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0.0,
        bInheritHandle: false.into(),
    };
    let first = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        FILE_FLAGS_AND_ATTRIBUTES(0)
    };
    // SAFETY: `attributes` and what it points at outlive the call.
    unsafe {
        let pipe = CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX | first,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            CLIENTS,
            64 << 10,
            64 << 10,
            0,
            Some(&raw const attributes),
        );
        if !pipe.is_invalid() {
            return Ok(Some(Pipe(pipe)));
        }
        if GetLastError() == ERROR_PIPE_BUSY {
            return Ok(None);
        }
        Err(io::Error::last_os_error())
    }
}

/// Serves `name` until yap ends. What comes in is to be taken from the
/// receiver. Without the pipe yap works as ever, so a failure is only told.
pub fn serve(name: String) -> io::Result<Receiver<Request>> {
    let security = this_user_only()?;
    // Fails when someone else already has a pipe of this name.
    let first = instance(&name, &security, true)?;
    let (requests, incoming) = channel();
    thread::Builder::new()
        .name("yap-window-pipe".into())
        .spawn(move || {
            // Moved in whole, not its raw pointer alone.
            let security = security;
            let mut next = first;
            loop {
                let Some(pipe) = next.take() else {
                    thread::sleep(Duration::from_millis(50));
                    match instance(&name, &security, false) {
                        Ok(pipe) => next = pipe,
                        Err(_) => return,
                    }
                    continue;
                };
                // SAFETY: a valid pipe of our own; blocks until someone comes.
                let there = unsafe {
                    ConnectNamedPipe(pipe.0, None).is_ok() || GetLastError() == ERROR_PIPE_CONNECTED
                };
                // Before this one is served, so the next need not wait for it.
                next = instance(&name, &security, false).unwrap_or_default();
                if there {
                    let requests = requests.clone();
                    let _ = thread::Builder::new()
                        .name("yap-window-client".into())
                        .spawn(move || talk(&pipe, &requests));
                }
            }
        })?;
    Ok(incoming)
}

// SAFETY: only read after it was made, and freed once.
unsafe impl Send for Security {}

fn talk(pipe: &Pipe, requests: &Sender<Request>) {
    let mut waiting: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let mut read = 0u32;
        // SAFETY: a valid pipe, and a buffer that outlives the call.
        let ok = unsafe { ReadFile(pipe.0, Some(&mut buffer), Some(&mut read), None) }.is_ok();
        if !ok || read == 0 {
            return;
        }
        waiting.extend_from_slice(&buffer[..read as usize]);
        while let Some(end) = waiting.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = waiting.drain(..=end).collect();
            let mut out = answer(&line, requests).to_string();
            out.push('\n');
            let mut left = out.as_bytes();
            while !left.is_empty() {
                let mut written = 0u32;
                // SAFETY: a valid pipe, and bytes that outlive the call.
                let ok = unsafe { WriteFile(pipe.0, Some(left), Some(&mut written), None) };
                if ok.is_err() || written == 0 {
                    return;
                }
                left = &left[written as usize..];
            }
        }
        if waiting.len() > LONGEST {
            // Nothing sensible is this long.
            // SAFETY: a valid pipe of our own.
            let _ = unsafe { FlushFileBuffers(pipe.0) };
            return;
        }
    }
}

fn answer(line: &[u8], requests: &Sender<Request>) -> Value {
    let failed = |id: u64, message: String| json!({ "id": id, "error": { "code": "refused", "message": message } });
    let line: Line = match serde_json::from_slice(line) {
        Ok(line) => line,
        Err(error) => return failed(0, format!("not a request: {error}")),
    };
    let (answer, answered) = channel();
    let sent = requests.send(Request {
        method: line.method,
        params: line.params,
        answer,
    });
    let result = match sent {
        Ok(()) => answered
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| Err("yap's window did not answer".into())),
        Err(_) => Err("yap is closing".into()),
    };
    match result {
        Ok(result) => json!({ "id": line.id, "result": result }),
        Err(message) => failed(line.id, message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn answers_each_line_and_nobody_else_can_have_the_name() {
        let name = format!(r"\\.\pipe\yap-window-test-{}", std::process::id());
        let requests = serve(name.clone()).unwrap();
        assert!(serve(name.clone()).is_err(), "the name is taken");
        thread::spawn(move || {
            for request in requests {
                let answer = match request.method.as_str() {
                    "say" => Ok(request.params),
                    other => Err(format!("no {other}")),
                };
                let _ = request.answer.send(answer);
            }
        });
        // One after another, and more than there are places for.
        for round in 0..CLIENTS * 2 {
            let mut pipe = loop {
                match OpenOptions::new().read(true).write(true).open(&name) {
                    Ok(pipe) => break pipe,
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            };
            pipe.write_all(b"{\"id\":7,\"method\":\"say\",\"params\":[1]}\n{\"id\":8,\"method\":\"x\"}\nnonsense\n")
                .unwrap();
            let mut lines = BufReader::new(pipe).lines();
            let mut next =
                || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
            assert_eq!(next(), json!({ "id": 7, "result": [1] }), "{round}");
            assert_eq!(next()["error"]["message"], "no x");
            assert_eq!(next()["id"], 0);
        }
    }
}
