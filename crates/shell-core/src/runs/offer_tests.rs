use std::time::{Duration, Instant};

use kumochi_protocol::message::{NoticeRevision, ScreenHolds, ScreenOff, ScreenRecipient};

use super::*;

const FIRST: NoticeRevision = NoticeRevision::FIRST;

fn own(name: &ModelName) -> ScreenTarget<'_> {
    ScreenTarget::Model {
        connection: LUNA.connection,
        slug: &LUNA.model,
        name: Some(name),
        own: true,
    }
}

fn on(choice: &ModelChoice, revision: NoticeRevision) -> ScreenHolds {
    ScreenHolds::On {
        model: ModelName::new("Brain name").unwrap(),
        connection: choice.connection,
        slug: choice.model.clone(),
        revision,
    }
}

fn ask(runs: &mut Runs, target: ScreenTarget<'_>, now: Instant) -> Option<ControlToBrain> {
    let mut sent = None;
    runs.screen_ask(target, now, |message| {
        sent = Some(message);
        true
    });
    sent
}

fn luna_ask() -> ControlToBrain {
    ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
        connection: LUNA.connection,
        slug: LUNA.model.clone(),
    }))
}

#[test]
fn only_the_answer_to_this_cycle_can_establish_an_own_offer() {
    let now = Instant::now();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    let revision = FIRST.next().next();
    for moved in [false, true] {
        let mut runs = ready();
        runs.set_screen_holds(on(&LUNA, FIRST));
        assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
        if moved {
            runs.observe_screen_target(on_sol(&name));
            runs.observe_screen_target(target);
        }
        // The same anonymous prefix can be a capability loss and recovery in flight.
        for update in [
            ScreenHolds::Off(ScreenOff::ModelCantSee),
            on(&LUNA, revision),
        ] {
            runs.set_screen_holds(update);
            assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
            assert_eq!(runs.screen_holds(), None);
            assert_eq!(ask(&mut runs, target, now), None);
        }
        runs.screen_answered(1, target, on(&LUNA, revision), now);
        if moved {
            assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
            assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
            runs.screen_answered(1, target, on(&LUNA, revision), now);
        }
        let brain = ModelName::new("Brain name").unwrap();
        assert_eq!(runs.screen_notice(target), ScreenNotice::On(&brain));
        assert_eq!(ask(&mut runs, target, now), None);
        let gesture = GestureId(1);
        assert_eq!(
            runs.begin_screen_hold(gesture, 9, target, Some(revision)),
            Ok(ControlToBrain::ScreenHoldRecognized {
                gesture,
                thread: Some(ThreadId(1)),
                selection: 1,
                t_qpc: 9,
                notice: Some(revision),
            })
        );
        runs.set_screen_holds(ScreenHolds::On {
            model: name.clone(),
            connection: LUNA.connection,
            slug: LUNA.model.clone(),
            revision,
        });
        assert_eq!(runs.screen_notice(target), ScreenNotice::On(&name));
        assert!(matches!(
            runs.screen_release(gesture, target, release()),
            Some(ControlToBrain::ScreenRelease { notice: Some(sent), .. }) if sent == revision
        ));
        assert_eq!(runs.screen_release(gesture, target, release()), None);
    }
}

#[test]
fn an_obsolete_default_answer_and_an_own_update_cannot_settle_the_return_to_a() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let a = own(&name);
    let b = on_sol(&name);
    assert_eq!(ask(&mut runs, a, now), Some(luna_ask()));
    runs.screen_answered(1, a, on(&LUNA, FIRST), now);
    assert_eq!(
        ask(&mut runs, b, now),
        Some(ControlToBrain::ScreenOfferFor(None))
    );
    assert_eq!(ask(&mut runs, a, now), None);
    let off = ScreenHolds::Off(ScreenOff::ModelCantSee);
    let returned = on(&LUNA, FIRST.next().next());
    runs.set_screen_holds(off.clone());
    runs.set_screen_holds(returned.clone());
    assert_eq!(runs.screen_notice(a), ScreenNotice::NotReady);
    assert_eq!(ask(&mut runs, a, now), None);
    runs.screen_answered(1, a, off, now);
    assert_eq!(runs.screen_notice(a), ScreenNotice::NotReady);
    assert_eq!(ask(&mut runs, a, now), Some(luna_ask()));
    runs.set_screen_holds(returned.clone());
    assert_eq!(runs.screen_notice(a), ScreenNotice::NotReady);
    runs.screen_answered(1, a, returned, now);
    assert_eq!(
        runs.screen_notice(a),
        ScreenNotice::On(&ModelName::new("Brain name").unwrap())
    );
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 9, a, Some(FIRST)),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(1),
            thread: Some(ThreadId(1)),
            selection: 1,
        })
    );
}

