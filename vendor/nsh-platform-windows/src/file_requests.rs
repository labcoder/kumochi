// Modified for Kumochi: a file request's worker answers when its thread can't start; a dialog for one window (docs/development/shell-nsh.md).
//! Local paths ([`nsh_core::file_dialog`]): the shell's file dialogs
//! (`IFileOpenDialog`, with `FOS_PICKFOLDERS` for folders, and
//! `IFileSaveDialog`) owned by the surface's window, opening a file in its
//! app (`ShellExecuteW`), showing it selected in File Explorer
//! (`SHOpenFolderAndSelectItems`) and the Recycle Bin (`IFileOperation`
//! with `FOFX_RECYCLEONDELETE`). Each request runs on a thread of its own
//! (a single-threaded COM apartment), so the surface's message loop never
//! waits in it, and answers as a root `FileRequest` event.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use nsh_core::{
    EventKind, EventPayload, ROOT_ID,
    file_dialog::{FileFilter, FileRequest, OpenDialog, PickBackend, PickTicket, SaveDialog},
    picker::{FilePickRequest, read_picked_files},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
                FOF_SILENT, FOFX_RECYCLEONDELETE, FOS_ALLOWMULTISELECT, FOS_DONTADDTORECENT,
                FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
                FileOperation, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileOperation,
                IFileSaveDialog, ILCreateFromPathW, ILFree, IShellItem,
                SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH,
                ShellExecuteW,
            },
            WindowsAndMessaging::{GetWindowThreadProcessId, SW_SHOWNORMAL},
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, w},
};

use crate::surface::Surface;

/// How an engine hears that an owned dialog is done (Modified for Kumochi).
pub(crate) fn backend(control: nsh_engine::EngineControl) -> PickBackend {
    std::sync::Arc::new(move |done| {
        control.dispatch_event(ROOT_ID, EventKind::FileRequest, done);
    })
}

/// Shows `ticket`'s dialog over the window that asked, on a thread of its own, and answers through
/// the ticket alone. The dialog is modal and nothing outside closes it: a choice revoked meanwhile
/// is dropped as it returns. Whatever stops the thread from starting drops the ticket, which
/// refuses it (Modified for Kumochi).
fn pick_owned(surface: &Rc<Surface>, ticket: PickTicket) {
    let Some(backend) = surface.pick_backend.borrow().clone() else {
        return;
    };
    let Some(window) = crate::app_window::hwnd_of(surface, ticket.owner()) else {
        return;
    };
    let owner = Owner::of(window);
    let spawned = std::thread::Builder::new()
        .name("nsh-owned-picker".into())
        .spawn(move || {
            let Some(running) = ticket.start(&backend, || {}) else {
                return;
            };
            let picked = with_com(|| pick_owned_paths(&owner, &ticket));
            if let Err(code) = &picked {
                log::warn!("the file dialog failed: HRESULT {:#010x}", code.0);
            }
            running.finish(picked.map_err(|_| String::new()));
        });
    if spawned.is_err() {
        log::warn!("cannot start the file dialog's thread");
    }
}

/// The window an owned dialog shows over, by the thread that made it: Windows gives a closed
/// window's handle out again (Modified for Kumochi).
struct Owner {
    window: isize,
    thread: u32,
}

impl Owner {
    fn of(window: HWND) -> Self {
        Self {
            window: window.0 as isize,
            // SAFETY: a plain query of a window of this thread.
            thread: unsafe { GetWindowThreadProcessId(window, None) },
        }
    }

    /// The window, while it is still that thread's.
    fn hwnd(&self) -> Option<HWND> {
        let window = HWND(self.window as *mut _);
        // SAFETY: a plain query; a handle no window has answers 0.
        let thread = unsafe { GetWindowThreadProcessId(window, None) };
        (thread != 0 && thread == self.thread).then_some(window)
    }
}

