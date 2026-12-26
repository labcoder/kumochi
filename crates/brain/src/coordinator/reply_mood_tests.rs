use kumochi_protocol::message::{DataToShell, ReplyMood};

use super::{Coordinator, Effect, R, T, TurnEvent, engine, engine_key, spoken, started};
use crate::engines::Finish;

fn send(core: &mut Coordinator, event: TurnEvent) -> Vec<Effect> {
    core.handle(engine(engine_key(core, R), event)).unwrap()
}

fn hint(mood: ReplyMood) -> Effect {
    Effect::Data(DataToShell::ReplyMood { run: R, mood })
}

#[test]
fn a_split_reply_chooses_the_same_mood_with_or_without_speech() {
    for (mut core, spoken) in [(started(), false), (spoken(), true)] {
        assert_eq!(send(&mut core, TurnEvent::TextClosed), []);
        let first = send(&mut core, TurnEvent::TextDelta("Con".into()));
        assert!(!first.iter().any(is_hint));
        let selected = send(
            &mut core,
            TurnEvent::TextDelta("gratulations! Next.".into()),
        );
        assert_eq!(
            selected
                .iter()
                .filter(|effect| is_hint(effect))
                .collect::<Vec<_>>(),
            [&hint(ReplyMood::Excited)]
        );
        let speaks = selected
            .iter()
            .position(|effect| matches!(effect, Effect::Speak { .. }));
        assert_eq!(speaks.is_some(), spoken);
        assert!(speaks.is_none_or(|at| selected.iter().position(is_hint).unwrap() < at));
        assert!(!send(&mut core, TurnEvent::TextClosed).iter().any(is_hint));
    }
}

#[test]
fn a_split_multilingual_opening_uses_the_existing_text_and_speech_seam() {
    for (mut core, spoken) in [(started(), false), (spoken(), true)] {
        for part in ["Félici", "tations !"] {
            let effects = send(&mut core, TurnEvent::TextDelta(part.into()));
            assert!(!effects.iter().any(is_hint));
        }
        let settled = send(&mut core, TurnEvent::TextDelta(" Oui.".into()));
        assert_eq!(
            settled
                .iter()
                .filter(|effect| is_hint(effect))
                .collect::<Vec<_>>(),
            [&hint(ReplyMood::Excited)]
        );
        let speaks = settled
            .iter()
            .position(|effect| matches!(effect, Effect::Speak { .. }));
        assert_eq!(speaks.is_some(), spoken);
        assert!(speaks.is_none_or(|at| settled.iter().position(is_hint).unwrap() < at));
        assert!(!send(&mut core, TurnEvent::TextClosed).iter().any(is_hint));
    }
}

#[test]
fn a_reply_without_text_close_gets_its_mood_on_successful_finish() {
    let mut core = started();
    assert!(
        !send(
            &mut core,
            TurnEvent::TextDelta("I'm sorry to hear about that.".into())
        )
        .iter()
        .any(is_hint)
    );
    let done = send(&mut core, TurnEvent::Finished(Finish::Completed));
    assert_eq!(
        done.iter()
            .filter(|effect| is_hint(effect))
            .collect::<Vec<_>>(),
        [&hint(ReplyMood::Sad)]
    );
}

#[test]
fn a_withdrawal_clears_the_old_mood_before_a_replacement_can_set_one() {
    let mut core = started();
    assert!(
        send(
            &mut core,
            TurnEvent::TextDelta("Congratulations! Here.".into())
        )
        .contains(&hint(ReplyMood::Excited))
    );
    let mut effects = Vec::new();
    let key = engine_key(&core, R);
    core.rebuild(
        key,
        &std::collections::BTreeSet::new(),
        &std::collections::BTreeSet::new(),
        &mut effects,
    );
    assert_eq!(
        effects
            .iter()
            .filter(|effect| is_hint(effect))
            .collect::<Vec<_>>(),
        [&hint(ReplyMood::Neutral)]
    );
    let attempt = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Store(super::StoreOp::BuildContext(build)) => Some(build.key.attempt),
            _ => None,
        })
        .unwrap();
    core.handle(super::built(R, attempt, &[T])).unwrap();
    assert!(
        send(
            &mut core,
            TurnEvent::TextDelta("I'm glad to hear that! Next.".into())
        )
        .contains(&hint(ReplyMood::Happy))
    );
}

#[test]
fn source_exposure_drops_the_queued_hint_before_the_step_ack() {
    let mut core = started();
    core.current(R).unwrap().held.push_back(Vec::new());
    assert!(
        !send(
            &mut core,
            TurnEvent::TextDelta("Congratulations! Here.".into())
        )
        .iter()
        .any(is_hint)
    );
    assert!(
        core.current(R).unwrap().held[0].contains(&DataToShell::ReplyMood {
            run: R,
            mood: ReplyMood::Excited,
        })
    );
    let mut effects = Vec::new();
    core.expose(T, &mut effects);
    assert_eq!(effects.iter().filter(|effect| is_hint(effect)).count(), 0);
    send(
        &mut core,
        TurnEvent::TextDelta("I'm glad to hear that! Next.".into()),
    );
    send(&mut core, TurnEvent::TextClosed);
    let hints: Vec<_> = core.current(R).unwrap().held[0]
        .iter()
        .filter_map(|frame| match frame {
            DataToShell::ReplyMood { run: R, mood } => Some(*mood),
            _ => None,
        })
        .collect();
    assert_eq!(hints, [ReplyMood::Neutral]);
}

fn is_hint(effect: &Effect) -> bool {
    matches!(effect, Effect::Data(DataToShell::ReplyMood { .. }))
}
