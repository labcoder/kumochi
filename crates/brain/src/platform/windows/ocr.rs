//! `WinRT` OCR on the recognition thread, using the user's preferred installed language.

use image::GrayImage;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use zeroize::Zeroizing;

use crate::screen::ocr::Word;

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this guard balances this thread's successful CoInitializeEx.
        unsafe { CoUninitialize() };
    }
}

pub(crate) fn recognize(image: &mut GrayImage) -> Option<Vec<Vec<Word>>> {
    // SAFETY: this dedicated thread balances success with its apartment guard.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .ok()?;
    let _apartment = Apartment;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok()?;
    let writer = DataWriter::new().ok()?;
    writer.WriteBytes(image.as_raw()).ok()?;
    let bitmap = SoftwareBitmap::CreateWithAlpha(
        BitmapPixelFormat::Gray8,
        i32::try_from(image.width()).ok()?,
        i32::try_from(image.height()).ok()?,
        BitmapAlphaMode::Ignore,
    )
    .ok()?;
    bitmap.CopyFromBuffer(&writer.DetachBuffer().ok()?).ok()?;
    let result = engine.RecognizeAsync(&bitmap).ok()?.join().ok()?;
    let lines = result.Lines().ok()?;
    let mut output = Vec::new();
    for index in 0..lines.Size().ok()? {
        let words = lines.GetAt(index).ok()?.Words().ok()?;
        let mut line = Vec::new();
        for i in 0..words.Size().ok()? {
            let word = words.GetAt(i).ok()?;
            let rect = word.BoundingRect().ok()?;
            line.push(Word {
                text: Zeroizing::new(word.Text().ok()?.to_string()),
                bounds: [rect.X, rect.Y, rect.Width, rect.Height],
            });
        }
        output.push(line);
    }
    Some(output)
}
