use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kumochi_protocol::message::{
    OutputGeneration, RunId, SegmentId, SpeechDispatch,
    SpokenLanguage::{self, English, Spanish},
};
use kumochi_protocol::voice::VoicePart;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::*;
use crate::coordinator::{Effect, speaking};
use crate::platform::speech_wire::SpeechRequest;
use crate::platform::voice_wire::{SpeakFailure, VoiceReply, VoiceRequest};
use crate::runtime::tts_input;
use crate::supervise::fixture;
#[cfg(windows)]
use crate::voice::LoadReport;
use crate::voice::Reports;
use crate::voice::pump::{OutputMode, Pump};
pub(crate) use crate::voice::resident::Command;
use crate::voice::resident::{retire, track_loss};
use crate::voice::supertonic::tests as supertonic;
use crate::voice::tts::{Engine, OPENING, TtsError, TtsEvent, TtsHandle};
use crate::voice_gpu::{End, supervisor::GpuVoice};

const WAIT: Duration = Duration::from_secs(5);

struct Cpu;

impl Engine for Cpu {
    type Stream = std::iter::Once<Result<Vec<f32>, TtsError>>;

    fn stream(&self, _: &str) -> Result<Self::Stream, TtsError> {
        Ok(std::iter::once(Ok(vec![0.0])))
    }
}

/// A worker that starts and then can't load, so a test sees whether a load got as far as one.
#[cfg(windows)]
struct Started;

#[cfg(windows)]
impl Worker for Started {
    const NAME: &'static str = "started";

    fn start(_: PathBuf, _: Arc<Job>, _: Arc<Job>) -> Result<Self, SpawnFailure> {
        Ok(Self)
    }

    fn load(
        &self,
        _: PathBuf,
    ) -> impl Future<Output = Result<(u32, Generation), LoadEvent>> + Send {
        std::future::ready(Err(LoadEvent::Discarded))
    }

    fn ended(&self) -> watch::Receiver<Option<Generation>> {
        watch::channel(None).1
    }

    fn ending(&self) -> Ending {
        let rig = fixture::start::<GpuVoice>();
        rig.actor.abort();
        rig.handle.ending()
    }
}

/// A worker that loads, whose supervisor ends when the test says so.
#[cfg(windows)]
struct Lingers;

#[cfg(windows)]
static LINGERING: Mutex<Option<Ending>> = Mutex::new(None);

#[cfg(windows)]
impl Worker for Lingers {
    const NAME: &'static str = "lingers";

    fn start(_: PathBuf, _: Arc<Job>, _: Arc<Job>) -> Result<Self, SpawnFailure> {
        Ok(Self)
    }

    fn load(
        &self,
        _: PathBuf,
    ) -> impl Future<Output = Result<(u32, Generation), LoadEvent>> + Send {
        std::future::ready(Ok((24_000, Generation(0))))
    }

    fn ended(&self) -> watch::Receiver<Option<Generation>> {
        watch::channel(None).1
    }

    fn ending(&self) -> Ending {
        let mut ending = LINGERING.lock().expect("unpoisoned");
        ending.take().expect("one worker for each ending")
    }
}

/// A worker whose start fails, having left a process that wasn't seen to exit if `UNSEEN`.
#[cfg(windows)]
struct Refuses<const UNSEEN: bool>;

#[cfg(windows)]
impl<const UNSEEN: bool> Worker for Refuses<UNSEEN> {
    const NAME: &'static str = "refuses";

    fn start(_: PathBuf, _: Arc<Job>, _: Arc<Job>) -> Result<Self, SpawnFailure> {
        Err(if UNSEEN {
            SpawnFailure::ExitUnconfirmed
        } else {
            SpawnFailure::Failed(std::io::Error::other("refused"))
        })
    }

    fn load(
        &self,
        _: PathBuf,
    ) -> impl Future<Output = Result<(u32, Generation), LoadEvent>> + Send {
        std::future::ready(Err(LoadEvent::Discarded))
    }

    fn ended(&self) -> watch::Receiver<Option<Generation>> {
        unreachable!("it never starts")
    }

    fn ending(&self) -> Ending {
        unreachable!("it never starts")
    }
}

/// A removal asked for during the first load follows its report, so that report and the unload's
/// must both say whether the failed start's process was seen to exit.
#[cfg(windows)]
#[tokio::test]
async fn a_start_that_left_a_process_is_never_reported_gone() {
    async fn reported<const UNSEEN: bool>() -> [LoadEvent; 2] {
        let (reports, mut heard) = Reports::new();
        let jobs = Arc::new(Job::new().expect("a job"));
        let owner = Owner::<Refuses<UNSEEN>>::start(PathBuf::new(), jobs, reports, None);
        owner.load(PathBuf::new(), 7);
        owner.unload(7);
        let mut next = async || {
            let report = timeout(WAIT, heard.recv()).await.expect("an answer");
            report.expect("the owner runs").event
        };
        [next().await, next().await]
    }
    assert_eq!(
        reported::<false>().await,
        [LoadEvent::Failed, LoadEvent::Unloaded]
    );
    assert_eq!(
        reported::<true>().await,
        [LoadEvent::Unavailable, LoadEvent::Unavailable]
    );
}

/// An empty job doesn't show that Windows has closed the worker's files. Reported gone too early, a
/// removed voice can't be deleted.
#[cfg(windows)]
#[tokio::test]
async fn a_voice_is_gone_only_once_its_worker_was_seen_to_exit() {
    for event in [LoadEvent::Unloaded, LoadEvent::Unavailable] {
        let rig = fixture::start::<GpuVoice>();
        if event == LoadEvent::Unavailable {
            rig.handle.test_fatal();
        }
        *LINGERING.lock().expect("unpoisoned") = Some(rig.handle.ending());
        let (reports, mut heard) = Reports::new();
        let jobs = Arc::new(Job::new().expect("a job"));
        let owner = Owner::<Lingers>::start(PathBuf::new(), jobs, reports, None);
        owner.load(PathBuf::new(), 7);
        let loaded = timeout(WAIT, heard.recv()).await.expect("an answer");
        let event_of = |event| Some(LoadReport { ask: 7, event });
        assert_eq!(loaded, event_of(LoadEvent::Loaded));

        owner.unload(7);
        let early = timeout(Duration::from_millis(200), heard.recv()).await;
        assert!(early.is_err(), "reported before the exit: {early:?}");
        rig.actor.abort();
        let gone = timeout(WAIT, heard.recv()).await.expect("an answer");
        assert_eq!(gone, event_of(event));
    }
}

