use std::cell::Cell;
use std::fmt;
use std::io::{self, Write};
use std::panic::Location;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use time::{Date, OffsetDateTime};
use tracing_subscriber::field::RecordFields;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::{
    FmtContext, FormatEvent, FormatFields, FormattedFields, MakeWriter, format,
};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry::LookupSpan;

use super::{Error, Log, Retention, Store};

/// Proposed queued-copy bounds, not measured responsiveness or formatting-allocation bounds.
const QUEUE_RECORDS: usize = 64;
const RECORD_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Count {
    Submitted,
    Written,
    Full,
    Contended,
    Oversize,
    Closed,
    Refused,
    Disconnected,
    Poisoned,
    Discarded,
    Abandoned,
    Format,
    FieldFormat,
    Write,
    Flush,
    Open,
    Prune,
    PruneSkipped,
    PruneIncomplete,
    PanicOmitted,
    WorkerPanic,
}

impl Count {
    #[expect(clippy::as_conversions, reason = "fieldless counter indices fit usize")]
    const fn index(self) -> usize {
        self as usize
    }
}
const COUNTS: usize = Count::WorkerPanic.index() + 1;

#[derive(Debug, Default)]
struct Counts([AtomicUsize; COUNTS]);
impl Counts {
    fn add(&self, kind: Count, n: usize) {
        let _previous =
            self.0[kind.index()].try_update(Ordering::Relaxed, Ordering::Relaxed, |old| {
                Some(old.saturating_add(n))
            });
    }
    fn snapshot(&self) -> Statistics {
        Statistics(std::array::from_fn(|i| self.0[i].load(Ordering::Relaxed)))
    }
}

#[derive(Debug)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "only the logger's tests read close statistics")
)]
pub(crate) struct Statistics([usize; COUNTS]);
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "only the logger's tests read close statistics")
)]
impl Statistics {
    pub(crate) fn get(&self, kind: Count) -> usize {
        self.0[kind.index()]
    }
}

struct Record {
    bytes: Vec<u8>,
    counts: Arc<Counts>,
    handled: bool,
}
impl Record {
    fn finish(&mut self, kind: Count) {
        self.counts.add(kind, 1);
        self.handled = true;
    }
}
impl Drop for Record {
    fn drop(&mut self) {
        if !self.handled {
            self.counts.add(Count::Abandoned, 1);
        }
    }
}
impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record")
            .field("bytes", &self.bytes.len())
            .field("handled", &self.handled)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
enum Work {
    Write(Record),
    Reopen(mpsc::Sender<Result<(), Error>>),
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Open,
    AwaitingReady,
    SecurityRefused,
    Closing,
    Closed,
}
struct Current<L> {
    state: State,
    log: Option<Arc<L>>,
}
struct WriterCell<L> {
    ingress: Mutex<Option<SyncSender<Work>>>,
    current: Mutex<Current<L>>,
    stop: AtomicBool,
    refused: AtomicBool,
    counts: Arc<Counts>,
}
impl<L> WriterCell<L> {
    #[expect(
        clippy::single_match_else,
        reason = "publish poison and stop before dropping the failed lock result"
    )]
    fn current(&self) -> Option<MutexGuard<'_, Current<L>>> {
        match self.current.lock() {
            Ok(current) => Some(current),
            Err(_) => {
                self.counts.add(Count::Poisoned, 1);
                self.stop.store(true, Ordering::Release);
                None
            }
        }
    }
    fn failure(&self, error: Error, ordinary: Count) {
        if error != Error::SecurityRefused {
            self.counts.add(ordinary, 1);
            return;
        }
        self.quiesce(State::SecurityRefused);
    }
    fn quiesce(&self, next: State) {
        self.refused.store(true, Ordering::Release);
        if let Some(mut current) = self.current()
            && current.state == State::Open
            && !self.stop.load(Ordering::Acquire)
        {
            current.state = next;
            current.log = None;
        }
    }
    fn retention(&self, result: Result<Retention, Error>) {
        match result {
            Ok(r) => {
                self.counts.add(Count::PruneSkipped, r.skipped);
                self.counts
                    .add(Count::PruneIncomplete, usize::from(r.incomplete));
            }
            Err(error) => self.failure(error, Count::Prune),
        }
    }
}

