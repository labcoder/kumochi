//! The capture exclusion's lease as the pump drives it: the UI thread's replies are the test's,
//! and every failure is followed by valid input that must not grant or release anything.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{CaptureFailure, Incarnation, LeaseGeneration};
use kumochi_render::fixture::{self, Asked};
use kumochi_render::{HostEnd, HostFailure, HostId, OpenFailure, Report as StageReport, RequestId};

use super::*;
use crate::drawing::tests::{staged, system_dark};
use crate::platform::capture::{Op, Reply, Stand};

const HOLD: CaptureFor = CaptureFor::Gesture(GestureId(7));
const ADMITTED: Admission = Admission::Screen(TalkHeld([None; 4]), None);
/// The acquire's bound and the lease's lifetime, written out so a change shows here.
const BOUND: Duration = Duration::from_millis(250);
const LIFETIME: Duration = Duration::from_secs(3);
/// The slots this shell has windows in.
const COVERED: [Slot; 3] = [Slot::Dock, Slot::Proxy, Slot::Text];

type Out = (Ask, Option<Held>);

/// A shell connected on generation 1 with its dock bound and placed, and what it sends.
pub(super) fn connected(now: Instant) -> (Shell, Receiver<ControlToBrain>) {
    connected_on(now, LinkHandle::detached(), CutView::default())
}

/// [`connected`] on `link`, its gates publishing to `cuts`.
pub(super) fn connected_on(
    now: Instant,
    mut link: LinkHandle,
    cuts: CutView,
) -> (Shell, Receiver<ControlToBrain>) {
    let heard = link.record_controls();
    let mut shell = Shell::with_chat(link, chat::Chat::default(), cuts);
    shell.delete_everything = true;
    shell.voice_models = VoiceModels::BOTH;
    shell.devices = voice_settings::Devices::with::<true, true>();
    let wired = Report::wired(&[Role::Surfaces, Role::Keys, Role::Pointer]);
    let bind = shell.start(wired, now).expect("wired");
    let done = |post: &Post| NativeEvent::Receipt(post.request.answer(Outcome::Done));
    assert!(shell.native(done(&bind), now).is_none());
    let place = shell.settings(Position::Center, now).expect("asked");
    assert!(shell.native(done(&place), now).is_none());
    shell.native(NativeEvent::Display(Changed::default()), now);
    assert!(
        shell
            .apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))))
            .is_some()
    );
    shell.owed.clear();
    (shell, heard)
}

/// The asks the pump owes the UI thread, in order, and the instants it must wake at; anything
/// else is dropped.
fn owed(shell: &mut Shell) -> (Vec<Out>, Vec<Instant>) {
    let (mut asks, mut wakes) = (Vec::new(), Vec::new());
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Exclusion(ask, held)) => asks.push((ask, held)),
            Owed::Next(Next::Wake(at)) => wakes.push(at),
            _ => {}
        }
    }
    (asks, wakes)
}

fn asks(shell: &mut Shell) -> Vec<Out> {
    owed(shell).0
}

fn ops(asks: &[Out]) -> Vec<(Op, Slot)> {
    asks.iter().map(|(ask, _)| (ask.op, ask.slot)).collect()
}

fn each(op: Op, slots: &[Slot]) -> Vec<(Op, Slot)> {
    slots.iter().map(|&slot| (op, slot)).collect()
}

fn reply(shell: &mut Shell, (ask, held): Out, reply: Reply, now: Instant) {
    let answer = NativeEvent::Exclusion(Answer { ask, held, reply });
    assert!(shell.native(answer, now).is_none());
}

/// Each snapshot answered as a UI thread with a window in every covered slot answers it, the
/// receipts' lives counted from `base`.
fn read(shell: &mut Shell, snapshots: Vec<Out>, base: u64, now: Instant) {
    for (count, out) in (1..).zip(snapshots) {
        let life = base + count;
        let held = COVERED.contains(&out.0.slot).then_some(Held { life });
        reply(shell, out, Reply::Read(held), now);
    }
}

fn land(shell: &mut Shell, outs: Vec<Out>, now: Instant) {
    for out in outs {
        reply(shell, out, Reply::Done, now);
    }
}

/// Begins `HOLD`'s lease and answers every snapshot, then hands back its excludes.
fn excluding(shell: &mut Shell, base: u64, now: Instant) -> Vec<Out> {
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    let snapshots = asks(shell);
    assert_eq!(
        ops(&snapshots).len(),
        8,
        "every window slot's snapshot; the drawing slot's is answered in place"
    );
    read(shell, snapshots, base, now);
    let excludes = asks(shell);
    assert_eq!(ops(&excludes), each(Op::Exclude, &COVERED));
    excludes
}

fn granted(shell: &mut Shell, base: u64, now: Instant) {
    let excludes = excluding(shell, base, now);
    land(shell, excludes, now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
}

fn tick(shell: &mut Shell, at: Instant) {
    assert!(shell.native(NativeEvent::Tick, at).is_none());
}

fn starting(shell: &mut Shell, base: u64, now: Instant) -> (LeaseGeneration, Changed) {
    granted(shell, base, now);
    shell
        .owed
        .drain(..)
        .find_map(|owed| match owed {
            Owed::Next(Next::Watch(WatchAsk::Start { lease, changed, .. })) => {
                Some((lease, changed))
            }
            _ => None,
        })
        .expect("only the covered lease asks the UI to start listening")
}

#[test]
fn a_watch_denial_is_final_for_screen_release_but_leaves_the_dock_placed() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let (lease, _) = starting(&mut shell, 0, now);
    shell.native(
        NativeEvent::WatchStarted {
            lease,
            started: Err(Unstarted::Gone),
        },
        now,
    );
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    let restore = asks(&mut shell);
    assert_eq!(ops(&restore), each(Op::Restore, &COVERED));
    land(&mut shell, restore, now);
    shell.native(
        NativeEvent::WatchStarted {
            lease,
            started: Ok(()),
        },
        now,
    );
    assert!(!shell.ready_to_release(lease, now));
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::NoWatch)
    );
    assert_eq!(shell.placing.shown(), Shown::At(Position::Center));
    assert_eq!(sent(&heard).len(), 0);
}

