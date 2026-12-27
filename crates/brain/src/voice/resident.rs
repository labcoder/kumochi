//! A voice that lives in a worker process of its own. One owner task starts the worker in its own
//! job, loads the voice, shows it to replies while it can speak, and reports it gone only once
//! that job is empty and the worker was seen to exit, so nothing holds the voice's files.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use super::{LoadEvent, Reports};
use crate::platform::{Job, voice_job};
use crate::supervise::{Ending, Generation, SpawnFailure};
use crate::voice_gpu::memory;

/// How long a load or an unload waits for the card's memory to be read, before it counts as
/// unreadable [guess].
const READ_LIMIT: Duration = Duration::from_secs(5);

/// The graphics card's free memory, whichever program uses the rest.
#[derive(Clone)]
pub(crate) struct Card {
    /// Reads the free bytes, or `None` if they can't be read. It blocks.
    read: fn() -> Option<u64>,
    /// Held by a read until it returns, so one that hangs costs one thread at most.
    reading: Arc<tokio::sync::Mutex<()>>,
}

impl Card {
    pub(crate) fn new(read: fn() -> Option<u64>) -> Self {
        Self {
            read,
            reading: Arc::default(),
        }
    }

    /// The bytes free, or `None` if they can't be read in time or an earlier read hasn't returned.
    pub(super) async fn free(&self) -> Option<u64> {
        let free = self.answer().await;
        if free.is_none() {
            tracing::warn!("the graphics card's free memory couldn't be read");
        }
        free
    }

    async fn answer(&self) -> Option<u64> {
        let (read, reading) = (self.read, Arc::clone(&self.reading).try_lock_owned().ok()?);
        let answer = tokio::task::spawn_blocking(move || {
            let _reading = reading;
            read()
        });
        let answer = tokio::time::timeout(READ_LIMIT, answer).await;
        answer.ok()?.ok()?
    }
}

/// The worker behind a voice.
pub(crate) trait Worker: Send + Sync + Sized + 'static {
    /// What the log calls it.
    const NAME: &'static str;

    /// Starts the worker in `limit`, nested in `jobs`, with nothing loaded. It blocks.
    fn start(exe: PathBuf, jobs: Arc<Job>, limit: Arc<Job>) -> Result<Self, SpawnFailure>;

    /// Loads the voice in `dir`: its rate and the generation holding it, or how the load is
    /// reported to have failed.
    fn load(
        &self,
        dir: PathBuf,
    ) -> impl Future<Output = Result<(u32, Generation), LoadEvent>> + Send;

    /// The latest generation that ended.
    fn ended(&self) -> watch::Receiver<Option<Generation>>;

    /// The end of the worker's supervisor, which doesn't keep the worker.
    fn ending(&self) -> Ending;
}

/// The owner's handle. Dropping it ends the voice.
pub(crate) struct Owner<W> {
    commands: mpsc::UnboundedSender<Command>,
    ready: watch::Sender<Option<Arc<Resident<W>>>>,
}

pub(crate) enum Command {
    Load(PathBuf, u64),
    Stop(u64, LoadEvent),
}

/// A loaded voice.
pub(crate) struct Resident<W> {
    pub(crate) rate: u32,
    pub(super) ask: u64,
    pub(super) voice: W,
    pub(super) loaded: Generation,
    pub(super) ended: watch::Receiver<Option<Generation>>,
    pub(super) admission: Mutex<Admission>,
    pub(super) card: Option<Card>,
    pub(super) commands: mpsc::WeakUnboundedSender<Command>,
}

/// Whether the voice still takes a Speak, and which number the next one gets. One lock holds both,
/// so a voice is retired either before a Speak is sent or after it, never while it's being sent.
#[derive(Default)]
pub(super) struct Admission {
    pub(super) next: u64,
    pub(super) missed_opening: bool,
    pub(super) pending_cancels: usize,
    retired: bool,
}

impl<W: Worker> Resident<W> {
    pub(crate) fn usable(&self) -> bool {
        self.takes_speaks(&self.admission())
    }

    pub(super) fn takes_speaks(&self, admission: &Admission) -> bool {
        !admission.retired && self.ended.borrow().is_none_or(|end| end < self.loaded)
    }

    pub(super) fn admission(&self) -> MutexGuard<'_, Admission> {
        self.admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn lost(&self) {
        self.end(self.admission(), LoadEvent::Lost);
    }

    pub(super) fn end(&self, mut admission: MutexGuard<'_, Admission>, event: LoadEvent) {
        if !std::mem::replace(&mut admission.retired, true)
            && let Some(commands) = self.commands.upgrade()
        {
            tracing::info!(voice = W::NAME, ?event, "a voice is retired");
            commands.send(Command::Stop(self.ask, event)).ok();
        }
    }
}

