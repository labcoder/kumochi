//! Words that were for the model on this computer reach a cloud one only by a second press, made
//! under the line that says so.

use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};

use super::*;

fn cloud(slug: &str) -> Reader {
    Reader::Cloud(ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new(slug).expect("a slug"),
    })
}

fn sent_on(slug: &str) -> Audience {
    let Reader::Cloud(to) = cloud(slug) else {
        unreachable!("a cloud model")
    };
    Audience::SentOn(to)
}

fn to(to: Reader) -> Facts<'static> {
    Facts { to, ..facts() }
}

fn press(c: &mut Custody, source: Source, reader: Reader) -> Pressed {
    c.press(source, Kind::Plain, &to(reader))
}

fn again(c: &mut Custody, source: Source, line: Reminder, reader: Reader) -> Pressed {
    c.press_under(source, Some(line), Kind::Plain, &to(reader))
}

fn reminded(pressed: Pressed) -> Reminder {
    match pressed {
        Pressed::Reminded(line) => line,
        other => panic!("expected the line, got {other:?}"),
    }
}

/// "one" typed in Kumo's box and sent as turn 1 to `reader`; where its emptied field stands.
fn sent_to(c: &mut Custody, reader: &Reader) -> Source {
    let kumo = typed(boxed(c, 1, SlotKey::Kumo), 1);
    let permit = permit(press(c, kumo, reader.clone()));
    assert!(c.goes(&permit, reader).is_some());
    let clear = c.sent(permit, 1, "one".into()).clear.expect("a clear");
    apply(c, &clear)
}

/// The same, refused, with its words back in the field.
fn came_home(c: &mut Custody, reader: &Reader) -> Source {
    sent_to(c, reader);
    let write = home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("into the field");
    assert_eq!(write.words, "one");
    apply(c, &write)
}

#[test]
fn a_cloud_model_gets_local_words_only_by_a_press_under_the_line() {
    let mut c = Custody::default();
    let home = came_home(&mut c, &Reader::Local);
    let line = reminded(press(&mut c, home, cloud("a")));
    let edited = typed(home, 3);
    assert_eq!(
        press(&mut c, edited, cloud("a")),
        Pressed::Reminded(line),
        "a press that didn't see the line, and an edit, change nothing"
    );
    let _ = permit(again(&mut c, edited, line, cloud("a")));
}

/// The line names one model: words sent on under it don't go to another.
#[test]
fn the_line_answers_only_for_the_model_it_named() {
    let mut c = Custody::default();
    let home = came_home(&mut c, &Reader::Local);
    let line = reminded(press(&mut c, home, cloud("a")));
    let other = reminded(again(&mut c, home, line, cloud("b")));
    assert_ne!(line, other);
    let _ = permit(again(&mut c, home, other, cloud("b")));
}

/// A lost hold's words stop reading as given back once their press got the line, whatever becomes
/// of them after: the press under it, a leave and a return. A press nobody was reminded about
/// leaves them so. Mutation: keep them given back past the line.
#[test]
fn the_line_ends_what_is_said_of_given_back_words_for_good() {
    let mut c = Custody::default();
    let field = boxed(&mut c, 1, SlotKey::Kumo);
    let fill = c.spoken_home(SlotKey::Kumo, "said".into(), &Reader::Local);
    let home = apply(&mut c, &fill.expect("a fill"));
    assert_ne!(home, field);
    let unknown = press(&mut c, home, Reader::Unknown { local: true });
    assert_eq!(unknown, Pressed::Kept(Keep::Changed));
    assert_eq!(c.given_back(SlotKey::Kumo), Some(Back::Hold), "no line yet");
    let line = reminded(press(&mut c, home, cloud("a")));
    assert_eq!(c.given_back(SlotKey::Kumo), None, "the line took its place");
    let sending = permit(again(&mut c, home, line, cloud("a")));
    assert_eq!(c.unsent(sending), None);
    assert_eq!(c.given_back(SlotKey::Kumo), None, "refused under it");
    assert_eq!(c.leave(home, "said".into()), None);
    let (_, words) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(words, "said");
    assert_eq!(c.given_back(SlotKey::Kumo), None, "back in the box");
}

