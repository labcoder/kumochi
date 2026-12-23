// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
//! Plays a [`VideoFile`]: AVFoundation asks a resource loader for the bytes of an address only it
//! answers, and the asset may follow no reference to another file or address.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use dispatch2::{DispatchQueue, DispatchRetained, GlobalQueueIdentifier};
use nsh_core::VideoFile;
use objc2::{
    AnyThread, DefinedClass, Message, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSNumber, NSObject, NSPOSIXErrorDomain, NSString, NSURL,
};

use super::class;

/// An address no protocol serves, so AVFoundation asks the loader for it.
const ADDRESS: &str = "nsh-open-file:///video.mp4";
/// `AVURLAssetReferenceRestrictionsKey`.
const RESTRICTIONS: &str = "AVURLAssetReferenceRestrictionsKey";
/// `AVAssetReferenceRestrictionForbidAll`.
const FORBID_ALL: usize = 0xFFFF;
/// How much one answer carries, so a request AVFoundation cancels stops soon.
const CHUNK: usize = 256 * 1024;

/// An asset that reads `file`, and the loader that answers for it: the asset doesn't keep the
/// loader alive. `None` when AVFoundation has no such asset, or doesn't confirm that it follows no
/// reference out of the file.
pub(super) fn asset(file: &VideoFile) -> Option<(Retained<AnyObject>, Retained<FileLoader>)> {
    let url = NSURL::URLWithString(&NSString::from_str(ADDRESS))?;
    let options = NSDictionary::from_slices(
        &[&*NSString::from_str(RESTRICTIONS)],
        &[&*NSNumber::new_usize(FORBID_ALL)],
    );
    let loader = FileLoader::new(file.clone());
    let class = class(c"AVURLAsset")?;
    // SAFETY: `AVURLAsset`'s documented constructor.
    let asset: Retained<AnyObject> =
        unsafe { msg_send![class, URLAssetWithURL: &*url, options: &*options] };
    // SAFETY: `AVAsset`'s documented property.
    let restrictions: usize = unsafe { msg_send![&asset, referenceRestrictions] };
    if restrictions != FORBID_ALL {
        log::error!("AVFoundation did not take the video's reference restrictions");
        return None;
    }
    // SAFETY: `AVURLAsset`'s documented property.
    let resources: Retained<AnyObject> = unsafe { msg_send![&asset, resourceLoader] };
    let queue = &*loader.ivars().queue;
    // SAFETY: `AVAssetResourceLoader`'s documented method; it keeps the queue, not the delegate.
    let _: () = unsafe { msg_send![&resources, setDelegate: &*loader, queue: queue] };
    Some((asset, loader))
}

pub(super) struct Ivars {
    file: VideoFile,
    queue: DispatchRetained<DispatchQueue>,
    /// The video closed: what is still being sent stops.
    closed: Arc<AtomicBool>,
}

define_class!(
    /// Answers AVFoundation's requests with the open file's bytes.
    #[unsafe(super(NSObject))]
    #[name = "NshOpenFileLoader"]
    #[ivars = Ivars]
    pub(super) struct FileLoader;

    impl FileLoader {
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn load(&self, _loader: &AnyObject, request: &AnyObject) -> Bool {
            let request = Request(request.retain());
            let (file, closed) = (self.ivars().file.clone(), self.ivars().closed.clone());
            // A long answer must not hold up the next request, nor its own cancellation.
            DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
                dispatch2::DispatchQoS::UserInitiated,
            ))
            .exec_async(move || {
                let request = request;
                request.answer(&file, &closed);
            });
            Bool::YES
        }
    }
);

impl FileLoader {
    fn new(file: VideoFile) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars {
            file,
            queue: DispatchQueue::new("nsh.open-file", None),
            closed: Arc::default(),
        });
        // SAFETY: `NSObject`'s `init`.
        unsafe { msg_send![super(this), init] }
    }

    /// Ends what is still being sent: the player may outlive the video for its last frame.
    pub(super) fn close(&self) {
        self.ivars().closed.store(true, Ordering::Relaxed);
    }
}

/// An `AVAssetResourceLoadingRequest`.
struct Request(Retained<AnyObject>);

// SAFETY: AVFoundation lets any thread answer a loading request; one closure owns this one.
unsafe impl Send for Request {}

