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
