use super::agent::ability::{ABILITIES, Contract, Offer, TIMER};
use super::agent::check::{Folder, Reader, Rights, Step, Value, View};
use super::agent::errand::{
    Action, At, Ending, Errand, Event, Finding, Finish, Need, Part, Pause, Scan, State, Visit, Work,
};
use super::agent::trust::{By, Cover, File, Kind, Move, Place};
use super::{CHANGE, ChatGpt, LOOK, change_in, folder, look_in, reader, rights, step};
use Ending::{NotSent, Unknown, Worked};

const NOW: At = At {
    boot: 1,
    wall: 1_000,
    ticks: 100,
};
const COUNT: usize = 5;

fn moves() -> Vec<Move> {
    (1..=5)
        .map(|id| Move {
            file: File { id, version: 2 },
            from: Place::In(Folder(2), id),
            to: Place::In(Folder(2), id + 10),
            kind: Kind::Other,
            picked: By::Model,
            placed: By::Model,
            kept: None,
        })
        .collect()
}

fn files<'a>(job: &mut Errand, who: &Reader, event: Event<'a>) -> Vec<Action<'a>> {
    let rights = Rights {
        current: job.view(),
        reader: Some(who),
        folders: &[folder(2)],
        ..rights(&[CHANGE])
    };
    job.apply(event, &rights, &[])
}

fn approve<'a>(job: &mut Errand, who: &Reader, event: Event<'a>) -> Vec<Action<'a>> {
    let mut actions = files(job, who, event);
    let Some(Action::Ask(card)) = actions.pop() else {
        panic!("each list needs its own yes")
    };
    assert!(actions.is_empty(), "nothing runs on a question");
    assert!(!card.question().remembers(), "not a grant");
    assert_eq!(card.question().step().offer, CHANGE, "same tool");
    files(job, who, Event::Yes(card, None))
}

fn change(who: &Reader, view: View) -> Event<'_> {
    Event::Suggest(view, change_in(2, who), Work::Files(moves()))
}

fn start(job: &mut Errand, who: &Reader, undo: Option<View>) -> View {
    let view = job.view();
    let event = if let Some(original) = undo {
        Event::Undo(view, change_in(2, who), original)
    } else {
        change(who, view)
    };
    let actions = approve(job, who, event);
    assert!(
        matches!(&actions[..], [Action::Save(id, step)] if *id == view && step.offer == CHANGE),
        "save first"
    );
    let attempt = job.attempts().last().expect("attempt");
    assert_eq!(attempt.id, view, "one step");
    assert_eq!(attempt.undo, undo, "bound to the original");
    let mut expected = moves();
    if undo.is_some() {
        expected.reverse();
        for item in &mut expected {
            std::mem::swap(&mut item.from, &mut item.to);
            item.placed = By::Code;
        }
    }
    assert_eq!(attempt.work, Work::Files(expected), "exact list");
    view
}

fn items(job: &Errand) -> Vec<Move> {
    let Work::Files(list) = &job.attempts().last().expect("list").work else {
        panic!("files")
    };
    list.clone()
}

fn visit(id: View, index: usize) -> Visit {
    Visit { id, index }
}

fn moved(id: u64) -> Finding {
    Finding::Locations {
        from: None,
        to: Some(id),
    }
}

fn run_list(job: &mut Errand, who: &Reader) -> View {
    let id = start(job, who, None);
    let mut next = files(job, who, Event::Saved(id));
    for (index, item) in moves().iter().enumerate() {
        let at = visit(id, index);
        assert!(
            matches!(&next[..], [Action::Prepare(i)] if *i == at),
            "one at a time"
        );
        let send = files(job, who, Event::Ready(at, Some(item.file)));
        assert!(
            matches!(&send[..], [Action::Send(i)] if *i == at),
            "send this item"
        );
        next = files(job, who, Event::Observed(at, moved(item.file.id)));
    }
    assert!(
        matches!(&next[..], [Action::Record(i)] if *i == id),
        "one ending"
    );
    id
}