/// A start refused only for now, as when a fresh app's first hold found the mouse worker's window
/// not yet published, refuses that lease's release alone: the next lease starts and is ready.
/// Mutation: latch every refused start in `watch_failed`.
#[test]
fn a_start_refused_for_now_refuses_only_its_own_release() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let (lease, _) = starting(&mut shell, 0, now);
    shell.native(
        NativeEvent::WatchStarted {
            lease,
            started: Err(Unstarted::NotNow),
        },
        now,
    );
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    let restore = asks(&mut shell);
    land(&mut shell, restore, now);
    assert!(!shell.ready_to_release(lease, now));
    let (next, _) = starting(&mut shell, 10, now);
    shell.native(
        NativeEvent::WatchStarted {
            lease: next,
            started: Ok(()),
        },
        now,
    );
    assert!(shell.ready_to_release(next, now));
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_revoked_start_cannot_acknowledge_a_later_lease() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let (old, old_bit) = starting(&mut shell, 0, now);
    shell.apply(done(1, HOLD));
    assert!(
        old_bit.is_set(),
        "a start still in the UI queue is cancelled"
    );
    assert!(matches!(
        shell.owed.first(),
        Some(Owed::Next(Next::Watch(WatchAsk::Stop)))
    ));
    let restore = asks(&mut shell);
    land(&mut shell, restore, now);
    let (new, _) = starting(&mut shell, 10, now);
    for started in [Ok(()), Err(Unstarted::Gone)] {
        shell.native(
            NativeEvent::WatchStarted {
                lease: old,
                started,
            },
            now,
        );
        assert!(!shell.ready_to_release(new, now));
    }
    shell.native(
        NativeEvent::WatchStarted {
            lease: new,
            started: Ok(()),
        },
        now,
    );
    shell.native(NativeEvent::ScreenWoke, now);
    assert!(
        shell.ready_to_release(new, now),
        "an old wake carries no change"
    );
    assert!(!shell.ready_to_release(old, now));
    assert!(
        !shell.ready_to_release(new, now + LIFETIME),
        "even before the tick"
    );
    shell.session.as_ref().expect("connected").close();
    assert!(
        !shell.ready_to_release(new, now),
        "even before the disconnect"
    );
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_screen_or_display_change_during_start_refuses_even_before_its_wake() {
    let now = Instant::now();
    for display_change in [false, true] {
        let (mut shell, heard) = connected(now);
        let (lease, bit) = starting(&mut shell, 0, now);
        let changed = if display_change {
            shell.display.as_ref().expect("placed")
        } else {
            &bit
        };
        changed.set();
        shell.native(
            NativeEvent::WatchStarted {
                lease,
                started: Ok(()),
            },
            now,
        );
        assert!(!shell.ready_to_release(lease, now));
        assert_eq!(shell.capture.stand(), Stand::Restoring);
        assert_eq!(ops(&asks(&mut shell)), each(Op::Restore, &COVERED));
        assert_eq!(sent(&heard).len(), 0);
    }
}

#[test]
fn a_new_display_stops_a_listening_watch_before_restoring_its_surfaces() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let (lease, _) = starting(&mut shell, 0, now);
    shell.native(
        NativeEvent::WatchStarted {
            lease,
            started: Ok(()),
        },
        now,
    );
    assert!(shell.ready_to_release(lease, now));
    shell.native(NativeEvent::Display(Changed::default()), now);
    assert!(!shell.ready_to_release(lease, now));
    assert!(matches!(
        shell.owed.first(),
        Some(Owed::Next(Next::Watch(WatchAsk::Stop)))
    ));
    assert_eq!(ops(&asks(&mut shell)), each(Op::Restore, &COVERED));
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_new_display_cancels_written_capture_without_uncovering_its_windows() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let (lease, _) = starting(&mut shell, 0, now);
    shell.native(
        NativeEvent::WatchStarted {
            lease,
            started: Ok(()),
        },
        now,
    );
    assert!(shell.ready_to_release(lease, now));
    shell.capture.publish(lease, 1, HOLD);
    shell.native(NativeEvent::Display(Changed::default()), now);
    assert!(!shell.ready_to_release(lease, now));
    assert!(matches!(
        shell.owed.first(),
        Some(Owed::Next(Next::Watch(WatchAsk::Stop)))
    ));
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    assert_eq!(asks(&mut shell), []);
    assert_eq!(sent(&heard), [ControlToBrain::ExclusionLapsed { lease }]);
    shell.apply(done(1, HOLD));
    assert_eq!(ops(&asks(&mut shell)), each(Op::Restore, &COVERED));
}

/// What the shell sent; a `ScreenRelease` among it fails the test.
fn sent(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    let sent: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
    assert!(
        !sent
            .iter()
            .any(|message| matches!(message, ControlToBrain::ScreenRelease { .. })),
        "nothing is released"
    );
    sent
}

fn done(generation: u64, capture_for: CaptureFor) -> LinkEvent {
    LinkEvent::CaptureDone {
        generation,
        capture_for,
    }
}

#[test]
fn a_hold_s_end_is_refused_without_admission_and_asks_nothing() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    for effect in [
        KeyEffect::Recognized(GestureId(7)),
        KeyEffect::Ended(GestureId(7)),
    ] {
        let keys = NativeEvent::Keys { stamp: 1, effect };
        assert!(shell.native(keys, now).is_none());
    }
    assert!(shell.owed.is_empty(), "no ask and no wake");
    assert_eq!(
        shell.request_capture(HOLD, Admission::NoVoiceOwner, now),
        Err(Refusal::NoAdmission)
    );
    assert_eq!(shell.capture.stand(), Stand::Idle);
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn an_exclude_unanswered_at_the_bound_restores_and_grants_nothing() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    assert!(
        matches!(shell.owed.last(), Some(Owed::Next(Next::Wake(at))) if *at == now + BOUND),
        "the pump wakes at the acquire's bound"
    );
    let snapshots = asks(&mut shell);
    read(&mut shell, snapshots, 0, now);
    let mut excludes = asks(&mut shell);
    let text = excludes.pop().expect("the panel's exclude");
    land(&mut shell, excludes, now);
    let before = (now + BOUND)
        .checked_sub(Duration::from_nanos(1))
        .expect("the instant before the bound");
    tick(&mut shell, before);
    assert_eq!(shell.capture.stand(), Stand::Acquiring);
    assert_eq!(asks(&mut shell).len(), 0);
    tick(&mut shell, now + BOUND);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    let restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    reply(&mut shell, text, Reply::Done, now + BOUND);
    assert_eq!(shell.capture.stand(), Stand::Restoring, "too late to cover");
    land(&mut shell, restores, now + BOUND);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn one_failed_exclude_restores_every_receipt_and_a_late_success_grants_nothing() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let mut excludes = excluding(&mut shell, 0, now);
    let text = excludes.pop().expect("the panel's exclude");
    land(&mut shell, excludes, now);
    reply(&mut shell, text, Reply::Failed, now);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    let restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    reply(&mut shell, text, Reply::Done, now);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    land(&mut shell, restores, now);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn stale_captures_asks_and_receipts_move_nothing() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    let other = CaptureFor::Gesture(GestureId(8));
    for event in [done(1, other), done(2, HOLD)] {
        assert!(shell.apply(event).is_none());
    }
    assert_eq!(
        shell.capture.stand(),
        Stand::Granted,
        "another capture's end"
    );
    let failed = LinkEvent::CaptureFailed {
        generation: 1,
        capture_for: HOLD,
        reason: CaptureFailure::Unavailable,
    };
    assert!(shell.apply(failed).is_none());
    let restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    let old_proxy = restores[1];
    land(&mut shell, restores, now);
    let mut excludes = excluding(&mut shell, 10, now);
    reply(&mut shell, old_proxy, Reply::Done, now);
    reply(&mut shell, old_proxy, Reply::Gone, now);
    let proxy = excludes.remove(1);
    land(&mut shell, excludes, now);
    assert_eq!(
        shell.capture.stand(),
        Stand::Acquiring,
        "the old lease's ask and receipt prove nothing"
    );
    reply(&mut shell, proxy, Reply::Gone, now);
    assert_eq!(
        shell.capture.stand(),
        Stand::Granted,
        "its own receipt's destruction does"
    );
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_window_that_opens_under_a_lease_revokes_it_first() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    assert!(shell.native(NativeEvent::OpenTyping, now).is_none());
    assert_eq!(shell.capture.stand(), Stand::Restoring, "the panel's open");
    let restores = asks(&mut shell);
    land(&mut shell, restores, now);
    assert!(
        shell
            .native(NativeEvent::Typing(TypingEvent::Shown(1)), now)
            .is_none()
    );
    granted(&mut shell, 10, now);
    let place = pick_position(&mut shell, now);
    assert!(matches!(place.request.op, super::Op::Place(_)));
    assert_eq!(shell.capture.stand(), Stand::Restoring, "a placement");
    assert_eq!(sent(&heard).len(), 0);
}

