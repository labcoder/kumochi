//! A held picture may be marked only after durable authorization and a transport write attempt.

use kumochi_protocol::message::{
    DeliveryProof, ErrorKey, HeldScreen, HistoryFailure, HistoryFailureCause,
};

use super::*;
use crate::coordinator::{LeaseId, ScreenGrantRefusal};
use crate::store::UnsentScreen;

/// The lease `effects` grant.
fn lease_of(effects: &[Effect]) -> LeaseId {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Grant(lease) => Some(*lease),
            _ => None,
        })
        .expect("a grant")
}

fn sent() -> Effect {
    Effect::HoldScreen {
        hold: KEY,
        outcome: HeldScreen::Screen,
    }
}

fn marked() -> Effect {
    Effect::Store(StoreOp::SentScreen { run: R })
}

fn refreshed() -> Effect {
    Effect::EventsChanged {
        hold: KEY,
        thread: T,
    }
}

fn ask(core: &Coordinator) -> Input {
    Input::SendReady {
        key: SendKey::Build(engine_key(core, R)),
        hold: None,
    }
}

fn pictured() -> Coordinator {
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let first = engine_key(&core, R);
    assert_eq!(starts(&core.handle(screened(first, &[T, B])).unwrap()), 1);
    core
}

fn awaiting_grant() -> (Coordinator, LeaseId) {
    let mut core = pictured();
    let effects = core.handle(ask(&core)).unwrap();
    let [
        Effect::Store(StoreOp::GrantScreen { lease }),
        Effect::ArmSendDeadline { lease: timer, .. },
    ] = effects.as_slice()
    else {
        panic!("a store write and its deadline, no transport grant: {effects:?}")
    };
    assert_eq!(lease, timer);
    assert!(core.leases.is_empty());
    assert_eq!(core.current.live().unwrap().progress.first_grant, None);
    (core, *lease)
}

fn granted() -> (Coordinator, LeaseId) {
    let (mut core, lease) = awaiting_grant();
    let effects = core
        .handle(Input::ScreenGrantStored {
            lease,
            result: Ok(()),
        })
        .unwrap();
    assert_eq!(
        told(&effects),
        Vec::<&Effect>::new(),
        "nothing at the grant"
    );
    (core, lease_of(&effects))
}

const B: ThreadId = ThreadId(2);

#[test]
fn a_granted_send_that_wrote_nothing_clears_the_mark_with_the_terminal_write() {
    let (mut core, lease) = granted();
    assert_eq!(
        core.handle(Input::SendUnsent { lease }).unwrap(),
        [Effect::Store(StoreOp::RestoreScreen { run: R })]
    );
    let effects = ended(&mut core, 4);
    assert_eq!(forgotten(&effects), [R]);
    assert_eq!(told(&effects), Vec::<&Effect>::new());
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Store(StoreOp::EndRun {
            screen: Some(UnsentScreen::Unsent),
            ..
        })
    )));
}

#[test]
fn only_a_send_that_may_have_written_marks_the_turn_s_picture_sent() {
    let (mut core, lease) = granted();
    let unsent = core.handle(Input::SendUnsent { lease }).unwrap();
    assert!(!unsent.contains(&marked()), "{unsent:?}");
    let again = lease_of(&sending(&mut core));
    assert_eq!(
        core.handle(Input::SendSettled { lease: again }).unwrap(),
        [sent(), marked(), refreshed()]
    );
}

#[test]
fn a_send_that_may_have_written_tells_once_and_no_later_send_clears_the_mark() {
    let (mut core, lease) = granted();
    assert_eq!(
        core.handle(Input::SendSettled { lease }).unwrap(),
        [sent(), marked(), refreshed()]
    );
    assert_eq!(core.handle(Input::SendSettled { lease }), Err(Stale));
    let again = lease_of(&core.handle(ask(&core)).unwrap());
    assert_ne!(again, lease);
    assert_eq!(core.handle(Input::SendUnsent { lease: again }).unwrap(), []);
    let effects = ended(&mut core, 4);
    assert_eq!(forgotten(&effects), []);
    assert_eq!(told(&effects), Vec::<&Effect>::new());
}

