//! Vision word ranges are UTF-16 and its normalized boxes start at bottom left.

use image::GrayImage;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{Encode, Encoding, msg_send};
use objc2_core_foundation::{CFString, CGRect};
use objc2_core_graphics::{CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace};
use zeroize::Zeroizing;

use crate::screen::ocr::Word;

#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}

#[repr(C)]
struct Range {
    location: usize,
    length: usize,
}

// SAFETY: NSRange consists of two NSUInteger fields in this order.
unsafe impl Encode for Range {
    const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

pub(crate) fn recognize(image: &mut GrayImage) -> Option<Vec<Vec<Word>>> {
    let (width, height) = image.dimensions();
    let gray = CGColorSpace::new_device_gray()?;
    let stride = usize::try_from(width).ok()?;
    // SAFETY: the tightly packed gray image outlives the context and the synchronous request.
    let context = unsafe {
        CGBitmapContextCreate(
            image.as_mut_ptr().cast(),
            stride,
            usize::try_from(height).ok()?,
            8,
            stride,
            Some(&gray),
            0,
        )
    }?;
    let bitmap = CGBitmapContextCreateImage(Some(&context))?;
    autoreleasepool(|_| {
        let handler = AnyClass::get(c"VNImageRequestHandler")?;
        let dictionary = AnyClass::get(c"NSDictionary")?;
        let array = AnyClass::get(c"NSArray")?;
        let recognize = AnyClass::get(c"VNRecognizeTextRequest")?;
        // SAFETY: the default VNRecognizeTextRequest is a synchronous, accurate request.
        let request: Retained<AnyObject> = unsafe { msg_send![recognize, new] };
        // SAFETY: both setters take BOOL on VNRecognizeTextRequest.
        unsafe {
            let () = msg_send![&*request, setAutomaticallyDetectsLanguage: Bool::YES];
        }
        // SAFETY: this BOOL disables substitutions in literal screen text.
        unsafe {
            let () = msg_send![&*request, setUsesLanguageCorrection: Bool::NO];
        }
        // SAFETY: arrayWithObject takes the non-nil Vision request.
        let requests: Retained<AnyObject> = unsafe { msg_send![array, arrayWithObject: &*request] };
        // SAFETY: NSDictionary's empty initializer takes no arguments.
        let options: Retained<AnyObject> = unsafe { msg_send![dictionary, new] };
        // SAFETY: allocate a VNImageRequestHandler for the initializer below.
        let handler: Allocated<AnyObject> = unsafe { msg_send![handler, alloc] };
        // SAFETY: the image and empty options live through performRequests.
        let handler: Option<Retained<AnyObject>> =
            unsafe { msg_send![handler, initWithCGImage: &*bitmap, options: &*options] };
        let handler = handler?;
        let ignore = std::ptr::null_mut::<*mut AnyObject>();
        // SAFETY: this synchronous call takes an NSArray of requests and an optional NSError**.
        let ok: Bool = unsafe { msg_send![&*handler, performRequests: &*requests, error: ignore] };
        if !ok.as_bool() {
            return None;
        }
        // SAFETY: the completed request's results are an NSArray of VNRecognizedTextObservation.
        let results: Option<Retained<AnyObject>> = unsafe { msg_send![&*request, results] };
        let results = results?;
        // SAFETY: NSArray's count is NSUInteger.
        let count: usize = unsafe { msg_send![&*results, count] };
        (0..count)
            .map(|index| {
                // SAFETY: index is below the result array's count.
                let observation: Retained<AnyObject> =
                    unsafe { msg_send![&*results, objectAtIndex: index] };
                // SAFETY: topCandidates: takes NSUInteger and returns an array of VNRecognizedText.
                let candidates: Retained<AnyObject> =
                    unsafe { msg_send![&*observation, topCandidates: 1_usize] };
                // SAFETY: firstObject returns nil on an empty NSArray.
                let best: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*candidates, firstObject] };
                words(&*best?, f64::from(width), f64::from(height))
            })
            .collect()
    })
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "Vision coordinates are checked inside the small bitmap before use"
)]
fn words(best: &AnyObject, width: f64, height: f64) -> Option<Vec<Word>> {
    // SAFETY: VNRecognizedText.string is an NSString, toll-free bridged to CFString.
    let string: Option<Retained<AnyObject>> = unsafe { msg_send![best, string] };
    let string = string?;
    // SAFETY: the retained NSString is live throughout this read.
    let text =
        Zeroizing::new(unsafe { &*std::ptr::from_ref(&*string).cast::<CFString>() }.to_string());
    let mut line = Vec::new();
    let mut offset = 0;
    for part in text.split_whitespace() {
        offset += text[offset..].find(part)?;
        let range = Range {
            location: text[..offset].encode_utf16().count(),
            length: part.encode_utf16().count(),
        };
        offset += part.len();
        // SAFETY: range is a UTF-16 span in this exact candidate; the NSError** is optional.
        let box_: Option<Retained<AnyObject>> = unsafe {
            msg_send![best, boundingBoxForRange: range, error: std::ptr::null_mut::<*mut AnyObject>()]
        };
        let box_ = box_?;
        // SAFETY: the returned VNRectangleObservation's boundingBox is a CGRect.
        let rect: CGRect = unsafe { msg_send![&*box_, boundingBox] };
        line.push(Word {
            text: Zeroizing::new(part.to_owned()),
            bounds: [
                rect.origin.x * width,
                (1.0 - rect.origin.y - rect.size.height) * height,
                rect.size.width * width,
                rect.size.height * height,
            ]
            .map(|v| v as f32),
        });
    }
    Some(line)
}
