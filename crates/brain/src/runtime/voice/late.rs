use std::path::PathBuf;
use std::sync::Arc;

use kumochi_protocol::voice::{MODELS_DIR, VoicePart};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::{Brain, Folder, Full, Inspection, Link, Speech, absent, sweep, whole};
use crate::config::Config;
use crate::platform::{SessionLock, native_workers::start_replies};
use crate::voice::download::Online;

#[derive(Default)]
pub(in crate::runtime) enum Late {
    #[default]
    New,
    Waiting(oneshot::Receiver<Speech>),
    Checking(JoinHandle<Option<Box<Prepared>>>),
    Closed,
}

impl std::fmt::Debug for Late {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::New => "New",
            Self::Waiting(_) => "Waiting",
            Self::Checking(_) => "Checking",
            Self::Closed => "Closed",
        })
    }
}

pub(in crate::runtime) struct Prepared {
    speech: Speech,
    models: PathBuf,
    removed: Vec<(VoicePart, Folder)>,
    whole: Inspection,
}

impl Late {
    pub(in crate::runtime) fn active(&self) -> bool {
        matches!(self, Self::Waiting(_) | Self::Checking(_))
    }

    pub(in crate::runtime) fn stop(&mut self) {
        if let Self::Checking(task) = self {
            task.abort();
        }
        *self = Self::Closed;
    }

    pub(in crate::runtime) async fn next(
        &mut self,
        config: &Config,
        profile: &Arc<SessionLock>,
    ) -> Option<Box<Prepared>> {
        if let Self::Waiting(receive) = self {
            let Ok(speech) = receive.await else {
                *self = Self::Closed;
                return None;
            };
            let removing = config.removing();
            let profile = Arc::clone(profile);
            *self = Self::Checking(tokio::task::spawn_blocking(move || {
                let intact = || {
                    profile
                        .custody()
                        .is_none_or(crate::platform::InstanceLock::intact)
                };
                if !intact() {
                    return None;
                }
                let models = profile.data_dir().join(MODELS_DIR);
                let removed = sweep(&models, removing, &profile);
                let whole = VoicePart::ALL.map(|part| whole(&models, part));
                intact().then(|| {
                    Box::new(Prepared {
                        speech,
                        models,
                        removed,
                        whole,
                    })
                })
            }));
        }
        let Self::Checking(task) = self else {
            return std::future::pending().await;
        };
        let result = task.await;
        *self = Self::Closed;
        if matches!(result, Ok(None)) {
            tracing::warn!("the held profile folder failed its check; speech stays unavailable");
        }
        result.unwrap_or_else(|error| {
            tracing::warn!(panicked = error.is_panic(), "speech preparation stopped");
            None
        })
    }
}

impl Brain {
    pub(crate) fn expect_speech(&mut self) -> Option<oneshot::Sender<Speech>> {
        if !matches!(self.late_speech, Late::New) || self.voice.is_some() || self.erase_fenced() {
            return None;
        }
        let (send, receive) = oneshot::channel();
        self.late_speech = Late::Waiting(receive);
        Some(send)
    }

    pub(in crate::runtime) fn accept_speech(
        &mut self,
        ready: Prepared,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        let Prepared {
            speech: (input, supertonic),
            models,
            removed,
            whole,
        } = ready;
        let stuck = self.record_removals(removed);
        let fetch = Arc::new(Online(models.clone()));
        self.attach_inspected(
            models,
            &stuck,
            (
                input,
                start_replies(tokio::runtime::Handle::current()),
                absent(),
                supertonic,
            ),
            fetch,
            whole,
        );
        self.voice_opened(link)
    }
}
