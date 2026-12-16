//! The Mac's announcements: `NativeShell`'s accessibility announcement, which `VoiceOver` reads at
//! medium priority, for the confirmed peek's status only. The microphone list stays dormant: the
//! Mac's capture opens the default input device and no other, so a list would offer a choice it
//! can't keep.

use std::num::NonZeroU64;
use std::time::Instant;

use async_channel::Sender;
use kumochi_shell_core::link::LinkHandle;
use nsh_core::element::{Owner, announce_for_accessibility, blocking, spawn};

use super::{Mac, dock};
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
                    let shown = || (!dock::busy()).then(dock::peek_opening);
                    ask(shown, Some(due), root, move |answer| {
                        answered.try_send(answer).ok();
                    });
                    match reply.recv().await {
                        Ok(Some(Some(shown))) => {
                            if speaks(&said, link.as_ref(), shown) {
                                announce_for_accessibility(said.text());
                            }
                        }
                        Ok(Some(None)) => drop(blocking(|| {
                            tracing::warn!("can't announce the peek's status");
                        })),
                        Ok(None) | Err(_) => {}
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

/// Whether `said` is still for the peek opening the dock `shown`, with the shell not quitting.
fn speaks(said: &Announcement, link: Option<&LinkHandle>, shown: Option<NonZeroU64>) -> bool {
    !link.is_some_and(|link| link.is_quitting() || link.restarting()) && said.is_current(shown)
}