#[cfg(windows)]
#[tokio::test]
async fn a_load_starts_a_worker_only_if_the_card_has_room() {
    const NEED: u64 = (2 << 30) + (256 << 20);
    let full = Card::new(|| Some(NEED - 1));
    let room = Card::new(|| Some(NEED));
    let unread = Card::new(|| None);
    for (card, event) in [
        (Some(full), LoadEvent::NoRoom),
        (Some(room), LoadEvent::Discarded),
        (Some(unread), LoadEvent::Discarded),
        (None, LoadEvent::Discarded),
    ] {
        let (reports, mut heard) = Reports::new();
        let jobs = Arc::new(Job::new().expect("a job"));
        let owner = Owner::<Started>::start(PathBuf::new(), jobs, reports, card);
        owner.load(PathBuf::new(), 7);
        let report = timeout(WAIT, heard.recv()).await.expect("an answer");
        assert_eq!(report, Some(LoadReport { ask: 7, event }));
    }
}

/// Nothing waits for a read that hangs: there's no voice yet, so replies take the CPU, and the load
/// goes on in the end as if the card couldn't be read. The next load doesn't wait for it at all.
#[cfg(windows)]
#[tokio::test]
async fn a_card_that_never_answers_holds_up_only_its_load() {
    static RELEASE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let held = RELEASE.lock().await;
    let hangs = Card::new(|| {
        drop(RELEASE.blocking_lock());
        Some(0)
    });
    let (reports, mut heard) = Reports::new();
    let jobs = Arc::new(Job::new().expect("a job"));
    let owner = Owner::<Started>::start(PathBuf::new(), jobs, reports, Some(hangs));
    owner.load(PathBuf::new(), 7);
    assert!(owner.voice().ready().is_none());
    assert!(
        timeout(Duration::from_millis(50), heard.recv())
            .await
            .is_err()
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5)).await;
    tokio::time::resume();
    owner.load(PathBuf::new(), 8);
    let event = LoadEvent::Discarded;
    for ask in [7, 8] {
        let report = timeout(Duration::from_secs(4), heard.recv())
            .await
            .expect("an answer");
        assert_eq!(report, Some(LoadReport { ask, event }));
    }
    drop(held);
}

/// Loads and quiet voices share one read, so one that hangs leaves the other blocking threads free.
#[test]
fn a_read_that_hangs_holds_one_thread() {
    static RELEASE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    static READS: AtomicUsize = AtomicUsize::new(0);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(2)
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let held = RELEASE.lock().await;
        let load = Card::new(|| {
            READS.fetch_add(1, Ordering::Relaxed);
            drop(RELEASE.blocking_lock());
            Some(7)
        });
        let quiet = load.clone();
        tokio::time::pause();
        let (first, ()) = tokio::join!(timeout(Duration::from_secs(10), load.free()), async {
            while READS.load(Ordering::Relaxed) == 0 {
                tokio::task::yield_now().await;
            }
            tokio::time::advance(Duration::from_secs(6)).await;
            tokio::time::resume();
        });
        assert_eq!(first, Ok(None), "it hangs");
        for card in [&load, &quiet, &load] {
            let busy = timeout(Duration::from_secs(4), card.free()).await;
            assert_eq!(busy, Ok(None), "no second read waits");
        }
        assert_eq!(READS.load(Ordering::Relaxed), 1);
        let other = timeout(WAIT, tokio::task::spawn_blocking(|| 1)).await;
        assert_eq!(other.expect("a free thread").expect("it ran"), 1);
        drop(held);
        let again = timeout(WAIT, async {
            loop {
                if let Some(free) = quiet.free().await {
                    break free;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        assert_eq!(again.await, Ok(7), "the next read works again");
    });
}

#[test]
fn the_voice_fits_only_a_card_big_enough_to_load_it() {
    const NEED: u64 = (2 << 30) + (256 << 20);
    for (memory, fit) in [
        (Memory::Graphics(NEED), true),
        (Memory::Graphics(NEED - 1), false),
        (Memory::Unknown, false),
        (Memory::Unified(64 << 30), false),
    ] {
        assert_eq!(fits(memory), fit, "{memory:?}");
    }
}

#[test]
fn pressure_refusals_are_not_automatic_retries() {
    for error in [
        GpuVoiceError::NoRoom { free: 1, total: 2 },
        GpuVoiceError::Load(LoadFailure::Spilled),
        GpuVoiceError::Load(LoadFailure::OverBudget),
    ] {
        assert_eq!(refused(error), LoadEvent::Failed);
    }
}

/// A loaded voice on a card that can't be read.
pub(crate) fn resident(
    rig: &fixture::Rig<GpuVoice>,
    commands: &mpsc::UnboundedSender<Command>,
) -> Arc<Resident> {
    resident_on(rig, commands, None)
}

fn resident_on(
    rig: &fixture::Rig<GpuVoice>,
    commands: &mpsc::UnboundedSender<Command>,
    card: Option<Card>,
) -> Arc<Resident> {
    let voice = GpuVoiceHandle::fixture(rig);
    Arc::new(Resident {
        rate: 24_000,
        ask: 11,
        ended: voice.ended(),
        voice,
        loaded: Generation(0),
        admission: Mutex::default(),
        card,
        commands: commands.downgrade(),
    })
}

#[tokio::test]
async fn an_idle_generation_loss_routes_the_next_reply_to_cpu() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, mut events) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    track_loss(&ready);
    assert!(ready.usable());
    rig.handle
        .retirement()
        .request(Generation(0))
        .expect("worker retires");
    timeout(WAIT, rig.held())
        .await
        .expect("exit still unconfirmed");
    assert!(!ready.usable(), "readiness ends before exit confirmation");
    assert!(matches!(
        timeout(WAIT, events.recv())
            .await
            .expect("owner hears loss"),
        Some(Command::Stop(11, LoadEvent::Lost))
    ));
    let mut pump = pump().await;
    pump.speak(
        RunId(1),
        SegmentId(0),
        24_000,
        "Hello.".to_owned(),
        English,
        Some(ready),
    );
    pump.credit(RunId(1), 8);
    assert_eq!(
        timeout(WAIT, pump.next()).await.expect("CPU PCM"),
        (
            RunId(1),
            TtsEvent::Pcm {
                segment: 0,
                samples: vec![0]
            }
        )
    );
    rig.confirm.send(true).expect("confirm fixture exit");
    rig.actor.abort();
}

