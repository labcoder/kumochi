use super::*;

const OFF_ASKABLE: Seen = Seen {
    access: Access::Off,
    offer: Offer::Prompt,
};
const OFF: Seen = Seen {
    access: Access::Off,
    offer: Offer::Settings,
};
const ON: Seen = Seen {
    access: Access::On,
    offer: Offer::Settings,
};
const LIMITED: Seen = Seen {
    access: Access::Limited,
    offer: Offer::Settings,
};
const ALL: &[Grant] = &[
    Grant::Microphone,
    Grant::Keys,
    Grant::Screen,
    Grant::Control,
];

fn state(grants: &Grants, grant: Grant) -> RowState {
    grants.row(grant).expect("a row")
}

fn revision(grants: &Grants, grant: Grant) -> u64 {
    state(grants, grant).revision
}

/// The one read a refresh of `grant`'s row alone asks for.
fn refresh_one(grants: &mut Grants, grant: Grant) -> ReadId {
    match grants.refresh(&[grant]).as_slice() {
        [Effect::Read(read, id)] if *read == grant => *id,
        effects => panic!("one read of {grant:?}, got {effects:?}"),
    }
}

/// A machine whose only row, `grant`, was read once as `seen`.
fn read_as(grant: Grant, seen: Seen) -> Grants {
    let mut grants = Grants::new(&[grant]);
    let read = refresh_one(&mut grants, grant);
    assert_eq!(grants.read(grant, read, Some(seen), Page::Current), []);
    grants
}

/// A press on `grant`'s row as drawn now: exactly its check read, and the ticket the row shows.
fn press(grants: &mut Grants, grant: Grant, how: How) -> (AttemptId, ReadId) {
    let read = match grants.press(grant, revision(grants, grant), how).as_slice() {
        [Effect::Read(read, id)] if *read == grant => *id,
        effects => panic!("only the check read of {grant:?}, got {effects:?}"),
    };
    match state(grants, grant).open {
        Some((id, Open::Checking)) => (id, read),
        open => panic!("the row shows its check, got {open:?}"),
    }
}

/// A press whose check lands as `seen` and sends exactly `Ask(id, grant, sent)`.
fn launch(grants: &mut Grants, grant: Grant, how: How, seen: Seen, sent: How) -> AttemptId {
    let (id, read) = press(grants, grant, how);
    assert_eq!(
        grants.read(grant, read, Some(seen), Page::Current),
        [Effect::Ask(id, grant, sent)]
    );
    id
}

/// Keys with System Settings opened at the list pane by Open Settings.
fn following() -> (Grants, AttemptId) {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let id = launch(
        &mut grants,
        Grant::Keys,
        How::Settings,
        OFF_ASKABLE,
        How::Settings,
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::List))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, Grant::Keys, Guide::List)))
        ]
    );
    (grants, id)
}

/// The microphone, unanswered, with its own question up.
fn questioned() -> (Grants, AttemptId) {
    let mut grants = read_as(Grant::Microphone, OFF_ASKABLE);
    let id = launch(
        &mut grants,
        Grant::Microphone,
        How::Main,
        OFF_ASKABLE,
        How::Main,
    );
    assert_eq!(grants.asked(id, Ok(Route::Prompt)), []);
    assert_eq!(
        state(&grants, Grant::Microphone).open,
        Some((id, Open::Question))
    );
    (grants, id)
}

#[test]
fn rows_are_the_usable_grants_once_each_and_start_unread() {
    let mut grants = Grants::new(&[Grant::Keys, Grant::Screen, Grant::Keys]);
    assert_eq!(
        grants.row(Grant::Keys),
        Some(RowState {
            seen: Seen {
                access: Access::Unknown,
                offer: Offer::Settings
            },
            failed: false,
            witness: Witness::None,
            unopened: false,
            prompt: false,
            open: None,
            revision: 0,
        })
    );
    assert_eq!(grants.row(Grant::Microphone), None);
    let reads = grants.refresh(ALL);
    assert_eq!(reads.len(), 2, "one read per row: {reads:?}");
}

/// A link to System Settings that didn't open is remembered, so the row can show its path and
/// Ask macOS instead, until an ask leads somewhere or the row reads granted. Ask macOS instead
/// from that idle row asks after its own check. Mutations: forget it at the next off read;
/// keep it once System Settings opened; refuse the idle row's request.
#[test]
fn a_link_that_did_not_open_is_remembered_until_an_ask_leads_somewhere() {
    let unopened = || {
        let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
        let id = launch(&mut grants, Grant::Keys, How::Main, OFF_ASKABLE, How::Main);
        assert_eq!(
            grants.asked(id, Err(Refused::Unopened)),
            [Effect::Release(id, End::Refused(Refused::Unopened))]
        );
        let row = state(&grants, Grant::Keys);
        assert!(row.unopened && row.prompt && row.open.is_none());
        grants
    };

    let mut grants = unopened();
    let read = refresh_one(&mut grants, Grant::Keys);
    grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current);
    assert!(
        state(&grants, Grant::Keys).unopened,
        "still off, still unopened"
    );
    let id = launch(
        &mut grants,
        Grant::Keys,
        How::Request,
        OFF_ASKABLE,
        How::Request,
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Handed)),
        [Effect::Release(id, End::Handed)]
    );
    let row = state(&grants, Grant::Keys);
    assert!(!row.unopened && !row.prompt);

    let mut grants = unopened();
    let id = launch(
        &mut grants,
        Grant::Keys,
        How::Settings,
        OFF_ASKABLE,
        How::Settings,
    );
    grants.asked(id, Ok(Route::Settings(Guide::List)));
    assert!(!state(&grants, Grant::Keys).unopened, "the link opened");

    let mut grants = unopened();
    let read = refresh_one(&mut grants, Grant::Keys);
    grants.read(Grant::Keys, read, Some(ON), Page::Current);
    assert!(!state(&grants, Grant::Keys).unopened, "granted");
}

