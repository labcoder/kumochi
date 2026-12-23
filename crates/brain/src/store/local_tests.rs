//! A local task's binding to the server its first stored turn arrived under.

use std::sync::LazyLock;

use kumochi_protocol::message::{LocalModelId, ModelSlug, RunId, ThreadId};
use rusqlite::{Connection, params};

use super::tests::store_at;
use super::{Claim, LocalBind, LocalClaim, Store, StoreError};
use crate::context::ConnectionTag;
use crate::test_support::Scratch;

static MODEL: LazyLock<LocalModelId> =
    LazyLock::new(|| LocalModelId::new("local-model").expect("id"));
/// What [`fresh`]'s choice names its server by.
static CHOSEN: LazyLock<ModelSlug> = LazyLock::new(|| ModelSlug::new("local-model").expect("slug"));

fn opened(scratch: &Scratch) -> Store {
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("recover");
    store
}

/// A task saved on the local route with no runs or events, as a new local task starts.
fn fresh(conn: &Connection, id: i64, connection: &str) {
    conn.execute(
        "INSERT INTO threads (id, title, created_ms, updated_ms, model, effort, connection)
         VALUES (?1, 'local', 1, 1, 'local-model', 'low', ?2)",
        params![id, connection],
    )
    .expect("a fresh task");
}

fn tag_of(conn: &Connection, id: i64) -> Option<Vec<u8>> {
    conn.query_row("SELECT local_tag FROM threads WHERE id = ?1", [id], |row| {
        row.get(0)
    })
    .expect("the thread")
}

/// A claim on `tag` under one made-up server, for tests that only name the tag.
fn claim(tag: ConnectionTag) -> LocalClaim<'static> {
    LocalClaim {
        tag,
        endpoint: "127.0.0.1:1",
        model: &MODEL,
        slug: &CHOSEN,
        default: None,
    }
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).expect("count")
}

#[test]
fn a_fresh_local_task_binds_to_its_first_server_and_keeps_it() {
    let scratch = Scratch::new("local-bind-fresh");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    let first = ConnectionTag(7);
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(first), RunId(1), "first", None)
            .expect("stored"),
        LocalBind::Bound
    );
    assert_eq!(
        tag_of(store.conn_for_tests(), 2),
        Some(7_u64.to_be_bytes().to_vec())
    );
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(first), RunId(2), "again", None)
            .expect("stored"),
        LocalBind::Bound
    );
    assert_eq!(
        store
            .begin_local_turn(
                ThreadId(2),
                claim(ConnectionTag(9)),
                RunId(3),
                "moved",
                None
            )
            .expect("refused"),
        LocalBind::Moved
    );
    drop(store);
    let mut store = Store::open(&scratch.db()).expect("reopen");
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(first), RunId(4), "after restart", None)
            .expect("stored"),
        LocalBind::Bound
    );
    assert_eq!(
        store
            .begin_local_turn(
                ThreadId(2),
                claim(ConnectionTag(9)),
                RunId(5),
                "moved",
                None
            )
            .expect("refused"),
        LocalBind::Moved
    );
    let conn = store.conn_for_tests();
    assert_eq!(tag_of(conn, 2), Some(7_u64.to_be_bytes().to_vec()));
    assert_eq!(count(conn, "SELECT count(*) FROM runs WHERE thread = 2"), 3);
    assert_eq!(
        count(
            conn,
            "SELECT count(*) FROM events WHERE thread = 2 AND kind = 'user'"
        ),
        3
    );
    assert_eq!(
        count(conn, "SELECT count(*) FROM events WHERE text = 'moved'"),
        0
    );
}

#[test]
fn the_largest_tag_round_trips() {
    let scratch = Scratch::new("local-bind-max");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    let tag = ConnectionTag(u64::MAX);
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(tag), RunId(1), "first", None)
            .expect("stored"),
        LocalBind::Bound
    );
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(tag), RunId(2), "again", None)
            .expect("stored"),
        LocalBind::Bound
    );
    assert_eq!(tag_of(store.conn_for_tests(), 2), Some(vec![0xff; 8]));
}

