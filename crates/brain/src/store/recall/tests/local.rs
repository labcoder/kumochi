use super::*;

/// Kumo's history never lists, finds or reads a local task, nor replays a selection saved before
/// it was local, while a cloud task beside it is still found.
#[test]
fn kumo_never_recalls_a_local_task() {
    let (_scratch, store) = world("recall-local");
    task(&store, 2, "local secret title");
    task(&store, 3, "cloud");
    say(&store, 10, 2, "user", "marker local secret");
    say(&store, 11, 3, "user", "marker cloud text");
    let read = Query::Read {
        task: 2,
        from: 10,
        to: 10,
    };
    let saved = select(&store, Origin::Kumo, &read).unwrap();
    store
        .conn
        .execute(
            "UPDATE threads SET model='local-model',effort='low',connection='local_chat' WHERE id=2",
            [],
        )
        .unwrap();
    let search = Query::Search {
        query: "marker".to_owned(),
        task: None,
    };
    let found = select(&store, Origin::Kumo, &search).unwrap();
    assert!(
        matches!(&found, Selection::Search { hits, .. } if hits.iter().all(|hit| hit.task == 3)),
        "no hit in the local task"
    );
    let (text, sources) = render(&store, Origin::Kumo, &found);
    assert_eq!(sources, BTreeSet::from([ThreadId(3)]));
    assert!(text.to_string().contains("cloud text"));
    assert_eq!(
        select(
            &store,
            Origin::Kumo,
            &Query::Search {
                query: "marker".to_owned(),
                task: Some(2),
            }
        ),
        Err(Error::NoTask)
    );
    assert_eq!(select(&store, Origin::Kumo, &read), Err(Error::NoTask));
    let events = Snapshot::begin(&store.conn)
        .unwrap()
        .recall_events(2, 10, 10, Origin::Kumo, 1);
    assert!(events.unwrap().is_empty(), "the read itself refuses it too");
    let tasks = select(&store, Origin::Kumo, &Query::Tasks).unwrap();
    let (listed, sources) = render(&store, Origin::Kumo, &tasks);
    assert_eq!(
        tasks,
        Selection::Tasks {
            tasks: vec![3],
            truncated: false
        }
    );
    assert!(!sources.contains(&ThreadId(2)));
    let (replayed, sources) = render(&store, Origin::Kumo, &saved);
    assert_eq!(sources, BTreeSet::new());
    assert_eq!(
        replayed["quoted_history"][0],
        json!({ "task": 2, "note": UNAVAILABLE })
    );
    for shown in [text, listed, replayed] {
        assert!(!shown.to_string().contains("secret"), "{shown}");
    }
}

/// A task holding a message stored with no run may hold a local model's, so nothing of it is found,
/// read or listed; a notice with no run keeps no task out.
#[test]
fn kumo_never_recalls_a_task_with_a_message_of_no_run() {
    for (kind, recalled) in [
        ("user", false),
        ("assistant_text", false),
        ("model_changed", true),
        ("tool_call", true),
    ] {
        let (_scratch, store) = world("recall-no-run");
        task(&store, 2, "secret title");
        say(&store, 10, 2, "user", "marker secret");
        let read = Query::Read {
            task: 2,
            from: 10,
            to: 10,
        };
        let saved = select(&store, Origin::Kumo, &read).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO events(id,thread,run,kind,text,created_ms) VALUES (11,2,NULL,?1,'marker',0)",
                [kind],
            )
            .unwrap();
        let search = Query::Search {
            query: "marker".to_owned(),
            task: None,
        };
        for query in [&search, &Query::Tasks] {
            let found = select(&store, Origin::Kumo, query).unwrap();
            let (text, sources) = render(&store, Origin::Kumo, &found);
            assert_eq!(sources.contains(&ThreadId(2)), recalled, "{kind}: {text}");
            assert_eq!(text.to_string().contains("secret"), recalled, "{kind}");
        }
        let again = select(&store, Origin::Kumo, &read);
        assert_eq!(again == Err(Error::NoTask), !recalled, "{kind}");
        let (replayed, _) = render(&store, Origin::Kumo, &saved);
        assert_eq!(replayed.to_string().contains("secret"), recalled, "{kind}");
    }
}

