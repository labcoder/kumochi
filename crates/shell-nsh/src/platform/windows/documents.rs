//! Kumochi's own documents beside the executable, found and opened in the system's viewer off the
//! UI thread. The path is built here from the shipped name alone; nothing passed in names a file.

use std::mem::size_of;
use std::path::PathBuf;

use async_channel::Sender;
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::platform::settings_view::{Document, DocumentAsk};
use crate::platform::shell::NativeEvent;

pub(super) fn run(natives: &Sender<NativeEvent>, ask: DocumentAsk) {
    let report = natives.clone();
    let started = std::thread::Builder::new()
        .name("documents".into())
        .spawn(move || {
            let event = match ask {
                DocumentAsk::Find => {
                    NativeEvent::Documents(Document::ALL.map(|d| beside_exe(d).is_some()))
                }
                DocumentAsk::Open(document) if open(document) => return,
                DocumentAsk::Open(_) => NativeEvent::DocumentFailed,
            };
            drop(report.try_send(event));
        });
    if started.is_err() {
        drop(natives.try_send(match ask {
            DocumentAsk::Find => NativeEvent::Documents([false; 2]),
            DocumentAsk::Open(_) => NativeEvent::DocumentFailed,
        }));
    }
}

/// `document` where the package placed it, if it's there.
fn beside_exe(document: Document) -> Option<PathBuf> {
    let path = std::env::current_exe()
        .ok()?
        .parent()?
        .join(document.shipped());
    path.is_file().then_some(path)
}

fn open(document: Document) -> bool {
    let Some(path) = beside_exe(document) else {
        return false;
    };
    let file = HSTRING::from(path.as_os_str());
    let Ok(size) = u32::try_from(size_of::<SHELLEXECUTEINFOW>()) else {
        return false;
    };
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: the initialized request, its static verb and `file` outlive the call.
    unsafe { ShellExecuteExW(&raw mut launch) }.is_ok()
}
