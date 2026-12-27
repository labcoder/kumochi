use super::*;
use crate::runtime::tests::PATIENCE;

async fn connect_once(brain: &mut Brain) {
    let (ended, ()) = connect(brain, async |shell| {
        while !matches!(
            shell.control().await.unwrap(),
            ControlToShell::Scenes { .. }
        ) {}
    })
    .await;
    assert_eq!(ended, Ended::Lost);
}

async fn settle_speech(brain: &mut Brain) {
    tokio::time::timeout(PATIENCE, async {
        while brain.late_speech.active() {
            connect_once(brain).await;
        }
    })
    .await
    .expect("speech settled");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_replaced_product_folder_is_not_swept_or_attached() {
    use std::os::unix::fs::DirBuilderExt as _;

    let scratch = Scratch::trusted("late-custody");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(scratch.dir())
        .unwrap();
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir()).unwrap();
    seed_voice_settings(&scratch, "removing = [\"speech-input\"]");
    let mut brain = test_support::brain(&scratch, "");
    brain.profile = custody.lend_fixture().unwrap();
    let product = brain.profile.data_dir();
    let dir = product.join("models").join(VoicePart::SpeechInput.dir());
    assert!(brain.profile.custody().unwrap().intact());
    std::fs::rename(product, scratch.dir().join("moved")).unwrap();
    drop(crate::platform::create_model_dir(&dir).unwrap());
    assert!(!brain.profile.custody().unwrap().intact());
    let (_release, held) = std_mpsc::channel();
    let send = brain.expect_speech().unwrap();
    assert!(send.send(test_speech(held)).is_ok());
    settle_speech(&mut brain).await;
    assert_eq!((dir.is_dir(), brain.voice.is_none()), (true, true));
    brain.close().await;
}

