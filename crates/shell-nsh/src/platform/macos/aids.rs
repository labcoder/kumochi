//! The Mac's announcements: `NativeShell`'s accessibility announcement, which `VoiceOver` reads at
//! medium priority, for the confirmed peek's status only. The microphone list stays dormant: the
//! Mac's capture opens the default input device and no other, so a list would offer a choice it
//! can't keep.

use std::num::NonZeroU64;
use std::time::Instant;

use async_channel::Sender;
use kumochi_shell_core::link::LinkHandle;
use nsh_core::element::{Owner, announce_for_accessibility, blocking, spawn};

use super::Mac;
use super::dock::{self, PeekOpening};
use crate::platform::Aids;
use crate::platform::app::ask;
use crate::platform::dormant::no_microphones;
use crate::platform::shell::voice_settings::Work;
use crate::platform::shell::{Announcement, NativeEvent};

impl Aids for Mac {
    // shortcut: no package places the documents beside the executable here, so About offers
    // neither; look for them once the Mac's packaging decides where they live.
    const DOCUMENTS: bool = false;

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
                        Ok(Some(opening)) => {
                            if speaks(&said, link.as_ref(), Some(opening)) {
                                announce_for_accessibility(said.text());
                            }
                        }
                        Ok(None) => {}
                        Err(Unread) => drop(blocking(|| {
                            tracing::warn!("can't announce the peek's status");
                        })),
                    }
                }
            })
        });
        send
    }

    // shortcut: no microphone is listed until the Mac's capture opens a chosen device (G4).
    fn microphones(natives: &Sender<NativeEvent>, work: Work) {
        no_microphones(natives, work);
    }
}

/// The UI thread never answered the read.
#[derive(Debug, PartialEq, Eq)]
struct Unread;

/// The opening `answer`, `app::ask`'s, lets a status speak for: none when the deadline came
/// first or no peek is open, which drops it silently as Windows does; `Unread` only when the UI
/// thread never answered.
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