/// A page reads the rows it draws, and never starts the read of a row drawn elsewhere.
/// Mutation: read every row on any page's refresh.
#[test]
fn a_refresh_reads_only_the_rows_its_page_draws() {
    let mut grants = Grants::new(&[Grant::Keys, Grant::Control]);
    let keys = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(state(&grants, Grant::Control).seen.access, Access::Unknown);
    assert_eq!(
        grants.read(Grant::Keys, keys, Some(OFF), Page::Current),
        [],
        "nothing waits on the other row"
    );
    assert_eq!(grants.refresh(&[Grant::Microphone]), [], "no such row");
    assert!(matches!(
        grants.refresh(&[Grant::Control, Grant::Keys])[..],
        [
            Effect::Read(Grant::Keys, _),
            Effect::Read(Grant::Control, _)
        ]
    ));
}

/// Mutation: let a refresh ask, or answer it without a read.
#[test]
fn a_refresh_only_reads_and_never_asks() {
    let mut grants = Grants::new(&[Grant::Keys, Grant::Screen]);
    let effects = grants.refresh(ALL);
    let read = |grant| {
        effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Read(read, id) if *read == grant => Some(*id),
                _ => None,
            })
            .expect("a read of each row")
    };
    assert_eq!(effects.len(), 2, "{effects:?}");
    let (keys, screen) = (read(Grant::Keys), read(Grant::Screen));
    assert_eq!(
        grants.read(Grant::Keys, keys, Some(OFF_ASKABLE), Page::Current),
        []
    );
    assert_eq!(
        grants.read(Grant::Screen, screen, Some(OFF), Page::Current),
        []
    );
    let row = state(&grants, Grant::Keys);
    assert_eq!((row.seen, row.prompt, row.open), (OFF_ASKABLE, true, None));
}

/// Mutation: start a read for every want, or forget the want made meanwhile.
#[test]
fn wants_made_while_a_read_is_out_collapse_into_one_more_read() {
    let mut grants = Grants::new(&[Grant::Keys]);
    let first = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(grants.refresh(ALL), []);
    assert_eq!(grants.refresh(ALL), []);
    let effects = grants.read(Grant::Keys, first, Some(OFF), Page::Current);
    let [Effect::Read(Grant::Keys, second)] = effects.as_slice() else {
        panic!("one more read, got {effects:?}");
    };
    assert_ne!(*second, first);
    assert_eq!(
        grants.read(Grant::Keys, *second, Some(OFF), Page::Current),
        []
    );
}

/// Mutation: accept any read for the grant, or keep the read from before the press.
#[test]
fn a_press_retires_the_read_before_it_so_a_late_answer_is_dropped() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let stale = refresh_one(&mut grants, Grant::Keys);
    let (id, check) = press(&mut grants, Grant::Keys, How::Main);
    let before = grants.row(Grant::Keys);
    assert_eq!(grants.read(Grant::Keys, stale, Some(ON), Page::Current), []);
    assert_eq!(
        grants.row(Grant::Keys),
        before,
        "the stale on changed nothing"
    );
    assert_eq!(
        grants.read(Grant::Keys, check, Some(OFF_ASKABLE), Page::Current),
        [Effect::Ask(id, Grant::Keys, How::Main)]
    );
}

/// Mutation: drop the revision check.
#[test]
fn a_press_from_an_older_drawing_of_the_row_is_dropped() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let drawn = revision(&grants, Grant::Keys);
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(grants.read(Grant::Keys, read, Some(OFF), Page::Current), []);
    assert_eq!(grants.press(Grant::Keys, drawn, How::Main), []);
    assert_eq!(state(&grants, Grant::Keys).open, None);
}

/// One attempt serves every row, and the newest press wins it: a press on another row ends the
/// open attempt as its Not now does, in any phase, and starts its own, and what the ended one
/// still reports changes nothing. On the open attempt's own row a second main press is dropped.
/// Mutations: drop a press on another row; keep two attempts open; let the ended attempt's late
/// report move the new one; take a second main press.
#[test]
fn a_press_on_another_row_takes_the_one_attempt() {
    let (keys, other) = (Grant::Keys, Grant::Microphone);
    for phase in ["checking", "launching", "question", "settings"] {
        let mut grants = Grants::new(&[keys, other]);
        for effect in grants.refresh(ALL) {
            let Effect::Read(grant, read) = effect else {
                panic!("only reads, got {effect:?}");
            };
            grants.read(grant, read, Some(OFF_ASKABLE), Page::Current);
        }
        let (old, check) = press(&mut grants, keys, How::Main);
        if phase != "checking" {
            assert_eq!(
                grants.read(keys, check, Some(OFF_ASKABLE), Page::Current),
                [Effect::Ask(old, keys, How::Main)]
            );
        }
        match phase {
            "question" => drop(grants.asked(old, Ok(Route::Prompt))),
            "settings" => drop(grants.asked(old, Ok(Route::Settings(Guide::List)))),
            _ => {}
        }
        assert_eq!(
            grants.press(keys, revision(&grants, keys), How::Main),
            [],
            "{phase}: a second main press on its own row"
        );

        let effects = grants.press(other, revision(&grants, other), How::Main);
        let [ended @ .., Effect::Read(Grant::Microphone, read)] = &effects[..] else {
            panic!("{phase}: the new check's read comes last, got {effects:?}");
        };
        let helper = (phase == "settings").then_some(Effect::Helper(None));
        let not_now: Vec<Effect> = helper
            .into_iter()
            .chain([Effect::Release(old, End::NotNow)])
            .collect();
        assert_eq!(ended, &not_now[..], "{phase}");
        let (new, _) = state(&grants, other).open.expect("the new attempt");
        assert_eq!(grants.open(), Some(new), "{phase}: still one attempt");
        assert_eq!(state(&grants, keys).open, None, "{phase}");

        assert_eq!(
            grants.read(keys, check, Some(ON), Page::Current),
            [],
            "{phase}: the old check"
        );
        assert_eq!(
            grants.asked(old, Ok(Route::Settings(Guide::List))),
            [],
            "{phase}: the old report"
        );
        assert_eq!(grants.answered(old, Access::On), [], "{phase}");
        assert_eq!(grants.end(old, End::Gone), [], "{phase}");
        assert_eq!(
            state(&grants, other).open,
            Some((new, Open::Checking)),
            "{phase}"
        );
        assert_eq!(
            grants.read(other, *read, Some(OFF_ASKABLE), Page::Current),
            [Effect::Ask(new, other, How::Main)],
            "{phase}: and the new press asks"
        );
    }
}