#[test]
fn restoring_a_late_local_version_still_requires_the_line_after_the_taker_erases() {
    let mut c = Custody::default();
    let first = came_home(&mut c, &Reader::Local);
    assert_eq!(c.leave(first, "one".into()), None);
    let window = boxed(&mut c, 2, SlotKey::Kumo);
    c.emptied(typed(window, 1));
    let edited = typed(window, 2);
    let late = c
        .late(typed(first, 1), "One".into(), Typed::Before)
        .unwrap();
    assert_eq!(c.answered(late.id, Answer::Conflict(edited)), None);
    let restore = c.restore(edited, "new").unwrap();
    assert_eq!(restore.words, "One\n\nnew");
    let restored = apply(&mut c, &restore);
    reminded(press(&mut c, restored, cloud("a")));
}

/// A field that never showed its clear brings the sent words back with a late key. They're still the
/// local model's wherever the slot stands by then, and the leave after ends that. Mutations: let the
/// clear end it; mark only words offered to a taker that writes; keep it past the leave.
#[test]
fn late_words_from_under_a_clear_are_still_the_local_models() {
    for entered in [None, Some(false), Some(true)] {
        let mut c = Custody::default();
        let left = sent_to(&mut c, &Reader::Local);
        let _ = c.heard(named(1, 5, MAIN));
        assert_eq!(c.leave(left, Content::default()), None);
        let enter = |c: &mut Custody| {
            let pane = c.pane();
            match c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, pane) {
                Entered::Took { write, .. } => write,
                other => panic!("the box is free: {other:?}"),
            }
        };
        let took = entered.map(|_| enter(&mut c));
        if entered == Some(true) {
            apply(&mut c, took.as_ref().expect("a takeover"));
        }
        let late = c.late(typed(left, 1), "one!".into(), Typed::Before);
        let field = match (took, late) {
            (None, None) => {
                let write = enter(&mut c);
                assert_eq!(write.words, "one!");
                apply(&mut c, &write)
            }
            (Some(_), Some(late)) => apply(&mut c, &late),
            (Some(took), None) => {
                assert_eq!(c.leave(at(EditorId(2), &took), Content::default()), None);
                assert_eq!(parked(&c, SlotKey::Kumo), "one!");
                let (field, _) = mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo);
                field
            }
            (None, Some(late)) => panic!("no taker, yet {late:?}"),
        };
        reminded(press(&mut c, field, cloud("a")));

        c.emptied(typed(field, 1));
        assert_eq!(c.leave(typed(field, 2), "new".into()), None);
        assert_eq!(c.late(typed(field, 3), "new!".into(), Typed::Before), None);
        let (field, words) = mount(&mut c, 4, PANEL, Field::Box, SlotKey::Kumo);
        assert_eq!(words, "new!");
        let _ = permit(press(&mut c, field, cloud("a")));
    }
}

#[test]
fn an_emptied_field_forgets_whose_its_words_were() {
    let mut c = Custody::default();
    let home = came_home(&mut c, &Reader::Local);
    c.emptied(typed(home, 1));
    let _ = permit(press(&mut c, typed(home, 2), cloud("a")));
}

/// The sent words left the field and took the mark with them, so what is typed next is the
/// person's own.
#[test]
fn words_typed_after_a_local_send_are_nobodys_yet() {
    let mut c = Custody::default();
    let cleared = sent_to(&mut c, &Reader::Local);
    let _ = c.heard(named(1, 5, MAIN));
    let _ = permit(press(&mut c, typed(cleared, 1), cloud("a")));
}