fn pick_position(shell: &mut Shell, now: Instant) -> Post {
    let pick = NativeEvent::Picked(Pick::Position(DockPosition::TopLeft));
    shell.native(pick, now).expect("moved")
}

#[test]
fn a_closing_panels_last_pixels_stay_fenced_until_its_own_hidden_receipt() {
    let now = Instant::now();
    let (mut shell, _) = connected(now);
    shell.native(NativeEvent::OpenTyping, now);
    for event in [
        TypingEvent::Shown(1),
        TypingEvent::Activated(1),
        TypingEvent::Escape(1),
        TypingEvent::Hidden(0),
    ] {
        shell.native(NativeEvent::Typing(event), now);
    }
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::TypingChanging)
    );
    shell.native(NativeEvent::Typing(TypingEvent::Hidden(1)), now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
}

/// The app window isn't one of the exclusion's slots, so a capture waits for it to close.
#[test]
fn a_shown_app_window_refuses_a_capture_until_it_closes() {
    let now = Instant::now();
    let (mut shell, _) = connected(now);
    let mut fresh = tests::settings_at(1, kumochi_protocol::message::DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut fresh else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = false;
    shell.apply(fresh);
    assert_eq!(
        shell.page,
        Page::Welcome(kumochi_shell_core::onboarding::Welcome::Language)
    );
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    assert_eq!(ops(&asks(&mut shell)), []);
    let window = shell.window;
    shell.native(NativeEvent::Erase(Press::Close { window }), now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
}

#[test]
fn a_failed_restore_is_debt_until_a_late_one_lands() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    assert!(shell.apply(done(1, HOLD)).is_none());
    let mut restores = asks(&mut shell);
    let dock = restores.remove(0);
    reply(&mut shell, dock, Reply::Failed, now);
    land(&mut shell, restores, now);
    assert_eq!(shell.capture.stand(), Stand::Debt);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    tick(&mut shell, now + LIFETIME);
    let again = asks(&mut shell);
    assert_eq!(ops(&again), each(Op::Restore, &[Slot::Dock]));
    land(&mut shell, again, now + LIFETIME);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now + LIFETIME),
        Ok(())
    );
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_lost_route_revokes_and_refuses_every_later_request() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let mut excludes = excluding(&mut shell, 0, now);
    let proxy = excludes.remove(1);
    land(&mut shell, excludes, now);
    reply(&mut shell, proxy, Reply::Lost, now);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    let restores = asks(&mut shell);
    land(&mut shell, restores, now);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::RouteLost)
    );
    assert_eq!(asks(&mut shell).len(), 0);
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_typing_open_only_asked_refuses_and_a_shown_panel_is_covered_first() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    assert!(shell.native(NativeEvent::OpenTyping, now).is_none());
    shell.owed.clear();
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::TypingChanging)
    );
    assert_eq!(asks(&mut shell).len(), 0);
    assert!(
        shell
            .native(NativeEvent::Typing(TypingEvent::Shown(1)), now)
            .is_none()
    );
    let mut excludes = excluding(&mut shell, 0, now);
    let text = excludes.pop().expect("the panel's exclude");
    land(&mut shell, excludes, now);
    assert_eq!(
        shell.capture.stand(),
        Stand::Acquiring,
        "the panel isn't covered"
    );
    reply(&mut shell, text, Reply::Done, now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_published_lease_tells_its_lapse_once_and_its_capture_s_end_tells_nothing() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);
    tick(&mut shell, now + LIFETIME);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    tick(&mut shell, now + LIFETIME);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::ExclusionLapsed {
            lease: LeaseGeneration(1)
        }]
    );
    let restores = asks(&mut shell);
    land(&mut shell, restores, now + LIFETIME);
    shell.apply(done(1, HOLD));
    granted(&mut shell, 10, now);
    shell.capture.publish(LeaseGeneration(2), 1, HOLD);
    assert!(shell.apply(done(1, HOLD)).is_none());
    let restores = asks(&mut shell);
    land(&mut shell, restores, now);
    assert!(sent(&heard).is_empty(), "the capture ended");
    granted(&mut shell, 20, now);
    assert!(
        shell
            .apply(LinkEvent::State(LinkState::Reconnecting))
            .is_some()
    );
    assert_eq!(shell.capture.stand(), Stand::Restoring, "a lost connection");
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn the_pump_wakes_once_at_the_bound_then_at_the_deadline() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    let (snapshots, wakes) = owed(&mut shell);
    assert_eq!(wakes, [now + BOUND]);
    read(&mut shell, snapshots, 0, now);
    let (excludes, wakes) = owed(&mut shell);
    assert!(wakes.is_empty(), "each instant once");
    land(&mut shell, excludes, now);
    assert_eq!(owed(&mut shell), (vec![], vec![now + LIFETIME]));
    shell.native(NativeEvent::Woke(now + LIFETIME), now + LIFETIME);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    let (restores, wakes) = owed(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    assert_eq!(wakes.len(), 0);
    assert_eq!(sent(&heard).len(), 0);
}

/// The acquire's bound timer can still be out when the granted lease arms its later deadline:
/// its delivery is not the lease's wake, so it arms nothing again.
#[test]
fn a_wake_earlier_than_the_lease_deadline_does_not_arm_it_again() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    let (snapshots, wakes) = owed(&mut shell);
    assert_eq!(wakes, [now + BOUND]);
    read(&mut shell, snapshots, 0, now);
    let (excludes, _) = owed(&mut shell);
    land(&mut shell, excludes, now);
    assert_eq!(owed(&mut shell), (vec![], vec![now + LIFETIME]));
    shell.native(NativeEvent::Woke(now + BOUND), now + BOUND);
    assert_eq!(
        owed(&mut shell),
        (vec![], vec![]),
        "the bound's timer is spent"
    );
    assert_eq!(shell.capture.stand(), Stand::Granted);
    assert_eq!(sent(&heard).len(), 0);
}

/// The lease's own wake delivered before its instant is armed again exactly once; an
/// unrelated tick after it is not.
#[test]
fn the_lease_wake_delivered_early_is_armed_again_once() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    let deadline = now + LIFETIME;
    assert_eq!(owed(&mut shell), (vec![], vec![deadline]));
    let early = deadline
        .checked_sub(Duration::from_nanos(2))
        .expect("before the deadline");
    shell.native(NativeEvent::Woke(deadline), early);
    assert_eq!(owed(&mut shell), (vec![], vec![deadline]), "armed again");
    tick(&mut shell, early + Duration::from_nanos(1));
    assert_eq!(owed(&mut shell), (vec![], vec![]), "and only once");
    assert_eq!(shell.capture.stand(), Stand::Granted);
    assert_eq!(sent(&heard).len(), 0);
}

/// A capture ended before its deadline arms no wake for it again, even while its restores are
/// still out.
#[test]
fn an_aborted_lease_is_not_armed_again() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    let deadline = now + LIFETIME;
    assert_eq!(owed(&mut shell), (vec![], vec![deadline]));
    assert!(shell.apply(done(1, HOLD)).is_none());
    let (restores, wakes) = owed(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    assert_eq!(wakes, Vec::<Instant>::new());
    tick(&mut shell, now + Duration::from_millis(1));
    assert_eq!(owed(&mut shell), (vec![], vec![]), "its deadline is spent");
    land(&mut shell, restores, now);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    shell.native(NativeEvent::Woke(deadline), deadline);
    assert_eq!(owed(&mut shell), (vec![], vec![]));
    assert_eq!(sent(&heard).len(), 0);
}