#[tokio::test]
async fn a_split_says_each_chunk_but_reports_one_segment() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, _) = mpsc::unbounded_channel();
    let mut pump = pump().await;
    let run = RunId(1);
    let head = format!("<{}x;", "é".repeat(473));
    pump.speak(
        run,
        SegmentId(0),
        24_000,
        format!("{head} 42!"),
        English,
        Some(resident(&rig, &commands)),
    );
    pump.credit(run, 8);
    for (seq, expected) in [(0, head.as_str()), (1, "forty-two!")] {
        let (id, request) = timeout(WAIT, rig.next()).await.expect("GPU chunk");
        assert!(
            matches!(request, VoiceRequest::Speak { seq: sent, text, .. }
            if sent == seq && text == expected)
        );
        rig.reply(
            id,
            &VoiceReply::Pcm {
                seq,
                pcm: vec![0, 8],
            },
        )
        .await;
        rig.reply(
            id,
            &VoiceReply::Done {
                seq,
                end: End::Spoken,
                low_memory: false,
            },
        )
        .await;
    }
    for _ in 0..2 {
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("chunk PCM"),
            (run, audio(0, 2048))
        );
    }
    assert_eq!(
        timeout(WAIT, pump.next()).await.expect("segment end"),
        (
            run,
            TtsEvent::Done {
                segment: 0,
                total: 2
            }
        )
    );
    rig.actor.abort();
}

async fn pump() -> Pump {
    let (reports, mut loaded) = Reports::new();
    let tts = TtsHandle::spawn_with(Handle::current(), reports, |_| Ok(Cpu)).expect("TTS starts");
    tts.load(PathBuf::new(), 1);
    assert_eq!(
        timeout(WAIT, loaded.recv())
            .await
            .expect("CPU loaded")
            .expect("load report")
            .event,
        LoadEvent::Loaded
    );
    let mut pump = Pump::new(tts);
    pump.set_opening(WAIT);
    pump
}

#[tokio::test]
async fn a_reply_keeps_its_voice_when_gpu_readiness_changes() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, mut events) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let mut pump = pump().await;

    for (run, segment, resident) in [
        (1, 0, None),
        (1, 1, Some(Arc::clone(&ready))),
        (2, 0, Some(Arc::clone(&ready))),
        (2, 1, Some(Arc::clone(&ready))),
        (2, 2, None),
        (3, 0, Some(Arc::clone(&ready))),
    ] {
        let (run, segment) = (RunId(run), SegmentId(segment));
        pump.speak(
            run,
            segment,
            24_000,
            "There are 42.".to_owned(),
            English,
            resident,
        );
        pump.credit(run, 8);
        if run == RunId(2) && segment.0 <= 1 {
            let (id, request) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
            assert!(
                matches!(request, VoiceRequest::Speak { seq, text, .. } if seq == u64::from(segment.0) && text == "There are forty-two.")
            );
            if segment == SegmentId(0) {
                rig.reply(
                    id,
                    &VoiceReply::Pcm {
                        seq: 0,
                        pcm: vec![0, 8],
                    },
                )
                .await;
                rig.reply(
                    id,
                    &VoiceReply::Done {
                        seq: 0,
                        end: End::Spoken,
                        low_memory: false,
                    },
                )
                .await;
            } else {
                rig.reply(id, &VoiceReply::Refused(SpeakFailure::Native))
                    .await;
                assert!(matches!(
                    timeout(WAIT, events.recv()).await.expect("worker loss"),
                    Some(Command::Stop(11, LoadEvent::Lost))
                ));
            }
        }
        let event = timeout(WAIT, pump.next()).await.expect("synthesis event");
        if run == RunId(2) && segment != SegmentId(0) {
            assert_eq!(
                event,
                (
                    run,
                    TtsEvent::Failed {
                        segment: segment.0,
                        error: TtsError::GpuVoice
                    }
                )
            );
        } else {
            assert_eq!(
                event,
                (
                    run,
                    TtsEvent::Pcm {
                        segment: segment.0,
                        samples: vec![if run == RunId(2) { 2048 } else { 0 }]
                    }
                )
            );
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("synthesis end"),
                (
                    run,
                    TtsEvent::Done {
                        segment: segment.0,
                        total: 1
                    }
                )
            );
        }
    }
    rig.actor.abort();
}

#[tokio::test]
async fn removing_a_voice_concerns_only_the_reply_that_needs_it() {
    let rig = fixture::start::<GpuVoice>();
    let (commands, _) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let mut pump = pump().await;
    let parts = [
        VoicePart::SpeechInput,
        VoicePart::SpokenReplies,
        VoicePart::SpokenRepliesGpu,
        VoicePart::SpokenRepliesMultilingual,
    ];
    assert_eq!(parts.map(|part| pump.needing(part)), [None; 4]);
    for (run, language, gpu, needs) in [
        (RunId(1), English, false, [false, true, false, false]),
        (RunId(2), English, true, [false, true, true, false]),
        (RunId(3), Spanish, false, [false, false, false, true]),
    ] {
        let gpu = gpu.then(|| Arc::clone(&ready));
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            "Hello.".to_owned(),
            language,
            gpu,
        );
        assert_eq!(
            parts.map(|part| pump.needing(part)),
            needs.map(|needs| needs.then_some(run))
        );
    }
    rig.actor.abort();
}