/// The zero tag, a cloud task, Kumo's chat with no local choice and a missing thread store nothing.
#[test]
fn only_a_local_choice_and_a_real_tag_take_a_local_turn() {
    let scratch = Scratch::new("local-bind-refused");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    fresh(store.conn_for_tests(), 3, "chatgpt");
    let main: i64 = store
        .conn_for_tests()
        .query_row("SELECT id FROM threads WHERE kind = 'main'", [], |row| {
            row.get(0)
        })
        .expect("main");
    let main = ThreadId(u64::try_from(main).expect("positive"));
    for (thread, tag) in [
        (ThreadId(2), ConnectionTag(0)),
        (ThreadId(3), ConnectionTag(7)),
        (main, ConnectionTag(7)),
        (ThreadId(40), ConnectionTag(7)),
    ] {
        assert_eq!(
            store
                .begin_local_turn(thread, claim(tag), RunId(1), "refused", None)
                .expect("refused"),
            LocalBind::Refused,
            "{thread:?}"
        );
    }
    let conn = store.conn_for_tests();
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 0);
    assert_eq!(
        count(conn, "SELECT count(*) FROM events WHERE text = 'refused'"),
        0
    );
    assert_eq!(
        count(
            conn,
            "SELECT count(*) FROM threads WHERE local_tag IS NOT NULL"
        ),
        0
    );
}

/// A V14 task that was saved local after it had history opens unbound and is never adopted.
#[test]
fn a_local_task_with_history_from_before_binding_is_never_adopted() {
    let scratch = Scratch::new("local-bind-v14");
    let db = store_at(scratch.dir(), 14);
    let conn = Connection::open(&db).expect("raw");
    fresh(&conn, 2, "local_chat");
    conn.execute_batch(
        "INSERT INTO runs (id, thread, state, started_ms) VALUES (1, 2, 'done', 1);
         INSERT INTO events (thread, run, kind, text, created_ms) VALUES (2, 1, 'user', 'old', 1);",
    )
    .expect("history from before binding");
    drop(conn);
    let mut store = Store::open_existing(&db).expect("migrated");
    assert_eq!(tag_of(store.conn_for_tests(), 2), None);
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(ConnectionTag(7)), RunId(2), "new", None)
            .expect("refused"),
        LocalBind::Refused
    );
    let conn = store.conn_for_tests();
    assert_eq!(tag_of(conn, 2), None);
    assert_eq!(count(conn, "SELECT count(*) FROM runs WHERE thread = 2"), 1);
    assert_eq!(
        count(conn, "SELECT count(*) FROM events WHERE thread = 2"),
        1
    );
}

/// A turn whose run id isn't new fails, and the binding it would have stamped goes with it.
#[test]
fn a_failed_turn_leaves_its_task_unbound() {
    let scratch = Scratch::new("local-bind-rollback");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    store
        .conn_for_tests()
        .execute(
            "INSERT INTO sqlite_sequence (name, seq) SELECT 'runs', 5
             WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'runs')",
            [],
        )
        .expect("runs used up to 5");
    assert!(matches!(
        store.begin_local_turn(
            ThreadId(2),
            claim(ConnectionTag(7)),
            RunId(5),
            "stale",
            None
        ),
        Err(StoreError::StaleId)
    ));
    assert_eq!(tag_of(store.conn_for_tests(), 2), None);
    assert_eq!(
        count(store.conn_for_tests(), "SELECT count(*) FROM runs"),
        0
    );
}

/// A local choice whose saved effort can't run, such as a spelling from a newer build, never
/// binds its task: it stays unbound and stores nothing.
#[test]
fn a_local_task_whose_effort_cannot_run_never_binds() {
    let scratch = Scratch::new("local-bind-effort");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    store
        .conn_for_tests()
        .execute("UPDATE threads SET effort = 'unheard' WHERE id = 2", [])
        .expect("an unknown effort");
    assert_eq!(
        store
            .begin_local_turn(
                ThreadId(2),
                claim(ConnectionTag(7)),
                RunId(1),
                "refused",
                None
            )
            .expect("refused"),
        LocalBind::Refused
    );
    let conn = store.conn_for_tests();
    assert_eq!(tag_of(conn, 2), None);
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 0);
    assert_eq!(count(conn, "SELECT count(*) FROM events"), 0);
}