/// Mutation: ask when the check says on.
#[test]
fn a_check_that_finds_it_on_ends_allowed_without_asking() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let (id, read) = press(&mut grants, Grant::Keys, How::Main);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(ON), Page::Current),
        [Effect::Release(id, End::Allowed), Effect::Say(Grant::Keys)]
    );
    let row = state(&grants, Grant::Keys);
    assert_eq!((row.seen, row.open), (ON, None));
}

/// Nothing is out while the check reads. Mutation: take a report before the ask.
#[test]
fn a_report_before_the_ask_does_nothing() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let (id, read) = press(&mut grants, Grant::Keys, How::Main);
    let row = grants.row(Grant::Keys);
    assert_eq!(grants.asked(id, Err(Refused::Inactive)), []);
    assert_eq!(grants.row(Grant::Keys), row);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current),
        [Effect::Ask(id, Grant::Keys, How::Main)]
    );
}

/// Mutation: ask without the pump's admission when the check lands.
#[test]
fn a_page_or_session_gone_by_the_check_ends_invalid_without_asking() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let (id, read) = press(&mut grants, Grant::Keys, How::Main);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Stale),
        [Effect::Release(id, End::Invalid)]
    );
    let row = state(&grants, Grant::Keys);
    assert_eq!((row.prompt, row.open), (true, None));
}

/// Not now is in the row from the press on, and its ticket ends that attempt alone. Mutations:
/// hide the ticket until the ask, or let the cancelled check ask or change the row.
#[test]
fn not_now_while_checking_ends_by_the_rows_ticket_and_the_check_dies_with_it() {
    let mut grants = Grants::new(&[Grant::Keys, Grant::Microphone]);
    for effect in grants.refresh(ALL) {
        let Effect::Read(grant, read) = effect else {
            panic!("only reads, got {effect:?}");
        };
        grants.read(grant, read, Some(OFF_ASKABLE), Page::Current);
    }
    let (id, check) = press(&mut grants, Grant::Keys, How::Main);
    assert_eq!(
        grants.end(id, End::NotNow),
        [Effect::Release(id, End::NotNow)]
    );
    let (mic, _) = press(&mut grants, Grant::Microphone, How::Main);
    assert_ne!(mic, id);
    let keys = grants.row(Grant::Keys);
    assert_eq!(grants.read(Grant::Keys, check, Some(ON), Page::Current), []);
    assert_eq!(grants.row(Grant::Keys), keys);
    assert_eq!(
        state(&grants, Grant::Microphone).open,
        Some((mic, Open::Checking))
    );
}

/// Mutation: let a failed read overwrite the last one, or not ask after it.
#[test]
fn a_failed_read_keeps_the_last_truth_and_a_failed_check_still_asks() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let (id, read) = press(&mut grants, Grant::Keys, How::Main);
    assert_eq!(
        grants.read(Grant::Keys, read, None, Page::Current),
        [Effect::Ask(id, Grant::Keys, How::Main)]
    );
    let row = state(&grants, Grant::Keys);
    assert_eq!((row.seen, row.failed), (OFF_ASKABLE, true));
    assert_eq!(
        grants.asked(id, Ok(Route::Handed)),
        [Effect::Release(id, End::Handed)]
    );
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(grants.read(Grant::Keys, read, Some(OFF), Page::Current), []);
    let row = state(&grants, Grant::Keys);
    assert_eq!((row.seen, row.failed), (OFF, false));
}

/// The keys' alert reports nothing back. Mutations: keep the attempt open after Handed, let a
/// refresh reset the prompt budget, or let a later main press prompt again.
#[test]
fn a_handed_request_ends_the_attempt_and_spends_the_prompt_for_the_launch() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let id = launch(&mut grants, Grant::Keys, How::Main, OFF_ASKABLE, How::Main);
    assert_eq!(
        grants.asked(id, Ok(Route::Handed)),
        [Effect::Release(id, End::Handed)]
    );
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current),
        []
    );
    let row = state(&grants, Grant::Keys);
    assert_eq!((row.seen, row.prompt, row.open), (OFF_ASKABLE, false, None));
    assert_eq!(
        grants.press(Grant::Keys, row.revision, How::Request),
        [],
        "macOS isn't asked twice in a launch"
    );
    let id = launch(
        &mut grants,
        Grant::Keys,
        How::Main,
        OFF_ASKABLE,
        How::Settings,
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::List))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, Grant::Keys, Guide::List)))
        ]
    );
    assert!(
        !state(&grants, Grant::Keys).prompt,
        "a link never gives back a used prompt"
    );
}

