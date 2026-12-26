use super::*;
use crate::runtime::tests::PATIENCE;

async fn idle_tick(brain: &mut Brain) {
    tokio::time::timeout(TICK, brain.idle())
        .await
        .expect_err("idle never returns");
}

async fn settle_speech(brain: &mut Brain) {
    tokio::time::timeout(PATIENCE, async {
        while brain.late_speech.active() {
            idle_tick(brain).await;
        }
    })
    .await
    .expect("speech reached idle");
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
    brain.quit(tokio::time::Instant::now() + PATIENCE).await;
    let (_release, held) = std_mpsc::channel();
    assert!(send.send(crate::runtime::test_speech(held)).is_err());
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
    let (input, fetch) = test_speech(held);
    let wanted = crate::voice::stt::wanted_load(input.0.as_ref().unwrap());
    send.send((input, fetch)).unwrap();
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
            epoch: brain.epoch,
            request: 1,
            models: crate::erase::Models::Keep,
        };
        assert!(brain.coordinator.fence_erase(key));
        assert!(brain.account.fence_issuing());
        let (_release, held) = std_mpsc::channel();
        send.send(test_speech(held)).unwrap();
        idle_tick(&mut brain).await;
        assert!(matches!(brain.late_speech, runtime_voice::Late::Waiting(_)));
        assert!(brain.erase_checked(key, Some(admit)).is_some());
        assert_eq!(brain.erase_ended().is_some(), admit);
        settle_speech(&mut brain).await;
        assert_eq!(brain.voice.is_some(), !admit);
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
fn idle_holds_the_profile_for_the_sweep_and_quit_cancels_queued_deletes() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        for stop in [true, false] {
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
            brain
                .expect_speech()
                .unwrap()
                .send(test_speech(held))
                .unwrap();
            idle_tick(&mut brain).await;
            assert!(dir.is_dir());
            assert!(brain.voice.is_none());
            assert_eq!(Arc::strong_count(&brain.profile), before + 1);
            if stop {
                brain.voice_quit();
            }
            free.send(()).unwrap();
            blocker.await.unwrap().unwrap();
            tokio::time::timeout(PATIENCE, async {
                while brain.late_speech.active() || Arc::strong_count(&brain.profile) > before {
                    idle_tick(&mut brain).await;
                }
            })
            .await
            .expect("the sweep releases the profile");
            assert_eq!(dir.is_dir(), stop);
            assert_eq!(brain.voice.is_none(), stop);
            assert!(brain.expect_speech().is_none());
            brain.close().await;
            assert_eq!(
                voice_on_disk(&scratch)["removing"]
                    .as_array()
                    .unwrap()
                    .is_empty(),
                !stop
            );
        }
    });
}