/// The files picked in `ticket`'s dialog over `owner`; none when it was cancelled, `owner` is gone or
/// the choice was revoked before the dialog showed, as closing its window does. It adds nothing to
/// the system's recent files (Modified for Kumochi).
fn pick_owned_paths(
    owner: &Owner,
    ticket: &PickTicket,
) -> windows::core::Result<Option<Vec<PathBuf>>> {
    let request = ticket.dialog();
    // SAFETY: COM calls on a dialog this thread owns until it returns.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options =
            dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_DONTADDTORECENT;
        if request.multiple {
            options |= FOS_ALLOWMULTISELECT;
        }
        dialog.SetOptions(options)?;
        configure(
            &dialog,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            &request.filters,
        )?;
        let Some(owner) = owner.hwnd().filter(|_| !ticket.control().revoked()) else {
            return Ok(None);
        };
        if !show(&dialog, owner)? {
            return Ok(None);
        }
        let items = dialog.GetResults()?;
        let mut paths = Vec::new();
        for i in 0..items.GetCount()? {
            // A name that isn't text is a failed choice, not a cancelled one or one file fewer.
            let path = item_path(&items.GetItemAt(i)?)?;
            paths.push(path.ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?);
        }
        Ok(Some(paths))
    }
}

/// Carries out request `id`.
pub(crate) fn request(surface: &Rc<Surface>, id: u32, request: &FileRequest) {
    if let FileRequest::OwnedOpen(ticket) = request {
        return pick_owned(surface, ticket.clone());
    }
    let mut control = None;
    surface.control(|c| control = Some(c.clone()));
    let Some(control) = control else { return };
    // A window handle is an address the other thread only hands to the
    // dialog as its owner (null when no window of the surface is visible).
    let owner = crate::presenting::window_for(surface).map_or(0, |h| h.0 as isize);
    let request = request.clone();
    let spawned = std::thread::Builder::new()
        .name("nsh-paths".into())
        .spawn(move || {
            let answer = with_com(|| Ok(answer(id, HWND(owner as *mut _), &request)))
                .unwrap_or_else(|e| EventPayload::file_failed(id, e.message()));
            control.dispatch_event(ROOT_ID, EventKind::FileRequest, answer);
        });
    answer_unstarted(spawned, id, |answer| {
        surface.event(ROOT_ID, EventKind::FileRequest, answer);
    });
}

/// Answers request `id` through `answer` with the failure when its thread
/// couldn't start, so whoever awaits it isn't left waiting for good
/// (Modified for Kumochi).
fn answer_unstarted<T>(spawned: std::io::Result<T>, id: u32, answer: impl FnOnce(EventPayload)) {
    if let Err(e) = spawned {
        log::warn!("cannot start the file request thread");
        answer(EventPayload::file_failed(id, e.to_string()));
    }
}

/// Runs `f` in a single-threaded COM apartment of this thread. A failure leaves as its code alone:
/// an `Error` can hold a COM object, which must go before the apartment does (Modified for Kumochi).
pub(crate) fn with_com<T>(f: impl FnOnce() -> windows::core::Result<T>) -> Result<T, HRESULT> {
    /// Uninitializes even when `f` panics (Modified for Kumochi).
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: pairs with the initialization below, once `f` released every interface it
            // made.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: initializes COM for this thread; the guard undoes it.
    let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if started.is_err() {
        return Err(started);
    }
    let _apartment = Apartment;
    f().map_err(|e| e.code())
}

fn answer(id: u32, owner: HWND, request: &FileRequest) -> EventPayload {
    let result = match request {
        FileRequest::OpenDialog(dialog) => pick_paths(owner, dialog),
        FileRequest::SaveDialog(dialog) => {
            pick_save_path(owner, dialog).map(|p| p.into_iter().collect())
        }
        FileRequest::OpenPath(path) => open(path).map(|()| Vec::new()),
        FileRequest::RevealPath(path) => reveal(path).map(|()| Vec::new()),
        FileRequest::MoveToTrash(path) => trash(path).map(|()| Vec::new()),
        _ => {
            log::debug!("windows: file request is not supported");
            return EventPayload::file_failed(id, "not supported");
        }
    };
    match result {
        Ok(paths) => EventPayload::file_answer(id, paths),
        Err(e) => {
            if matches!(
                request,
                FileRequest::OpenDialog(_) | FileRequest::SaveDialog(_)
            ) {
                log::warn!("the file dialog failed: HRESULT {:#010x}", e.code().0);
            }
            EventPayload::file_failed(id, e.message())
        }
    }
}

fn item(path: &Path) -> windows::core::Result<IShellItem> {
    // SAFETY: a NUL-terminated path that outlives the call.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }
}

fn item_path(item: &IShellItem) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: the name the shell allocated is freed once copied.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        Ok(path)
    }
}

