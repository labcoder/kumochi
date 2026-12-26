//! What a turn for a local server is stored as, and which servers a thread takes one for.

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

/// The tag each run was stored for, oldest first; `None` for the cloud's.
fn tags(conn: &Connection) -> Vec<Option<u64>> {
    conn.prepare("SELECT local_tag FROM runs ORDER BY id")
        .expect("prepared")
        .query_map([], |row| row.get::<_, Option<[u8; 8]>>(0))
        .expect("read")
        .map(|tag| tag.expect("a tag").map(u64::from_be_bytes))
        .collect()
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

/// A task takes a turn for whichever model its choice names then, before and after a restart: a local
/// server's, a cloud one's, and another server's. Each turn says whose it is, and nothing ties the
/// task to any of them. Mutation: keep a task to the server of its first local turn.
#[test]
fn a_task_takes_a_turn_for_whichever_model_it_is_set_to() {
    use kumochi_protocol::message::{ChoiceRead, ConnectionKind, Effort, ModelChoice};

    let scratch = Scratch::new("local-bind-fresh");
    let task = ThreadId(2);
    let on = |connection, model: &str| ModelChoice {
        model: ModelSlug::new(model).expect("slug"),
        effort: Effort::Low,
        connection,
    };
    let other = on(ConnectionKind::LocalChat, "local-other");
    let there = LocalClaim {
        slug: &other.model,
        ..claim_on(ConnectionTag(9), "127.0.0.1:2")
    };
    let here = Claim::Local(claim(ConnectionTag(7)));
    fresh(opened(&scratch).conn_for_tests(), 2, "local_chat");
    for (run, choice, claim) in [
        (1, None, here),
        (2, None, here),
        (3, Some(on(ConnectionKind::ChatGpt, "luna")), Claim::Cloud),
        (4, Some(other.clone()), Claim::Local(there)),
        (
            5,
            Some(on(ConnectionKind::LocalChat, CHOSEN.as_str())),
            here,
        ),
    ] {
        let mut store = opened(&scratch);
        if let Some(choice) = choice {
            let set = store.set_model(task, Some(&choice)).expect("set");
            assert!(matches!(set, ChoiceRead::Found { .. }), "{run}: {set:?}");
        }
        assert_eq!(
            store
                .begin_routed_turn((task, None), RunId(run), "said", None, None, claim)
                .expect("stored"),
            LocalBind::Bound,
            "{run}"
        );
    }
    let store = opened(&scratch);
    let conn = store.conn_for_tests();
    assert_eq!(tags(conn), [Some(7), Some(7), None, Some(9), Some(7)]);
    assert_eq!(
        count(
            conn,
            "SELECT count(*) FROM threads WHERE local_tag IS NOT NULL"
        ),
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
    assert_eq!(tags(store.conn_for_tests()), [Some(u64::MAX); 2]);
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
}

/// A local task from before turns recorded who they were for goes on: its new turn is that server's,
/// and its older ones stay unknown, so no model is sent them. Mutation: refuse such a task.
#[test]
fn a_local_task_with_unknown_history_goes_on_without_it() {
    use super::Reader;
    use super::context::Snapshot;
    use crate::context::Body;

    let scratch = Scratch::new("local-bind-v14");
    let db = store_at(scratch.dir(), 14);
    let conn = Connection::open(&db).expect("raw");
    fresh(&conn, 2, "local_chat");
    conn.execute_batch(
        "INSERT INTO runs (id, thread, state, started_ms) VALUES (1, 2, 'done', 1);
         INSERT INTO events (thread, run, kind, text, created_ms) VALUES (2, 1, 'user', 'old', 1),
             (2, NULL, 'assistant_text', 'older', 1);",
    )
    .expect("history from before binding");
    drop(conn);
    let mut store = Store::open_existing(&db).expect("migrated");
    let tag = ConnectionTag(7);
    assert_eq!(
        store
            .begin_local_turn(ThreadId(2), claim(tag), RunId(2), "new", None)
            .expect("stored"),
        LocalBind::Bound
    );
    let conn = store.conn_for_tests();
    assert_eq!(tags(conn), [None, Some(7)]);
    assert_eq!(count(conn, "SELECT count(*) FROM runs WHERE cloud = 1"), 0);
    let snapshot = Snapshot::begin(conn).expect("read");
    let words = |reader| -> Vec<Body> {
        let items = snapshot.conversation(ThreadId(2), reader, None, 1024);
        items
            .expect("read")
            .into_iter()
            .map(|item| item.body)
            .collect()
    };
    assert_eq!(words(Reader::Local(tag)), [Body::User("new".to_owned())]);
    assert_eq!(words(Reader::Cloud), []);
}

/// A turn whose run id isn't new fails, and the server's identity it would have recorded goes with it.
#[test]
fn a_failed_turn_records_nothing() {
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
    for table in ["local_tags", "runs", "events"] {
        assert_eq!(
            count(
                store.conn_for_tests(),
                &format!("SELECT count(*) FROM {table}")
            ),
            0,
            "{table}"
        );
    }
}

/// A local choice whose saved effort can't run, such as a spelling from a newer build, takes no turn.
#[test]
fn a_local_task_whose_effort_cannot_run_takes_no_turn() {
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
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 0);
    assert_eq!(count(conn, "SELECT count(*) FROM events"), 0);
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

/// A task takes a turn only for the server its choice names: another one's stores nothing, and leaves
/// the task to the one it does name.
#[test]
fn a_choice_takes_a_turn_only_for_the_server_it_names() {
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

/// The parked-turn race: a task has a turn for A, B is then checked under the same tag at another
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

/// A turn's tag with no recorded identity is from before V20: unknown, so its server is never taken
/// to be the one that arrives now, in that task or a fresh one.
#[test]
fn a_legacy_tag_without_an_identity_never_adopts_a_server() {
    let scratch = Scratch::new("local-bind-legacy");
    let mut store = opened(&scratch);
    for id in [2, 3] {
        fresh(store.conn_for_tests(), id, "local_chat");
    }
    store
        .conn_for_tests()
        .execute(
            "INSERT INTO runs (id, thread, state, started_ms, cloud, local_tag)
             VALUES (1, 2, 'done', 1, 0, ?1)",
            [7_u64.to_be_bytes().to_vec()],
        )
        .expect("a turn from before V20");
    for (thread, endpoint) in [(2, "127.0.0.1:1"), (3, "127.0.0.1:2"), (2, "127.0.0.1:1")] {
        let claim = claim_on(ConnectionTag(7), endpoint);
        assert_eq!(
            store
                .begin_local_turn(ThreadId(thread), claim, RunId(2), "new", None)
                .expect("refused"),
            LocalBind::Moved,
            "{thread}"
        );
    }
    let conn = store.conn_for_tests();
    assert_eq!(count(conn, "SELECT count(*) FROM local_tags"), 0);
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 1);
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

/// A tag's identity outlives the process: a reopened store takes the same server again and refuses
/// another endpoint under the same tag.
#[test]
fn a_tag_keeps_its_identity_across_a_reopen() {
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

/// An unreadable tag table refuses the turn and writes nothing: no run, no event.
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
    assert_eq!(count(conn, "SELECT count(*) FROM runs"), 0);
    assert_eq!(count(conn, "SELECT count(*) FROM events"), 0);
}

/// A thread that follows a local default takes a turn for that model. A task is then set to that
/// model, so a later cloud default never moves it to a cloud model by itself; Kumo's chat keeps
/// following the default. Mutation: leave the task following the default.
#[test]
fn a_turn_under_a_local_default_sets_a_task_to_it_and_not_kumos_chat() {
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
            None,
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
/// it. A model on this computer reads its words throughout. Mutations: let the named model read it
/// from another run; mark it for whichever model answered.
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
                drop(store);
                store = opened(&scratch);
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
            assert_eq!(source.local, !reached, "{end:?}");
            drop(snapshot);
            let set = store.set_model(task, Some(&others[0])).expect("set");
            assert!(
                matches!(set, kumochi_protocol::message::ChoiceRead::Found { .. }),
                "{end:?}: {set:?}"
            );
        }
    }
}

/// Words found to have reached their model only after their run ended change a page nothing else
/// refreshes, so the store names its thread. Mutation: name it for a run still going.
#[test]
fn words_that_reached_their_model_after_the_end_name_the_page_to_refresh() {
    use super::RunEnd;
    use kumochi_protocol::message::{ConnectionKind, ScreenRecipient};

    let to = ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("luna").expect("slug"),
    };
    for ended in [false, true] {
        let scratch = Scratch::new(&format!("local-reached-late-{ended}"));
        let mut store = opened(&scratch);
        let main = store.main_thread().expect("main");
        let run = RunId(1);
        store
            .begin_routed_turn((main, None), run, "hi", None, None, Claim::SentOn(&to))
            .expect("stored");
        if ended {
            store.end_run(main, run, &[], RunEnd::Done).expect("ended");
        }
        let page = store.reached_cloud(run, &to).expect("marked");
        assert_eq!(page, ended.then_some(main));
        assert_eq!(store.reached_cloud(run, &to).expect("read"), None, "once");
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

fn moved(why: kumochi_protocol::message::FallbackReason) -> super::FellBack {
    super::FellBack {
        why,
        from: kumochi_protocol::message::ConnectionKind::ChatGpt,
        model: kumochi_protocol::message::ModelName::new("Local model").expect("name"),
        without_screen: false,
    }
}

/// Moves `run` to the server `tag` names at `endpoint`.
fn move_to(store: &mut Store, thread: ThreadId, run: u64, tag: u64, endpoint: &str) -> bool {
    use kumochi_protocol::message::FallbackReason::PlanUsedUp;

    let server = (ConnectionTag(tag), endpoint, &*MODEL);
    store
        .fall_back(thread, RunId(run), server, &moved(PlanUsedUp))
        .expect("answered")
}

/// A turn that fell back is that server's alone from then on: no cloud request, title or summary
/// reads its words or its answer, and no other server does. The chat says so between the two, and its
/// chosen model stays. A task moves as Kumo's chat does. Mutations: leave the run marked as the cloud's;
/// move only Kumo's chat; set the task to the local model.
#[test]
fn a_turn_that_fell_back_is_read_by_the_server_it_went_to_and_no_other_model() {
    use super::context::Snapshot;
    use super::{EventKind, NewEvent, Reader, RunEnd};
    use crate::context::Body;
    use kumochi_protocol::message::{
        ChoiceRead, ConnectionKind, EventId, FallbackReason, PageEventKind, SavedChoice,
    };

    for title in [None, Some("task")] {
        let scratch = Scratch::new(&format!("local-fell-back-{}", title.is_some()));
        let mut store = opened(&scratch);
        let main = store.main_thread().expect("main");
        let thread = title.map_or(main, |_| ThreadId(main.0 + 1));
        store
            .begin_turn(thread, title, RunId(1), "secret ask")
            .expect("turn");
        assert!(move_to(&mut store, thread, 1, 7, "127.0.0.1:1"));
        let answer = NewEvent {
            kind: EventKind::AssistantText,
            text: Some("secret answer"),
            body: None,
        };
        store
            .end_run(thread, RunId(1), &[answer], RunEnd::Done)
            .expect("ended");

        let (rows, _) = store.pages().events_page(thread, None, 10).expect("page");
        let kinds: Vec<_> = rows.iter().rev().map(|row| row.kind.clone()).collect();
        assert_eq!(
            kinds,
            [
                PageEventKind::User,
                PageEventKind::FellBack {
                    why: FallbackReason::PlanUsedUp,
                    from: ConnectionKind::ChatGpt,
                    model: moved(FallbackReason::PlanUsedUp).model,
                    without_screen: false,
                },
                PageEventKind::AssistantText,
            ]
        );

        let snapshot = Snapshot::begin(store.conn_for_tests()).expect("read");
        let words = |reader| -> Vec<String> {
            let items = snapshot
                .conversation(thread, reader, None, 1024)
                .expect("read");
            let text = |body: &Body| match body {
                Body::User(text) | Body::Assistant(text) => Some(text.clone()),
                _ => None,
            };
            items.iter().filter_map(|item| text(&item.body)).collect()
        };
        assert_eq!(words(Reader::Cloud), Vec::<String>::new());
        assert_eq!(words(Reader::Local(ConnectionTag(9))), Vec::<String>::new());
        assert_eq!(
            words(Reader::Local(ConnectionTag(7))),
            ["secret ask", "secret answer"]
        );
        let source = snapshot.source(thread).expect("read").expect("there");
        assert!(
            title.is_none() || source.local,
            "Kumo isn't told of the task"
        );
        let choice = snapshot.model_choice(thread).expect("read");
        assert!(
            matches!(
                &choice,
                ChoiceRead::Found {
                    choice: SavedChoice::Inherit,
                    ..
                }
            ),
            "{choice:?}"
        );
        assert_eq!(snapshot.first_ask(thread).expect("read"), None);
        assert_eq!(snapshot.uncovered(thread, None).expect("read"), []);
        let (said, _) = snapshot
            .span(thread, None, EventId(99), 1024)
            .expect("read");
        assert_eq!(said, []);
    }
}

/// A task the user set to a cloud model of its own keeps it, at the same revision, when a message moves
/// from it. Mutations: clear the task's model with the move; or set it to the local one.
#[test]
fn a_move_leaves_the_tasks_own_model_chosen() {
    use super::{RunEnd, context::Snapshot};
    use kumochi_protocol::message::{
        ChoiceRead, ChoiceRev, ConnectionKind, Effort, ModelChoice, ModelSlug, SavedChoice,
    };

    let scratch = Scratch::new("local-fell-back-chosen");
    let mut store = opened(&scratch);
    let task = ThreadId(store.main_thread().expect("main").0 + 1);
    let own = ModelChoice {
        model: ModelSlug::new("own-model").expect("slug"),
        effort: Effort::High,
        connection: ConnectionKind::ChatGpt,
    };
    let kept = ChoiceRead::Found {
        choice: SavedChoice::Chosen(own.clone()),
        revision: ChoiceRev(1),
    };
    store
        .begin_turn(task, Some("task"), RunId(1), "first")
        .expect("turn");
    store
        .end_run(task, RunId(1), &[], RunEnd::Done)
        .expect("ended");
    assert_eq!(store.set_model(task, Some(&own)).expect("set"), kept);
    store
        .begin_turn(task, None, RunId(2), "second")
        .expect("turn");
    assert!(move_to(&mut store, task, 2, 7, "127.0.0.1:1"));
    store
        .end_run(task, RunId(2), &[], RunEnd::Done)
        .expect("ended");
    let snapshot = Snapshot::begin(store.conn_for_tests()).expect("read");
    assert_eq!(snapshot.model_choice(task).expect("read"), kept);
}

/// The line about the longest name a model can have reads back, one of 512 bytes does too, and one
/// byte more fails its page.
#[test]
fn a_fell_back_line_reads_back_up_to_its_limit() {
    use kumochi_protocol::message::{
        ConnectionKind, FallbackReason, MAX_MODEL_NAME_CHARS, ModelName, PageEventKind,
    };

    let scratch = Scratch::new("local-fell-back-longest");
    let mut store = opened(&scratch);
    let main = store.main_thread().expect("main");
    let model = ModelName::new(&"\u{1F600}".repeat(MAX_MODEL_NAME_CHARS)).expect("name");
    let longest = super::FellBack {
        why: FallbackReason::PlanUnavailable,
        from: ConnectionKind::AnthropicKey,
        model: model.clone(),
        without_screen: false,
    };
    store.begin_turn(main, None, RunId(1), "ask").expect("turn");
    let server = (ConnectionTag(7), "127.0.0.1:1", &*MODEL);
    assert!(
        store
            .fall_back(main, RunId(1), server, &longest)
            .expect("answered")
    );
    let line = PageEventKind::FellBack {
        why: FallbackReason::PlanUnavailable,
        from: ConnectionKind::AnthropicKey,
        model,
        without_screen: false,
    };
    let (rows, _) = store.pages().events_page(main, None, 1).expect("page");
    assert_eq!(rows[0].kind, line);

    let body = serde_json::to_string(&longest).expect("json");
    let future = body.replace("PlanUnavailable", "FutureRefusal");
    let read: super::FellBack = serde_json::from_str(&future).expect("future cause");
    assert_eq!(read.why, FallbackReason::Refused);
    for (bytes, reads) in [(512, true), (513, false)] {
        store
            .conn_for_tests()
            .execute(
                "INSERT INTO events (thread, kind, body, created_ms) VALUES (?1, 'fell_back', ?2, 1)",
                rusqlite::params![main.0.cast_signed(), format!("{body}{}", " ".repeat(bytes - body.len()))],
            )
            .expect("written");
        let page = store.pages().events_page(main, None, 1);
        assert_eq!(page.is_ok(), reads, "{bytes}");
    }
}

/// A move that can't be made writes nothing: another thread's run, one that ended or is already a
/// local server's, a zero tag, a tag that names another server, or one in a task being deleted.
/// Mutations: drop each condition in turn.
#[test]
fn a_move_that_cant_be_made_writes_nothing() {
    let scratch = Scratch::new("local-fell-back-refused");
    let mut store = opened(&scratch);
    let main = store.main_thread().expect("main");
    let task = ThreadId(main.0 + 1);
    store
        .begin_turn(main, None, RunId(1), "ended")
        .expect("turn");
    store
        .end_run(main, RunId(1), &[], super::RunEnd::Done)
        .expect("ended");
    store
        .begin_turn(task, Some("task"), RunId(2), "in a task")
        .expect("turn");
    store
        .begin_turn(main, None, RunId(3), "said")
        .expect("turn");
    let rows = |store: &Store| -> String {
        store
            .conn_for_tests()
            .query_row(
                "SELECT (SELECT group_concat(id || cloud || ifnull(hex(local_tag), '-')) FROM runs)
                     || (SELECT group_concat(id || kind) FROM events)
                     || (SELECT count(*) FROM local_tags)",
                [],
                |row| row.get(0),
            )
            .expect("rows")
    };
    let before = rows(&store);
    for (name, thread, run, tag) in [
        ("ended", main, 1, 7),
        ("another thread's", task, 3, 7),
        ("no such run", main, 4, 7),
        ("no tag", main, 3, 0),
    ] {
        assert!(
            !move_to(&mut store, thread, run, tag, "127.0.0.1:1"),
            "{name}"
        );
        assert_eq!(rows(&store), before, "{name}");
    }
    assert!(move_to(&mut store, main, 3, 7, "127.0.0.1:1"));
    let after = rows(&store);
    assert_ne!(after, before);
    assert!(!move_to(&mut store, main, 3, 7, "127.0.0.1:1"), "twice");
    assert_eq!(rows(&store), after);
    store
        .end_run(main, RunId(3), &[], super::RunEnd::Done)
        .expect("ended");
    store
        .begin_turn(main, None, RunId(5), "next")
        .expect("turn");
    let after = rows(&store);
    assert!(
        !move_to(&mut store, main, 5, 7, "127.0.0.1:2"),
        "another server under a known tag"
    );
    assert_eq!(rows(&store), after);
    store.begin_delete(task).expect("deleting");
    let after = rows(&store);
    assert!(
        !move_to(&mut store, task, 2, 7, "127.0.0.1:1"),
        "a task being deleted"
    );
    assert_eq!(rows(&store), after);
}

/// Turns that fall back one after another each say so and nothing else; the cloud's first turn
/// after them says once that it isn't sent them. A line about another server's turns stays, since
/// this server isn't sent those either. Mutations: keep every line; drop every line.
#[test]
fn a_turn_that_fell_back_takes_away_only_a_line_that_is_no_longer_true() {
    let scratch = Scratch::new("local-fell-back-lines");
    let mut store = opened(&scratch);
    let main = store.main_thread().expect("main");
    let count = |store: &Store, kind: &str| {
        count(
            store.conn_for_tests(),
            &format!("SELECT count(*) FROM events WHERE kind = '{kind}'"),
        )
    };
    for (run, tag, fell_back, left_out) in [
        (1, Some(7), 1, 0),
        (2, Some(7), 2, 0),
        (3, None, 2, 1),
        (4, Some(9), 3, 1),
        (5, Some(7), 4, 2),
        (6, Some(7), 5, 2),
        (7, None, 5, 3),
    ] {
        store
            .begin_turn(main, None, RunId(run), "said")
            .expect("turn");
        if let Some(tag) = tag {
            let endpoint = format!("127.0.0.1:{tag}");
            assert!(move_to(&mut store, main, run, tag, &endpoint), "{run}");
        }
        store
            .end_run(main, RunId(run), &[], super::RunEnd::Done)
            .expect("ended");
        assert_eq!(
            (count(&store, "fell_back"), count(&store, "turns_left_out")),
            (fell_back, left_out),
            "{run}"
        );
    }
}