/// The prompt went out, then Not now beat the launch's report. Mutations: spend the prompt only on
/// the report, or let a dead report give it back.
#[test]
fn a_prompt_sent_before_not_now_stays_spent() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let id = launch(&mut grants, Grant::Keys, How::Main, OFF_ASKABLE, How::Main);
    assert_eq!(
        grants.end(id, End::NotNow),
        [Effect::Release(id, End::NotNow)]
    );
    assert_eq!(grants.asked(id, Ok(Route::Settings(Guide::List))), []);
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current),
        []
    );
    assert!(!state(&grants, Grant::Keys).prompt);
    launch(
        &mut grants,
        Grant::Keys,
        How::Main,
        OFF_ASKABLE,
        How::Settings,
    );
}

/// Mutation: spend the prompt only on the launch's report.
#[test]
fn an_on_read_before_the_launch_report_keeps_the_prompt_spent() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let id = launch(&mut grants, Grant::Keys, How::Main, OFF_ASKABLE, How::Main);
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(ON), Page::Current),
        [Effect::Release(id, End::Allowed), Effect::Say(Grant::Keys)]
    );
    assert_eq!(grants.asked(id, Ok(Route::Handed)), []);
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current),
        []
    );
    assert!(!state(&grants, Grant::Keys).prompt);
}

/// A main press the backend turned into the System Settings link prompted nobody. Mutation: keep
/// the reservation after a live Settings report.
#[test]
fn a_settings_route_gives_the_reserved_prompt_back_for_ask_macos_instead() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let id = launch(&mut grants, Grant::Keys, How::Main, OFF_ASKABLE, How::Main);
    assert!(
        !state(&grants, Grant::Keys).prompt,
        "reserved as it went out"
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::List))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, Grant::Keys, Guide::List)))
        ]
    );
    assert!(state(&grants, Grant::Keys).prompt);
    assert_eq!(
        grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Request),
        [Effect::Ask(id, Grant::Keys, How::Request)]
    );
}

/// Mutations: keep waiting after a no, or open System Settings on its own.
#[test]
fn a_microphone_no_ends_the_attempt_off_with_nothing_opened() {
    let (mut grants, id) = questioned();
    assert_eq!(
        grants.answered(id, Access::Off),
        [Effect::Release(id, End::Answered)]
    );
    let row = state(&grants, Grant::Microphone);
    assert_eq!((row.seen, row.prompt, row.open), (OFF, false, None));
}

/// Mutation: accept the dialog's answer only after the launch reports.
#[test]
fn an_answer_before_the_launch_reports_is_accepted_and_the_late_report_dropped() {
    let mut grants = read_as(Grant::Microphone, OFF_ASKABLE);
    let id = launch(
        &mut grants,
        Grant::Microphone,
        How::Main,
        OFF_ASKABLE,
        How::Main,
    );
    assert_eq!(
        grants.answered(id, Access::On),
        [
            Effect::Release(id, End::Allowed),
            Effect::Say(Grant::Microphone)
        ]
    );
    let after = grants.row(Grant::Microphone);
    assert_eq!(grants.asked(id, Ok(Route::Prompt)), []);
    assert_eq!(grants.row(Grant::Microphone), after);
}

/// Mutation: let a read from before the dialog overwrite its answer.
#[test]
fn the_dialogs_answer_retires_the_read_in_flight() {
    let (mut grants, id) = questioned();
    let before = refresh_one(&mut grants, Grant::Microphone);
    assert_eq!(
        grants.answered(id, Access::On),
        [
            Effect::Release(id, End::Allowed),
            Effect::Say(Grant::Microphone)
        ]
    );
    assert_eq!(
        grants.read(Grant::Microphone, before, Some(OFF), Page::Current),
        []
    );
    assert_eq!(state(&grants, Grant::Microphone).seen, ON);
}

/// A no to Ask macOS instead keeps System Settings open. Mutation: let a read from before the no
/// overwrite it while the handoff stays.
#[test]
fn a_no_during_a_handoff_retires_the_read_in_flight() {
    let mut grants = read_as(Grant::Microphone, OFF_ASKABLE);
    let id = launch(
        &mut grants,
        Grant::Microphone,
        How::Settings,
        OFF_ASKABLE,
        How::Settings,
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::Switch))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, Grant::Microphone, Guide::Switch)))
        ]
    );
    assert_eq!(
        grants.press(
            Grant::Microphone,
            revision(&grants, Grant::Microphone),
            How::Request
        ),
        [Effect::Ask(id, Grant::Microphone, How::Request)]
    );
    let before = refresh_one(&mut grants, Grant::Microphone);
    assert_eq!(grants.answered(id, Access::Off), []);
    let row = grants.row(Grant::Microphone);
    assert_eq!(
        grants.read(Grant::Microphone, before, Some(OFF_ASKABLE), Page::Current),
        []
    );
    assert_eq!(grants.row(Grant::Microphone), row);
    assert_eq!(
        state(&grants, Grant::Microphone).open,
        Some((id, Open::Settings(Guide::Switch)))
    );
}

/// Mutation: end the handoff on a read that says off, or on a drop.
#[test]
fn a_handoff_ends_only_on_a_read_that_says_on() {
    let (mut grants, id) = following();
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(grants.read(Grant::Keys, read, Some(OFF), Page::Current), []);
    let dropped = grants.dropped(id);
    let [Effect::Read(Grant::Keys, read)] = dropped.as_slice() else {
        panic!("a drop reads");
    };
    let read = *read;
    assert_eq!(
        state(&grants, Grant::Keys).open,
        Some((id, Open::Settings(Guide::List)))
    );
    assert_eq!(
        grants.read(Grant::Keys, read, Some(ON), Page::Current),
        [
            Effect::Helper(None),
            Effect::Release(id, End::Allowed),
            Effect::Say(Grant::Keys)
        ]
    );
}