/// A model-change line is not history: a task whose choice was set and cleared still binds.
#[test]
fn a_model_change_line_leaves_a_task_free_to_bind() {
    let scratch = Scratch::new("local-bind-model-line");
    let mut store = opened(&scratch);
    for (id, kind, binds) in [(2, "model_changed", true), (3, "note", false)] {
        fresh(store.conn_for_tests(), id, "local_chat");
        store
            .conn_for_tests()
            .execute(
                "INSERT INTO events (thread, kind, created_ms) VALUES (?1, ?2, 1)",
                params![id, kind],
            )
            .expect("an event");
        assert_eq!(
            store
                .begin_local_turn(
                    ThreadId(u64::try_from(id).expect("small")),
                    claim(ConnectionTag(7)),
                    RunId(u64::try_from(id).expect("small")),
                    "first",
                    None
                )
                .expect("answered"),
            if binds {
                LocalBind::Bound
            } else {
                LocalBind::Refused
            },
            "{kind}"
        );
    }
}

/// A claim on `tag` under `endpoint`, so a test can tell two servers sharing a tag apart.
fn claim_on(tag: ConnectionTag, endpoint: &'static str) -> LocalClaim<'static> {
    LocalClaim {
        tag,
        endpoint,
        model: &MODEL,
        slug: &CHOSEN,
        default: None,
    }
}

/// A task keeps the server it was set to before its first turn too: a server its choice doesn't
/// name binds nothing, keeps nothing and leaves the task to the one it does name.
#[test]
fn an_unused_choice_binds_only_to_the_server_it_names() {
    let scratch = Scratch::new("local-bind-choice");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    let slug = ModelSlug::new("local-other").expect("slug");
    let other = LocalClaim {
        slug: &slug,
        ..claim(ConnectionTag(9))
    };
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), other, RunId(1), "first", None)
            .expect("refused"),
        LocalBind::Unlisted
    );
    let conn = store.conn_for_tests();
    assert_eq!(tag_of(conn, 2), None);
    for table in ["local_tags", "runs", "events"] {
        assert_eq!(
            count(conn, &format!("SELECT count(*) FROM {table}")),
            0,
            "{table}"
        );
    }
    assert_eq!(
        store
            .begin_local_turn(
                ThreadId(2),
                claim(ConnectionTag(7)),
                RunId(1),
                "first",
                None
            )
            .expect("stored"),
        LocalBind::Bound
    );
}

/// A model's id can be a path, so a claim never prints it.
#[test]
fn a_claim_prints_no_model() {
    let model = LocalModelId::new("/home/Zebra-7731/m.gguf").expect("id");
    let claim = LocalClaim {
        model: &model,
        ..claim(ConnectionTag(7))
    };
    assert!(!format!("{claim:?}").contains("Zebra"), "{claim:?}");
}

/// The parked-turn race: a task binds to A, B is then checked under the same tag at another
/// endpoint, and the parked begin carrying B is refused with nothing written. The turn is never
/// stored, so no request is sent under the tag.
#[test]
fn a_parked_begin_under_a_replaced_server_is_refused() {
    let scratch = Scratch::new("local-bind-parked");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    let a = claim_on(ConnectionTag(7), "127.0.0.1:1");
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), a, RunId(1), "first", None)
            .expect("stored"),
        LocalBind::Bound
    );
    let b = claim_on(ConnectionTag(7), "127.0.0.1:2");
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), b, RunId(2), "parked", None)
            .expect("refused"),
        LocalBind::Moved
    );
    let conn = store.conn_for_tests();
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 1);
    assert_eq!(count(conn, "SELECT count(*) FROM events"), 1);
}