#[test]
fn an_obsolete_global_refusal_drains_without_replacing_the_live_broadcast() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    runs.observe_screen_target(ScreenTarget::Unsettled);
    runs.set_screen_holds(ScreenHolds::Off(ScreenOff::TurnedOff));
    assert_eq!(runs.screen_notice(target), ScreenNotice::TurnedOff);
    runs.screen_answered(1, target, ScreenHolds::Off(ScreenOff::Unsupported), now);
    assert_eq!(runs.screen_notice(target), ScreenNotice::TurnedOff);
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
}

/// A typed-only answer offers its own model to typed messages and reads as the switch for holds
/// and for any other target, and a hold under it stays voice only. Mutations: read it as `On` for
/// a hold; keep it across a move; drop the switch's refusal with it.
#[test]
fn a_typed_only_offer_is_for_its_own_model_and_never_for_a_hold() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let brain = ModelName::new("Brain name").unwrap();
    let target = own(&name);
    let typed_only = ScreenHolds::TypedOnly {
        model: brain.clone(),
        connection: LUNA.connection,
        slug: LUNA.model.clone(),
        revision: FIRST,
    };
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    runs.set_screen_holds(typed_only.clone());
    assert_eq!(runs.typed_screen_notice(target), ScreenNotice::NotReady);
    assert!(runs.screen_answered(1, target, typed_only.clone(), now));
    assert_eq!(runs.typed_screen_notice(target), ScreenNotice::On(&brain));
    runs.set_screen_holds(typed_only);
    assert_eq!(runs.typed_screen_notice(target), ScreenNotice::On(&brain));
    assert_eq!(runs.screen_notice(target), ScreenNotice::TurnedOff);
    let gesture = GestureId(1);
    assert_eq!(
        runs.begin_screen_hold(gesture, 9, target, Some(FIRST)),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture,
            thread: Some(ThreadId(1)),
            selection: 1,
        })
    );
    let default = on_sol(&name);
    runs.observe_screen_target(default);
    assert_eq!(runs.typed_screen_notice(default), ScreenNotice::NotReady);
    assert!(runs.holds_turned_off());
}

/// With the switch off, a typed message hears its own model's reason while a hold hears the
/// switch, and a switch that isn't known to be off is the reason for both. Mutations: tell a typed
/// message the switch for a model's reason; keep one model's reason for another target.
#[test]
fn a_typed_message_hears_why_its_own_model_cant_take_the_screen() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    let blind = ScreenHolds::TypedOff(ScreenOff::ModelCantSee);
    assert!(runs.screen_answered(1, target, blind, now));
    assert_eq!(
        runs.typed_screen_notice(target),
        ScreenNotice::ModelCantSee(&name)
    );
    assert_eq!(runs.screen_notice(target), ScreenNotice::TurnedOff);
    let default = on_sol(&name);
    runs.observe_screen_target(default);
    assert_eq!(runs.typed_screen_notice(default), ScreenNotice::NotReady);
    assert_eq!(runs.screen_notice(default), ScreenNotice::TurnedOff);
    runs.set_screen_holds(ScreenHolds::Off(ScreenOff::TurnedOff));
    assert_eq!(runs.typed_screen_notice(default), ScreenNotice::TurnedOff);
}

