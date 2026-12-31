// Modified for Kumochi: owned file sheets and private diagnostics (docs/development/shell-nsh.md).
//! Local paths ([`nsh_core::file_dialog`]): an open or save panel
//! (`NSOpenPanel`, `NSSavePanel`), opening a file in its app (`NSWorkspace
//! openURL:`), showing it selected in Finder
//! (`activateFileViewerSelectingURLs:`) and the trash (`NSFileManager
//! trashItemAtURL:resultingItemURL:error:`, which says where the item
//! went). The panels answer as a root `FileRequest` event when they close,
//! the rest at once.
//!
//! An owned pick is a sheet on its requesting window or fails; it never
//! opens a window of its own. An ordinary panel is a sheet while the user
//! sees the surface's window. One hidden (a tray app's main window, `defaultVisible: false`),
//! minimized or kept off every screen would keep the sheet out of sight,
//! so the panel then shows in a window of its own, the app activated first
//! ([`crate::window::panel_window`]). `Picker.pickFiles` shows the same
//! open panel; `Picker.pickImages` (`picker.rs`) shows one of its own the
//! same way.

use std::{cell::Cell, path::PathBuf, rc::Rc};

use block2::RcBlock;
use nsh_core::{
    EventKind, EventPayload, ROOT_ID,
    file_dialog::{self, FileFilter, FileRequest, OpenDialog, PickTicket, SaveDialog},
    picker::{FilePickRequest, read_picked_files},
};
use nsh_engine::EngineControl;
use objc2::{
    Message, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::{NSApplication, NSWindow, NSWorkspace};
use objc2_foundation::{NSArray, NSError, NSString, NSURL};

use crate::{panels, surface::Surface};

/// Carries out request `id`.
pub(crate) fn request(surface: &Rc<Surface>, id: u32, request: &FileRequest) {
    let answer = match request {
        FileRequest::OwnedOpen(ticket) => return pick_owned(surface, ticket),
        FileRequest::OpenDialog(dialog) => return pick_paths(surface, id, dialog),
        FileRequest::SaveDialog(dialog) => return save_file(surface, id, dialog),
        FileRequest::OpenPath(path) => {
            if NSWorkspace::sharedWorkspace().openURL(&file_url(path)) {
                EventPayload::file_answer(id, Vec::new())
            } else {
                EventPayload::file_failed(id, format!("no app opened `{}`", path.display()))
            }
        }
        FileRequest::RevealPath(path) => {
            // Finder reports nothing back: an item that is not there is
            // the only failure known here.
            if path.exists() {
                let urls = NSArray::from_retained_slice(&[file_url(path)]);
                NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
                EventPayload::file_answer(id, Vec::new())
            } else {
                EventPayload::file_failed(id, format!("`{}` does not exist", path.display()))
            }
        }
        FileRequest::MoveToTrash(path) => match trash(path) {
            Ok(went) => EventPayload::file_answer(id, went.into_iter().collect()),
            Err(error) => EventPayload::file_failed(id, error),
        },
        _ => {
            log::debug!("macos: file request is not supported");
            EventPayload::file_failed(id, "not supported")
        }
    };
    surface.event(ROOT_ID, EventKind::FileRequest, answer);
}

fn file_url(path: &std::path::Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn url_path(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|p| PathBuf::from(p.to_string()))
}

/// Moves `path` to the trash: where it went.
fn trash(path: &std::path::Path) -> Result<Option<PathBuf>, String> {
    let class = AnyClass::get(c"NSFileManager").ok_or("no NSFileManager")?;
    let url = file_url(path);
    let mut went: Option<Retained<NSURL>> = None;
    // SAFETY: Foundation's documented NSFileManager API; `went` is the
    // nullable out-parameter of the item's new URL.
    let result: Result<(), Retained<NSError>> = unsafe {
        let manager: Retained<AnyObject> = msg_send![class, defaultManager];
        msg_send![&manager, trashItemAtURL: &*url, resultingItemURL: Some(&mut went), error: _]
    };
    match result {
        Ok(()) => Ok(went.as_deref().and_then(url_path)),
        Err(error) => Err(error.localizedDescription().to_string()),
    }
}

fn control(surface: &Surface) -> Option<EngineControl> {
    let mut control = None;
    surface.control(|c| control = Some(c.clone()));
    control
}

/// Sets what the open and save panels share.
///
/// # Safety
///
/// `panel` is an `NSSavePanel` (or an `NSOpenPanel`), on the main thread.
unsafe fn configure(
    panel: &AnyObject,
    title: Option<&str>,
    button_label: Option<&str>,
    directory: Option<&PathBuf>,
    filters: &[FileFilter],
) {
    // SAFETY: AppKit's documented NSSavePanel API, as the caller promises.
    unsafe {
        // Sheets show no title bar: the message is what the user reads.
        if let Some(title) = title {
            let _: () = msg_send![panel, setMessage: &*NSString::from_str(title)];
        }
        if let Some(label) = button_label {
            let _: () = msg_send![panel, setPrompt: &*NSString::from_str(label)];
        }
        if let Some(directory) = directory {
            let _: () = msg_send![panel, setDirectoryURL: &*file_url(directory)];
        }
        // The panels show no filter names: they take every extension.
        let extensions = file_dialog::extensions(filters);
        if !extensions.is_empty() {
            let types: Vec<Retained<NSString>> =
                extensions.iter().map(|e| NSString::from_str(e)).collect();
            let types = NSArray::from_retained_slice(&types);
            // `allowedContentTypes` needs UniformTypeIdentifiers; the
            // extensions say the same.
            let _: () = msg_send![panel, setAllowedFileTypes: &*types];
        }
    }
}

/// Shows `panel` as a sheet of the surface's window while the user sees it,
/// else in a window of its own ([`crate::window::panel_window`]);
/// `handler` gets the panel's response, unless the app stopped first
/// ([`crate::panels`]).
///
/// # Safety
///
/// `panel` is an `NSSavePanel` (or an `NSOpenPanel`), on the main thread.
pub(crate) unsafe fn begin(
    surface: &Surface,
    panel: &AnyObject,
    handler: impl Fn(isize) + 'static,
) {
    let shown = panel.retain();
    // SAFETY: as the caller promises.
    unsafe {
        present(surface, panel, move |response| {
            // Closed with the app: no one is left to answer.
            if crate::panels::finished(&shown) {
                handler(response);
            }
        });
    }
}

/// Shows `panel` as [`begin`] does; `handler` gets every response, the one
/// [`crate::panels::close`] ends it with included.
///
/// # Safety
///
/// `panel` is an `NSSavePanel` (or an `NSOpenPanel`), on the main thread.
unsafe fn present(surface: &Surface, panel: &AnyObject, handler: impl Fn(isize) + 'static) {
    let handler = RcBlock::new(handler);
    crate::panels::track(surface, panel, None);
    let key = surface.key();
    let panel = panel.retain();
    crate::surface::after_batch(move || {
        // Closed with the app before it began: ended, as if cancelled
        // (`NSModalResponseCancel`), for a handler that hears every end.
        let surface = Surface::with_key(key).filter(|_| crate::panels::tracked(&panel));
        let Some(surface) = surface else {
            handler.call((0,));
            return;
        };
        // SAFETY: AppKit's documented NSSavePanel API, as the caller promises.
        unsafe {
            match crate::window::panel_window(&surface) {
                Some(window) => {
                    let _: () = msg_send![&*panel, beginSheetModalForWindow: &*window, completionHandler: &*handler];
                }
                None => {
                    let _: () = msg_send![&*panel, beginWithCompletionHandler: &*handler];
                }
            }
        }
    });
}

fn pick_owned(surface: &Surface, ticket: &PickTicket) {
    let Some(backend) = surface.pick_backend.borrow().clone() else {
        return;
    };
    let Some(running) = ticket.start(&backend, || {
        dispatch2::DispatchQueue::main().exec_async(crate::panels::close_revoked);
    }) else {
        return;
    };
    let Some(panel) = configured_open_panel(ticket.dialog()) else {
        return running.finish(Err(String::new()));
    };
    // SAFETY: the retained NSOpenPanel is still in configuration on the main thread.
    let _: () = unsafe { msg_send![&panel, setCanDownloadUbiquitousContents: false] };
    // SAFETY: the same main-thread NSOpenPanel is still being configured.
    let _: () = unsafe { msg_send![&panel, setCanResolveUbiquitousConflicts: false] };
    // SAFETY: the same main-thread NSOpenPanel is still being configured.
    let _: () = unsafe { msg_send![&panel, setResolvesAliases: false] };
    let Some(owner) = crate::window::window_of(surface, ticket.owner()).filter(|window| {
        window.isVisible()
            && !NSApplication::sharedApplication(surface.mtm).isHidden()
            && !window.isMiniaturized()
            && window.isOnActiveSpace()
            && window.screen().is_some()
            && window.attachedSheet().is_none()
    }) else {
        return running.finish(Err(String::new()));
    };
    let control = ticket.control();
    if control.revoked() {
        return running.finish(Ok(None));
    }
    if panel.downcast_ref::<NSWindow>().is_none() {
        return running.finish(Err(String::new()));
    }
    let answered = Cell::new(false);
    let pick = control.clone();
    let handler = RcBlock::new(move |response: isize| {
        if answered.replace(true) {
            return;
        }
        let Some((chosen, ours)) = panels::current(&pick) else {
            return;
        };
        let answer = sheet_reply(
            response,
            ours && !pick.revoked(),
            || {
                // SAFETY: this NSOpenPanel completed on the main thread.
                let urls: Retained<NSArray<NSURL>> = unsafe { msg_send![&chosen, URLs] };
                urls.to_vec()
            },
            || chosen.orderOut(None),
        );
        panels::answered(&pick, answer);
    });
    panels::track(surface, &panel, Some((control, owner.clone(), running)));
    // SAFETY: the originating window and panel are live on the main thread; AppKit copies the block.
    unsafe {
        let _: () =
            msg_send![&panel, beginSheetModalForWindow: &*owner, completionHandler: &*handler];
    }
    panels::presented(&panel);
}

fn sheet_reply(
    response: isize,
    ours: bool,
    selected: impl FnOnce() -> Vec<Retained<NSURL>>,
    order_out: impl FnOnce(),
) -> panels::Reply {
    let answer = owned_answer(ours, response, selected);
    order_out();
    answer
}

fn owned_answer(
    ours: bool,
    response: isize,
    selected: impl FnOnce() -> Vec<Retained<NSURL>>,
) -> panels::Reply {
    if !ours || response == 0 {
        return Ok(None);
    }
    if response != 1 {
        return Err(String::new());
    }
    let urls = selected();
    if urls.is_empty() {
        return Err(String::new());
    }
    // One that gives no path fails the choice, rather than leaving it out unsaid.
    (urls.iter().map(|url| local_path(url)))
        .collect::<Option<_>>()
        .map(Some)
        .ok_or_else(String::new)
}

/// The path of a plain file URL on this computer.
fn local_path(url: &NSURL) -> Option<PathBuf> {
    if !url.isFileURL()
        || url.baseURL().is_some()
        || url.isFileReferenceURL()
        || url.host().is_some_and(|host| {
            let host = host.to_string();
            !host.is_empty() && !host.eq_ignore_ascii_case("localhost")
        })
    {
        return None;
    }
    url.to_file_path()
}

fn pick_paths(surface: &Rc<Surface>, id: u32, request: &OpenDialog) {
    let Some(control) = control(surface) else {
        return;
    };
    let answer = control.clone();
    let shown = open_panel(surface, request, move |paths| {
        answer.dispatch_event(
            ROOT_ID,
            EventKind::FileRequest,
            EventPayload::file_answer(id, paths),
        );
    });
    if !shown {
        control.dispatch_event(
            ROOT_ID,
            EventKind::FileRequest,
            EventPayload::file_failed(id, "no NSOpenPanel"),
        );
    }
}

/// `Picker.pickFiles`: the open panel for `request`
/// ([`FilePickRequest::dialog`]); the files picked are read on a thread of
/// their own and answer pick
/// `id` as a root `Pick` event.
pub(crate) fn pick_files(surface: &Rc<Surface>, id: u32, request: &FilePickRequest) {
    let Some(control) = control(surface) else {
        return;
    };
    let answer = move |control: EngineControl, files| {
        control.dispatch_event(ROOT_ID, EventKind::Pick, EventPayload::Picked { id, files });
    };
    let picked = control.clone();
    let asked = request.clone();
    let shown = open_panel(surface, &request.dialog(), move |paths| {
        let control = picked.clone();
        let asked = asked.clone();
        let spawned = std::thread::Builder::new()
            .name("nsh-picker".into())
            .spawn(move || answer(control, read_picked_files(&paths, &asked)));
        if let Err(e) = spawned {
            log::warn!("cannot read the picked files: {e}");
        }
    });
    if !shown {
        answer(control, Vec::new());
    }
}

/// Shows the open panel `request` says; `picked` gets the paths chosen (none
/// when cancelled). `false` when AppKit has no panel to show.
fn open_panel(
    surface: &Rc<Surface>,
    request: &OpenDialog,
    picked: impl Fn(Vec<PathBuf>) + 'static,
) -> bool {
    let Some(panel) = configured_open_panel(request) else {
        return false;
    };
    let chosen = panel.clone();
    // SAFETY: the configured NSOpenPanel and its completion both run on the main thread.
    unsafe {
        begin(surface, &panel, move |response| {
            // NSModalResponseOK = 1.
            let paths = if response == 1 {
                let urls: Retained<NSArray<NSURL>> = msg_send![&chosen, URLs];
                urls.iter().filter_map(|url| url_path(&url)).collect()
            } else {
                Vec::new()
            };
            picked(paths);
        });
    }
    true
}

fn configured_open_panel(request: &OpenDialog) -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSOpenPanel")?;
    let folders = request.kind == nsh_core::file_dialog::OpenDialogKind::Folders;
    let filters: &[FileFilter] = if folders { &[] } else { &request.filters };
    // SAFETY: AppKit's documented NSOpenPanel API, on the main thread.
    unsafe {
        let panel: Retained<AnyObject> = msg_send![class, openPanel];
        let _: () = msg_send![&panel, setCanChooseFiles: !folders];
        let _: () = msg_send![&panel, setCanChooseDirectories: folders];
        let _: () = msg_send![&panel, setCanCreateDirectories: folders];
        let _: () = msg_send![&panel, setAllowsMultipleSelection: request.multiple];
        configure(
            &panel,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            filters,
        );
        Some(panel)
    }
}

