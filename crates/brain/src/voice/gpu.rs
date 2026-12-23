use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kumochi_protocol::message::SpokenLanguage;
use tokio::sync::{mpsc, watch};

use super::{LoadEvent, Reports};
use crate::platform::Job;
use crate::supervise::Generation;
use crate::voice_gpu::{GpuVoiceError, GpuVoiceHandle, GpuVoiceSupervisor, LoadFailure, Speech};

#[cfg(test)]
mod tests;

/// How long the voice stays loaded after a Speak that ended short of GPU memory, so the rest of its
/// answer can still be spoken [guess].
// shortcut: a longer pause inside an answer ends its speech; have the coordinator report a reply's
// end if that happens in practice.
const GIVE_WAY_AFTER: Duration = Duration::from_secs(10);

pub(crate) struct Gpu {
    commands: mpsc::UnboundedSender<Command>,
    ready: watch::Sender<Option<Arc<Resident>>>,
}

enum Command {
    Load(PathBuf, u64),
    Stop(u64, LoadEvent),
}

pub(crate) struct Resident {
    pub(crate) rate: u32,
    ask: u64,
    voice: GpuVoiceHandle,
    loaded: Generation,
    ended: watch::Receiver<Option<Generation>>,
    admission: Mutex<Admission>,
    commands: mpsc::WeakUnboundedSender<Command>,
}

/// Whether the voice still takes a Speak, and which number the next one gets. One lock holds both,
/// so a voice is retired either before a Speak is sent or after it, never while it's being sent.
#[derive(Default)]
struct Admission {
    next: u64,
    retired: bool,
}

impl Resident {
    pub(crate) fn usable(&self) -> bool {
        self.takes_speaks(&self.admission())
    }

    fn takes_speaks(&self, admission: &Admission) -> bool {
        !admission.retired && self.ended.borrow().is_none_or(|end| end < self.loaded)
    }

    fn admission(&self) -> MutexGuard<'_, Admission> {
        self.admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn speak(
        &self,
        language: SpokenLanguage,
        text: String,
    ) -> Result<Speech, GpuVoiceError> {
        let mut admission = self.admission();
        if !self.takes_speaks(&admission) {
            return Err(GpuVoiceError::WorkerLost);
        }
        let seq = admission.next;
        admission.next += 1;
        self.voice.speak_prepared(seq, language, text)
    }

    pub(crate) fn lost(&self) {
        self.end(self.admission(), LoadEvent::Lost);
    }

    /// Unloads the voice, with no automatic reload, unless another Speak starts first. That
    /// Speak's own end decides again.
    pub(crate) fn give_way_when_idle(self: &Arc<Self>) {
        let next = self.admission().next;
        let resident = Arc::downgrade(self);
        drop(tokio::spawn(async move {
            tokio::time::sleep(GIVE_WAY_AFTER).await;
            if let Some(resident) = resident.upgrade() {
                resident.give_way(next);
            }
        }));
    }

    /// Unloads the voice if the Speak numbered `next` hasn't started.
    fn give_way(&self, next: u64) {
        let admission = self.admission();
        if admission.next == next {
            self.end(admission, LoadEvent::Failed);
        }
    }

    fn end(&self, mut admission: MutexGuard<'_, Admission>, event: LoadEvent) {
        if !std::mem::replace(&mut admission.retired, true)
            && let Some(commands) = self.commands.upgrade()
        {
            tracing::info!(?event, "the GPU voice is retired");
            commands.send(Command::Stop(self.ask, event)).ok();
        }
    }
}

fn track_loss(resident: &Arc<Resident>) {
    let mut ended = resident.ended.clone();
    let loaded = resident.loaded;
    let resident = Arc::downgrade(resident);
    drop(tokio::spawn(async move {
        if ended
            .wait_for(|end| end.is_some_and(|end| end >= loaded))
            .await
            .is_ok()
            && let Some(resident) = resident.upgrade()
        {
            resident.lost();
        }
    }));
}

impl Gpu {
    pub(crate) fn start(exe: PathBuf, jobs: Arc<Job>, reports: Reports) -> Self {
        let (commands, receive) = mpsc::unbounded_channel();
        let (ready, _) = watch::channel(None);
        drop(tokio::spawn(run(
            exe,
            jobs,
            reports,
            receive,
            commands.downgrade(),
            ready.clone(),
        )));
        Self { commands, ready }
    }