#[test]
fn stop_and_crash_at_every_boundary_of_a_list_and_its_undo() {
    let who = reader(ChatGpt);
    let mut tried = 0;
    for undo in [false, true] {
        for cut in 0..=1 + 3 * COUNT {
            for landed in 0..1 << ((cut + 1) / 3) {
                for restarts in 0..=1 {
                    let view = View {
                        errand: 7,
                        step: 2 + u64::from(undo),
                        revision: 1,
                    };
                    for (event, state) in [
                        (Event::Stop, State::Paused(Pause::Stopped)),
                        (Event::Recover(NOW), State::Paused(Pause::Crash)),
                        (Event::Offline, State::Paused(Pause::Offline)),
                        (Event::Correct(view, vec![Part(2)]), State::Working),
                        (Event::Changed(view), State::Working),
                    ] {
                        let mut job = job();
                        let original = undo.then(|| run_list(&mut job, &who));
                        let id = start(&mut job, &who, original);
                        let disk = prefix(&mut job, &who, id, cut, landed);
                        assert_eq!(job.view(), view, "one decision per list");
                        let actions = files(&mut job, &who, event);
                        assert_eq!(job.state(), state);
                        if cut < 1 + 3 * COUNT {
                            let [Action::Close, Action::Inspect(scan)] = &actions[..] else {
                                panic!("check the saved list at cut {cut}")
                            };
                            assert_eq!(scan.attempt, id);
                            let mut disk = disk;
                            if cut % 3 == 2 {
                                let i = cut / 3;
                                disk[i] = location(items(&job)[i].file.id, i, landed);
                            }
                            inspect(&mut job, &who, *scan, &disk, restarts);
                        } else {
                            assert!(matches!(&actions[..], [Action::Close]), "no open item");
                            if restarts > 0 {
                                let after = files(&mut job, &who, Event::Recover(NOW));
                                assert!(
                                    matches!(&after[..], [] | [Action::Close]),
                                    "already settled"
                                );
                            }
                        }
                        for (i, item) in items(&job).iter().enumerate() {
                            let at = visit(id, i);
                            for late in [
                                Event::Saved(id),
                                Event::Ready(at, Some(item.file)),
                                Event::Observed(at, moved(item.file.id)),
                                change(&who, id),
                            ] {
                                assert!(files(&mut job, &who, late).is_empty(), "no more sends");
                            }
                        }
                        let expected: Vec<_> = (0..COUNT)
                            .map(|i| {
                                if i >= (cut + 1) / 3 {
                                    NotSent
                                } else if landed & (1 << i) == 0 {
                                    Ending::DidNothing
                                } else {
                                    Worked
                                }
                            })
                            .collect();
                        assert_eq!(
                            job.attempts().last().expect("list").endings,
                            expected,
                            "cut {cut}"
                        );
                        let after = if restarts > 0 && state == State::Working {
                            State::Paused(Pause::Crash)
                        } else {
                            state
                        };
                        assert_eq!(job.state(), after);
                        tried += 1;
                    }
                }
            }
        }
    }
    assert_eq!(tried, 3760);
}

fn location(id: u64, i: usize, landed: u32) -> Finding {
    if landed & (1 << i) != 0 {
        moved(id)
    } else {
        Finding::Locations {
            from: Some(id),
            to: None,
        }
    }
}

fn prefix(job: &mut Errand, who: &Reader, id: View, cut: usize, landed: u32) -> [Finding; COUNT] {
    let mut disk = [Finding::Result(NotSent); COUNT];
    let mut out = Vec::new();
    if cut > 0 {
        out = files(job, who, Event::Saved(id));
    }
    for (i, item) in items(job).iter().enumerate() {
        let at = visit(id, i);
        if cut < 2 + 3 * i {
            break;
        }
        assert!(
            matches!(&out[..], [Action::Prepare(v)] if *v == at),
            "only one go"
        );
        let send = files(job, who, Event::Ready(at, Some(item.file)));
        assert!(
            matches!(&send[..], [Action::Send(v)] if *v == at),
            "send once"
        );
        for duplicate in [
            Event::Saved(id),
            Event::Ready(at, Some(item.file)),
            Event::Observed(visit(id, i + 1), moved(item.file.id)),
        ] {
            assert!(
                files(job, who, duplicate).is_empty(),
                "wrong or doubled reply"
            );
        }
        if cut >= 3 + 3 * i {
            disk[i] = location(item.file.id, i, landed);
        }
        if cut >= 4 + 3 * i {
            out = files(job, who, Event::Observed(at, disk[i]));
            assert!(
                files(job, who, Event::Observed(at, disk[i])).is_empty(),
                "sealed"
            );
        }
    }
    if cut < 1 + 3 * COUNT {
        let v = job.view();
        let mut other = Errand::new(42, vec![Part(1)]).expect("other job");
        let old = other.view();
        let Some(Action::Ask(card)) = files(&mut other, who, change(who, old)).pop() else {
            panic!("other approval")
        };
        files(&mut other, who, Event::Correct(old, vec![Part(2)]));
        start(&mut other, who, None);
        let Some(Action::Inspect(scan)) = files(&mut other, who, Event::Recover(NOW)).pop() else {
            panic!("other inspection")
        };
        for wrong in [
            change(who, v),
            Event::Yes(card, None),
            Event::Inspected(scan, disk.to_vec()),
            Event::Ask(v),
            Event::Unable(v),
            Event::Finish(v),
            Event::Verified(v, vec![]),
            Event::Undo(v, change_in(2, who), id),
            Event::Timer(v, NOW, 7),
            Event::Tick(id, NOW),
            Event::Saved(v),
            Event::NotSaved(v),
            Event::Ready(visit(v, 0), None),
            Event::Observed(visit(v, 0), moved(1)),
            Event::Resume(v),
            Event::Dismiss(v),
        ] {
            assert!(files(job, who, wrong).is_empty(), "wrong phase or attempt");
            assert_eq!(job.state(), State::Working, "still working");
            assert_eq!(job.view(), v, "same step");
        }
    }
    disk
}

