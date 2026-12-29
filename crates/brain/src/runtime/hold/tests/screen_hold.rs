//! The screen hold: armed at recognition, captured at release, its words waiting for the picture.

use std::any::Any;

use kumochi_protocol::geometry::{MAX_PATH_POINTS, PhysicalPoint, PointerPath, ReleasePointer};
use kumochi_protocol::message::{CaptureFailure, CaptureFor};

use super::*;
use crate::context::{Jpeg, Screen, ScreenClass};
use crate::screen::{Closed, Generation, InkBounds, Refusal, ScreenContext};

type Request = <crate::screen::Holds as crate::supervise::Kind>::Request;

/// A stamp is its own age in milliseconds, and one of 10 s or more is later than now.
const AGE: fn(u64) -> Option<Duration> =
    |t_qpc| (t_qpc < 10_000).then(|| Duration::from_millis(t_qpc));

/// A brain whose default model takes images, with the screen shown and a worker rig, and what
/// must outlive the test.
async fn desk(
    scratch: &Scratch,
) -> (
    Brain,
    crate::supervise::fixture::Rig<crate::screen::Holds>,
    Box<dyn Any>,
) {
    let (mut brain, release, decoded, fetch) =
        crate::runtime::tests::holds::input(scratch, Vec::new(), "not submitted").await;
    let rig = seeing(&mut brain);
    (brain, rig, Box::new((release, decoded, fetch)))
}

/// Lets `brain`'s default model take images, with the screen shown, and gives it a worker rig.
pub(in crate::runtime) fn seeing(
    brain: &mut Brain,
) -> crate::supervise::fixture::Rig<crate::screen::Holds> {
    let (rig, _sol, _luna) = sees_on_sol(brain);
    brain.holds.display_capture = true;
    brain.holds.stamp_age = AGE;
    set(brain, SettingsOp::SetShowScreen(true));
    let (out, _output) = mpsc::channel(4);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    rig
}

/// The pending hold's recipient, read as the store reads it.
fn prepared(brain: &mut Brain) {
    let hold = brain.holds.pending.as_ref().unwrap();
    let (key, thread, cancel) = (hold.key, hold.thread, Arc::clone(&hold.cancel));
    let Ok(StoreOp::ReadHold(read)) =
        brain
            .coordinator
            .prepare_hold(key, thread, 1, brain.snapshot(Origin::Kumo), cancel)
    else {
        panic!("no hold read");
    };
    brain.holds.pending.as_mut().unwrap().snapshot = Some(read.snapshot);
}

pub(in crate::runtime) fn image_recipients(brain: &mut Brain) -> (ModelChoice, ModelChoice) {
    use kumochi_protocol::message::{
        ConnectionKind, Effort, EffortSet, ModelInfo, ModelName, ModelSlug,
    };

    let choice = |model, effort| ModelChoice {
        model: ModelSlug::new(model).unwrap(),
        effort,
        connection: ConnectionKind::ChatGpt,
    };
    let a = choice("gpt-6-sol", Effort::Low);
    let b = choice("gpt-6.1-sol", Effort::High);
    picture_catalog(
        brain,
        [&a, &b]
            .into_iter()
            .map(|choice| ModelInfo {
                slug: choice.model.clone(),
                display_name: ModelName::new("Fixture model").unwrap(),
                supported_efforts: EffortSet::new([Effort::Low, Effort::High]),
            })
            .collect(),
        vec![a.model.clone(), b.model.clone()],
    );
    set(brain, SettingsOp::SetDefaultModel(a.clone()));
    (a, b)
}

pub(in crate::runtime) fn recognized(gesture: GestureId) -> ControlToBrain {
    ControlToBrain::ScreenHoldRecognized {
        gesture,
        thread: None,
        selection: 1,
        t_qpc: 1,
        notice: Some(kumochi_protocol::message::NoticeRevision::FIRST),
    }
}

pub(in crate::runtime) fn release(
    gesture: GestureId,
    t_qpc: u64,
    excluded_qpc: u64,
    points: usize,
) -> ControlToBrain {
    ControlToBrain::ScreenRelease {
        gesture,
        lease: LEASE,
        t_qpc,
        excluded_qpc,
        pointer: ReleasePointer(PhysicalPoint([5, 5])),
        path: PointerPath(vec![PhysicalPoint([5, 5]); points]),
        notice: Some(kumochi_protocol::message::NoticeRevision::FIRST),
    }
}

fn failed(gesture: GestureId) -> ControlToShell {
    ControlToShell::CaptureFailed {
        capture_for: CaptureFor::Gesture(gesture),
        reason: CaptureFailure::Unavailable,
    }
}

