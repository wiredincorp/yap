//! Host-side COM objects a VST3 plugin talks back to: the host application,
//! messages and attribute lists for controller/processor communication, and
//! memory streams for state.
//!
//! All of these live on the plugin thread. None is used from the audio thread.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};

pub(crate) fn write_string128(target: *mut String128, text: &str) -> tresult {
    if target.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: the SDK caller provides writable String128 storage.
    unsafe {
        *target = [0; 128];
        for (slot, unit) in (*target).iter_mut().take(127).zip(text.encode_utf16()) {
            *slot = unit;
        }
    }
    kResultOk
}

pub(crate) fn read_string128(text: &String128) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// The host as plugins see it.
pub(crate) struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        write_string128(name, "yap")
    }

    unsafe fn createInstance(
        &self,
        _cid: *mut TUID,
        iid: *mut TUID,
        object: *mut *mut c_void,
    ) -> tresult {
        if object.is_null() || iid.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller passes a 16-byte interface ID and an out pointer.
        unsafe {
            *object = ptr::null_mut();
            let wanted = *iid.cast::<[u8; 16]>();
            if wanted == IMessage::IID {
                if let Some(message) = ComWrapper::new(Message::default()).to_com_ptr::<IMessage>()
                {
                    *object = message.into_raw().cast();
                    return kResultOk;
                }
            } else if wanted == IAttributeList::IID
                && let Some(list) =
                    ComWrapper::new(AttributeList::default()).to_com_ptr::<IAttributeList>()
            {
                *object = list.into_raw().cast();
                return kResultOk;
            }
        }
        kNoInterface
    }
}

#[derive(Clone)]
enum Attribute {
    Int(i64),
    Float(f64),
    String(Vec<u16>),
    Binary(Vec<u8>),
}

#[derive(Default)]
pub(crate) struct AttributeList {
    values: RefCell<HashMap<String, Attribute>>,
}

impl Class for AttributeList {
    type Interfaces = (IAttributeList,);
}

fn key(id: IAttributeList_::AttrID) -> Option<String> {
    if id.is_null() {
        return None;
    }
    // SAFETY: attribute IDs are NUL-terminated C strings.
    Some(
        unsafe { CStr::from_ptr(id.cast::<c_char>()) }
            .to_string_lossy()
            .into_owned(),
    )
}

impl IAttributeListTrait for AttributeList {
    unsafe fn setInt(&self, id: IAttributeList_::AttrID, value: int64) -> tresult {
        let Some(key) = key(id) else {
            return kInvalidArgument;
        };
        self.values.borrow_mut().insert(key, Attribute::Int(value));
        kResultOk
    }

    unsafe fn getInt(&self, id: IAttributeList_::AttrID, value: *mut int64) -> tresult {
        match (key(id), value.is_null()) {
            (Some(key), false) => match self.values.borrow().get(&key) {
                Some(Attribute::Int(v)) => {
                    // SAFETY: checked non-null out pointer.
                    unsafe { *value = *v };
                    kResultOk
                }
                _ => kResultFalse,
            },
            _ => kInvalidArgument,
        }
    }

    unsafe fn setFloat(&self, id: IAttributeList_::AttrID, value: f64) -> tresult {
        let Some(key) = key(id) else {
            return kInvalidArgument;
        };
        self.values
            .borrow_mut()
            .insert(key, Attribute::Float(value));
        kResultOk
    }

    unsafe fn getFloat(&self, id: IAttributeList_::AttrID, value: *mut f64) -> tresult {
        match (key(id), value.is_null()) {
            (Some(key), false) => match self.values.borrow().get(&key) {
                Some(Attribute::Float(v)) => {
                    // SAFETY: checked non-null out pointer.
                    unsafe { *value = *v };
                    kResultOk
                }
                _ => kResultFalse,
            },
            _ => kInvalidArgument,
        }
    }

    unsafe fn setString(&self, id: IAttributeList_::AttrID, string: *const TChar) -> tresult {
        let Some(key) = key(id) else {
            return kInvalidArgument;
        };
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut text = Vec::new();
        // SAFETY: a NUL-terminated UTF-16 string from the plugin.
        unsafe {
            let mut cursor = string;
            while *cursor != 0 && text.len() < 1 << 20 {
                text.push(*cursor);
                cursor = cursor.add(1);
            }
        }
        self.values
            .borrow_mut()
            .insert(key, Attribute::String(text));
        kResultOk
    }

