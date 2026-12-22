//! Fixed x64 shared-memory meter ABI. Single control-plane writer, read-only UI
//! views. Every payload slot is atomic; a sequence counter detects mixed snapshots.
use crate::pipe::PipeSecurity;
use micchain_core::analysis::REPORTED_EQ_BANDS;
use micchain_core::analysis::{AnalysisFrame, SPECTRUM_BINS};
use micchain_core::chain::MAX_EFFECTS;
use micchain_core::passthrough::PassthroughStats;
use serde::Serialize;
use std::{
    io,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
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

/// Creates a fresh, zeroed mapping of `bytes` that only this user can open.
fn create_mapping(
    prefix: &str,
    bytes: usize,
    security: &PipeSecurity,
) -> io::Result<(HANDLE, MEMORY_MAPPED_VIEW_ADDRESS, String)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        r"Local\{prefix}.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let attributes = security.attributes();
    // SAFETY: paging-file mapping with explicit user ACL. The caller
    // initializes it before publishing the name. Windows aligns mapped views
    // to a page.
    unsafe {
        let handle = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            Some(&attributes),
            PAGE_READWRITE,
            0,
            bytes as u32,
            &HSTRING::from(&name),
        )
        .map_err(io::Error::other)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "shared mapping already exists",
            ));
        }
        let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, bytes);
        if view.Value.is_null() {
            let _ = CloseHandle(handle);
            return Err(io::Error::last_os_error());
        }
        Ok((handle, view, name))
    }
}

impl MeterMemory {
    pub fn create(security: &PipeSecurity) -> io::Result<Self> {
        let (handle, view, name) = create_mapping("MicChain.Meters.v1", BYTES, security)?;
        // SAFETY: the view is BYTES long, page aligned, and not yet shared.
        unsafe {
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
            slot.store(value, Ordering::Relaxed);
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

pub const ANALYSIS_MAGIC: u32 = 0x4d434132;
/// Input spectrum, output spectrum, stage input levels, stage gain
/// reductions, then each stage's dynamic EQ band gain changes. All f32.
pub const ANALYSIS_VALUES: usize =
    2 * SPECTRUM_BINS + 2 * MAX_EFFECTS + MAX_EFFECTS * REPORTED_EQ_BANDS;
pub const ANALYSIS_BYTES: usize = 40 + 4 * ANALYSIS_VALUES;

/// Shared spectrum and stage meter layout for the effect editors. Like the
/// meters: one writer, a sequence counter that is odd during a write.
#[repr(C)]
struct AnalysisBlock {
    magic: u32,
    version: u32,
    sequence: AtomicU64,
    sample_rate: AtomicU32,
    bins: u32,
    stages: u32,
    bands: u32,
    /// Bit 0: audio is running, so the values are live.
    flags: AtomicU32,
    reserved: u32,
    values: [AtomicU32; ANALYSIS_VALUES],
}

pub struct AnalysisMemory {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    descriptor: MeterDescriptor,
    live: bool,
}
// SAFETY: as for MeterMemory.
unsafe impl Send for AnalysisMemory {}

impl AnalysisMemory {
    pub fn create(security: &PipeSecurity) -> io::Result<Self> {
        let (handle, view, name) =
            create_mapping("MicChain.Analysis.v1", ANALYSIS_BYTES, security)?;
        // SAFETY: the view is ANALYSIS_BYTES long, page aligned, and not yet shared.
        unsafe {
            view.Value.cast::<AnalysisBlock>().write(AnalysisBlock {
                magic: ANALYSIS_MAGIC,
                version: 1,
                sequence: AtomicU64::new(0),
                sample_rate: AtomicU32::new(0),
                bins: SPECTRUM_BINS as u32,
                stages: MAX_EFFECTS as u32,
                bands: REPORTED_EQ_BANDS as u32,
                flags: AtomicU32::new(0),
                reserved: 0,
                values: std::array::from_fn(|_| AtomicU32::new(0)),
            });
        }
        Ok(Self {
            handle,
            view,
            descriptor: MeterDescriptor {
                name,
                version: 1,
                byte_length: ANALYSIS_BYTES,
            },
            live: false,
        })
    }

    pub fn descriptor(&self) -> MeterDescriptor {
        self.descriptor.clone()
    }

    fn block(&self) -> &AnalysisBlock {
        // SAFETY: initialized in create and never unmapped before self is dropped.
        unsafe { &*self.view.Value.cast::<AnalysisBlock>() }
    }

    /// Publishes a reading, or marks the values stale when audio stopped.
    pub fn publish(&mut self, frame: Option<&AnalysisFrame>) {
        if frame.is_none() && !self.live {
            return;
        }
        self.live = frame.is_some();
        let block = self.block();
        block.sequence.fetch_add(1, Ordering::SeqCst);
        match frame {
            Some(frame) => {
                block.sample_rate.store(frame.sample_rate, Ordering::SeqCst);
                let values = frame
                    .input
                    .iter()
                    .chain(&frame.output)
                    .chain(&frame.stage_input_db)
                    .chain(&frame.stage_reduction_db)
                    .chain(frame.band_delta_db.iter().flatten());
                for (slot, value) in block.values.iter().zip(values) {
                    slot.store(value.to_bits(), Ordering::Relaxed);
                }
                block.flags.store(1, Ordering::SeqCst);
            }
            None => block.flags.store(0, Ordering::SeqCst),
        }
        block.sequence.fetch_add(1, Ordering::SeqCst);
    }
}

impl Drop for AnalysisMemory {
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

    #[test]
    fn analysis_layout_matches_the_csharp_reader() {
        assert_eq!(size_of::<AnalysisBlock>(), ANALYSIS_BYTES);
        assert_eq!(ANALYSIS_BYTES, 2728);
        assert_eq!(std::mem::offset_of!(AnalysisBlock, flags), 32);
        assert_eq!(std::mem::offset_of!(AnalysisBlock, values), 40);
        let mut memory =
            AnalysisMemory::create(&PipeSecurity::current_user_only().unwrap()).unwrap();
        // Nothing to retract before anything was live.
        memory.publish(None);
        assert_eq!(memory.block().sequence.load(Ordering::SeqCst), 0);
        let (_tap, mut analyzer) = micchain_core::analysis::analysis(48_000);
        memory.publish(Some(analyzer.update()));
        assert_eq!(memory.block().flags.load(Ordering::SeqCst), 1);
        assert_eq!(memory.block().sample_rate.load(Ordering::SeqCst), 48_000);
        memory.publish(None);
        assert_eq!(memory.block().flags.load(Ordering::SeqCst), 0);
        assert_eq!(memory.block().sequence.load(Ordering::SeqCst), 4);
    }
}