pub(crate) struct Writer<L>(Arc<WriterCell<L>>);
impl<L> Clone for Writer<L> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}
impl<L> Writer<L> {
    pub(crate) fn stop(&self) {
        self.0.stop.store(true, Ordering::Release);
    }
    pub(crate) fn statistics(&self) -> Statistics {
        self.0.counts.snapshot()
    }
    fn submit(&self, bytes: &[u8]) {
        let cell = &self.0;
        let loss = if cell.stop.load(Ordering::Acquire) {
            Some(Count::Closed)
        } else if cell.refused.load(Ordering::Acquire) {
            Some(Count::Refused)
        } else if bytes.len() > RECORD_BYTES {
            Some(Count::Oversize)
        } else {
            None
        };
        if let Some(loss) = loss {
            cell.counts.add(loss, 1);
            return;
        }
        let sender = match cell.ingress.try_lock() {
            Ok(sender) => sender,
            Err(TryLockError::WouldBlock) => {
                cell.counts.add(Count::Contended, 1);
                return;
            }
            Err(TryLockError::Poisoned(_)) => {
                cell.counts.add(Count::Poisoned, 1);
                self.stop();
                return;
            }
        };
        if cell.stop.load(Ordering::Acquire) {
            cell.counts.add(Count::Closed, 1);
            return;
        }
        let Some(sender) = sender.as_ref() else {
            cell.counts.add(Count::Closed, 1);
            return;
        };
        let record = Record {
            bytes: bytes.to_vec(),
            counts: Arc::clone(&cell.counts),
            handled: false,
        };
        match sender.try_send(Work::Write(record)) {
            Ok(()) => cell.counts.add(Count::Submitted, 1),
            Err(TrySendError::Full(Work::Write(mut record))) => record.finish(Count::Full),
            Err(TrySendError::Disconnected(Work::Write(mut record))) => {
                record.finish(Count::Disconnected);
            }
            Err(_) => unreachable!("only a record was submitted"),
        }
    }
}
impl<L> Write for &Writer<L> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.submit(bytes);
        Ok(bytes.len())
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.submit(bytes);
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl<'a, L: 'a> MakeWriter<'a> for Writer<L> {
    type Writer = &'a Self;
    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}

thread_local! { static IN_SINK: Cell<bool> = const { Cell::new(false) }; }
struct Entered;
impl Entered {
    fn enter() -> Option<Self> {
        IN_SINK.with(|entered| {
            if entered.replace(true) {
                None
            } else {
                Some(Self)
            }
        })
    }
}
impl Drop for Entered {
    fn drop(&mut self) {
        IN_SINK.with(|entered| entered.set(false));
    }
}

impl<L: Log> Writer<L> {
    pub(crate) fn panic_at(&self, at: Option<&Location<'_>>) {
        self.panic_with(at, |_| true);
    }

    pub(crate) fn panic_with(&self, at: Option<&Location<'_>>, record: impl FnOnce(&L) -> bool) {
        let cell = &self.0;
        let Some(_entered) = Entered::enter() else {
            cell.counts.add(Count::PanicOmitted, 1);
            return;
        };
        let by = Instant::now() + Duration::from_millis(50);
        let mut current = cell.current.try_lock();
        while matches!(current, Err(TryLockError::WouldBlock))
            && !cell.stop.load(Ordering::Acquire)
            && !cell.refused.load(Ordering::Acquire)
            && Instant::now() < by
        {
            let left = by.saturating_duration_since(Instant::now());
            thread::sleep(Duration::from_millis(1).min(left));
            current = cell.current.try_lock();
        }
        let Ok(current) = current else {
            cell.counts.add(Count::PanicOmitted, 1);
            return;
        };
        if current.state != State::Open
            || cell.stop.load(Ordering::Acquire)
            || cell.refused.load(Ordering::Acquire)
        {
            cell.counts.add(Count::PanicOmitted, 1);
            return;
        }
        if let Some(log) = &current.log {
            if !record(log) {
                cell.counts.add(Count::Write, 1);
            }
            let location = crate::platform::location(at);
            if log
                .append(format!("panic location={location}\n").as_bytes())
                .is_err()
            {
                cell.counts.add(Count::Write, 1);
            }
        } else {
            cell.counts.add(Count::PanicOmitted, 1);
        }
    }
}

thread_local! { static FIELD_FAILED: Cell<Option<bool>> = const { Cell::new(None) }; }

