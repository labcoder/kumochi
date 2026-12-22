//! A failed user turn sent again: which deliveries allow it, once, for the thread's newest turn
//! only, with its words and no screen; how its page reads; and what the model's context leaves out.

use kumochi_protocol::message::{
    DeliveryProof, EventId, HeldScreen, HistoryFailure, HistoryFailureCause, PageEventKind,
    RepeatHow, RunId, ThreadId,
};
use rusqlite::Connection;

use super::context::Snapshot;
use super::threads::LocalClaim;
use super::{
    Begun, EventKind, Failure, Interruption, NewEvent, RunEnd, Store, UnsentScreen, schema,
};
use crate::context::Body;
use crate::test_support::Scratch;

const WORDS: &str = "What changed in the release notes?";

/// How a turn ended, and what repeating it as `TryAgain` and as `AskAgain` does.
type Case = (fn() -> RunEnd, [Begun; 2]);

fn failure(delivery: DeliveryProof) -> RunEnd {
    RunEnd::Failed(Failure::Connection(HistoryFailure {
        cause: HistoryFailureCause::AnthropicCredit,
        delivery,
    }))
}

fn next(store: &Store) -> (ThreadId, RunId) {
    let (thread, run) = store.high_water().expect("high water");
    (ThreadId(thread.0 + 1), RunId(run.0 + 1))
}

/// The id of the newest event of `thread`.
fn newest(store: &Store, thread: ThreadId) -> EventId {
    let (rows, _) = store.pages().events_page(thread, None, 1).expect("page");
    rows[0].id
}

/// A new thread whose one turn, carrying `held`, ended as `end` after `answer`; its user event.
fn ended(
    store: &mut Store,
    held: Option<HeldScreen>,
    answer: Option<&str>,
    end: RunEnd,
) -> (ThreadId, EventId) {
    let (thread, run) = next(store);
    store
        .begin_held_turn(thread, Some("t"), run, WORDS, held)
        .expect("turn");
    let user = newest(store, thread);
    let events: Vec<NewEvent<'_>> = answer
        .map(|text| NewEvent {
            kind: EventKind::AssistantText,
            text: Some(text),
            body: None,
        })
        .into_iter()
        .collect();
    store.end_run(thread, run, &events, end).expect("ended");
    (thread, user)
}

fn repeat(store: &mut Store, thread: ThreadId, event: EventId, how: RepeatHow) -> Begun {
    let (_, run) = next(store);
    store
        .begin_repeat(thread, run, event, how, None, None)
        .expect("store")
}