fn visible_release(points: i32) -> ControlToBrain {
    use kumochi_protocol::geometry::{
        DisplayRef, PhysicalRect, VisiblePath, VisiblePoint, VisibleTrail,
    };

    ControlToBrain::ScreenReleaseVisible {
        gesture: KEY.gesture,
        lease: LEASE,
        t_qpc: 100,
        excluded_qpc: 200,
        pointer: ReleasePointer(PhysicalPoint([5, 5])),
        display: None,
        ink: Box::new(VisibleTrail {
            display: DisplayRef(PhysicalRect {
                origin: [0, 0],
                size: [80, 80],
            }),
            path: VisiblePath::try_from(
                (0..points)
                    .map(|x| VisiblePoint {
                        point: PhysicalPoint([5 + x, 5]),
                        alpha: std::num::NonZeroU8::MIN,
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap(),
        }),
        notice: Some(kumochi_protocol::message::NoticeRevision::FIRST),
    }
}

fn capture_terminals(output: &mut mpsc::Receiver<Vec<u8>>) -> Vec<ControlToShell> {
    controls(output)
        .into_iter()
        .filter(|message| {
            matches!(
                message,
                ControlToShell::CaptureDone { .. } | ControlToShell::CaptureFailed { .. }
            )
        })
        .collect()
}

fn key(gesture: u32) -> HoldKey {
    HoldKey {
        gesture: GestureId(gesture),
        ..KEY
    }
}

fn part(brain: &Brain) -> &ScreenPart {
    &brain.holds.pending.as_ref().expect("a pending hold").screen
}

/// A recorded hold of `kind` under `KEY` with `screen` as its part.
fn held(brain: &mut Brain, kind: Kind, screen: ScreenPart) {
    screen_hold(brain, KEY, screen);
    brain.holds.pending.as_mut().unwrap().kind = kind;
}

fn capturing(generation: Option<Generation>, until: Instant) -> ScreenPart {
    ScreenPart::Capturing {
        generation,
        stop: Arc::default(),
        until,
    }
}

fn answer(generation: Option<Generation>, outcome: Outcome) -> Event {
    Event::Screen(ScreenEvent {
        key: CaptureKey::Hold(KEY),
        generation,
        deadline: screen_deadline(),
        outcome,
    })
}

#[cfg(draw_replay)]
#[tokio::test]
async fn only_marks_replay_offers_an_offline_screen_hold() {
    use kumochi_protocol::constants::{CONFIG_FILE, DRAW_REPLAY_MODEL};
    use kumochi_protocol::message::{ConnectionKind, ModelName, ModelSlug, ScreenOff};

    use crate::engines::fixture::Fixture;
    use crate::runtime::Selected;

    let model = ModelSlug::new(DRAW_REPLAY_MODEL).unwrap();
    let engine = || Box::new(Fixture::parse("").unwrap());
    for (label, engine, expected) in [
        (
            "account",
            Selected::Account {
                engine: engine(),
                asks: mpsc::unbounded_channel().1,
            },
            ScreenHolds::Off(ScreenOff::NotReady),
        ),
        (
            "marks",
            Selected::DrawMarks(engine()),
            ScreenHolds::On {
                model: ModelName::new("Drawing replay").unwrap(),
                connection: ConnectionKind::ChatGpt,
                slug: model.clone(),
                revision: NoticeRevision::FIRST,
            },
        ),
    ] {
        let scratch = Scratch::new(label);
        std::fs::create_dir(scratch.dir()).unwrap();
        std::fs::write(
            scratch.dir().join(CONFIG_FILE),
            format!(
                "default_model = {{ connection = \"ChatGpt\", model = \"{DRAW_REPLAY_MODEL}\", effort = \"Low\" }}\nshow_screen = true\n"
            ),
        )
        .unwrap();
        let mut brain = test_support::brain_on(&scratch, engine, test_support::accounts(&scratch));
        let rig = crate::supervise::fixture::start::<crate::screen::Holds>();
        brain.holds.screen = Some(Arc::new(HoldClient::new(rig.handle.clone())));
        brain.holds.display_capture = true;
        let (out, mut output) = mpsc::channel(4);
        let queue = RefCell::new(DataQueue::new(0));
        let ready = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready, &mut tap);
        brain.screen_holds_changed(&mut link).unwrap();
        assert_eq!(
            controls(&mut output),
            [ControlToShell::ScreenHolds(expected.clone())],
            "{label}"
        );
        if let ScreenHolds::On { revision, .. } = expected {
            held(&mut brain, Kind::Screen, ScreenPart::None);
            brain.hold_arm(KEY, Some(revision)).unwrap();
            assert!(matches!(part(&brain), ScreenPart::Armed));
        }
        brain.close().await;
    }
}

/// A screen hold released once Delete everything is fenced starts no capture, so the worker is
/// asked for nothing. Mutation: start the release's capture whatever the erase.
#[tokio::test]
async fn a_hold_released_under_delete_everything_asks_the_worker_nothing() {
    let scratch = Scratch::new("screen-hold-erase");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (out, _output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let recognized = recognized(KEY.gesture);
    assert!(brain.hold_control(&recognized, &mut link).unwrap());
    prepared(&mut brain);
    assert!(
        brain.coordinator.fence_erase(crate::coordinator::EraseKey {
            epoch: brain.epoch,
            request: 1,
            models: crate::erase::Models::Keep,
        }),
        "a hold that waits for its release doesn't hold the erase back"
    );
    let released = release(KEY.gesture, 100, 200, 0);
    brain.hold_control(&released, &mut link).unwrap();
    let capturing = (brain.holds.pending.as_ref())
        .is_some_and(|hold| matches!(hold.screen, ScreenPart::Capturing { .. }));
    brain.holds.lost();
    brain.close().await;
    assert!(!capturing, "a capture started under the fence");
}

#[tokio::test]
async fn a_screen_hold_arms_at_recognition_and_captures_the_display_at_release() {
    let scratch = Scratch::new("screen-hold-release");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    assert!(
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap()
    );
    assert!(matches!(part(&brain), ScreenPart::Armed));
    assert!(!controls(&mut output).contains(&failed(KEY.gesture)));
    prepared(&mut brain);
    let path = vec![PhysicalPoint([5, 5]), PhysicalPoint([40, 5])];
    let mut released = release(KEY.gesture, 100, 200, 0);
    if let ControlToBrain::ScreenRelease { path: sent, .. } = &mut released {
        sent.0.clone_from(&path);
    }
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert_eq!(controls(&mut output).len(), 0);
    assert!(matches!(
        part(&brain),
        ScreenPart::Capturing {
            generation: None,
            ..
        }
    ));
    let (_id, request) = rig.next().await;
    let Request::Display {
        point,
        excluded,
        ink,
        ..
    } = request
    else {
        panic!("not the display: {request:?}");
    };
    assert_eq!((point, excluded, ink.0), (PhysicalPoint([5, 5]), 200, path));
    brain.holds.lost();
    crate::screen::release_next(&mut rig, KEY).await;
    brain.close().await;
}

#[tokio::test]
async fn visible_release_preserves_the_hold_gate_and_worker_opacity() {
    use kumochi_protocol::geometry::{
        DisplayId, DisplayRef, PhysicalRect, VisiblePath, VisiblePoint, VisibleTrail,
    };

    let scratch = Scratch::new("screen-hold-visible-release");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let point = PhysicalPoint([5, 5]);
    let trail = VisibleTrail {
        display: DisplayRef(PhysicalRect {
            origin: [0, 0],
            size: [80, 80],
        }),
        path: VisiblePath::try_from(vec![
            VisiblePoint {
                point,
                alpha: std::num::NonZeroU8::MIN,
            },
            VisiblePoint {
                point: PhysicalPoint([7, 5]),
                alpha: std::num::NonZeroU8::MAX,
            },
        ])
        .unwrap(),
    };
    let message = ControlToBrain::ScreenReleaseVisible {
        gesture: KEY.gesture,
        lease: LEASE,
        t_qpc: 100,
        excluded_qpc: 200,
        pointer: ReleasePointer(point),
        display: DisplayId::new(5),
        ink: Box::new(trail.clone()),
        notice: Some(kumochi_protocol::message::NoticeRevision::FIRST),
    };
    assert!(
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap()
    );
    prepared(&mut brain);
    assert!(brain.hold_control(&message, &mut link).unwrap());
    let (_, request) = rig.next().await;
    let Request::DisplayVisible {
        ink: actual,
        point: at,
        display,
        excluded,
        ..
    } = request
    else {
        panic!("not the visible display: {request:?}");
    };
    assert_eq!(
        (actual, at, display, excluded),
        (trail, point, DisplayId::new(5), 200)
    );
    assert!(brain.hold_control(&message, &mut link).unwrap());
    assert!(
        controls(&mut output).is_empty(),
        "a duplicate may not end the live lease"
    );
    brain.holds.lost();
    crate::screen::release_next(&mut rig, KEY).await;
    brain.close().await;
}

#[tokio::test]
async fn a_visible_release_waits_for_seal_only_when_it_carries_ink() {
    type Reply = <crate::screen::Holds as crate::supervise::Kind>::Reply;

    for points in [0, 2] {
        let scratch = Scratch::new("screen-hold-visible-completion");
        let (mut brain, mut rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(16);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap();
        prepared(&mut brain);
        brain
            .hold_control(&visible_release(points), &mut link)
            .unwrap();
        let (id, display) = rig.next().await;
        crate::screen::hold_frame(&rig, id, display).await;

        let done = [ControlToShell::CaptureDone {
            capture_for: CaptureFor::Gesture(KEY.gesture),
        }];
        let (at_raw, at_seal): (&[_], &[_]) = if points == 0 {
            (&done, &[])
        } else {
            (&[], &done)
        };
        let raw = next(&mut brain.holds).await;
        brain.hold_event(raw, &mut link).unwrap();
        assert_eq!(capture_terminals(&mut output), at_raw, "raw acquisition");

        let (id, Request::Seal(key)) = rig.next().await else {
            panic!("the acquired frame gets sealed");
        };
        rig.reply(id, &Reply::Sealed(key, ScreenContext::fixture(JPEG)))
            .await;
        let sealed = next(&mut brain.holds).await;
        brain.hold_event(sealed, &mut link).unwrap();
        assert_eq!(capture_terminals(&mut output), at_seal, "matching seal");
        brain.close().await;
    }
}

#[tokio::test]
async fn a_visible_hold_completes_on_its_own_seal_not_its_raw_frame() {
    let scratch = Scratch::new("visible-hold-seal");
    let mut brain = test_support::brain(&scratch, "");
    let (out, mut output) = mpsc::channel(8);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let deadline = screen_deadline();
    held(
        &mut brain,
        Kind::Screen,
        ScreenPart::Capturing {
            generation: None,
            stop: Arc::default(),
            until: deadline.until,
        },
    );
    brain.holds.publication = Some(Publication::new(
        KEY,
        LEASE,
        deadline,
        screen::PublicationEnd::Seal,
    ));
    let answer = |generation, outcome| ScreenEvent {
        key: CaptureKey::Hold(KEY),
        generation: Some(Generation(generation)),
        deadline,
        outcome,
    };
    brain
        .hold_screen_event(answer(1, Outcome::Held), &mut link)
        .unwrap();
    assert_eq!(
        controls(&mut output),
        [],
        "the raw frame does not thaw the trail"
    );
    let sealed = || Outcome::Sealed(ScreenContext::fixture(JPEG));
    brain
        .hold_screen_event(answer(2, sealed()), &mut link)
        .unwrap();
    assert_eq!(
        controls(&mut output),
        [],
        "a stale worker cannot thaw the trail"
    );
    brain
        .hold_screen_event(answer(1, sealed()), &mut link)
        .unwrap();
    assert_eq!(
        controls(&mut output),
        [ControlToShell::CaptureDone {
            capture_for: CaptureFor::Gesture(KEY.gesture)
        }],
    );
    brain.close().await;
}

#[tokio::test]
async fn a_stalled_display_keeps_the_publication_after_lapse_until_its_raw_answer() {
    for released in [
        visible_release(0),
        visible_release(2),
        release(KEY.gesture, 100, 200, 2),
    ] {
        let scratch = Scratch::new("screen-hold-stalled-lapse");
        let (mut brain, mut rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(16);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap();
        prepared(&mut brain);
        brain.hold_control(&released, &mut link).unwrap();
        let (id, display) = rig.next().await;
        brain
            .hold_event(
                Event::Decoded(KEY, SttResult::Text("words".into())),
                &mut link,
            )
            .unwrap();
        assert!(brain.holds.pending.as_ref().unwrap().words.is_some());

        let lapse = ControlToBrain::ExclusionLapsed { lease: LEASE };
        assert!(brain.hold_control(&lapse, &mut link).unwrap());
        assert_eq!(
            capture_terminals(&mut output),
            [],
            "uncovering the shell or opening its menu still needs a capture answer"
        );
        assert!(
            brain.holds.pending.is_none(),
            "voice must not wait for retirement"
        );
        assert!(matches!(
            brain.coordinator.current_screen(),
            Some(Screen::PictureNotIncluded(ScreenClass::NotReady))
        ));
        brain.hold_control(&released, &mut link).unwrap();
        assert_eq!(
            capture_terminals(&mut output),
            [],
            "the same release is still fenced"
        );

        crate::screen::hold_frame(&rig, id, display).await;
        let event = next(&mut brain.holds).await;
        assert!(matches!(
            event,
            Event::Screen(ScreenEvent {
                outcome: Outcome::Held,
                ..
            })
        ));
        brain.hold_event(event, &mut link).unwrap();
        assert_eq!(capture_terminals(&mut output), [failed(KEY.gesture)]);
        crate::screen::release_next(&mut rig, KEY).await;
        brain.hold_control(&lapse, &mut link).unwrap();
        brain
            .hold_event(
                answer(
                    Some(Generation(0)),
                    Outcome::Sealed(ScreenContext::fixture(JPEG)),
                ),
                &mut link,
            )
            .unwrap();
        assert_eq!(capture_terminals(&mut output), []);
        brain.close().await;
    }
}

#[tokio::test]
async fn an_unanswered_lapsed_display_needs_retirement_proof_or_lease_expiry() {
    for confirmed in [true, false] {
        let scratch = Scratch::new("screen-hold-lapse-fallback");
        let (mut brain, mut rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(16);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap();
        prepared(&mut brain);
        tokio::time::pause();
        let at = Instant::now();
        brain.hold_control(&visible_release(2), &mut link).unwrap();
        assert!(matches!(rig.next().await.1, Request::DisplayVisible { .. }));
        brain
            .hold_control(&ControlToBrain::ExclusionLapsed { lease: LEASE }, &mut link)
            .unwrap();
        brain
            .hold_event(
                Event::Decoded(KEY, SttResult::Text(String::new())),
                &mut link,
            )
            .unwrap();
        assert_eq!(capture_terminals(&mut output), []);

        if confirmed {
            crate::screen::release_next(&mut rig, KEY).await;
        } else {
            rig.confirm.send(false).unwrap();
            tokio::time::advance(crate::screen::MAX_TTL + Duration::from_millis(1)).await;
            rig.held().await;
            let loss = next(&mut brain.holds).await;
            assert!(matches!(
                loss,
                Event::Screen(ScreenEvent {
                    outcome: Outcome::Closed(Closed::Lost(_)),
                    ..
                })
            ));
            brain.hold_event(loss, &mut link).unwrap();
            assert_eq!(capture_terminals(&mut output), []);
            assert!(
                tokio::time::timeout_at(at + Duration::from_millis(2999), next(&mut brain.holds))
                    .await
                    .is_err(),
                "an unconfirmed exit cannot uncover the shell before lease expiry"
            );
        }
        let terminal =
            tokio::time::timeout_at(at + Duration::from_millis(3001), next(&mut brain.holds))
                .await
                .expect("confirmed retirement or lease expiry settles the publication");
        brain.hold_event(terminal, &mut link).unwrap();
        assert_eq!(capture_terminals(&mut output), [failed(KEY.gesture)]);
        brain
            .hold_event(answer(Some(Generation(0)), Outcome::Held), &mut link)
            .unwrap();
        assert_eq!(capture_terminals(&mut output), []);
        tokio::time::resume();
        brain.close().await;
    }
}

#[tokio::test]
async fn abort_or_empty_speech_after_held_settles_the_frozen_publication_once() {
    for status in [HoldStatus::Cancelled, HoldStatus::Empty] {
        let scratch = Scratch::new("screen-hold-cancelled-seal");
        let (mut brain, mut rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(16);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap();
        prepared(&mut brain);
        brain.hold_control(&visible_release(2), &mut link).unwrap();
        let (id, display) = rig.next().await;
        crate::screen::hold_frame(&rig, id, display).await;
        let event = next(&mut brain.holds).await;
        brain.hold_event(event, &mut link).unwrap();
        assert_eq!(
            capture_terminals(&mut output),
            [],
            "an eligible frozen trail waits for seal"
        );
        assert!(matches!(rig.next().await.1, Request::Seal(_)));

        if status == HoldStatus::Empty {
            brain
                .hold_event(
                    Event::Decoded(KEY, SttResult::Text(String::new())),
                    &mut link,
                )
                .unwrap();
        } else {
            brain
                .hold_control(
                    &ControlToBrain::GestureCancel {
                        gesture: KEY.gesture,
                    },
                    &mut link,
                )
                .unwrap();
        }
        assert!(brain.holds.pending.is_none());
        assert_eq!(
            controls(&mut output),
            [
                ControlToShell::VoiceHoldStatus {
                    gesture: KEY.gesture,
                    status
                },
                failed(KEY.gesture),
            ]
        );
        brain
            .hold_event(
                answer(
                    Some(Generation(0)),
                    Outcome::Sealed(ScreenContext::fixture(JPEG)),
                ),
                &mut link,
            )
            .unwrap();
        brain
            .hold_control(&ControlToBrain::ExclusionLapsed { lease: LEASE }, &mut link)
            .unwrap();
        assert_eq!(capture_terminals(&mut output), []);
        assert!(brain.coordinator.current_screen().is_none());
        crate::screen::release_next(&mut rig, KEY).await;
        brain.close().await;
    }
}

/// A capture the system didn't permit says so with its own end, so the shell hears it though the
/// hold caught no words and no run follows to say why. Any other refusal stays unnamed, and the
/// hold that then caught nothing ends with no second answer. Mutations: call every refusal
/// unavailable; call every refusal not permitted; answer the lease again when the hold ends.
#[tokio::test]
async fn a_capture_the_system_didnt_permit_says_so_though_the_hold_caught_nothing() {
    for (refusal, reason) in [
        (Refusal::NotPermitted, CaptureFailure::NotPermitted),
        (Refusal::DisplayChanged, CaptureFailure::Unavailable),
    ] {
        let scratch = Scratch::new("screen-hold-not-permitted");
        let (mut brain, mut rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(16);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap();
        prepared(&mut brain);
        brain.hold_control(&visible_release(2), &mut link).unwrap();
        let _ = rig.next().await;
        let closed = Outcome::Closed(Closed::Refused(refusal));
        brain.hold_event(answer(None, closed), &mut link).unwrap();
        let told = ControlToShell::CaptureFailed {
            capture_for: CaptureFor::Gesture(KEY.gesture),
            reason,
        };
        assert_eq!(capture_terminals(&mut output), [told], "{refusal:?}");
        let empty = Event::Decoded(KEY, SttResult::Text(String::new()));
        brain.hold_event(empty, &mut link).unwrap();
        let status = HoldStatus::Empty;
        let gesture = KEY.gesture;
        assert_eq!(
            controls(&mut output),
            [ControlToShell::VoiceHoldStatus { gesture, status }],
            "{refusal:?}"
        );
        brain.close().await;
    }
}

#[tokio::test]
async fn a_screen_hold_captures_the_display_under_its_checks() {
    use kumochi_protocol::message::{ModelSlug, ScreenHolds, ScreenOff};
    let scratch = Scratch::new("screen-hold-display-only");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let sol = brain.config.view().default_model.clone().unwrap();
    let luna = ModelChoice {
        model: ModelSlug::new("gpt-6-luna").unwrap(),
        ..sol.clone()
    };
    let off = ScreenHolds::Off;
    assert_eq!(
        brain.display_gate(Some((luna.connection, &luna.model))),
        off(ScreenOff::ModelCantSee)
    );
    set(&mut brain, SettingsOp::SetShowScreen(false));
    let gate = brain.display_gate(Some((sol.connection, &sol.model)));
    assert!(matches!(gate, ScreenHolds::TypedOnly { .. }), "{gate:?}");
    assert_eq!(gate.for_hold(), Err(ScreenOff::TurnedOff));
    set(&mut brain, SettingsOp::SetShowScreen(true));
    let client = brain.holds.screen.take();
    assert_eq!(
        brain.display_gate(Some((sol.connection, &sol.model))),
        off(ScreenOff::Unsupported)
    );
    brain.holds.screen = client;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    assert!(
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap()
    );
    assert!(matches!(part(&brain), ScreenPart::Armed));
    prepared(&mut brain);
    assert!(
        brain
            .hold_control(&release(KEY.gesture, 100, 200, 2), &mut link)
            .unwrap()
    );
    assert_eq!(controls(&mut output).len(), 0);
    let (_id, request) = rig.next().await;
    assert!(
        matches!(request, Request::Display { .. }),
        "not the display: {request:?}"
    );
    brain.holds.lost();
    crate::screen::release_next(&mut rig, KEY).await;
    brain.close().await;
}

#[tokio::test]
async fn a_release_runs_the_gate_the_stamps_and_the_path_before_any_capture() {
    let scratch = Scratch::new("screen-hold-release-checks");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    // The switch off then leaves an offer for typed messages only, which no hold may use.
    brain.holds.typed.on = Some(true);
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let luna = brain.config.view().default_model.clone().map(|mut sol| {
        sol.model = kumochi_protocol::message::ModelSlug::new("gpt-6-luna").unwrap();
        sol
    });
    let sol = brain.config.view().default_model.clone().unwrap();
    let not_ready = || ScreenPart::Closed(ScreenClass::NotReady);
    // (gesture, what changes during the hold, release stamp, exclusion stamp, points, part)
    let cases: [(u32, Option<SettingsOp>, u64, u64, usize, ScreenPart); 7] = [
        (
            10,
            Some(SettingsOp::SetShowScreen(false)),
            100,
            200,
            2,
            ScreenPart::Discarded,
        ),
        (
            11,
            luna.map(SettingsOp::SetDefaultModel),
            100,
            200,
            2,
            ScreenPart::Closed(ScreenClass::ModelCantSee),
        ),
        (12, None, 1_501, 1_600, 2, not_ready()),
        (13, None, 10_000, 10_000, 2, not_ready()),
        (14, None, 200, 199, 2, not_ready()),
        (15, None, 200, 10_000, 2, not_ready()),
        (16, None, 100, 200, MAX_PATH_POINTS + 1, not_ready()),
    ];
    for (gesture, change, t_qpc, excluded, points, closed) in cases {
        let g = GestureId(gesture);
        assert!(brain.hold_control(&recognized(g), &mut link).unwrap());
        assert!(matches!(part(&brain), ScreenPart::Armed), "{gesture}");
        prepared(&mut brain);
        controls(&mut output);
        if let Some(change) = change {
            set(&mut brain, change);
        }
        let released = release(g, t_qpc, excluded, points);
        assert!(brain.hold_control(&released, &mut link).unwrap());
        assert_eq!(controls(&mut output), [failed(g)], "{gesture}");
        assert_eq!(
            format!("{:?}", part(&brain)),
            format!("{closed:?}"),
            "{gesture}"
        );
        // Valid input afterwards doesn't revive the part, and its lease is still answered.
        set(&mut brain, SettingsOp::SetShowScreen(true));
        set(&mut brain, SettingsOp::SetDefaultModel(sol.clone()));
        assert!(
            brain
                .hold_control(&release(g, 100, 200, 2), &mut link)
                .unwrap()
        );
        assert_eq!(controls(&mut output), [failed(g)], "{gesture}");
        assert_eq!(
            format!("{:?}", part(&brain)),
            format!("{closed:?}"),
            "{gesture}"
        );
        brain.holds.lost();
    }
    // Exactly 1.5 s old, excluded at the release itself, with a full path: it starts, and its
    // capture is the worker's first request, so no refused release asked for one.
    let g = GestureId(17);
    assert!(brain.hold_control(&recognized(g), &mut link).unwrap());
    prepared(&mut brain);
    let released = release(g, 1_500, 1_500, MAX_PATH_POINTS);
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert!(!controls(&mut output).contains(&failed(g)));
    assert!(matches!(part(&brain), ScreenPart::Capturing { .. }));
    let (_id, request) = rig.next().await;
    assert!(
        matches!(
            request,
            Request::Display {
                excluded: 1_500,
                ..
            }
        ),
        "{request:?}"
    );
    brain.holds.lost();
    crate::screen::release_next(&mut rig, key(17)).await;
    brain.close().await;
}

#[tokio::test]
async fn a_release_that_isnt_an_armed_holds_is_answered_unless_a_capture_may_still_run() {
    let scratch = Scratch::new("screen-hold-release-routing");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let ours = release(KEY.gesture, 100, 200, 2);
    // No hold at all: the release's own lease is answered.
    assert!(brain.hold_control(&ours, &mut link).unwrap());
    assert_eq!(controls(&mut output), [failed(KEY.gesture)]);
    let far = Instant::now() + Duration::from_secs(60);
    for (kind, screen, answered) in [
        (Kind::Voice, ScreenPart::None, true),
        (
            Kind::Screen,
            ScreenPart::Closed(ScreenClass::NotReady),
            true,
        ),
        (Kind::Screen, capturing(Some(Generation(0)), far), false),
    ] {
        held(&mut brain, kind, screen);
        let before = format!("{:?}", part(&brain));
        assert!(brain.hold_control(&ours, &mut link).unwrap());
        let expected = if answered {
            vec![failed(KEY.gesture)]
        } else {
            Vec::new()
        };
        assert_eq!(controls(&mut output), expected, "{kind:?}");
        // Another gesture's recognition doesn't disturb the pending hold either.
        assert!(
            brain
                .hold_control(&recognized(GestureId(30)), &mut link)
                .unwrap()
        );
        assert!(controls(&mut output).iter().all(|message| matches!(
            message,
            ControlToShell::VoiceHoldStatus {
                gesture: GestureId(30),
                status: HoldStatus::Failed(_),
            }
        )));
        assert_eq!(brain.holds.pending.as_ref().unwrap().key, KEY);
        assert_eq!(format!("{:?}", part(&brain)), before, "{kind:?}");
        brain.holds.lost();
        if !answered {
            crate::screen::release_next(&mut rig, KEY).await;
        }
        brain.holds.high = 0;
    }
    brain.close().await;
}

#[tokio::test]
async fn words_go_on_at_once_with_an_armed_part_and_wait_for_a_capturing_one() {
    let scratch = Scratch::new("screen-hold-words");
    let mut brain = test_support::brain(&scratch, "");
    let mut rig = seeing(&mut brain);
    let (out, _output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    let words = || Event::Decoded(KEY, SttResult::Text("words".into()));
    let far = Instant::now() + Duration::from_secs(60);
    let jpeg = Jpeg::new(JPEG.to_vec()).unwrap();

    // A release that never came: the words don't wait, and the part is not ready.
    held(&mut brain, Kind::Screen, ScreenPart::Armed);
    brain.hold_event(words(), &mut link).unwrap();
    assert!(brain.holds.pending.is_none());
    assert!(matches!(
        brain.coordinator.current_screen(),
        Some(Screen::PictureNotIncluded(ScreenClass::NotReady))
    ));

    // `Held` alone doesn't end the wait; the sealed picture goes with its painted rectangle.
    held(&mut brain, Kind::Screen, capturing(None, far));
    brain.hold_event(words(), &mut link).unwrap();
    assert!(brain.holds.pending.as_ref().unwrap().words.is_some());
    let generation = Some(Generation(0));
    brain
        .hold_event(answer(generation, Outcome::Held), &mut link)
        .unwrap();
    assert!(brain.holds.pending.is_some());
    let bounds = InkBounds {
        left: 1,
        top: 0,
        right: 3,
        bottom: 2,
        focus: [2, 1],
    };
    let sealed = ScreenContext::fixture(JPEG).with_ink(Some(bounds));
    let sealed_geometry = sealed.geometry();
    assert_eq!(
        (
            sealed_geometry.display.origin,
            sealed_geometry.display.size,
            sealed_geometry.display.dpi,
            sealed_geometry.picture
        ),
        ([0, 0], [4, 3], 96, [4, 3])
    );
    brain
        .hold_event(answer(generation, Outcome::Sealed(sealed)), &mut link)
        .unwrap();
    assert!(brain.holds.pending.is_none());
    assert!(matches!(
        brain.coordinator.current_screen(),
        Some(Screen::Picture(image, Some(painted), geometry))
            if *image == jpeg && *painted == bounds && *geometry == sealed_geometry
    ));

    // A closing answer ends the wait with its class.
    held(&mut brain, Kind::Screen, capturing(None, far));
    brain.hold_event(words(), &mut link).unwrap();
    let changed = Closed::Refused(Refusal::DisplayChanged);
    brain
        .hold_event(answer(None, Outcome::Closed(changed)), &mut link)
        .unwrap();
    assert!(matches!(
        brain.coordinator.current_screen(),
        Some(Screen::PictureNotIncluded(ScreenClass::Changed))
    ));

    // The ticket's deadline ends it not ready, and the frame is retired.
    held(
        &mut brain,
        Kind::Screen,
        capturing(generation, Instant::now()),
    );
    brain.hold_event(words(), &mut link).unwrap();
    brain.hold_event(Event::Deadline, &mut link).unwrap();
    assert!(brain.holds.pending.is_none());
    assert!(matches!(
        brain.coordinator.current_screen(),
        Some(Screen::PictureNotIncluded(ScreenClass::NotReady))
    ));
    crate::screen::release_next(&mut rig, KEY).await;
    brain.close().await;
}

#[tokio::test]
async fn a_hung_display_capture_lets_the_words_go_at_the_release_budget() {
    use crate::store::Store;
    use kumochi_protocol::message::RunId;

    let scratch = Scratch::new("screen-hold-hung-display");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let (out, _output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    assert!(
        brain
            .hold_control(&recognized(KEY.gesture), &mut link)
            .unwrap()
    );
    prepared(&mut brain);

    tokio::time::pause();
    let at = Instant::now();
    assert!(
        brain
            .hold_control(&release(KEY.gesture, 100, 200, 2), &mut link)
            .unwrap()
    );
    let (_, display) = rig.next().await;
    assert!(matches!(display, Request::Display { .. }));
    assert_eq!(
        Instant::now(),
        at,
        "the worker took the request before time advanced"
    );
    let words = "the words without the picture";
    brain
        .hold_event(
            Event::Decoded(KEY, SttResult::Text(words.into())),
            &mut link,
        )
        .unwrap();
    assert!(
        tokio::time::timeout_at(at + Duration::from_millis(1499), next(&mut brain.holds))
            .await
            .is_err(),
        "the unanswered capture does not end the wait early"
    );
    assert_eq!(brain.coordinator.current_run(), None);

    let event = tokio::time::timeout_at(at + Duration::from_millis(1501), next(&mut brain.holds))
        .await
        .expect("the hold timer fires within one clock tick of the screen deadline");
    assert!(matches!(event, Event::Deadline));
    brain.hold_event(event, &mut link).unwrap();
    assert_eq!(brain.coordinator.current_run(), Some(RunId(1)));
    assert!(matches!(
        brain.coordinator.current_screen(),
        Some(Screen::PictureNotIncluded(ScreenClass::NotReady))
    ));

    tokio::time::resume();
    rig.held().await;
    rig.confirm.send(true).unwrap();
    brain.close().await;
    let store = Store::open(&scratch.db()).unwrap();
    let submitted: String = store
        .conn_for_tests()
        .query_row(
            "SELECT text FROM events WHERE run = 1 AND kind = 'user'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(submitted, words);
}

#[tokio::test]
async fn a_cancel_or_a_lost_shell_during_the_wait_ends_the_hold_and_retires_the_frame() {
    let scratch = Scratch::new("screen-hold-words-cancel");
    let mut brain = test_support::brain(&scratch, "");
    let mut rig = crate::supervise::fixture::start::<crate::screen::Holds>();
    brain.holds.screen = Some(Arc::new(HoldClient::new(rig.handle.clone())));
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let far = Instant::now() + Duration::from_secs(60);
    let words = || Event::Decoded(KEY, SttResult::Text("words".into()));
    let generation = Some(Generation(0));

    held(&mut brain, Kind::Screen, capturing(generation, far));
    brain.hold_event(words(), &mut link).unwrap();
    let cancel = ControlToBrain::GestureCancel {
        gesture: KEY.gesture,
    };
    assert!(brain.hold_control(&cancel, &mut link).unwrap());
    assert!(brain.holds.pending.is_none());
    assert!(
        controls(&mut output).contains(&ControlToShell::VoiceHoldStatus {
            gesture: KEY.gesture,
            status: HoldStatus::Cancelled,
        })
    );
    crate::screen::release_next(&mut rig, KEY).await;
    assert!(brain.coordinator.current_screen().is_none());

    held(&mut brain, Kind::Screen, capturing(generation, far));
    brain.hold_event(words(), &mut link).unwrap();
    brain.holds.lost();
    assert!(brain.holds.pending.is_none());
    crate::screen::release_next(&mut rig, KEY).await;
    assert!(brain.coordinator.current_screen().is_none());

    // A changed choice found at the words' deadline is reported as the change, not a timeout.
    held(
        &mut brain,
        Kind::Screen,
        capturing(generation, Instant::now()),
    );
    brain.hold_event(words(), &mut link).unwrap();
    controls(&mut output);
    let hold = brain.holds.pending.as_ref().unwrap();
    hold.cancel.store(true, Ordering::SeqCst);
    brain.hold_event(Event::Deadline, &mut link).unwrap();
    assert!(brain.holds.pending.is_none());
    assert!(
        controls(&mut output).contains(&ControlToShell::VoiceHoldStatus {
            gesture: KEY.gesture,
            status: HoldStatus::Failed(HoldFailure::ChoiceChanged),
        })
    );
    crate::screen::release_next(&mut rig, KEY).await;
    assert!(brain.coordinator.current_screen().is_none());
    brain.close().await;
}

#[tokio::test]
async fn a_lapse_before_the_frame_closes_a_capturing_part_and_one_after_is_ignored() {
    let scratch = Scratch::new("screen-hold-lapse");
    let mut brain = test_support::brain(&scratch, "");
    let mut rig = crate::supervise::fixture::start::<crate::screen::Holds>();
    brain.holds.screen = Some(Arc::new(HoldClient::new(rig.handle.clone())));
    let (out, _output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let far = Instant::now() + Duration::from_secs(60);
    let lapsed = ControlToBrain::ExclusionLapsed { lease: LEASE };

    held(&mut brain, Kind::Screen, capturing(None, far));
    assert!(brain.hold_control(&lapsed, &mut link).unwrap());
    assert!(matches!(
        part(&brain),
        ScreenPart::Closed(ScreenClass::NotReady)
    ));
    crate::screen::release_next(&mut rig, KEY).await;
    brain.holds.lost();

    held(
        &mut brain,
        Kind::Screen,
        capturing(Some(Generation(0)), far),
    );
    assert!(!brain.hold_control(&lapsed, &mut link).unwrap());
    assert!(matches!(part(&brain), ScreenPart::Capturing { .. }));
    brain.holds.lost();
    crate::screen::release_next(&mut rig, KEY).await;
    brain.close().await;
}

#[tokio::test]
async fn each_setting_closes_only_its_own_holds_pending_part() {
    let scratch = Scratch::new("screen-hold-own-setting");
    let (mut brain, _release, _decoded, _fetch) =
        crate::runtime::tests::holds::input(&scratch, Vec::new(), "not submitted").await;
    let switched = |brain: &mut Brain, op: SettingsOp| {
        let pending = brain.config.stage(op).unwrap();
        pending.write().unwrap();
        brain
            .settings_done((0, None, None, Ok((pending, Ok(())))), None)
            .unwrap();
    };
    let (kind, own, other) = (
        Kind::Screen,
        SettingsOp::SetShowScreen(false),
        SettingsOp::SetScreenHolds(false),
    );
    switched(&mut brain, SettingsOp::SetShowScreen(true));
    switched(&mut brain, SettingsOp::SetScreenHolds(true));
    held(&mut brain, kind, ready());
    switched(&mut brain, other);
    assert!(matches!(part(&brain), ScreenPart::Ready(_)), "{kind:?}");
    switched(&mut brain, own);
    assert!(matches!(part(&brain), ScreenPart::Discarded), "{kind:?}");
    brain.holds.lost();
    brain.close().await;
}

#[tokio::test]
async fn a_release_for_a_hold_whose_choice_changed_captures_nothing() {
    let scratch = Scratch::new("screen-hold-release-cancelled");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let g = KEY.gesture;
    assert!(brain.hold_control(&recognized(g), &mut link).unwrap());
    assert!(matches!(part(&brain), ScreenPart::Armed));
    controls(&mut output);
    let hold = brain.holds.pending.as_ref().unwrap();
    hold.cancel.store(true, Ordering::SeqCst);
    assert!(
        brain
            .hold_control(&release(g, 100, 200, 2), &mut link)
            .unwrap()
    );
    assert_eq!(controls(&mut output), [failed(g)]);
    assert!(matches!(
        part(&brain),
        ScreenPart::Closed(ScreenClass::NotReady)
    ));
    brain.holds.lost();
    brain.close().await;
}

#[tokio::test]
async fn a_display_release_requires_the_armed_recipient_once_prepared() {
    use kumochi_protocol::message::Effort;

    let scratch = Scratch::new("screen-hold-prepared-recipient");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let (sol, other) = image_recipients(&mut brain);
    assert!(matches!(
        brain.display_gate(Some((other.connection, &other.model))),
        ScreenHolds::On { .. }
    ));
    let (out, mut output) = mpsc::channel(16);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let refused_release = eligible(release(KEY.gesture, 100, 200, 2), brain.holds.notice);

    for prepared in [None, Some(other)] {
        held(&mut brain, Kind::Screen, ScreenPart::Armed);
        let notice = brain.holds.notice;
        let hold = brain.holds.pending.as_mut().unwrap();
        hold.armed_notice = notice;
        hold.snapshot.as_mut().unwrap().defaults.choice = prepared;
        assert!(brain.hold_control(&refused_release, &mut link).unwrap());
        assert_eq!(controls(&mut output), [failed(KEY.gesture)]);
        assert!(matches!(
            part(&brain),
            ScreenPart::Closed(ScreenClass::NotReady)
        ));
        assert!(brain.hold_control(&refused_release, &mut link).unwrap());
        assert_eq!(controls(&mut output), [failed(KEY.gesture)]);
        brain.holds.lost();
    }

    held(&mut brain, Kind::Screen, ScreenPart::Armed);
    let notice = brain.holds.notice;
    let hold = brain.holds.pending.as_mut().unwrap();
    hold.armed_notice = notice;
    hold.snapshot.as_mut().unwrap().defaults.choice = Some(ModelChoice {
        effort: Effort::High,
        ..sol
    });
    let allowed_release = eligible(release(KEY.gesture, 300, 400, 1), brain.holds.notice);
    assert!(brain.hold_control(&allowed_release, &mut link).unwrap());
    assert_eq!(controls(&mut output).len(), 0);
    let (_, request) = rig.next().await;
    assert!(matches!(request, Request::Display { excluded: 400, ink, .. } if ink.0.len() == 1));
    brain.holds.lost();
    crate::screen::release_next(&mut rig, KEY).await;
    brain.close().await;
}

#[tokio::test]
async fn a_picture_sealed_before_preparation_is_not_paired_to_a_different_recipient() {
    let scratch = Scratch::new("screen-hold-recipient-sealed");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (_, other) = image_recipients(&mut brain);
    let (out, mut output) = mpsc::channel(16);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    let generation = Some(Generation(0));
    held(
        &mut brain,
        Kind::Screen,
        capturing(generation, Instant::now() + MAX_TTL),
    );
    brain.holds.debt = None;
    let hold = brain.holds.pending.as_mut().unwrap();
    let mut snapshot = hold.snapshot.take().unwrap();
    snapshot.defaults.choice = Some(other);
    hold.audio = None;
    hold.ask = None;
    brain
        .hold_event(
            answer(generation, Outcome::Sealed(ScreenContext::fixture(JPEG))),
            &mut link,
        )
        .unwrap();
    assert!(matches!(part(&brain), ScreenPart::Ready(_)));
    brain.hold_prepared(KEY, Ok(snapshot), &mut link).unwrap();
    assert_eq!(
        controls(&mut output),
        [ControlToShell::VoiceHoldStatus {
            gesture: KEY.gesture,
            status: HoldStatus::Admitted,
        }]
    );
    assert!(matches!(part(&brain), ScreenPart::Ready(_)));
    assert!(matches!(
        brain.holds.submit_screen(),
        Some(Screen::PictureNotIncluded(ScreenClass::NotReady))
    ));
    assert!(brain.holds.submit_screen().is_none());
    brain.holds.lost();
    brain.close().await;
}

#[tokio::test]
async fn a_screen_hold_reads_only_show_screen_at_recognition_release_and_the_run() {
    let scratch = Scratch::new("screen-hold-key-rule");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let sol = brain.config.view().default_model.clone().unwrap();
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    // (show_screen, screen_holds, gesture): only the first decides each step.
    for (show, window, gesture) in [(false, true, 40), (true, false, 41)] {
        brain.holds.debt = None;
        brain.holds.high = 0;
        set(&mut brain, SettingsOp::SetShowScreen(show));
        set(&mut brain, SettingsOp::SetScreenHolds(window));
        brain.screen_holds_changed(&mut link).unwrap();
        let offer = brain.holds.notice;
        let g = GestureId(gesture);
        assert!(
            brain
                .hold_control(&eligible(recognized(g), offer), &mut link)
                .unwrap()
        );
        assert_eq!(
            matches!(part(&brain), ScreenPart::Armed),
            show,
            "{show}: {:?}",
            part(&brain)
        );
        if show {
            prepared(&mut brain);
        }
        controls(&mut output);
        assert!(
            brain
                .hold_control(&eligible(release(g, 100, 200, 2), offer), &mut link)
                .unwrap()
        );
        if show {
            assert_eq!(controls(&mut output).len(), 0);
            assert!(matches!(part(&brain), ScreenPart::Capturing { .. }));
            let (_id, request) = rig.next().await;
            assert!(matches!(request, Request::Display { .. }), "{request:?}");
            brain.holds.lost();
            crate::screen::release_next(&mut rig, key(gesture)).await;
        } else {
            assert_eq!(controls(&mut output), [failed(g)]);
            assert!(matches!(part(&brain), ScreenPart::None));
            brain.holds.lost();
        }
        // The run's own gate, on a thread pinned to a model that can see.
        held(&mut brain, Kind::Screen, ready());
        brain.holds.debt = None;
        let hold = brain.holds.pending.as_mut().unwrap();
        let mut snapshot = hold.snapshot.take().unwrap();
        snapshot.defaults.choice = Some(sol.clone());
        hold.audio = None;
        hold.ask = None;
        brain.hold_prepared(KEY, Ok(snapshot), &mut link).unwrap();
        let screen = &brain.holds.pending.as_ref().unwrap().screen;
        if show {
            assert!(matches!(screen, ScreenPart::Ready(_)), "{screen:?}");
        } else {
            assert!(matches!(screen, ScreenPart::Discarded), "{screen:?}");
        }
        brain.holds.lost();
    }
    brain.close().await;
}

/// `message` bringing `revision` as its first input's eligibility.
pub(in crate::runtime) fn eligible(
    mut message: ControlToBrain,
    revision: Option<kumochi_protocol::message::NoticeRevision>,
) -> ControlToBrain {
    if let ControlToBrain::HoldRecognized { notice, .. }
    | ControlToBrain::ScreenHoldRecognized { notice, .. }
    | ControlToBrain::ScreenRelease { notice, .. } = &mut message
    {
        *notice = revision;
    }
    message
}

/// The `ChatGPT` sign-in `tag`, as the coordinator hears it.
pub(super) fn signed_in(brain: &Brain, tag: u64) -> crate::coordinator::Input {
    use kumochi_protocol::message::ConnectionKind;

    let kind = ConnectionKind::ChatGpt;
    let Availability::Ready(ready) = brain.coordinator.availability_of(kind) else {
        panic!("a ready fixture");
    };
    crate::coordinator::Input::Engines(
        kind,
        Availability::Ready(crate::coordinator::Ready {
            connection: crate::context::ConnectionTag(tag),
            trusted_draw: false,
            ..ready.clone()
        }),
    )
}

/// A screen hold that brings no eligibility from its first input, or one the brain has since
/// revised, arms nothing, and its release captures nothing.
#[tokio::test]
async fn a_screen_hold_without_its_current_eligibility_captures_nothing() {
    use kumochi_protocol::message::NoticeRevision;
    for (n, revision) in [None, Some(NoticeRevision::FIRST.next())]
        .into_iter()
        .enumerate()
    {
        let scratch = Scratch::new(&format!("screen-hold-ineligible-{n}"));
        let (mut brain, _rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(64);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        brain.screen_holds_changed(&mut link).unwrap();
        controls(&mut output);
        let g = KEY.gesture;
        let recognition = eligible(recognized(g), revision);
        assert!(brain.hold_control(&recognition, &mut link).unwrap());
        assert!(!matches!(part(&brain), ScreenPart::Armed), "{revision:?}");
        controls(&mut output);
        let released = eligible(release(g, 100, 200, 0), revision);
        assert!(brain.hold_control(&released, &mut link).unwrap());
        assert_eq!(controls(&mut output), [failed(g)], "{revision:?}");
        assert!(!matches!(part(&brain), ScreenPart::Capturing { .. }));
        brain.holds.lost();
        brain.close().await;
    }
}

/// A new sign-in between a screen hold's recognition and its release, for the same model,
/// captures nothing.
#[tokio::test]
async fn a_new_sign_in_between_recognition_and_release_captures_nothing() {
    let scratch = Scratch::new("screen-hold-new-sign-in");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.coordinator.handle(signed_in(&brain, 7)).unwrap();
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let g = KEY.gesture;
    let first = brain.holds.notice;
    assert!(
        brain
            .hold_control(&eligible(recognized(g), first), &mut link)
            .unwrap()
    );
    assert!(matches!(part(&brain), ScreenPart::Armed));
    prepared(&mut brain);
    brain.coordinator.handle(signed_in(&brain, 8)).unwrap();
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let released = eligible(release(g, 100, 200, 0), first);
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert_eq!(controls(&mut output), [failed(g)]);
    assert!(!matches!(part(&brain), ScreenPart::Capturing { .. }));
    brain.holds.lost();
    brain.close().await;
}

/// A screen hold on the main thread under the current offer, its recipient read as the offered
/// model: one capture, and a repeated release starts no second.
#[tokio::test]
async fn a_screen_hold_under_its_current_eligibility_captures() {
    use kumochi_protocol::message::NoticeRevision;
    let scratch = Scratch::new("screen-hold-eligible");
    let (mut brain, mut rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let g = KEY.gesture;
    let first = Some(NoticeRevision::FIRST);
    let mut recognition = eligible(recognized(g), first);
    if let ControlToBrain::ScreenHoldRecognized { thread, .. } = &mut recognition {
        *thread = Some(brain.config.view().main_thread);
    }
    assert!(brain.hold_control(&recognition, &mut link).unwrap());
    assert!(matches!(part(&brain), ScreenPart::Armed));
    prepared(&mut brain);
    controls(&mut output);
    let released = eligible(release(g, 100, 200, 0), first);
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert_eq!(controls(&mut output).len(), 0);
    assert!(matches!(part(&brain), ScreenPart::Capturing { .. }));
    let (_id, request) = rig.next().await;
    assert!(matches!(request, Request::Display { .. }), "{request:?}");
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert_eq!(controls(&mut output).len(), 0);
    assert!(matches!(part(&brain), ScreenPart::Capturing { .. }));
    brain.holds.lost();
    crate::screen::release_next(&mut rig, KEY).await;
    brain.close().await;
}

/// The retired window hold captures nothing, whatever eligibility it brings, and its lease ends.
#[tokio::test]
async fn a_retired_window_hold_captures_nothing_and_ends_its_lease() {
    use kumochi_protocol::message::NoticeRevision;
    for (n, revision) in [None, Some(NoticeRevision::FIRST.next())]
        .into_iter()
        .enumerate()
    {
        let scratch = Scratch::new(&format!("window-hold-ineligible-{n}"));
        let (mut brain, _rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(64);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        brain.screen_holds_changed(&mut link).unwrap();
        controls(&mut output);
        let g = KEY.gesture;
        let window = ControlToBrain::HoldRecognized {
            gesture: g,
            thread: None,
            selection: 1,
            pointer: PhysicalPoint([5, 5]),
            lease: LEASE,
            t_qpc: 1,
            notice: revision,
        };
        assert!(brain.hold_control(&window, &mut link).unwrap());
        assert_eq!(controls(&mut output), [failed(g)], "{revision:?}");
        assert!(matches!(part(&brain), ScreenPart::None), "{revision:?}");
        brain.holds.lost();
        brain.close().await;
    }
}

/// A release that comes before the hold's recipient is read starts no capture, though the hold
/// is under its current offer: the recipient may be another model's.
#[tokio::test]
async fn a_release_before_its_recipient_is_read_captures_nothing() {
    let scratch = Scratch::new("screen-hold-unprepared");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    let g = KEY.gesture;
    assert!(brain.hold_control(&recognized(g), &mut link).unwrap());
    assert!(matches!(part(&brain), ScreenPart::Armed));
    controls(&mut output);
    assert!(
        brain
            .hold_control(&release(g, 100, 200, 0), &mut link)
            .unwrap()
    );
    assert_eq!(controls(&mut output), [failed(g)]);
    assert!(matches!(
        part(&brain),
        ScreenPart::Closed(ScreenClass::NotReady)
    ));
    brain.holds.lost();
    brain.close().await;
}

/// A pin set on the hold's thread while its recipient is read, even one set back, ends the whole
/// hold: the read in flight never lets a capture start.
#[tokio::test]
async fn a_pin_moved_while_the_recipient_is_read_ends_the_hold_without_a_capture() {
    let scratch = Scratch::new("screen-hold-pin-moved");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (sol, other) = image_recipients(&mut brain);
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let (g, main) = (KEY.gesture, brain.config.view().main_thread);
    let mut recognition = eligible(recognized(g), brain.holds.notice);
    if let ControlToBrain::ScreenHoldRecognized { thread, .. } = &mut recognition {
        *thread = Some(main);
    }
    assert!(brain.hold_control(&recognition, &mut link).unwrap());
    assert!(matches!(part(&brain), ScreenPart::Armed));
    let hold = brain.holds.pending.as_ref().unwrap();
    let key = hold.key;
    let Ok(StoreOp::ReadHold(read)) = brain.coordinator.prepare_hold(
        key,
        Some(main),
        1,
        brain.snapshot(Origin::Kumo),
        Arc::clone(&hold.cancel),
    ) else {
        panic!("no hold read");
    };
    for choice in [other, sol] {
        brain.hold_fence(&Input::ThreadOp(ThreadOp::SetModel {
            request: 1,
            thread: main,
            choice: Some(choice),
        }));
    }
    controls(&mut output);
    brain
        .hold_prepared(key, Ok(read.snapshot), &mut link)
        .unwrap();
    assert_eq!(
        controls(&mut output),
        [ControlToShell::VoiceHoldStatus {
            gesture: g,
            status: HoldStatus::Failed(HoldFailure::ChoiceChanged),
        }]
    );
    assert!(brain.holds.pending.is_none());
    let released = eligible(release(g, 100, 200, 0), brain.holds.notice);
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert_eq!(controls(&mut output), [failed(g)]);
    brain.close().await;
}

/// A hold armed under one offer and released with the brain's newer revision for the same model,
/// as a restamped release would carry, captures nothing: only the armed revision releases.
#[tokio::test]
async fn a_release_restamped_with_a_newer_offer_than_its_arm_captures_nothing() {
    let scratch = Scratch::new("screen-hold-restamped");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.coordinator.handle(signed_in(&brain, 7)).unwrap();
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let g = KEY.gesture;
    let first = brain.holds.notice;
    assert!(
        brain
            .hold_control(&eligible(recognized(g), first), &mut link)
            .unwrap()
    );
    prepared(&mut brain);
    brain.coordinator.handle(signed_in(&brain, 8)).unwrap();
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let newer = brain.holds.notice;
    assert!(newer.is_some() && newer != first);
    assert!(matches!(part(&brain), ScreenPart::Armed));
    let released = eligible(release(g, 100, 200, 0), newer);
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert_eq!(controls(&mut output), [failed(g)]);
    assert!(!matches!(part(&brain), ScreenPart::Capturing { .. }));
    brain.holds.lost();
    brain.close().await;
}

/// The connected shell's settings change, taken as the brain takes it.
pub(super) fn taken(brain: &mut Brain, link: &mut Link<'_, '_>, op: SettingsOp) {
    assert_eq!(
        brain.control_frame(
            ControlToBrain::Settings(op),
            0,
            link,
            &mut None,
            &mut crate::runtime::preview::PreviewWork::default()
        ),
        Ok(None)
    );
}

/// A fresh screen hold `gesture` under `notice` arms nothing, and its release captures nothing;
/// it goes on as voice, and `why` is what its turn will say of the screen.
fn captures_nothing(
    brain: &mut Brain,
    link: &mut Link<'_, '_>,
    output: &mut mpsc::Receiver<Vec<u8>>,
    gesture: u32,
    notice: Option<kumochi_protocol::message::NoticeRevision>,
    why: Option<ScreenClass>,
) {
    let refused = |part: &ScreenPart| match part {
        ScreenPart::None => why.is_none(),
        ScreenPart::Closed(class) => why == Some(*class),
        _ => false,
    };
    let g = GestureId(gesture);
    brain.holds.debt = None;
    assert!(
        brain
            .hold_control(&eligible(recognized(g), notice), link)
            .unwrap()
    );
    assert!(refused(part(brain)), "{gesture}: {:?}", part(brain));
    controls(output);
    assert!(
        brain
            .hold_control(&eligible(release(g, 100, 200, 2), notice), link)
            .unwrap()
    );
    assert_eq!(controls(output), [failed(g)], "{gesture}");
    assert!(refused(part(brain)), "{gesture}: {:?}", part(brain));
    brain.holds.lost();
}

/// Show-screen Off closes display admission as it's taken, through a save ahead of it, its own
/// save, a new connection and an On queued behind it: a fresh hold under the old offer or the
/// current one arms and captures nothing. A refused save opens it again at once under a new
/// offer; a saved Off keeps it closed until the On is saved. The old offer never comes back, and
/// voice holds go on throughout.
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one Off through its queue, a reconnect and its save, in order"
)]
async fn show_screen_off_closes_display_admission_until_its_save_fails() {
    use crate::runtime::settings::{Gate, written};
    for (ahead, save) in [
        (false, Gate::Panic),
        (true, Gate::Panic),
        (false, Gate::Write),
        (true, Gate::Write),
    ] {
        let refused = matches!(save, Gate::Panic);
        let case = format!("ahead={ahead} refused={refused}");
        let scratch = Scratch::new(&format!("screen-hold-off-pending-{ahead}-{refused}"));
        let (mut brain, mut rig, _keep) = desk(&scratch).await;
        let (out, mut output) = mpsc::channel(64);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        brain.screen_holds_changed(&mut link).unwrap();
        let old = brain.holds.notice;
        controls(&mut output);
        let first = brain.hold_config_write();
        if ahead {
            taken(&mut brain, &mut link, SettingsOp::SetTaskbar(true));
        }
        taken(&mut brain, &mut link, SettingsOp::SetShowScreen(false));
        taken(&mut brain, &mut link, SettingsOp::SetShowScreen(true));
        assert_eq!(
            gates(&mut output),
            [ScreenHolds::Off(ScreenOff::TurnedOff)],
            "{case}"
        );
        assert!(brain.hold_to_talk_enabled(), "{case}");
        captures_nothing(&mut brain, &mut link, &mut output, 50, old, None);
        let current = brain.holds.notice;
        captures_nothing(&mut brain, &mut link, &mut output, 51, current, None);
        let held = if ahead {
            let own = brain.hold_config_write();
            first.send(Gate::Write).unwrap();
            let done = written(&mut brain.config_write).await;
            brain.settings_done(done, Some(&mut link)).unwrap();
            brain.screen_holds_changed(&mut link).unwrap();
            captures_nothing(&mut brain, &mut link, &mut output, 52, old, None);
            own
        } else {
            first
        };
        brain.epoch += 1;
        brain.holds.opened();
        brain.screen_holds_changed(&mut link).unwrap();
        assert_eq!(
            gates(&mut output),
            [ScreenHolds::Off(ScreenOff::TurnedOff)],
            "{case}"
        );
        captures_nothing(&mut brain, &mut link, &mut output, 1, old, None);
        let current = brain.holds.notice;
        captures_nothing(&mut brain, &mut link, &mut output, 2, current, None);
        held.send(save).unwrap();
        let done = written(&mut brain.config_write).await;
        brain.settings_done(done, Some(&mut link)).unwrap();
        brain.screen_holds_changed(&mut link).unwrap();
        assert_eq!(brain.show_screen_enabled(), refused, "{case}");
        if !refused {
            captures_nothing(&mut brain, &mut link, &mut output, 3, old, None);
            let current = brain.holds.notice;
            captures_nothing(&mut brain, &mut link, &mut output, 4, current, None);
        }
        while brain.config_write.is_some() {
            let done = written(&mut brain.config_write).await;
            brain.settings_done(done, Some(&mut link)).unwrap();
        }
        brain.screen_holds_changed(&mut link).unwrap();
        let fresh = brain.holds.notice;
        assert!(
            matches!(gates(&mut output).last(), Some(ScreenHolds::On { revision, .. }) if Some(*revision) == fresh),
            "{case}"
        );
        assert_ne!(fresh, old, "{case}");
        captures_nothing(
            &mut brain,
            &mut link,
            &mut output,
            5,
            old,
            Some(ScreenClass::NotReady),
        );
        let g = GestureId(6);
        brain.holds.debt = None;
        assert!(
            brain
                .hold_control(&eligible(recognized(g), fresh), &mut link)
                .unwrap()
        );
        assert!(matches!(part(&brain), ScreenPart::Armed), "{case}");
        prepared(&mut brain);
        controls(&mut output);
        assert!(
            brain
                .hold_control(&eligible(release(g, 100, 200, 2), fresh), &mut link)
                .unwrap()
        );
        assert!(
            matches!(part(&brain), ScreenPart::Capturing { .. }),
            "{case}"
        );
        let (_id, request) = rig.next().await;
        assert!(matches!(request, Request::Display { .. }), "{request:?}");
        brain.holds.lost();
        crate::screen::release_next(
            &mut rig,
            HoldKey {
                epoch: brain.epoch,
                gesture: g,
            },
        )
        .await;
        brain.close().await;
    }
}

/// The shell's ask for `choice`'s offer, or the default's, as the brain takes it, and its one
/// answer.
fn ask(
    brain: &mut Brain,
    link: &mut Link<'_, '_>,
    output: &mut mpsc::Receiver<Vec<u8>>,
    choice: Option<&ModelChoice>,
) -> ScreenHolds {
    let asked = choice.map(|choice| ScreenRecipient {
        connection: choice.connection,
        slug: choice.model.clone(),
    });
    assert!(
        brain
            .hold_control(&ControlToBrain::ScreenOfferFor(asked), link)
            .unwrap()
    );
    let messages = controls(output);
    let [ControlToShell::ScreenOfferAnswered(answer)] = messages.as_slice() else {
        panic!("expected exactly one requested offer: {messages:?}");
    };
    answer.clone()
}

/// `choice` offered as `name` at `revision`.
fn offered(choice: &ModelChoice, name: &str, revision: NoticeRevision) -> ScreenHolds {
    ScreenHolds::On {
        model: kumochi_protocol::message::ModelName::new(name).unwrap(),
        connection: choice.connection,
        slug: choice.model.clone(),
        revision,
    }
}

/// A `ChatGPT` choice of `slug`.
fn chatgpt(slug: &str) -> ModelChoice {
    ModelChoice {
        model: kumochi_protocol::message::ModelSlug::new(slug).unwrap(),
        effort: kumochi_protocol::message::Effort::Low,
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
    }
}

#[tokio::test]
async fn chatgpt_default_and_task_offers_use_the_ready_routes_picture_facts() {
    use crate::context::ConnectionTag;
    use crate::coordinator::Ready;
    use kumochi_protocol::message::{EffortSet, ModelInfo, ModelName, ScreenOff};

    let scratch = Scratch::new("screen-offer-ready");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (default, task) = (chatgpt("gpt-6-sol"), chatgpt("gpt-6-luna"));
    brain
        .coordinator
        .handle(Input::Engines(
            default.connection,
            Availability::Ready(Ready {
                connection: ConnectionTag(7),
                models: [(&default, "GPT-6 Sol"), (&task, "GPT-6 Luna")]
                    .into_iter()
                    .map(|(choice, name)| ModelInfo {
                        slug: choice.model.clone(),
                        display_name: ModelName::new(name).unwrap(),
                        supported_efforts: EffortSet::new([choice.effort]),
                    })
                    .collect(),
                images: Some(vec![task.model.clone()]),
                trusted_draw: false,
            }),
        ))
        .unwrap();
    brain.holds.opened();

    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    let standing = gates(&mut output);
    let inherited = ask(&mut brain, &mut link, &mut output, None);
    let own = ask(&mut brain, &mut link, &mut output, Some(&task));

    let off = ScreenHolds::Off(ScreenOff::ModelCantSee);
    let revision = NoticeRevision::FIRST.next();
    assert_eq!(
        (standing, inherited, own),
        (
            vec![off.clone()],
            off,
            offered(&task, "GPT-6 Luna", revision)
        ),
    );
    held(&mut brain, Kind::Screen, ScreenPart::None);
    brain.hold_arm(KEY, Some(revision)).unwrap();
    assert!(matches!(part(&brain), ScreenPart::Armed));
    assert_eq!(
        brain.holds.pending.as_ref().unwrap().screen_recipient,
        Some((task.connection, task.model)),
    );
    brain.close().await;
}

/// B2. The ask grants nothing: a hold armed under the offer for another seeing model, its thread
/// read as the default, captures nothing and its line is `NotReady`. Mutation: the recipient
/// check passes any choice.
#[tokio::test]
async fn an_ask_for_another_model_than_the_threads_captures_nothing() {
    let scratch = Scratch::new("screen-offer-other-model");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (_, other) = image_recipients(&mut brain);
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    let ScreenHolds::On { revision, .. } = ask(&mut brain, &mut link, &mut output, Some(&other))
    else {
        panic!("the other model sees");
    };
    let g = KEY.gesture;
    assert!(
        brain
            .hold_control(&eligible(recognized(g), Some(revision)), &mut link)
            .unwrap()
    );
    prepared(&mut brain);
    assert!(matches!(part(&brain), ScreenPart::Armed));
    controls(&mut output);
    let released = eligible(release(g, 100, 200, 0), Some(revision));
    assert!(brain.hold_control(&released, &mut link).unwrap());
    assert_eq!(controls(&mut output), [failed(g)]);
    assert!(matches!(
        brain.holds.submit_screen(),
        Some(Screen::PictureNotIncluded(ScreenClass::NotReady))
    ));
    brain.holds.lost();
    brain.close().await;
}

/// B3. Changing either the slug or the route advances the revision, even with equal
/// sign-in tags. Asking for the default again never revives its first notice.
#[tokio::test]
async fn an_ask_that_leaves_and_returns_never_revives_its_first_offer() {
    use crate::coordinator::{PictureRoutes, Ready};
    use kumochi_protocol::message::{ConnectionKind, ModelInfo, ModelName};

    let scratch = Scratch::new("screen-offer-aba");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (sol, other) = image_recipients(&mut brain);
    let cross_route = ModelChoice {
        connection: ConnectionKind::ClaudeCode,
        ..other.clone()
    };
    let name = "Fixture model";
    let tag = 7;
    brain.coordinator.handle(signed_in(&brain, tag)).unwrap();
    brain
        .coordinator
        .set_pictures(PictureRoutes::new(false, true));
    brain
        .coordinator
        .handle(Input::Engines(
            cross_route.connection,
            Availability::Ready(Ready {
                connection: crate::context::ConnectionTag(tag),
                models: vec![ModelInfo {
                    slug: cross_route.model.clone(),
                    display_name: ModelName::new(name).unwrap(),
                    supported_efforts: None,
                }],
                images: Some(vec![cross_route.model.clone()]),
                trusted_draw: false,
            }),
        ))
        .unwrap();
    brain.holds.opened();
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    let first = NoticeRevision::FIRST;
    assert_eq!(gates(&mut output), [offered(&sol, name, first)]);
    let mut revision = first;
    for (target, recipient) in [
        (Some(&other), &other),
        (Some(&cross_route), &cross_route),
        (Some(&other), &other),
        (None, &sol),
    ] {
        revision = revision.next();
        assert_eq!(
            ask(&mut brain, &mut link, &mut output, target),
            offered(recipient, name, revision)
        );
    }
    captures_nothing(
        &mut brain,
        &mut link,
        &mut output,
        21,
        Some(first),
        Some(ScreenClass::NotReady),
    );
    brain.close().await;
}

/// B4. Every ask is answered once, though nothing changed: the same blind model, another blind
/// one, then none. A wake that isn't an ask still sends nothing new. Mutation: let an ask take
/// the unchanged gate's early return.
#[tokio::test]
async fn every_ask_is_answered_once_even_when_nothing_changed() {
    let scratch = Scratch::new("screen-offer-answered");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let luna = chatgpt("gpt-6-luna");
    set(&mut brain, SettingsOp::SetDefaultModel(luna.clone()));
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    assert_eq!(
        gates(&mut output),
        [ScreenHolds::Off(ScreenOff::ModelCantSee)]
    );
    for choice in [Some(&luna), Some(&chatgpt("gpt-6-nova")), None] {
        assert_eq!(
            ask(&mut brain, &mut link, &mut output, choice),
            ScreenHolds::Off(ScreenOff::ModelCantSee),
            "{choice:?}"
        );
    }
    brain.screen_holds_changed(&mut link).unwrap();
    assert!(output.is_empty());
    brain.close().await;
}

/// B5. An ask that moves to a seeing or blind model while a part is armed cannot
/// release that part or report the replacement model's capabilities on the original turn.
#[tokio::test]
async fn an_ask_that_moves_while_a_part_is_armed_releases_nothing() {
    let scratch = Scratch::new("screen-offer-moved");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (_, other) = image_recipients(&mut brain);
    let blind = chatgpt("gpt-6-luna");
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.coordinator.handle(signed_in(&brain, 7)).unwrap();
    for (g, replacement) in [
        (KEY.gesture, &other),
        (GestureId(KEY.gesture.0 + 1), &blind),
    ] {
        let ScreenHolds::On { revision, .. } = ask(&mut brain, &mut link, &mut output, None) else {
            panic!("the default sees");
        };
        let first = Some(revision);
        assert!(
            brain
                .hold_control(&eligible(recognized(g), first), &mut link)
                .unwrap()
        );
        prepared(&mut brain);
        assert!(matches!(part(&brain), ScreenPart::Armed));
        controls(&mut output);
        let answer = ask(&mut brain, &mut link, &mut output, Some(replacement));
        if replacement == &blind {
            assert_eq!(answer, ScreenHolds::Off(ScreenOff::ModelCantSee));
        } else {
            assert_eq!(answer, offered(&other, "Fixture model", revision.next()));
        }
        let released = eligible(release(g, 100, 200, 0), first);
        assert!(brain.hold_control(&released, &mut link).unwrap());
        assert_eq!(controls(&mut output), [failed(g)]);
        assert!(brain.holds.pending.is_some(), "the words go on");
        assert!(matches!(
            brain.holds.submit_screen(),
            Some(Screen::PictureNotIncluded(ScreenClass::NotReady))
        ));
        brain.holds.lost();
    }
    brain.close().await;
}

/// B6. A Claude Code chat under a `ChatGPT` default that isn't ready is offered on Claude Code:
/// a new Claude Code sign-in counts the revision up, a `ChatGPT` sign-in doesn't. Mutation: read
/// the sign-in from the default's route.
#[tokio::test]
async fn an_ask_on_claude_code_follows_its_own_sign_in() {
    use crate::coordinator::{PictureRoutes, Ready};
    use kumochi_protocol::message::{ConnectionKind, ModelInfo, ModelName};

    let scratch = Scratch::new("screen-offer-claude");
    let (mut brain, _release, _decoded, _fetch) =
        crate::runtime::tests::holds::input(&scratch, Vec::new(), "not submitted").await;
    let rig = crate::supervise::fixture::start::<crate::screen::Holds>();
    brain.holds.screen = Some(Arc::new(HoldClient::new(rig.handle.clone())));
    brain.holds.display_capture = true;
    set(&mut brain, SettingsOp::SetShowScreen(true));
    set(
        &mut brain,
        SettingsOp::SetDefaultModel(chatgpt("gpt-6-sol")),
    );
    let seen = ModelChoice {
        connection: ConnectionKind::ClaudeCode,
        ..chatgpt("seen")
    };
    brain
        .coordinator
        .set_pictures(PictureRoutes::new(false, true));
    let claude = |tag| {
        Input::Engines(
            ConnectionKind::ClaudeCode,
            Availability::Ready(Ready {
                connection: crate::context::ConnectionTag(tag),
                models: vec![ModelInfo {
                    slug: seen.model.clone(),
                    display_name: ModelName::new("Seen").unwrap(),
                    supported_efforts: None,
                }],
                images: Some(vec![seen.model.clone()]),
                trusted_draw: false,
            }),
        )
    };
    brain.coordinator.handle(claude(5)).unwrap();
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    assert_eq!(gates(&mut output), [ScreenHolds::Off(ScreenOff::NotReady)]);
    let first = NoticeRevision::FIRST.next();
    assert_eq!(
        ask(&mut brain, &mut link, &mut output, Some(&seen)),
        offered(&seen, "Seen", first)
    );
    brain.coordinator.handle(signed_in(&brain, 7)).unwrap();
    brain.screen_holds_changed(&mut link).unwrap();
    assert_eq!(gates(&mut output), []);
    brain.coordinator.handle(claude(6)).unwrap();
    brain.screen_holds_changed(&mut link).unwrap();
    assert_eq!(gates(&mut output), [offered(&seen, "Seen", first.next())]);
    brain.close().await;
}

/// B7. A new connection's first offer is the default's, whatever the last one asked. Mutation:
/// keep the ask across `opened`.
#[tokio::test]
async fn a_new_connections_first_offer_is_the_defaults() {
    let scratch = Scratch::new("screen-offer-reconnect");
    let (mut brain, _rig, _keep) = desk(&scratch).await;
    let (out, mut output) = mpsc::channel(64);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready_notify = Notify::new();
    let mut tap = Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
    brain.screen_holds_changed(&mut link).unwrap();
    controls(&mut output);
    assert_eq!(
        ask(
            &mut brain,
            &mut link,
            &mut output,
            Some(&chatgpt("gpt-6-luna"))
        ),
        ScreenHolds::Off(ScreenOff::ModelCantSee)
    );
    brain.holds.opened();
    brain.screen_holds_changed(&mut link).unwrap();
    assert_eq!(
        gates(&mut output),
        [offered(
            &chatgpt("gpt-6-sol"),
            "GPT-6 Sol",
            NoticeRevision::FIRST
        )]
    );
    brain.close().await;
}

/// A hold the shell sends as voice, since its model can't see, is stored with that reason while the
/// setting is on, on this computer or in the cloud, and as a plain turn once it's off, even if it
/// went off during the hold. Mutations: keep the reason to a hold that began with the screen; store
/// it with the setting off; leave it on a hold whose setting went off.
#[tokio::test]
async fn a_hold_whose_model_cant_see_is_stored_with_why_while_the_setting_is_on() {
    use crate::connections::local::{endpoint::LoopbackEndpoint, named};
    use kumochi_protocol::message::{Effort, HeldScreen, LocalModelId, PageEventKind};

    let local = (
        LoopbackEndpoint::for_tests("127.0.0.1:1"),
        LocalModelId::new("m").unwrap(),
    );
    let on_this_computer = ModelChoice {
        model: named(local.0, &local.1).slug,
        effort: Effort::Low,
        connection: ConnectionKind::LocalChat,
    };
    let cant_see = PageEventKind::HeldTurn {
        screen: HeldScreen::NotIncluded(ScreenClass::ModelCantSee),
    };
    for (index, (choice, [starts, ends], kind)) in [
        (on_this_computer.clone(), [true, true], cant_see.clone()),
        (chatgpt("gpt-6-luna"), [true, true], cant_see),
        (
            on_this_computer.clone(),
            [false, false],
            PageEventKind::User,
        ),
        (on_this_computer, [true, false], PageEventKind::User),
        (chatgpt("gpt-6-sol"), [true, true], PageEventKind::User),
    ]
    .into_iter()
    .enumerate()
    {
        let scratch = Scratch::new("hold-model-cant-see");
        let (mut brain, _rig, _keep) = desk(&scratch).await;
        brain.set_local_server(Some(local.clone())).unwrap();
        set(&mut brain, SettingsOp::SetShowScreen(starts));
        let (out, _output) = mpsc::channel(64);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
        recording(&mut brain);
        brain.holds.debt = None;
        let hold = brain.holds.pending.as_mut().unwrap();
        let mut snapshot = hold.snapshot.take().unwrap();
        snapshot.defaults.choice = Some(choice);
        (hold.audio, hold.ask) = (None, None);
        brain.hold_prepared(KEY, Ok(snapshot), &mut link).unwrap();
        if starts && !ends {
            set(&mut brain, SettingsOp::SetShowScreen(false));
            brain.show_screen_off(Some(&mut link)).unwrap();
        }
        let words = Event::Decoded(KEY, SttResult::Text("words".into()));
        brain.hold_event(words, &mut link).unwrap();
        assert!(brain.holds.pending.is_none(), "case {index}");
        brain.close().await;
        let store = crate::store::Store::open(&scratch.db()).unwrap();
        let (rows, _) = store.pages().events_page(ThreadId(2), None, 10).unwrap();
        let kinds: Vec<_> = rows.into_iter().map(|row| row.kind).collect();
        assert_eq!(kinds, [kind], "case {index}");
    }
}

/// A screen hold begun under an offer the brain has since replaced captures nothing, and its turn is
/// stored with why. With the setting off it's a plain turn, even if it's on again before the hold's
/// model is read. Mutations: only log the refused arm; store a reason whatever the setting says.
#[tokio::test]
async fn a_screen_hold_under_a_replaced_offer_is_stored_with_why_unless_the_setting_is_off() {
    use kumochi_protocol::message::{HeldScreen, PageEventKind};

    let not_ready = PageEventKind::HeldTurn {
        screen: HeldScreen::NotIncluded(ScreenClass::NotReady),
    };
    for (off, kind) in [(false, not_ready), (true, PageEventKind::User)] {
        let scratch = Scratch::new("screen-hold-replaced-offer");
        let (mut brain, _rig, _keep) = desk(&scratch).await;
        let (out, _output) = mpsc::channel(64);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready_notify = Notify::new();
        let mut tap = Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready_notify, &mut tap);
        link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
        brain.coordinator.handle(signed_in(&brain, 7)).unwrap();
        brain.screen_holds_changed(&mut link).unwrap();
        let old = brain.holds.notice;
        brain.coordinator.handle(signed_in(&brain, 8)).unwrap();
        set(&mut brain, SettingsOp::SetShowScreen(!off));
        brain.screen_holds_changed(&mut link).unwrap();
        assert_ne!(brain.holds.notice, old, "off={off}");
        brain.holds.debt = None;
        let begun = eligible(recognized(KEY.gesture), old);
        assert!(brain.hold_control(&begun, &mut link).unwrap());
        set(&mut brain, SettingsOp::SetShowScreen(true));
        prepared(&mut brain);
        let hold = brain.holds.pending.as_mut().unwrap();
        let (key, snapshot) = (hold.key, hold.snapshot.take().unwrap());
        (hold.audio, hold.ask) = (None, None);
        brain.hold_prepared(key, Ok(snapshot), &mut link).unwrap();
        let words = Event::Decoded(key, SttResult::Text("words".into()));
        brain.hold_event(words, &mut link).unwrap();
        assert!(brain.holds.pending.is_none(), "off={off}");
        brain.close().await;
        let store = crate::store::Store::open(&scratch.db()).unwrap();
        let (rows, _) = store.pages().events_page(ThreadId(2), None, 10).unwrap();
        let kinds: Vec<_> = rows.into_iter().map(|row| row.kind).collect();
        assert_eq!(kinds, [kind], "off={off}");
    }
}