/// After Stop, and after a reply that finished, nothing but the voice's owner may hold it: its
/// container can't be deleted while anything does.
#[tokio::test]
async fn an_ended_reply_lets_go_of_its_gpu_voice() {
    for stopped in [true, false] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, _) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let mut pump = pump().await;
        let run = RunId(1);
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            "Hello.".to_owned(),
            English,
            Some(Arc::clone(&ready)),
        );
        let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
        pump.credit(run, 1);
        rig.reply(id, &tone(0, OPENING_SAMPLES)).await;
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("GPU PCM"),
            (run, toned(0, OPENING_SAMPLES))
        );
        let end = if stopped {
            pump.cancel(run);
            let (cancel, _) = timeout(WAIT, rig.next()).await.expect("GPU Cancel");
            rig.reply(cancel, &VoiceReply::Cancelled { found: true })
                .await;
            End::Cancelled
        } else {
            End::Spoken
        };
        rig.reply(
            id,
            &VoiceReply::Done {
                seq: 0,
                end,
                low_memory: false,
            },
        )
        .await;
        if !stopped {
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("segment end"),
                (
                    run,
                    TtsEvent::Done {
                        segment: 0,
                        total: 9_600
                    }
                )
            );
        }
        let held = Arc::downgrade(&ready);
        drop(ready);
        let released = timeout(Duration::from_secs(1), async {
            while held.strong_count() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert_eq!(released, Ok(()), "stopped: {stopped}");
        pump.speak(run, SegmentId(1), 24_000, "More.".to_owned(), English, None);
        pump.credit(run, 8);
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("segment end"),
            (
                run,
                TtsEvent::Failed {
                    segment: 1,
                    error: TtsError::GpuVoice
                }
            ),
            "the reply never changes to the CPU voice"
        );
        rig.actor.abort();
    }
}

#[tokio::test]
async fn abandoning_a_gpu_reply_cancels_its_native_speak() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, _) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let mut pump = pump().await;
    pump.speak(
        RunId(1),
        SegmentId(0),
        24_000,
        "Hello.".to_owned(),
        English,
        Some(Arc::clone(&ready)),
    );
    let (id, request) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
    assert!(matches!(request, VoiceRequest::Speak { seq: 0, .. }));
    pump.cancel(RunId(1));
    let (cancel, request) = timeout(WAIT, rig.next()).await.expect("GPU Cancel");
    assert!(matches!(request, VoiceRequest::Cancel { seq: 0 }));
    rig.reply(
        id,
        &VoiceReply::Done {
            seq: 0,
            end: End::Cancelled,
            low_memory: false,
        },
    )
    .await;
    rig.reply(cancel, &VoiceReply::Cancelled { found: true })
        .await;
    assert!(ready.usable());
    rig.actor.abort();
}

/// 0.4 s at the fixture's 24 kHz.
const OPENING_SAMPLES: usize = 9_600;

fn sound(seq: u64) -> VoiceReply {
    tone(seq, 1)
}

fn tone(seq: u64, samples: usize) -> VoiceReply {
    VoiceReply::Pcm {
        seq,
        pcm: [0, 8].repeat(samples),
    }
}

fn toned(segment: u32, samples: usize) -> TtsEvent {
    TtsEvent::Pcm {
        segment,
        samples: vec![2048; samples],
    }
}

fn done(seq: u64, end: End) -> VoiceReply {
    VoiceReply::Done {
        seq,
        end,
        low_memory: false,
    }
}

fn audio(segment: u32, sample: i16) -> TtsEvent {
    TtsEvent::Pcm {
        segment,
        samples: vec![sample],
    }
}

#[tokio::test]
async fn a_gpu_failure_before_any_sound_moves_the_whole_reply_to_the_cpu() {
    for (case, answer) in [
        ("refused", Some(VoiceReply::Refused(SpeakFailure::Native))),
        ("ended without a sound", Some(done(0, End::Spoken))),
        ("no answer", None),
        ("a sound, then a failure in its opening", None),
    ] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, mut events) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let mut pump = pump().await;
        let run = RunId(1);
        for segment in [0, 1] {
            pump.speak(
                run,
                SegmentId(segment),
                24_000,
                "Hello.".to_owned(),
                English,
                Some(Arc::clone(&ready)),
            );
            pump.credit(run, 1);
            if segment == 0 {
                let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
                if case.starts_with("a sound") {
                    rig.reply(id, &tone(0, OPENING_SAMPLES - 1)).await;
                    rig.reply(id, &VoiceReply::Refused(SpeakFailure::Native))
                        .await;
                } else if let Some(answer) = &answer {
                    rig.reply(id, answer).await;
                }
            }
            assert_eq!(
                timeout(2 * WAIT, pump.next()).await.expect("CPU PCM"),
                (run, audio(segment, 0)),
                "{case}"
            );
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("CPU end"),
                (run, TtsEvent::Done { segment, total: 1 }),
                "{case}"
            );
        }
        if case == "no answer" {
            assert!(ready.usable(), "{case}");
            assert!(events.is_empty(), "{case}");
        } else {
            assert!(!ready.usable(), "{case}");
            assert!(matches!(
                events.try_recv(),
                Ok(Command::Stop(11, LoadEvent::Lost))
            ));
        }
        rig.actor.abort();
    }
}