/// Mutation: pass the backend's guide through.
#[test]
fn the_microphone_is_never_guided_to_the_list() {
    let mut grants = read_as(Grant::Microphone, OFF);
    let id = launch(
        &mut grants,
        Grant::Microphone,
        How::Main,
        OFF,
        How::Settings,
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::List))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, Grant::Microphone, Guide::Switch)))
        ]
    );
}

/// Mutations: refuse Show or Ask macOS instead during a handoff, end the handoff on the second
/// ask's report, or let it ask twice.
#[test]
fn a_handoff_takes_show_and_one_ask_macos_instead_and_stays_open() {
    let (mut grants, id) = following();
    assert_eq!(
        grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Settings),
        [Effect::Show(id)]
    );
    assert_eq!(
        grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Request),
        [Effect::Ask(id, Grant::Keys, How::Request)]
    );
    assert!(!state(&grants, Grant::Keys).prompt);
    assert_eq!(grants.asked(id, Ok(Route::Handed)), []);
    assert_eq!(
        grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Request),
        []
    );
    assert_eq!(
        state(&grants, Grant::Keys).open,
        Some((id, Open::Settings(Guide::List)))
    );
}

/// Ask macOS instead from an open handoff asked nothing. Mutations: refund only before the
/// handoff, or refund a report with no ask out.
#[test]
fn a_handoffs_ask_macos_instead_refused_unasked_gives_the_prompt_back() {
    for refused in [Refused::Unopened, Refused::Unprepared, Refused::Inactive] {
        let (mut grants, id) = following();
        for _ in 0..2 {
            assert_eq!(
                grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Request),
                [Effect::Ask(id, Grant::Keys, How::Request)]
            );
            assert!(!state(&grants, Grant::Keys).prompt, "{refused:?}");
            assert_eq!(grants.asked(id, Err(refused)), [], "{refused:?}");
            assert!(state(&grants, Grant::Keys).prompt, "{refused:?}");
        }
        assert_eq!(
            grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Request),
            [Effect::Ask(id, Grant::Keys, How::Request)]
        );
        assert_eq!(grants.asked(id, Ok(Route::Handed)), []);
        assert_eq!(grants.asked(id, Err(refused)), [], "no ask is out");
        let row = state(&grants, Grant::Keys);
        assert_eq!(
            (row.prompt, row.open),
            (false, Some((id, Open::Settings(Guide::List)))),
            "{refused:?}"
        );
    }
}

/// A report with no ask out in an open handoff is stray. Mutation: let it spend the prompt.
#[test]
fn a_stray_report_in_an_open_handoff_keeps_the_prompt() {
    for route in [Ok(Route::Prompt), Ok(Route::Handed), Err(Refused::Spent)] {
        let (mut grants, id) = following();
        let row = grants.row(Grant::Keys);
        assert_eq!(grants.asked(id, route), [], "{route:?}");
        assert_eq!(grants.row(Grant::Keys), row, "{route:?}");
        assert_eq!(
            grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Request),
            [Effect::Ask(id, Grant::Keys, How::Request)],
            "{route:?}"
        );
    }
}

/// A drop's read is out and another is wanted as the person ends the handoff. Mutations: let the
/// ended attempt's reads change the row or read again.
#[test]
fn an_ended_handoffs_reads_change_nothing_and_read_nothing() {
    for why in [End::NotNow, End::Dismissed, End::Quit] {
        let (mut grants, id) = following();
        let dropped = grants.dropped(id);
        let [Effect::Read(Grant::Keys, read)] = dropped.as_slice() else {
            panic!("a drop reads");
        };
        let read = *read;
        assert_eq!(grants.dropped(id), [], "a second drop waits");
        assert_eq!(
            grants.end(id, why),
            [Effect::Helper(None), Effect::Release(id, why)]
        );
        let row = grants.row(Grant::Keys);
        assert_eq!(
            grants.read(Grant::Keys, read, Some(ON), Page::Stale),
            [],
            "{why:?}"
        );
        assert_eq!(grants.row(Grant::Keys), row, "{why:?}");
        let next = refresh_one(&mut grants, Grant::Keys);
        assert_eq!(
            grants.read(Grant::Keys, next, Some(OFF), Page::Current),
            [],
            "{why:?}"
        );
    }
}

#[test]
fn a_positive_poll_from_before_the_drop_cannot_finish_the_handoff() {
    let (mut grants, id) = following();
    let [Effect::Read(Grant::Keys, polled)] = grants.due(id)[..] else {
        panic!("one poll");
    };
    assert_eq!(grants.dropped(id), []);
    assert_eq!(
        grants.refresh(ALL),
        [],
        "a focus refresh must not replace the drop"
    );
    assert_eq!(grants.dropped(id), [], "drops coalesce behind one read");
    let effects = grants.read(Grant::Keys, polled, Some(ON), Page::Current);
    let [Effect::Read(Grant::Keys, fresh)] = effects[..] else {
        panic!("read after the drop, got {effects:?}");
    };
    assert_ne!(fresh, polled);
    assert_eq!(state(&grants, Grant::Keys).seen, OFF_ASKABLE);
    assert_eq!(
        grants.read(Grant::Keys, fresh, Some(OFF), Page::Current),
        []
    );
    let row = state(&grants, Grant::Keys);
    assert_eq!(row.seen, OFF);
    assert_eq!(row.open, Some((id, Open::Settings(Guide::List))));
}