/// Words that join a waiting item later don't make the local ones in it anyone's.
#[test]
fn an_item_stays_local_whatever_joins_it() {
    for order in [[Reader::Local, cloud("a")], [cloud("a"), Reader::Local]] {
        let mut c = Custody::default();
        let field = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        assert_eq!(c.leave(field, "draft".into()), None);
        for reader in &order {
            assert_eq!(c.spoken_home(SlotKey::Kumo, "said".into(), reader), None);
        }
        let (field, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
        let write = c.restore(field, &draft).expect("restores");
        assert_eq!(write.words, "said\n\nsaid\n\ndraft");
        let field = apply(&mut c, &write);
        reminded(press(&mut c, field, cloud("a")));
    }
}

#[test]
fn only_words_that_were_local_get_the_line() {
    for (first, then, local) in [
        (cloud("a"), cloud("b"), false),
        (Reader::Unknown { local: false }, cloud("a"), false),
        (Reader::Unknown { local: true }, cloud("a"), true),
        (Reader::Local, cloud("a"), true),
        (Reader::Local, Reader::Local, false),
        (cloud("a"), Reader::Local, false),
    ] {
        let mut c = Custody::default();
        let home = came_home(&mut c, &first);
        let pressed = press(&mut c, home, then.clone());
        assert_eq!(
            matches!(pressed, Pressed::Reminded(_)),
            local,
            "{first:?} then {then:?}: {pressed:?}"
        );
    }
}

/// While it isn't known who would get them, they wait.
#[test]
fn local_words_wait_while_their_reader_isnt_known() {
    let mut c = Custody::default();
    let home = came_home(&mut c, &Reader::Local);
    for local in [true, false] {
        assert_eq!(
            press(&mut c, home, Reader::Unknown { local }),
            Pressed::Kept(Keep::Changed)
        );
    }
    let _ = permit(press(&mut c, home, Reader::Local));
}

/// Every way home keeps whose the words were: the field, a draft with no field, the item Restore
/// brings back, a lost pair, a lost hold's words by each of those, and the server's own failure
/// whatever the shell took the model for. Mutation: bring a fill's words home as anyone's where
/// it's declined, or where the field leaves before it answers.
#[test]
fn every_way_home_remembers() {
    type Way = fn(&mut Custody) -> Source;
    let parked: Way = |c| {
        let field = sent_to(c, &Reader::Local);
        assert_eq!(c.leave(field, Content::default()), None);
        assert_eq!(home_write(c.heard(refused(PAIR, 1, Some(MAIN)))), None);
        let (source, words) = mount(c, 2, PANEL, Field::Box, SlotKey::Kumo);
        assert_eq!(words, "one");
        source
    };
    let restored: Way = |c| {
        let typing = typed(sent_to(c, &Reader::Local), 1);
        let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("an offer");
        assert_eq!(c.answered(offered.id, Answer::Declined(typing)), None);
        let write = c.restore(typing, "mine").expect("restores");
        assert_eq!(write.words, "one\n\nmine");
        apply(c, &write)
    };
    let lost: Way = |c| {
        sent_to(c, &Reader::Local);
        let write = home_write(c.lost(PAIR).0).expect("into the field");
        apply(c, &write)
    };
    let unproven: Way = |c| {
        sent_to(c, &cloud("a"));
        let _ = c.heard(named(1, 5, MAIN));
        let write = home_write(c.heard(ended(5, MAIN, End::UnkeptLocal))).expect("into the field");
        apply(c, &write)
    };
    let spoken: Way = |c| {
        let field = boxed(c, 1, SlotKey::Kumo);
        let fill = c
            .spoken_home(SlotKey::Kumo, "said".into(), &Reader::Local)
            .expect("a fill");
        assert_eq!(fill.if_at, Some(field));
        apply(c, &fill)
    };
    let spoken_waits: Way = |c| {
        let typing = typed(boxed(c, 1, SlotKey::Kumo), 1);
        let fill = c.spoken_home(SlotKey::Kumo, "said".into(), &Reader::Local);
        let fill = fill.expect("a fill");
        assert_eq!(c.answered(fill.id, Answer::Declined(typing)), None);
        assert!(!c.was_local(SlotKey::Kumo), "the draft is the person's own");
        let write = c.restore(typing, "mine").expect("restores");
        assert_eq!(write.words, "said\n\nmine");
        apply(c, &write)
    };
    let spoken_left: Way = |c| {
        let field = boxed(c, 1, SlotKey::Kumo);
        let fill = c.spoken_home(SlotKey::Kumo, "said".into(), &Reader::Local);
        assert!(fill.is_some(), "a fill");
        assert_eq!(c.leave(field, Content::default()), None);
        let (source, words) = mount(c, 2, PANEL, Field::Box, SlotKey::Kumo);
        assert_eq!(words, "said");
        source
    };
    let unmounted: Way = |c| {
        let write = |c: &mut Custody| {
            sent_to(c, &Reader::Local);
            home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("a carry")
        };
        let carry = write(c);
        let field = carry.if_at.expect("a conditional write");
        assert_eq!(c.leave(field, Content::default()), None);
        mount(c, 2, PANEL, Field::Box, SlotKey::Kumo).0
    };
    for (name, way) in [
        ("parked", parked),
        ("restored", restored),
        ("lost", lost),
        ("unproven", unproven),
        ("spoken", spoken),
        ("spoken, behind Restore", spoken_waits),
        ("spoken, field left", spoken_left),
        ("unmounted", unmounted),
    ] {
        let mut c = Custody::default();
        let home = way(&mut c);
        assert!(c.was_local(SlotKey::Kumo), "{name}");
        let next = Facts {
            pair: Some(PAIR + 1),
            to: cloud("a"),
            ..facts()
        };
        let pressed = c.press(home, Kind::Plain, &next);
        assert!(
            matches!(pressed, Pressed::Reminded(_)),
            "{name}: {pressed:?}"
        );
    }
}

/// A press for the local model that waits, for its pair or for Send and stop it, never goes to a
/// cloud model the default changed to meanwhile; nor does one already let go but not yet written.
#[test]
fn a_waiting_local_press_never_follows_the_default_to_the_cloud() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let waits = Facts {
        admission: Admission::Wait,
        ..to(Reader::Local)
    };
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    let mut told = c.heard(Heard::Ready { pair: PAIR });
    let Some(Told::Resume(ticket)) = told.pop() else {
        panic!("one ticket");
    };
    reminded(c.resume(kumo, ticket, Kind::Plain, &to(cloud("a"))));

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let working = |reader| Facts {
        working: Some(WORKING_B),
        ..to(reader)
    };
    let Pressed::Asked(offer) = c.press(kumo, Kind::Plain, &working(Reader::Local)) else {
        panic!("it asks first");
    };
    reminded(c.confirm(kumo, &offer, Kind::Plain, &working(cloud("a"))));

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let owed = permit(press(&mut c, kumo, Reader::Local));
    assert_eq!(c.goes(&owed, &cloud("a")), None);
    assert_eq!(c.unsent(owed), None, "the words never left the field");
    let line = reminded(press(&mut c, kumo, cloud("a")));
    let owed = permit(again(&mut c, kumo, line, cloud("a")));
    assert_eq!(c.goes(&owed, &cloud("a")), Some(sent_on("a")));
}

