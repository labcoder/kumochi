use super::*;
use crate::platform::{create_model_dir, create_model_write, hold_model_creation, publish_model};
use crate::voice::gpu::Gpu;
use crate::voice::supertonic::Supertonic;
use kumochi_protocol::voice::VoicePart::SpeechInput;

async fn connect(brain: &mut Brain) -> VoiceView {
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let (ended, view) = tokio::time::timeout(super::super::PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), async move {
            opening(&mut shell).await
        })
    })
    .await
    .expect("opening view and disconnect");
    assert_eq!(ended, Ended::Lost);
    view
}

#[tokio::test]
async fn each_owner_keeps_its_reports_and_only_input_can_run_without_the_speaker() {
    for speaking in [true, false] {
        let scratch = Scratch::trusted("voice-start-parts");
        let models = scratch.dir().join("models");
        drop(create_model_dir(&models).unwrap());
        let mut brain = test_support::brain(&scratch, "");
        let (_release, held) = std_mpsc::channel();
        let (stt, _) = crate::voice::stt::held_for_runtime(Reports::new().0, held);
        let tts = speaking.then(|| {
            TtsHandle::spawn_with(
                tokio::runtime::Handle::current(),
                Reports::new().0,
                |_: &Path| Ok(Silence),
            )
            .unwrap()
        });
        let rig = crate::supervise::fixture::start();
        let (commands, _asks) = mpsc::unbounded_channel();
        let gpu = Gpu::fixture(
            commands.clone(),
            crate::voice::gpu::tests::resident(&rig, &commands),
        );
        let (voice, _requests, commands, _asked) = crate::voice::supertonic::tests::resident();
        let multilingual = Supertonic::fixture(commands, voice);
        let (fetch, _results) = held_fetch();
        let [input, spoken, card, other] = [1, 2, 3, 4].map(|ask| {
            let (send, heard) = mpsc::unbounded_channel();
            send.send(LoadReport {
                ask,
                event: LoadEvent::Discarded,
            })
            .unwrap();
            heard
        });
        brain.attach_voice(
            models,
            &[],
            (
                (Some(stt), input),
                (tts, spoken),
                (Some(gpu), card),
                (Some(multilingual), other),
            ),
            Arc::<HeldFetch>::clone(&fetch),
        );
        for (part, expected) in VoicePart::ALL.into_iter().zip(1..) {
            let event = tokio::time::timeout(
                super::super::PATIENCE,
                runtime_voice::next(&mut brain.voice),
            )
            .await
            .expect("one report from each owner");
            assert!(
                matches!(event, Event::Report(source, LoadReport { ask, .. })
                if (source, ask) == (part, expected))
            );
        }
        let view = connect(&mut brain).await;
        assert_eq!(view.speech_input, PartState::NotInstalled);
        assert_eq!(
            view.spoken_replies,
            if speaking {
                PartState::NotInstalled
            } else {
                NO_SPEECH_INPUT
            }
        );
        assert_eq!(
            view.multilingual,
            speaking.then_some(PartState::NotInstalled)
        );
        assert_eq!(view.gpu.map(|gpu| gpu.setup), speaking.then_some(true));
        assert_eq!(fetch.begun.load(Ordering::SeqCst), 0);
        brain.close().await;
        rig.actor.abort();
    }
}