/// A task holding a turn sent on to a cloud model that never got it is kept from Kumo whole, its
/// title included, since the title may be those words. Once the turn reached the model, all of it is
/// found. Mutation: leave such a task to the per-run reads.
#[test]
fn kumo_recalls_a_task_only_once_its_turn_sent_on_reached_the_model() {
    let (_scratch, mut store) = world("recall-sent-on");
    let to = kumochi_protocol::message::ScreenRecipient {
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("luna").unwrap(),
    };
    let run = kumochi_protocol::message::RunId(1);
    store
        .begin_routed_turn(
            (ThreadId(2), Some("marker secret")),
            run,
            "marker secret",
            None,
            None,
            crate::store::Claim::SentOn(&to),
        )
        .unwrap();
    for reached in [false, true] {
        if reached {
            store.reached_cloud(run, &to).unwrap();
        }
        let search = Query::Search {
            query: "marker".to_owned(),
            task: None,
        };
        for query in [&search, &Query::Tasks] {
            let found = select(&store, Origin::Kumo, query).unwrap();
            let (text, sources) = render(&store, Origin::Kumo, &found);
            assert_eq!(sources.contains(&ThreadId(2)), reached, "{text}");
            assert_eq!(text.to_string().contains("secret"), reached);
        }
        let read = Query::Read {
            task: 2,
            from: 1,
            to: 99,
        };
        let read = select(&store, Origin::Kumo, &read);
        assert_eq!(read == Err(Error::NoTask), !reached);
    }
}