pub(super) fn track_loss<W: Worker>(resident: &Arc<Resident<W>>) {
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

impl<W: Worker> Owner<W> {
    /// An owner showing `voice`, whose commands the test reads.
    #[cfg(test)]
    pub(crate) fn fixture(
        commands: mpsc::UnboundedSender<Command>,
        voice: Arc<Resident<W>>,
    ) -> Self {
        let ready = watch::channel(Some(voice)).0;
        Self { commands, ready }
    }

    /// Starts the owner with nothing loaded. With a `card`, a load that has no room there is
    /// refused before a worker starts.
    pub(crate) fn start(
        exe: PathBuf,
        jobs: Arc<Job>,
        reports: Reports,
        card: Option<Card>,
    ) -> Self {
        let (commands, receive) = mpsc::unbounded_channel();
        let (ready, _) = watch::channel(None);
        drop(tokio::spawn(run(
            exe,
            jobs,
            reports,
            receive,
            commands.downgrade(),
            ready.clone(),
            card,
        )));
        Self { commands, ready }
    }

    /// The voice, whenever it's loaded.
    pub(crate) fn voice(&self) -> Shown<W> {
        Shown(self.ready.subscribe())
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

/// A view of an owner's voice, which doesn't keep the voice loaded.
pub(crate) struct Shown<W>(watch::Receiver<Option<Arc<Resident<W>>>>);

impl<W: Worker> Shown<W> {
    pub(crate) fn ready(&self) -> Option<Arc<Resident<W>>> {
        self.0
            .borrow()
            .as_ref()
            .filter(|voice| voice.usable())
            .cloned()
    }
}

pub(super) fn retire<W: Worker>(ready: &watch::Sender<Option<Arc<Resident<W>>>>, ask: u64) {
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

/// What a start left behind, for whoever ends its job.
enum Left {
    Nothing,
    /// A process that wasn't seen to exit.
    Unseen,
    Supervisor(Ending),
}

impl Left {
    fn by<W: Worker>(start: &Result<W, SpawnFailure>) -> Self {
        match start {
            Ok(voice) => Self::Supervisor(voice.ending()),
            Err(SpawnFailure::ExitUnconfirmed) => Self::Unseen,
            Err(SpawnFailure::Failed(_) | SpawnFailure::ShutDown) => Self::Nothing,
        }
    }
}

async fn stop<W: Worker>(
    (job, left): (Arc<Job>, Left),
    ask: u64,
    ready: &watch::Sender<Option<Arc<Resident<W>>>>,
) -> bool {
    retire(ready, ask);
    let emptied = tokio::task::spawn_blocking(move || job.shut_down()).await;
    if !matches!(emptied, Ok(Ok(()))) {
        return false;
    }
    match left {
        Left::Nothing => true,
        Left::Unseen => false,
        Left::Supervisor(ending) => ending.confirmed().await,
    }
}

async fn run<W: Worker>(
    exe: PathBuf,
    jobs: Arc<Job>,
    reports: Reports,
    mut receive: mpsc::UnboundedReceiver<Command>,
    commands: mpsc::WeakUnboundedSender<Command>,
    ready: watch::Sender<Option<Arc<Resident<W>>>>,
    card: Option<Card>,
) {
    let mut current = None;
    let mut unconfirmed = false;
    while let Some(command) = receive.recv().await {
        match command {
            Command::Load(dir, ask) => {
                if let Some((old, worker)) = current.take() {
                    unconfirmed = !stop(worker, old, &ready).await;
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
                if let Some(card) = &card
                    && card.free().await.is_some_and(|free| !memory::admits(free))
                {
                    reports.send(ask, LoadEvent::NoRoom);
                    continue;
                }
                let Ok(limit) = voice_job().map(Arc::new) else {
                    reports.send(ask, LoadEvent::Failed);
                    continue;
                };
                let (bin, root, worker) = (exe.clone(), Arc::clone(&jobs), Arc::clone(&limit));
                let opened = tokio::task::spawn_blocking(move || W::start(bin, root, worker))
                    .await
                    .unwrap_or(Err(SpawnFailure::ExitUnconfirmed));
                let worker = (limit, Left::by(&opened));
                let outcome = match opened {
                    Ok(voice) => voice
                        .load(dir)
                        .await
                        .map(|(rate, loaded)| (voice, rate, loaded)),
                    Err(error) => {
                        let kind = io::Error::from(error).kind();
                        tracing::warn!(voice = W::NAME, ?kind, "a voice worker did not start");
                        Err(LoadEvent::Failed)
                    }
                };
                match outcome {
                    Ok((voice, rate, loaded)) => {
                        let resident = Arc::new(Resident {
                            rate,
                            ask,
                            ended: voice.ended(),
                            voice,
                            loaded,
                            admission: Mutex::default(),
                            card: card.clone(),
                            commands: commands.clone(),
                        });
                        track_loss(&resident);
                        ready.send_replace(Some(resident));
                        current = Some((ask, worker));
                        reports.send(ask, LoadEvent::Loaded);
                    }
                    Err(refused) => {
                        unconfirmed = !stop(worker, ask, &ready).await;
                        reports.send(
                            ask,
                            if unconfirmed {
                                LoadEvent::Unavailable
                            } else {
                                refused
                            },
                        );
                    }
                }
            }
            Command::Stop(ask, event) => {
                if current.as_ref().is_some_and(|(active, _)| *active == ask)
                    && let Some((_, worker)) = current.take()
                {
                    unconfirmed = !stop(worker, ask, &ready).await;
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
    if let Some((ask, worker)) = current
        && !stop(worker, ask, &ready).await
    {
        reports.send(ask, LoadEvent::Unavailable);
    }
}