fn inspect(job: &mut Errand, who: &Reader, mut scan: Scan, disk: &[Finding], restarts: usize) {
    let current = job.view();
    for early in [
        Event::Resume(current),
        Event::Dismiss(current),
        change(who, current),
        Event::Inspected(scan, vec![]),
    ] {
        assert!(
            files(job, who, early).is_empty(),
            "nothing before inspection"
        );
    }
    for _ in 0..restarts {
        let again = files(job, who, Event::Recover(NOW));
        let [Action::Close, Action::Inspect(fresh)] = &again[..] else {
            panic!("inspect again")
        };
        assert!(
            files(job, who, Event::Inspected(scan, disk.to_vec())).is_empty(),
            "old worker"
        );
        scan = *fresh;
    }
    let done = files(job, who, Event::Inspected(scan, disk.to_vec()));
    assert!(
        matches!(&done[..], [Action::Record(v)] if *v == scan.attempt),
        "only settle"
    );
}

fn job() -> Errand {
    Errand::new(7, vec![Part(1)]).expect("one part")
}

fn apply<'a>(job: &mut Errand, event: Event<'a>) -> Vec<Action<'a>> {
    let rights = Rights {
        current: job.view(),
        ..rights(&[DRAW, DRAFT, TIMER])
    };
    job.apply(event, &rights, &[])
}

const DRAW: Offer = Offer {
    tool: &ABILITIES[0],
    contract: Contract::LocalDraw,
};
const DRAFT: Offer = Offer {
    tool: &ABILITIES[1],
    contract: Contract::Standard,
};

fn propose(view: View, offer: Offer, key: u64) -> Event<'static> {
    Event::Suggest(view, step(offer, Value::Words("subject")), Work::One(key))
}

fn complete(job: &mut Errand, tool: Offer, key: u64, outcome: Ending) -> View {
    let id = job.view();
    let action = apply(job, propose(id, tool, key));
    let at = visit(id, 0);
    match &action[..] {
        [Action::Read(v, call)] if *v == id && call.offer == DRAW => {}
        [Action::Save(v, call)] if *v == id && call.offer == DRAFT => {
            assert!(
                apply(job, Event::Ready(at, None)).is_empty(),
                "cannot send before saved"
            );
            assert!(
                matches!(&apply(job, Event::Saved(id))[..], [Action::Prepare(i)] if *i == at),
                "prepare"
            );
            assert!(
                matches!(&apply(job, Event::Ready(at, None))[..], [Action::Send(i)] if *i == at),
                "send"
            );
        }
        _ => panic!("one authorized call"),
    }
    let record = apply(job, Event::Observed(at, Finding::Result(outcome)));
    assert!(
        matches!(&record[..], [Action::Record(v)] if *v == id),
        "finish once"
    );
    id
}

#[test]
fn bebop_answers_the_view_once_and_cannot_cross_jobs() {
    let mut first = job();
    let mut second = Errand::new(8, vec![Part(1)]).expect("second job");
    let old = first.view();
    apply(&mut first, Event::Changed(old));
    let view = first.view();
    for stale in [old, second.view()] {
        assert!(
            apply(&mut first, propose(stale, DRAW, 4)).is_empty(),
            "late"
        );
    }
    let wrong = Event::Suggest(view, step(DRAW, Value::Number(8, "seconds")), Work::One(4));
    assert!(apply(&mut first, wrong).is_empty(), "wrong value");
    assert!(
        apply(&mut first, propose(view, DRAW, 4)).is_empty(),
        "spent"
    );
    let a = first.view();
    let b = second.view();
    for (job, id) in [(&mut first, a), (&mut second, b)] {
        assert!(
            matches!(&apply(job, propose(id, DRAW, 4))[..],
            [Action::Read(v, step)] if *v == id && matches!(step.value, Value::Words("subject"))),
            "one subject"
        );
        assert!(apply(job, propose(id, DRAW, 4)).is_empty(), "duplicate");
    }
    let observed = |id| Event::Observed(visit(id, 0), Finding::Result(Ending::Worked));
    assert!(apply(&mut second, observed(a)).is_empty(), "not this job");
    apply(&mut first, Event::Stop);
    assert!(apply(&mut first, observed(a)).is_empty(), "late");
    assert!(
        matches!(&apply(&mut second, observed(b))[..], [Action::Record(v)] if *v == b),
        "other job unaffected"
    );
    assert_eq!(first.state(), State::Paused(Pause::Stopped));
    assert_eq!(second.state(), State::Working);
}

