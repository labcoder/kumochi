//! The named video's open on Windows.

use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_TRAVERSE, QueryDosDeviceW,
};
use windows::core::HSTRING;

use super::{app_name::Apartment, picked};
use crate::attach::{SealError, Unread};
use crate::platform::clip::{SIDE, pixels, real_folders};

/// What every form [`crate::clip`] writes starts with.
const VERBATIM: &str = r"\\?\";
/// What a letter of a volume on this device stands for. A mapped drive stands for a redirector, and
/// one made by `subst` for another path.
const LOCAL: &str = r"\Device\HarddiskVolume";

/// Opens `path`, which starts with [`VERBATIM`] and a drive, for reading.
pub(crate) fn open(path: &Path) -> Result<(std::path::PathBuf, File, Vec<File>), Unread> {
    let plain = path
        .to_str()
        .and_then(|path| path.strip_prefix(VERBATIM))
        .ok_or(Unread::Failed)?;
    // Asked of the letter alone: looking at a mapped drive could already reach its server.
    if !stands_for(plain.get(..2).ok_or(Unread::Failed)?)?.starts_with(LOCAL) {
        return Err(Unread::NotHere);
    }
    let folders = hold_folders(path)?;
    let file = in_place(path, plain)?;
    let name = std::path::absolute(plain).map_err(|_| Unread::Failed)?;
    if name.as_os_str() != plain {
        return Err(Unread::NotAFile);
    }
    Ok((name, file, folders))
}

/// Checks each folder on the way to `file` and keeps it open through handoff, so no one can rename
/// or remove it to put a link in its place. An empty one could still be made a link where it is:
/// [`in_place`] refuses what is found through that.
fn hold_folders(file: &Path) -> Result<Vec<File>, Unread> {
    let mut held = Vec::new();
    real_folders(file, |folder, _| {
        let failed = |error: io::Error| unread(picked::unread(&error));
        // The right to pass through is what makes the open count when someone asks to rename it.
        let open = File::options()
            .access_mode(FILE_TRAVERSE.0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(folder)
            .map_err(failed)?;
        // It can have become a link since it was listed.
        if !open.metadata().map_err(failed)?.is_dir() {
            return Err(Unread::NotAFile);
        }
        held.push(open);
        Ok(())
    })?;
    Ok(held)
}

/// Opens `path`, and refuses a file that isn't where `plain` says.
fn in_place(path: &Path, plain: &str) -> Result<File, Unread> {
    let (file, _) = picked::open(path).map_err(unread)?;
    // shortcut: a short name such as `PROGRA~1` never matches, so it is refused; compare long names
    // if people paste those.
    match kumochi_storage::checked::same_final_path(&file, Path::new(plain)) {
        Ok(true) => Ok(file),
        Ok(false) => Err(Unread::NotAFile),
        Err(_) => Err(Unread::Failed),
    }
}

fn unread(error: SealError) -> Unread {
    match error {
        SealError::Unreadable(why) => why,
        _ => Unread::Failed,
    }
}

/// The device or path the drive letter `drive`, such as `C:`, stands for. `Missing` with none.
fn stands_for(drive: &str) -> Result<String, Unread> {
    let mut found = [0_u16; 1024];
    // SAFETY: the name is a NUL-terminated wide string that outlives the call, which writes at most
    // the buffer it is given.
    let len = unsafe { QueryDosDeviceW(&HSTRING::from(drive), Some(&mut found)) };
    if len == 0 {
        return Err(Unread::Missing);
    }
    // The first string is the one in use; any after it are what it replaced.
    let first = found.split(|&unit| unit == 0).next().unwrap_or_default();
    Ok(String::from_utf16_lossy(first))
}

pub(crate) fn thumbnail(path: &Path, _: std::time::Duration) -> Option<([u32; 2], Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, GetDIBits,
    };
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{
        IShellItem, IThumbnailCache, LocalThumbnailCache, SHCreateItemFromParsingName,
        WTS_EXTRACTDONOTCACHE, WTS_REQUIRESURROGATE, WTS_SCALETOREQUESTEDSIZE,
    };

    let _com = Apartment::join()?;
    let name = HSTRING::from(path.as_os_str());
    // SAFETY: the checked name is terminated and lives through the call.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&name, None) }.ok()?;
    // SAFETY: COM is initialized. This is the system cache, not a thumbnail handler.
    let cache: IThumbnailCache =
        unsafe { CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let flags = WTS_REQUIRESURROGATE | WTS_EXTRACTDONOTCACHE | WTS_SCALETOREQUESTEDSIZE;
    let mut result = None;
    // SAFETY: the item and output live through extraction, required to run outside this process.
    unsafe { cache.GetThumbnail(&item, SIDE, flags, Some(&raw mut result), None, None) }.ok()?;
    let shared = result?;
    // SAFETY: the shared bitmap owns both the size and the handle until after the copy.
    let size = unsafe { shared.GetSize() }.ok()?;
    let (w, h) = (u32::try_from(size.cx).ok()?, u32::try_from(size.cy).ok()?);
    let mut rgba = pixels(w, h)?;
    // SAFETY: borrowed from `shared`; not selected into a DC.
    let bitmap = unsafe { shared.GetSharedBitmap() }.ok()?;
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?,
            biWidth: size.cx,
            biHeight: -size.cy,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: creates a memory DC on this thread.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return None;
    }
    let bytes = Some(rgba.as_mut_ptr().cast());
    // SAFETY: top-down 32-bit rows are DWORD aligned and fill exactly `rgba`.
    let rows = unsafe { GetDIBits(dc, bitmap, 0, h, bytes, &raw mut info, DIB_RGB_COLORS) };
    // SAFETY: releases the memory DC once, on its creating thread.
    let released = unsafe { DeleteDC(dc) };
    if rows != size.cy || !released.as_bool() {
        return None;
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Some(([w, h], rgba))
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