/// Phonon is loaded throughout, and would read the words in English.
#[tokio::test]
async fn a_gpu_failure_before_any_sound_leaves_other_languages_to_supertonic_never_phonon() {
    const RATE: u32 = 44_100;
    for installed in [true, false] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, _events) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let (cpu, mut asked, _owner, _stops) = supertonic::resident();
        let mut pump = pump().await;
        pump.set_supertonic(installed.then_some(&cpu));
        let run = RunId(1);
        for segment in [0, 1] {
            let gpu = Some(Arc::clone(&ready));
            pump.speak(
                run,
                SegmentId(segment),
                RATE,
                "Son 42.".into(),
                Spanish,
                gpu,
            );
            pump.credit(run, 1);
            if segment == 0 {
                let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
                rig.reply(id, &VoiceReply::Refused(SpeakFailure::Native))
                    .await;
            }
            if !installed {
                let error = TtsError::Language;
                assert_eq!(
                    timeout(WAIT, pump.next()).await.expect("segment end"),
                    (run, TtsEvent::Failed { segment, error })
                );
                continue;
            }
            let heard = async {
                let (request, answer) = asked.recv().await.expect("a Supertonic Speak");
                answer
                    .send(Ok((supertonic::spoken(RATE, 1), Generation(0))))
                    .ok();
                request
            };
            let (request, event) = timeout(WAIT, async { tokio::join!(heard, pump.next()) })
                .await
                .expect("Supertonic speaks");
            assert!(
                matches!(request, SpeechRequest::Speak { text, language: Spanish } if text == "Son cuarenta y dos.")
            );
            assert_eq!(event, (run, audio(segment, 2_048)));
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("segment end"),
                (run, TtsEvent::Done { segment, total: 1 })
            );
        }
        rig.actor.abort();
    }
}

#[tokio::test]
async fn a_failed_gpu_voice_leaves_the_next_one_its_whole_limit_for_a_first_sound() {
    const FAILS_AFTER: Duration = Duration::from_millis(50);
    const LIMIT: Duration = Duration::from_secs(5);
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, _events) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let (cpu, mut asked, _owner, _stops) = supertonic::resident();
    let mut pump = pump().await;
    pump.set_output(OutputMode::Conducted);
    pump.set_supertonic(Some(&cpu));
    let (run, segment) = (RunId(1), SegmentId(0));
    pump.speak(run, segment, 44_100, "Hola.".into(), Spanish, Some(ready));
    let first = pump.first_pcm_deadline().expect("the GPU's limit");
    let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
    tokio::time::sleep(FAILS_AFTER).await;
    let failed = tokio::time::Instant::now();
    rig.reply(id, &VoiceReply::Refused(SpeakFailure::Native))
        .await;
    let _unanswered = timeout(WAIT, async {
        tokio::select! {
            heard = pump.next() => panic!("nothing has spoken: {heard:?}"),
            request = asked.recv() => request.expect("a Supertonic Speak"),
        }
    })
    .await
    .expect("Supertonic is asked");
    let second = pump.first_pcm_deadline().expect("Supertonic's limit");
    assert!(second.at >= failed + LIMIT, "counted from the failure");
    assert!(second.at <= tokio::time::Instant::now() + LIMIT);
    tokio::time::pause();
    tokio::time::advance(first.at - tokio::time::Instant::now()).await;
    assert_eq!(pump.expire_first_pcm(first), None, "the GPU's limit is due");
    assert_eq!(pump.first_pcm_deadline(), Some(second));
    assert_eq!(
        pump.expire_first_pcm(second),
        None,
        "Supertonic's isn't yet"
    );
    tokio::time::advance(second.at - first.at).await;
    assert_eq!(pump.expire_first_pcm(second), Some((run, segment)));
    rig.actor.abort();
}

/// A reply's first sentence plays nothing until 0.4 s of it is made; the next one isn't held.
#[tokio::test]
async fn a_reply_opens_on_the_gpu_only_with_its_first_audio_made() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, _) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let mut pump = pump().await;
    let run = RunId(1);
    for (segment, first) in [(0, OPENING_SAMPLES - 1), (1, 1)] {
        pump.speak(
            run,
            SegmentId(segment),
            24_000,
            "Hello.".to_owned(),
            English,
            Some(Arc::clone(&ready)),
        );
        pump.credit(run, u64::MAX);
        let seq = u64::from(segment);
        let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
        rig.reply(id, &tone(seq, first)).await;
        if segment == 0 {
            let early = timeout(Duration::from_millis(100), pump.next()).await;
            assert!(early.is_err(), "one sample short: {early:?}");
            rig.reply(id, &tone(seq, 1)).await;
        }
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("GPU PCM"),
            (run, toned(segment, first))
        );
        if segment == 0 {
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("GPU PCM"),
                (run, toned(segment, 1))
            );
        }
        rig.reply(id, &done(seq, End::Spoken)).await;
        assert!(matches!(
            timeout(WAIT, pump.next()).await.expect("segment end"),
            (_, TtsEvent::Done { .. })
        ));
    }
    assert!(ready.usable());
    rig.actor.abort();
}

#[tokio::test]
async fn play_behind_a_pending_cancel_doesnt_cost_a_second_miss() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, mut events) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    track_loss(&ready);
    let mut pump = pump().await;
    pump.set_opening(Duration::ZERO);
    for seq in 0..2 {
        let run = RunId(seq + 1);
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            "Hello.".into(),
            English,
            Some(Arc::clone(&ready)),
        );
        pump.credit(run, 1);
        let (_, request) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
        assert!(matches!(request, VoiceRequest::Speak { seq: id, .. } if id == seq));
        let (_, cancel) = timeout(WAIT, rig.next()).await.expect("GPU Cancel");
        assert!(matches!(cancel, VoiceRequest::Cancel { seq: id } if id == seq));
        assert_eq!(
            timeout(WAIT, pump.next()).await.unwrap(),
            (run, audio(0, 0))
        );
        assert_eq!(
            timeout(WAIT, pump.next()).await.unwrap(),
            (
                run,
                TtsEvent::Done {
                    segment: 0,
                    total: 1
                }
            )
        );
    }
    assert!(ready.usable());
    assert!(events.is_empty());
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(matches!(
        timeout(WAIT, events.recv())
            .await
            .expect("the unanswered Cancel expires"),
        Some(Command::Stop(11, LoadEvent::Lost))
    ));
    assert!(!ready.usable());
    rig.confirm.send(true).unwrap();
    rig.actor.abort();
}

