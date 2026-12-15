// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! Sensitive inputs (`Input::sensitive`: a password, an API key): their text never leaves the
//! native editor through events, values, commands, the core or its layout. The app reads it once,
//! fills it, shows or hides it and clears it only through the operations here. Each runs in order
//! on the main thread after the batch of the turn that asked, and is refused there when the input
//! moved on since the app last heard from it ([`Ticket`]).

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use zeroize::Zeroizing;

use crate::NodeId;
use crate::main_thread::OnMainThread;

/// Text from or for a sensitive input. Prints `SensitiveText(***)` and wipes its bytes on drop.
pub struct SensitiveText(Zeroizing<String>);

impl SensitiveText {
    /// Takes `text` as it is, without copying it.
    pub fn new(text: Zeroizing<String>) -> Self {
        Self(text)
    }

    /// The text itself. Keep the borrow short and never log it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SensitiveText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SensitiveText(***)")
    }
}

/// The sensitive input an operation is for, as the app last heard of it. The input's epoch moves on
/// every edit, selection change, show or hide, fill, take, clear, focus loss and detach, and an
/// operation runs only while it is still this one. Every epoch comes from [`next_epoch`], so no two
/// inputs share one in any window or incarnation: the epoch names the surface and the incarnation
/// as well, and `node` only finds the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    /// The input's node, where the backend finds its editor.
    pub node: NodeId,
    /// The input's epoch the app last heard of ([`SensitiveState::epoch`]).
    pub epoch: u64,
}

/// What a sensitive input tells the app (`Input::on_sensitive_change`): never its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SensitiveState {
    /// It holds text.
    pub filled: bool,
    /// Its text shows (the app revealed it); hidden otherwise.
    pub shown: bool,
    /// Its epoch now: the next operation's [`Ticket::epoch`].
    pub epoch: u64,
}

/// Why a sensitive operation did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No backend here edits sensitive inputs ([`supported`]).
    Unsupported,
    /// The input moved on since the ticket's epoch, or is no longer there.
    Stale,
    /// The fill doesn't fit the input's `maxLength`; nothing changed.
    TooLong,
}

/// A backend's sensitive editors, installed on its main thread ([`install`]).
pub trait Editors {
    /// Reads the committed text once, then clears and hides the input.
    fn take(&self, ticket: Ticket) -> Result<(SensitiveText, SensitiveState), Refused>;
    /// Hides the input, then puts `text` in place of the selection the ticket's epoch saw.
    fn fill(&self, ticket: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused>;
    /// Shows or hides the input's text.
    fn show(&self, ticket: Ticket, shown: bool) -> Result<SensitiveState, Refused>;
    /// Empties and hides the input.
    fn clear(&self, ticket: Ticket) -> Result<SensitiveState, Refused>;
}

thread_local! {
    static EDITORS: RefCell<Option<Rc<dyn Editors>>> = const { RefCell::new(None) };
}

static SUPPORTED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(1);

/// Installs this main thread's editors; from then on [`supported`] holds.
pub fn install(editors: Rc<dyn Editors>) {
    EDITORS.with_borrow_mut(|installed| *installed = Some(editors));
    SUPPORTED.store(true, Ordering::Release);
}

/// Whether a backend edits sensitive inputs. Without one, an app offers no sensitive input.
pub fn supported() -> bool {
    SUPPORTED.load(Ordering::Acquire)
}

/// A new epoch, unique in the process, so a ticket never matches another input or incarnation.
pub fn next_epoch() -> u64 {
    EPOCH.fetch_add(1, Ordering::Relaxed)
}

/// Reads the input's text once; see [`Editors::take`].
pub fn take(ticket: Ticket) -> OnMainThread<Result<(SensitiveText, SensitiveState), Refused>> {
    on_main(move |editors| editors.take(ticket))
}

/// Fills the input; see [`Editors::fill`]. `text` is wiped once the fill ran or was dropped.
pub fn fill(ticket: Ticket, text: SensitiveText) -> OnMainThread<Result<SensitiveState, Refused>> {
    on_main(move |editors| editors.fill(ticket, &text))
}

/// Shows or hides the input's text; see [`Editors::show`].
pub fn show(ticket: Ticket, shown: bool) -> OnMainThread<Result<SensitiveState, Refused>> {
    on_main(move |editors| editors.show(ticket, shown))
}

/// Empties and hides the input; see [`Editors::clear`].
pub fn clear(ticket: Ticket) -> OnMainThread<Result<SensitiveState, Refused>> {
    on_main(move |editors| editors.clear(ticket))
}

fn on_main<R: Send + 'static>(
    op: impl FnOnce(&dyn Editors) -> Result<R, Refused> + Send + 'static,
) -> OnMainThread<Result<R, Refused>> {
    crate::element::run_on_main_thread(move || with_editors(op))
}

/// Runs `op` with this thread's editors; without any, it fails closed.
fn with_editors<R>(op: impl FnOnce(&dyn Editors) -> Result<R, Refused>) -> Result<R, Refused> {
    let editors = EDITORS.with_borrow(Clone::clone);
    editors.map_or(Err(Refused::Unsupported), |editors| op(&*editors))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARKER: &str = "sk-ant-MARKER-7f3a";

    #[test]
    fn sensitive_text_and_its_carriers_print_no_text() {
        let taken: Result<(SensitiveText, SensitiveState), Refused> = Ok((
            SensitiveText::new(Zeroizing::new(MARKER.to_owned())),
            SensitiveState::default(),
        ));
        let printed = format!("{taken:?} {taken:#?}");
        assert!(!printed.contains(MARKER), "{printed}");
        assert!(
            !printed
                .as_bytes()
                .windows(MARKER.len())
                .any(|w| w == MARKER.as_bytes())
        );
        assert!(printed.contains("SensitiveText(***)"));
    }

    struct Fake;

    impl Editors for Fake {
        fn take(&self, _: Ticket) -> Result<(SensitiveText, SensitiveState), Refused> {
            Err(Refused::Stale)
        }
        fn fill(&self, _: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused> {
            Ok(SensitiveState {
                filled: !text.as_str().is_empty(),
                shown: false,
                epoch: 9,
            })
        }
        fn show(&self, _: Ticket, _: bool) -> Result<SensitiveState, Refused> {
            Err(Refused::Stale)
        }
        fn clear(&self, _: Ticket) -> Result<SensitiveState, Refused> {
            Err(Refused::Stale)
        }
    }

    #[test]
    fn operations_fail_closed_without_editors_and_reach_installed_ones() {
        let ticket = Ticket { node: 2, epoch: 1 };
        let text = || SensitiveText::new(Zeroizing::new("k".to_owned()));
        // Each test thread starts with none installed.
        let without = std::thread::spawn(move || with_editors(|e| e.fill(ticket, &text())))
            .join()
            .expect("the thread ran");
        assert_eq!(without, Err(Refused::Unsupported));
        let with = std::thread::spawn(move || {
            install(Rc::new(Fake));
            with_editors(|e| e.fill(ticket, &text()))
        })
        .join()
        .expect("the thread ran");
        assert_eq!(
            with,
            Ok(SensitiveState {
                filled: true,
                shown: false,
                epoch: 9
            })
        );
    }

    #[test]
    fn epochs_never_repeat() {
        let first = next_epoch();
        let second = next_epoch();
        assert!(second > first && first >= 1);
    }
}
