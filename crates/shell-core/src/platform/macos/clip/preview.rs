//! Quick Look needs a name. Rule out protected locations before even looking at metadata.

use std::ffi::CStr;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
};
use objc2_foundation::NSURL;

use crate::platform::clip::{SIDE, pixels};

#[link(name = "QuickLookThumbnailing", kind = "framework")]
unsafe extern "C" {}

pub(crate) fn may_preview(path: &Path) -> bool {
    std::env::home_dir().is_some_and(|home| ordinary(path, &home))
        && unmounted(path) == Some(true)
        && super::super::picked::disable_downloads().is_ok()
}

pub(super) fn ordinary(path: &Path, home: &Path) -> bool {
    let Some(relative) = path.parent().and_then(|p| p.strip_prefix(home).ok()) else {
        return false;
    };
    let Some(folder) = relative.iter().next().and_then(|s| s.to_str()) else {
        return false;
    };
    home.parent() == Some(Path::new("/Users"))
        && !folder.starts_with('.')
        && !["Desktop", "Documents", "Downloads", "Library"]
            .iter()
            .any(|s| folder.eq_ignore_ascii_case(s))
        && !relative.iter().any(|s| {
            s.to_string_lossy()
                .to_lowercase()
                .ends_with(".photoslibrary")
        })
}

/// Use only the kernel's cached mount table, never a lookup through a mount or automounter.
fn unmounted(path: &Path) -> Option<bool> {
    // SAFETY: a null buffer and zero size ask only for the number of mounted filesystems.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    let mut mounts = Vec::<libc::statfs>::with_capacity(usize::try_from(count).ok()? + 1);
    let bytes = i32::try_from(mounts.capacity() * size_of::<libc::statfs>()).ok()?;
    // SAFETY: the buffer holds `bytes` writable bytes and lives through the call.
    let read = unsafe { libc::getfsstat(mounts.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    if read <= 0 || read > count {
        return None;
    }
    // SAFETY: getfsstat wrote `read` whole records, fewer than the capacity.
    unsafe { mounts.set_len(usize::try_from(read).ok()?) };
    let path = path.to_str()?.to_lowercase();
    for volume in mounts {
        // SAFETY: f_mntonname is a terminated string in the returned statfs.
        let name = unsafe { CStr::from_ptr(volume.f_mntonname.as_ptr()) }
            .to_str()
            .ok()?
            .to_lowercase();
        let mount = name.strip_prefix("/system/volumes/data").unwrap_or(&name);
        if !matches!(mount, "" | "/") && Path::new(&path).starts_with(mount) {
            return Some(false);
        }
    }
    Some(true)
}

pub(crate) fn thumbnail(path: &Path, left: Duration) -> Option<([u32; 2], Vec<u8>)> {
    autoreleasepool(|_| {
        let url = NSURL::from_file_path(path)?;
        let size = CGSize::new(f64::from(SIDE), f64::from(SIDE));
        let class = AnyClass::get(c"QLThumbnailGenerationRequest")?;
        // SAFETY: allocate the request for the initializer below.
        let request: Allocated<AnyObject> = unsafe { msg_send![class, alloc] };
        // SAFETY: file URL, CGSize, CGFloat and the thumbnail-only NSUInteger mask.
        let request: Retained<AnyObject> = unsafe {
            msg_send![request, initWithFileAtURL: &*url, size: size, scale: 1.0_f64, representationTypes: 4_usize]
        };
        let generator = AnyClass::get(c"QLThumbnailGenerator")?;
        // SAFETY: the class method returns the shared generator.
        let generator: Retained<AnyObject> = unsafe { msg_send![generator, sharedGenerator] };
        let (tell, told) = mpsc::channel();
        let done = RcBlock::new(move |rep: *mut AnyObject, _: *mut AnyObject| {
            // SAFETY: Quick Look lends the nullable representation for the callback.
            drop(tell.send(unsafe { rep.as_ref() }.and_then(copy)));
        });
        // SAFETY: the generator copies the completion block (representation, error).
        unsafe {
            let () = msg_send![&*generator, generateBestRepresentationForRequest: &*request, completionHandler: &*done];
        }
        drop(done);
        if let Ok(result) = told.recv_timeout(left) {
            return result;
        }
        // SAFETY: cancel the same request; a late callback owns only its sender.
        unsafe {
            let () = msg_send![&*generator, cancelRequest: &*request];
        }
        None
    })
}

fn copy(rep: &AnyObject) -> Option<([u32; 2], Vec<u8>)> {
    // SAFETY: the representation lends its CGImage for the callback.
    let image: *const CGImage = unsafe { msg_send![rep, CGImage] };
    // SAFETY: the representation is alive until the copy ends.
    let image = unsafe { image.as_ref() }?;
    let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let size = [u32::try_from(w).ok()?, u32::try_from(h).ok()?];
    let mut rgba = pixels(size[0], size[1])?;
    let space = CGColorSpace::new_device_rgb()?;
    let info = CGImageAlphaInfo::PremultipliedLast.0;
    // SAFETY: `rgba` holds h rows of w * 4 bytes and outlives the bitmap context.
    let context = unsafe {
        CGBitmapContextCreate(rgba.as_mut_ptr().cast(), w, h, 8, w * 4, Some(&space), info)
    }?;
    let rect = CGRect::new(
        CGPoint::ZERO,
        CGSize::new(f64::from(size[0]), f64::from(size[1])),
    );
    CGContext::draw_image(Some(&context), rect, Some(image));
    drop(context);
    Some((size, rgba))
}