#[tokio::test]
async fn a_cancel_answered_during_an_opening_costs_no_second_miss_unless_the_gpu_spoke() {
    for partial in [false, true] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, _events) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let mut pump = pump().await;
        let speech = ready.speak(English, "First.".into()).unwrap();
        let (first, _) = rig.next().await;
        drop(speech);
        ready.missed_opening();
        let (cancel, request) = rig.next().await;
        assert!(matches!(request, VoiceRequest::Cancel { seq: 0 }));

        let run = RunId(2);
        tokio::time::pause();
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            "Second.".into(),
            English,
            Some(Arc::clone(&ready)),
        );
        pump.credit(run, 1);
        let (second, _) = rig.next().await;
        tokio::time::advance(WAIT.checked_sub(OPENING).unwrap()).await;
        rig.reply(first, &done(0, End::Cancelled)).await;
        rig.reply(cancel, &VoiceReply::Cancelled { found: true })
            .await;
        if partial {
            rig.reply(second, &sound(1)).await;
        }
        tokio::time::resume();
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("CPU fallback"),
            (run, audio(0, 0))
        );
        assert_eq!(ready.usable(), !partial, "partial opening: {partial}");
        rig.actor.abort();
    }
}

#[tokio::test]
async fn a_working_voice_survives_an_isolated_slow_opening_but_not_two_in_a_row() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, mut events) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let mut pump = pump().await;
    for (seq, slow) in (0..).zip([false, true, false, true, true]) {
        timeout(WAIT, async {
            while ready.admission().pending_cancels != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("each opening starts clear of the previous Cancel");
        let run = RunId(seq + 1);
        pump.set_opening(if slow { OPENING } else { WAIT });
        if slow {
            tokio::time::pause();
        }
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            "Hello.".into(),
            English,
            Some(Arc::clone(&ready)),
        );
        pump.credit(run, 1);
        let (id, request) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
        assert!(matches!(request, VoiceRequest::Speak { seq: actual, .. } if actual == seq));
        if slow {
            tokio::time::advance(OPENING).await;
            tokio::time::resume();
            let (cancel, _) = timeout(WAIT, rig.next()).await.expect("GPU Cancel");
            rig.reply(id, &done(seq, End::Cancelled)).await;
            rig.reply(cancel, &VoiceReply::Cancelled { found: true })
                .await;
        } else {
            rig.reply(id, &sound(seq)).await;
            rig.reply(id, &done(seq, End::Spoken)).await;
        }
        let sample = if slow { 0 } else { 2048 };
        assert_eq!(
            timeout(WAIT, pump.next()).await.unwrap(),
            (run, audio(0, sample))
        );
        assert_eq!(
            timeout(WAIT, pump.next()).await.unwrap(),
            (
                run,
                TtsEvent::Done {
                    segment: 0,
                    total: 1
                }
            )
        );
        assert_eq!(ready.usable(), seq != 4, "opening {seq}");
    }
    assert!(matches!(
        events.try_recv(),
        Ok(Command::Stop(11, LoadEvent::Lost))
    ));
    rig.actor.abort();
}

/// A GPU voice that makes audio slower than it plays gives the reply to the CPU, which says the
/// whole sentence: nothing the GPU made is heard. Even an opening or short sentence ready late
/// before anyone looked counts as a miss, but the worker remains available for the next reply.
#[tokio::test]
async fn a_gpu_voice_that_falls_behind_is_never_heard() {
    for (case, late, samples, ends) in [
        ("one sample short", false, OPENING_SAMPLES - 1, false),
        ("a whole opening, late", true, OPENING_SAMPLES, false),
        ("a short sentence, late", true, 1, true),
    ] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, events) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let mut pump = pump().await;
        pump.set_opening(OPENING);
        let run = RunId(1);
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            "Hello.".to_owned(),
            English,
            Some(Arc::clone(&ready)),
        );
        pump.credit(run, u64::MAX);
        let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
        if late {
            // This thread drives the timers, so the deadline passes without waking the voice.
            std::thread::sleep(OPENING + Duration::from_millis(50));
        }
        rig.reply(id, &tone(0, samples)).await;
        if ends {
            rig.reply(id, &done(0, End::Spoken)).await;
        }
        let asked = std::time::Instant::now();
        for expected in [
            audio(0, 0),
            TtsEvent::Done {
                segment: 0,
                total: 1,
            },
        ] {
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("the CPU speaks"),
                (run, expected),
                "{case}"
            );
        }
        assert!(
            asked.elapsed() < Duration::from_secs(2),
            "{case}: well before the 3 s a voice already heard may take: {:?}",
            asked.elapsed()
        );
        assert!(ready.usable(), "{case}");
        assert!(events.is_empty(), "{case}");
        rig.actor.abort();
    }
}

/// Each case is the whole card's free memory, whether the worker was at its own budget at the end of
/// each Speak, and how the voice then unloads. The worker's word counts only if the card can't be
/// read.
#[tokio::test]
async fn a_voice_short_of_memory_unloads_once_its_reply_goes_quiet() {
    const FLOOR: u64 = 256 << 20;
    static READS: AtomicUsize = AtomicUsize::new(0);
    let short = Card::new(|| {
        READS.fetch_add(1, Ordering::Relaxed);
        Some(FLOOR - 1)
    });
    let enough = Card::new(|| Some(FLOOR));
    let unread = Card::new(|| None);
    for (card, readings, unloads) in [
        (Some(&short), &[false][..], Some(LoadEvent::NoRoom)),
        (Some(&short), &[false, false][..], Some(LoadEvent::NoRoom)),
        (Some(&enough), &[false][..], None),
        (Some(&enough), &[true][..], None),
        (Some(&unread), &[true][..], Some(LoadEvent::Failed)),
        (Some(&unread), &[false][..], None),
        (None, &[true][..], Some(LoadEvent::Failed)),
        (None, &[false][..], None),
        (None, &[true, false][..], None),
    ] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, mut events) = mpsc::unbounded_channel();
        let ready = resident_on(&rig, &commands, card.cloned());
        let mut pump = pump().await;
        let run = RunId(1);
        for (segment, &low_memory) in (0..).zip(readings) {
            pump.speak(
                run,
                SegmentId(segment),
                24_000,
                "Hello.".to_owned(),
                English,
                Some(Arc::clone(&ready)),
            );
            pump.credit(run, 1);
            let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
            let seq = u64::from(segment);
            rig.reply(id, &sound(seq)).await;
            rig.reply(
                id,
                &VoiceReply::Done {
                    seq,
                    end: End::Spoken,
                    low_memory,
                },
            )
            .await;
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("GPU PCM"),
                (run, audio(segment, 2048))
            );
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("segment end"),
                (run, TtsEvent::Done { segment, total: 1 })
            );
        }
        assert!(ready.usable(), "the reply can go on");
        tokio::time::pause();
        let told = timeout(2 * GIVE_WAY_AFTER, events.recv()).await;
        tokio::time::resume();
        let told = told.ok().flatten().map(|command| match command {
            Command::Stop(11, event) => event,
            _ => panic!("only its own voice is stopped"),
        });
        assert_eq!(told, unloads, "{readings:?}");
        assert_eq!(ready.usable(), unloads.is_none(), "{readings:?}");
        rig.actor.abort();
    }
    assert_eq!(READS.load(Ordering::Relaxed), 2, "one read a quiet voice");
}