#[tokio::test]
async fn a_failed_input_load_survives_reconnect_and_cannot_be_replayed_after_restart() {
    use crate::platform::speech_wire::{SpeechReply, SpeechRequest};
    use crate::speech::{Generation, NativeError, SpeechHandle};

    let scratch = Scratch::trusted("voice-start-stt");
    let models = scratch.dir().join("models");
    let dir = models.join(SpeechInput.dir());
    drop(create_model_dir(&dir).unwrap());
    let parent = hold_model_creation(&dir).unwrap();
    for pin in SpeechInput.files() {
        let partial = create_model_write(&dir.join(format!("{}.part", pin.name))).unwrap();
        partial.set_len(pin.bytes).unwrap();
        drop(publish_model(partial, &parent, &dir.join(pin.name)).unwrap());
    }
    drop(parent);
    seed_voice_settings(&scratch, "installed = [\"speech-input\"]");
    let mut brain = test_support::brain(&scratch, "");
    let (speech, mut requests) = SpeechHandle::detached();
    let (reports, heard) = Reports::new();
    let stt = SttHandle::spawn(
        tokio::runtime::Handle::current(),
        speech,
        scratch.dir().to_owned(),
        reports,
    )
    .unwrap();
    let (fetch, _results) = held_fetch();
    brain.attach_voice(
        models.clone(),
        &[],
        ((Some(stt), heard), absent(), absent(), absent()),
        Arc::<HeldFetch>::clone(&fetch),
    );
    assert_eq!(connect(&mut brain).await.speech_input, PartState::Loading);
    let (load, answer) = tokio::time::timeout(super::super::PATIENCE, requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(load, SpeechRequest::Load { natives, models } if natives == scratch.dir() && models == dir)
    );
    answer
        .send(Ok((SpeechReply::Failed(NativeError::Load), Generation(0))))
        .unwrap();
    let failed = tokio::time::timeout(
        super::super::PATIENCE,
        runtime_voice::next(&mut brain.voice),
    )
    .await
    .unwrap();
    assert!(matches!(
        failed,
        Event::Report(
            SpeechInput,
            LoadReport {
                event: LoadEvent::Failed,
                ..
            }
        )
    ));
    brain.voice_event(failed, None).unwrap();
    assert_eq!(
        connect(&mut brain).await.speech_input,
        PartState::Failed {
            key: ErrorKey::VoiceLoad,
            installed: true
        }
    );
    brain.close().await;

    let mut restarted = test_support::brain(&scratch, "");
    let (send, heard) = mpsc::unbounded_channel();
    send.send(LoadReport {
        ask: 1,
        event: LoadEvent::Loaded,
    })
    .unwrap();
    restarted.attach_voice(
        models,
        &[],
        ((None, heard), absent(), absent(), absent()),
        Arc::<HeldFetch>::clone(&fetch),
    );
    assert_eq!(
        connect(&mut restarted).await.speech_input,
        PartState::Failed {
            key: ErrorKey::VoiceUnavailable,
            installed: true
        }
    );
    assert!(restarted.hold_voice().1.is_none());
    assert_eq!(fetch.begun.load(Ordering::SeqCst), 0);
    restarted.close().await;
    assert!(send.is_closed());
}

#[tokio::test]
async fn a_removal_owed_at_start_cannot_load_and_the_next_start_finishes_it() {
    use crate::voice::installer::Folder;

    let scratch = Scratch::trusted("voice-start-remove");
    let models = scratch.dir().join("models");
    let dir = models.join(SpeechInput.dir());
    drop(create_model_dir(&dir).unwrap());
    seed_voice_settings(&scratch, "removing = [\"speech-input\"]");
    let (fetch, _results) = held_fetch();
    for stuck in [true, false] {
        let mut brain = test_support::brain(&scratch, "");
        let removals = if stuck {
            vec![(SpeechInput, Folder::Present)]
        } else {
            brain.finish_removals(&models)
        };
        let (_release, held) = std_mpsc::channel();
        let (reports, heard) = Reports::new();
        let (stt, _) = crate::voice::stt::held_for_runtime(reports, held);
        let wanted = crate::voice::stt::wanted_load(&stt);
        brain.attach_voice(
            models.clone(),
            &removals,
            ((Some(stt), heard), absent(), absent(), absent()),
            Arc::<HeldFetch>::clone(&fetch),
        );
        assert_eq!(wanted(), None);
        if stuck {
            assert_eq!(
                brain.hold_voice().0,
                PartState::Failed {
                    key: ErrorKey::VoiceStorage,
                    installed: false
                }
            );
        } else {
            assert_eq!(removals, []);
            let written = next_voice_write(&mut brain).await;
            brain.settings_done(written, None).unwrap();
            assert_eq!(brain.hold_voice().0, PartState::NotInstalled);
        }
        brain.close().await;
        assert_eq!(dir.is_dir(), stuck);
        assert_eq!(
            voice_on_disk(&scratch)["removing"]
                .as_array()
                .unwrap()
                .is_empty(),
            !stuck
        );
    }
    assert_eq!(fetch.begun.load(Ordering::SeqCst), 0);
}