/// Mutations: treat a closed Settings window as success, or let the read from before the close
/// stand in for the fresh one.
#[test]
fn a_gone_window_ends_the_handoff_and_reads_afresh() {
    let (mut grants, id) = following();
    let dropped = grants.dropped(id);
    let [Effect::Read(Grant::Keys, before)] = dropped.as_slice() else {
        panic!("a drop reads");
    };
    let before = *before;
    let effects = grants.end(id, End::Gone);
    let [
        Effect::Helper(None),
        Effect::Release(released, End::Gone),
        Effect::Read(Grant::Keys, fresh),
    ] = effects.as_slice()
    else {
        panic!("release, then a fresh read, got {effects:?}");
    };
    assert_eq!(*released, id);
    assert_ne!(*fresh, before);
    let fresh = *fresh;
    assert_eq!(
        grants.read(Grant::Keys, before, Some(ON), Page::Current),
        []
    );
    assert_eq!(
        grants.read(Grant::Keys, fresh, Some(OFF), Page::Current),
        []
    );
    let row = state(&grants, Grant::Keys);
    assert_eq!((row.seen, row.open), (OFF, None));
}

/// Mutation: let a dead attempt's callbacks act.
#[test]
fn after_not_now_the_attempts_callbacks_do_nothing() {
    let (mut grants, id) = following();
    assert_eq!(
        grants.end(id, End::NotNow),
        [Effect::Helper(None), Effect::Release(id, End::NotNow)]
    );
    let row = grants.row(Grant::Keys);
    assert_eq!(grants.asked(id, Ok(Route::Settings(Guide::List))), []);
    assert_eq!(grants.answered(id, Access::On), []);
    assert_eq!(grants.dropped(id), []);
    assert_eq!(grants.end(id, End::Quit), []);
    assert_eq!(grants.row(Grant::Keys), row);
}

/// Mutation: match any open attempt to a callback.
#[test]
fn an_old_attempts_callbacks_leave_the_next_attempt_alone() {
    let (mut grants, old) = following();
    grants.end(old, End::NotNow);
    let new = launch(&mut grants, Grant::Keys, How::Settings, OFF, How::Settings);
    grants.asked(new, Ok(Route::Settings(Guide::List)));
    let row = grants.row(Grant::Keys);
    assert_eq!(grants.answered(old, Access::On), []);
    assert_eq!(grants.dropped(old), []);
    assert_eq!(grants.end(old, End::Gone), []);
    assert_eq!(grants.row(Grant::Keys), row);
    assert_eq!(
        state(&grants, Grant::Keys).open,
        Some((new, Open::Settings(Guide::List)))
    );
}

/// A refusal that asked nothing gives the prompt back. Mutations: keep the attempt open on a
/// refusal, forget that macOS won't ask again, or give back only a main press's prompt.
#[test]
fn a_refusal_ends_the_attempt_by_name() {
    for how in [How::Main, How::Request] {
        for refused in [
            Refused::Unopened,
            Refused::Unprepared,
            Refused::Spent,
            Refused::Inactive,
        ] {
            let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
            let id = launch(&mut grants, Grant::Keys, how, OFF_ASKABLE, how);
            assert_eq!(
                grants.asked(id, Err(refused)),
                [Effect::Release(id, End::Refused(refused))]
            );
            assert_eq!(
                state(&grants, Grant::Keys).prompt,
                refused != Refused::Spent,
                "{how:?} {refused:?}"
            );
        }
    }
}

/// Mutations: raise the revision on every call, or not on a change.
#[test]
fn the_revision_rises_only_when_the_row_changes() {
    let mut grants = read_as(Grant::Keys, OFF_ASKABLE);
    let drawn = revision(&grants, Grant::Keys);
    let read = refresh_one(&mut grants, Grant::Keys);
    assert_eq!(revision(&grants, Grant::Keys), drawn);
    grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current);
    assert_eq!(revision(&grants, Grant::Keys), drawn);
    press(&mut grants, Grant::Keys, How::Main);
    assert_eq!(revision(&grants, Grant::Keys), drawn + 1);
}

/// The machine names its open attempt for whichever row, until it ends. Mutation: name the
/// attempt only for one grant, or keep it after it ends.
#[test]
fn the_open_attempt_is_named_until_it_ends() {
    let mut grants = read_as(Grant::Keys, OFF);
    assert_eq!(grants.open(), None);
    let (id, _) = press(&mut grants, Grant::Keys, How::Main);
    assert_eq!(grants.open(), Some(id));
    grants.end(id, End::NotNow);
    assert_eq!(grants.open(), None);
}

/// The helper's periodic read: one for the handoff's row while none is in flight, nothing queued
/// behind one, and none once the attempt ends. A read that didn't run leaves the row as it was
/// and lets a read wanted meanwhile go. Mutations: queue `again` behind a due read; let an
/// unread read mark the row failed; drop the wanted read.
#[test]
fn a_due_read_never_queues_another_and_an_unread_one_changes_nothing() {
    let (mut grants, id) = following();
    let [Effect::Read(Grant::Keys, due)] = grants.due(id)[..] else {
        panic!("one read");
    };
    assert_eq!(grants.due(id), [], "one in flight");
    let row = state(&grants, Grant::Keys);
    assert_eq!(grants.unread(Grant::Keys, due), []);
    assert_eq!(state(&grants, Grant::Keys).seen, row.seen);
    assert!(!state(&grants, Grant::Keys).failed);
    let [Effect::Read(Grant::Keys, due)] = grants.due(id)[..] else {
        panic!("one read again");
    };
    assert_eq!(grants.refresh(ALL), [], "wanted behind the due read");
    let [Effect::Read(Grant::Keys, _)] = grants.unread(Grant::Keys, due)[..] else {
        panic!("the wanted read goes");
    };
    let (mut ended, id) = following();
    ended.end(id, End::NotNow);
    assert_eq!(ended.due(id), []);
}