/// A bound tag with no recorded identity is a pre-V20 binding: unknown, so it refuses and never
/// adopts the server that arrives now.
#[test]
fn a_legacy_bound_tag_without_an_identity_never_adopts_a_server() {
    let scratch = Scratch::new("local-bind-legacy");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    store
        .conn_for_tests()
        .execute(
            "UPDATE threads SET local_tag = ?1 WHERE id = 2",
            [7u64.to_be_bytes().to_vec()],
        )
        .expect("a pre-V20 binding");
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(ConnectionTag(7)), RunId(1), "new", None)
            .expect("refused"),
        LocalBind::Moved
    );
    // A fresh task arriving under the same tag with another identity is refused too: the
    // legacy binding makes the tag unknown, not free.
    fresh(store.conn_for_tests(), 3, "local_chat");
    assert_eq!(
        store
            .begin_local_turn(
                ThreadId(3),
                claim_on(ConnectionTag(7), "127.0.0.1:2"),
                RunId(2),
                "other",
                None
            )
            .expect("refused"),
        LocalBind::Moved
    );
    assert_eq!(
        store
            .begin_local_turn(
                ThreadId(2),
                claim(ConnectionTag(7)),
                RunId(3),
                "again",
                None
            )
            .expect("refused"),
        LocalBind::Moved,
        "the legacy task stays moved"
    );
    let conn = store.conn_for_tests();
    assert_eq!(count(conn, "SELECT count(*) FROM local_tags"), 0);
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 0);
}

/// Deleting the last task that names a tag prunes its row; while another task names it, the row
/// stays.
#[test]
fn deleting_the_last_task_prunes_its_tag() {
    let scratch = Scratch::new("local-bind-prune");
    let mut store = opened(&scratch);
    for id in [2, 3] {
        fresh(store.conn_for_tests(), id, "local_chat");
    }
    let tag = ConnectionTag(7);
    for (id, run) in [(2, 1), (3, 2)] {
        assert_eq!(
            store
                .begin_local_turn(ThreadId(id), claim(tag), RunId(run), "turn", None)
                .expect("stored"),
            LocalBind::Bound
        );
    }
    store.delete(ThreadId(2));
    assert_eq!(
        count(store.conn_for_tests(), "SELECT count(*) FROM local_tags"),
        1,
        "a task still names the tag"
    );
    store.delete(ThreadId(3));
    assert_eq!(
        count(store.conn_for_tests(), "SELECT count(*) FROM local_tags"),
        0,
        "the last reference is gone"
    );
}

/// The binding outlives the process: a reopened store keeps the tag's row, binds the same
/// identity again and refuses another endpoint under the same tag.
#[test]
fn a_bound_task_keeps_its_tag_across_a_reopen() {
    let scratch = Scratch::new("local-bind-reopen");
    let a = claim_on(ConnectionTag(7), "127.0.0.1:1");
    {
        let mut store = opened(&scratch);
        fresh(store.conn_for_tests(), 2, "local_chat");
        assert_eq!(
            store
                .begin_local_turn(ThreadId(2), a, RunId(1), "first", None)
                .expect("stored"),
            LocalBind::Bound
        );
    }
    let mut store = opened(&scratch);
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), a, RunId(2), "again", None)
            .expect("stored"),
        LocalBind::Bound
    );
    assert_eq!(
        store
            .begin_local_turn(
                ThreadId(2),
                claim_on(ConnectionTag(7), "127.0.0.1:2"),
                RunId(3),
                "other",
                None,
            )
            .expect("refused"),
        LocalBind::Moved
    );
}

/// An unreadable tag table refuses the turn and writes nothing: no binding, no run, no event.
#[test]
fn an_unreadable_tag_table_refuses_and_writes_nothing() {
    let scratch = Scratch::new("local-bind-unreadable");
    let mut store = opened(&scratch);
    fresh(store.conn_for_tests(), 2, "local_chat");
    store
        .conn_for_tests()
        .execute_batch("DROP TABLE local_tags")
        .expect("the table is unreadable");
    assert!(
        store
            .begin_local_turn(ThreadId(2), claim(ConnectionTag(7)), RunId(1), "turn", None)
            .is_err()
    );
    let conn = store.conn_for_tests();
    assert_eq!(tag_of(conn, 2), None);
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 0);
    assert_eq!(count(conn, "SELECT count(*) FROM events"), 0);
}