#[test]
fn one_permission_survives_but_each_list_of_changes_asks() {
    let mut job = job();
    let who = reader(ChatGpt);
    let mut rights = Rights {
        current: job.view(),
        reader: Some(&who),
        folders: &[folder(2)],
        ..rights(&[LOOK, CHANGE])
    };
    let mut grants = Vec::new();
    for n in 0..2 {
        let id = job.view();
        rights.current = id;
        let ask = Event::Suggest(id, look_in(2, &who), Work::One(100));
        let mut result = job.apply(ask, &rights, &grants);
        if n == 0 {
            assert_eq!(job.state(), State::NeedsYou(Need::Permission));
            let Some(Action::Ask(card)) = result.pop() else {
                panic!("permission")
            };
            let mut reply = job
                .apply(Event::Yes(card, Some(Cover::ThisFolder)), &rights, &grants)
                .into_iter();
            let Some(Action::Remember(grant)) = reply.next() else {
                panic!("remember it")
            };
            grants.push(grant);
            result = reply.collect();
        }
        assert!(
            matches!(&result[..], [Action::Read(_, _)]),
            "permission covers another look"
        );
        apply(
            &mut job,
            Event::Observed(visit(id, 0), Finding::Result(Ending::Worked)),
        );
    }
    let old = job.view();
    rights.current = old;
    let Some(Action::Ask(first)) = job.apply(change(&who, old), &rights, &grants).pop() else {
        panic!("list")
    };
    assert_eq!(first.work(), &Work::Files(moves()));
    assert_eq!(job.state(), State::NeedsYou(Need::Confirmation));
    files(&mut job, &who, Event::Correct(old, vec![Part(2)]));
    rights.current = job.view();
    let mut changed = moves();
    changed[0].to = Place::In(Folder(2), 99);
    let next = Event::Suggest(job.view(), change_in(2, &who), Work::Files(changed.clone()));
    let Some(Action::Ask(second)) = job.apply(next, &rights, &grants).pop() else {
        panic!("another list")
    };
    assert_eq!(second.work(), &Work::Files(changed));
    assert!(
        job.apply(Event::Yes(first, None), &rights, &grants)
            .is_empty(),
        "old yes"
    );
    assert!(
        matches!(
            &job.apply(Event::Yes(second, None), &rights, &grants)[..],
            [Action::Save(_, _)]
        ),
        "fresh yes"
    );
    let id = job.attempts()[2].id;
    apply(&mut job, Event::Saved(id));
    let first = visit(id, 0);
    rights.current = job.view();
    let go = job.apply(Event::Ready(first, Some(moves()[0].file)), &rights, &grants);
    assert!(matches!(&go[..], [Action::Send(_)]), "first allowed");
    files(&mut job, &who, Event::Observed(first, moved(1)));
    rights.current = job.view();
    rights.folders = &[];
    let blocked = job.apply(
        Event::Ready(visit(id, 1), Some(moves()[1].file)),
        &rights,
        &grants,
    );
    assert!(
        matches!(&blocked[..], [Action::Close, Action::Inspect(_)]),
        "recheck before each item"
    );
    assert_eq!(job.state(), State::Paused(Pause::Revoked));
}

#[test]
fn undo_compares_identity_and_version_and_never_overwrites_an_edit() {
    let mut job = job();
    let who = reader(ChatGpt);
    let original = run_list(&mut job, &who);
    let id = start(&mut job, &who, Some(original));
    files(&mut job, &who, Event::Saved(id));
    for (i, item) in items(&job).iter().enumerate() {
        let file = match i {
            1 => Some(File {
                version: 3,
                ..item.file
            }),
            2 => Some(File { id: 8, ..item.file }),
            3 => None,
            _ => Some(item.file),
        };
        let at = visit(id, i);
        let action = files(&mut job, &who, Event::Ready(at, file));
        if i == 0 || i == 4 {
            assert!(
                matches!(&action[..], [Action::Send(v)] if *v == at),
                "undo this item"
            );
            files(&mut job, &who, Event::Observed(at, moved(item.file.id)));
        } else {
            assert!(
                matches!(&action[..], [Action::Prepare(v)] if v.index == i+1),
                "no write"
            );
        }
    }
    assert_eq!(
        job.attempts()[1].endings,
        [Worked, NotSent, NotSent, NotSent, Worked]
    );
    let another = Event::Undo(job.view(), change_in(2, &who), job.attempts()[0].id);
    let Some(Action::Ask(card)) = files(&mut job, &who, another).pop() else {
        panic!("partial undo")
    };
    let Work::Files(list) = card.work() else {
        panic!("list")
    };
    assert_eq!(
        list.iter().map(|m| m.file.id).collect::<Vec<_>>(),
        [4, 3, 2],
        "last in, first out"
    );
}