/// Choosing some apps is what the person came to do, so a handoff from off is over.
/// Mutation: end a handoff only on a full grant.
#[test]
fn a_limited_read_ends_a_handoff_from_off() {
    let mut grants = read_as(Grant::Control, OFF);
    let id = launch(
        &mut grants,
        Grant::Control,
        How::Settings,
        OFF,
        How::Settings,
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::Choose))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, Grant::Control, Guide::Choose)))
        ]
    );
    let [Effect::Read(Grant::Control, due)] = grants.due(id)[..] else {
        panic!("one read");
    };
    assert_eq!(
        grants.read(Grant::Control, due, Some(LIMITED), Page::Current),
        [
            Effect::Helper(None),
            Effect::Release(id, End::Allowed),
            Effect::Say(Grant::Control)
        ]
    );
    let row = state(&grants, Grant::Control);
    assert_eq!(
        (row.seen, row.open, row.witness),
        (LIMITED, None, Witness::None)
    );
}

/// Open Settings on a limited row is how the person changes the choice, so its check, which
/// still reads limited, goes on to the ask, and the handoff stays through every limited read.
/// Mutations: end a limited row's press allowed at its check; end its handoff on a limited read.
#[test]
fn a_press_on_a_limited_row_opens_settings_and_stays_until_more_is_allowed() {
    let control = Grant::Control;
    let mut grants = read_as(control, LIMITED);
    let id = launch(&mut grants, control, How::Settings, LIMITED, How::Settings);
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::Choose))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, control, Guide::Choose)))
        ]
    );
    for seen in [LIMITED, OFF, LIMITED] {
        let [Effect::Read(Grant::Control, due)] = grants.due(id)[..] else {
            panic!("one read");
        };
        assert_eq!(
            grants.read(control, due, Some(seen), Page::Current),
            [],
            "{seen:?}"
        );
        assert_eq!(
            state(&grants, control).open,
            Some((id, Open::Settings(Guide::Choose)))
        );
    }
    let [Effect::Read(Grant::Control, due)] = grants.due(id)[..] else {
        panic!("one read");
    };
    assert_eq!(
        grants.read(control, due, Some(ON), Page::Current),
        [
            Effect::Helper(None),
            Effect::Release(id, End::Allowed),
            Effect::Say(control)
        ]
    );

    let mut grants = read_as(control, LIMITED);
    let (id, read) = press(&mut grants, control, How::Settings);
    assert_eq!(
        grants.read(control, read, Some(ON), Page::Current),
        [Effect::Release(id, End::Allowed), Effect::Say(control)],
        "a check that finds all of it has nothing to ask"
    );
}

/// The system only says off, so refused and taken away are what the machine saw this launch.
/// Mutations: call a row lost that was never granted; keep a loss once it's granted again; let a
/// failed read, or an ask that never went out, change what was seen.
#[test]
fn an_off_row_keeps_whether_it_was_asked_for_or_lost() {
    let control = Grant::Control;
    let mut grants = read_as(control, OFF_ASKABLE);
    let read = |grants: &mut Grants, seen| {
        let id = refresh_one(grants, control);
        grants.read(control, id, seen, Page::Current);
        state(grants, control).witness
    };
    assert_eq!(state(&grants, control).witness, Witness::None);

    let id = launch(
        &mut grants,
        control,
        How::Settings,
        OFF_ASKABLE,
        How::Settings,
    );
    grants.asked(id, Err(Refused::Unopened));
    assert_eq!(
        state(&grants, control).witness,
        Witness::None,
        "nothing opened, so nothing was asked"
    );

    let id = launch(&mut grants, control, How::Main, OFF_ASKABLE, How::Main);
    assert_eq!(
        grants.asked(id, Ok(Route::Handed)),
        [Effect::Release(id, End::Handed)]
    );
    for (seen, witness, why) in [
        (Some(OFF), Witness::Asked, "asked, and still off"),
        (None, Witness::Asked, "a failed read says nothing"),
        (Some(LIMITED), Witness::None, "granted"),
        (None, Witness::None, "a failed read says nothing"),
        (Some(OFF), Witness::Lost, "off after granted"),
        (Some(OFF), Witness::Lost, "still lost"),
        (Some(ON), Witness::None, "granted again"),
        (Some(OFF), Witness::Lost, "off after granted"),
    ] {
        assert_eq!(read(&mut grants, seen), witness, "{why}");
    }

    let id = launch(&mut grants, control, How::Settings, OFF, How::Settings);
    grants.asked(id, Ok(Route::Settings(Guide::List)));
    grants.end(id, End::NotNow);
    assert_eq!(
        state(&grants, control).witness,
        Witness::Asked,
        "a new ask replaces the loss"
    );
}

