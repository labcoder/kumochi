// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
//! Plays a [`VideoFile`]: the engine gets its bytes as a stream, with no path or address to open
//! anything by, and only the reader Windows has for MP4s gets to read them.

use std::{
    ffi::c_void,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use nsh_core::VideoFile;
use windows::{
    Win32::{
        Foundation::{
            E_NOTIMPL, E_UNEXPECTED, S_FALSE, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION,
        },
        Media::MediaFoundation::{
            IMFAsyncCallback, IMFAsyncResult, IMFAttributes, IMFByteStream, IMFMediaEngine,
            IMFMediaEngineEx, IMFMediaEngineExtension, IMFMediaEngineExtension_Impl,
            IMFSourceResolver, MF_BYTESTREAM_CONTENT_TYPE, MF_MEDIA_ENGINE_CANPLAY,
            MF_MEDIA_ENGINE_CANPLAY_MAYBE, MF_OBJECT_MEDIASOURCE, MF_OBJECT_TYPE,
            MF_RESOLUTION_DISABLE_LOCAL_PLUGINS, MF_RESOLUTION_MEDIASOURCE, MF_RESOLUTION_READ,
        },
        System::Com::{
            ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC,
            STGM_READ, STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END,
            STREAM_SEEK_SET,
        },
    },
    core::{BOOL, BSTR, Error, HRESULT, IUnknown, Interface, OutRef, Ref, Result, implement, w},
};

use super::mf::Mf;

/// What an engine needs to play one open file.
pub(super) struct Source {
    bytes: IMFByteStream,
    /// The engine is made with it.
    pub(super) reader: IMFMediaEngineExtension,
}

impl Source {
    pub(super) fn new(mf: Mf, file: &VideoFile) -> Result<Self> {
        let open = Arc::new(AtomicBool::new(false));
        let bytes = bytes(mf, file, open.clone())?;
        let resolver = mf.source_resolver()?;
        let reader = Mp4Reader { resolver, open }.into();
        Ok(Source { bytes, reader })
    }

    /// Has `engine`, made with this source's reader, load the file. The name is no address, so a
    /// relative one in the file has nothing to resolve against.
    pub(super) fn load(&self, engine: &IMFMediaEngine) -> Result<()> {
        give(engine, &self.bytes)
    }
}

fn give(engine: &IMFMediaEngine, bytes: &IMFByteStream) -> Result<()> {
    let engine = engine.cast::<IMFMediaEngineEx>()?;
    // SAFETY: a call on a live engine with a live stream, which it takes a reference to.
    unsafe { engine.SetSourceFromByteStream(bytes, &BSTR::from("video.mp4")) }
}

/// `file` as Media Foundation reads one, typed as an MP4, while it is `open`.
fn bytes(mf: Mf, file: &VideoFile, open: Arc<AtomicBool>) -> Result<IMFByteStream> {
    let stream: IStream = FileStream {
        file: file.clone(),
        at: Mutex::new(0),
        open,
    }
    .into();
    let bytes = mf.byte_stream(&stream)?;
    let attributes = bytes.cast::<IMFAttributes>()?;
    // SAFETY: a call on a live interface with a terminated string.
    unsafe { attributes.SetString(&MF_BYTESTREAM_CONTENT_TYPE, w!("video/mp4")) }?;
    Ok(bytes)
}

/// Reads the file with the reader registered for MP4s. The engine offers a file that reader refuses
/// to every other one on the machine, and some of those fetch what a file names. So the stream
/// gives its bytes only from here until the MP4 reader refuses them, and the others get none.
#[implement(IMFMediaEngineExtension)]
struct Mp4Reader {
    resolver: IMFSourceResolver,
    open: Arc<AtomicBool>,
}

impl IMFMediaEngineExtension_Impl for Mp4Reader_Impl {
    fn CanPlayType(&self, _: BOOL, _: &BSTR) -> Result<MF_MEDIA_ENGINE_CANPLAY> {
        Ok(MF_MEDIA_ENGINE_CANPLAY_MAYBE)
    }

    fn BeginCreateObject(
        &self,
        name: &BSTR,
        bytes: Ref<IMFByteStream>,
        kind: MF_OBJECT_TYPE,
        cookie: OutRef<IUnknown>,
        callback: Ref<IMFAsyncCallback>,
        state: Ref<IUnknown>,
    ) -> Result<()> {
        if kind != MF_OBJECT_MEDIASOURCE {
            return Err(E_NOTIMPL.into());
        }
        let bytes = bytes.ok()?;
        // Without `MF_RESOLUTION_CONTENT_DOES_NOT_HAVE_TO_MATCH_EXTENSION_OR_MIME_TYPE`, a file
        // its type's reader refuses is refused.
        let flags = MF_RESOLUTION_MEDIASOURCE.0
            | MF_RESOLUTION_READ.0
            | MF_RESOLUTION_DISABLE_LOCAL_PLUGINS.0;
        let mut cancel = None;
        self.open.store(true, Ordering::SeqCst);
        // SAFETY: a call on a live resolver with the engine's own arguments and a local to write
        // to.
        let begun = unsafe {
            self.resolver.BeginCreateObjectFromByteStream(
                bytes,
                name,
                flags as u32,
                None,
                Some(&mut cancel),
                callback.as_ref(),
                state.as_ref(),
            )
        };
        if begun.is_err() {
            self.open.store(false, Ordering::SeqCst);
        } else if !cookie.is_null() {
            cookie.write(cancel)?;
        }
        begun
    }

    fn CancelObjectCreation(&self, cookie: Ref<IUnknown>) -> Result<()> {
        self.open.store(false, Ordering::SeqCst);
        // SAFETY: a call on a live resolver with the cookie it gave.
        unsafe { self.resolver.CancelObjectCreation(cookie.as_ref()) }
    }

    fn EndCreateObject(&self, result: Ref<IMFAsyncResult>) -> Result<IUnknown> {
        let (mut kind, mut source) = (MF_OBJECT_TYPE::default(), None);
        // SAFETY: a call on a live resolver with its own result and locals to write to.
        let ended = unsafe {
            self.resolver
                .EndCreateObjectFromByteStream(result.as_ref(), &mut kind, &mut source)
        };
        let source = ended.and_then(|()| source.ok_or_else(|| E_UNEXPECTED.into()));
        if source.is_err() {
            self.open.store(false, Ordering::SeqCst);
        }
        source
    }
}

/// A [`VideoFile`] as COM reads one, on Media Foundation's own threads.
#[implement(IStream)]
struct FileStream {
    file: VideoFile,
    at: Mutex<u64>,
    /// Whether it may be read: only while the MP4 reader has it.
    open: Arc<AtomicBool>,
}

impl ISequentialStream_Impl for FileStream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        if !self.open.load(Ordering::SeqCst) {
            return STG_E_ACCESSDENIED;
        }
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
#[path = "crafted.rs"]
mod crafted;
#[cfg(test)]
#[path = "open_file_tests.rs"]
mod tests;