struct EventFields {
    previous: Option<bool>,
}
impl EventFields {
    fn enter() -> Self {
        Self {
            previous: FIELD_FAILED.with(|failed| failed.replace(Some(false))),
        }
    }
    fn failed() -> bool {
        FIELD_FAILED.with(|failed| failed.get() == Some(true))
    }
}
impl Drop for EventFields {
    fn drop(&mut self) {
        FIELD_FAILED
            .with(|failed| failed.set(self.previous.map(|old| old || failed.get() == Some(true))));
    }
}

struct FormatAttempt<'a> {
    counts: &'a Counts,
    kind: Count,
    success: bool,
}
impl<'a> FormatAttempt<'a> {
    fn new(counts: &'a Counts, kind: Count) -> Self {
        Self {
            counts,
            kind,
            success: false,
        }
    }
}
impl Drop for FormatAttempt<'_> {
    fn drop(&mut self) {
        if !self.success {
            self.counts.add(self.kind, 1);
            FIELD_FAILED.with(|failed| {
                if failed.get().is_some() {
                    failed.set(Some(true));
                }
            });
        }
    }
}

struct StagedFields {
    counts: Arc<Counts>,
}
impl<'writer> FormatFields<'writer> for StagedFields {
    fn format_fields<R: RecordFields>(
        &self,
        mut writer: format::Writer<'writer>,
        fields: R,
    ) -> fmt::Result {
        let mut attempt = FormatAttempt::new(&self.counts, Count::FieldFormat);
        let mut staged = String::new();
        if format::DefaultFields::new()
            .format_fields(format::Writer::new(&mut staged), fields)
            .is_ok()
            && writer.write_str(&staged).is_ok()
        {
            attempt.success = true;
        }
        Ok(())
    }
    fn add_fields(
        &self,
        current: &'writer mut FormattedFields<Self>,
        fields: &tracing::span::Record<'_>,
    ) -> fmt::Result {
        let mut attempt = FormatAttempt::new(&self.counts, Count::FieldFormat);
        let mut staged = FormattedFields::<format::DefaultFields>::new(current.fields.clone());
        if format::DefaultFields::new()
            .add_fields(&mut staged, fields)
            .is_ok()
        {
            current.fields = staged.fields;
            attempt.success = true;
        }
        Ok(())
    }
}

struct CountFormat<F> {
    inner: F,
    counts: Arc<Counts>,
}
impl<S, N, F> FormatEvent<S, N> for CountFormat<F>
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
    F: FormatEvent<S, N>,
{
    fn format_event(
        &self,
        cx: &FmtContext<'_, S, N>,
        mut writer: format::Writer<'_>,
        event: &tracing::Event<'_>,
    ) -> fmt::Result {
        let _fields = EventFields::enter();
        let mut attempt = FormatAttempt::new(&self.counts, Count::Format);
        let mut staged = String::new();
        self.inner
            .format_event(cx, format::Writer::new(&mut staged), event)?;
        if EventFields::failed() {
            return Err(fmt::Error);
        }
        writer.write_str(&staged)?;
        attempt.success = true;
        Ok(())
    }
}

fn subscriber<L: Log + 'static>(
    writer: Writer<L>,
    event_format: impl FormatEvent<tracing_subscriber::Registry, StagedFields> + Send + Sync + 'static,
) -> impl tracing::Subscriber + Send + Sync + 'static {
    let counts = &writer.0.counts;
    tracing_subscriber::fmt()
        .with_ansi(false)
        .log_internal_errors(false)
        .fmt_fields(StagedFields {
            counts: Arc::clone(counts),
        })
        .event_format(CountFormat {
            inner: event_format,
            counts: Arc::clone(counts),
        })
        .with_writer(writer)
        .with_max_level(if cfg!(debug_assertions) {
            tracing::Level::DEBUG
        } else {
            tracing::Level::INFO
        })
        .finish()
}

/// Why the logger didn't start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The first day's file couldn't be opened, or its folder refused admission.
    #[error("initial log acquisition failed: {0}")]
    Storage(#[from] Error),
    /// The writer thread couldn't be created.
    #[error("log worker creation failed")]
    Spawn(io::ErrorKind),
    /// Something already installed the process's subscriber.
    #[error("logging was already started")]
    Subscriber,
}