/// Sets what the open and save dialogs share.
fn configure(
    dialog: &IFileDialog,
    title: Option<&str>,
    button_label: Option<&str>,
    directory: Option<&PathBuf>,
    filters: &[FileFilter],
) -> windows::core::Result<()> {
    // SAFETY: COM calls on a dialog of this thread; the strings outlive
    // the calls that read them (the dialog copies them).
    unsafe {
        if let Some(title) = title {
            dialog.SetTitle(&HSTRING::from(title))?;
        }
        if let Some(label) = button_label {
            dialog.SetOkButtonLabel(&HSTRING::from(label))?;
        }
        if let Some(folder) = directory.and_then(|d| item(d).ok()) {
            dialog.SetFolder(&folder)?;
        }
        if !filters.is_empty() {
            // Each filter as the shell's dialogs show them:
            // `Markdown (*.md;*.markdown)`.
            let strings: Vec<(HSTRING, HSTRING)> = filters
                .iter()
                .map(|filter| {
                    let pattern = filter
                        .extensions
                        .iter()
                        .map(|e| format!("*.{e}"))
                        .collect::<Vec<_>>()
                        .join(";");
                    let name = format!("{} ({pattern})", filter.name);
                    (HSTRING::from(name), HSTRING::from(pattern))
                })
                .collect();
            let specs: Vec<COMDLG_FILTERSPEC> = strings
                .iter()
                .map(|(name, pattern)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(pattern.as_ptr()),
                })
                .collect();
            dialog.SetFileTypes(&specs)?;
            if let Some(extension) = filters[0].extensions.first() {
                dialog.SetDefaultExtension(&HSTRING::from(extension.as_str()))?;
            }
        }
    }
    Ok(())
}

/// Shows `dialog` owned by `owner`: whether the user confirmed it (`false`
/// when cancelled).
///
/// # Safety
///
/// `dialog` belongs to this thread's COM apartment.
unsafe fn show(dialog: &IFileDialog, owner: HWND) -> windows::core::Result<bool> {
    let owner = (!owner.is_invalid()).then_some(owner);
    // SAFETY: as the caller promises.
    match unsafe { dialog.Show(owner) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(false),
        Err(e) => Err(e),
    }
}

/// `Picker.pickFiles`: the shell's open dialog for `request`, on a thread of
/// its own as every request's; the files picked are read there and answer
/// pick `id` as a root `Pick` event.
pub(crate) fn pick_files(surface: &Rc<Surface>, id: u32, request: &FilePickRequest) {
    let mut control = None;
    surface.control(|c| control = Some(c.clone()));
    let Some(control) = control else { return };
    // A window handle is an address the other thread only hands to the
    // dialog as its owner (null when no window of the surface is visible).
    let owner = crate::presenting::window_for(surface).map_or(0, |h| h.0 as isize);
    let request = request.clone();
    let spawned = std::thread::Builder::new()
        .name("nsh-picker".into())
        .spawn(move || {
            let paths = with_com(|| pick_paths(HWND(owner as *mut _), &request.dialog()))
                .unwrap_or_else(|code| {
                    log::warn!("the file dialog failed: HRESULT {:#010x}", code.0);
                    Vec::new()
                });
            let files = read_picked_files(&paths, &request);
            control.dispatch_event(ROOT_ID, EventKind::Pick, EventPayload::Picked { id, files });
        });
    if let Err(e) = spawned {
        log::warn!("cannot show the file dialog: {e}");
    }
}

/// The paths picked in the dialog; none when it was cancelled. The
/// shell's dialog picks files or folders, not both: files and folders pick
/// files.
fn pick_paths(owner: HWND, request: &OpenDialog) -> windows::core::Result<Vec<PathBuf>> {
    // SAFETY: COM calls on a dialog this thread owns until it returns.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        let folders = !request.picks_files();
        options |= if folders {
            FOS_PICKFOLDERS
        } else {
            FOS_FILEMUSTEXIST
        };
        if request.multiple {
            options |= FOS_ALLOWMULTISELECT;
        }
        dialog.SetOptions(options)?;
        let filters: &[FileFilter] = if folders { &[] } else { &request.filters };
        configure(
            &dialog,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            filters,
        )?;
        if !show(&dialog, owner)? {
            return Ok(Vec::new());
        }
        let items = dialog.GetResults()?;
        let mut paths = Vec::new();
        for i in 0..items.GetCount()? {
            paths.extend(item_path(&items.GetItemAt(i)?)?);
        }
        Ok(paths)
    }
}

