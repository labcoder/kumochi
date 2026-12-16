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

/// The one read `effects` asks for, of `grant`.
fn read_of(effects: &[Effect], grant: Grant) -> ReadId {
    let ids: Vec<ReadId> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Read(read, id) if *read == grant => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 1, "one read of {grant:?} in {effects:?}");
    ids[0]
}

fn revision(grants: &Grants, grant: Grant) -> u64 {
    grants.row(grant).expect("a row").revision
}

/// Keys read once as `seen`, with no attempt.
fn keys_read(seen: Seen) -> Grants {
    let mut grants = Grants::new(&[Grant::Keys]);
    let read = read_of(&grants.refresh(), Grant::Keys);
    assert_eq!(
        grants.read(Grant::Keys, read, Some(seen), Page::Current),
        []
    );
    grants
}

/// A press on `grant`'s current row whose check read lands as `seen`; the attempt and the
/// effects of the check.
fn pressed(
    grants: &mut Grants,
    grant: Grant,
    how: How,
    seen: Option<Seen>,
) -> (AttemptId, Vec<Effect>) {
    let read = read_of(&grants.press(grant, revision(grants, grant), how), grant);
    let id = grants.attempt.expect("the press opened an attempt").id;
    (id, grants.read(grant, read, seen, Page::Current))
}

/// Keys with System Settings open at the list pane.
fn following() -> (Grants, AttemptId) {
    let mut grants = keys_read(OFF_ASKABLE);
    let (id, _) = pressed(&mut grants, Grant::Keys, How::Settings, Some(OFF_ASKABLE));
    assert_eq!(
        grants.asked(id, Ok(Route::Settings(Guide::List))),
        [
            Effect::Follow(id),
            Effect::Helper(Some((id, Grant::Keys, Guide::List)))
        ]
    );
    (grants, id)
}

#[test]
fn rows_are_the_usable_grants_once_each_and_start_unread() {
    let grants = Grants::new(&[Grant::Keys, Grant::Screen, Grant::Keys]);
    assert_eq!(grants.rows.len(), 2);
    assert_eq!(
        grants.row(Grant::Keys),
        Some(RowState {
            seen: Seen {
                access: Access::Unknown,
                offer: Offer::Settings
            },
            failed: false,
            prompt: false,
            open: None,
            revision: 0,
        })
    );
    assert_eq!(grants.row(Grant::Microphone), None);
}

/// Mutation: let a refresh ask, or answer it without a read.
#[test]
fn a_refresh_only_reads_and_never_asks() {
    let mut grants = Grants::new(&[Grant::Keys, Grant::Screen]);
    let effects = grants.refresh();
    assert_eq!(effects.len(), 2);
    let keys = read_of(&effects, Grant::Keys);
    read_of(&effects, Grant::Screen);
    assert_eq!(
        grants.read(Grant::Keys, keys, Some(OFF_ASKABLE), Page::Current),
        []
    );
    let row = grants.row(Grant::Keys).expect("a row");
    assert_eq!((row.seen, row.prompt, row.open), (OFF_ASKABLE, true, None));
}

/// Mutation: start a read for every want, or forget the want made meanwhile.
#[test]
fn wants_made_while_a_read_is_out_collapse_into_one_more_read() {
    let mut grants = Grants::new(&[Grant::Keys]);
    let first = read_of(&grants.refresh(), Grant::Keys);
    assert_eq!(grants.refresh(), []);
    assert_eq!(grants.refresh(), []);
    let effects = grants.read(Grant::Keys, first, Some(OFF), Page::Current);
    let second = read_of(&effects, Grant::Keys);
    assert_ne!(second, first);
    assert_eq!(
        grants.read(Grant::Keys, second, Some(OFF), Page::Current),
        []
    );
}

/// Mutation: accept any read for the grant, or keep the read from before the press.
#[test]
fn a_press_retires_the_read_before_it_so_a_late_answer_is_dropped() {
    let mut grants = keys_read(OFF_ASKABLE);
    let stale = read_of(&grants.refresh(), Grant::Keys);
    let check = read_of(
        &grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Main),
        Grant::Keys,
    );
    let before = grants.row(Grant::Keys);
    assert_eq!(grants.read(Grant::Keys, stale, Some(ON), Page::Current), []);
    assert_eq!(
        grants.row(Grant::Keys),
        before,
        "the stale on changed nothing"
    );
    let id = grants.attempt.expect("an attempt").id;
    assert_eq!(
        grants.read(Grant::Keys, check, Some(OFF_ASKABLE), Page::Current),
        [Effect::Ask(id, Grant::Keys, How::Main)]
    );
}

