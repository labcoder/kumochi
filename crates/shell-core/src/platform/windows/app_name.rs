//! The name of the app a window belongs to: a packaged app's own name in the Start menu's list, or
//! else the description in the program's file. Never the window's title. Both can read files, so
//! no call here is the UI thread's.

use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::path::Path;

use windows::Win32::Foundation::{
    APPMODEL_ERROR_NO_APPLICATION, ERROR_SUCCESS, HANDLE, HWND, RPC_E_CHANGED_MODE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::{PROCESS_NAME_NATIVE, PROCESS_NAME_WIN32};
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GA_PARENT, GetAncestor, GetClassNameW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::host::{handle, id_of};
use super::pipe::{image_of, open_process};
use crate::platform::host::HostId;

/// The system's frame around a Store app's window, which belongs to the system's own process.
const FRAME: &str = "ApplicationFrameWindow";
/// The most version details read from a program's file; real ones are a few KiB.
const VERSION_BYTES: u32 = 256 * 1024;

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
    let stands = || {
        id_of(window) == id
            && id_of(app).process == owner
            // SAFETY: a stale handle only gives no parent.
            && (app == window || unsafe { GetAncestor(app, GA_PARENT) } == window)
    };
    let name = stands().then(|| name_of(&process))??;
    stands().then_some(name)
}

fn name_of(process: &OwnedHandle) -> Option<String> {
    match app_id(process) {
        Ok(id) => listed(&id),
        Err(APPMODEL_ERROR_NO_APPLICATION) => described(process),
        Err(_) => None,
    }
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

/// A packaged app's id; `APPMODEL_ERROR_NO_APPLICATION` for any other program.
fn app_id(process: &OwnedHandle) -> Result<String, WIN32_ERROR> {
    // `APPLICATION_USER_MODEL_ID_MAX_LENGTH` units.
    let mut id = [0_u16; 130];
    let mut len = 130;
    // SAFETY: `id` holds `len` writable units.
    let found = unsafe {
        GetApplicationUserModelId(
            HANDLE(process.as_raw_handle()),
            &raw mut len,
            Some(PWSTR(id.as_mut_ptr())),
        )
    };
    if found == ERROR_SUCCESS {
        Ok(text(&id))
    } else {
        Err(found)
    }
}

/// What the Start menu's list calls the app `id`, in the user's language.
fn listed(id: &str) -> Option<String> {
    let _apartment = Apartment::join()?;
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
pub(super) struct Apartment {
    joined: bool,
}

impl Apartment {
    /// None when COM can't be used here. A thread already in the other kind of apartment can use it,
    /// and owes nothing back.
    pub(super) fn join() -> Option<Self> {
        // SAFETY: no reserved pointer; this thread's own apartment.
        let answer = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let joined = answer.is_ok();
        (joined || answer == RPC_E_CHANGED_MODE).then_some(Self { joined })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.joined {
            // SAFETY: gives back the one count this joined.
            unsafe { CoUninitialize() };
        }
    }
}

/// The description in the version details of the program `process` runs, in the language they name
/// first, or in English when they name none. None for a program that isn't on a disk of this
/// computer: reading its file would reach the network.
fn described(process: &OwnedHandle) -> Option<String> {
    if !on_disk(&image_of(process, PROCESS_NAME_NATIVE).ok()?) {
        return None;
    }
    // shortcut: a folder redirected to a share since the program started, or a language file on one,
    // is still read; parse the details from a checked handle if that ever matters.
    let image = image_of(process, PROCESS_NAME_WIN32).ok()?;
    let image: Vec<u16> = image.as_os_str().encode_wide().chain([0]).collect();
    let image = PCWSTR(image.as_ptr());
    // SAFETY: the path is NUL-terminated and outlives the call.
    let size = unsafe { GetFileVersionInfoSizeW(image, None) };
    if !(1..=VERSION_BYTES).contains(&size) {
        return None;
    }
    let mut block = vec![0_u16; usize::try_from(size).ok()?.div_ceil(2)];
    // SAFETY: the path as above, and `block` holds at least `size` bytes.
    unsafe { GetFileVersionInfoW(image, None, size, block.as_mut_ptr().cast()) }.ok()?;
    let first = value(&block, r"\VarFileInfo\Translation", Unit::Byte)
        .and_then(|words| Some([*words.first()?, *words.get(1)?]));
    [first, Some([0x0409, 0x04B0]), Some([0x0409, 0x04E4])]
        .into_iter()
        .flatten()
        .find_map(|[language, page]| {
            let path = format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription");
            let words = value(&block, &path, Unit::Word)?;
            Some(text(words)).filter(|name| !name.trim().is_empty())
        })
}

/// Whether `image`, a process's file by its device's name, is on a disk volume. A share is under
/// `\Device\Mup`, mapped to a drive letter or not. Asking opens nothing.
fn on_disk(image: &Path) -> bool {
    let volume = br"\Device\HarddiskVolume";
    image.as_os_str().as_encoded_bytes().starts_with(volume)
}

/// What a value's length counts: bytes for binary values, UTF-16 words for text.
#[derive(Clone, Copy)]
enum Unit {
    Byte,
    Word,
}

/// The words of one value in a version block, as long as the block says it is.
fn value<'a>(block: &'a [u16], path: &str, unit: Unit) -> Option<&'a [u16]> {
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
    if !found.as_bool() {
        return None;
    }
    let len = usize::try_from(len).ok()?;
    let words = match unit {
        Unit::Byte => len / 2,
        Unit::Word => len,
    };
    span(
        block,
        start.addr().checked_sub(block.as_ptr().addr())?,
        words,
    )
}

/// `words` words of `block` from byte `at`, when they start on a word and all lie in it.
fn span(block: &[u16], at: usize, words: usize) -> Option<&[u16]> {
    at.is_multiple_of(2)
        .then(|| block.get(at / 2..)?.get(..words))?
}

/// `words` up to the first NUL.
fn text(words: &[u16]) -> String {
    let len = words.iter().position(|&word| word == 0);
    String::from_utf16_lossy(&words[..len.unwrap_or(words.len())])
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{listed, on_disk, span};

    /// Mutations: take any device; take a mapped drive for a disk.
    #[test]
    fn only_a_program_on_a_disk_of_this_computer_is_read() {
        assert!(on_disk(Path::new(
            r"\Device\HarddiskVolume3\Windows\explorer.exe"
        )));
        for elsewhere in [
            r"\Device\Mup\server\share\app.exe",
            r"\Device\Mup\;LanmanRedirector\;Z:0000000000012345\server\share\app.exe",
            r"\\server\share\app.exe",
            r"Z:\app.exe",
            "",
        ] {
            assert!(!on_disk(Path::new(elsewhere)), "{elsewhere}");
        }
    }

    /// Mutations: round an odd start down; give what fits of a value that runs past the block.
    #[test]
    fn a_value_is_given_only_whole_and_from_a_word() {
        let block = [1, 2, 3, 4];
        assert_eq!(span(&block, 2, 2), Some(&[2, 3][..]));
        assert_eq!(span(&block, 4, 2), Some(&[3, 4][..]), "to the very end");
        assert_eq!(span(&block, 8, 0), Some(&[][..]));
        for (at, words) in [(3, 1), (4, 3), (8, 1), (10, 0), (0, usize::MAX)] {
            assert_eq!(span(&block, at, words), None, "{at} {words}");
        }
    }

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