#[test]
fn a_connection_lost_before_authorization_ack_is_not_sent_and_cannot_be_regranted() {
    let (mut core, lease) = awaiting_grant();
    let effects = core
        .handle(Input::Engines(
            ConnectionKind::ChatGpt,
            Availability::Unavailable(ErrorKey::SessionEnded.into()),
        ))
        .unwrap();
    assert!(effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::Store(StoreOp::EndRun {
                screen: Some(UnsentScreen::Unsent),
                end: RunEnd::Failed(Failure::Connection(HistoryFailure {
                    cause: HistoryFailureCause::ChatGptSignIn,
                    delivery: DeliveryProof::NotSent,
                })),
                ..
            })
        )
    }));
    assert_eq!(
        core.handle(Input::ScreenGrantStored {
            lease,
            result: Ok(()),
        }),
        Err(Stale)
    );
}

#[test]
fn withdrawal_while_authorizing_rechecks_the_picture_after_commit() {
    let (mut core, lease) = awaiting_grant();
    assert_eq!(
        withdrawals(&core.handle(Input::ShowScreenOff).unwrap()),
        [R]
    );
    let effects = core
        .handle(Input::ScreenGrantStored {
            lease,
            result: Ok(()),
        })
        .unwrap();
    assert!(effects.contains(&Effect::Rebuild(lease.key)));
    assert!(effects.iter().all(|effect| !matches!(
        effect,
        Effect::Grant(_) | Effect::Store(StoreOp::SentScreen { .. })
    )));
    assert!(core.leases.is_empty());
    assert_eq!(core.current_run(), None);
}

#[test]
fn a_picture_capability_lost_and_restored_while_authorizing_still_withholds_the_picture() {
    let (mut core, lease) = awaiting_grant();
    let Availability::Ready(ready) = core.availability_of(ConnectionKind::ChatGpt).clone() else {
        panic!("ready route");
    };
    let mut no_images = ready.clone();
    no_images.images = Some(Vec::new());
    for catalog in [no_images, ready] {
        core.handle(Input::Engines(
            ConnectionKind::ChatGpt,
            Availability::Ready(catalog),
        ))
        .unwrap();
    }
    let effects = core
        .handle(Input::ScreenGrantStored {
            lease,
            result: Ok(()),
        })
        .unwrap();
    assert!(effects.contains(&Effect::Rebuild(lease.key)));
    assert!(effects.contains(&Effect::Store(StoreOp::CantSeeScreen { run: R })));
    assert!(core.leases.is_empty());
    assert_eq!(core.current.live().unwrap().progress.first_grant, None);
}

