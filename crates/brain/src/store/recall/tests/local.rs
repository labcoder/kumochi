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
        Err(Error::NotHere)
    );
    assert_eq!(select(&store, Origin::Kumo, &read), Err(Error::NotHere));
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
        assert_eq!(again == Err(Error::NotHere), !recalled, "{kind}");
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
        assert_eq!(read == Err(Error::NotHere), !reached);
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
        assert_eq!(select(&store, Origin::Kumo, &read), Err(Error::NotHere));
        for query in [search("marker", None), Query::Tasks] {
            let found = select(&store, Origin::Kumo, &query).unwrap();
            let (text, sources) = render(&store, Origin::Kumo, &found);
            assert_eq!(sources, BTreeSet::new(), "{text}");
            assert!(!text.to_string().contains("secret"), "{text}");
        }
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