#[test]
fn recover_before_replanning_and_never_retry_an_unknown_under_an_alias() {
    let mut job = job();
    let who = reader(ChatGpt);
    let id = start(&mut job, &who, None);
    let actions = files(&mut job, &who, Event::Recover(NOW));
    let [Action::Close, Action::Inspect(scan)] = &actions[..] else {
        panic!("inspect")
    };
    let old = job.view();
    files(&mut job, &who, Event::Correct(old, vec![Part(1), Part(2)]));
    assert_eq!(job.parts(), [Part(1), Part(2)]);
    let view = job.view();
    assert!(
        files(&mut job, &who, change(&who, view)).is_empty(),
        "still resolving"
    );
    let mut disk = vec![Finding::Result(Ending::NotSent); COUNT];
    disk[0] = moved(1);
    disk[1] = Finding::Locations {
        from: Some(2),
        to: Some(2),
    };
    disk[2] = Finding::Locations {
        from: None,
        to: None,
    };
    disk[3] = moved(99);
    let done = files(&mut job, &who, Event::Inspected(*scan, disk));
    assert!(
        matches!(&done[..], [Action::Record(v)] if *v == id),
        "settle"
    );
    assert_eq!(
        job.attempts()[0].endings,
        [Worked, Unknown, Unknown, Unknown, NotSent]
    );
    files(&mut job, &who, Event::Resume(view));
    assert_eq!(job.state(), State::Working);
    for i in 0..4 {
        let mut item = moves()[i];
        item.to = Place::In(Folder(2), 499);
        item.file.version += 1;
        let step = Step {
            value: Value::Words("another name"),
            ..change_in(2, &who)
        };
        let alias = Event::Suggest(job.view(), step, Work::Files(vec![item]));
        assert!(files(&mut job, &who, alias).is_empty(), "same effect");
    }
    let alias = propose(job.view(), DRAFT, 2);
    assert!(
        apply(&mut job, alias).is_empty(),
        "same effect via another tool"
    );
    let undo = Event::Undo(job.view(), change_in(2, &who), id);
    let Some(Action::Ask(card)) = files(&mut job, &who, undo).pop() else {
        panic!("known successes only")
    };
    assert!(
        matches!(card.work(), Work::Files(list) if list.len()==1 && list[0].file.id == 1),
        "one success"
    );
}

#[test]
fn an_unsent_item_moved_by_someone_else_is_not_ours_to_undo() {
    let who = reader(ChatGpt);
    for cut in [0, 1, 2, 4, 7] {
        let mut job = job();
        let id = start(&mut job, &who, None);
        prefix(&mut job, &who, id, cut, u32::MAX);
        let actions = files(&mut job, &who, Event::Stop);
        let [Action::Close, Action::Inspect(scan)] = &actions[..] else {
            panic!("check the disk")
        };
        let disk: Vec<_> = (1..=5).map(moved).collect();
        inspect(&mut job, &who, *scan, &disk, 0);
        let sent = (cut + 1) / 3;
        let ends = &job.attempts()[0].endings;
        assert_eq!(ends[..sent], vec![Worked; sent]);
        assert_eq!(ends[sent..], vec![NotSent; COUNT - sent]);
    }
}

#[test]
fn neither_a_failed_save_nor_an_unknown_write_can_be_revived() {
    let who = reader(ChatGpt);
    let mut job = job();
    let id = start(&mut job, &who, None);
    let first = Event::Ready(visit(id, 0), Some(moves()[0].file));
    assert!(files(&mut job, &who, first).is_empty(), "no save yet");
    files(&mut job, &who, Event::NotSaved(id));
    assert_eq!(job.state(), State::Paused(Pause::NotSaved));
    assert!(
        files(&mut job, &who, Event::Saved(id)).is_empty(),
        "late save"
    );
    assert_eq!(job.attempts()[0].endings, [NotSent; COUNT]);
    let paused = job.view();
    apply(&mut job, Event::Resume(paused));
    let attempt = complete(&mut job, DRAFT, 42, Unknown);
    assert_eq!(job.state(), State::Paused(Pause::Uncertain));
    let paused = job.view();
    apply(&mut job, Event::Resume(paused));
    let late = Event::Observed(visit(attempt, 0), Finding::Result(Worked));
    assert!(apply(&mut job, late).is_empty(), "no reclassification");
    let again = Event::Suggest(
        job.view(),
        step(DRAFT, Value::Words("different")),
        Work::One(42),
    );
    assert!(apply(&mut job, again).is_empty(), "no replay");
    assert_eq!(job.attempts()[1].endings, [Unknown]);
}

#[test]
fn a_card_lost_before_save_never_grants_a_replacement() {
    let who = reader(ChatGpt);
    let original = job().view();
    for event in [Event::Stop, Event::Recover(NOW), Event::Changed(original)] {
        let mut job = job();
        let Some(Action::Ask(old)) = files(&mut job, &who, change(&who, original)).pop() else {
            panic!("first card")
        };
        files(&mut job, &who, event);
        let current = job.view();
        files(&mut job, &who, Event::Correct(current, vec![Part(2)]));
        let next = job.view();
        let Some(Action::Ask(new)) = files(&mut job, &who, change(&who, next)).pop() else {
            panic!("fresh card")
        };
        assert!(
            files(&mut job, &who, Event::Yes(old, None)).is_empty(),
            "old yes"
        );
        let revoked = Rights {
            current: next,
            ..rights(&[])
        };
        job.apply(Event::Yes(new, None), &revoked, &[]);
        assert_eq!(job.state(), State::Paused(Pause::Revoked));
        assert!(job.attempts().is_empty(), "no save, no effects");
    }
}

