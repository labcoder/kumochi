//! The owned link, built by the constructor production uses: its policy, its step at every READY
//! and the reason each attempt leaves.

use kumochi_protocol::constants::{ParentBoundStart, ProductIdentity, StartMode};

use super::*;
use crate::link::{AtReady, NORMAL_OWNED, Route, owned as route, start_scripted_owned};

/// One attempt at `child` scripted by `then`, running the link's own step at READY.
fn touched(
    word: &Arc<SpawnWord>,
    child: &Child,
    then: Then,
    at_ready: Option<&AtReady>,
    by: Instant,
) -> Attempt {
    let touch = at_ready.expect("an owned link has a step at READY");
    connect_pair_with(
        |_| {
            let owner = owned(child, word).map_err(NotStarted::Refused)?;
            Ok((owner, brain(child, then)))
        },
        || Ok(()),
        || touch.run(),
        honest,
        Channel::Dev,
        audio(child),
        None,
        by,
        || Some(DrawingText::default()),
    )
    .map(|(connection, owner)| (connection, Some(owner)))
}

/// A route for `mode` whose step at READY counts its runs in `touches`.
fn counted(mode: StartMode, normal: Relaunch, touches: &Arc<AtomicUsize>) -> Route {
    let touches = Arc::clone(touches);
    route(
        AtReady::new(move || {
            touches.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
        mode.into(),
        ProductIdentity::DEV,
        normal,
    )
    .expect("the Mac's Dev edition owns its brain")
}

/// The link at `route`: its first attempt meets `first`, scripted by `then` and held after commit;
/// later attempts come from `next`.
fn owned_link(
    route: Route,
    first: &Child,
    then: Then,
    mut next: impl FnMut(&Arc<SpawnWord>, Option<&AtReady>, Instant) -> Attempt + Send + 'static,
) -> (LinkHandle, async_channel::Receiver<LinkEvent>) {
    let (events, states) = async_channel::unbounded();
    let first = first.clone();
    let mut fresh = true;
    let link = start_scripted_owned(
        events,
        AudioSession::Legacy,
        route,
        move |word, at_ready, by| {
            if std::mem::take(&mut fresh) {
                return touched(word, &first, then, at_ready, by);
            }
            next(word, at_ready, by)
        },
    )
    .expect("a scripted owned link");
    (link, states)
}

/// Waits until `reason` reads `wanted`.
fn reads(link: &LinkHandle, wanted: Option<LinkRefusal>) {
    let by = Instant::now() + BOUND;
    while link.reason() != wanted {
        assert!(Instant::now() < by, "the reason became {wanted:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Production's Draw ends at its first loss whatever the Normal policy: no Retry, no relaunch.
/// Mutations: Draw follows the Normal policy; the builder ignores the route's policy.
#[test]
fn production_draw_ends_at_its_first_loss() {
    let child = Child::default();
    let lose = held_after_commit(&child);
    let touches = Arc::new(AtomicUsize::new(0));
    let relaunches = Arc::new(AtomicUsize::new(0));
    let (link, states) = {
        let relaunches = Arc::clone(&relaunches);
        owned_link(
            counted(StartMode::Draw, Relaunch::Ordinary, &touches),
            &child,
            Then::ExitsAfterCommit(0),
            move |_, _, _| {
                relaunches.fetch_add(1, Ordering::SeqCst);
                Err(LinkError::Rejected.into())
            },
        )
    };
    until(&states, connected);
    drop(lose);
    until(&states, failed);
    worker_ended(&link);
    assert_eq!(link.reason(), Some(LinkRefusal::Lost));
    assert_eq!(relaunches.load(Ordering::SeqCst), 0);
    assert_eq!(touches.load(Ordering::SeqCst), 1);
    assert!(!link.retries());
}

#[test]
fn a_capped_link_cannot_start_a_fresh_budget_after_loss() {
    let start = ParentBoundStart {
        mode: StartMode::Normal,
        live_budget: Some(1),
    };
    let route = route(
        AtReady::new(|| Ok(())),
        start,
        ProductIdentity::DEV,
        NORMAL_OWNED,
    )
    .expect("the Mac's Dev edition owns its brain");
    let child = Child::default();
    let lose = held_after_commit(&child);
    let (link, states) = owned_link(route, &child, Then::ExitsAfterCommit(0), |_, _, _| {
        panic!("a capped link may not relaunch")
    });
    assert!(!link.retries(), "no Retry can reset the cap");
    until(&states, connected);
    drop(lose);
    until(&states, failed);
    worker_ended(&link);
    assert_eq!(link.reason(), Some(LinkRefusal::Lost));
}

/// Production's Normal relaunches a lost brain once, running the step at READY again, and a
/// second loss inside the window waits for Retry. Mutation: `NORMAL_OWNED` is `Never`.
#[test]
fn production_normal_relaunches_once_then_waits_for_retry() {
    let first = Child::default();
    let lose_first = held_after_commit(&first);
    let second = Child::default();
    let lose_second = held_after_commit(&second);
    let touches = Arc::new(AtomicUsize::new(0));
    let (link, states) = {
        let second = second.clone();
        owned_link(
            counted(StartMode::Normal, NORMAL_OWNED, &touches),
            &first,
            Then::ExitsAfterCommit(0),
            move |word, at_ready, by| {
                touched(word, &second, Then::ExitsAfterCommit(0), at_ready, by)
            },
        )
    };
    until(&states, connected);
    drop(lose_first);
    until(&states, connected);
    assert_eq!(
        touches.load(Ordering::SeqCst),
        2,
        "the step ran at each READY"
    );
    drop(lose_second);
    until(&states, failed);
    assert_eq!(link.reason(), Some(LinkRefusal::Lost));
    assert!(link.retries());
    assert_eq!(second.script().spawns, 1);
    assert!(link.begin_quit());
    link.finish_quit();
}

/// A first loss reconnects at once: the replacement keeps `Lost` while it starts, runs the step
/// at READY again, and clears the reason once it connects. Mutations: the builder drops the step
/// at READY; the reason is cleared at the attempt's start; it is never cleared.
#[test]
fn a_first_loss_reconnects_and_its_reason_lasts_until_the_replacement_connects() {
    let first = Child::default();
    let lose = held_after_commit(&first);
    let second = Child::default();
    let touches = Arc::new(AtomicUsize::new(0));
    let (entered, starting) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (link, states) = {
        let second = second.clone();
        owned_link(
            counted(StartMode::Normal, Relaunch::Ordinary, &touches),
            &first,
            Then::ExitsAfterCommit(0),
            move |word, at_ready, by| {
                let _told = entered.send(());
                let _released = released.recv_timeout(BOUND);
                touched(word, &second, Then::QuitExits(0), at_ready, by)
            },
        )
    };
    until(&states, connected);
    assert_eq!(link.reason(), None);
    drop(lose);
    starting
        .recv_timeout(BOUND)
        .expect("the replacement started");
    assert_eq!(
        link.reason(),
        Some(LinkRefusal::Lost),
        "kept while it starts"
    );
    drop(release);
    until(&states, connected);
    assert_eq!(link.reason(), None, "cleared once it connected");
    assert_eq!(
        touches.load(Ordering::SeqCst),
        2,
        "the step ran at each READY"
    );
    assert!(link.begin_quit());
    link.finish_quit();
    assert_eq!(second.script().spawns, 1);
}

/// A second loss inside the window waits for Retry with `Lost`. Mutation: the loop passes no last
/// loss.
#[test]
fn a_second_loss_inside_the_window_waits_for_retry() {
    let first = Child::default();
    let lose_first = held_after_commit(&first);
    let second = Child::default();
    let lose_second = held_after_commit(&second);
    let (link, states) = owned_link(
        counted(StartMode::Normal, Relaunch::Ordinary, &Arc::default()),
        &first,
        Then::ExitsAfterCommit(0),
        move |word, at_ready, by| touched(word, &second, Then::ExitsAfterCommit(0), at_ready, by),
    );
    until(&states, connected);
    drop(lose_first);
    until(&states, connected);
    drop(lose_second);
    until(&states, failed);
    assert_eq!(link.reason(), Some(LinkRefusal::Lost));
    assert!(link.retries());
    assert!(link.begin_quit());
    link.finish_quit();
}

/// Each Retry starts exactly one attempt, and each failure keeps its reason. Mutation: a consumed
/// Retry ends the link.
#[test]
fn each_retry_starts_one_attempt() {
    let child = Child::default();
    let attempts = Arc::new(AtomicUsize::new(0));
    let (link, states) = {
        let attempts = Arc::clone(&attempts);
        owned_link(
            counted(StartMode::Normal, Relaunch::Ordinary, &Arc::default()),
            &child,
            Then::ExitsBeforeReady(76),
            move |_, _, _| {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err(LinkError::Rejected.into())
            },
        )
    };
    for cycle in 0..3 {
        until(&states, failed);
        assert_eq!(attempts.load(Ordering::SeqCst), cycle, "cycle {cycle}");
        assert_eq!(link.reason(), Some(LinkRefusal::Connect), "cycle {cycle}");
        assert!(link.retry());
    }
    until(&states, failed);
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert!(link.begin_quit());
    link.finish_quit();
}

/// A Quit while the link waits for Retry starts nothing, not even its Connecting. Mutation: the
/// loop's own Quit check removed.
#[test]
fn a_quit_between_attempts_starts_nothing() {
    let child = Child::default();
    let attempts = Arc::new(AtomicUsize::new(0));
    let (link, states) = {
        let attempts = Arc::clone(&attempts);
        owned_link(
            counted(StartMode::Normal, Relaunch::Ordinary, &Arc::default()),
            &child,
            Then::ExitsBeforeReady(78),
            move |_, _, _| {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err(LinkError::Rejected.into())
            },
        )
    };
    until(&states, failed);
    assert!(link.begin_quit());
    let _asked = link.retry();
    link.finish_quit();
    hang_guard(&states);
    let mut after = Vec::new();
    while let Ok(event) = states.recv_blocking() {
        after.push(event);
    }
    assert!(
        !after
            .iter()
            .any(|event| matches!(event, LinkEvent::State(LinkState::Connecting))),
        "no attempt began after the Quit"
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 0);
    assert_eq!(child.script().spawns, 1);
    assert_eq!(link.reason(), Some(LinkRefusal::FolderUntrusted));
}

/// A Quit that tears down the attempt after a refusal leaves that refusal, the only diagnosis.
/// Mutation: the reason is cleared when an attempt starts, or by a Quit's teardown.
#[test]
fn a_quit_during_the_next_attempt_keeps_the_refusal_before_it() {
    let child = Child::default();
    let (entered, starting) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (link, states) = owned_link(
        counted(StartMode::Normal, Relaunch::Ordinary, &Arc::default()),
        &child,
        Then::ExitsBeforeReady(78),
        move |_, _, _| {
            let _told = entered.send(());
            let _released = released.recv_timeout(BOUND);
            Err(LinkError::Quitting.into())
        },
    );
    until(&states, failed);
    assert_eq!(link.reason(), Some(LinkRefusal::FolderUntrusted));
    assert!(link.retry());
    starting.recv_timeout(BOUND).expect("the Retry's attempt");
    assert!(link.begin_quit());
    drop(release);
    link.finish_quit();
    assert_eq!(link.reason(), Some(LinkRefusal::FolderUntrusted));
}

/// A loss seen before a Quit that lands during settlement keeps both `Lost` and the child's
/// receipt. Mutation: the loss is recorded only after settlement.
#[test]
fn a_loss_before_a_quit_during_settlement_keeps_both() {
    let child = Child::default();
    let lose = held_after_commit(&child);
    let (link, states) = owned_link(
        counted(StartMode::Normal, Relaunch::Ordinary, &Arc::default()),
        &child,
        Then::ExitsAfterCommit(0),
        refused_owned,
    );
    until(&states, connected);
    let (entered, polling) = mpsc::channel();
    let (unblock, blocks) = mpsc::channel();
    child.script().poll_blocks = Some((entered, blocks));
    polling
        .recv_timeout(BOUND)
        .expect("the owner is inside its poll");
    drop(lose);
    reads(&link, Some(LinkRefusal::Lost));
    assert!(link.begin_quit());
    drop(unblock);
    link.finish_quit();
    assert_eq!(link.reason(), Some(LinkRefusal::Lost));
    assert_eq!(
        link.quit_end(),
        ended(Some(1), QuitOutcome::Reaped(Exit::Code(0)))
    );
}

fn refused_owned(_: &Arc<SpawnWord>, _: Option<&AtReady>, _: Instant) -> Attempt {
    Err(LinkError::Rejected.into())
}

/// A step at READY that refuses a changed root ends the attempt with that kind and reads no
/// item. Mutation: the step's refusal is dropped.
#[test]
fn a_refused_step_at_a_later_ready_fails_that_attempt_with_its_kind() {
    let child = Child::default();
    child.script().grace = Some(BOUND);
    let (events, states) = async_channel::unbounded();
    let route = route(
        AtReady::new(|| Err(FirstTouchError::Refused)),
        StartMode::Normal.into(),
        ProductIdentity::DEV,
        Relaunch::Ordinary,
    )
    .expect("the Mac's Dev edition owns its brain");
    let link = {
        start_scripted_owned(
            events,
            AudioSession::Legacy,
            route,
            move |word, at_ready, by| {
                let touch = at_ready.expect("a step at READY");
                connect_pair_with(
                    |_| {
                        let owner = owned(&child, word).map_err(NotStarted::Refused)?;
                        Ok((owner, brain(&child, Then::ExitsOnEof(0))))
                    },
                    || Ok(()),
                    || touch.run(),
                    |_| panic!("no item read after a refused step"),
                    Channel::Dev,
                    AudioSession::Legacy,
                    None,
                    by,
                    || Some(DrawingText::default()),
                )
                .map(|(connection, owner)| (connection, Some(owner)))
            },
        )
        .expect("a scripted owned link")
    };
    until(&states, failed);
    assert_eq!(
        link.reason(),
        Some(LinkRefusal::FirstTouch(FirstTouchError::Refused))
    );
    assert!(link.retries(), "an ordinary link waits for Retry");
    assert!(link.begin_quit());
    link.finish_quit();
}

/// Each failure replaces the reason, a refusal after READY included, and only a connect clears
/// it. Mutation: the first reason wins until a success.
#[test]
fn each_attempt_replaces_the_reason_until_one_connects() {
    let first = Child::default();
    let after_ready = Child::default();
    after_ready.script().grace = Some(BOUND);
    let last = Child::default();
    let mut step = 0;
    let (link, states) = {
        owned_link(
            counted(StartMode::Normal, Relaunch::Ordinary, &Arc::default()),
            &first,
            Then::ExitsBeforeReady(78),
            move |word, at_ready, by| {
                step += 1;
                match step {
                    1 => Err(LinkError::EraseOwed.into()),
                    2 => connect_pair_with(
                        |_| {
                            let owner = owned(&after_ready, word).map_err(NotStarted::Refused)?;
                            Ok((owner, brain(&after_ready, Then::ExitsOnEof(79))))
                        },
                        || Ok(()),
                        || at_ready.expect("a step at READY").run(),
                        |_| Err(kumochi_storage::ItemError::Missing),
                        Channel::Dev,
                        AudioSession::Legacy,
                        None,
                        by,
                        || Some(DrawingText::default()),
                    )
                    .map(|(connection, owner)| (connection, Some(owner))),
                    _ => touched(word, &last, Then::QuitExits(0), at_ready, by),
                }
            },
        )
    };
    let mut seen = Vec::new();
    for _ in 0..3 {
        until(&states, failed);
        seen.push(link.reason());
        assert!(link.retry());
    }
    until(&states, connected);
    assert_eq!(
        seen,
        [
            Some(LinkRefusal::FolderUntrusted),
            Some(LinkRefusal::EraseOwed),
            Some(LinkRefusal::StoreRetired),
        ]
    );
    assert_eq!(link.reason(), None);
    assert!(link.begin_quit());
    link.finish_quit();
}
