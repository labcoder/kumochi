//! The name of the app a window belongs to: a packaged app's own name in the Start menu's list, or
//! else the description in the program's file. Never the window's title. Both can read files, so
//! no call here is the UI thread's.

use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::path::Path;

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, HWND};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetClassNameW};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::host::{handle, id_of};
use super::pipe::{image_of, open_process};
use crate::platform::host::HostId;

/// The system's frame around a Store app's window, which belongs to the system's own process.
const FRAME: &str = "ApplicationFrameWindow";

/// The name of the app whose window is `id`. None once it's gone, or for an app that has none.
pub(crate) fn app_name(id: HostId) -> Option<String> {
    let window = handle(id.window);
    let app = if framed(window) {
        content(window)?
    } else {
        window
    };
    let owner = id_of(app).process;
    let process = open_process(owner).ok()?;
    // The open process keeps its number, so windows that still name it are its own.
    if id_of(window) != id || id_of(app).process != owner {
        return None;
    }
    packaged(&process).or_else(|| described(&image_of(&process).ok()?))
}

fn framed(window: HWND) -> bool {
    let mut class = [0_u16; 32];
    // SAFETY: `class` is a writable buffer for the class name; this sends no message.
    let len = usize::try_from(unsafe { GetClassNameW(window, &mut class) }).unwrap_or(0);
    FRAME.encode_utf16().eq(class[..len].iter().copied())
}

/// The app's own window inside its frame; none while the system has the app suspended.
fn content(frame: HWND) -> Option<HWND> {
    // SAFETY: the class name is a constant string; a stale frame only fails the call.
    unsafe { FindWindowExW(Some(frame), None, w!("Windows.UI.Core.CoreWindow"), None) }.ok()
}

/// A packaged app's name, in the user's language. None for any other program.
fn packaged(process: &OwnedHandle) -> Option<String> {
    // `APPLICATION_USER_MODEL_ID_MAX_LENGTH` units.
    let mut id = [0_u16; 130];
    let mut len = u32::try_from(id.len()).ok()?;
    // SAFETY: `id` holds `len` writable units.
    let found = unsafe {
        GetApplicationUserModelId(
            HANDLE(process.as_raw_handle()),
            &raw mut len,
            Some(PWSTR(id.as_mut_ptr())),
        )
    };
    (found == ERROR_SUCCESS).then(|| listed(&text(&id)))?
}

/// What the Start menu's list calls the app `id`.
fn listed(id: &str) -> Option<String> {
    let _apartment = Apartment::join();
    let path = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
    // SAFETY: `path` is NUL-terminated and outlives the call; the item is released before the
    // apartment is left.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&path, None) }.ok()?;
    // SAFETY: reads the item's name into a string this owns.
    let name = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?;
    // SAFETY: a NUL-terminated string from the call above.
    let copied = unsafe { name.to_string() }.ok();
    // SAFETY: that string, freed once and not read again.
    unsafe { CoTaskMemFree(Some(name.as_ptr().cast())) };
    copied
}

/// This thread's COM apartment, left again only if this joined it.
struct Apartment(bool);

impl Apartment {
    fn join() -> Self {
        // SAFETY: no reserved pointer; this thread's own apartment.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: gives back the one count this joined.
            unsafe { CoUninitialize() };
        }
    }
}

/// The description in the version details of the program at `image`, in the language they name
/// first, or in English when they name none.
fn described(image: &Path) -> Option<String> {
    let image: Vec<u16> = image.as_os_str().encode_wide().chain([0]).collect();
    let image = PCWSTR(image.as_ptr());
    // SAFETY: the path is NUL-terminated and outlives the call.
    let size = unsafe { GetFileVersionInfoSizeW(image, None) };
    let mut block = vec![0_u16; usize::try_from(size).ok()?.div_ceil(2)];
    // SAFETY: the path as above, and `block` holds at least `size` bytes.
    unsafe { GetFileVersionInfoW(image, None, size, block.as_mut_ptr().cast()) }.ok()?;
    let first = value(&block, r"\VarFileInfo\Translation")
        .and_then(|words| Some([*words.first()?, *words.get(1)?]));
    [first, Some([0x0409, 0x04B0]), Some([0x0409, 0x04E4])]
        .into_iter()
        .flatten()
        .find_map(|[language, page]| {
            let path = format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription");
            let words = value(&block, &path)?;
            Some(text(words)).filter(|name| !name.trim().is_empty())
        })
}

/// The words from one value in a version block to the block's end.
fn value<'a>(block: &'a [u16], path: &str) -> Option<&'a [u16]> {
    let mut start = std::ptr::null_mut();
    let mut len = 0;
    // SAFETY: `block` was filled by `GetFileVersionInfoW` and the path is NUL-terminated; the
    // value it returns points into `block`.
    let found = unsafe {
        VerQueryValueW(
            block.as_ptr().cast(),
            &HSTRING::from(path),
            &raw mut start,
            &raw mut len,
        )
    };
    let bytes = start.addr().checked_sub(block.as_ptr().addr())?;
    (found.as_bool() && len > 0).then(|| block.get(bytes / 2..))?
}

/// `words` up to the first NUL.
fn text(words: &[u16]) -> String {
    let len = words.iter().position(|&word| word == 0);
    String::from_utf16_lossy(&words[..len.unwrap_or(words.len())])
}

#[cfg(test)]
mod tests {
    use super::listed;

    /// A program's description is tested in `kumochi-nsh`, whose test executable has one.
    #[test]
    #[ignore = "needs Windows with its Settings app, in English: cargo test -p kumochi-shell-core --lib -- --ignored --exact platform::windows::app_name::tests::a_packaged_app_is_named_as_the_start_menu_lists_it"]
    fn a_packaged_app_is_named_as_the_start_menu_lists_it() {
        let settings =
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
        assert_eq!(listed(settings).as_deref(), Some("Settings"));
        assert_eq!(listed("no.such_package!App"), None);
    }
}