/// A Stop ends a Speak without its `Done`, and the voice still leaves a full card, but only once the
/// worker has said the Speak is over.
#[tokio::test]
async fn a_stopped_voice_gives_way_to_a_full_card() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, mut events) = mpsc::unbounded_channel();
    let ready = resident_on(&rig, &commands, Some(Card::new(|| Some(0))));
    let mut pump = pump().await;
    let text = "Hello.".to_owned();
    let voice = Some(Arc::clone(&ready));
    pump.speak(RunId(1), SegmentId(0), 24_000, text, English, voice);
    timeout(WAIT, rig.next()).await.expect("GPU Speak");
    pump.cancel(RunId(1));
    let (cancel, request) = timeout(WAIT, rig.next()).await.expect("GPU Cancel");
    assert!(matches!(request, VoiceRequest::Cancel { seq: 0 }));

    tokio::time::pause();
    let early = timeout(2 * GIVE_WAY_AFTER, events.recv()).await;
    assert!(early.is_err(), "the Speak may still be running");
    let found = VoiceReply::Cancelled { found: true };
    rig.reply(cancel, &found).await;
    let told = timeout(2 * GIVE_WAY_AFTER, events.recv()).await;
    tokio::time::resume();
    assert!(matches!(
        told,
        Ok(Some(Command::Stop(11, LoadEvent::NoRoom)))
    ));
    assert!(!ready.usable());
    rig.actor.abort();
}

/// Only the first PCM is timed tightly: a later gap is waited out, and a failure after it ends the
/// segment instead of speaking it again.
#[tokio::test]
async fn a_gpu_failure_after_sound_ends_the_segment() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, _) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let mut pump = pump().await;
    let run = RunId(1);
    pump.speak(
        run,
        SegmentId(0),
        24_000,
        "Hello.".to_owned(),
        English,
        Some(Arc::clone(&ready)),
    );
    pump.credit(run, u64::MAX);
    let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
    for samples in [OPENING_SAMPLES, 1] {
        rig.reply(id, &tone(0, samples)).await;
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("GPU PCM"),
            (run, toned(0, samples))
        );
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::time::resume();
        assert!(
            timeout(Duration::from_millis(100), pump.next())
                .await
                .is_err(),
            "a gap after sound is waited out"
        );
    }
    rig.reply(id, &VoiceReply::Refused(SpeakFailure::Native))
        .await;
    assert_eq!(
        timeout(WAIT, pump.next()).await.expect("segment end"),
        (
            run,
            TtsEvent::Failed {
                segment: 0,
                error: TtsError::GpuVoice
            }
        )
    );
    rig.actor.abort();
}

#[tokio::test]
async fn a_failed_or_retired_gpu_never_releases_private_samples_or_reopens_on_cpu() {
    for retire in [true, false] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, _) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let mut pump = pump().await;
        pump.set_output(OutputMode::Conducted);
        let run = RunId(1);
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            "Hello.".into(),
            English,
            Some(Arc::clone(&ready)),
        );
        pump.credit(run, u64::MAX);
        let (first, _) = timeout(WAIT, rig.next()).await.unwrap();
        rig.reply(first, &tone(0, OPENING_SAMPLES)).await;
        rig.reply(first, &done(0, End::Spoken)).await;
        assert_eq!(
            timeout(WAIT, pump.next()).await.unwrap(),
            (run, toned(0, OPENING_SAMPLES))
        );
        assert!(matches!(
            timeout(WAIT, pump.next()).await.unwrap().1,
            TtsEvent::Done { .. }
        ));
        let key = SpeechDispatch {
            run,
            output: OutputGeneration(1),
            segment: SegmentId(1),
        };
        pump.prepare(key, 24_000, "Next.".into());
        let (second, request) = timeout(WAIT, rig.next()).await.unwrap();
        assert!(matches!(request, VoiceRequest::Speak { seq: 1, .. }));
        rig.reply(second, &tone(1, 2)).await;
        if retire {
            rig.reply(second, &done(1, End::Spoken)).await;
            timeout(WAIT, async {
                while pump.first_pcm_deadline().is_some() {
                    assert!(
                        timeout(Duration::from_millis(10), pump.next())
                            .await
                            .is_err()
                    );
                }
            })
            .await
            .unwrap();
            ready.lost();
        } else {
            rig.reply(second, &VoiceReply::Refused(SpeakFailure::Native))
                .await;
            timeout(WAIT, async {
                while ready.usable() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        pump.release(key);
        assert_eq!(
            timeout(WAIT, pump.next()).await.unwrap(),
            (
                run,
                TtsEvent::Failed {
                    segment: 1,
                    error: TtsError::GpuVoice
                }
            )
        );
        rig.actor.abort();
    }
}

/// Once the reply was heard on the GPU, any failure of that voice ends the reply's speech.
#[tokio::test]
async fn no_sentence_is_spoken_after_a_gpu_failure_in_a_heard_reply() {
    for (case, answer) in [
        ("refused", VoiceReply::Refused(SpeakFailure::Native)),
        ("capped", done(0, End::Capped)),
    ] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, mut events) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let mut pump = pump().await;
        let (mut reply, effects) = speaking("One is here.\n\nTwo is here.\n\nThree is here.\n\n");
        let mut speaks = spoken(effects);
        assert_eq!(speaks.len(), 1, "{case}: one sentence at a time");
        let (run, segment, rate, text) = speaks.remove(0);
        pump.speak(run, segment, rate, text, English, Some(Arc::clone(&ready)));
        pump.credit(run, 8);
        let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
        rig.reply(id, &tone(0, OPENING_SAMPLES)).await;
        rig.reply(id, &answer).await;
        for expected in [
            toned(0, OPENING_SAMPLES),
            TtsEvent::Failed {
                segment: 0,
                error: TtsError::GpuVoice,
            },
        ] {
            let (run, event) = timeout(WAIT, pump.next()).await.expect("speech event");
            assert_eq!(event, expected, "{case}");
            let effects = reply.handle(tts_input(run, event)).expect("current run");
            assert_eq!(spoken(effects), [], "{case}");
        }
        assert!(!ready.usable(), "{case}");
        assert!(
            matches!(events.try_recv(), Ok(Command::Stop(11, LoadEvent::Lost))),
            "{case}"
        );
        rig.actor.abort();
    }
}

