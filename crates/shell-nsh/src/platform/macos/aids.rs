//! The Mac's announcements: `NativeShell`'s accessibility announcement, which `VoiceOver` reads at
//! medium priority, for the confirmed peek's status only. And the microphone row's reads: access
//! from `AVFAudio` and the inputs from Core Audio, neither of which prompts or opens a stream, with
//! Privacy's Microphone pane for a denial.

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::time::Instant;

use async_channel::Sender;
use kumochi_shell_core::link::LinkHandle;
use nsh_core::element::{Owner, announce_for_accessibility, blocking, spawn};

use super::Mac;
use super::dock::{self, PeekOpening};
use kumochi_shell_core::platform::macos::microphone::input_devices;
use kumochi_shell_core::platform::macos::permission::{self, Permission};
use kumochi_shell_core::platform::macos::{bundle_contents, privacy};
use kumochi_shell_core::strings::Text;

use crate::platform::Aids;
use crate::platform::app::ask;
use crate::platform::microphones::{self, Access, Device};
use crate::platform::shell::voice_settings::{Observation, Work};
use crate::platform::shell::{Announcement, NativeEvent};
use kumochi_shell_core::settings::MicrophoneAccess;

impl Aids for Mac {
    const GROW_AFTER_ADMISSION: bool = true;

    const MICROPHONES: bool = true;

    const MICROPHONE_SETTINGS: Text = Text::VoiceMicrophoneOpenSystemSettings;

    const DOCUMENTS: bool = true;

    fn documents_dir(exe: &Path) -> Option<PathBuf> {
        bundle_contents(exe).map(|contents| contents.join("Resources"))
    }

    /// Each announcement asks the UI thread which peek opening the dock shows, then is said on
    /// the engine thread, where `NativeShell` takes it, if it still matches and is still due.
    fn announce_start(link: Option<LinkHandle>, root: Owner) -> Sender<(Announcement, Instant)> {
        let (send, receive) = async_channel::unbounded::<(Announcement, Instant)>();
        root.run(|| {
            spawn(async move {
                while let Ok((said, due)) = receive.recv().await {
                    if Instant::now() >= due {
                        continue;
                    }
                    let (answered, reply) = async_channel::bounded(1);
                    // A Place still setting the frame is waited out.
                    let read = || match dock::peek_opening() {
                        PeekOpening::Busy => None,
                        read => Some(read),
                    };
                    ask(read, Some(due), root, move |answer| {
                        answered.try_send(answer).ok();
                    });
                    match shown(reply.recv().await.unwrap_or(Some(None))) {
                        Ok(opening) => {
                            if Instant::now() < due && speaks(&said, link.as_ref(), opening) {
                                announce_for_accessibility(said.text());
                            }
                        }
                        Err(Unread) => drop(blocking(|| {
                            tracing::warn!("can't announce the peek's status");
                        })),
                    }
                }
            })
        });
        send
    }

    fn microphones(natives: &Sender<NativeEvent>, work: Work) {
        microphones::run(natives, work, observe, privacy::open_microphone);
    }
}

fn observe() -> Observation {
    observed(permission::read(), || {
        let inputs = input_devices()?;
        Some(
            inputs
                .into_iter()
                .map(|input| Device {
                    id: input.uid,
                    name: input.name,
                })
                .collect(),
        )
    })
}

/// A permission macOS can't read (before macOS 14, or an undocumented value) is unsupported, not
/// a denial: capture refuses there, and the pane has no switch to fix it.
fn observed(read: Option<Permission>, list: impl FnOnce() -> Option<Vec<Device>>) -> Observation {
    match read {
        Some(permission) => microphones::observation(access(permission), list),
        None => Observation::Unsupported,
    }
}

/// `AVFAudio`'s undetermined is never asked: neither a refusal nor a failed check.
fn access(permission: Permission) -> Access {
    match permission {
        Permission::Granted => Access::Listed(MicrophoneAccess::Allowed),
        Permission::Undetermined => Access::Listed(MicrophoneAccess::Unasked),
        Permission::Denied => Access::Denied,
    }
}

/// The UI thread never answered the read.
#[derive(Debug, PartialEq, Eq)]
struct Unread;

/// The opening `answer`, `app::ask`'s, read back: none when the deadline came first or no peek is
/// open, when only a hold's reply may still speak; `Unread` only when the UI thread never answered.
#[expect(
    clippy::option_option,
    reason = "app::ask's answer: the deadline first, never answered, or the read"
)]
fn shown(answer: Option<Option<PeekOpening>>) -> Result<Option<NonZeroU64>, Unread> {
    match answer {
        Some(Some(PeekOpening::Shown(opening))) => Ok(Some(opening)),
        Some(Some(PeekOpening::Closed | PeekOpening::Busy)) | None => Ok(None),
        Some(None) => Err(Unread),
    }
}

/// Whether `said` is still for the peek opening the dock `shown`, with the shell not quitting.
fn speaks(said: &Announcement, link: Option<&LinkHandle>, shown: Option<NonZeroU64>) -> bool {
    !link.is_some_and(|link| link.is_quitting() || link.restarting()) && said.is_current(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peek_holds_through_the_panels_admission_commit() {
        crate::platform::panel::assert_panel_growth(nsh_core::platform::Os::MacOs);
    }

    #[test]
    fn about_documents_resolve_only_from_the_shell_bundle() {
        assert!(std::hint::black_box(<Mac as Aids>::DOCUMENTS));
        assert_eq!(
            Mac::documents_dir(Path::new("/fixture/Kumochi Dev.app/Contents/MacOS/kumochi")),
            Some(PathBuf::from("/fixture/Kumochi Dev.app/Contents/Resources"))
        );
        for outside in [
            "/fixture/target/debug/kumochi-nsh",
            "/fixture/Kumochi Dev.app/Contents/Resources/kumochi",
            "/fixture/Kumochi Dev/Contents/MacOS/kumochi",
            "Kumochi Dev.app/Contents/MacOS/kumochi",
        ] {
            assert_eq!(Mac::documents_dir(Path::new(outside)), None, "{outside}");
        }
    }

    /// Mutations: read the unanswered prompt as a refusal, or as a failed check.
    #[test]
    fn only_a_denial_blocks_the_microphone_row() {
        assert_eq!(
            [
                Permission::Granted,
                Permission::Undetermined,
                Permission::Denied
            ]
            .map(access),
            [
                Access::Listed(MicrophoneAccess::Allowed),
                Access::Listed(MicrophoneAccess::Unasked),
                Access::Denied
            ]
        );
    }

    /// Mutation: read an unreadable permission as a denial.
    #[test]
    fn an_unreadable_permission_is_unsupported_without_listing() {
        assert_eq!(
            observed(None, || panic!("an unreadable permission lists nothing")),
            Observation::Unsupported
        );
        assert_eq!(
            observed(Some(Permission::Denied), || panic!(
                "a denial lists nothing"
            )),
            Observation::Blocked
        );
    }

    /// A closed peek and a missed deadline drop the status silently; only an unanswered read is
    /// a failure. Mutations: count a closed peek or a missed deadline as unread.
    #[test]
    fn only_an_unanswered_read_fails_and_a_closed_peek_says_nothing() {
        let opening = NonZeroU64::new(3).expect("nonzero");
        assert_eq!(
            [
                Some(Some(PeekOpening::Shown(opening))),
                Some(Some(PeekOpening::Closed)),
                Some(Some(PeekOpening::Busy)),
                None,
                Some(None),
            ]
            .map(shown),
            [Ok(Some(opening)), Ok(None), Ok(None), Ok(None), Err(Unread)]
        );
    }
}