/// Blocking cleanup owner. Keep it pre-window or in retained off-UI cleanup, never a UI entity.
/// Unwind can join; release panic=abort invokes the hook then exits without cleanup.
#[must_use = "retain the worker owner until off-UI close completes"]
pub(crate) struct Logging<B: Store> {
    worker: Option<JoinHandle<B>>,
    writer: Writer<B::Log>,
}

impl<B: Store> Logging<B> {
    pub(crate) fn start(store: B) -> Result<Self, StartError> {
        Self::spawn_with(store, OffsetDateTime::now_utc().date(), |work| {
            thread::Builder::new()
                .name("shell-log".to_owned())
                .spawn(work)
        })
    }
    fn spawn_with(
        mut store: B,
        day: Date,
        spawn: impl FnOnce(Box<dyn FnOnce() -> B + Send>) -> io::Result<JoinHandle<B>>,
    ) -> Result<Self, StartError> {
        let _entered = Entered::enter();
        let log = store.open(day)?;
        let counts = Arc::new(Counts::default());
        let retention = store.retain(&log);
        if retention
            .as_ref()
            .is_err_and(|e| *e == Error::SecurityRefused)
        {
            return Err(Error::SecurityRefused.into());
        }
        let (sender, receiver) = mpsc::sync_channel(QUEUE_RECORDS);
        let cell = Arc::new(WriterCell {
            ingress: Mutex::new(Some(sender)),
            current: Mutex::new(Current {
                state: State::Open,
                log: Some(Arc::new(log)),
            }),
            stop: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            counts,
        });
        cell.retention(retention);
        let worker_cell = Arc::clone(&cell);
        let worker = spawn(Box::new(move || work(store, receiver, &worker_cell, day)))
            .map_err(|error| StartError::Spawn(error.kind()))?;
        Ok(Self {
            worker: Some(worker),
            writer: Writer(cell),
        })
    }
    pub(crate) fn writer(&self) -> Writer<B::Log> {
        self.writer.clone()
    }

    pub(crate) fn reopen_removed(&self, wait: Duration) -> Result<(), Error> {
        let (answer, done) = mpsc::channel();
        self.writer
            .0
            .ingress
            .lock()
            .map_err(|_| Error::Open(io::ErrorKind::Other))?
            .as_ref()
            .ok_or(Error::Open(io::ErrorKind::BrokenPipe))?
            .try_send(Work::Reopen(answer))
            .map_err(|error| match error {
                TrySendError::Full(_) => Error::Open(io::ErrorKind::WouldBlock),
                TrySendError::Disconnected(_) => Error::Open(io::ErrorKind::BrokenPipe),
            })?;
        done.recv_timeout(wait).map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => Error::Open(io::ErrorKind::TimedOut),
            mpsc::RecvTimeoutError::Disconnected => Error::Open(io::ErrorKind::BrokenPipe),
        })?
    }
    /// Publishes the subscriber through `install`, layering `filter` on top of the build's level.
    /// A refused publication closes the owner.
    pub(crate) fn publish(
        self,
        filter: Targets,
        install: impl FnOnce(tracing::Dispatch) -> Result<(), StartError>,
    ) -> Result<Self, StartError>
    where
        B::Log: 'static,
    {
        let subscriber = subscriber(self.writer(), format::format()).with(filter);
        if let Err(error) = install(tracing::Dispatch::new(subscriber)) {
            self.close();
            return Err(error);
        }
        Ok(self)
    }
    pub(crate) fn close(mut self) -> Statistics {
        self.retire();
        self.writer.statistics()
    }
    fn retire(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let _entered = Entered::enter();
        self.writer.stop();
        let cell = &self.writer.0;
        cell.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .state = State::Closing;
        drop(
            cell.ingress
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        #[expect(
            clippy::single_match_else,
            reason = "count a worker panic before dropping its payload"
        )]
        let backend = match worker.join() {
            Ok(backend) => Some(backend),
            Err(_) => {
                cell.counts.add(Count::WorkerPanic, 1);
                None
            }
        };
        let log = cell
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .log
            .take();
        if let Some(log) = log {
            if !cell.refused.load(Ordering::Acquire)
                && !cell.current.is_poisoned()
                && !cell.ingress.is_poisoned()
                && log.flush().is_err()
            {
                cell.counts.add(Count::Flush, 1);
            }
            drop(log);
        }
        drop(backend);
        cell.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .state = State::Closed;
    }
}
impl<B: Store> Drop for Logging<B> {
    fn drop(&mut self) {
        self.retire();
    }
}