    unsafe fn getString(
        &self,
        id: IAttributeList_::AttrID,
        string: *mut TChar,
        size_in_bytes: uint32,
    ) -> tresult {
        let (Some(key), false) = (key(id), string.is_null()) else {
            return kInvalidArgument;
        };
        match self.values.borrow().get(&key) {
            Some(Attribute::String(text)) => {
                let capacity = size_in_bytes as usize / 2;
                if capacity == 0 {
                    return kInvalidArgument;
                }
                let count = text.len().min(capacity - 1);
                // SAFETY: the caller provides `size_in_bytes` of writable storage.
                unsafe {
                    for (index, unit) in text[..count].iter().enumerate() {
                        *string.add(index) = *unit as TChar;
                    }
                    *string.add(count) = 0;
                }
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setBinary(
        &self,
        id: IAttributeList_::AttrID,
        data: *const c_void,
        size_in_bytes: uint32,
    ) -> tresult {
        let Some(key) = key(id) else {
            return kInvalidArgument;
        };
        let bytes = if size_in_bytes == 0 {
            Vec::new()
        } else if data.is_null() {
            return kInvalidArgument;
        } else {
            // SAFETY: the caller provides `size_in_bytes` readable bytes.
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size_in_bytes as usize) }
                .to_vec()
        };
        self.values
            .borrow_mut()
            .insert(key, Attribute::Binary(bytes));
        kResultOk
    }

    unsafe fn getBinary(
        &self,
        id: IAttributeList_::AttrID,
        data: *mut *const c_void,
        size_in_bytes: *mut uint32,
    ) -> tresult {
        let (Some(key), false, false) = (key(id), data.is_null(), size_in_bytes.is_null()) else {
            return kInvalidArgument;
        };
        match self.values.borrow().get(&key) {
            // The pointer stays valid while the list lives and the key is not
            // overwritten, which is the SDK's documented contract.
            Some(Attribute::Binary(bytes)) => {
                // SAFETY: checked non-null out pointers.
                unsafe {
                    *data = bytes.as_ptr().cast();
                    *size_in_bytes = bytes.len() as u32;
                }
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

pub(crate) struct Message {
    id: RefCell<Vec<u8>>,
    attributes: ComPtr<IAttributeList>,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            id: RefCell::new(vec![0]),
            attributes: ComWrapper::new(AttributeList::default())
                .to_com_ptr()
                .expect("attribute list implements IAttributeList"),
        }
    }
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.borrow().as_ptr().cast()
    }

    unsafe fn setMessageID(&self, id: FIDString) {
        let mut bytes = if id.is_null() {
            Vec::new()
        } else {
            // SAFETY: message IDs are NUL-terminated C strings.
            unsafe { CStr::from_ptr(id) }.to_bytes().to_vec()
        };
        bytes.push(0);
        *self.id.borrow_mut() = bytes;
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        // Borrowed reference, per the SDK: no AddRef.
        self.attributes.as_ptr()
    }
}

/// A growable in-memory `IBStream` used to read and write plugin state.
#[derive(Default)]
pub(crate) struct MemoryStream {
    data: RefCell<Vec<u8>>,
    position: Cell<usize>,
}

impl MemoryStream {
    pub(crate) fn with_data(data: Vec<u8>) -> Self {
        Self {
            data: RefCell::new(data),
            position: Cell::new(0),
        }
    }

    pub(crate) fn take(&self) -> Vec<u8> {
        self.position.set(0);
        std::mem::take(&mut self.data.borrow_mut())
    }
}

impl Class for MemoryStream {
    type Interfaces = (IBStream,);
}

/// Upper bound for one plugin state, to stop a runaway plugin exhausting memory.
const MAX_STATE_BYTES: usize = 64 << 20;

impl IBStreamTrait for MemoryStream {
    unsafe fn read(&self, buffer: *mut c_void, count: int32, read: *mut int32) -> tresult {
        if count < 0 || (count > 0 && buffer.is_null()) {
            return kInvalidArgument;
        }
        let data = self.data.borrow();
        let start = self.position.get().min(data.len());
        let n = (count as usize).min(data.len() - start);
        // SAFETY: the caller provides `count` writable bytes.
        unsafe {
            ptr::copy_nonoverlapping(data[start..].as_ptr(), buffer.cast::<u8>(), n);
            if !read.is_null() {
                *read = n as int32;
            }
        }
        self.position.set(start + n);
        kResultOk
    }

    unsafe fn write(&self, buffer: *mut c_void, count: int32, written: *mut int32) -> tresult {
        if count < 0 || (count > 0 && buffer.is_null()) {
            return kInvalidArgument;
        }
        let mut data = self.data.borrow_mut();
        let start = self.position.get();
        let end = start + count as usize;
        if end > MAX_STATE_BYTES {
            return kOutOfMemory;
        }
        if data.len() < end {
            data.resize(end, 0);
        }
        // SAFETY: the caller provides `count` readable bytes.
        unsafe {
            ptr::copy_nonoverlapping(
                buffer.cast::<u8>(),
                data[start..end].as_mut_ptr(),
                count as usize,
            );
            if !written.is_null() {
                *written = count;
            }
        }
        self.position.set(end);
        kResultOk
    }

    unsafe fn seek(&self, offset: int64, mode: int32, result: *mut int64) -> tresult {
        let base = match mode {
            IBStream_::IStreamSeekMode_::kIBSeekSet => 0,
            IBStream_::IStreamSeekMode_::kIBSeekCur => self.position.get() as i64,
            IBStream_::IStreamSeekMode_::kIBSeekEnd => self.data.borrow().len() as i64,
            _ => return kInvalidArgument,
        };
        let target = base.saturating_add(offset);
        if !(0..=MAX_STATE_BYTES as i64).contains(&target) {
            return kInvalidArgument;
        }
        self.position.set(target as usize);
        if !result.is_null() {
            // SAFETY: checked non-null out pointer.
            unsafe { *result = target };
        }
        kResultOk
    }

    unsafe fn tell(&self, position: *mut int64) -> tresult {
        if position.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: checked non-null out pointer.
        unsafe { *position = self.position.get() as i64 };
        kResultOk
    }
}

/// Runs `write` against a fresh stream and returns the bytes it produced.
pub(crate) fn capture_state(write: impl FnOnce(*mut IBStream) -> tresult) -> Option<Vec<u8>> {
    let stream = ComWrapper::new(MemoryStream::default());
    let pointer = stream.to_com_ptr::<IBStream>()?;
    if write(pointer.as_ptr()) != kResultOk {
        return None;
    }
    Some(stream.take())
}

/// A stream positioned at the start of `bytes`, for `setState` calls.
pub(crate) fn state_stream(bytes: Vec<u8>) -> (ComWrapper<MemoryStream>, ComPtr<IBStream>) {
    let stream = ComWrapper::new(MemoryStream::with_data(bytes));
    let pointer = stream
        .to_com_ptr::<IBStream>()
        .expect("memory stream implements IBStream");
    (stream, pointer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_streams_round_trip_and_seek() {
        let stream = ComWrapper::new(MemoryStream::default());
        let pointer = stream.to_com_ptr::<IBStream>().unwrap();
        let mut bytes = *b"hello world";
        let (mut written, mut read, mut position) = (0, 0, 0i64);
        // SAFETY: valid buffers and out pointers for every call.
        unsafe {
            assert_eq!(
                pointer.write(bytes.as_mut_ptr().cast(), 11, &mut written),
                kResultOk
            );
            assert_eq!(written, 11);
            assert_eq!(
                pointer.seek(6, IBStream_::IStreamSeekMode_::kIBSeekSet, &mut position),
                kResultOk
            );
            let mut out = [0u8; 16];
            assert_eq!(
                pointer.read(out.as_mut_ptr().cast(), 16, &mut read),
                kResultOk
            );
            assert_eq!(&out[..read as usize], b"world");
            assert_eq!(pointer.tell(&mut position), kResultOk);
            assert_eq!(position, 11);
            assert_eq!(
                pointer.seek(-1, IBStream_::IStreamSeekMode_::kIBSeekSet, ptr::null_mut()),
                kInvalidArgument
            );
        }
        assert_eq!(stream.take(), b"hello world");
    }

    #[test]
    fn the_host_creates_messages_with_attribute_lists() {
        let host = ComWrapper::new(HostApp)
            .to_com_ptr::<IHostApplication>()
            .unwrap();
        let mut iid: TUID = unsafe { std::mem::transmute(IMessage::IID) };
        let mut cid = iid;
        let mut object = ptr::null_mut();
        // SAFETY: valid IDs and out pointer; the message is released by ComPtr.
        unsafe {
            assert_eq!(
                host.createInstance(&mut cid, &mut iid, &mut object),
                kResultOk
            );
            let message = ComPtr::from_raw(object.cast::<IMessage>()).unwrap();
            message.setMessageID(c"Hello".as_ptr());
            assert_eq!(CStr::from_ptr(message.getMessageID()), c"Hello");
            let attributes = vst3::ComRef::from_raw(message.getAttributes()).unwrap();
            assert_eq!(attributes.setInt(c"n".as_ptr(), 42), kResultOk);
            let mut value = 0;
            assert_eq!(attributes.getInt(c"n".as_ptr(), &mut value), kResultOk);
            assert_eq!(value, 42);
            let blob = [1u8, 2, 3];
            attributes.setBinary(c"b".as_ptr(), blob.as_ptr().cast(), 3);
            let (mut data, mut size) = (ptr::null(), 0);
            assert_eq!(
                attributes.getBinary(c"b".as_ptr(), &mut data, &mut size),
                kResultOk
            );
            assert_eq!(
                std::slice::from_raw_parts(data.cast::<u8>(), size as usize),
                blob
            );
            let text: Vec<u16> = "hi\0".encode_utf16().collect();
            attributes.setString(c"s".as_ptr(), text.as_ptr().cast());
            let mut out = [0 as TChar; 8];
            assert_eq!(
                attributes.getString(c"s".as_ptr(), out.as_mut_ptr(), 16),
                kResultOk
            );
            assert_eq!(&out[..3], &[b'h' as TChar, b'i' as TChar, 0]);
        }
    }
}