#[test]
fn a_failed_or_expired_authorization_retires_the_ask_without_a_transport_lease() {
    for expired in [false, true] {
        let (mut core, lease) = awaiting_grant();
        let input = if expired {
            Input::SendDeadline { lease }
        } else {
            Input::ScreenGrantStored {
                lease,
                result: Err(ScreenGrantRefusal::Store),
            }
        };
        let effects = core.handle(input).unwrap();
        assert!(effects.contains(&Effect::Rebuild(lease.key)));
        assert_eq!(forgotten(&effects), [R]);
        let expected = if expired {
            Failure::Engine
        } else {
            Failure::Store
        };
        assert!(effects.iter().any(|effect| matches!(effect,
            Effect::Store(StoreOp::EndRun { end: RunEnd::Failed(failure), .. })
            if *failure == expected)));
        assert!(core.leases.is_empty());
        assert!(!core.transport_failed);
        assert_eq!(
            core.handle(Input::ScreenGrantStored {
                lease,
                result: Ok(()),
            }),
            Err(Stale)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_held_picture_grant_keeps_the_original_deadline_after_the_store_wait() {
    use std::time::Duration;
    use tokio::time::Instant;

    for delay in [Duration::from_secs(3), Duration::from_secs(10)] {
        let mut core = pictured();
        let hold = Duration::from_secs(10);
        let until = Instant::now() + hold;
        let key = SendKey::Build(engine_key(&core, R));
        let effects = core
            .handle(Input::SendReady {
                key,
                hold: Some(hold),
            })
            .unwrap();
        let [
            Effect::Store(StoreOp::GrantScreen { lease }),
            Effect::ArmSendDeadlineAt { at, .. },
        ] = effects.as_slice()
        else {
            panic!("authorization: {effects:?}")
        };
        assert_eq!(*at, until);
        tokio::time::advance(delay).await;
        let effects = core
            .handle(Input::ScreenGrantStored {
                lease: *lease,
                result: Ok(()),
            })
            .unwrap();
        if delay == hold {
            assert!(effects.contains(&Effect::Rebuild(key)));
            assert!(core.leases.is_empty(), "the expired ask never got a lease");
        } else {
            let lease = lease_of(&effects);
            assert!(effects.contains(&Effect::ArmSendDeadlineAt { lease, at: until }));
        }
    }
}

#[test]
fn a_send_that_wrote_nothing_hands_the_picture_to_the_next_grant_without_a_clear() {
    let (mut core, lease) = granted();
    let mut effects = core.handle(Input::SendUnsent { lease }).unwrap();
    let again = sending(&mut core);
    let next = lease_of(&again);
    effects.extend(again);
    effects.extend(core.handle(Input::SendSettled { lease: next }).unwrap());
    effects.extend(ended(&mut core, 4));
    assert_eq!(forgotten(&effects), []);
    assert_eq!(withdrawals(&effects), []);
    assert_eq!(told(&effects), [&sent()]);
}

#[test]
fn a_failed_lease_s_late_settlement_settles_its_picture_once_and_nothing_else() {
    for unsent in [true, false] {
        let (mut core, lease) = granted();
        assert_eq!(
            core.handle(Input::Delete {
                thread: B,
                after_turns: 0,
                resend: false,
            })
            .unwrap()
            .iter()
            .filter(|effect| matches!(effect, Effect::Store(StoreOp::Delete { .. })))
            .count(),
            0,
            "held by the lease"
        );
        let due = core.handle(Input::SendDeadline { lease }).unwrap();
        assert_eq!(forgotten(&due), [], "a deadline proves nothing");
        assert_eq!(told(&due), Vec::<&Effect>::new());
        let settle = || {
            if unsent {
                Input::SendUnsent { lease }
            } else {
                Input::SendSettled { lease }
            }
        };
        let late = core.handle(settle()).unwrap();
        let expected = if unsent {
            vec![
                Effect::Store(StoreOp::RepairScreen {
                    run: R,
                    correction: UnsentScreen::Unsent,
                }),
                refreshed(),
            ]
        } else {
            vec![sent(), marked(), refreshed()]
        };
        assert_eq!(late, expected, "unsent: {unsent}");
        assert_eq!(core.handle(settle()).unwrap(), [], "unsent: {unsent}");
        assert!(core.transport_failed, "unsent: {unsent}");
        assert_eq!(core.leases.len(), 1, "the failed lease stays: {unsent}");
    }
}

#[test]
fn withdrawing_while_a_send_carries_the_picture_waits_for_that_send() {
    let (mut core, lease) = granted();
    assert_eq!(withdrawals(&core.handle(Input::ShowScreenOff).unwrap()), []);
    let unsent = core.handle(Input::SendUnsent { lease }).unwrap();
    assert_eq!(
        unsent[..2],
        [
            Effect::Store(StoreOp::RepairScreen {
                run: R,
                correction: UnsentScreen::Withdrawn
            }),
            refreshed()
        ]
    );
    assert_eq!(withdrawals(&unsent), [R]);
    assert_eq!(told(&unsent), Vec::<&Effect>::new());
    let (mut core, lease) = granted();
    assert_eq!(
        core.handle(Input::SendSettled { lease }).unwrap(),
        [sent(), marked(), refreshed()]
    );
    let mut effects = core.handle(Input::ShowScreenOff).unwrap();
    effects.extend(ended(&mut core, 4));
    assert_eq!(withdrawals(&effects), []);
    assert_eq!(forgotten(&effects), []);
}

#[test]
fn an_old_send_that_wrote_nothing_clears_only_its_own_stopped_run() {
    let (mut core, lease) = granted();
    let stopped = ended(&mut core, 1);
    assert_eq!(forgotten(&stopped), [], "a Stop proves nothing");
    core.handle(Input::RunStored { run: R }).unwrap();
    core.submit_hold(prepared(&core, Some(T)), "again".into(), Some(image()))
        .unwrap();
    let next = core
        .current_run()
        .expect("the next held run, carrying the same kind of picture");
    assert_ne!(next, R);
    assert_eq!(
        core.handle(Input::SendUnsent { lease }).unwrap(),
        [
            Effect::Store(StoreOp::RepairScreen {
                run: R,
                correction: UnsentScreen::Unsent
            }),
            refreshed()
        ]
    );
    assert_eq!(core.current_run(), Some(next));
}

/// An attached image's run, built once for the model it was pinned to.
fn attached_run() -> Coordinator {
    use crate::context::{PictureRecipient, Route};
    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(0),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), attached_image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    assert_eq!(starts(&core.handle(typed_build(&core)).unwrap()), 1);
    core
}

/// An attached image's first send waits for its durable grant: the store write goes first with
/// no transport grant, the grant only after its ack, and a send that may have written marks the
/// turn's picture sent. Mutation: count only a desktop capture as pictured at the build.
#[test]
fn an_attached_image_s_first_send_waits_for_its_durable_grant() {
    let mut core = attached_run();
    let effects = core.handle(ask(&core)).unwrap();
    let [
        Effect::Store(StoreOp::GrantScreen { lease }),
        Effect::ArmSendDeadline { .. },
    ] = effects.as_slice()
    else {
        panic!("a store write and its deadline, no transport grant: {effects:?}")
    };
    assert!(core.leases.is_empty());
    let granted = core
        .handle(Input::ScreenGrantStored {
            lease: *lease,
            result: Ok(()),
        })
        .unwrap();
    let lease = lease_of(&granted);
    let settled = core.handle(Input::SendSettled { lease }).unwrap();
    assert!(settled.contains(&marked()), "{settled:?}");
}

/// An attached image's run whose first send holds its transport grant.
fn attached_granted() -> (Coordinator, LeaseId) {
    let mut core = attached_run();
    let lease = match core.handle(ask(&core)).unwrap().as_slice() {
        [Effect::Store(StoreOp::GrantScreen { lease }), ..] => *lease,
        effects => panic!("no grant asked: {effects:?}"),
    };
    let granted = core
        .handle(Input::ScreenGrantStored {
            lease,
            result: Ok(()),
        })
        .unwrap();
    (core, lease_of(&granted))
}

/// An attached image whose model stops taking it after a send may have carried it ends its run
/// with the image's own warning, never the screenshot's. Mutation: give it the screenshot's line.
#[test]
fn an_attached_image_lost_after_a_send_ends_with_its_own_warning() {
    let (mut core, lease) = attached_granted();
    core.handle(Input::SendSettled { lease }).unwrap();
    let Input::Engines(kind, Availability::Ready(mut blind)) =
        held_catalog("captured", Effort::Low)
    else {
        unreachable!()
    };
    blind.images = Some(Vec::new());
    let mut effects = core
        .handle(Input::Engines(kind, Availability::Ready(blind)))
        .unwrap();
    core.build(R, 2, &mut effects);
    effects.extend(core.handle(typed_build(&core)).unwrap_or_default());
    assert!(started(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        super::super::routes::failure(&effects),
        Some(ErrorKey::ImageStopped.into()),
        "{effects:?}"
    );
}

/// An attached image's send stopped by its own lease with no cause recorded, as a lapsed send
/// deadline stops one, ends with the image's own warning, not the transport's screenshot line.
/// Mutation: leave the reason to the transport.
#[test]
fn an_attached_image_s_withheld_send_ends_with_its_own_warning() {
    use crate::connections::model::error::Failure;
    use crate::engines::{EngineFailure, Finish, TurnEvent};
    let (mut core, _) = attached_granted();
    let withheld = TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(Failure::Withheld)));
    let ended = core.handle(engine(engine_key(&core, R), withheld)).unwrap();
    assert_eq!(
        super::super::routes::failure(&ended),
        Some(ErrorKey::ImageStopped.into()),
        "{ended:?}"
    );
}

/// How many times `effects` make a turn the cloud's.
fn reached(effects: &[Effect]) -> usize {
    let written = |effect: &&Effect| matches!(effect, Effect::Store(StoreOp::ReachedCloud { .. }));
    effects.iter().filter(written).count()
}

fn captured() -> kumochi_protocol::message::ScreenRecipient {
    kumochi_protocol::message::ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("captured").unwrap(),
    }
}