#[test]
fn a_list_must_name_each_identity_once() {
    let who = reader(ChatGpt);
    let mut job = job();
    let item = moves()[0];
    for list in [
        vec![],
        vec![
            item,
            Move {
                to: Place::In(Folder(2), 100),
                ..item
            },
        ],
        vec![Move {
            to: item.from,
            ..item
        }],
    ] {
        let event = Event::Suggest(job.view(), change_in(2, &who), Work::Files(list));
        assert!(files(&mut job, &who, event).is_empty(), "not even a card");
    }
    assert_eq!(job.state(), State::Working);
    assert!(job.attempts().is_empty(), "no effects");
}

#[test]
fn a_successful_step_is_not_proof_of_the_whole_wish() {
    assert!(Errand::new(1, vec![]).is_none(), "no empty wishes");
    let mut job = Errand::new(1, vec![Part(1), Part(2)]).expect("two parts");
    let player = complete(&mut job, DRAFT, 1, Ending::Worked);
    let wrong_song = complete(&mut job, DRAFT, 2, Ending::DidNothing);
    let old = job.view();
    assert!(
        matches!(&apply(&mut job, Event::Finish(old))[..], [Action::Verify(v)] if *v == old),
        "ask for proof"
    );
    apply(&mut job, Event::Changed(old));
    let view = job.view();
    apply(&mut job, Event::Finish(view));
    let stale = Event::Verified(old, vec![(Part(1), player), (Part(2), player)]);
    assert!(apply(&mut job, stale).is_empty(), "old confirmation");
    let partial = Event::Verified(
        view,
        vec![
            (Part(1), player),
            (Part(2), wrong_song),
            (
                Part(2),
                View {
                    errand: 9,
                    ..player
                },
            ),
        ],
    );
    assert!(
        matches!(&apply(&mut job, partial)[..], [Action::Missing(parts)] if parts == &[Part(2)]),
        "missing song"
    );
    assert_eq!(job.state(), State::Working);
    let track = complete(&mut job, DRAW, 3, Ending::Worked);
    let view = job.view();
    apply(&mut job, Event::Finish(view));
    apply(
        &mut job,
        Event::Verified(view, vec![(Part(1), player), (Part(2), track)]),
    );
    assert_eq!(job.state(), State::Done(Finish::Verified));
}

#[test]
fn the_four_stopping_rules_are_independent() {
    let mut job = job();
    for i in 0..20 {
        assert_eq!(job.state(), State::Working);
        complete(&mut job, DRAW, i, Ending::Worked);
    }
    for reason in [
        Pause::StepLimit,
        Pause::RepeatedAnswer,
        Pause::NoChange,
        Pause::FailedRead,
    ] {
        match reason {
            Pause::RepeatedAnswer => {
                complete(&mut job, DRAFT, 1, Ending::Worked);
                let view = job.view();
                apply(&mut job, Event::Changed(view));
                complete(&mut job, DRAFT, 1, Ending::DidNothing);
                let repeat = propose(job.view(), DRAFT, 1);
                assert!(
                    matches!(&apply(&mut job, repeat)[..], [Action::Close]),
                    "no second send"
                );
            }
            Pause::NoChange => {
                for id in 1..=3 {
                    complete(&mut job, DRAFT, id, Ending::DidNothing);
                }
            }
            Pause::FailedRead => {
                for key in [4, 4, 3, 4] {
                    complete(&mut job, DRAW, key, Ending::DidNothing);
                }
            }
            _ => {}
        }
        assert_eq!(job.state(), State::Paused(reason));
        let old = job.view();
        assert!(
            apply(&mut job, propose(old, DRAFT, 21)).is_empty(),
            "no 21st"
        );
        apply(&mut job, Event::Resume(old));
        assert_eq!(job.state(), State::Working);
        assert_ne!(job.view(), old);
    }
}

#[test]
fn only_a_change_that_worked_resets_a_stall() {
    let mut job = job();
    for key in 1..=6 {
        complete(&mut job, DRAW, key, Worked);
        assert_eq!(job.state(), State::Working);
        let result = if key == 3 { Worked } else { Ending::DidNothing };
        complete(&mut job, DRAFT, key, result);
    }
    assert_eq!(job.state(), State::Paused(Pause::NoChange));
}