/// Adds a turn to task 2 as run and event `id`, for the local server `tag` names, else of unknown
/// origin.
fn local_turn(store: &Store, id: i64, tag: Option<u64>, state: &str, text: &str) {
    store
        .conn
        .execute(
            "INSERT INTO runs(id,thread,state,started_ms,cloud,local_tag) VALUES (?1,2,?2,900,0,?3)",
            params![id, state, tag.map(u64::to_be_bytes)],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO events(id,thread,run,kind,text,created_ms) VALUES (?1,2,?1,'user',?2,900)",
            params![id, text],
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE threads SET updated_ms = 900 WHERE id = 2", [])
        .unwrap();
}

/// What the chat says of a turn moved to the model on this computer.
fn outage() -> crate::store::FellBack {
    use kumochi_protocol::message::{ConnectionKind, FallbackReason, ModelName};
    crate::store::FellBack {
        why: FallbackReason::Outage,
        from: ConnectionKind::ChatGpt,
        model: ModelName::new("Local model").unwrap(),
        without_screen: false,
    }
}

fn search(words: &str, task: Option<u64>) -> Query {
    Query::Search {
        query: words.to_owned(),
        task,
    }
}

/// A task that began on a cloud model is still found once it holds a turn that isn't the cloud's,
/// and all that's told of it is what was told before that turn: its hits, what a range reads and
/// where it goes on, its place in the list, its last use, whether it's working and how it ended.
/// Mutations: count that turn in the search, the read, the list's order, or the task's last use,
/// state or outcome.
#[test]
fn a_local_turn_changes_nothing_kumo_recalls_of_a_cloud_task() {
    for (tag, state) in [
        (Some(7), "active"),
        (Some(7), "failed"),
        (Some(7), "interrupted"),
        (None, "failed"),
    ] {
        let (_scratch, store) = world("recall-mixed");
        task(&store, 2, "deck");
        task(&store, 3, "newer");
        say(&store, 10, 2, "user", "marker cloud words");
        say(&store, 12, 2, "assistant_text", "marker cloud answer");
        say(&store, 13, 3, "user", "other");
        let read = |from| Query::Read {
            task: 2,
            from,
            to: 99,
        };
        let told = || {
            [
                Query::Tasks,
                search("marker", None),
                search("marker", Some(2)),
                search("secret", None),
                read(1),
                read(20),
            ]
            .map(|query| {
                let selection = select(&store, Origin::Kumo, &query).unwrap();
                let shown = render(&store, Origin::Kumo, &selection);
                (selection, shown)
            })
        };
        // An event's time in the fixture is 0, so a cloud task's last use is set to match.
        store
            .conn
            .execute("UPDATE threads SET updated_ms = 0", [])
            .unwrap();
        let before = told();
        assert!(before[0].1.1.contains(&ThreadId(2)), "it's listed");
        local_turn(&store, 20, tag, state, "marker secret");
        assert_eq!(told(), before, "{tag:?} {state}");
    }
}

/// The store's own writes tell a task's last use as its last cloud event, before and after a local
/// turn, so the first such turn never moves it. Mutations: mark a thread used at a run's end; or tell
/// the time of a local turn.
#[test]
fn the_last_use_told_of_a_task_is_its_last_cloud_event() {
    let (_scratch, mut store) = world("recall-last-use");
    let deck = ThreadId(2);
    let pause = || std::thread::sleep(std::time::Duration::from_millis(5));
    let run = kumochi_protocol::message::RunId;
    let answer = [crate::store::NewEvent {
        kind: crate::store::EventKind::AssistantText,
        text: Some("answer"),
        body: None,
    }];
    let told = |store: &Store| {
        let tasks = select(store, Origin::Kumo, &Query::Tasks).unwrap();
        let (listed, _) = render(store, Origin::Kumo, &tasks);
        listed["quoted_history"][0]["last_use"].as_i64().unwrap()
    };
    let last_cloud = |store: &Store| -> i64 {
        store
            .conn
            .query_row(
                "SELECT max(e.created_ms) FROM events e JOIN runs r ON r.id = e.run
                 WHERE e.thread = 2 AND r.cloud = 1",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    store.begin_turn(deck, Some("deck"), run(1), "ask").unwrap();
    pause();
    store.end_run(deck, run(1), &answer, RunEnd::Done).unwrap();
    pause();
    store.begin_turn(deck, None, run(2), "again").unwrap();
    pause();
    store.end_run(deck, run(2), &[], RunEnd::Done).unwrap();
    let before = told(&store);
    assert_eq!(before, last_cloud(&store));
    pause();
    let model = kumochi_protocol::message::LocalModelId::new("m").unwrap();
    let slug = kumochi_protocol::message::ModelSlug::new("local-m").unwrap();
    let on = |connection| kumochi_protocol::message::ModelChoice {
        model: slug.clone(),
        effort: kumochi_protocol::message::Effort::Low,
        connection,
    };
    let local = on(kumochi_protocol::message::ConnectionKind::LocalChat);
    let claim = crate::store::LocalClaim {
        tag: crate::context::ConnectionTag(7),
        endpoint: "127.0.0.1:1",
        model: &model,
        slug: &slug,
        default: None,
    };
    store.set_model(deck, Some(&local)).unwrap();
    let bound = store.begin_local_turn(deck, claim, run(3), "secret", None);
    assert_eq!(bound.unwrap(), crate::store::LocalBind::Bound);
    pause();
    store.end_run(deck, run(3), &answer, RunEnd::Done).unwrap();
    let cloud = on(kumochi_protocol::message::ConnectionKind::ChatGpt);
    store.set_model(deck, Some(&cloud)).unwrap();
    assert_eq!(told(&store), before);
    pause();
    store.begin_turn(deck, None, run(4), "later").unwrap();
    assert!(told(&store) > before);
    assert_eq!(told(&store), last_cloud(&store));
}

/// Kumo is told nothing of a task that began with a turn that isn't the cloud's, whatever came
/// after, since its title may be those words, nor of one whose model is on this computer now.
/// Mutations: look at the choice alone; look at the first run alone.
#[test]
fn kumo_never_recalls_a_task_that_began_or_goes_on_locally() {
    let read = Query::Read {
        task: 2,
        from: 1,
        to: 99,
    };
    for began in [true, false] {
        let (_scratch, store) = world("recall-began-local");
        task(&store, 2, "secret title");
        if began {
            local_turn(&store, 1, Some(7), "done", "secret");
        }
        say(&store, 10, 2, "user", "marker cloud");
        if !began {
            assert!(select(&store, Origin::Kumo, &read).is_ok());
            store
                .conn
                .execute(
                    "UPDATE threads SET model='m',effort='low',connection='local_chat' WHERE id=2",
                    [],
                )
                .unwrap();
        }
        let missing = Query::Read {
            task: 99,
            from: 1,
            to: 99,
        };
        for (hidden, missing) in [
            (&read, &missing),
            (&search("marker", Some(2)), &search("marker", Some(99))),
        ] {
            let told = select(&store, Origin::Kumo, hidden);
            assert_eq!(told, Err(Error::NoTask));
            assert_eq!(told, select(&store, Origin::Kumo, missing));
        }
        for query in [search("marker", None), Query::Tasks] {
            let found = select(&store, Origin::Kumo, &query).unwrap();
            let (text, sources) = render(&store, Origin::Kumo, &found);
            assert_eq!(sources, BTreeSet::new(), "{text}");
            assert!(!text.to_string().contains("secret"), "{text}");
        }
    }
}

/// Whether task 2 is in Kumo's list and in its search, then whether a read shows its later turn; none
/// of them may hold a word of the turn that moved.
fn told(store: &Store) -> ([bool; 2], Result<bool, Error>) {
    let hits = [&Query::Tasks, &search("marker", None)].map(|query| {
        let found = select(store, Origin::Kumo, query).unwrap();
        let (text, sources) = render(store, Origin::Kumo, &found);
        assert!(!text.to_string().contains("secret"), "{text}");
        sources.contains(&ThreadId(2))
    });
    let read = Query::Read {
        task: 2,
        from: 1,
        to: 99,
    };
    let known = select(store, Origin::Kumo, &read).map(|found| {
        let (text, _) = render(store, Origin::Kumo, &found);
        assert!(!text.to_string().contains("secret"), "{text}");
        text.to_string().contains("marker later")
    });
    (hits, known)
}

/// A task whose first turn fell back was meant for a cloud model, so Kumo's told of it once its title
/// isn't those first words any more, be that a cloud model's title or one the user typed. That turn
/// stays out of all of it. One whose first turn was meant for this computer stays hidden, whatever its
/// title and even if a later one fell back, as does either while its model is local. Mutations: show it
/// before it has another title; keep it hidden after; show a task that began on this computer, or do so
/// once any of its turns fell back.
#[test]
fn kumo_is_told_of_a_task_whose_first_turn_fell_back_once_it_has_another_title() {
    use crate::store::{Claim, EventKind, LocalBind, LocalClaim, NewEvent, TitleSource};
    use kumochi_protocol::message::{
        ConnectionKind, Effort, LocalModelId, ModelChoice, ModelSlug, RunId, ThreadTitle,
    };
    let deck = ThreadId(2);
    let model = LocalModelId::new("m").unwrap();
    let slug = ModelSlug::new("local-m").unwrap();
    let choice = |connection| ModelChoice {
        model: slug.clone(),
        effort: Effort::Low,
        connection,
    };
    let answer = |text| {
        [NewEvent {
            kind: EventKind::AssistantText,
            text: Some(text),
            body: None,
        }]
    };
    let hidden = ([false, false], Err(Error::NoTask));
    for (fell_back, typed) in [(true, false), (true, true), (false, false), (false, true)] {
        let (_scratch, mut store) = world("recall-fell-back-title");
        let server = (crate::context::ConnectionTag(7), "127.0.0.1:1", &model);
        if fell_back {
            store
                .begin_turn(deck, Some("secret title"), RunId(1), "marker secret")
                .unwrap();
            assert!(store.fall_back(deck, RunId(1), server, &outage()).unwrap());
        } else {
            let claim = LocalClaim {
                tag: crate::context::ConnectionTag(7),
                endpoint: "127.0.0.1:1",
                model: &model,
                slug: &slug,
                default: Some(&choice(ConnectionKind::LocalChat)),
            };
            let home = (deck, Some("secret title"));
            let claim = Claim::Local(claim);
            let bound = store.begin_routed_turn(home, RunId(1), "marker secret", None, None, claim);
            assert_eq!(bound.unwrap(), LocalBind::Bound);
            let cloud = choice(ConnectionKind::ChatGpt);
            store.set_model(deck, Some(&cloud)).unwrap();
        }
        assert_eq!(told(&store), hidden, "just after {fell_back}");
        store
            .end_run(deck, RunId(1), &answer("marker secret reply"), RunEnd::Done)
            .unwrap();
        store
            .begin_turn(deck, None, RunId(2), "marker later")
            .unwrap();
        store
            .end_run(deck, RunId(2), &answer("fine"), RunEnd::Done)
            .unwrap();
        store
            .begin_turn(deck, None, RunId(3), "marker secret again")
            .unwrap();
        assert!(store.fall_back(deck, RunId(3), server, &outage()).unwrap());
        store.end_run(deck, RunId(3), &[], RunEnd::Done).unwrap();
        assert_eq!(told(&store), hidden, "its title is still those words");

        let snapshot = Snapshot::begin(store.conn_for_tests()).unwrap();
        let ask = snapshot.first_ask(deck).unwrap().expect("no title yet");
        assert_eq!(ask.text, "marker later", "a cloud title is asked for");
        let summed = snapshot.uncovered(deck, None).unwrap();
        let summed: Vec<_> = summed.iter().map(|run| run.run).collect();
        assert_eq!(summed, [RunId(2)], "its summary");
        drop(snapshot);
        let source = if typed {
            TitleSource::User
        } else {
            TitleSource::Model(ask.generation)
        };
        let title = ThreadTitle::new("Deck").unwrap();
        assert!(store.set_title(deck, &title, source).unwrap());
        let shown = if fell_back {
            ([true, true], Ok(true))
        } else {
            hidden
        };
        assert_eq!(told(&store), shown, "{fell_back} {typed}");

        store
            .set_model(deck, Some(&choice(ConnectionKind::LocalChat)))
            .unwrap();
        assert_eq!(told(&store), hidden, "its model is local now");
        store
            .set_model(deck, Some(&choice(ConnectionKind::ChatGpt)))
            .unwrap();
        store.begin_delete(deck).unwrap();
        let snapshot = Snapshot::begin(store.conn_for_tests()).unwrap();
        let main = ThreadId(1);
        let notes = snapshot.notes(main, None, 9).unwrap();
        assert_eq!(notes.len(), usize::from(fell_back), "its deletion note");
    }
}

/// A title the user typed right after the move is told, with no cloud turn to go with it, and nothing
/// of the turn that moved. Mutation: tell that turn's words or its use.
#[test]
fn a_typed_title_shows_a_task_that_holds_only_a_turn_that_fell_back() {
    use crate::store::TitleSource;
    use kumochi_protocol::message::{LocalModelId, RunId, ThreadTitle};
    let (_scratch, mut store) = world("recall-fell-back-only");
    let deck = ThreadId(2);
    store
        .begin_turn(deck, Some("secret title"), RunId(1), "marker secret")
        .unwrap();
    let model = LocalModelId::new("m").unwrap();
    let server = (crate::context::ConnectionTag(7), "127.0.0.1:1", &model);
    assert!(store.fall_back(deck, RunId(1), server, &outage()).unwrap());
    let title = ThreadTitle::new("Deck").unwrap();
    assert!(store.set_title(deck, &title, TitleSource::User).unwrap());
    let read = Query::Read {
        task: 2,
        from: 1,
        to: 99,
    };
    for (query, listed) in [
        (Query::Tasks, true),
        (search("marker", None), false),
        (search("marker", Some(2)), false),
        (read, true),
    ] {
        let found = select(&store, Origin::Kumo, &query).unwrap();
        let (text, sources) = render(&store, Origin::Kumo, &found);
        assert_eq!(sources.contains(&deck), listed, "{text}");
        assert!(!text.to_string().contains("secret"), "{text}");
        assert!(!text.to_string().contains(r#""working":true"#), "{text}");
    }
}

/// What was chosen before its run moved to the model on this computer shows none of that run's
/// words when it's read again. Mutation: check the run only when choosing.
#[test]
fn a_selection_whose_run_moved_to_the_local_model_shows_none_of_its_words() {
    let (_scratch, store) = world("recall-moved");
    task(&store, 2, "deck");
    say(&store, 10, 2, "user", "first");
    local_turn(&store, 20, None, "active", "marker secret");
    store
        .conn
        .execute("UPDATE runs SET cloud = 1 WHERE id = 20", [])
        .unwrap();
    let read = Query::Read {
        task: 2,
        from: 1,
        to: 99,
    };
    let chosen = [search("marker", None), read].map(|query| {
        let chosen = select(&store, Origin::Kumo, &query).unwrap();
        let (text, _) = render(&store, Origin::Kumo, &chosen);
        assert!(text.to_string().contains("secret"), "{text}");
        chosen
    });
    store
        .conn
        .execute(
            "UPDATE runs SET cloud = 0, local_tag = x'0000000000000007' WHERE id = 20",
            [],
        )
        .unwrap();
    for chosen in chosen {
        let (text, _) = render(&store, Origin::Kumo, &chosen);
        assert!(!text.to_string().contains("secret"), "{text}");
    }
}

/// A turn the store moves to the model on this computer, in a task Kumo knows or as a new one's first,
/// leaves the list, a read and a search saying what they said before. Mutations: leave the run marked
/// as the cloud's; tell of a task whose first turn moved.
#[test]
fn a_turn_that_moved_changes_nothing_kumo_is_told() {
    use kumochi_protocol::message::{LocalModelId, RunId};
    let (_scratch, mut store) = world("recall-moved-turn");
    let pause = || std::thread::sleep(std::time::Duration::from_millis(5));
    let answer = |text: &'static str| {
        [crate::store::NewEvent {
            kind: crate::store::EventKind::AssistantText,
            text: Some(text),
            body: None,
        }]
    };
    let model = LocalModelId::new("m").unwrap();
    let moved = outage();
    let server = (crate::context::ConnectionTag(7), "127.0.0.1:1", &model);
    let told = |store: &Store, query: &Query| {
        let chosen = select(store, Origin::Kumo, query).unwrap();
        render(store, Origin::Kumo, &chosen)
    };
    let read = Query::Read {
        task: 2,
        from: 1,
        to: 9999,
    };
    let all = [Query::Tasks, read, search("marker", None)];
    let deck = ThreadId(2);
    store
        .begin_turn(deck, Some("deck"), RunId(1), "marker first")
        .unwrap();
    pause();
    store
        .end_run(deck, RunId(1), &answer("fine"), RunEnd::Done)
        .unwrap();
    let before: Vec<_> = all.iter().map(|query| told(&store, query)).collect();
    assert!(before[2].0.to_string().contains("marker first"), "found");
    pause();
    store
        .begin_turn(deck, None, RunId(2), "marker secret")
        .unwrap();
    let during = told(&store, &all[2]);
    assert!(
        during.0.to_string().contains("secret"),
        "the cloud's so far"
    );
    pause();
    assert!(store.fall_back(deck, RunId(2), server, &moved).unwrap());
    let now: Vec<_> = all.iter().map(|query| told(&store, query)).collect();
    assert_eq!(now, before, "while it runs here");
    pause();
    store
        .end_run(deck, RunId(2), &answer("secret answer"), RunEnd::Done)
        .unwrap();
    let now: Vec<_> = all.iter().map(|query| told(&store, query)).collect();
    assert_eq!(now, before, "after it ended here");

    let new = ThreadId(3);
    store
        .begin_turn(new, Some("secret title"), RunId(3), "secret opener")
        .unwrap();
    assert!(store.fall_back(new, RunId(3), server, &moved).unwrap());
    store
        .end_run(new, RunId(3), &answer("secret reply"), RunEnd::Done)
        .unwrap();
    pause();
    store
        .begin_turn(new, None, RunId(4), "marker later")
        .unwrap();
    store
        .end_run(new, RunId(4), &answer("later answer"), RunEnd::Done)
        .unwrap();
    let now: Vec<_> = all.iter().map(|query| told(&store, query)).collect();
    assert_eq!(now, before, "a new task whose first turn moved");
    for task in [3, 99] {
        let read = Query::Read {
            task,
            from: 1,
            to: 9999,
        };
        assert_eq!(select(&store, Origin::Kumo, &read), Err(Error::NoTask));
        assert_eq!(
            select(&store, Origin::Kumo, &search("marker", Some(task))),
            Err(Error::NoTask)
        );
    }
}