/// A thread that follows a local default takes a turn for that model. A task is then that model's
/// for good, choice and tag; Kumo's chat keeps following the default, and only its turn is marked.
#[test]
fn a_turn_under_a_local_default_keeps_a_task_and_only_marks_kumos_chat() {
    use kumochi_protocol::message::{ConnectionKind, Effort, ModelChoice};

    let scratch = Scratch::new("local-bind-default");
    let mut store = opened(&scratch);
    let main = store.main_thread().expect("main");
    let default = ModelChoice {
        model: CHOSEN.clone(),
        effort: Effort::Low,
        connection: ConnectionKind::LocalChat,
    };
    let own = LocalClaim {
        default: Some(&default),
        ..claim(ConnectionTag(7))
    };
    let elsewhere = ModelSlug::new("local-other").expect("slug");
    let other = LocalClaim {
        slug: &elsewhere,
        ..own
    };
    let task = ThreadId(main.0 + 1);
    let mut begin = |thread, title, run, local| {
        store
            .begin_routed_turn(
                (thread, title),
                RunId(run),
                "said",
                None,
                None,
                Claim::Local(local),
            )
            .expect("answered")
    };
    assert_eq!(begin(task, Some("new"), 1, other), LocalBind::Unlisted);
    assert_eq!(
        begin(task, Some("new"), 1, claim(ConnectionTag(7))),
        LocalBind::Refused,
        "nothing says it's local"
    );
    assert_eq!(begin(task, Some("new"), 1, own), LocalBind::Bound);
    assert_eq!(begin(main, None, 2, own), LocalBind::Bound);
    let conn = store.conn_for_tests();
    let row = |id: ThreadId| -> (Option<String>, Option<String>, Option<Vec<u8>>, i64) {
        conn.query_row(
            "SELECT connection, model, local_tag, model_choice_rev FROM threads WHERE id = ?1",
            [id.0.cast_signed()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("the thread")
    };
    let tag = 7_u64.to_be_bytes().to_vec();
    assert_eq!(
        row(task),
        (
            Some("local_chat".to_owned()),
            Some("local-model".to_owned()),
            Some(tag.clone()),
            1
        )
    );
    assert_eq!(row(main), (None, None, None, 0));
    let marked: Vec<(bool, Option<Vec<u8>>)> = conn
        .prepare("SELECT cloud, local_tag FROM runs ORDER BY id")
        .expect("prepared")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("read")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(marked, [(false, Some(tag.clone())), (false, Some(tag))]);
}

/// A turn sent on to a cloud model by name is read by that model's requests for it alone, however
/// its run ends, until [`Store::reached_cloud`] for that same model; then every cloud model reads
/// it. A model on this computer reads its words throughout, and the task it's in stays a cloud
/// one. Mutations: let the named model read it from another run; mark it for whichever model
/// answered; tie its task.
#[test]
fn a_turn_sent_on_is_the_clouds_only_once_it_reached_the_model_it_names() {
    use super::context::Snapshot;
    use super::{Failure, Interruption, Reader, RunEnd};
    use crate::context::Body;
    use kumochi_protocol::message::{ConnectionKind, Effort, ModelChoice, ScreenRecipient};

    let on = |connection, slug| ModelChoice {
        model: ModelSlug::new(slug).expect("slug"),
        effort: Effort::Low,
        connection,
    };
    let luna = on(ConnectionKind::ChatGpt, "luna");
    let others = [
        on(ConnectionKind::ChatGpt, "terra"),
        on(ConnectionKind::ClaudeCode, "luna"),
    ];
    let named = |choice: &ModelChoice| ScreenRecipient {
        connection: choice.connection,
        slug: choice.model.clone(),
    };
    let refused = Failure::Connection(kumochi_protocol::message::HistoryFailure {
        cause: kumochi_protocol::message::HistoryFailureCause::Refused,
        delivery: kumochi_protocol::message::DeliveryProof::NotSent,
    });
    for (at, end) in [
        None,
        Some(RunEnd::Done),
        Some(RunEnd::Interrupted(Interruption::Stop)),
        Some(RunEnd::Interrupted(Interruption::Replaced)),
        Some(RunEnd::Interrupted(Interruption::ReplacedUnsent)),
        Some(RunEnd::Interrupted(Interruption::ShellLost)),
        Some(RunEnd::Interrupted(Interruption::ViewStalled)),
        Some(RunEnd::Failed(refused)),
        Some(RunEnd::Failed(Failure::Budget)),
        Some(RunEnd::Failed(Failure::Engine)),
        Some(RunEnd::Failed(Failure::Store)),
    ]
    .into_iter()
    .enumerate()
    {
        for reached in [false, true] {
            let scratch = Scratch::new(&format!("local-sent-on-{at}-{reached}"));
            let mut store = opened(&scratch);
            let main = store.main_thread().expect("main");
            let (task, run, later) = (ThreadId(main.0 + 1), RunId(1), RunId(2));
            let to = named(&luna);
            store
                .begin_routed_turn(
                    (task, Some("secret")),
                    run,
                    "secret",
                    None,
                    None,
                    Claim::SentOn(&to),
                )
                .expect("stored");
            for other in &others {
                store
                    .reached_cloud(run, &named(other))
                    .expect("no such run");
            }
            if reached {
                store.reached_cloud(run, &to).expect("marked");
            }
            if let Some(end) = end {
                store.end_run(task, run, &[], end).expect("ended");
            }
            let snapshot = Snapshot::begin(store.conn_for_tests()).expect("read");
            let reads = |reader| {
                let items = snapshot.conversation(task, reader, None, 1024);
                let secret = |body: &Body| matches!(body, Body::User(text) if text == "secret");
                items.expect("read").iter().any(|item| secret(&item.body))
            };
            assert_eq!(reads(Reader::Cloud), reached, "{end:?}");
            for model in others.iter().chain([&luna]) {
                let reader = |run| Reader::Answering { run, model };
                assert_eq!(reads(reader(later)), reached, "{end:?}");
                let own = reached || *model == luna;
                assert_eq!(reads(reader(run)), own, "{end:?} {model:?}");
            }
            assert!(reads(Reader::Local(ConnectionTag(7))), "{end:?}");
            let ask = snapshot.first_ask(task).expect("read");
            assert_eq!(ask.is_some(), reached, "{end:?}: a title's request");
            let ended = end.is_some() && reached;
            let covered = snapshot.uncovered(task, None).expect("read");
            assert_eq!(!covered.is_empty(), ended, "{end:?}: a summary's runs");
            let last = kumochi_protocol::message::EventId(99);
            let (said, _) = snapshot.span(task, None, last, 1024).expect("read");
            assert_eq!(!said.is_empty(), reached, "{end:?}: a summary's words");
            let source = snapshot.source(task).expect("read").expect("live");
            assert_eq!((source.local, source.tied), (!reached, false), "{end:?}");
            drop(snapshot);
            let set = store.set_model(task, Some(&others[0])).expect("set");
            assert!(
                matches!(set, kumochi_protocol::message::ChoiceRead::Found { .. }),
                "{end:?}: {set:?}"
            );
        }
    }
}

/// The chat says turns were left out once, where a model that isn't sent them first answers.
#[test]
fn the_chat_says_once_where_turns_were_left_out() {
    use kumochi_protocol::message::{ConnectionKind, Effort, ModelChoice};

    let scratch = Scratch::new("local-left-out");
    let mut store = opened(&scratch);
    let main = store.main_thread().expect("main");
    let default = ModelChoice {
        model: CHOSEN.clone(),
        effort: Effort::Low,
        connection: ConnectionKind::LocalChat,
    };
    let at = |tag, endpoint| LocalClaim {
        default: Some(&default),
        ..claim_on(ConnectionTag(tag), endpoint)
    };
    let (one, two) = (at(7, "127.0.0.1:1"), at(9, "127.0.0.1:2"));
    for (run, local, line) in [
        (1, None, false),
        (2, Some(one), false),
        (3, Some(one), false),
        (4, None, true),
        (5, None, false),
        (6, Some(two), false),
        (7, Some(one), true),
        (8, None, true),
    ] {
        let lines = |store: &Store| {
            count(
                store.conn_for_tests(),
                "SELECT count(*) FROM events WHERE kind = 'turns_left_out'",
            )
        };
        let before = lines(&store);
        assert_eq!(
            store
                .begin_routed_turn(
                    (main, None),
                    RunId(run),
                    "said",
                    None,
                    None,
                    local.map_or(Claim::Cloud, Claim::Local)
                )
                .expect("stored"),
            LocalBind::Bound
        );
        assert_eq!(lines(&store) - before, i64::from(line), "run {run}");
    }
    let newest: Vec<String> = store
        .conn_for_tests()
        .prepare("SELECT kind FROM events ORDER BY id DESC LIMIT 2")
        .expect("prepared")
        .query_map([], |row| row.get(0))
        .expect("read")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(
        newest,
        ["user", "turns_left_out"],
        "it comes before the turn"
    );
}
