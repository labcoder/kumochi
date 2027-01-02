//! The Mac's file window for attached images: `AppKit`'s open panel, as a sheet on the window whose
//! picture button asked. `NativeShell`'s own dialog hangs its sheet on the app's main window
//! whenever the window with the keyboard has no title bar. Here that is the dock, which never
//! takes the keyboard, so the sheet would open away from the box and leave it without keys.

use std::cell::RefCell;

use block2::RcBlock;
use kumochi_shell_core::attach::AttachId;
use nsh_core::NodeId;
use nsh_platform_macos::native_view;
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2::rc::Retained;
use nsh_platform_macos::objc2_app_kit::{
    NSModalResponse, NSModalResponseCancel, NSModalResponseOK, NSOpenPanel,
};
use nsh_platform_macos::objc2_foundation::{NSArray, NSString};

use super::binding;
use crate::platform::shell::NativeEvent;
use crate::platform::shell::chat::attach::FilePicked;

thread_local! {
    /// The sheet that is open and the id it answers for, until that answer.
    static OPEN: RefCell<Option<(AttachId, Retained<NSOpenPanel>)>> = const { RefCell::new(None) };
}

/// Opens the panel for as many files of `types` as there is `room` for, on the window `over`
/// sits in, and tells the pump what it answered for `id`: at once, as one that couldn't open,
/// when that window isn't showing or has a sheet already.
pub(super) fn open(id: AttachId, over: NodeId, title: &str, types: &[&str], room: usize) {
    let shown = MainThreadMarker::new().and_then(|mtm| {
        let window = native_view(mtm, over)?.window()?;
        if !window.isVisible() || window.attachedSheet().is_some() {
            return None;
        }
        let panel = NSOpenPanel::openPanel(mtm);
        // A sheet has no title bar: its message is what the person reads.
        panel.setMessage(Some(&NSString::from_str(title)));
        panel.setAllowsMultipleSelection(room > 1);
        let types: Vec<_> = types.iter().map(|kind| NSString::from_str(kind)).collect();
        #[expect(
            deprecated,
            reason = "content types need the UniformTypeIdentifiers framework; the extensions say the same"
        )]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
        // The file chosen is the one read: no alias is followed, and iCloud fetches nothing.
        panel.setResolvesAliases(false);
        panel.setCanDownloadUbiquitousContents(false);
        panel.setCanResolveUbiquitousConflicts(false);
        let chosen = panel.clone();
        let answer = RcBlock::new(move |response: NSModalResponse| {
            let claimed = OPEN.with_borrow_mut(|open| claim(open, Some(&chosen)));
            let picked = picked(response, || {
                chosen.URLs().iter().map(|url| url.to_file_path()).collect()
            });
            // `AppKit` answers with the sheet still showing. It goes first, so that a screenshot
            // the pump then allows has no file window in it.
            chosen.orderOut(None);
            // A sheet that `close` ended was answered for there.
            if let Some((id, _)) = claimed {
                binding::tell(NativeEvent::ImagePicked(id, picked));
            }
        });
        OPEN.set(Some((id, panel.clone())));
        panel.beginSheetModalForWindow_completionHandler(&window, &answer);
        Some(())
    });
    if shown.is_none() {
        tracing::warn!("the image file window didn't open");
        binding::tell(NativeEvent::ImagePicked(id, FilePicked::Failed));
    }
}

/// Ends the open sheet and answers for it as cancelled, whether or not `AppKit` then runs the
/// sheet's own handler: nothing documents that it does for a sheet ended from outside, and one
/// that lost its window has no parent to end it through.
pub(super) fn close() {
    let Some((id, panel)) = OPEN.with_borrow_mut(|open| claim(open, None)) else {
        return;
    };
    if let Some(window) = panel.sheetParent() {
        window.endSheet_returnCode(&panel, NSModalResponseCancel);
    }
    panel.orderOut(None);
    binding::tell(NativeEvent::ImagePicked(id, FilePicked::Cancelled));
}

/// The open sheet's record, for the one who answers for it: whoever closes it, or the sheet itself
/// while the record still holds its `own` panel. The first to come takes it, so each id gets one
/// answer.
fn claim<I, P: PartialEq>(open: &mut Option<(I, P)>, own: Option<&P>) -> Option<(I, P)> {
    open.take_if(|(_, panel)| own.is_none_or(|own| panel == own))
}

/// What the panel answered. A choice with a file that gives no path fails whole, so that none is
/// left out unsaid.
fn picked(
    response: NSModalResponse,
    paths: impl FnOnce() -> Option<Vec<std::path::PathBuf>>,
) -> FilePicked {
    match (response == NSModalResponseOK).then(paths) {
        None => FilePicked::Cancelled,
        Some(Some(paths)) if !paths.is_empty() => FilePicked::Files(paths),
        Some(_) => FilePicked::Failed,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{FilePicked, NSModalResponseOK, claim, picked};

    /// Mutations: let a sheet answer after a close took its record, or take a newer sheet's record.
    #[test]
    fn a_sheet_is_answered_once_whichever_of_its_close_and_its_own_end_comes_first() {
        let mut open = Some((1, 'a'));
        assert_eq!(claim(&mut open, None), Some((1, 'a')), "the close answers");
        assert_eq!(
            claim(&mut open, Some(&'a')),
            None,
            "and the sheet stays quiet"
        );
        let mut open = Some((1, 'a'));
        assert_eq!(claim(&mut open, Some(&'a')), Some((1, 'a')));
        assert_eq!(claim(&mut open, None), None, "a close after the answer");
        let mut open = Some((2, 'b'));
        assert_eq!(
            claim(&mut open, Some(&'a')),
            None,
            "a closed sheet's late end"
        );
        assert_eq!(open, Some((2, 'b')), "leaves the next sheet its record");
    }

    /// Mutations: read the files of a cancelled sheet; attach the rest when one gave no path.
    #[test]
    fn only_a_confirmed_choice_with_every_path_gives_files() {
        let file = || Some(vec![PathBuf::from("chart.png")]);
        let ok = NSModalResponseOK;
        assert!(matches!(picked(ok, file), FilePicked::Files(paths) if paths.len() == 1));
        let unread = || panic!("a cancelled sheet's files aren't read");
        assert!(matches!(picked(0, unread), FilePicked::Cancelled));
        assert!(matches!(picked(ok, || None), FilePicked::Failed));
        assert!(matches!(
            picked(ok, || Some(Vec::new())),
            FilePicked::Failed
        ));
    }
}
