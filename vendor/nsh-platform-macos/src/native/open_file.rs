// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
//! Plays a [`VideoFile`]: AVFoundation opens the number of a descriptor this process already holds, and
//! follows no reference from it to another file or address.

use std::os::fd::{AsFd, IntoRawFd};

use nsh_core::VideoFile;
use objc2::{
    ffi::{OBJC_ASSOCIATION_RETAIN, objc_setAssociatedObject},
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use super::class;

/// `AVURLAssetReferenceRestrictionsKey`.
const RESTRICTIONS: &str = "AVURLAssetReferenceRestrictionsKey";
/// `AVAssetReferenceRestrictionForbidAll`.
const FORBID_ALL: usize = 0xFFFF;
/// The value of `AVURLAssetOverrideMIMETypeKey`, a constant only macOS 14 and later have.
const TYPE: &str = "AVURLAssetOutOfBandMIMETypeKey";

/// An asset that reads `file`. `None` when AVFoundation has no such asset, or doesn't confirm that it
/// follows no reference out of the file.
///
/// The address has to be a `file:` one: AVFoundation ignores the restriction for bytes a resource
/// loader gives it.
pub(super) fn asset(file: &VideoFile) -> Option<Retained<AnyObject>> {
    static OPEN: u8 = 0;
    let own = file.as_fd().try_clone_to_owned().ok()?.into_raw_fd();
    let class_of_handle = class(c"NSFileHandle")?;
    // SAFETY: `NSObject`'s `alloc`.
    let handle: Allocated<AnyObject> = unsafe { msg_send![class_of_handle, alloc] };
    // SAFETY: `NSFileHandle`'s documented initializer; it owns the descriptor and closes it.
    let handle: Retained<AnyObject> =
        unsafe { msg_send![handle, initWithFileDescriptor: own, closeOnDealloc: Bool::YES] };

    // Opening this gives another descriptor of the same open file, and looks no path up.
    let url = NSURL::URLWithString(&NSString::from_str(&format!("file:///dev/fd/{own}")))?;
    let (forbid, mp4) = (
        NSNumber::new_usize(FORBID_ALL),
        NSString::from_str("video/mp4"),
    );
    let options = NSDictionary::<NSString, AnyObject>::from_slices(
        &[
            &*NSString::from_str(RESTRICTIONS),
            &*NSString::from_str(TYPE),
        ],
        &[&**forbid, &**mp4],
    );
    let class_of_asset = class(c"AVURLAsset")?;
    // SAFETY: `AVURLAsset`'s documented constructor.
    let asset: Retained<AnyObject> =
        unsafe { msg_send![class_of_asset, URLAssetWithURL: &*url, options: &*options] };
    // AVFoundation opens the number when it first needs the file, so it must stay this file's.
    // SAFETY: both objects are live, and the key is a static's address.
    unsafe {
        objc_setAssociatedObject(
            Retained::as_ptr(&asset).cast_mut(),
            (&raw const OPEN).cast(),
            Retained::as_ptr(&handle).cast_mut(),
            OBJC_ASSOCIATION_RETAIN,
        );
    }
    // SAFETY: `AVAsset`'s documented property.
    let restrictions: usize = unsafe { msg_send![&asset, referenceRestrictions] };
    if restrictions != FORBID_ALL {
        log::error!("AVFoundation did not take the video's reference restrictions");
        return None;
    }
    Some(asset)
}

#[cfg(test)]
#[path = "../../../nsh-platform-windows/src/native/video/crafted.rs"]
mod crafted;

#[cfg(test)]
mod tests {
    use std::{
        fs::File,
        path::{Path, PathBuf},
        ptr::NonNull,
        sync::atomic::Ordering,
        time::Duration,
    };

    use objc2::{Encode, Encoding, RefEncode};
    use objc2_core_foundation::CFRetained;
    use objc2_core_graphics::CGImage;

    use super::{super::CMTime, crafted::*, *};

    // SAFETY: a pointer to what `CMTime` is encoded as.
    unsafe impl RefEncode for CMTime {
        const ENCODING_REF: Encoding = Encoding::Pointer(&<Self as Encode>::ENCODING);
    }

    /// A folder of this test's own.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("nsh-{name}-{}", std::process::id()));
            std::fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn opened(path: &Path) -> VideoFile {
        VideoFile::mp4(File::open(path).unwrap())
            .unwrap()
            .expect("an MP4")
    }

    /// Whether AVFoundation can play it, and for how many seconds. Waits for the answer.
    fn loads(asset: &AnyObject) -> (bool, f64) {
        // SAFETY: `AVAsset`'s documented properties, read off the main thread.
        let playable: Bool = unsafe { msg_send![asset, isPlayable] };
        // SAFETY: as above.
        let duration: CMTime = unsafe { msg_send![asset, duration] };
        (playable.as_bool(), duration.seconds())
    }

    /// Whether AVFoundation decodes a picture of it.
    fn shows(asset: &AnyObject) -> bool {
        let class = class(c"AVAssetImageGenerator").unwrap();
        // SAFETY: `AVAssetImageGenerator`'s documented constructor.
        let pictures: Retained<AnyObject> =
            unsafe { msg_send![class, assetImageGeneratorWithAsset: asset] };
        // SAFETY: its documented method; no time or error is asked for.
        let picture: Option<NonNull<CGImage>> = unsafe {
            msg_send![
                &pictures,
                copyCGImageAtTime: CMTime::from_seconds(0.0),
                actualTime: std::ptr::null_mut::<CMTime>(),
                error: std::ptr::null_mut::<*mut AnyObject>()
            ]
        };
        // SAFETY: the copy is this caller's to release.
        picture
            .map(|picture| unsafe { CFRetained::from_raw(picture) })
            .is_some()
    }

    /// The system's own asset of a file, which follows every reference.
    fn following(path: &Path) -> Retained<AnyObject> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
        let options = NSDictionary::from_slices(
            &[&*NSString::from_str(RESTRICTIONS)],
            &[&*NSNumber::new_usize(0)],
        );
        // SAFETY: `AVURLAsset`'s documented constructor.
        unsafe {
            msg_send![class(c"AVURLAsset").unwrap(), URLAssetWithURL: &*url, options: &*options]
        }
    }

    #[test]
    fn an_open_file_loads_after_its_name_and_our_handle_are_gone() {
        assert!(super::super::av_foundation());
        let folder = Folder::new("open-file");
        let path = folder.file("clip.mp4", CLIP);
        let file = opened(&path);
        std::fs::remove_file(&path).unwrap();
        folder.file("clip.mp4", b"another file under the old name");
        let whole = asset(&file).expect("references forbidden");
        drop(file);
        // What takes the number the asset would read if nothing held it.
        let others: Vec<_> = (0..8).map(|_| File::open("/etc/hosts").unwrap()).collect();
        assert_eq!(loads(&whole), (true, 1.0));
        assert!(shows(&whole));
        drop(others);

        let path = folder.file("cut.mp4", CLIP);
        let file = opened(&path);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(100)
            .unwrap();
        let cut = asset(&file).expect("references forbidden");
        assert!(!loads(&cut).0, "a file cut short is an error");
    }

    #[test]
    fn no_mp4_makes_avfoundation_open_another_file_or_address() {
        assert!(super::super::av_foundation());
        let folder = Folder::new("references");
        let other = folder.file("other.mp4", CLIP);
        let path = other.to_str().unwrap();
        let url = format!("file://{path}");
        let (address, visits) = server();
        let settled = || {
            std::thread::sleep(Duration::from_secs(1));
            visits.swap(0, Ordering::SeqCst)
        };

        // What each file does when its references are followed, so that silence below means something.
        for (what, bytes, picture, visited) in [
            (
                "a movie at an address",
                reference_movie(&address, false),
                false,
                true,
            ),
            (
                "a movie in a file",
                reference_movie(&url, false),
                true,
                false,
            ),
            ("pictures in a file, by URL", elsewhere(&url), true, false),
            ("pictures in a file, by path", elsewhere(path), true, false),
            (
                "pictures in a file, by name",
                elsewhere("other.mp4"),
                true,
                false,
            ),
        ] {
            let crafted = following(&folder.file("crafted.mp4", &bytes));
            assert_eq!(
                (shows(&crafted), settled() > 0),
                (picture, visited),
                "{what}"
            );
        }

        for (what, bytes) in [
            ("a movie at an address", reference_movie(&address, false)),
            (
                "the same beside its tracks",
                reference_movie(&address, true),
            ),
            ("a movie in a file", reference_movie(&url, false)),
            ("pictures at an address", elsewhere(&address)),
            ("pictures in a file, by URL", elsewhere(&url)),
            ("pictures in a file, by path", elsewhere(path)),
            ("pictures in a file, by name", elsewhere("other.mp4")),
        ] {
            let crafted = opened(&folder.file("crafted.mp4", &bytes));
            let crafted = asset(&crafted).expect("references forbidden");
            loads(&crafted);
            assert_eq!((shows(&crafted), settled()), (false, 0), "{what}");
        }
        let beside = folder.file("crafted.mp4", &located(CLIP.to_vec(), 1, &address));
        let beside = asset(&opened(&beside)).expect("references forbidden");
        assert_eq!((shows(&beside), settled()), (true, 0), "its own pictures");
    }
}