#[test]
fn another_route_or_slug_never_answers_and_only_a_correlated_off_names_the_model() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    for wrong in [&*KEYED, &*SOL] {
        assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
        runs.screen_answered(1, target, on(wrong, FIRST), now);
        assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
        runs.set_screen_holds(on(&LUNA, FIRST));
        assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    }
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    let off = ScreenHolds::Off(ScreenOff::ModelCantSee);
    runs.screen_answered(1, target, off.clone(), now);
    assert_eq!(
        runs.screen_notice(target),
        ScreenNotice::ModelCantSee(&name)
    );
    assert_eq!(ask(&mut runs, target, now), None);
    let default = on_sol(&name);
    assert_eq!(runs.screen_notice(default), ScreenNotice::NotReady);
    assert_eq!(
        ask(&mut runs, default, now),
        Some(ControlToBrain::ScreenOfferFor(None))
    );
    runs.set_screen_holds(off);
    assert_eq!(runs.screen_notice(default), ScreenNotice::NotReady);
    runs.set_screen_holds(on(&SOL, FIRST));
    assert_eq!(runs.screen_notice(default), ScreenNotice::NotReady);
    runs.screen_answered(1, default, on(&SOL, FIRST), now);
    assert_eq!(
        runs.screen_notice(default),
        ScreenNotice::On(&ModelName::new("Brain name").unwrap())
    );
    assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    assert_eq!(ask(&mut runs, default, now), None);
}

#[test]
fn a_refused_enqueue_can_retry_but_an_expired_request_must_drain() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    for skip in [
        ScreenTarget::OwnModel,
        ScreenTarget::Unsettled,
        on_sol(&name),
    ] {
        assert_eq!(ask(&mut runs, skip, now), None);
    }
    runs.screen_ask(target, now, |message| {
        assert_eq!(message, luna_ask());
        false
    });
    let retry = now + MODEL_READ_RETRY;
    assert_eq!(runs.screen_ask_due(), Some(retry));
    runs.screen_answered(1, target, on(&LUNA, FIRST), now);
    assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    let before_retry = retry.checked_sub(Duration::from_nanos(1)).unwrap();
    assert_eq!(ask(&mut runs, target, before_retry), None);
    assert_eq!(ask(&mut runs, target, retry), Some(luna_ask()));
    let due = retry + MODEL_READ_TIME;
    assert_eq!(runs.screen_ask_due(), Some(due));
    assert_eq!(ask(&mut runs, target, due), None);
    assert_eq!(runs.screen_ask_due(), None);
    assert_eq!(ask(&mut runs, target, due + MODEL_READ_TIME), None);
    runs.screen_answered(1, target, on(&LUNA, FIRST), due + MODEL_READ_TIME);
    assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    let again = due + MODEL_READ_TIME;
    assert_eq!(ask(&mut runs, target, again), Some(luna_ask()));
    // A reply at the deadline is already too late, even without a timer wake first.
    let end = again + MODEL_READ_TIME;
    runs.screen_answered(1, target, on(&LUNA, FIRST), end);
    assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    assert_eq!(ask(&mut runs, target, end), Some(luna_ask()));
    let before = (end + MODEL_READ_TIME)
        .checked_sub(Duration::from_nanos(1))
        .unwrap();
    runs.screen_answered(1, target, on(&LUNA, FIRST), before);
    assert_eq!(runs.screen_holds(), Some(&on(&LUNA, FIRST)));
}

#[test]
fn an_old_pairs_answer_cannot_drain_the_new_pairs_request() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    let now = now + MODEL_READ_TIME;
    assert_eq!(ask(&mut runs, target, now), None);
    runs.disconnected();
    assert_eq!(runs.screen_ask_due(), None);
    assert_eq!(ask(&mut runs, target, now), None);
    runs.connected(2);
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    runs.screen_answered(1, target, on(&LUNA, FIRST), now);
    assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    assert_eq!(ask(&mut runs, target, now), None);
    runs.screen_answered(2, target, on(&LUNA, FIRST), now);
    assert_eq!(runs.screen_holds(), Some(&on(&LUNA, FIRST)));
    runs.connected(3);
    assert_eq!(runs.screen_holds(), None);
    runs.set_screen_holds(on(&LUNA, FIRST));
    assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
}

