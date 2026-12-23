// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
//! Plays a [`VideoFile`]: AVFoundation asks a resource loader for the bytes of an address only it
//! answers, and the asset may follow no reference to another file or address.

use dispatch2::{DispatchQueue, DispatchRetained, GlobalQueueIdentifier};
use nsh_core::VideoFile;
use objc2::{
    AnyThread, DefinedClass, Message, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSObject, NSString, NSURL};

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
    // SAFETY: AVFoundation's documented API, sent dynamically.
    unsafe {
        let asset: Retained<AnyObject> = msg_send![
            class(c"AVURLAsset")?,
            URLAssetWithURL: &*url,
            options: &*options
        ];
        let restrictions: usize = msg_send![&asset, referenceRestrictions];
        if restrictions != FORBID_ALL {
            log::error!("AVFoundation did not take the video's reference restrictions");
            return None;
        }
        let resources: Retained<AnyObject> = msg_send![&asset, resourceLoader];
        let _: () = msg_send![
            &resources,
            setDelegate: &*loader,
            queue: &*loader.ivars().queue
        ];
        Some((asset, loader))
    }
}

pub(super) struct Ivars {
    file: VideoFile,
    queue: DispatchRetained<DispatchQueue>,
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
            let file = self.ivars().file.clone();
            // A long answer must not hold up the next request, nor its own cancellation.
            DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
                dispatch2::DispatchQoS::UserInitiated,
            ))
            .exec_async(move || {
                let request = request;
                request.answer(&file);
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
        });
        // SAFETY: `NSObject`'s `init`.
        unsafe { msg_send![super(this), init] }
    }
}

/// An `AVAssetResourceLoadingRequest`.
struct Request(Retained<AnyObject>);

// SAFETY: AVFoundation lets any thread answer a loading request; one closure owns this one.
unsafe impl Send for Request {}

impl Request {
    fn answer(&self, file: &VideoFile) {
        // SAFETY: `AVAssetResourceLoadingRequest`'s documented API, sent dynamically.
        unsafe {
            let info: Option<Retained<AnyObject>> = msg_send![&self.0, contentInformationRequest];
            if let Some(info) = info {
                let kind = NSString::from_str("public.mpeg-4");
                let _: () = msg_send![&info, setContentType: &*kind];
                let _: () = msg_send![&info, setContentLength: file.len() as i64];
                let _: () = msg_send![&info, setByteRangeAccessSupported: Bool::YES];
            }
            if self.send(file).is_ok() {
                let _: () = msg_send![&self.0, finishLoading];
            } else {
                let _: () =
                    msg_send![&self.0, finishLoadingWithError: std::ptr::null::<AnyObject>()];
            }
        }
    }

    /// Sends the bytes the request asks for, until it is cancelled.
    fn send(&self, file: &VideoFile) -> std::io::Result<()> {
        // SAFETY: `AVAssetResourceLoadingDataRequest`'s documented API, sent dynamically.
        unsafe {
            let data: Option<Retained<AnyObject>> = msg_send![&self.0, dataRequest];
            let Some(data) = data else { return Ok(()) };
            let start: i64 = msg_send![&data, requestedOffset];
            let length: isize = msg_send![&data, requestedLength];
            let to_end: Bool = msg_send![&data, requestsAllDataToEndOfResource];
            let (mut at, end) = range(start, length, to_end.as_bool(), file.len());
            let mut chunk = vec![0; CHUNK];
            while at < end {
                let cancelled: Bool = msg_send![&self.0, isCancelled];
                if cancelled.as_bool() {
                    return Ok(());
                }
                let want = usize::try_from(end - at).unwrap_or(CHUNK).min(CHUNK);
                let read = file.read_at(&mut chunk[..want], at)?;
                if read == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                autoreleasepool(|_| {
                    let bytes = NSData::with_bytes(&chunk[..read]);
                    let _: () = msg_send![&data, respondWithData: &*bytes];
                });
                at += read as u64;
            }
        }
        Ok(())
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
    use super::range;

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