/// The system can refuse a use while the row still reads on, as macOS does for a running app
/// whose Screen Recording was switched off. From then no read that says on counts: the row keeps
/// the refusal, a press opens System Settings instead of ending allowed, and the handoff stays
/// open, until a use goes through. The prompt stays the launch's to spend: a refusal isn't the
/// person's answer. A read that says off is the system's own word, and the row takes it as any
/// loss. Mutations: let a read that says on forget the refusal; end the press allowed at its
/// check; let the ask's report replace the refusal; end the handoff on a read that says on; keep
/// the refusal after a use; take the prompt away.
#[test]
fn a_refused_use_outlasts_every_read_that_says_on_until_a_use_goes_through() {
    const ON_ASKABLE: Seen = Seen {
        access: Access::On,
        offer: Offer::Prompt,
    };
    let screen = Grant::Screen;
    let mut grants = read_as(screen, ON_ASKABLE);
    let before = revision(&grants, screen);
    assert_eq!(grants.used(screen), []);
    assert_eq!(revision(&grants, screen), before, "nothing to forget");
    assert_eq!(grants.refused(Grant::Microphone), [], "no such row");
    assert_eq!(grants.refused(screen), []);
    let row = state(&grants, screen);
    assert_eq!((row.witness, row.prompt), (Witness::Refused, true));
    assert!(row.revision > before, "the row redraws");
    let read = refresh_one(&mut grants, screen);
    assert_eq!(
        grants.read(screen, read, Some(ON_ASKABLE), Page::Current),
        []
    );
    assert_eq!(state(&grants, screen).witness, Witness::Refused);

    let id = launch(
        &mut grants,
        screen,
        How::Settings,
        ON_ASKABLE,
        How::Settings,
    );
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::List))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, screen, Guide::List)))
        ]
    );
    let poll = |grants: &mut Grants| {
        let [Effect::Read(Grant::Screen, due)] = grants.due(id)[..] else {
            panic!("one read");
        };
        grants.read(screen, due, Some(ON_ASKABLE), Page::Current)
    };
    assert_eq!(poll(&mut grants), [], "on proves nothing yet");
    let row = state(&grants, screen);
    assert_eq!((row.witness, row.prompt), (Witness::Refused, true));
    assert_eq!(row.open, Some((id, Open::Settings(Guide::List))));

    assert_eq!(grants.used(screen), []);
    assert_eq!(state(&grants, screen).witness, Witness::None);
    assert_eq!(
        poll(&mut grants),
        [
            Effect::Helper(None),
            Effect::Release(id, End::Allowed),
            Effect::Say(screen)
        ]
    );

    let mut off = read_as(screen, ON);
    assert_eq!(off.refused(screen), []);
    let read = refresh_one(&mut off, screen);
    assert_eq!(off.read(screen, read, Some(OFF), Page::Current), []);
    assert_eq!(state(&off, screen).witness, Witness::Lost);
}

/// A refusal means only that a read of on is wrong, so it never outlives a read that says off.
/// Refused while the row reads off, or before its first read, which then says off, the row is
/// plain off: macOS can still be asked, and once the person turns the switch on the handoff ends
/// allowed and is said, once. Before a first read that says on, the refusal stands. Mutations:
/// keep the refusal through a read that says off; take it on a row that reads off; call an unread
/// row's refusal a loss; drop it at an unread row's first read of on.
#[test]
fn a_refusal_never_outlives_a_read_that_says_off() {
    let screen = Grant::Screen;
    for unread in [false, true] {
        let mut grants = if unread {
            Grants::new(&[screen])
        } else {
            read_as(screen, OFF_ASKABLE)
        };
        assert_eq!(grants.refused(screen), []);
        let kept = if unread {
            Witness::Refused
        } else {
            Witness::None
        };
        assert_eq!(state(&grants, screen).witness, kept, "unread: {unread}");
        let read = refresh_one(&mut grants, screen);
        assert_eq!(
            grants.read(screen, read, Some(OFF_ASKABLE), Page::Current),
            []
        );
        let row = state(&grants, screen);
        assert_eq!(
            (row.witness, row.prompt),
            (Witness::None, true),
            "unread: {unread}"
        );

        let id = launch(
            &mut grants,
            screen,
            How::Settings,
            OFF_ASKABLE,
            How::Settings,
        );
        assert_eq!(
            grants.asked(id, Ok(Route::Settings(Guide::List))),
            [
                Effect::Follow(id),
                Effect::Helper(Some((id, screen, Guide::List)))
            ]
        );
        let [Effect::Read(Grant::Screen, due)] = grants.due(id)[..] else {
            panic!("one read");
        };
        assert_eq!(
            grants.read(screen, due, Some(ON), Page::Current),
            [
                Effect::Helper(None),
                Effect::Release(id, End::Allowed),
                Effect::Say(screen)
            ],
            "unread: {unread}"
        );
        let read = refresh_one(&mut grants, screen);
        assert_eq!(grants.read(screen, read, Some(ON), Page::Current), []);
        let row = state(&grants, screen);
        assert_eq!((row.witness, row.open), (Witness::None, None));
    }

    let mut first_on = Grants::new(&[screen]);
    assert_eq!(first_on.refused(screen), []);
    let read = refresh_one(&mut first_on, screen);
    assert_eq!(first_on.read(screen, read, Some(ON), Page::Current), []);
    assert_eq!(state(&first_on, screen).witness, Witness::Refused);
}

/// A use refused while System Settings is open on a row that reads off tells nothing new: what
/// the row saw, its prompt and its handoff stay, and the switch turned on ends it allowed.
/// Mutation: take the refusal on a row that reads off.
#[test]
fn a_refusal_during_a_handoff_from_off_changes_nothing() {
    let screen = Grant::Screen;
    let mut grants = read_as(screen, OFF_ASKABLE);
    let id = launch(
        &mut grants,
        screen,
        How::Settings,
        OFF_ASKABLE,
        How::Settings,
    );
    grants.asked(id, Ok(Route::Settings(Guide::List)));
    let handoff = state(&grants, screen);
    assert_eq!((handoff.witness, handoff.prompt), (Witness::Asked, true));
    assert_eq!(grants.refused(screen), []);
    assert_eq!(state(&grants, screen), handoff);
    let poll = |grants: &mut Grants, seen| {
        let [Effect::Read(Grant::Screen, due)] = grants.due(id)[..] else {
            panic!("one read");
        };
        grants.read(screen, due, Some(seen), Page::Current)
    };
    assert_eq!(poll(&mut grants, OFF_ASKABLE), []);
    assert_eq!(state(&grants, screen), handoff);
    assert_eq!(
        poll(&mut grants, ON),
        [
            Effect::Helper(None),
            Effect::Release(id, End::Allowed),
            Effect::Say(screen)
        ]
    );
}