/// The newest run's turn text, screen and link.
fn newest_run(store: &Store) -> (String, Option<String>, Option<i64>, Option<String>) {
    store
        .conn
        .query_row(
            "SELECT e.text, r.screen, r.repeats, r.repeat FROM runs r
             JOIN events e ON e.run = r.id AND e.kind = 'user'
             ORDER BY r.id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("a run")
}

fn id(event: EventId) -> i64 {
    i64::try_from(event.0).expect("small id")
}

#[test]
fn a_failed_turn_is_repeated_once_as_its_delivery_allows_with_its_words() {
    use Begun::{Stored, Unrepeatable};
    use RepeatHow::{AskAgain, TryAgain};
    let stopped = || RunEnd::Interrupted(Interruption::Stop);
    let replaced = || RunEnd::Interrupted(Interruption::Replaced);
    let unsent = || RunEnd::Interrupted(Interruption::ReplacedUnsent);
    let stopped_unsent = || RunEnd::Interrupted(Interruption::StoppedUnsent);
    let cases: [Case; 10] = [
        (|| failure(DeliveryProof::NotSent), [Stored, Unrepeatable]),
        (
            || failure(DeliveryProof::NotAccepted),
            [Unrepeatable, Unrepeatable],
        ),
        (
            || failure(DeliveryProof::PartialAnswer),
            [Unrepeatable, Stored],
        ),
        (|| failure(DeliveryProof::Unproven), [Unrepeatable, Stored]),
        (|| RunEnd::Failed(Failure::Engine), [Unrepeatable, Stored]),
        (|| RunEnd::Done, [Unrepeatable, Unrepeatable]),
        (stopped, [Unrepeatable, Unrepeatable]),
        (replaced, [Unrepeatable, Unrepeatable]),
        (unsent, [Stored, Unrepeatable]),
        (stopped_unsent, [Stored, Unrepeatable]),
    ];
    let scratch = Scratch::new("repeat-delivery");
    let mut store = Store::open(&scratch.db()).expect("store");
    for (end, expected) in cases {
        for (how, expected) in [TryAgain, AskAgain].into_iter().zip(expected) {
            let (thread, event) = ended(&mut store, None, None, end());
            assert_eq!(repeat(&mut store, thread, event, how), expected, "{how:?}");
            if expected == Stored {
                let column = match how {
                    TryAgain => "try_again",
                    AskAgain => "ask_again",
                };
                assert_eq!(
                    newest_run(&store),
                    (
                        WORDS.to_owned(),
                        None,
                        Some(id(event)),
                        Some(column.to_owned())
                    )
                );
                assert_eq!(
                    repeat(&mut store, thread, event, how),
                    Unrepeatable,
                    "once only"
                );
            }
        }
    }
}

/// A local task bound to one server never repeats under another's tag, or under another
/// endpoint of the same tag, and nothing is written.
#[test]
fn a_repeat_under_another_servers_tag_is_moved() {
    use crate::context::ConnectionTag;

    let scratch = Scratch::new("repeat-moved");
    let mut store = Store::open(&scratch.db()).expect("store");
    let (thread, event) = ended(&mut store, None, None, failure(DeliveryProof::NotSent));
    let runs = store
        .conn
        .query_row("SELECT count(*) FROM runs", [], |row| row.get::<_, i64>(0))
        .expect("count");
    store
        .conn
        .execute(
            "UPDATE threads SET model = 'local-model', effort = 'low', connection = 'local_chat',
             local_tag = ?2 WHERE id = ?1",
            rusqlite::params![
                i64::try_from(thread.0).expect("small id"),
                7_u64.to_be_bytes().to_vec()
            ],
        )
        .expect("bound");
    store
        .conn
        .execute(
            "INSERT INTO local_tags (tag, endpoint, model)
             VALUES (?1, '127.0.0.1:1', 'local-model')",
            rusqlite::params![7_u64.to_be_bytes().to_vec()],
        )
        .expect("the tag's identity");
    let (_, run) = next(&store);
    let model = kumochi_protocol::message::LocalModelId::new("local-model").expect("id");
    let slug = kumochi_protocol::message::ModelSlug::new("local-model").expect("slug");
    assert_eq!(
        store
            .begin_repeat(
                thread,
                run,
                event,
                RepeatHow::TryAgain,
                Some(LocalClaim {
                    tag: ConnectionTag(9),
                    endpoint: "127.0.0.1:1",
                    model: &model,
                    slug: &slug,
                }),
                None
            )
            .expect("store"),
        Begun::LocalMoved
    );
    assert_eq!(
        store
            .begin_repeat(
                thread,
                run,
                event,
                RepeatHow::TryAgain,
                Some(LocalClaim {
                    tag: ConnectionTag(7),
                    endpoint: "127.0.0.1:2",
                    model: &model,
                    slug: &slug,
                }),
                None
            )
            .expect("store"),
        Begun::LocalMoved,
        "the same tag under another endpoint"
    );
    assert_eq!(
        store
            .conn
            .query_row("SELECT count(*) FROM runs", [], |row| row.get::<_, i64>(0))
            .expect("count"),
        runs,
        "nothing was written"
    );
}

#[test]
fn only_the_live_threads_newest_user_turn_is_repeated() {
    let scratch = Scratch::new("repeat-newest");
    let mut store = Store::open(&scratch.db()).expect("store");
    let (thread, first) = ended(&mut store, None, None, failure(DeliveryProof::NotSent));
    let (other, elsewhere) = ended(&mut store, None, None, failure(DeliveryProof::NotSent));
    assert_eq!(
        repeat(&mut store, thread, elsewhere, RepeatHow::TryAgain),
        Begun::Unrepeatable,
        "another thread's turn"
    );
    assert_eq!(
        repeat(&mut store, ThreadId(999), elsewhere, RepeatHow::TryAgain),
        Begun::Unrepeatable,
        "a thread with no turns"
    );
    let (_, run) = next(&store);
    store
        .begin_turn(thread, None, run, "Newer")
        .expect("newer turn");
    store
        .end_run(thread, run, &[], failure(DeliveryProof::NotSent))
        .expect("ended");
    assert_eq!(
        repeat(&mut store, thread, first, RepeatHow::TryAgain),
        Begun::Unrepeatable,
        "not the newest"
    );
    store
        .conn
        .execute(
            "UPDATE threads SET state = 'deleting' WHERE id = ?1",
            [i64::try_from(other.0).expect("small id")],
        )
        .expect("deleting");
    assert_eq!(
        repeat(&mut store, other, elsewhere, RepeatHow::TryAgain),
        Begun::Unrepeatable,
        "a thread being deleted"
    );
    let (thread, answered) = ended(
        &mut store,
        None,
        Some("half"),
        failure(DeliveryProof::PartialAnswer),
    );
    let answer = newest(&store, thread);
    assert_ne!(answer, answered);
    assert_eq!(
        repeat(&mut store, thread, answer, RepeatHow::AskAgain),
        Begun::Unrepeatable,
        "an answer"
    );
    assert_eq!(
        repeat(&mut store, thread, answered, RepeatHow::AskAgain),
        Begun::Stored
    );
}

#[test]
fn a_holds_repeat_carries_its_words_alone_and_its_original_keeps_what_it_was_stored_with() {
    let scratch = Scratch::new("repeat-held");
    let mut store = Store::open(&scratch.db()).expect("store");
    let not_sent = HistoryFailure {
        cause: HistoryFailureCause::AnthropicCredit,
        delivery: DeliveryProof::NotSent,
    };
    let (thread, event) = ended(
        &mut store,
        Some(HeldScreen::NotIncluded(
            kumochi_protocol::message::ScreenClass::Changed,
        )),
        None,
        RunEnd::Failed(Failure::Connection(not_sent)),
    );
    assert_eq!(
        repeat(&mut store, thread, event, RepeatHow::TryAgain),
        Begun::Stored
    );
    assert_eq!(newest_run(&store).1, None, "no screen goes with a repeat");
    let (rows, _) = store.pages().events_page(thread, None, 10).expect("page");
    let kinds: Vec<_> = rows
        .iter()
        .rev()
        .map(|row| (row.id, row.kind.clone()))
        .collect();
    assert_eq!(
        kinds[0],
        (
            event,
            PageEventKind::Repeated {
                how: RepeatHow::TryAgain,
                failure: Some(not_sent),
                screen: Some(HeldScreen::NotIncluded(
                    kumochi_protocol::message::ScreenClass::Changed
                )),
            }
        )
    );
    assert_eq!(kinds[1].1, PageEventKind::User, "the repeat, still active");

    let (thread, event) = ended(&mut store, None, None, RunEnd::Failed(Failure::Engine));
    assert_eq!(
        repeat(&mut store, thread, event, RepeatHow::AskAgain),
        Begun::Stored
    );
    let (rows, _) = store.pages().events_page(thread, None, 10).expect("page");
    assert_eq!(
        rows.last().map(|row| row.kind.clone()),
        Some(PageEventKind::Repeated {
            how: RepeatHow::AskAgain,
            failure: None,
            screen: None,
        })
    );

    // A held picture proved unsent: its mark stays, and the repeat still takes words alone.
    let (thread, run) = next(&store);
    store
        .begin_held_turn(thread, Some("t"), run, WORDS, Some(HeldScreen::Screen))
        .expect("turn");
    let event = newest(&store, thread);
    assert!(store.grant_screen(run).expect("authorized"));
    store
        .unsent_screen(run, UnsentScreen::Unsent)
        .expect("proved unsent");
    store
        .end_run(
            thread,
            run,
            &[],
            RunEnd::Failed(Failure::Connection(not_sent)),
        )
        .expect("ended");
    assert_eq!(
        repeat(&mut store, thread, event, RepeatHow::TryAgain),
        Begun::Stored
    );
    let (text, screen, ..) = newest_run(&store);
    assert_eq!((text.as_str(), screen), (WORDS, None), "the words alone");
    let (rows, _) = store.pages().events_page(thread, None, 10).expect("page");
    let kinds: Vec<_> = rows
        .iter()
        .rev()
        .map(|row| (row.id, row.kind.clone()))
        .collect();
    assert_eq!(
        kinds[0],
        (
            event,
            PageEventKind::Repeated {
                how: RepeatHow::TryAgain,
                failure: Some(not_sent),
                screen: Some(HeldScreen::Unsent),
            }
        )
    );
    assert_eq!(kinds[1].1, PageEventKind::User, "the repeat, still active");
}

#[test]
fn a_repeated_turn_and_its_partial_answer_stay_out_of_the_models_context() {
    let scratch = Scratch::new("repeat-context");
    let mut store = Store::open(&scratch.db()).expect("store");
    let (thread, event) = ended(
        &mut store,
        None,
        Some("Two things: pri"),
        failure(DeliveryProof::PartialAnswer),
    );
    assert_eq!(
        repeat(&mut store, thread, event, RepeatHow::AskAgain),
        Begun::Stored
    );
    let snapshot = Snapshot::begin(&store.conn).expect("snapshot");
    let said: Vec<String> = snapshot
        .conversation(thread, None, usize::MAX)
        .expect("conversation")
        .into_iter()
        .map(|item| match item.body {
            Body::User(text) => format!("user: {text}"),
            Body::Assistant(text) => format!("assistant: {text}"),
            _ => "other".to_owned(),
        })
        .collect();
    assert_eq!(said, [format!("user: {WORDS}")]);
    let (spoken, _) = snapshot
        .span(thread, None, EventId(u64::from(u32::MAX)), usize::MAX)
        .expect("span");
    assert_eq!(
        spoken
            .iter()
            .map(|said| said.text.as_str())
            .collect::<Vec<_>>(),
        [WORDS]
    );
    let quoted = snapshot
        .excerpt(thread, EventId(1), EventId(u64::from(u32::MAX)), usize::MAX)
        .expect("excerpt");
    assert_eq!(quoted.text, format!("user: {WORDS}"));
}

#[test]
fn a_v18_store_migrates_to_v19_and_an_event_is_repeated_by_one_run_at_most() {
    let scratch = Scratch::new("repeat-upgrade");
    std::fs::create_dir_all(scratch.db().parent().expect("a folder")).expect("folder");
    let mut conn = Connection::open(scratch.db()).expect("file");
    schema::migrate_to(&mut conn, 18).expect("V18");
    conn.execute_batch(
        "INSERT INTO threads (id, title, created_ms, updated_ms) VALUES (5, 't', 1, 1);
         INSERT INTO runs (id, thread, state, started_ms, ended_ms) VALUES (7, 5, 'failed', 1, 2);
         INSERT INTO events (id, thread, run, kind, text, created_ms)
             VALUES (9, 5, 7, 'user', 'words', 3);",
    )
    .expect("V18 rows");
    drop(conn);
    let store = Store::open(&scratch.db()).expect("opens at V19");
    let link: (Option<i64>, Option<String>) = store
        .conn
        .query_row("SELECT repeats, repeat FROM runs WHERE id = 7", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .expect("row");
    assert_eq!(link, (None, None));
    let insert = |run: i64| {
        store.conn.execute(
            "INSERT INTO runs (id, thread, state, started_ms, repeats, repeat)
             VALUES (?1, 5, 'active', 4, 9, 'ask_again')",
            [run],
        )
    };
    assert_eq!(insert(8).expect("the first repeat"), 1);
    let refused = |result: rusqlite::Result<usize>| {
        matches!(result, Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation)
    };
    assert!(refused(insert(10)), "a second repeat of event 9");
    assert!(
        refused(store.conn.execute(
            "INSERT INTO runs (id, thread, state, started_ms, repeats)
             VALUES (11, 5, 'active', 4, 3)",
            [],
        )),
        "a link without how"
    );
}

/// A message replaced before any request carried it reads as not sent only while no later turn of
/// its thread may have sent it as history: a later turn also recorded as not sent leaves it so, a
/// working, answered, stopped or unproven one doesn't, and neither does another thread's turn
/// change it. Repeating it leaves it out of the history, so it stays not sent.
/// Mutations: drop the later-turn check; count an earlier turn, or another thread's; check only the
/// newest turn; drop the repeat's exception.
#[test]
fn a_replaced_unsent_message_reads_not_sent_until_a_later_turn_may_have_carried_it() {
    let not_sent = HistoryFailure {
        cause: HistoryFailureCause::Replaced,
        delivery: DeliveryProof::NotSent,
    };
    let unsent = || RunEnd::Interrupted(Interruption::ReplacedUnsent);
    let labelled = PageEventKind::ConnectionFailed {
        failure: not_sent,
        screen: None,
    };
    let scratch = Scratch::new("replaced-unsent");
    let mut store = Store::open(&scratch.db()).expect("store");
    let kind = |store: &Store, thread, event| {
        let (rows, _) = store.pages().events_page(thread, None, 10).expect("page");
        let row = rows.into_iter().find(|row| row.id == event);
        row.expect("the message").kind
    };
    let turn = |store: &mut Store, thread, end| {
        let (_, run) = next(store);
        store.begin_turn(thread, None, run, "more").expect("turn");
        let event = newest(store, thread);
        store.end_run(thread, run, &[], end).expect("ended");
        event
    };
    let later: [(fn() -> RunEnd, bool); 7] = [
        (|| failure(DeliveryProof::NotSent), true),
        (|| RunEnd::Interrupted(Interruption::ReplacedUnsent), true),
        (|| failure(DeliveryProof::NotAccepted), false),
        (|| RunEnd::Failed(Failure::Engine), false),
        (|| RunEnd::Done, false),
        (|| RunEnd::Interrupted(Interruption::Replaced), false),
        (|| RunEnd::Interrupted(Interruption::Stop), false),
    ];
    for (end, stays) in later {
        let (thread, _) = ended(&mut store, None, None, RunEnd::Done);
        let event = turn(&mut store, thread, unsent());
        ended(&mut store, None, None, RunEnd::Done);
        assert_eq!(
            kind(&store, thread, event),
            labelled,
            "an earlier turn's or another thread's"
        );
        let (_, run) = next(&store);
        store.begin_turn(thread, None, run, "ok").expect("turn");
        assert_eq!(kind(&store, thread, event), PageEventKind::User, "working");
        store.end_run(thread, run, &[], end()).expect("ended");
        let expected = if stays {
            labelled.clone()
        } else {
            PageEventKind::User
        };
        assert_eq!(kind(&store, thread, event), expected, "{:?}", end());
        turn(&mut store, thread, failure(DeliveryProof::NotSent));
        assert_eq!(
            kind(&store, thread, event),
            expected,
            "{:?}, then not sent",
            end()
        );
    }

    let (thread, event) = ended(&mut store, None, None, unsent());
    let how = RepeatHow::TryAgain;
    assert_eq!(repeat(&mut store, thread, event, how), Begun::Stored);
    assert_eq!(
        kind(&store, thread, event),
        PageEventKind::Repeated {
            how,
            failure: Some(not_sent),
            screen: None,
        }
    );
}

/// A message stopped before any request carried it reads as not sent by the same rule: until a later
/// turn of its thread may have sent it as history, and for good once repeated. One stopped after its
/// grant makes no claim. Mutations: leave stopped messages unmarked; mark every stopped message.
#[test]
fn a_stopped_unsent_message_reads_not_sent_until_a_later_turn_may_have_carried_it() {
    let unsent = || RunEnd::Interrupted(Interruption::StoppedUnsent);
    let not_sent = HistoryFailure {
        cause: HistoryFailureCause::Stopped,
        delivery: DeliveryProof::NotSent,
    };
    let labelled = PageEventKind::ConnectionFailed {
        failure: not_sent,
        screen: None,
    };
    let scratch = Scratch::new("stopped-unsent");
    let mut store = Store::open(&scratch.db()).expect("store");
    let kind = |store: &Store, thread, event| {
        let (rows, _) = store.pages().events_page(thread, None, 10).expect("page");
        let row = rows.into_iter().find(|row| row.id == event);
        row.expect("the message").kind
    };
    let (sent, event) = ended(
        &mut store,
        None,
        None,
        RunEnd::Interrupted(Interruption::Stop),
    );
    assert_eq!(kind(&store, sent, event), PageEventKind::User, "sent");

    let (thread, event) = ended(&mut store, None, None, unsent());
    assert_eq!(kind(&store, thread, event), labelled, "the newest");
    for (end, expected) in [
        (unsent(), labelled),
        (RunEnd::Interrupted(Interruption::Stop), PageEventKind::User),
    ] {
        let (_, run) = next(&store);
        store.begin_turn(thread, None, run, "more").expect("turn");
        store.end_run(thread, run, &[], end).expect("ended");
        assert_eq!(kind(&store, thread, event), expected, "{end:?}");
    }

    let (thread, event) = ended(&mut store, None, None, unsent());
    let how = RepeatHow::TryAgain;
    assert_eq!(repeat(&mut store, thread, event, how), Begun::Stored);
    assert_eq!(
        kind(&store, thread, event),
        PageEventKind::Repeated {
            how,
            failure: Some(not_sent),
            screen: None,
        }
    );
}

/// Whatever the cause, a message recorded as not sent or not accepted stops saying so once a later
/// turn of its thread may have delivered it as history. The newest message keeps its record, and
/// so does one followed only by turns that delivered no more than it did, or repeated. Any other
/// delivery keeps its record for good. Mutations: apply the later-turn check to replaced messages
/// alone, to not sent alone or to every delivery; count a rejected turn as a delivery, or as unsent.
#[test]
fn an_undelivered_message_reads_so_only_until_a_later_turn_may_have_carried_it() {
    let scratch = Scratch::new("not-sent-carried");
    let mut store = Store::open(&scratch.db()).expect("store");
    let turn = |store: &mut Store, thread, end| {
        let (_, run) = next(store);
        store.begin_turn(thread, None, run, "more").expect("turn");
        store.end_run(thread, run, &[], end).expect("ended");
        newest(store, thread)
    };
    let kind = |store: &Store, thread, event| {
        let (rows, _) = store.pages().events_page(thread, None, 10).expect("page");
        let row = rows.into_iter().find(|row| row.id == event);
        row.expect("the message").kind
    };
    for cause in [
        HistoryFailureCause::ChatGptSignIn,
        HistoryFailureCause::ChatGptUsageLimit,
        HistoryFailureCause::AnthropicKeyRejected,
        HistoryFailureCause::AnthropicCredit,
        HistoryFailureCause::ClaudeCodeSignedOut,
        HistoryFailureCause::LiveBudgetSpent,
        HistoryFailureCause::Refused,
        HistoryFailureCause::AnthropicRetention,
    ] {
        for delivery in [
            DeliveryProof::NotSent,
            DeliveryProof::NotAccepted,
            DeliveryProof::PartialAnswer,
            DeliveryProof::Unproven,
        ] {
            let recorded = HistoryFailure { cause, delivery };
            let end = || RunEnd::Failed(Failure::Connection(recorded));
            let said = PageEventKind::ConnectionFailed {
                failure: recorded,
                screen: None,
            };
            let (thread, _) = ended(&mut store, None, None, RunEnd::Done);
            let event = turn(&mut store, thread, end());
            assert_eq!(kind(&store, thread, event), said, "the newest");
            let (rejected, answered) = match delivery {
                DeliveryProof::NotSent => (PageEventKind::User, PageEventKind::User),
                DeliveryProof::NotAccepted => (said.clone(), PageEventKind::User),
                DeliveryProof::PartialAnswer | DeliveryProof::Unproven => {
                    (said.clone(), said.clone())
                }
            };
            for (end, expected) in [
                (failure(DeliveryProof::NotSent), said),
                (failure(DeliveryProof::NotAccepted), rejected),
                (RunEnd::Done, answered),
            ] {
                turn(&mut store, thread, end);
                assert_eq!(
                    kind(&store, thread, event),
                    expected,
                    "{recorded:?}, {end:?}"
                );
            }
        }
        let failure = HistoryFailure {
            cause,
            delivery: DeliveryProof::NotSent,
        };
        let end = RunEnd::Failed(Failure::Connection(failure));
        let (thread, event) = ended(&mut store, None, None, end);
        drop(store);
        store = Store::open(&scratch.db()).expect("reopened");
        let said = PageEventKind::ConnectionFailed {
            failure,
            screen: None,
        };
        assert_eq!(kind(&store, thread, event), said, "the newest, reopened");
        let how = RepeatHow::TryAgain;
        assert_eq!(repeat(&mut store, thread, event, how), Begun::Stored);
        assert_eq!(
            kind(&store, thread, event),
            PageEventKind::Repeated {
                how,
                failure: Some(failure),
                screen: None,
            }
        );
    }
}