fn spoken(effects: Vec<Effect>) -> Vec<(RunId, SegmentId, u32, String)> {
    effects
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Speak {
                run,
                segment,
                rate,
                text,
                ..
            } => Some((run, segment, rate, text.into_string())),
            _ => None,
        })
        .collect()
}

/// A chunk with words has to sound, even after one that did; one without words may be silent.
#[tokio::test]
async fn a_silent_end_fails_only_a_chunk_with_words() {
    let run = RunId(1);
    let long = format!("<{}x; 42!", "é".repeat(473));
    for (text, chunks, ends) in [
        (
            long.as_str(),
            2,
            TtsEvent::Failed {
                segment: 0,
                error: TtsError::GpuVoice,
            },
        ),
        (
            "…",
            1,
            TtsEvent::Done {
                segment: 0,
                total: 0,
            },
        ),
    ] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, _) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
        let mut pump = pump().await;
        pump.speak(
            run,
            SegmentId(0),
            24_000,
            text.to_owned(),
            English,
            Some(Arc::clone(&ready)),
        );
        pump.credit(run, 8);
        for seq in 0..chunks {
            let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU chunk");
            if seq + 1 < chunks {
                rig.reply(id, &tone(seq, OPENING_SAMPLES)).await;
                assert_eq!(
                    timeout(WAIT, pump.next()).await.expect("GPU PCM"),
                    (run, toned(0, OPENING_SAMPLES))
                );
            }
            rig.reply(id, &done(seq, End::Spoken)).await;
        }
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("segment end"),
            (run, ends.clone())
        );
        assert_eq!(ready.usable(), matches!(ends, TtsEvent::Done { .. }));
        rig.actor.abort();
    }
}

/// At the idle deadline either the Speak or the unload wins, and the loser changes nothing.
#[tokio::test]
async fn a_speak_and_an_unload_never_both_win() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, mut events) = mpsc::unbounded_channel();

    let ready = resident(&rig, &commands);
    let speech = ready
        .speak(English, "First.".to_owned())
        .expect("the Speak wins");
    ready.give_way(0, LoadEvent::NoRoom);
    assert!(ready.usable(), "the Speak that won keeps its voice");
    assert!(events.try_recv().is_err());
    let (_, request) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
    assert!(matches!(request, VoiceRequest::Speak { seq: 0, .. }));

    ready.give_way(1, LoadEvent::NoRoom);
    assert!(matches!(
        events.try_recv(),
        Ok(Command::Stop(11, LoadEvent::NoRoom))
    ));
    assert_eq!(
        ready.speak(English, "Second.".to_owned()).err(),
        Some(GpuVoiceError::WorkerLost)
    );

    let ready = resident(&rig, &commands);
    let (shown, _) = watch::channel(Some(Arc::clone(&ready)));
    retire(&shown, 11);
    assert_eq!(
        ready.speak(English, "Third.".to_owned()).err(),
        Some(GpuVoiceError::WorkerLost)
    );
    drop(speech);
    let (_, request) = timeout(WAIT, rig.next()).await.expect("GPU Cancel");
    assert!(
        matches!(request, VoiceRequest::Cancel { seq: 0 }),
        "no refused Speak reached the worker"
    );
    rig.actor.abort();
}

/// The run's first segment sets its language. A GPU voice gets it with every request, and the CPU
/// voice, which speaks only English, refuses any other.
#[tokio::test]
async fn a_run_speaks_the_language_it_started_with() {
    let mut rig = fixture::start::<GpuVoice>();
    let (commands, _) = mpsc::unbounded_channel();
    let ready = resident(&rig, &commands);
    let mut pump = pump().await;
    let run = RunId(1);
    for (segment, asked) in [(0, SpokenLanguage::Spanish), (1, SpokenLanguage::French)] {
        pump.speak(
            run,
            SegmentId(segment),
            24_000,
            "Son 42.".to_owned(),
            asked,
            Some(Arc::clone(&ready)),
        );
        let (id, request) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
        assert!(matches!(
            request,
            VoiceRequest::Speak { lang: SpokenLanguage::Spanish, text, .. }
                if text == "Son cuarenta y dos."
        ));
        let seq = u64::from(segment);
        pump.credit(run, 1);
        rig.reply(id, &sound(seq)).await;
        rig.reply(id, &done(seq, End::Spoken)).await;
        for expected in [audio(segment, 2048), TtsEvent::Done { segment, total: 1 }] {
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("speech event"),
                (run, expected)
            );
        }
    }
    let (mut reply, effects) = speaking("Son 42.\n\nSon 43.\n\n");
    let (run, segment, rate, text) = spoken(effects).remove(0);
    pump.speak(run, segment, rate, text, SpokenLanguage::Spanish, None);
    let (run, event) = timeout(WAIT, pump.next()).await.expect("segment end");
    assert_eq!(
        event,
        TtsEvent::Failed {
            segment: 0,
            error: TtsError::Language
        }
    );
    let effects = reply.handle(tts_input(run, event)).expect("current run");
    assert_eq!(spoken(effects), [], "the rest of the reply stays text");
    rig.actor.abort();
}