/// One deadline arms one wake: shared pump ticks, even before the lease's instant, ask for
/// nothing more. One 250 ms acquire bound plus ticks at +1..+4 ms used to request it five times.
#[test]
fn unrelated_ticks_do_not_arm_the_lease_wake_again() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    assert_eq!(owed(&mut shell).1, [now + BOUND]);
    for ms in [1, 2, 3, 4] {
        tick(&mut shell, now + Duration::from_millis(ms));
        assert!(owed(&mut shell).1.is_empty(), "{ms} ms");
    }
    assert_eq!(shell.capture.stand(), Stand::Acquiring);
    shell.native(NativeEvent::Woke(now + BOUND), now + BOUND);
    assert!(
        owed(&mut shell).1.is_empty(),
        "the bound's own wake arms nothing"
    );
    assert_eq!(shell.capture.stand(), Stand::Idle);
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_quit_revokes_an_acquire_or_a_grant_and_refuses_every_later_request() {
    let now = Instant::now();
    for grant in [false, true] {
        let (mut shell, heard) = connected(now);
        let excludes = excluding(&mut shell, 0, now);
        if grant {
            land(&mut shell, excludes, now);
        }
        let (told, _wait) = async_channel::bounded(1);
        assert!(
            shell.native(NativeEvent::Quitting(told), now).is_some(),
            "the retire"
        );
        assert_eq!(shell.capture.stand(), Stand::Restoring);
        assert_eq!(ops(&asks(&mut shell)), each(Op::Restore, &COVERED));
        assert_eq!(
            shell.request_capture(HOLD, ADMITTED, now),
            Err(Refusal::Quitting)
        );
        assert_eq!(sent(&heard).len(), 0);
    }
}

#[test]
fn a_failed_snapshot_or_a_shown_panel_s_missing_window_grants_nothing() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    assert!(shell.native(NativeEvent::OpenTyping, now).is_none());
    let shown = NativeEvent::Typing(TypingEvent::Shown(1));
    assert!(shell.native(shown, now).is_none());
    for (slot, failure) in [(Slot::Dock, Reply::Failed), (Slot::Text, Reply::Read(None))] {
        assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
        let mut snapshots = asks(&mut shell);
        let at = snapshots
            .iter()
            .position(|(ask, _)| ask.slot == slot)
            .expect("its snapshot");
        reply(&mut shell, snapshots.remove(at), failure, now);
        assert_eq!(shell.capture.stand(), Stand::Idle);
        read(&mut shell, snapshots, 0, now);
        assert!(asks(&mut shell).is_empty(), "no exclude");
        assert_eq!(shell.capture.stand(), Stand::Idle);
    }
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn capture_fails_closed_while_the_popout_exists_or_its_binding_is_missing() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    tests::profile(&mut shell, 1);
    drop(sent(&heard));
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    let generation = shell.popout().expect("window requested").generation;
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::TypingChanging)
    );
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::WindowUnproved)
    );
    shell.window_event(
        WindowEvent::Report(generation, WindowReport::Minimized),
        now,
    );
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::WindowUnproved)
    );
    {
        let state = WindowReport::Closed;
        shell.window_event(WindowEvent::Report(generation, state), now);
        assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
        let mut snapshots = asks(&mut shell);
        let window = snapshots
            .iter()
            .position(|(ask, _)| ask.slot == Slot::Threads)
            .expect("window snapshot");
        reply(&mut shell, snapshots.remove(window), Reply::Read(None), now);
        read(&mut shell, snapshots, 0, now);
        assert_eq!(shell.capture.stand(), Stand::Idle, "{state:?}");
        assert!(
            asks(&mut shell).is_empty(),
            "late valid replies cannot grant"
        );
    }
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_lapsed_capture_must_end_before_it_can_show_a_new_window() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    tests::profile(&mut shell, 1);
    drop(sent(&heard));
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    assert_eq!(shell.popout(), None);
    tick(&mut shell, now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
    assert!(
        asks(&mut shell).is_empty(),
        "the old surface stays excluded"
    );
    assert!(sent(&heard).is_empty(), "a refused move is not a lapse");
    shell.capture.revoke();
    tick(&mut shell, now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::ExclusionLapsed {
            lease: LeaseGeneration(1)
        }]
    );
    assert_eq!(asks(&mut shell), []);
    shell.apply(done(1, CaptureFor::Gesture(GestureId(9))));
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    assert_eq!(
        shell.popout(),
        None,
        "lapse and an unrelated completion are not proof"
    );
    shell.apply(done(1, HOLD));
    let restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    land(&mut shell, restores, now);
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    assert!(shell.popout().is_some_and(|window| !window.shown));
}

#[test]
fn the_tray_menu_revokes_capture_and_waits_for_its_matching_end() {
    use crate::platform::shell::tray::{Ask as TrayAsk, Reply as TrayReply};

    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);

    let at = crate::platform::test_tray_anchor([1900, 1030]);
    shell.native(NativeEvent::TrayMenu(at), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::ExclusionLapsed {
            lease: LeaseGeneration(1)
        }]
    );
    let menu = |shell: &Shell| {
        shell.owed.iter().find_map(|owed| match owed {
            Owed::Next(Next::Tray(TrayAsk::Menu(ticket, at, _))) => Some((*ticket, *at)),
            _ => None,
        })
    };
    assert_eq!(menu(&shell), None, "lapse is not capture retirement");
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    shell.apply(done(1, CaptureFor::Gesture(GestureId(9))));
    assert_eq!(menu(&shell), None, "an unrelated capture is not retirement");
    shell.apply(done(1, HOLD));
    let (old, found) = menu(&shell).expect("the retired capture lets the menu open");
    assert_eq!(found, at);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    shell.native(NativeEvent::Tray(TrayReply::MenuClosed(old, None)), now);
    let restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    land(&mut shell, restores, now);

    shell.native(NativeEvent::TrayMenu(at), now);
    let (current, _) = menu(&shell).expect("a fresh menu");
    assert_ne!(current, old);
    shell.native(NativeEvent::Tray(TrayReply::MenuClosed(old, None)), now);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    shell.native(NativeEvent::Tray(TrayReply::MenuClosed(current, None)), now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
}

#[test]
fn quit_supersedes_a_menu_still_waiting_for_capture_to_retire() {
    use crate::platform::shell::tray::Ask as TrayAsk;

    let now = Instant::now();
    let (mut shell, _heard) = connected(now);
    super::tray_tests::working(&mut shell);
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);
    shell.native(
        NativeEvent::TrayMenu(crate::platform::test_tray_anchor([1, 2])),
        now,
    );
    shell.native(NativeEvent::Picked(Pick::Quit), now);
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Tray(_))))
    );
    shell.apply(done(1, HOLD));
    let mut pending = shell.owed.iter().filter_map(|owed| match owed {
        Owed::Next(Next::Tray(ask)) => Some(ask),
        _ => None,
    });
    assert!(matches!(pending.next(), Some(TrayAsk::Question(_))));
    assert_eq!(pending.next(), None);

    let (mut ending, _heard) = connected(now);
    super::tray_tests::working(&mut ending);
    granted(&mut ending, 0, now);
    ending.capture.publish(LeaseGeneration(1), 1, HOLD);
    ending.native(NativeEvent::Picked(Pick::Quit), now);
    assert!(ending.link.begin_quit());
    ending.apply(done(1, HOLD));
    assert!(
        !ending
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Tray(_)) | Owed::Act(Act::Quit)))
    );
    assert!(!ending.tray.blocks_capture());
}