#[test]
fn only_the_person_can_reopen_and_a_denied_card_does_not_come_back() {
    let mut job = job();
    let who = reader(ChatGpt);
    let view = job.view();
    for wrong in [
        Event::Resume(view),
        Event::Dismiss(view),
        Event::Saved(view),
        Event::Verified(view, vec![]),
    ] {
        assert!(apply(&mut job, wrong).is_empty(), "wrong event");
        assert_eq!(job.state(), State::Working);
    }
    apply(&mut job, Event::Ask(view));
    assert_eq!(job.state(), State::NeedsYou(Need::Clarification));
    for wrong in [
        Event::Unable(view),
        Event::Finish(view),
        Event::Resume(view),
        propose(view, DRAFT, 8),
    ] {
        assert!(apply(&mut job, wrong).is_empty(), "person must answer");
        assert_eq!(job.state(), State::NeedsYou(Need::Clarification));
    }
    apply(&mut job, Event::Correct(view, vec![Part(1)]));
    let view = job.view();
    apply(&mut job, Event::Unable(view));
    assert_eq!(job.state(), State::Done(Finish::Unable));
    for wrong in [
        Event::Stop,
        Event::Offline,
        Event::Resume(view),
        Event::Ask(view),
        propose(view, DRAFT, 1),
    ] {
        assert!(apply(&mut job, wrong).is_empty(), "done stays done");
        assert_eq!(job.state(), State::Done(Finish::Unable));
    }
    apply(&mut job, Event::Correct(view, vec![Part(2)]));
    apply(&mut job, Event::Offline);
    assert_eq!(job.state(), State::Paused(Pause::Offline));
    let paused = job.view();
    apply(&mut job, Event::Dismiss(paused));
    assert_eq!(job.state(), State::Done(Finish::Dismissed));
    apply(&mut job, Event::Correct(paused, vec![Part(3)]));
    let next = job.view();
    let Some(Action::Ask(card)) = files(&mut job, &who, change(&who, next)).pop() else {
        panic!("card")
    };
    apply(&mut job, Event::Dismiss(next));
    assert!(
        files(&mut job, &who, Event::Yes(card, None)).is_empty(),
        "dismissed"
    );
    assert_eq!(job.state(), State::Done(Finish::Dismissed));
    assert!(job.attempts().is_empty(), "never reached the store");
}

fn set(job: &mut Errand, seconds: u64) -> View {
    let view = job.view();
    let actions = apply(job, Event::Timer(view, NOW, seconds));
    assert!(
        matches!(actions.last(), Some(Action::Save(v, step)) if *v == view && step.offer == TIMER
        && matches!(step.value, Value::Number(n, "seconds") if n == seconds)),
        "save deadline"
    );
    view
}

#[test]
fn losing_a_connection_never_stops_a_countdown() {
    for saving in [false, true] {
        let mut job = job();
        let eight = set(&mut job, 480);
        if !saving {
            apply(&mut job, Event::Saved(eight));
        }
        assert!(apply(&mut job, Event::Offline).is_empty(), "local only");
        if saving {
            apply(&mut job, Event::Saved(eight));
        }
        assert_eq!(job.state(), State::Working);
        let due = At { ticks: 580, ..NOW };
        let alert = apply(&mut job, Event::Tick(eight, due));
        assert!(
            matches!(&alert[..], [Action::Ring(v, 0)] if *v == eight),
            "eight minutes"
        );
    }
}

#[test]
fn a_failed_replacement_keeps_the_last_saved_timer_live_and_after_restart() {
    for restart in [false, true] {
        let mut job = job();
        let six = set(&mut job, 360);
        apply(&mut job, Event::Saved(six));
        let eight = set(&mut job, 480);
        assert!(
            apply(&mut job, Event::Offline).is_empty(),
            "local replacement"
        );
        let failure = apply(&mut job, Event::NotSaved(eight));
        assert_eq!(job.state(), State::Working, "six still running");
        assert_eq!(job.attempts()[1].endings, [NotSent]);
        assert!(
            matches!(&failure[..], [Action::Record(id), Action::TimerNotSaved(failed)]
            if *id == eight && *failed == eight),
            "report eight without closing six"
        );
        assert_eq!(
            job.countdown(),
            Some((
                six,
                At {
                    wall: 1360,
                    ticks: 460,
                    ..NOW
                }
            ))
        );
        assert!(apply(&mut job, Event::Saved(eight)).is_empty(), "late save");
        let due = At { ticks: 460, ..NOW };
        let event = if restart {
            Event::Recover(due)
        } else {
            Event::Tick(six, due)
        };
        let actions = apply(&mut job, event);
        assert!(
            matches!(&actions[..], [Action::Ring(v, 0)] if *v == six),
            "original deadline"
        );
        assert!(
            apply(&mut job, Event::Tick(eight, At { ticks: 580, ..NOW })).is_empty(),
            "not eight"
        );
    }
}