/// Mutation: drop the revision check.
#[test]
fn a_press_from_an_older_drawing_of_the_row_is_dropped() {
    let mut grants = keys_read(OFF_ASKABLE);
    let drawn = revision(&grants, Grant::Keys);
    let read = read_of(&grants.refresh(), Grant::Keys);
    grants.read(Grant::Keys, read, Some(OFF), Page::Current);
    assert_eq!(grants.press(Grant::Keys, drawn, How::Main), []);
    assert!(grants.attempt.is_none());
}

/// Mutation: let a press on another row, or a second main press, start or ask.
#[test]
fn one_attempt_takes_every_row() {
    let mut grants = Grants::new(&[Grant::Keys, Grant::Microphone]);
    let effects = grants.refresh();
    let (keys, mic) = (
        read_of(&effects, Grant::Keys),
        read_of(&effects, Grant::Microphone),
    );
    grants.read(Grant::Keys, keys, Some(OFF_ASKABLE), Page::Current);
    grants.read(Grant::Microphone, mic, Some(OFF_ASKABLE), Page::Current);
    let (id, _) = pressed(&mut grants, Grant::Keys, How::Main, Some(OFF_ASKABLE));
    for (grant, how) in [
        (Grant::Microphone, How::Main),
        (Grant::Microphone, How::Settings),
        (Grant::Keys, How::Main),
        (Grant::Keys, How::Settings),
    ] {
        assert_eq!(
            grants.press(grant, revision(&grants, grant), how),
            [],
            "{grant:?} {how:?}"
        );
    }
    assert_eq!(grants.attempt.map(|a| a.id), Some(id));
    assert_eq!(grants.row(Grant::Microphone).map(|r| r.open), Some(None));
    assert_eq!(
        grants.row(Grant::Keys).map(|r| r.open),
        Some(Some(Open::Launching))
    );
    grants.asked(id, Ok(Route::Settings(Guide::List)));
    for how in [How::Settings, How::Request] {
        assert_eq!(
            grants.press(Grant::Microphone, revision(&grants, Grant::Microphone), how),
            [],
            "{how:?} on the other row during a handoff"
        );
    }
}

/// Mutation: ask when the check says on.
#[test]
fn a_check_that_finds_it_on_ends_allowed_without_asking() {
    let mut grants = keys_read(OFF_ASKABLE);
    let (id, effects) = pressed(&mut grants, Grant::Keys, How::Main, Some(ON));
    assert_eq!(
        effects,
        [
            Effect::Release(id, End::Allowed),
            Effect::Say(Grant::Keys, Access::On)
        ]
    );
    assert_eq!(grants.row(Grant::Keys).map(|r| r.seen), Some(ON));
}

/// Mutation: ask without the pump's admission when the check lands.
#[test]
fn a_page_or_session_gone_by_the_check_ends_invalid_without_asking() {
    let mut grants = keys_read(OFF_ASKABLE);
    let read = read_of(
        &grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Main),
        Grant::Keys,
    );
    let id = grants.attempt.expect("an attempt").id;
    assert_eq!(
        grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Stale),
        [Effect::Release(id, End::Invalid)]
    );
    assert!(grants.attempt.is_none());
}

/// Mutation: let a failed read overwrite the last one, or not ask after it.
#[test]
fn a_failed_read_keeps_the_last_truth_and_a_failed_check_still_asks() {
    let mut grants = keys_read(OFF_ASKABLE);
    let (id, effects) = pressed(&mut grants, Grant::Keys, How::Main, None);
    assert_eq!(effects, [Effect::Ask(id, Grant::Keys, How::Main)]);
    let row = grants.row(Grant::Keys).expect("a row");
    assert_eq!((row.seen, row.failed), (OFF_ASKABLE, Page::Current));
    grants.asked(id, Ok(Route::Handed));
    let read = read_of(&grants.refresh(), Grant::Keys);
    grants.read(Grant::Keys, read, Some(OFF), Page::Current);
    let row = grants.row(Grant::Keys).expect("a row");
    assert_eq!((row.seen, row.failed), (OFF, Page::Stale));
}

