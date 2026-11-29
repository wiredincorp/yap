//! Fixed x64 shared-memory meter ABI. Single control-plane writer, read-only UI
//! views. Every payload slot is atomic; a sequence counter detects mixed snapshots.
use crate::pipe::PipeSecurity;
use micchain_core::passthrough::PassthroughStats;
use serde::Serialize;
use std::{
    io,
    sync::atomic::{AtomicU64, Ordering},
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::HSTRING;

pub const MAGIC: u32 = 0x4d434d32;
pub const BYTES: usize = 112;

#[repr(C)]
struct Block {
    magic: u32,
    version: u32,
    sequence: AtomicU64,
    values: [AtomicU64; 12],
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeterDescriptor {
    pub name: String,
    pub version: u32,
    pub byte_length: usize,
}

pub struct MeterMemory {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    descriptor: MeterDescriptor,
}
// SAFETY: mapped memory remains owned for this value's lifetime. Moving the
// owner transfers its single-writer responsibility to the destination thread.
unsafe impl Send for MeterMemory {}

impl MeterMemory {
    pub fn create(security: &PipeSecurity) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            r"Local\MicChain.Meters.v1.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let attributes = security.attributes();
        // SAFETY: paging-file mapping with explicit user ACL, initialized before
        // the descriptor is published. Windows aligns mapped views to a page.
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(&attributes),
                PAGE_READWRITE,
                0,
                BYTES as u32,
                &HSTRING::from(&name),
            )
            .map_err(io::Error::other)?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "meter mapping already exists",
                ));
            }
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, BYTES);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return Err(io::Error::last_os_error());
            }
            view.Value.cast::<Block>().write(Block {
                magic: MAGIC,
                version: 1,
                sequence: AtomicU64::new(0),
                values: std::array::from_fn(|_| AtomicU64::new(0)),
            });
            Ok(Self {
                handle,
                view,
                descriptor: MeterDescriptor {
                    name,
                    version: 1,
                    byte_length: BYTES,
                },
            })
        }
    }
    pub fn descriptor(&self) -> MeterDescriptor {
        self.descriptor.clone()
    }
    fn block(&self) -> &Block {
        // SAFETY: initialized in create and never unmapped before self is dropped.
        unsafe { &*self.view.Value.cast::<Block>() }
    }
    pub fn publish(&mut self, stats: Option<&PassthroughStats>) {
        let values = match stats {
            Some(s) => [
                s.capture_frames,
                s.render_frames,
                s.capture_glitches,
                s.dropped_frames,
                s.underruns,
                s.underrun_frames,
                u64::from(s.buffered_frames),
                u64::from(s.input_peak.to_bits()),
                u64::from(s.output_peak.to_bits()),
                u64::from(s.latency_ms.to_bits()),
                s.chain_updates,
                1,
            ],
            None => [0; 12],
        };
        let block = self.block();
        block.sequence.fetch_add(1, Ordering::SeqCst);
        for (slot, value) in block.values.iter().zip(values) {
            slot.store(value, Ordering::SeqCst);
        }
        block.sequence.fetch_add(1, Ordering::SeqCst);
    }
}
impl Drop for MeterMemory {
    fn drop(&mut self) {
        // SAFETY: these handles/views are created and owned by this value.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_matches_the_csharp_reader() {
        assert_eq!(size_of::<Block>(), BYTES);
        assert_eq!(std::mem::offset_of!(Block, sequence), 8);
        assert_eq!(std::mem::offset_of!(Block, values), 16);
        let mut memory = MeterMemory::create(&PipeSecurity::current_user_only().unwrap()).unwrap();
        memory.publish(None);
        assert_eq!(memory.block().sequence.load(Ordering::SeqCst), 2);
    }
}