fn save_file(surface: &Rc<Surface>, id: u32, request: &SaveDialog) {
    let Some(control) = control(surface) else {
        return;
    };
    let Some(class) = AnyClass::get(c"NSSavePanel") else {
        control.dispatch_event(
            ROOT_ID,
            EventKind::FileRequest,
            EventPayload::file_failed(id, "no NSSavePanel"),
        );
        return;
    };
    // SAFETY: AppKit's documented NSSavePanel API, on the main thread.
    unsafe {
        let panel: Retained<AnyObject> = msg_send![class, savePanel];
        let _: () = msg_send![&panel, setCanCreateDirectories: true];
        if let Some(name) = &request.file_name {
            let _: () = msg_send![&panel, setNameFieldStringValue: &*NSString::from_str(name)];
        }
        configure(
            &panel,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            &request.filters,
        );
        let chosen = panel.clone();
        begin(surface, &panel, move |response| {
            let path = if response == 1 {
                let url: Option<Retained<NSURL>> = msg_send![&chosen, URL];
                url.as_deref().and_then(url_path)
            } else {
                None
            };
            control.dispatch_event(
                ROOT_ID,
                EventKind::FileRequest,
                EventPayload::file_answer(id, path.into_iter().collect()),
            );
        });
    }
}

/// A web page's `<input type="file">` (WKUIDelegate
/// `webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:`):
/// the open panel, as a sheet of the web view's window. WebKit gets the
/// files the user chose (nil when cancelled) and hands them to the page
/// that asked, as a `FileList`: the page reads only those.
///
/// WebKit wants `complete` called exactly once: a panel the app's stop
/// closes ([`crate::panels::close`]) or that has no surface to show for
/// answers nil.
pub(crate) fn web_open_panel(
    surface: Option<Rc<Surface>>,
    multiple: bool,
    folders: bool,
    complete: RcBlock<dyn Fn(*mut NSArray<NSURL>)>,
) {
    let class = AnyClass::get(c"NSOpenPanel");
    let (Some(surface), Some(class)) = (surface, class) else {
        complete.call((std::ptr::null_mut(),));
        return;
    };
    // SAFETY: AppKit's documented NSOpenPanel API, on the main thread (the
    // web view's UI delegate runs there).
    unsafe {
        let panel: Retained<AnyObject> = msg_send![class, openPanel];
        let _: () = msg_send![&panel, setCanChooseFiles: true];
        let _: () = msg_send![&panel, setCanChooseDirectories: folders];
        let _: () = msg_send![&panel, setCanCreateDirectories: false];
        let _: () = msg_send![&panel, setAllowsMultipleSelection: multiple];
        let chosen = panel.clone();
        present(&surface, &panel, move |response| {
            // Closed with the app (no longer tracked): nil, the page gets
            // nothing. NSModalResponseOK = 1.
            let ours = crate::panels::finished(&chosen);
            let urls: Option<Retained<NSArray<NSURL>>> = if ours && response == 1 {
                msg_send![&chosen, URLs]
            } else {
                None
            };
            let urls = urls
                .as_ref()
                .map_or(std::ptr::null_mut(), |u| Retained::as_ptr(u).cast_mut());
            complete.call((urls,));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_url_is_read_before_ordering_the_panel_out() {
        let visible = Cell::new(true);
        let answer = sheet_reply(
            1,
            true,
            || {
                let chosen = ["file:///chosen.png", "file:///another.png"];
                (chosen.iter().filter(|_| visible.get()))
                    .filter_map(|url| NSURL::URLWithString(&NSString::from_str(url)))
                    .collect()
            },
            || visible.set(false),
        );
        let paths = ["/chosen.png", "/another.png"].map(PathBuf::from);
        assert_eq!(answer, Ok(Some(paths.to_vec())));
        assert!(!visible.get());
    }

    #[test]
    fn dismissal_or_owner_loss_never_asks_for_the_selection() {
        for (ours, response) in [(true, 0), (false, 1)] {
            assert_eq!(
                owned_answer(ours, response, || panic!("selection")),
                Ok(None)
            );
        }
        assert!(owned_answer(true, -1, || panic!("selection")).is_err());
    }

    #[test]
    fn an_accepted_sheet_needs_a_local_file_url_but_does_not_read_it() {
        let good = "file:///synthetic/my%20image.png";
        let url = |s| NSURL::URLWithString(&NSString::from_str(s));
        let one = |s| owned_answer(true, 1, || url(s).into_iter().collect());
        assert_eq!(
            one(good),
            Ok(Some(vec![PathBuf::from("/synthetic/my image.png")]))
        );
        assert!(owned_answer(true, 1, Vec::new).is_err());
        let pick = |s| {
            let beside = owned_answer(true, 1, || [good, s].into_iter().filter_map(url).collect());
            assert!(beside.is_err(), "one bad file among good ones");
            one(s)
        };
        assert!(pick("file://elsewhere/synthetic.png").is_err());
        assert!(pick("file:relative.png").is_err());
        assert!(pick("file:///synthetic/example%00.png").is_err());
        assert!(pick("data:,image").is_err());
    }

    #[test]
    fn a_relative_choice_must_not_take_its_path_from_a_base_url() {
        let base = NSURL::URLWithString(&NSString::from_str("file:///synthetic/")).unwrap();
        let relative =
            NSURL::URLWithString_relativeToURL(&NSString::from_str("image.png"), Some(&base))
                .unwrap();
        assert!(owned_answer(true, 1, || vec![relative]).is_err());
    }
}