#[test]
fn the_quit_question_fences_capture_through_cancel_and_native_hide() {
    use crate::platform::shell::tray::{Ask as TrayAsk, Decision, Reply as TrayReply};

    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    super::tray_tests::working(&mut shell);
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);
    let question = |shell: &Shell| {
        shell.owed.iter().find_map(|owed| match owed {
            Owed::Next(Next::Tray(TrayAsk::Question(ticket))) => Some(*ticket),
            _ => None,
        })
    };
    shell.native(NativeEvent::Picked(Pick::Quit), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::ExclusionLapsed {
            lease: LeaseGeneration(1)
        }]
    );
    assert_eq!(question(&shell), None);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    shell.apply(done(1, HOLD));
    let ticket = question(&shell).expect("the retired capture lets the question show");
    let restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    land(&mut shell, restores, now);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    shell.native(
        NativeEvent::Tray(TrayReply::Answer(ticket, Decision::Cancel)),
        now,
    );
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        Err(Refusal::Busy)
    );
    shell.native(NativeEvent::Tray(TrayReply::QuestionClosed(ticket)), now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
}

#[test]
fn a_saved_opt_out_does_not_cancel_a_quit_question_already_waiting_for_capture() {
    use super::general_tests::active_panel;
    use super::tray::{Ask as TrayAsk, Decision, Reply as TrayReply};
    use crate::platform::settings_view::GeneralPress;

    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    super::tray_tests::working(&mut shell);
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);

    let quit = || {
        NativeEvent::Typing(TypingEvent::Settings(
            1,
            SettingsPress::General {
                generation: 1,
                press: GeneralPress::Quit,
            },
        ))
    };
    shell.native(quit(), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::ExclusionLapsed {
            lease: LeaseGeneration(1)
        }]
    );
    shell.native(
        NativeEvent::Typing(TypingEvent::Settings(
            1,
            SettingsPress::General {
                generation: 1,
                press: GeneralPress::WarnOnWorkingQuit(false),
            },
        )),
        now,
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(
            false
        ))]
    );
    let LinkEvent::Settings { mut view, .. } = super::tests::settings_at(1, DockPosition::Center)
    else {
        unreachable!("settings fixture");
    };
    view.warn_on_working_quit = false;
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    assert!(!shell.quit);
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Tray(TrayAsk::Question(_)))))
    );

    shell.apply(done(1, HOLD));
    assert!(!shell.quit, "the first Quit still owes a question");
    let questions: Vec<_> = shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Tray(TrayAsk::Question(ticket))) => Some(*ticket),
            _ => None,
        })
        .collect();
    let [ticket] = questions.as_slice() else {
        panic!("capture retirement shows exactly one quit question");
    };
    let restores = asks(&mut shell);
    land(&mut shell, restores, now);
    shell.native(
        NativeEvent::Tray(TrayReply::Answer(*ticket, Decision::Cancel)),
        now,
    );
    shell.native(NativeEvent::Tray(TrayReply::QuestionClosed(*ticket)), now);
    assert!(!shell.quit, "Cancel did not quit");

    shell.native(quit(), now);
    assert!(shell.quit, "a fresh Quit follows the now-saved opt-out");
}

#[test]
fn reconnect_waits_for_the_old_captures_deadline_without_restoring_early() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    tests::profile(&mut shell, 1);
    drop(sent(&heard));
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    assert!(
        shell
            .apply(tests::settings_at(2, DockPosition::Center))
            .is_none()
    );
    shell.apply(done(2, HOLD));
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    assert_eq!(asks(&mut shell), []);
    let until = now + LIFETIME;
    let before = until
        .checked_sub(Duration::from_millis(1))
        .expect("one tick before the lease ends");
    tick(&mut shell, before);
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), before);
    assert_eq!(shell.popout(), None);
    assert_eq!(asks(&mut shell), []);
    tick(&mut shell, until);
    let restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    land(&mut shell, restores, until);
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), until);
    assert!(shell.popout().is_some_and(|window| !window.shown));
    assert!(
        !sent(&heard)
            .iter()
            .any(|message| matches!(message, ControlToBrain::ExclusionLapsed { .. })),
        "the new connection does not hear the old lease lapse"
    );
}

#[test]
fn a_lost_answer_to_a_stale_ask_revokes_a_granted_lease_once() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    let excludes = excluding(&mut shell, 0, now);
    let dock = excludes[0];
    land(&mut shell, excludes, now);
    reply(&mut shell, dock, Reply::Lost, now);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    let mut restores = asks(&mut shell);
    assert_eq!(ops(&restores), each(Op::Restore, &COVERED));
    reply(&mut shell, restores.remove(0), Reply::Lost, now);
    land(&mut shell, restores, now);
    assert_eq!(shell.capture.stand(), Stand::Debt);
    assert!(
        asks(&mut shell).is_empty(),
        "a lost restore isn't asked again"
    );
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_lapse_the_link_won_t_take_ends_the_connection() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    granted(&mut shell, 0, now);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);
    shell.session.as_ref().expect("connected").close();
    tick(&mut shell, now + LIFETIME);
    assert!(shell.session.is_none(), "its connection ends");
    assert!(
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::End(..))))
    );
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_refused_capture_lapse_disarms_the_rest_before_the_pump_waits() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::task::{Context, Waker};

    use kumochi_render::EventSink;
    use kumochi_shell_core::presenter::owner::{Port, WakeKind};

    let wired = Report::wired(&[Role::Surfaces, Role::Keys, Role::Pointer]);
    let jobs = crate::drawing::tests::Jobs::default();
    let (mut shell, heard, stage) = super::drawing_tests::presented_with(&jobs, wired);
    let now = Instant::now();
    shell.native(NativeEvent::Display(Changed::default()), now);
    let excludes = excluding(&mut shell, 0, now);
    land(&mut shell, excludes, now);
    let [cover] = covers(&stage)[..] else {
        panic!("the drawing host owes a cover receipt");
    };
    report(&mut shell, excluded(&stage, cover, true), now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);

    shell.drawn();
    while let Some(frame) = stage.answer(kumochi_render::Outcome::Presented, None) {
        report(&mut shell, frame, now);
        shell.drawn();
    }
    let at = now + Duration::from_secs(30);
    shell.drive(|driver| driver.arm_watchdog(Some((at, WakeKind::AuthoredRest))));
    assert!(shell.fine_drawing_wait(at));
    assert_eq!(shell.drawn(), Some(at), "no earlier painter deadline");
    let session = shell.session.clone().expect("connected");
    let (_links, links) = async_channel::unbounded();
    let (_natives, natives) = async_channel::unbounded();
    let (sink, events) = crate::drawing::route();
    let wait = Rc::new(());
    let ends = Cell::new(0);
    let timer = |deadline| {
        let rest = (deadline == at).then(|| Rc::clone(&wait));
        async move {
            std::future::pending::<()>().await;
            drop(rest);
        }
    };
    let mut pump = pin!(run(
        shell,
        links,
        natives,
        Some(Stage { events, timer }),
        wired,
        |act| {
            if matches!(act, Act::End(..)) {
                ends.set(ends.get() + 1);
            }
        },
        |_| {},
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(pump.as_mut().poll(&mut cx).is_pending());
    assert_eq!(Rc::strong_count(&wait), 2, "the authored wait is pending");
    #[cfg(windows)]
    assert_eq!(crate::platform::fine_held(), 1);
    assert_eq!(ends.get(), 0);

    session.close();
    assert!(sink.post(stage.report(StageReport::Warmed)).is_ok());
    assert!(pump.as_mut().poll(&mut cx).is_pending());
    assert_eq!(ends.get(), 1, "the lapse's refusal ended the session");
    assert_eq!(sent(&heard), []);
    assert_eq!(
        Rc::strong_count(&wait),
        1,
        "the rest ended in the same turn"
    );
    #[cfg(windows)]
    assert_eq!(crate::platform::fine_held(), 0);
}

/// `connected`'s shell with the drawing owner over a fake stage in place of the refuser.
fn drawing(now: Instant) -> (Shell, fixture::Stage, Receiver<ControlToBrain>) {
    let (mut shell, heard) = connected(now);
    let (painter, stage) = fixture::painter();
    let spawn: crate::drawing::Spawn = Box::new(|_| {});
    shell.scenes = Scenes::Drawn(Box::new(Drawings::new(
        staged(),
        painter,
        spawn,
        system_dark,
    )));
    (shell, stage, heard)
}

fn drawings(shell: &mut Shell) -> &mut Drawings {
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        panic!("the drawing owner is in place");
    };
    drawings
}