    pub(crate) fn ready(&self) -> Option<Arc<Resident>> {
        self.ready
            .borrow()
            .as_ref()
            .filter(|voice| voice.usable())
            .cloned()
    }

    pub(crate) fn load(&self, dir: PathBuf, ask: u64) {
        self.commands.send(Command::Load(dir, ask)).ok();
    }

    pub(crate) fn unload(&self, ask: u64) {
        retire(&self.ready, ask);
        self.commands
            .send(Command::Stop(ask, LoadEvent::Unloaded))
            .ok();
    }
}

fn retire(ready: &watch::Sender<Option<Arc<Resident>>>, ask: u64) {
    ready.send_if_modified(|current| {
        if let Some(voice) = current.as_ref().filter(|voice| voice.ask == ask) {
            voice.admission().retired = true;
            *current = None;
            true
        } else {
            false
        }
    });
}

async fn stop(job: Arc<Job>, ask: u64, ready: &watch::Sender<Option<Arc<Resident>>>) -> bool {
    retire(ready, ask);
    matches!(
        tokio::task::spawn_blocking(move || job.shut_down()).await,
        Ok(Ok(()))
    )
}

async fn run(
    exe: PathBuf,
    jobs: Arc<Job>,
    reports: Reports,
    mut receive: mpsc::UnboundedReceiver<Command>,
    commands: mpsc::WeakUnboundedSender<Command>,
    ready: watch::Sender<Option<Arc<Resident>>>,
) {
    let mut current = None;
    let mut unconfirmed = false;
    while let Some(command) = receive.recv().await {
        match command {
            Command::Load(dir, ask) => {
                if let Some((old, job)) = current.take() {
                    unconfirmed = !stop(job, old, &ready).await;
                    reports.send(
                        old,
                        if unconfirmed {
                            LoadEvent::Unavailable
                        } else {
                            LoadEvent::Unloaded
                        },
                    );
                }
                if unconfirmed {
                    reports.send(ask, LoadEvent::Unavailable);
                    continue;
                }
                let Ok(limit) = Job::limited(1).map(Arc::new) else {
                    reports.send(ask, LoadEvent::Failed);
                    continue;
                };
                let (bin, root, worker) = (exe.clone(), Arc::clone(&jobs), Arc::clone(&limit));
                let opened = tokio::task::spawn_blocking(move || {
                    GpuVoiceSupervisor::start_owned(bin, root, worker)
                })
                .await
                .unwrap_or_else(|_| Err(std::io::Error::other("worker start task failed")));
                let outcome = match opened {
                    Ok(voice) => voice
                        .load_tracked(dir)
                        .await
                        .map(|(model, loaded)| (voice, model, loaded)),
                    Err(error) => {
                        tracing::warn!(kind = ?error.kind(), "GPU voice worker did not start");
                        Err(GpuVoiceError::WorkerLost)
                    }
                };
                match outcome {
                    Ok((voice, model, loaded)) => {
                        let resident = Arc::new(Resident {
                            rate: model.rate,
                            ask,
                            ended: voice.ended(),
                            voice,
                            loaded,
                            admission: Mutex::default(),
                            commands: commands.clone(),
                        });
                        track_loss(&resident);
                        ready.send_replace(Some(resident));
                        current = Some((ask, limit));
                        reports.send(ask, LoadEvent::Loaded);
                    }
                    Err(error) => {
                        tracing::warn!(?error, "GPU voice load refused");
                        unconfirmed = !stop(limit, ask, &ready).await;
                        reports.send(
                            ask,
                            if unconfirmed {
                                LoadEvent::Unavailable
                            } else {
                                refused(error)
                            },
                        );
                    }
                }
            }
            Command::Stop(ask, event) => {
                if current.as_ref().is_some_and(|(active, _)| *active == ask)
                    && let Some((_, job)) = current.take()
                {
                    unconfirmed = !stop(job, ask, &ready).await;
                }
                reports.send(
                    ask,
                    if unconfirmed {
                        LoadEvent::Unavailable
                    } else {
                        event
                    },
                );
            }
        }
    }
    if let Some((ask, job)) = current
        && !stop(job, ask, &ready).await
    {
        reports.send(ask, LoadEvent::Unavailable);
    }
}

fn refused(error: GpuVoiceError) -> LoadEvent {
    if matches!(
        error,
        GpuVoiceError::Grant | GpuVoiceError::Load(LoadFailure::WeightPath)
    ) {
        LoadEvent::ModelPath
    } else {
        LoadEvent::Failed
    }
}