#[test]
fn stop_or_a_successful_correction_retires_the_last_saved_timer() {
    let late = At { ticks: 700, ..NOW };
    for stop in [false, true] {
        let mut job = job();
        let six = set(&mut job, 360);
        apply(&mut job, Event::Saved(six));
        let eight = set(&mut job, 480);
        let nine = set(&mut job, 540);
        assert!(
            apply(&mut job, Event::Saved(eight)).is_empty(),
            "superseded"
        );
        if stop {
            apply(&mut job, Event::Stop);
            assert!(apply(&mut job, Event::NotSaved(nine)).is_empty(), "stopped");
            assert!(job.countdown().is_none(), "neither timer remains");
            assert!(
                apply(&mut job, Event::Recover(late)).is_empty(),
                "no restart"
            );
        } else {
            apply(&mut job, Event::Saved(nine));
            assert!(
                apply(&mut job, Event::NotSaved(nine)).is_empty(),
                "committed"
            );
            let actions = apply(&mut job, Event::Recover(late));
            assert!(
                matches!(&actions[..], [Action::Ring(v, 60)] if *v == nine),
                "nine once"
            );
        }
        assert!(
            apply(&mut job, Event::Tick(six, late)).is_empty(),
            "not six"
        );
    }
}

#[test]
fn a_recovered_timer_before_its_deadline_waits_for_the_rescheduled_tick() {
    let mut job = job();
    let six = set(&mut job, 360);
    apply(&mut job, Event::Saved(six));
    assert!(
        apply(&mut job, Event::Recover(At { ticks: 459, ..NOW })).is_empty(),
        "not due"
    );
    assert_eq!(
        job.countdown(),
        Some((
            six,
            At {
                wall: 1360,
                ticks: 460,
                ..NOW
            }
        ))
    );
    let actions = apply(&mut job, Event::Tick(six, At { ticks: 460, ..NOW }));
    assert!(
        matches!(&actions[..], [Action::Ring(v, 0)] if *v == six),
        "on time"
    );
}

#[test]
fn one_eight_minute_timer_before_or_after_save_despite_restarts_and_clock_changes() {
    let early = At {
        wall: 999_999,
        ticks: 579,
        ..NOW
    };
    let due = At {
        wall: 1,
        ticks: 580,
        ..NOW
    };
    let reboot = At {
        boot: 2,
        wall: 1_485,
        ticks: 2,
    };
    for running in [false, true] {
        for wake in [due, reboot] {
            for crashes in 0..32 {
                let mut job = job();
                let six = set(&mut job, 360);
                if running {
                    apply(&mut job, Event::Saved(six));
                }
                if crashes & 1 != 0 {
                    apply(&mut job, Event::Recover(NOW));
                }
                let eight = set(&mut job, 480);
                assert_eq!(six.errand, eight.errand);
                assert_eq!(
                    job.attempts().last().expect("timer").work,
                    Work::Timer(At {
                        wall: 1480,
                        ticks: 580,
                        ..NOW
                    })
                );
                let mut rings = Vec::new();
                let mut deliver = |event| {
                    for action in apply(&mut job, event) {
                        match action {
                            Action::Ring(id, late) => rings.push((id, late)),
                            Action::Record(id) => assert_eq!(id, eight),
                            _ => panic!("no second timer or call"),
                        }
                    }
                };
                deliver(Event::Saved(six));
                deliver(Event::Tick(six, due));
                deliver(Event::Tick(eight, due));
                if crashes & 2 != 0 {
                    deliver(Event::Recover(early));
                }
                deliver(Event::Saved(eight));
                deliver(Event::Tick(eight, early));
                if crashes & 4 != 0 {
                    deliver(Event::Recover(wake));
                }
                deliver(Event::Tick(eight, wake));
                if crashes & 8 != 0 {
                    deliver(Event::Recover(NOW));
                }
                deliver(Event::Tick(eight, wake));
                if crashes & 16 != 0 {
                    deliver(Event::Recover(wake));
                }
                assert_eq!(rings, [(eight, if wake == due { 0 } else { 5 })]);
                assert_eq!(job.state(), State::Done(Finish::Verified));
            }
        }
    }
}

#[test]
fn an_unsaved_invalid_or_stopped_timer_cannot_ring() {
    for seconds in [0, u64::MAX] {
        let mut job = job();
        let view = job.view();
        assert!(
            apply(&mut job, Event::Timer(view, NOW, seconds)).is_empty(),
            "bad span"
        );
        assert!(job.attempts().is_empty(), "no write");
    }
    let late = At { ticks: 900, ..NOW };
    for phase in 0..3 {
        let mut job = job();
        let id = set(&mut job, 360);
        if phase == 2 {
            apply(&mut job, Event::Saved(id));
        }
        let event = if phase == 0 {
            Event::NotSaved(id)
        } else {
            Event::Stop
        };
        apply(&mut job, event);
        for late in [
            Event::Saved(id),
            Event::Tick(id, late),
            Event::Recover(late),
        ] {
            assert!(apply(&mut job, late).is_empty(), "closed");
        }
        assert_eq!(
            job.state(),
            State::Paused(if phase == 0 {
                Pause::NotSaved
            } else {
                Pause::Stopped
            })
        );
    }
}