/// A turn whose words for a local model were sent on to `captured` with a `picked` picture.
fn sent_on_with(picked: crate::coordinator::Picked) -> Coordinator {
    use crate::coordinator::{Audience, Picked};
    let mut core = ready_for("captured");
    let mut picture = typed_picture(&core, Some(T));
    picture.sent_on = Some(captured());
    if picked == Picked::File {
        picture.screen = attached_image();
    }
    picture.picked = picked;
    let begun = core.handle(Input::TypedPicture(Box::new(picture))).unwrap();
    assert!(
        begun.iter().any(|effect| matches!(
            effect,
            Effect::Store(StoreOp::BeginTurn { audience: Audience::SentOn(only), written: true, .. })
                if *only == captured()
        )),
        "{begun:?}"
    );
    assert_eq!(reached(&begun), 0);
    core
}

/// Words for a local model sent on to a cloud model with a picture, the screen's or a file's, are
/// written as only that model's, and are the cloud's only once a request carrying them may have been
/// written. Asking the store for its grant isn't it, and nor is that grant, a picture lost, a stop,
/// another turn or a lost shell before it. Mutations: write either picture's words as anyone's; mark
/// them when the store is asked, or at the grant.
#[test]
fn a_picture_s_words_sent_on_are_the_clouds_only_once_they_may_have_gone() {
    use crate::coordinator::Picked;

    type Cut = (&'static str, fn() -> Input);

    let cuts: [Cut; 4] = [
        ("blind", || {
            let Input::Engines(kind, Availability::Ready(mut blind)) =
                held_catalog("captured", Effort::Low)
            else {
                unreachable!()
            };
            blind.images = Some(Vec::new());
            Input::Engines(kind, Availability::Ready(blind))
        }),
        ("stopped", || Input::Stop {
            run: R,
            revealed: Vec::new(),
        }),
        ("replaced", || Input::Turn {
            turn: 4,
            thread: Some(T),
            text: "now".into(),
        }),
        ("shell lost", || Input::ShellLost),
    ];
    for picked in [Picked::File, Picked::Screen] {
        for (name, cut) in cuts {
            for at in 0..4 {
                let mut core = sent_on_with(picked);
                let mut effects = Vec::new();
                let mut lease = None;
                if at > 0 {
                    effects.extend(core.handle(Input::TurnStored { run: R }).unwrap());
                }
                let first = (at > 0).then(|| engine_key(&core, R));
                if at > 1 {
                    effects.extend(core.handle(typed_build(&core)).unwrap());
                }
                if at > 2 {
                    let asked = core.handle(ask(&core)).unwrap();
                    lease = asked.iter().find_map(|effect| match effect {
                        Effect::Store(StoreOp::GrantScreen { lease }) => Some(*lease),
                        _ => None,
                    });
                    assert!(lease.is_some(), "{asked:?}");
                    effects.extend(asked);
                }
                effects.extend(core.handle(cut()).unwrap());
                if let Some(first) = first {
                    let key = SendKey::Build(first);
                    let late = Input::SendReady { key, hold: None };
                    effects.extend(core.handle(late).unwrap_or_default());
                }
                if let Some(lease) = lease {
                    let result = Ok(());
                    let stored = Input::ScreenGrantStored { lease, result };
                    effects.extend(core.handle(stored).unwrap_or_default());
                }
                assert_eq!(reached(&effects), 0, "{picked:?} {name} at {at}");
                assert!(
                    !(effects.iter()).any(|effect| matches!(effect, Effect::Grant(_))),
                    "{picked:?} {name} at {at}"
                );
            }
        }

        let mut core = sent_on_with(picked);
        core.handle(Input::TurnStored { run: R }).unwrap();
        core.handle(typed_build(&core)).unwrap();
        let asked = core.handle(ask(&core)).unwrap();
        assert_eq!(reached(&asked), 0, "{picked:?}: only asked");
        let Some(Effect::Store(StoreOp::GrantScreen { lease })) = asked.first() else {
            panic!("no grant asked: {asked:?}")
        };
        let (lease, result) = (*lease, Ok(()));
        let granted = core
            .handle(Input::ScreenGrantStored { lease, result })
            .unwrap();
        assert_eq!(reached(&granted), 0, "{picked:?}: only granted");
        let lease = lease_of(&granted);
        let sent = core.handle(Input::SendSettled { lease }).unwrap();
        let marked = StoreOp::ReachedCloud {
            run: R,
            to: captured(),
        };
        assert!(sent.contains(&Effect::Store(marked)), "{sent:?}");
        assert_eq!(reached(&sent), 1);
    }
}