fn rollover<B: Store>(store: &mut B, cell: &WriterCell<B::Log>, high_water: &mut Date, day: Date) {
    let _entered = Entered::enter();
    if day <= *high_water
        || cell.stop.load(Ordering::Acquire)
        || cell.refused.load(Ordering::Acquire)
    {
        return;
    }
    *high_water = day;
    let candidate = match store.open(day) {
        Ok(log) => Arc::new(log),
        Err(error) => {
            cell.failure(error, Count::Open);
            return;
        }
    };
    let old = {
        let Some(mut current) = cell.current() else {
            return;
        };
        if current.state != State::Open
            || cell.stop.load(Ordering::Acquire)
            || cell.refused.load(Ordering::Acquire)
        {
            return;
        }
        current.log.replace(Arc::clone(&candidate))
    };
    if let Some(old) = old {
        if !cell.stop.load(Ordering::Acquire)
            && !cell.refused.load(Ordering::Acquire)
            && old.flush().is_err()
        {
            cell.counts.add(Count::Flush, 1);
        }
        drop(old);
    }
    if !cell.stop.load(Ordering::Acquire) {
        cell.retention(store.retain(&candidate));
    }
}

fn reopen_removed<B: Store>(
    store: &mut B,
    cell: &WriterCell<B::Log>,
    day: Date,
) -> Result<(), Error> {
    let active = {
        let current = cell.current().ok_or(Error::Open(io::ErrorKind::Other))?;
        if cell.stop.load(Ordering::Acquire) {
            return Err(Error::Open(io::ErrorKind::BrokenPipe));
        }
        match current.state {
            State::Open | State::AwaitingReady => current.log.clone(),
            State::SecurityRefused => return Err(Error::SecurityRefused),
            State::Closing | State::Closed => return Err(Error::Open(io::ErrorKind::BrokenPipe)),
        }
    };
    let replacement = store
        .check_storage()
        .and_then(|()| match active.as_deref() {
            Some(log) => store.reopen_removed(log),
            None => store.open(day).map(Some),
        })
        .inspect_err(|_| {
            cell.quiesce(State::AwaitingReady);
            cell.counts.add(Count::Open, 1);
        })?;
    if let Some(replacement) = replacement {
        let mut current = cell.current().ok_or(Error::Open(io::ErrorKind::Other))?;
        if !matches!(current.state, State::Open | State::AwaitingReady)
            || cell.stop.load(Ordering::Acquire)
        {
            return Err(Error::Open(io::ErrorKind::BrokenPipe));
        }
        current.log = Some(Arc::new(replacement));
        current.state = State::Open;
        cell.refused.store(false, Ordering::Release);
    }
    Ok(())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the worker owns the receiver and retires the queue on return or unwind"
)]
fn work<B: Store>(
    mut store: B,
    receiver: Receiver<Work>,
    cell: &WriterCell<B::Log>,
    mut day: Date,
) -> B {
    while let Ok(work) = receiver.recv() {
        let _entered = Entered::enter();
        let mut record = match work {
            Work::Write(record) => record,
            Work::Reopen(answer) => {
                let _answered = answer.send(reopen_removed(&mut store, cell, day));
                continue;
            }
        };
        if cell.stop.load(Ordering::Acquire) {
            record.finish(Count::Discarded);
            continue;
        }
        rollover(&mut store, cell, &mut day, OffsetDateTime::now_utc().date());
        let Some(current) = cell.current() else {
            record.handled = true;
            continue;
        };
        let outcome = match current.state {
            State::Open if cell.refused.load(Ordering::Acquire) => Count::Refused,
            State::Open if !cell.stop.load(Ordering::Acquire) => {
                if current
                    .log
                    .as_ref()
                    .is_some_and(|log| log.append(&record.bytes).is_ok())
                {
                    Count::Written
                } else {
                    Count::Write
                }
            }
            State::AwaitingReady | State::SecurityRefused => Count::Refused,
            _ => Count::Discarded,
        };
        record.finish(outcome);
    }
    store
}

#[cfg(test)]
mod tests {
    include!("tests.rs");
}