#[tokio::test]
async fn closed_gate_is_consumed_once_and_shutdown_refuses_an_already_claimed_start() {
    let scratch = Scratch::new("late-closed");
    let mut brain = test_support::brain(&scratch, "");
    let send = brain.expect_speech().unwrap();
    assert!(brain.expect_speech().is_none());
    drop(send);
    settle_speech(&mut brain).await;
    assert!(brain.voice.is_none());
    assert!(brain.expect_speech().is_none());
    brain.close().await;

    let mut brain = test_support::brain(&scratch, "");
    let send = brain.expect_speech().unwrap();
    brain.voice_quit();
    let (_release, held) = std_mpsc::channel();
    assert!(send.send(crate::runtime::test_speech(held)).is_err());
    brain.close().await;
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn a_late_start_brings_spoken_replies_even_without_speech_input() {
    let scratch = Scratch::trusted("late-replies");
    drop(crate::platform::create_model_dir(&scratch.dir().join("models")).unwrap());
    let mut brain = test_support::brain(&scratch, "");
    let speech = (absent(), absent());
    assert!(brain.expect_speech().unwrap().send(speech).is_ok());
    settle_speech(&mut brain).await;
    assert_eq!(
        start::connect(&mut brain).await,
        VoiceView {
            speech_input: NO_SPEECH_INPUT,
            spoken_replies: PartState::NotInstalled,
            multilingual: None,
            gpu: None,
        }
    );
    brain.close().await;
}

/// Mutations: a replies start also starts speech input; the late start drops Supertonic.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn late_replies_load_and_remove_the_other_languages_voice_without_speech_input() {
    use crate::platform::{SpeechMode, native_workers::late_speech, speaking_workers, worker_pids};

    let part = VoicePart::SpokenRepliesMultilingual;
    let scratch = Scratch::trusted("late-languages");
    let models = scratch.dir().join("models");
    seed_part(&models, part, 0);
    seed_voice_settings(&scratch, "installed = [\"spoken-replies-multilingual\"]");
    let mut brain = test_support::brain(&scratch, "");
    let (_leaf, job, image) = speaking_workers("late-languages-worker");
    let speech = late_speech(SpeechMode::Replies, Arc::clone(&job));
    job.all_reaped().expect("no worker before a load");
    assert!(brain.expect_speech().unwrap().send(speech).is_ok());
    let (ended, ()) = connect(&mut brain, async |shell| {
        for wanted in [PartState::Ready, PartState::NotInstalled] {
            if wanted == PartState::NotInstalled {
                assert_eq!(worker_pids(&image).len(), 1);
                let remove = SettingsOp::RemoveVoice(part);
                shell.send(&ControlToBrain::Settings(remove)).await;
            }
            loop {
                let ControlToShell::Voice(view) = shell.control().await.expect("connected") else {
                    continue;
                };
                assert_eq!(view.speech_input, NO_SPEECH_INPUT);
                if view.multilingual == Some(wanted) {
                    break;
                }
            }
        }
    })
    .await;
    assert_eq!(ended, Ended::Lost);
    let removal = async {
        while !brain.config.removing().is_empty() {
            connect_once(&mut brain).await;
        }
    };
    tokio::time::timeout(PATIENCE, removal)
        .await
        .expect("the removal ends");
    job.all_reaped().expect("it ended the voice's worker");
    assert!(!models.join(part.dir()).exists());
    assert_eq!(worker_pids(&image).len(), 1, "nothing replaced it");
    brain.close().await;
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn installed_input_arriving_on_an_open_connection_shows_loading_then_ready() {
    let scratch = Scratch::trusted("late-load");
    seed_part(&scratch.dir().join("models"), VoicePart::SpeechInput, 0);
    seed_voice_settings(&scratch, "installed = [\"speech-input\"]");
    let mut brain = test_support::brain(&scratch, "");
    let send = brain.expect_speech().unwrap();
    let (release, held) = std_mpsc::channel();
    let (ended, ()) = connect(&mut brain, async move |shell| {
        assert_eq!(shell.scenes().await, []);
        assert!(send.send(test_speech(held)).is_ok());
        for expected in [PartState::Loading, PartState::Ready] {
            let Some(ControlToShell::Voice(view)) = shell.control().await else {
                panic!("expected the voice view");
            };
            assert_eq!(view.speech_input, expected);
            if expected == PartState::Loading {
                release.send(()).unwrap();
            }
        }
    })
    .await;
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn the_setting_committed_while_waiting_reaches_the_same_owner_on_reconnect() {
    let scratch = Scratch::trusted("late-setting");
    seed_part(&scratch.dir().join("models"), VoicePart::SpeechInput, 0);
    seed_voice_settings(&scratch, "installed = [\"speech-input\"]");
    let mut brain = test_support::brain(&scratch, "");
    assert!(brain.config.view().hold_to_talk);
    let send = brain.expect_speech().unwrap();
    brain
        .queue_settings(SettingsOp::SetHoldToTalk(false), None)
        .unwrap();
    tokio::time::timeout(PATIENCE, brain.drain_settings())
        .await
        .unwrap();
    assert!(!brain.config.view().hold_to_talk);
    let (_release, held) = std_mpsc::channel();
    let input = test_speech(held);
    let wanted = crate::voice::stt::wanted_load(input.0.0.as_ref().unwrap());
    assert!(send.send(input).is_ok());
    settle_speech(&mut brain).await;
    assert_eq!(brain.hold_voice().0, PartState::Unloaded);
    assert_eq!(wanted(), None);
    for _ in 0..2 {
        assert_eq!(
            start::connect(&mut brain).await.speech_input,
            PartState::Unloaded
        );
        assert!(brain.expect_speech().is_none());
        assert_eq!(wanted(), None);
    }
    brain.close().await;
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn an_erase_pauses_late_speech_until_refusal_and_closes_it_when_recorded() {
    for admit in [true, false] {
        let scratch = Scratch::trusted("erase-late-speech");
        let mut brain = test_support::brain(&scratch, "");
        let send = brain.expect_speech().unwrap();
        let key = crate::coordinator::EraseKey {
            epoch: brain.epoch + 1,
            request: 1,
            models: crate::erase::Models::Keep,
        };
        assert!(brain.coordinator.fence_erase(key));
        assert!(brain.account.fence_issuing());
        let (_release, held) = std_mpsc::channel();
        assert!(send.send(test_speech(held)).is_ok());
        let answers = brain.inputs_tx.clone();
        let (ended, ()) = connect(&mut brain, async move |shell| {
            assert_eq!(shell.scenes().await, []);
            answers
                .send(Input::EraseChecked {
                    key,
                    admitted: Some(admit),
                })
                .unwrap();
            assert!(matches!(
                shell.control().await,
                Some(ControlToShell::ProfileErase { .. })
            ));
            if !admit {
                assert!(matches!(
                    shell.control().await,
                    Some(ControlToShell::Voice(_))
                ));
            }
        })
        .await;
        assert_eq!(brain.erase_ended().is_some(), admit);
        assert_eq!(brain.voice.is_some(), !admit);
        if admit {
            assert!(matches!(ended, Ended::Quit { .. }));
            assert!(matches!(brain.late_speech, runtime_voice::Late::Closed));
            brain.voice_quit();
            assert!(!brain.late_speech.active());
        } else {
            assert_eq!(ended, Ended::Lost);
        }
        assert!(brain.expect_speech().is_none());
        brain.close().await;
    }
}

#[tokio::test]
async fn a_claimed_gate_cannot_replace_an_installer_that_already_started() {
    let scratch = Scratch::trusted("late-owner");
    let mut brain = test_support::brain(&scratch, "");
    let send = brain.expect_speech().unwrap();
    brain.attach_voice(
        scratch.dir().join("models"),
        &[],
        (absent(), absent(), absent(), absent()),
        held_fetch().0,
    );
    assert!(send.is_closed());
    assert!(brain.expect_speech().is_none());
    assert!(brain.hold_voice().1.is_none());
    brain.close().await;
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_sweep_holds_the_profile_and_quit_cancels_queued_deletes() {
    use crate::coordinator::{Effect, EraseKey};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        for end in ["quit", "erase", "uncertain", "finish"] {
            let scratch = Scratch::trusted("late-sweep");
            let dir = scratch
                .dir()
                .join("models")
                .join(VoicePart::SpeechInput.dir());
            drop(crate::platform::create_model_dir(&dir).unwrap());
            seed_voice_settings(&scratch, "removing = [\"speech-input\"]");
            let mut brain = test_support::brain(&scratch, "");
            let (_release, held) = std_mpsc::channel();
            let (free, wait) = std_mpsc::channel::<()>();
            let blocker = tokio::task::spawn_blocking(move || wait.recv_timeout(PATIENCE));
            let before = Arc::strong_count(&brain.profile);
            let send = brain.expect_speech().unwrap();
            assert!(send.send(test_speech(held)).is_ok());
            connect_once(&mut brain).await;
            assert!(dir.is_dir());
            assert!(brain.voice.is_none());
            assert!(Arc::strong_count(&brain.profile) > before);
            if matches!(end, "erase" | "uncertain") {
                let key = EraseKey {
                    epoch: brain.epoch,
                    request: 1,
                    models: crate::erase::Models::Keep,
                };
                assert!(brain.coordinator.fence_erase(key));
                assert!(brain.account.fence_issuing());
                let reply = if end == "erase" {
                    brain.erase_checked(key, Some(true)).unwrap()
                } else {
                    brain.record_erase_by(key, |profile, models| {
                        crate::erase::mark_profile(profile, models).unwrap();
                        Err(crate::platform::Untrusted::Io)
                    })
                };
                assert!(brain.erase_ended().is_some());
                assert_eq!(
                    reply,
                    [Effect::Control(ControlToShell::ProfileErase {
                        request: Some(key.request),
                        state: kumochi_protocol::message::EraseState::Restarting,
                    })]
                );
            } else if end == "quit" {
                brain.voice_quit();
            }
            free.send(()).unwrap();
            blocker.await.unwrap().unwrap();
            tokio::time::timeout(PATIENCE, tokio::task::spawn_blocking(|| {}))
                .await
                .expect("the one blocking thread passed the queued sweep")
                .unwrap();
            if end == "finish" {
                tokio::time::timeout(PATIENCE, async {
                    while brain.late_speech.active() || Arc::strong_count(&brain.profile) > before {
                        connect_once(&mut brain).await;
                    }
                })
                .await
                .expect("the sweep and removal settings write release the profile");
            }
            assert_eq!(dir.is_dir(), end != "finish", "{end}, before quit");
            assert!(!brain.late_speech.active());
            assert_eq!(Arc::strong_count(&brain.profile), before);
            assert_eq!(brain.voice.is_none(), end != "finish");
            assert!(brain.expect_speech().is_none());
            brain.close().await;
            assert_eq!(
                voice_on_disk(&scratch)["removing"]
                    .as_array()
                    .unwrap()
                    .is_empty(),
                end == "finish"
            );
        }
    });
}
