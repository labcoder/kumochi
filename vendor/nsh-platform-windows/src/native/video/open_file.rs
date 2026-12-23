// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
//! Plays a [`VideoFile`]: the engine gets its bytes as a stream, with no path or address to open
//! anything by.

use std::{
    ffi::c_void,
    sync::{Mutex, PoisonError},
};

use nsh_core::VideoFile;
use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, S_FALSE, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION},
        Media::MediaFoundation::{
            IMFAttributes, IMFMediaEngine, IMFMediaEngineEx, MF_BYTESTREAM_CONTENT_TYPE,
        },
        System::Com::{
            ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC,
            STGM_READ, STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END,
            STREAM_SEEK_SET,
        },
    },
    core::{BSTR, Error, HRESULT, Interface, Ref, Result, implement, w},
};

use super::mf::Mf;

/// Has `engine` load `file`.
pub(super) fn load(mf: Mf, engine: &IMFMediaEngine, file: &VideoFile) -> Result<()> {
    let stream: IStream = FileStream {
        file: file.clone(),
        at: Mutex::new(0),
    }
    .into();
    let bytes = mf.byte_stream(&stream)?;
    // The type chooses the MP4 reader. The name is no address, so a relative one in the file has
    // nothing to resolve against.
    let attributes = bytes.cast::<IMFAttributes>()?;
    // SAFETY: a call on a live interface with a terminated string.
    unsafe { attributes.SetString(&MF_BYTESTREAM_CONTENT_TYPE, w!("video/mp4")) }?;
    let engine = engine.cast::<IMFMediaEngineEx>()?;
    // SAFETY: a call on a live engine with a live stream, which it takes a reference to.
    unsafe { engine.SetSourceFromByteStream(&bytes, &BSTR::from("video.mp4")) }
}

/// A [`VideoFile`] as COM reads one, on Media Foundation's own threads.
#[implement(IStream)]
struct FileStream {
    file: VideoFile,
    at: Mutex<u64>,
}

impl ISequentialStream_Impl for FileStream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        let want = self.file.len().saturating_sub(*at).min(cb.into()) as usize;
        let read = if want == 0 {
            0
        } else {
            let pv = pv.cast::<u8>();
            // A caller may leave its buffer uninitialized, which a slice may not be.
            // SAFETY: the caller's buffer of `cb` bytes, of which `want` is no more.
            unsafe { pv.write_bytes(0, want) };
            // SAFETY: those bytes, now initialized, are this call's alone until it returns.
            let buf = unsafe { std::slice::from_raw_parts_mut(pv, want) };
            match self.file.read_at(buf, *at) {
                Ok(read) => read as u32,
                Err(error) => return Error::from(error).code(),
            }
        };
        *at += u64::from(read);
        if !pcbread.is_null() {
            // SAFETY: the caller's output pointer.
            unsafe { *pcbread = read };
        }
        if read < cb { S_FALSE } else { S_OK }
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for FileStream_Impl {
    fn Seek(&self, by: i64, origin: STREAM_SEEK, now: *mut u64) -> Result<()> {
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        let from = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *at,
            STREAM_SEEK_END => self.file.len(),
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        *at = from
            .checked_add_signed(by)
            .ok_or_else(|| Error::from_hresult(STG_E_INVALIDFUNCTION))?;
        if !now.is_null() {
            // SAFETY: the caller's output pointer.
            unsafe { *now = *at };
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, stat: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        // It has no name to give, whatever the flag asks for.
        // SAFETY: the caller's output pointer.
        unsafe {
            stat.write(STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: self.file.len(),
                grfMode: STGM_READ,
                ..Default::default()
            });
        }
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

#[cfg(test)]
#[path = "open_file_tests.rs"]
mod tests;