/// A question answered after the line still sends: the person chose that model once.
#[test]
fn a_choice_made_under_the_line_lasts_through_the_question() {
    let mut c = Custody::default();
    let home = came_home(&mut c, &Reader::Local);
    let working = Facts {
        working: Some(WORKING_B),
        ..to(cloud("a"))
    };
    let line = reminded(c.press(home, Kind::Plain, &working));
    let Pressed::Asked(offer) = c.press_under(home, Some(line), Kind::Plain, &working) else {
        panic!("now it asks");
    };
    let _ = permit(c.confirm(home, &offer, Kind::Plain, &working));
}

/// Words the field still shows after they went to the local model are still its own.
#[test]
fn sent_words_a_field_keeps_are_still_local() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let owed = permit(press(&mut c, kumo, Reader::Local));
    let clear = c.sent(owed, 1, "one".into()).clear.expect("a clear");
    let edited = typed(kumo, 1);
    assert_eq!(c.answered(clear.id, Answer::Declined(edited)), None);
    let _ = c.heard(named(1, 5, MAIN));
    reminded(press(&mut c, typed(edited, 1), cloud("a")));
}

/// A button's words are its own, so the field's never hold it back.
#[test]
fn a_canned_press_ignores_whose_the_draft_was() {
    let mut c = Custody::default();
    came_home(&mut c, &Reader::Local);
    let owed = permit(c.press_canned(SlotKey::Kumo, &to(cloud("a"))));
    assert_eq!(c.goes(&owed, &cloud("a")), Some(Audience::Any));
}

