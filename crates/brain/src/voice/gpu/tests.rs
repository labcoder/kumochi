use std::time::Duration;

use kumochi_protocol::message::{
    RunId, SegmentId,
    SpokenLanguage::{self, English},
};
use tokio::runtime::Handle;
use tokio::time::timeout;

use super::*;
use crate::platform::voice_wire::{SpeakFailure, VoiceReply, VoiceRequest};
use crate::supervise::fixture;
use crate::voice::pump::Pump;
use crate::voice::tts::{Engine, TtsError, TtsEvent, TtsHandle};
use crate::voice_gpu::{End, supervisor::GpuVoice};

const WAIT: Duration = Duration::from_secs(5);

struct Cpu;

impl Engine for Cpu {
    type Stream = std::iter::Once<Result<Vec<f32>, TtsError>>;

    fn stream(&self, _: &str) -> Result<Self::Stream, TtsError> {
        Ok(std::iter::once(Ok(vec![0.0])))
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

fn resident(
    rig: &fixture::Rig<GpuVoice>,
    commands: &mpsc::UnboundedSender<Command>,
) -> Arc<Resident> {
    let voice = GpuVoiceHandle::fixture(rig);
    Arc::new(Resident {
        rate: 24_000,
        ask: 11,
        ended: voice.ended(),
        voice,
        loaded: Generation(0),
        retired: AtomicBool::new(false),
        seq: AtomicU64::new(0),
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
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("chunk PCM"),
            (
                run,
                TtsEvent::Pcm {
                    segment: 0,
                    samples: vec![2048]
                }
            )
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
    Pump::new(tts)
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
                        error: TtsError::Synthesis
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
        rig.reply(
            id,
            &VoiceReply::Pcm {
                seq: 0,
                pcm: vec![0, 8],
            },
        )
        .await;
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("GPU PCM"),
            (run, audio(0, 2048))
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
                        total: 1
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
                    error: TtsError::Synthesis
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

fn audio(segment: u32, sample: i16) -> TtsEvent {
    TtsEvent::Pcm {
        segment,
        samples: vec![sample],
    }
}

#[tokio::test]
async fn a_gpu_failure_before_any_sound_moves_the_whole_reply_to_the_cpu() {
    for silent in [false, true] {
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
                if !silent {
                    rig.reply(id, &VoiceReply::Refused(SpeakFailure::Native))
                        .await;
                }
            }
            assert_eq!(
                timeout(2 * WAIT, pump.next()).await.expect("CPU PCM"),
                (run, audio(segment, 0)),
                "silent: {silent}"
            );
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("CPU end"),
                (run, TtsEvent::Done { segment, total: 1 }),
                "silent: {silent}"
            );
        }
        assert!(!ready.usable(), "silent: {silent}");
        assert!(matches!(
            events.try_recv(),
            Ok(Command::Stop(11, LoadEvent::Lost))
        ));
        rig.actor.abort();
    }
}

/// Each case is the memory reading at the end of each Speak, and whether the voice then unloads.
#[tokio::test]
async fn a_voice_short_of_memory_unloads_once_its_reply_goes_quiet() {
    for (readings, unloads) in [
        (&[true][..], true),
        (&[false][..], false),
        (&[true, false][..], false),
    ] {
        let mut rig = fixture::start::<GpuVoice>();
        let (commands, mut events) = mpsc::unbounded_channel();
        let ready = resident(&rig, &commands);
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
            let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
            rig.reply(
                id,
                &VoiceReply::Done {
                    seq: u64::from(segment),
                    end: End::Spoken,
                    low_memory,
                },
            )
            .await;
            assert_eq!(
                timeout(WAIT, pump.next()).await.expect("segment end"),
                (run, TtsEvent::Done { segment, total: 0 })
            );
        }
        assert!(ready.usable(), "the reply can go on");
        tokio::time::pause();
        let told = timeout(2 * GIVE_WAY_AFTER, events.recv()).await;
        tokio::time::resume();
        assert_eq!(
            matches!(told, Ok(Some(Command::Stop(11, LoadEvent::Failed)))),
            unloads,
            "{readings:?}"
        );
        assert_eq!(told.is_err(), !unloads, "{readings:?}");
        assert_eq!(ready.usable(), !unloads, "{readings:?}");
        rig.actor.abort();
    }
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
    pump.credit(run, 8);
    let (id, _) = timeout(WAIT, rig.next()).await.expect("GPU Speak");
    for _ in 0..2 {
        rig.reply(
            id,
            &VoiceReply::Pcm {
                seq: 0,
                pcm: vec![0, 8],
            },
        )
        .await;
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("GPU PCM"),
            (run, audio(0, 2048))
        );
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::time::resume();
    }
    rig.reply(id, &VoiceReply::Refused(SpeakFailure::Native))
        .await;
    assert_eq!(
        timeout(WAIT, pump.next()).await.expect("segment end"),
        (
            run,
            TtsEvent::Failed {
                segment: 0,
                error: TtsError::Synthesis
            }
        )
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
        rig.reply(
            id,
            &VoiceReply::Done {
                seq: u64::from(segment),
                end: End::Spoken,
                low_memory: false,
            },
        )
        .await;
        assert_eq!(
            timeout(WAIT, pump.next()).await.expect("segment end"),
            (run, TtsEvent::Done { segment, total: 0 })
        );
    }
    pump.speak(
        RunId(2),
        SegmentId(0),
        24_000,
        "Son 42.".to_owned(),
        SpokenLanguage::Spanish,
        None,
    );
    assert_eq!(
        timeout(WAIT, pump.next()).await.expect("segment end"),
        (
            RunId(2),
            TtsEvent::Failed {
                segment: 0,
                error: TtsError::Language
            }
        )
    );
    rig.actor.abort();
}