/// The excludes and restores the stage was sent since it was last read; anything else is dropped.
fn covers(stage: &fixture::Stage) -> Vec<Asked> {
    let asked = stage.controls().into_iter();
    asked
        .filter(|asked| matches!(asked, Asked::Exclude { .. } | Asked::Restore { .. }))
        .collect()
}

/// Opens the host as a visible sample would, with the lease it was opened under, at the end of a
/// pump turn; its receipt is left to the test.
fn open_host(shell: &mut Shell, stage: &fixture::Stage, now: Instant) -> (HostId, RequestId) {
    drawings(shell).open();
    let asked = stage.controls();
    let [Asked::Open { host, request, .. }] = asked[..] else {
        panic!("one open: {asked:?}");
    };
    shell.exclusion_turn(now);
    (host, request)
}

/// The host open and shown, its receipt landed; the lease it opened under.
fn shown(shell: &mut Shell, stage: &fixture::Stage, now: Instant) -> HostId {
    let (host, request) = open_host(shell, stage, now);
    report(shell, stage.opened(host, request), now);
    host
}

/// One of the stage's reports, then the pump's end of turn.
fn report(shell: &mut Shell, event: kumochi_render::Event, now: Instant) {
    shell.stage(event);
    shell.exclusion_turn(now);
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether the host reads as covered, as the stage's receipt reports it"
)]
fn excluded(stage: &fixture::Stage, asked: Asked, ok: bool) -> kumochi_render::Event {
    let Asked::Exclude {
        host,
        request,
        lease,
    } = asked
    else {
        panic!("an exclude: {asked:?}");
    };
    stage.report(StageReport::Excluded {
        request,
        host,
        lease,
        ok,
    })
}

fn restored(stage: &fixture::Stage, asked: Asked) -> kumochi_render::Event {
    let Asked::Restore {
        host,
        request,
        lease,
    } = asked
    else {
        panic!("a restore: {asked:?}");
    };
    stage.report(StageReport::Restored {
        request,
        host,
        lease,
        ok: true,
    })
}

/// Revokes the lease and lands every window's restore.
fn revoke(shell: &mut Shell, now: Instant) {
    shell.capture.revoke();
    shell.excluding(now);
    let restores = asks(shell);
    land(shell, restores, now);
}

#[test]
fn a_lease_over_an_open_host_is_granted_only_once_the_stage_confirms_its_cover() {
    for ok in [true, false] {
        let now = Instant::now();
        let (mut shell, stage, heard) = drawing(now);
        let host = shown(&mut shell, &stage, now);
        let excludes = excluding(&mut shell, 0, now);
        land(&mut shell, excludes, now);
        assert_eq!(
            shell.capture.stand(),
            Stand::Acquiring,
            "the host's cover is still out"
        );
        let asked = covers(&stage);
        let [exclude] = asked[..] else {
            panic!("one exclude: {asked:?}");
        };
        assert!(matches!(
            exclude,
            Asked::Exclude { host: covered, lease: LeaseGeneration(1), .. } if covered == host
        ));
        report(&mut shell, excluded(&stage, exclude, ok), now);
        if ok {
            assert_eq!(shell.capture.stand(), Stand::Granted);
        } else {
            assert_eq!(shell.capture.stand(), Stand::Restoring);
            let asked = covers(&stage);
            assert!(
                matches!(
                    asked[..],
                    [Asked::Restore { host: covered, lease: LeaseGeneration(1), .. }]
                        if covered == host
                ),
                "the failed cover is put back: {asked:?}"
            );
        }
        assert_eq!(sent(&heard).len(), 0);
    }
}

/// Opens the host under lease 1 as a sample coming due does; the pump's turn is left to end.
fn opened_under_the_lease(shell: &mut Shell, stage: &fixture::Stage) -> HostId {
    drawings(shell).open();
    let asked = stage.controls();
    let [
        Asked::Open {
            host,
            lease: Some(LeaseGeneration(1)),
            ..
        },
    ] = asked[..]
    else {
        panic!("one open, covered under the lease: {asked:?}");
    };
    host
}

/// The stage's last cover ask puts `host` back under lease 1.
fn put_back(stage: &fixture::Stage, host: HostId) -> Asked {
    let asked = covers(stage);
    let Some(&restore) = asked.last().filter(|last| {
        matches!(
            last,
            Asked::Restore { host: covered, lease: LeaseGeneration(1), .. } if *covered == host
        )
    }) else {
        panic!("the open's cover is put back last: {asked:?}");
    };
    restore
}

