use std::time::Duration;

use kumochi_protocol::voice::VoicePart::SpeechInput;
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::supervise::WorkerLost;
use crate::voice::installer::{Durable, Effect, Folder, Installer, RemoveAnswer};
use crate::voice::stt::SttHandle;
use crate::voice::{LoadEvent, LoadReport, Reports};

#[path = "ownership_tests.rs"]
mod ownership;

#[tokio::test]
async fn a_fixed_handle_rejects_the_other_first_load_and_never_sends_paths() {
    use SpeechUse::{Input, Voice};

    tokio::time::timeout(Duration::from_secs(5), async {
        for purpose in [Input, Voice] {
            let (mut speech, mut requests) = SpeechHandle::detached();
            speech.fixed = Some(purpose);
            let input = || speech.load("natives".into(), "models".into());
            let voice = || speech.load_voice("natives".into(), "models".into());
            let run = async {
                let (send, _dispatched) = watch::channel(Dispatch::Pending);
                match purpose {
                    Input => {
                        assert_eq!(voice().await, Err(SpeechError::Input));
                        speech
                            .load_tracked("natives".into(), "models".into(), send)
                            .await
                    }
                    Voice => {
                        assert_eq!(input().await, Err(SpeechError::Input));
                        assert_eq!(
                            speech
                                .load_tracked("natives".into(), "models".into(), send)
                                .await,
                            Err(SpeechError::Input)
                        );
                        voice().await
                    }
                }
            };
            let answer = async {
                let (request, answer) = requests.recv().await.unwrap();
                let ((Input, SpeechRequest::Load { natives, models })
                | (Voice, SpeechRequest::LoadVoice { natives, models })) = (purpose, request)
                else {
                    panic!("wrong load reached the worker");
                };
                assert_eq!((natives, models), (PathBuf::new(), PathBuf::new()));
                answer
                    .send(Ok((SpeechReply::Loaded, Generation(0))))
                    .unwrap();
            };
            let (result, ()) = tokio::join!(run, answer);
            assert_eq!(result, Ok(Generation(0)));
        }
    })
    .await
    .expect("the matching request and only that request");
}

struct End(broadcast::Sender<Exit>);

impl Drop for End {
    fn drop(&mut self) {
        self.0
            .send(Exit {
                generation: Generation(0),
                confirmed: false,
            })
            .ok();
    }
}

async fn next<T>(requests: &mut tokio::sync::mpsc::Receiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .expect("request progress")
        .expect("request")
}

async fn report(reports: &mut UnboundedReceiver<LoadReport>) -> LoadReport {
    tokio::time::timeout(Duration::from_secs(5), reports.recv())
        .await
        .expect("owner progress")
        .expect("owner report")
}

async fn held(reports: &mut UnboundedReceiver<LoadReport>) {
    assert_eq!(
        tokio::time::timeout(Duration::from_millis(100), reports.recv())
            .await
            .map_err(|_| ()),
        Err(()),
        "no terminal owner report before release"
    );
}