#[test]
fn losing_the_target_or_its_offer_is_final_before_the_first_release_check() {
    let now = Instant::now();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    let gesture = GestureId(1);
    for loss in [
        None,
        Some(on(&KEYED, FIRST)),
        Some(on(&SOL, FIRST)),
        Some(on(&LUNA, FIRST.next())),
        Some(ScreenHolds::Off(ScreenOff::ModelCantSee)),
    ] {
        let mut runs = ready();
        assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
        runs.screen_answered(1, target, on(&LUNA, FIRST), now);
        runs.begin_screen_hold(gesture, 9, target, Some(FIRST))
            .unwrap();
        if let Some(state) = loss {
            runs.set_screen_holds(state);
        } else {
            runs.observe_screen_target(ScreenTarget::Unsettled);
        }
        let line = Some(ScreenLine::NotIncluded(ScreenClass::NotReady));
        assert_eq!(runs.hold_screen_line(), line);
        runs.set_screen_holds(on(&LUNA, FIRST));
        assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
        assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
        runs.screen_answered(1, target, on(&LUNA, FIRST), now);
        assert_eq!(
            runs.screen_notice(target),
            ScreenNotice::On(&ModelName::new("Brain name").unwrap())
        );
        assert!(!runs.releases_screen(gesture, target));
        assert_eq!(runs.screen_release(gesture, target, release()), None);
        assert_eq!(runs.hold_screen_line(), line);
    }
}

/// A Gate scoped to the default admits no own-model request: the own ask is never sent and
/// stays inert, while the default is still asked as `None`. Mutation: send the own ask under
/// a scoped Gate, which the brain reads as a broken pair.
#[test]
fn a_scoped_gate_asks_only_for_the_default() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    let mut sent = Vec::new();
    runs.screen_ask_for::<true>(target, now, |message| {
        sent.push(message);
        true
    });
    assert!(sent.is_empty(), "an own ask would end a scoped pair");
    assert_eq!(runs.screen_ask_due(), None, "it stays inert");
    let default = on_sol(&name);
    runs.screen_ask_for::<true>(default, now, |message| {
        assert_eq!(message, ControlToBrain::ScreenOfferFor(None));
        true
    });
    assert!(runs.screen_ask_due().is_some(), "the default is asked");
    runs.screen_answered(1, default, on(&SOL, FIRST), now);
    assert!(matches!(runs.screen_notice(default), ScreenNotice::On(_)));
}

/// Only this pair's ordered answer, before its deadline, is accepted; every other reply is
/// drained without speaking for the screen. Mutation: accept any reply on the pair.
#[test]
fn only_an_ordered_answer_before_its_deadline_is_accepted() {
    let now = Instant::now();
    let mut runs = ready();
    let name = ModelName::new("Catalog name").unwrap();
    let target = own(&name);
    let off = ScreenHolds::Off(ScreenOff::TurnedOff);
    assert!(
        !runs.screen_answered(1, target, off.clone(), now),
        "nothing was asked"
    );
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    assert!(
        !runs.screen_answered(2, target, off.clone(), now),
        "another pair's reply"
    );
    runs.observe_screen_target(ScreenTarget::Unsettled);
    assert!(
        !runs.screen_answered(1, target, off, now),
        "the target moved away: drained, not accepted"
    );
    assert_eq!(ask(&mut runs, target, now), Some(luna_ask()));
    let deadline = now + MODEL_READ_TIME;
    assert!(
        !runs.screen_answered(1, target, on(&LUNA, FIRST), deadline),
        "at the deadline it is too late"
    );
    assert_eq!(ask(&mut runs, target, deadline), Some(luna_ask()));
    let before = deadline + Duration::from_nanos(1);
    assert!(runs.screen_answered(1, target, on(&LUNA, FIRST), before));
    assert_eq!(runs.screen_holds(), Some(&on(&LUNA, FIRST)));
}

/// A read the pair's queue refused retries at its deadline, so the owner has a wake even while
/// the queue stays full; it is no screen target move, so a quiet settle doesn't resolve the
/// catalog again for it. Mutation: count a read or its retry as a move.
#[test]
fn a_refused_read_is_retried_at_its_deadline_without_moving_the_screen_epoch() {
    let now = Instant::now();
    let mut runs = ready();
    let epoch = runs.screen_epoch();
    let read = runs.model_read(now).expect("a read is owed");
    runs.model_unsent(&read, now);
    assert_eq!(
        runs.screen_epoch(),
        epoch,
        "a refused read changes no target"
    );
    let retry = now + MODEL_READ_RETRY;
    assert_eq!(runs.model_due(), Some(retry), "the retry is a wake");
    assert_eq!(runs.model_read(now), None, "not before the deadline");
    assert_eq!(
        runs.model_read(retry),
        Some(ControlToBrain::ReadModel {
            request: 2,
            thread: ThreadId(1),
        }),
        "the read is retried at the deadline"
    );
    assert_eq!(runs.screen_epoch(), epoch);
}