/// A host that opens while the lease's first snapshots are still out is covered by its open. A
/// lease that fails before they are all in still puts that cover back: a host left holding it
/// refuses every later lease's cover until it retires. Mutation: free every receipt of a lease
/// revoked before its excludes begin.
#[test]
fn a_host_opened_while_snapshots_are_out_is_put_back_when_the_lease_fails() {
    let now = Instant::now();
    let (mut shell, stage, _heard) = drawing(now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    let mut snapshots = asks(&mut shell);
    let host = opened_under_the_lease(&mut shell, &stage);
    shell.exclusion_turn(now);
    let pending = snapshots.pop().expect("a window's snapshot");
    reply(&mut shell, pending, Reply::Failed, now);
    shell.exclusion_turn(now);
    let restore = put_back(&stage, host);
    report(&mut shell, restored(&stage, restore), now);
    assert_eq!(shell.capture.stand(), Stand::Idle, "the next lease is free");
}

/// A lease that is revoked and gone in the pump turn its host opened in leaves no slot to hold
/// the host, so the turn's end puts the open's cover back itself. Mutation: drop a bind whose
/// lease is over.
#[test]
fn a_host_whose_lease_ended_in_the_turn_it_opened_in_is_put_back() {
    let now = Instant::now();
    let (mut shell, stage, _heard) = drawing(now);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    drop(asks(&mut shell));
    let host = opened_under_the_lease(&mut shell, &stage);
    shell.capture.revoke();
    assert_eq!(shell.capture.stand(), Stand::Idle, "nothing was held");
    shell.exclusion_turn(now);
    put_back(&stage, host);
}

#[test]
fn a_host_opened_under_an_acquiring_lease_holds_the_grant_until_its_own_cover_lands() {
    let now = Instant::now();
    let (mut shell, stage, heard) = drawing(now);
    let excludes = excluding(&mut shell, 0, now);
    let (host, _) = open_host(&mut shell, &stage, now);
    land(&mut shell, excludes, now);
    assert_eq!(
        shell.capture.stand(),
        Stand::Acquiring,
        "the host opened under the lease is bound to its slot"
    );
    let asked = covers(&stage);
    let [exclude] = asked[..] else {
        panic!("one exclude: {asked:?}");
    };
    assert!(matches!(
        exclude,
        Asked::Exclude { host: covered, lease: LeaseGeneration(1), .. } if covered == host
    ));
    shell.stage(excluded(&stage, exclude, true));
    let mut posted = Vec::new();
    settle(&mut shell, &mut |_| {}, &mut |next| posted.push(next));
    assert_eq!(
        shell.capture.stand(),
        Stand::Granted,
        "the pump's end of turn takes the stage's receipt"
    );
    assert!(
        posted
            .iter()
            .any(|next| matches!(next, Next::Watch(WatchAsk::Start { .. }))),
        "the last cover's grant starts the watch in the same turn"
    );
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn an_open_that_fails_under_the_lease_in_force_revokes_it() {
    let now = Instant::now();
    let (mut shell, stage, heard) = drawing(now);
    let excludes = excluding(&mut shell, 0, now);
    land(&mut shell, excludes, now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
    let (host, request) = open_host(&mut shell, &stage, now);
    let failed = StageReport::Opened {
        request,
        host,
        result: Err(OpenFailure {
            kind: HostFailure::Window,
            gone: false,
        }),
    };
    report(&mut shell, stage.report(failed), now);
    assert_eq!(shell.capture.stand(), Stand::Restoring);
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn the_host_opens_covered_under_the_lease_in_force() {
    let now = Instant::now();
    let (mut shell, stage, _heard) = drawing(now);
    let _excludes = excluding(&mut shell, 0, now);
    drawings(&mut shell).open();
    let asked = stage.controls();
    assert!(
        matches!(
            asked[..],
            [Asked::Open {
                lease: Some(LeaseGeneration(1)),
                ..
            }]
        ),
        "{asked:?}"
    );
}

#[test]
fn a_stale_cover_receipt_never_answers_a_later_lease_s_exclude() {
    let now = Instant::now();
    let (mut shell, stage, heard) = drawing(now);
    let host = shown(&mut shell, &stage, now);
    let excludes = excluding(&mut shell, 0, now);
    land(&mut shell, excludes, now);
    let [old] = covers(&stage)[..] else {
        panic!("one exclude");
    };
    report(&mut shell, excluded(&stage, old, true), now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
    revoke(&mut shell, now);
    let [back] = covers(&stage)[..] else {
        panic!("one restore");
    };
    report(&mut shell, restored(&stage, back), now);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    let excludes = excluding(&mut shell, 10, now);
    land(&mut shell, excludes, now);
    let asked = covers(&stage);
    assert!(
        matches!(
            asked[..],
            [Asked::Exclude { host: covered, lease: LeaseGeneration(2), .. }] if covered == host
        ),
        "{asked:?}"
    );
    report(&mut shell, excluded(&stage, old, true), now);
    assert_eq!(
        shell.capture.stand(),
        Stand::Acquiring,
        "the first lease's receipt answers nothing of the second's"
    );
    assert_eq!(sent(&heard).len(), 0);
}

#[test]
fn a_cover_the_stage_won_t_take_fails_its_lease_in_the_same_turn() {
    let now = Instant::now();
    let (mut shell, stage, heard) = drawing(now);
    let host = shown(&mut shell, &stage, now);
    let excludes = excluding(&mut shell, 0, now);
    land(&mut shell, excludes, now);
    revoke(&mut shell, now);
    let [Asked::Exclude { .. }, back] = covers(&stage)[..] else {
        panic!("the unanswered exclude, then its restore");
    };
    report(&mut shell, restored(&stage, back), now);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
    let snapshots = asks(&mut shell);
    read(&mut shell, snapshots, 10, now);
    assert_eq!(
        shell.capture.stand(),
        Stand::Restoring,
        "the renderer refused a second exclude, so the lease fails at once"
    );
    let asked = covers(&stage);
    assert!(
        matches!(
            asked[..],
            [Asked::Restore { host: covered, lease: LeaseGeneration(2), .. }] if covered == host
        ),
        "{asked:?}"
    );
    assert_eq!(sent(&heard).len(), 0);
}

/// A published capture may still be taking its frame, so a lease the machine itself revokes puts
/// nothing back before the capture's finish or the lease's deadline: here a drawing opened under
/// it ends before its own cover lands. The brain has heard the lapse, once. In one row that host
/// is proved gone and another opens meanwhile: it opens covered under the same lease, and its
/// restore waits with the windows'. Mutations: let a failed cover's revoke ask its restores at
/// once; open a host under no lease while the restores wait.
#[test]
fn a_cover_that_fails_under_a_published_lease_puts_nothing_back_until_its_capture_ends() {
    for replaced in [true, false] {
        let now = Instant::now();
        let (mut shell, stage, heard) = drawing(now);
        granted(&mut shell, 0, now);
        shell.capture.publish(LeaseGeneration(1), 1, HOLD);
        drawings(&mut shell).open();
        let asked = stage.controls();
        let [Asked::Open { host, request, .. }] = asked[..] else {
            panic!("one open: {asked:?}");
        };
        shell.excluding(now);
        let [exclude] = covers(&stage)[..] else {
            panic!("the host's own cover is out");
        };
        let ended = StageReport::Ended {
            host,
            why: HostEnd::Window,
        };
        for event in [
            stage.opened(host, request),
            stage.report(ended),
            excluded(&stage, exclude, false),
        ] {
            shell.stage(event);
            shell.excluding(now);
        }
        assert_eq!(shell.capture.stand(), Stand::Restoring);
        assert_eq!(asks(&mut shell), [], "no window is put back");
        let asked = stage.controls();
        let cover = |asked: &Asked| matches!(asked, Asked::Exclude { .. } | Asked::Restore { .. });
        assert!(!asked.iter().any(cover), "nor the drawing: {asked:?}");
        let lapsed = ControlToBrain::ExclusionLapsed {
            lease: LeaseGeneration(1),
        };
        assert_eq!(sent(&heard), [lapsed], "the brain heard, once");
        let host = if replaced {
            let request = asked
                .into_iter()
                .find_map(|asked| match asked {
                    Asked::Retire {
                        host: retired,
                        request,
                    } if retired == host => Some(request),
                    _ => None,
                })
                .expect("the ended host is retired");
            let gone = StageReport::Retired {
                request,
                host,
                gone: true,
            };
            shell.stage(stage.report(gone));
            shell.excluding(now);
            let next = opened_under_the_lease(&mut shell, &stage);
            shell.excluding(now);
            assert_eq!(asks(&mut shell), [], "no window is put back yet");
            assert_eq!(covers(&stage), [], "nor the host that opened meanwhile");
            shell.apply(done(1, HOLD));
            next
        } else {
            tick(&mut shell, now + LIFETIME);
            host
        };
        assert_eq!(
            ops(&asks(&mut shell)),
            each(Op::Restore, &COVERED),
            "replaced: {replaced}"
        );
        let back = covers(&stage);
        assert!(
            matches!(
                back[..],
                [Asked::Restore { host: put_back, lease: LeaseGeneration(1), .. }] if put_back == host
            ),
            "replaced: {replaced}: {back:?}"
        );
    }
}

#[test]
fn a_host_proved_gone_frees_its_slot_and_an_unproved_one_is_restored() {
    for gone in [true, false] {
        let now = Instant::now();
        let (mut shell, stage, heard) = drawing(now);
        let host = shown(&mut shell, &stage, now);
        let excludes = excluding(&mut shell, 0, now);
        land(&mut shell, excludes, now);
        let [exclude] = covers(&stage)[..] else {
            panic!("one exclude");
        };
        report(&mut shell, excluded(&stage, exclude, true), now);
        let ended = StageReport::Ended {
            host,
            why: HostEnd::Window,
        };
        report(&mut shell, stage.report(ended), now);
        let request = stage
            .controls()
            .into_iter()
            .find_map(|asked| match asked {
                Asked::Retire {
                    host: retired,
                    request,
                } if retired == host => Some(request),
                _ => None,
            })
            .expect("the ended host is retired");
        let retired = StageReport::Retired {
            request,
            host,
            gone,
        };
        report(&mut shell, stage.report(retired), now);
        revoke(&mut shell, now);
        let asked = covers(&stage);
        if gone {
            assert_eq!(asked, [], "a host proved gone has nothing to put back");
            assert_eq!(shell.capture.stand(), Stand::Idle);
        } else {
            assert!(
                matches!(
                    asked[..],
                    [Asked::Restore { host: covered, lease: LeaseGeneration(1), .. }]
                        if covered == host
                ),
                "{asked:?}"
            );
            assert_eq!(shell.capture.stand(), Stand::Restoring);
        }
        assert_eq!(sent(&heard).len(), 0);
    }
}

#[test]
fn an_open_that_fails_after_its_lease_ended_revokes_no_later_lease() {
    let now = Instant::now();
    let (mut shell, stage, heard) = drawing(now);
    let excludes = excluding(&mut shell, 0, now);
    land(&mut shell, excludes, now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
    let (host, request) = open_host(&mut shell, &stage, now);
    revoke(&mut shell, now);
    let [exclude, back] = covers(&stage)[..] else {
        panic!("the bound host's exclude, then its restore");
    };
    report(&mut shell, excluded(&stage, exclude, true), now);
    report(&mut shell, restored(&stage, back), now);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    let excludes = excluding(&mut shell, 10, now);
    land(&mut shell, excludes, now);
    assert_eq!(shell.capture.stand(), Stand::Acquiring);
    let failed = StageReport::Opened {
        request,
        host,
        result: Err(OpenFailure {
            kind: HostFailure::Window,
            gone: false,
        }),
    };
    report(&mut shell, stage.report(failed), now);
    assert_eq!(
        shell.capture.stand(),
        Stand::Acquiring,
        "the open asked under the first lease revokes only that one"
    );
    assert_eq!(sent(&heard).len(), 0);
}

/// A capture and a pull refuse each other for as long as the other may still show or see him move.
/// Mutations: read only the held pull; admit a pull under a lease, or once its windows are back
/// while the brain's capture is still out.
#[test]
fn a_capture_and_a_pull_refuse_each_other() {
    let now = Instant::now();
    let (mut shell, _heard) = connected(now);
    shell.pulls = pull::KumoPull::enabled();
    let open = Some(kumochi_shell_core::presence::geometry::peek::Visibility::Open);
    let g = DockGeometry::new(Position::TopCenter, [0, 0, 800, 600], 1.0, open);
    shell.pulls.placed(g, now);
    let grab = |shell: &mut Shell, stamp| {
        let press = Arc::new(stamp);
        let ask = NativeEvent::GrabKumo(Arc::downgrade(&press), pull::Origin::Dock, [400, 60]);
        shell.native(ask, now);
        shell.pulls.held() == Some(stamp)
    };
    let busy = Err(Refusal::Busy);

    assert!(grab(&mut shell, 7));
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), busy);
    shell.pulls.window_opened();
    shell.pulls.cancel();
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), busy, "closing");
    shell.pulls.window_closed();
    shell.owed.clear();

    granted(&mut shell, 0, now);
    assert!(!grab(&mut shell, 8), "a capture may take a frame");
    shell.capture.revoke();
    assert!(!grab(&mut shell, 9), "its windows aren't restored yet");
    shell.exclusion_turn(now);
    let restore = asks(&mut shell);
    land(&mut shell, restore, now);
    assert_eq!(shell.capture.stand(), Stand::Idle);
    shell.capture.publish(LeaseGeneration(1), 1, HOLD);
    assert!(!grab(&mut shell, 10), "the brain may still be taking it");
    shell.capture.finished(1, HOLD);
    assert!(grab(&mut shell, 11));
}

/// Seated, he is left out of a capture in his own slot. Mutations: refuse while he sits, for hours;
/// admit one as he settles, as he flies home, with no window of his own or with his puffs' sheet
/// open; grant one with his window missing, or gone for another before it is covered.
#[test]
fn a_capture_leaves_out_a_seated_kumo_and_waits_while_he_moves() {
    let start = Instant::now();
    let now = start + Duration::from_secs(1);
    let seated = |window: bool| {
        let (mut shell, heard) = connected(now);
        shell.pulls = pull::KumoPull::enabled();
        let open = Some(kumochi_shell_core::presence::geometry::peek::Visibility::Open);
        let g = DockGeometry::new(Position::TopCenter, [0, 0, 800, 600], 1.0, open);
        shell.pulls.placed(g, start);
        assert!(shell.pulls.grab(7, pull::Origin::Dock, [400, 60], start));
        if window {
            shell.pulls.window_opened();
        }
        let body = kumochi_shell_core::presence::kumo::Body {
            floor: [300.0, 200.0],
            width: 32.0,
        };
        let seat = seat::Perched { revision: 1, body };
        shell.pulls.step(pointer::PullInput::Landed(seat), start);
        (shell, heard)
    };
    let busy = Err(Refusal::Busy);
    let full = kumochi_shell_core::presence::kumo::Motion::Full;

    for (kumo, stand) in [
        (
            [Reply::Read(Some(Held { life: 90 })), Reply::Done],
            Stand::Granted,
        ),
        (
            [Reply::Read(Some(Held { life: 90 })), Reply::Gone],
            Stand::Restoring,
        ),
        ([Reply::Read(None), Reply::Done], Stand::Idle),
    ] {
        let (mut shell, _heard) = seated(true);
        assert_eq!(shell.request_capture(HOLD, ADMITTED, now), busy, "settling");
        shell.pulls.sample(now, full);
        assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
        let (his, others): (Vec<_>, Vec<_>) = asks(&mut shell)
            .into_iter()
            .partition(|(ask, _)| ask.slot == Slot::Kumo);
        read(&mut shell, others, 0, now);
        for out in his {
            reply(&mut shell, out, kumo[0], now);
        }
        for out in asks(&mut shell) {
            let covered = if out.0.slot == Slot::Kumo {
                kumo[1]
            } else {
                Reply::Done
            };
            reply(&mut shell, out, covered, now);
        }
        assert_eq!(shell.capture.stand(), stand);
    }

    let (mut shell, _heard) = seated(true);
    shell.pulls.sample(now, full);
    shell.pulls.perched(None, now);
    assert_eq!(
        shell.request_capture(HOLD, ADMITTED, now),
        busy,
        "going home"
    );

    for (window, sheet, admitted) in [
        (true, false, Ok(())),
        (false, false, busy),
        (false, true, busy),
        (true, true, busy),
    ] {
        let (mut shell, _heard) = seated(window);
        shell.pulls.sample(now, full);
        if sheet {
            shell.pulls.sheet_opened();
        }
        let asked = shell.request_capture(HOLD, ADMITTED, now);
        assert_eq!(asked, admitted, "seated: window {window}, sheet {sheet}");
    }

    let (mut shell, _heard) = connected(now);
    shell.pulls = pull::KumoPull::enabled();
    shell.pulls.sheet_opened();
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), busy, "no seat");
    shell.pulls.sheet_closed();
    assert_eq!(shell.request_capture(HOLD, ADMITTED, now), Ok(()));
}