/// The keys' alert reports nothing back. Mutations: keep the attempt open after Handed, or let a
/// refresh or a hint reset the prompt budget.
#[test]
fn a_handed_request_ends_the_attempt_and_spends_the_prompt_for_the_launch() {
    let mut grants = keys_read(OFF_ASKABLE);
    let (id, _) = pressed(&mut grants, Grant::Keys, How::Main, Some(OFF_ASKABLE));
    assert_eq!(
        grants.asked(id, Ok(Route::Handed)),
        [Effect::Release(id, End::Handed)]
    );
    let read = read_of(&grants.refresh(), Grant::Keys);
    grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current);
    let row = grants.row(Grant::Keys).expect("a row");
    assert_eq!((row.seen, row.prompt, row.open), (OFF_ASKABLE, false, None));
    assert_eq!(
        grants.press(Grant::Keys, row.revision, How::Request),
        [],
        "macOS isn't asked twice in a launch"
    );
}

/// Mutations: keep waiting after a no, or open System Settings on its own.
#[test]
fn a_microphone_no_ends_the_attempt_off_with_nothing_opened() {
    let mut grants = Grants::new(&[Grant::Microphone]);
    let read = read_of(&grants.refresh(), Grant::Microphone);
    grants.read(Grant::Microphone, read, Some(OFF_ASKABLE), Page::Current);
    let (id, _) = pressed(&mut grants, Grant::Microphone, How::Main, Some(OFF_ASKABLE));
    assert_eq!(grants.asked(id, Ok(Route::Prompt)), []);
    assert_eq!(
        grants.row(Grant::Microphone).map(|r| r.open),
        Some(Some(Open::Question))
    );
    assert_eq!(
        grants.answered(id, Access::Off),
        [Effect::Release(id, End::Answered)]
    );
    let row = grants.row(Grant::Microphone).expect("a row");
    assert_eq!((row.seen, row.prompt, row.open), (OFF, false, None));
}

/// Mutation: accept the dialog's answer only after the launch reports.
#[test]
fn an_answer_before_the_launch_reports_is_accepted_and_the_late_report_dropped() {
    let mut grants = Grants::new(&[Grant::Microphone]);
    let read = read_of(&grants.refresh(), Grant::Microphone);
    grants.read(Grant::Microphone, read, Some(OFF_ASKABLE), Page::Current);
    let (id, _) = pressed(&mut grants, Grant::Microphone, How::Main, Some(OFF_ASKABLE));
    assert_eq!(
        grants.answered(id, Access::On),
        [
            Effect::Release(id, End::Allowed),
            Effect::Say(Grant::Microphone, Access::On)
        ]
    );
    let after = grants.row(Grant::Microphone);
    assert_eq!(grants.asked(id, Ok(Route::Prompt)), []);
    assert_eq!(grants.row(Grant::Microphone), after);
}

/// Mutation: let a read from before the dialog overwrite its answer.
#[test]
fn the_dialogs_answer_retires_the_read_in_flight() {
    let mut grants = Grants::new(&[Grant::Microphone]);
    let read = read_of(&grants.refresh(), Grant::Microphone);
    grants.read(Grant::Microphone, read, Some(OFF_ASKABLE), Page::Current);
    let (id, _) = pressed(&mut grants, Grant::Microphone, How::Main, Some(OFF_ASKABLE));
    grants.asked(id, Ok(Route::Prompt));
    let before = read_of(&grants.refresh(), Grant::Microphone);
    grants.answered(id, Access::On);
    assert_eq!(
        grants.read(Grant::Microphone, before, Some(OFF), Page::Current),
        []
    );
    assert_eq!(grants.row(Grant::Microphone).map(|r| r.seen), Some(ON));
}

/// Mutation: end the handoff on a read that says off, or on a drop.
#[test]
fn a_handoff_ends_only_on_a_read_that_says_on() {
    let (mut grants, id) = following();
    let read = read_of(&grants.refresh(), Grant::Keys);
    assert_eq!(grants.read(Grant::Keys, read, Some(OFF), Page::Current), []);
    let read = read_of(&grants.dropped(id), Grant::Keys);
    assert_eq!(
        grants.row(Grant::Keys).map(|r| r.open),
        Some(Some(Open::Settings(Guide::List)))
    );
    assert_eq!(
        grants.read(Grant::Keys, read, Some(ON), Page::Current),
        [
            Effect::Helper(None),
            Effect::Release(id, End::Allowed),
            Effect::Say(Grant::Keys, Access::On)
        ]
    );
}