/// The path chosen in the dialog; none when it was cancelled.
fn pick_save_path(owner: HWND, request: &SaveDialog) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: COM calls on a dialog this thread owns until it returns; the
    // name outlives the call that reads it.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM)?;
        if let Some(name) = &request.file_name {
            dialog.SetFileName(&HSTRING::from(name.as_str()))?;
        }
        configure(
            &dialog,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            &request.filters,
        )?;
        if !show(&dialog, owner)? {
            return Ok(None);
        }
        item_path(&dialog.GetResult()?)
    }
}

/// Opens `path` with its default app (its `open` verb).
fn open(path: &Path) -> windows::core::Result<()> {
    // SAFETY: plain call with valid NUL-terminated strings.
    let instance = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path.as_os_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Above 32 is success; the rest are error codes.
    if instance.0 as isize > 32 {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread())
    }
}

/// Shows `path` selected in File Explorer.
fn reveal(path: &Path) -> windows::core::Result<()> {
    // SAFETY: the ID list made of a NUL-terminated path is freed after the
    // call that reads it; with no items, the shell selects the item the
    // list names.
    unsafe {
        let list = ILCreateFromPathW(&HSTRING::from(path.as_os_str()));
        if list.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let shown = SHOpenFolderAndSelectItems(list, None, 0);
        ILFree(Some(list));
        shown
    }
}

/// Moves `path` to the Recycle Bin, without asking or showing progress.
fn trash(path: &Path) -> windows::core::Result<()> {
    // SAFETY: COM calls on an operation this thread owns.
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_RECYCLEONDELETE,
        )?;
        operation.DeleteItem(&item(path)?, None)?;
        operation.PerformOperations()?;
        if operation.GetAnyOperationsAborted()?.as_bool() {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_ABORT,
                "moving to the Recycle Bin was cancelled",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
    };

    /// A dialog's owner is its window only while the thread that made it still has it (Modified
    /// for Kumochi). Mutation: give the handle back unchecked.
    #[test]
    fn an_owned_dialogs_window_counts_only_while_it_lives_on_its_thread() {
        // SAFETY: makes a hidden popup window on this thread, destroyed below.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                None,
                None,
            )
        }
        .expect("a window");
        let owner = Owner::of(window);
        assert_eq!(owner.hwnd(), Some(window));
        let another = Owner {
            thread: owner.thread + 1,
            ..owner
        };
        assert_eq!(another.hwnd(), None, "the handle is another thread's now");
        // SAFETY: the window made above.
        unsafe { DestroyWindow(window) }.expect("destroyed");
        assert_eq!(owner.hwnd(), None);
        assert_eq!(Owner::of(window).hwnd(), None, "no thread is no match");
    }

    /// A failure's text and COM object stay in the apartment; its code comes out (Modified for
    /// Kumochi).
    #[test]
    fn a_failure_leaves_the_apartment_as_its_code_alone() {
        let failed: Result<(), HRESULT> =
            with_com(|| Err(windows::core::Error::new(E_FAIL, "a file name")));
        assert_eq!(failed, Err(E_FAIL));
        assert_eq!(with_com(|| Ok(7)), Ok(7));
    }

    /// A request whose thread can't start is answered failed at once, so
    /// whoever awaits it doesn't wait for good; one that started isn't
    /// answered here (Modified for Kumochi). Mutation: only log the failure.
    #[test]
    fn a_request_whose_thread_cannot_start_is_answered_failed() {
        // No address space holds a stack this size, so the thread can't start.
        let unstarted = std::thread::Builder::new().stack_size(1 << 62).spawn(|| {});
        let mut answered = Vec::new();
        answer_unstarted(unstarted, 7, |answer| answered.push(answer));
        let [EventPayload::FileRequest { id, paths, error }] = answered.as_slice() else {
            panic!("one failed answer, got {answered:?}");
        };
        assert_eq!((*id, paths.len(), error.is_some()), (7, 0, true));
        let mut answered = Vec::new();
        answer_unstarted(Ok(()), 7, |answer| answered.push(answer));
        assert_eq!(answered, []);
    }
}