impl Request {
    fn answer(&self, file: &VideoFile, closed: &AtomicBool) {
        let ended = || {
            // SAFETY: `AVAssetResourceLoadingRequest`'s documented property.
            let cancelled: Bool = unsafe { msg_send![&self.0, isCancelled] };
            if cancelled.as_bool() {
                Some(End::Cancelled)
            } else {
                let closed = closed.load(Ordering::Relaxed);
                closed.then(|| End::Failed(io::ErrorKind::Interrupted.into()))
            }
        };
        let end = ended().unwrap_or_else(|| {
            self.describe(file);
            self.send(file, ended)
        });
        match end {
            // AVFoundation has let go of a request it cancelled: nothing may finish it.
            End::Cancelled => {}
            End::Sent => {
                // SAFETY: the request's documented method.
                let _: () = unsafe { msg_send![&self.0, finishLoading] };
            }
            End::Failed(error) => {
                const EIO: i32 = 5;
                let code = error.raw_os_error().unwrap_or(EIO);
                // SAFETY: a constant of Foundation's.
                let domain = unsafe { NSPOSIXErrorDomain };
                let error = NSError::new(code as isize, domain);
                // SAFETY: the request's documented method.
                let _: () = unsafe { msg_send![&self.0, finishLoadingWithError: &*error] };
            }
        }
    }

    /// Says what the file is, when the request asks.
    fn describe(&self, file: &VideoFile) {
        // SAFETY: `AVAssetResourceLoadingRequest`'s documented property.
        let info: Option<Retained<AnyObject>> =
            unsafe { msg_send![&self.0, contentInformationRequest] };
        let Some(info) = info else { return };
        let kind = NSString::from_str("public.mpeg-4");
        // SAFETY: `AVAssetResourceLoadingContentInformationRequest`'s documented property.
        let _: () = unsafe { msg_send![&info, setContentType: &*kind] };
        // SAFETY: as above.
        let _: () = unsafe { msg_send![&info, setContentLength: file.len() as i64] };
        // SAFETY: as above.
        let _: () = unsafe { msg_send![&info, setByteRangeAccessSupported: Bool::YES] };
    }

    /// Sends the bytes the request asks for, until `ended` says it is over.
    fn send(&self, file: &VideoFile, ended: impl Fn() -> Option<End>) -> End {
        // SAFETY: `AVAssetResourceLoadingRequest`'s documented property.
        let data: Option<Retained<AnyObject>> = unsafe { msg_send![&self.0, dataRequest] };
        let Some(data) = data else {
            return ended().unwrap_or(End::Sent);
        };
        // SAFETY: `AVAssetResourceLoadingDataRequest`'s documented property.
        let start: i64 = unsafe { msg_send![&data, requestedOffset] };
        // SAFETY: as above.
        let length: isize = unsafe { msg_send![&data, requestedLength] };
        // SAFETY: as above.
        let to_end: Bool = unsafe { msg_send![&data, requestsAllDataToEndOfResource] };
        let range = range(start, length, to_end.as_bool(), file.len());
        send(file, range, ended, |bytes| {
            autoreleasepool(|_| {
                let bytes = NSData::with_bytes(bytes);
                // SAFETY: the data request's documented method, which keeps the data.
                let _: () = unsafe { msg_send![&data, respondWithData: &*bytes] };
            });
        })
    }
}

/// How a request ends.
#[derive(Debug)]
enum End {
    /// With every byte it asked for.
    Sent,
    /// AVFoundation cancelled it.
    Cancelled,
    /// The file could not be read, or the video closed.
    Failed(io::Error),
}