/// Mutation: pass the backend's guide through.
#[test]
fn the_microphone_is_never_guided_to_the_list() {
    let mut grants = Grants::new(&[Grant::Microphone]);
    let read = read_of(&grants.refresh(), Grant::Microphone);
    grants.read(Grant::Microphone, read, Some(OFF), Page::Current);
    let (id, _) = pressed(&mut grants, Grant::Microphone, How::Main, Some(OFF));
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
    assert_eq!(grants.row(Grant::Keys).map(|r| r.prompt), Some(false));
    assert_eq!(grants.asked(id, Ok(Route::Handed)), []);
    assert_eq!(
        grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Request),
        []
    );
    assert_eq!(
        grants.row(Grant::Keys).map(|r| r.open),
        Some(Some(Open::Settings(Guide::List)))
    );
}

/// Mutation: treat a closed Settings window as success, or end without reading again.
#[test]
fn a_gone_window_ends_the_handoff_and_reads_once_more() {
    let (mut grants, id) = following();
    let effects = grants.end(id, End::Gone);
    let read = read_of(&effects, Grant::Keys);
    assert_eq!(
        effects,
        [
            Effect::Helper(None),
            Effect::Release(id, End::Gone),
            Effect::Read(Grant::Keys, read)
        ]
    );
    assert_eq!(grants.read(Grant::Keys, read, Some(ON), Page::Current), []);
    assert_eq!(
        grants.row(Grant::Keys).map(|r| (r.seen, r.open)),
        Some((ON, None))
    );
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
    let (new, _) = pressed(&mut grants, Grant::Keys, How::Settings, Some(OFF));
    grants.asked(new, Ok(Route::Settings(Guide::List)));
    let row = grants.row(Grant::Keys);
    assert_eq!(grants.answered(old, Access::On), []);
    assert_eq!(grants.dropped(old), []);
    assert_eq!(grants.end(old, End::Gone), []);
    assert_eq!(grants.row(Grant::Keys), row);
    assert_eq!(grants.attempt.map(|a| a.id), Some(new));
}

/// Mutation: let the check read ask after the attempt was cancelled.
#[test]
fn not_now_while_checking_leaves_the_check_read_only_a_read() {
    let mut grants = keys_read(OFF_ASKABLE);
    let read = read_of(
        &grants.press(Grant::Keys, revision(&grants, Grant::Keys), How::Main),
        Grant::Keys,
    );
    let id = grants.attempt.expect("an attempt").id;
    assert_eq!(
        grants.end(id, End::NotNow),
        [Effect::Release(id, End::NotNow)]
    );
    assert_eq!(
        grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current),
        []
    );
    assert_eq!(grants.row(Grant::Keys).map(|r| r.open), Some(None));
}

/// Mutation: keep the attempt open on a refusal, or forget that macOS won't ask again.
#[test]
fn a_refusal_ends_the_attempt_by_name() {
    for refused in [
        Refused::Unopened,
        Refused::Unprepared,
        Refused::Spent,
        Refused::Inactive,
    ] {
        let mut grants = keys_read(OFF_ASKABLE);
        let (id, _) = pressed(&mut grants, Grant::Keys, How::Main, Some(OFF_ASKABLE));
        assert_eq!(
            grants.asked(id, Err(refused)),
            [Effect::Release(id, End::Refused(refused))]
        );
        assert_eq!(
            grants.row(Grant::Keys).map(|r| r.prompt),
            Some(refused != Refused::Spent),
            "{refused:?}"
        );
    }
}

/// Mutations: raise the revision on every call, or not on a change.
#[test]
fn the_revision_rises_only_when_the_row_changes() {
    let mut grants = keys_read(OFF_ASKABLE);
    let drawn = revision(&grants, Grant::Keys);
    let read = read_of(&grants.refresh(), Grant::Keys);
    assert_eq!(revision(&grants, Grant::Keys), drawn);
    grants.read(Grant::Keys, read, Some(OFF_ASKABLE), Page::Current);
    assert_eq!(revision(&grants, Grant::Keys), drawn);
    grants.press(Grant::Keys, drawn, How::Main);
    assert_eq!(revision(&grants, Grant::Keys), drawn + 1);
}