/// A send waiting to go has its own copy of the words: emptying the field, typing something else
/// there or leaving it changes neither whose they were nor the model the person sent them on to.
#[test]
fn what_the_field_does_later_never_changes_who_may_read_a_waiting_send() {
    let emptied = |c: &mut Custody, at: Source| c.emptied(typed(at, 1));
    let retyped = |c: &mut Custody, at: Source| {
        c.emptied(typed(at, 1));
        assert_eq!(c.leave(typed(at, 2), "two".into()), None);
    };
    let left = |c: &mut Custody, at: Source| assert_eq!(c.leave(at, "one".into()), None);
    for later in [emptied, retyped, left] {
        let mut c = Custody::default();
        let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let owed = permit(press(&mut c, kumo, Reader::Local));
        later(&mut c, kumo);
        assert_eq!(c.goes(&owed, &cloud("a")), None);
        assert_eq!(c.goes(&owed, &Reader::Unknown { local: false }), None);
        assert_eq!(c.goes(&owed, &Reader::Local), Some(Audience::Local));

        let mut c = Custody::default();
        let home = came_home(&mut c, &Reader::Local);
        let line = reminded(press(&mut c, home, cloud("a")));
        let owed = permit(again(&mut c, home, line, cloud("a")));
        later(&mut c, home);
        assert_eq!(c.goes(&owed, &cloud("b")), None);
        assert_eq!(c.goes(&owed, &cloud("a")), Some(sent_on("a")));
    }
}

/// Sending words on to one cloud model says yes to that model, once. When that send comes back,
/// refused, lost with its pair or ended unanswered, they're the local model's again: another cloud
/// model, and the same one, gets the line.
#[test]
fn words_sent_on_come_home_as_the_local_models() {
    type Way = fn(&mut Custody) -> Option<Write>;
    let refusal: Way = |c| home_write(c.heard(refused(PAIR, 2, Some(MAIN))));
    let lost: Way = |c| home_write(c.lost(PAIR).0);
    let unkept: Way = |c| {
        let _ = c.heard(named(2, 5, MAIN));
        home_write(c.heard(ended(5, MAIN, End::Unkept)))
    };
    for (name, way) in [("refused", refusal), ("lost", lost), ("unkept", unkept)] {
        for next in ["a", "b"] {
            let mut c = Custody::default();
            let home = came_home(&mut c, &Reader::Local);
            let line = reminded(press(&mut c, home, cloud("a")));
            let owed = permit(again(&mut c, home, line, cloud("a")));
            assert_eq!(c.goes(&owed, &cloud("a")), Some(sent_on("a")));
            let clear = c.sent(owed, 2, "one".into()).clear.expect("a clear");
            apply(&mut c, &clear);
            let write = way(&mut c).expect("into the field");
            assert_eq!(write.words, "one", "{name}");
            let home = apply(&mut c, &write);
            let facts = Facts {
                pair: Some(PAIR + 1),
                ..to(cloud(next))
            };
            let pressed = c.press(home, Kind::Plain, &facts);
            assert!(
                matches!(pressed, Pressed::Reminded(_)),
                "{name}, {next}: {pressed:?}"
            );
        }
    }
}