#[tokio::test]
async fn a_failed_load_request_cannot_delete_or_reinstall_until_its_worker_exit_is_confirmed() {
    let (inner, mut requests) = supervise::detached::<Speech>();
    let exits = inner.test_exits();
    let _end = End(exits.clone());
    let speech = SpeechHandle {
        fixed: None,
        inner,
        deadlines: DEADLINES,
    };
    let (reports, mut observed) = Reports::new();
    let owner = SttHandle::spawn(
        tokio::runtime::Handle::current(),
        speech,
        PathBuf::from("natives"),
        reports,
    )
    .expect("owner starts");
    let (mut installer, effects) = Installer::start(
        [
            Durable::Installed,
            Durable::Absent,
            Durable::Absent,
            Durable::Absent,
        ],
        [true; 4].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(
        effects,
        [Effect::Load {
            part: SpeechInput,
            ask: 1
        }]
    );
    owner.load(PathBuf::from("models"), 1);
    let (request, answer) = next(&mut requests).await;
    assert!(matches!(request, SpeechRequest::Load { .. }));
    assert_eq!(
        installer.remove(SpeechInput, Folder::Present),
        (RemoveAnswer::Intent { token: 5 }, Vec::new())
    );
    assert_eq!(
        installer.intended(SpeechInput, 5, Ok(())),
        [Effect::Unload {
            part: SpeechInput,
            ask: 1
        }]
    );
    owner.unload(1);
    answer
        .send(Err(WorkerLost::Lost))
        .expect("load request fails");
    held(&mut observed).await;
    assert_eq!(installer.install(SpeechInput), []);
    exits
        .send(Exit {
            generation: Generation(1),
            confirmed: true,
        })
        .expect("subscribed before load");
    held(&mut observed).await;
    exits
        .send(Exit {
            generation: Generation(0),
            confirmed: true,
        })
        .expect("matching worker exits");
    let lost = report(&mut observed).await;
    assert_eq!(
        lost,
        LoadReport {
            ask: 1,
            event: LoadEvent::Lost
        }
    );
    assert_eq!(
        installer.reported(SpeechInput, lost),
        [Effect::Delete {
            part: SpeechInput,
            token: 5
        }]
    );
    assert_eq!(installer.reported(SpeechInput, lost), []);
}

#[tokio::test]
async fn a_speak_answers_its_pcm_and_refuses_bad_text_and_bad_audio() {
    let (inner, mut requests) = supervise::detached::<Speech>();
    let speech = SpeechHandle {
        fixed: None,
        inner,
        deadlines: DEADLINES,
    };
    let longest = MAX_SPOKEN_BYTES;
    for (reply, want) in [
        (
            SpeechReply::Spoken {
                rate: 44_100,
                pcm: vec![1, 0, 0xff, 0xff],
            },
            Ok((44_100, vec![1, -1])),
        ),
        (
            SpeechReply::Spoken {
                rate: 48_000,
                pcm: vec![0; longest],
            },
            Ok((48_000, vec![0; longest / 2])),
        ),
        (
            SpeechReply::Spoken {
                rate: 8_000,
                pcm: vec![0; 8_000 * 30 * 2],
            },
            Ok((8_000, vec![0; 8_000 * 30])),
        ),
        (
            SpeechReply::Spoken {
                rate: 8_000,
                pcm: vec![0; (8_000 * 30 + 1) * 2],
            },
            Err(SpeechError::Native(NativeError::Synthesis)),
        ),
        (
            SpeechReply::Spoken {
                rate: 48_001,
                pcm: vec![0; 2],
            },
            Err(SpeechError::Native(NativeError::Synthesis)),
        ),
        (
            SpeechReply::Spoken {
                rate: 44_100,
                pcm: Vec::new(),
            },
            Err(SpeechError::Native(NativeError::Synthesis)),
        ),
        (
            SpeechReply::Spoken {
                rate: 44_100,
                pcm: vec![1, 0, 0xff],
            },
            Err(SpeechError::Native(NativeError::Synthesis)),
        ),
        (
            SpeechReply::Spoken {
                rate: 0,
                pcm: vec![1, 0],
            },
            Err(SpeechError::Native(NativeError::Synthesis)),
        ),
        (SpeechReply::NotLoaded, Err(SpeechError::NotLoaded)),
        (SpeechReply::Loaded, Err(SpeechError::WorkerLost)),
    ] {
        let answered = async {
            let (request, answer) = next(&mut requests).await;
            let SpeechRequest::Speak { text, language } = request else {
                panic!("a Speak");
            };
            assert_eq!((&*text, language), ("Olá.", SpokenLanguage::French));
            answer.send(Ok((reply, Generation(0)))).expect("answered");
        };
        let (spoken, ()) = tokio::join!(
            speech.speak("Olá.".to_owned(), SpokenLanguage::French),
            answered
        );
        assert_eq!(spoken, want);
    }
    assert_eq!(
        speech.speak(" ".to_owned(), SpokenLanguage::French).await,
        Err(SpeechError::Native(NativeError::Input))
    );
    assert!(requests.try_recv().is_err(), "bad text is never sent");
}

/// A supervisor made fatal without a new exit, as when an idle worker's exit goes unconfirmed or a
/// replacement's threads don't start, refuses each later load before dispatch: speech input
/// reports itself unavailable, not lost.
#[tokio::test]
async fn a_load_refused_by_a_fatal_supervisor_reports_speech_input_unavailable() {
    let (inner, _requests) = supervise::detached::<Speech>();
    inner.test_fatal();
    let speech = SpeechHandle {
        fixed: None,
        inner,
        deadlines: DEADLINES,
    };
    let (reports, mut observed) = Reports::new();
    let owner = SttHandle::spawn(
        tokio::runtime::Handle::current(),
        speech,
        PathBuf::from("natives"),
        reports,
    )
    .expect("owner starts");
    owner.load(PathBuf::from("models"), 1);
    assert_eq!(
        report(&mut observed).await,
        LoadReport {
            ask: 1,
            event: LoadEvent::Unavailable
        }
    );
}

#[tokio::test]
async fn an_unload_reply_from_another_generation_does_not_release_the_loaded_model() {
    let (inner, mut requests) = supervise::detached::<Speech>();
    let exits = inner.test_exits();
    let _end = End(exits.clone());
    let speech = SpeechHandle {
        fixed: None,
        inner,
        deadlines: DEADLINES,
    };
    let (reports, mut observed) = Reports::new();
    let owner = SttHandle::spawn(
        tokio::runtime::Handle::current(),
        speech,
        PathBuf::from("natives"),
        reports,
    )
    .expect("owner starts");
    owner.load(PathBuf::from("models"), 1);
    let (_, answer) = next(&mut requests).await;
    answer
        .send(Ok((SpeechReply::Loaded, Generation(0))))
        .expect("loaded");
    assert_eq!(
        report(&mut observed).await,
        LoadReport {
            ask: 1,
            event: LoadEvent::Loaded
        }
    );
    owner.unload(1);
    let (request, answer) = next(&mut requests).await;
    assert!(matches!(request, SpeechRequest::Unload));
    answer
        .send(Ok((SpeechReply::Unloaded, Generation(1))))
        .expect("different worker answered");
    held(&mut observed).await;
    exits
        .send(Exit {
            generation: Generation(0),
            confirmed: true,
        })
        .expect("old model worker exits");
    assert_eq!(
        report(&mut observed).await,
        LoadReport {
            ask: 1,
            event: LoadEvent::Lost
        }
    );
}

#[tokio::test]
async fn a_matching_unload_reply_releases_without_waiting_for_process_exit() {
    let (inner, mut requests) = supervise::detached::<Speech>();
    let _end = End(inner.test_exits());
    let speech = SpeechHandle {
        fixed: None,
        inner,
        deadlines: DEADLINES,
    };
    let (reports, mut observed) = Reports::new();
    let owner = SttHandle::spawn(
        tokio::runtime::Handle::current(),
        speech,
        PathBuf::from("natives"),
        reports,
    )
    .expect("owner starts");
    owner.load(PathBuf::from("models"), 1);
    let (_, answer) = next(&mut requests).await;
    answer
        .send(Ok((SpeechReply::Loaded, Generation(0))))
        .expect("loaded");
    assert_eq!(
        report(&mut observed).await,
        LoadReport {
            ask: 1,
            event: LoadEvent::Loaded
        }
    );
    owner.unload(1);
    let (request, answer) = next(&mut requests).await;
    assert!(matches!(request, SpeechRequest::Unload));
    answer
        .send(Ok((SpeechReply::Unloaded, Generation(0))))
        .expect("same worker released model");
    assert_eq!(
        report(&mut observed).await,
        LoadReport {
            ask: 1,
            event: LoadEvent::Unloaded
        }
    );
}

#[tokio::test]
async fn a_native_failed_load_reply_releases_without_waiting_for_process_exit() {
    let (inner, mut requests) = supervise::detached::<Speech>();
    let _end = End(inner.test_exits());
    let speech = SpeechHandle {
        fixed: None,
        inner,
        deadlines: DEADLINES,
    };
    let (reports, mut observed) = Reports::new();
    let owner = SttHandle::spawn(
        tokio::runtime::Handle::current(),
        speech,
        PathBuf::from("natives"),
        reports,
    )
    .expect("owner starts");
    owner.load(PathBuf::from("models"), 1);
    let (_, answer) = next(&mut requests).await;
    answer
        .send(Ok((
            SpeechReply::Failed(NativeError::Create),
            Generation(0),
        )))
        .expect("resources freed");
    assert_eq!(
        report(&mut observed).await,
        LoadReport {
            ask: 1,
            event: LoadEvent::Failed
        }
    );
}