/// Gives `give` the bytes of `file` from `at` to `end`, piece by piece, until `ended`.
fn send(
    file: &VideoFile,
    (mut at, end): (u64, u64),
    ended: impl Fn() -> Option<End>,
    mut give: impl FnMut(&[u8]),
) -> End {
    let mut chunk = vec![0; CHUNK.min(usize::try_from(end - at).unwrap_or(CHUNK))];
    loop {
        if let Some(ended) = ended() {
            return ended;
        }
        if at == end {
            return End::Sent;
        }
        let want = chunk.len().min(usize::try_from(end - at).unwrap_or(CHUNK));
        let read = file.read_at(&mut chunk[..want], at);
        // The read may have taken a while, and how it went no longer matters if the request ended.
        if let Some(ended) = ended() {
            return ended;
        }
        let read = match read {
            Ok(0) => return End::Failed(io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => read,
            Err(error) => return End::Failed(error),
        };
        give(&chunk[..read]);
        at += read as u64;
    }
}

/// The bytes of a file of `len` a request asks for: where they start and end.
fn range(start: i64, length: isize, to_end: bool, len: u64) -> (u64, u64) {
    let start = u64::try_from(start).unwrap_or(0).min(len);
    let end = if to_end {
        len
    } else {
        start.saturating_add(length.max(0) as u64).min(len)
    };
    (start, end)
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs::File, time::Instant};

    use super::*;

    /// A second of video, its `moov` after its `mdat`.
    const CLIP: &[u8] = include_bytes!("../../../nsh-platform-windows/src/native/video/clip.mp4");

    /// `bytes` as an open file with no name left, and a handle that can change it.
    fn opened(bytes: &[u8]) -> (VideoFile, File) {
        let name = format!("nsh-open-file-{:?}", std::thread::current().id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).unwrap();
        let change = File::options().write(true).open(&path).unwrap();
        let file = VideoFile::mp4(File::open(&path).unwrap());
        std::fs::remove_file(path).unwrap();
        (file.unwrap().expect("an MP4"), change)
    }

    /// Whether AVFoundation can play `file`, and for how many seconds. Waits for the answer.
    fn loads(asset: &AnyObject) -> (bool, f64) {
        // SAFETY: `AVAsset`'s documented properties, read off the main thread.
        let playable: Bool = unsafe { msg_send![asset, isPlayable] };
        // SAFETY: as above.
        let duration: super::super::CMTime = unsafe { msg_send![asset, duration] };
        (playable.as_bool(), duration.seconds())
    }

    #[test]
    fn avfoundation_reads_the_open_file_and_nothing_once_it_closed() {
        assert!(super::super::av_foundation());
        let (file, _) = opened(CLIP);
        let (whole, _loader) = asset(&file).expect("references forbidden");
        assert_eq!(loads(&whole), (true, 1.0));

        let begun = Instant::now();
        let (closed, loader) = asset(&file).expect("references forbidden");
        loader.close();
        assert!(!loads(&closed).0, "a closed video is not read");
        let (cut, change) = opened(CLIP);
        change.set_len(100).unwrap();
        let (cut, _loader) = asset(&cut).expect("references forbidden");
        assert!(!loads(&cut).0, "a file cut short is an error");
        assert!(begun.elapsed().as_secs() < 5, "each request was ended");
    }

    /// What `send` gives of a file a little over two pieces long, all but its first bytes, and
    /// how it ends when `ended` says so at its `n`th question.
    fn sent(ended: impl Fn(u32) -> Option<End>, cut: Option<u64>) -> (usize, End) {
        let mut bytes = vec![7; 2 * CHUNK + 1];
        bytes[..8].copy_from_slice(b"\0\0\0\x08ftyp");
        let (file, change) = opened(&bytes);
        if let Some(len) = cut {
            change.set_len(len).unwrap();
        }
        let (asked, mut got) = (Cell::new(0), Vec::new());
        let ended = || {
            asked.set(asked.get() + 1);
            ended(asked.get())
        };
        let end = send(&file, (4, file.len()), ended, |piece| {
            got.extend_from_slice(piece);
        });
        assert!(got == bytes[4..4 + got.len()], "the file's own bytes");
        (got.len(), end)
    }

    #[test]
    fn a_request_ends_as_sent_cancelled_or_failed() {
        let whole = 2 * CHUNK - 3;
        assert!(matches!(sent(|_| None, None), (n, End::Sent) if n == whole));
        // Before the first read, during it, and after the last piece.
        for (question, given) in [(1, 0), (2, 0), (3, CHUNK), (5, whole)] {
            let cancel = |n| (n == question).then_some(End::Cancelled);
            let (got, end) = sent(cancel, None);
            assert!(matches!(end, End::Cancelled), "{question}: {end:?}");
            assert_eq!(got, given, "{question}");
        }
        // A read that fails after the request was cancelled doesn't make it a failure.
        let (got, end) = sent(|n| (n == 2).then_some(End::Cancelled), Some(4));
        assert!(matches!(end, End::Cancelled), "{end:?}");
        assert_eq!(got, 0);
        let (got, end) = sent(|_| None, Some(4 + CHUNK as u64));
        assert_eq!(got, CHUNK);
        let End::Failed(error) = end else {
            panic!("{end:?}")
        };
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_request_stays_inside_the_file() {
        assert_eq!(range(0, 2, false, 10), (0, 2));
        assert_eq!(range(4, 6, false, 10), (4, 10));
        assert_eq!(range(4, 7, false, 10), (4, 10));
        assert_eq!(range(4, 1, true, 10), (4, 10));
        assert_eq!(range(10, 1, false, 10), (10, 10));
        assert_eq!(range(11, 1, true, 10), (10, 10));
        assert_eq!(range(-1, -1, false, 10), (0, 0));
        assert_eq!(range(0, 2, false, 0), (0, 0));
    }
}
