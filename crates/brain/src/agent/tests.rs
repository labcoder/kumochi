//! Compile the same rules as a separate test target, without the brain's module tree.

#[path = "mod.rs"]
mod agent;
mod errand_tests;
mod trust_tests;

use std::collections::BTreeSet;

use agent::ability::{ABILITIES, Ability, Contract, Effect, Menu, Offer};
use agent::check::{self, Decision, Folder, Reader, Rights, Slot, Step, Suggestion, Value, View};
use agent::trust::{By, Cover, File, Kind, Known, Move, Place, Reach, Setting, Trust};
use kumochi_protocol::message::ConnectionKind::{
    self, AnthropicKey, ChatGpt, ClaudeCode, LocalChat,
};

const CURRENT: View = View {
    errand: 4,
    step: 2,
    revision: 8,
};

fn reader(connection: ConnectionKind) -> Reader {
    Reader {
        connection,
        generation: 7,
        model: "fixture".into(),
    }
}

fn menu(connection: ConnectionKind) -> Vec<Offer> {
    Menu::Chat {
        connection,
        model: "gemma4:12b",
        main: true,
    }
    .offers()
    .collect()
}

fn rights(offered: &[Offer]) -> Rights<'_> {
    Rights {
        current: CURRENT,
        offered,
        folders: &[],
        all: None,
        reader: None,
        outside: false,
    }
}

const fn folder(id: u64) -> Known {
    Known {
        folder: Folder(id),
        inside: None,
        unshared: true,
    }
}

fn step(offer: Offer, value: Value<'_>) -> Step<'_> {
    Step {
        offer,
        value,
        folder: None,
        recipient: None,
    }
}

/// A step without an exact list of files.
fn check<'a>(
    suggestion: Suggestion<'a>,
    rights: &Rights<'_>,
    settings: &[Setting],
) -> Decision<'a> {
    check::check(suggestion, rights, settings, &Reach::default())
}

fn decide<'a>(step: Step<'a>, rights: &Rights<'_>, grants: &[Setting]) -> Decision<'a> {
    let mut slot = Slot::new(rights.current);
    check(
        slot.answer(rights.current, step).expect("first answer"),
        rights,
        grants,
    )
}

#[test]
fn every_ability_has_one_name_and_a_witness() {
    for (index, tool) in ABILITIES.iter().enumerate() {
        assert!(
            !ABILITIES[..index]
                .iter()
                .any(|other| other.name == tool.name),
            "{}",
            tool.name
        );
        assert!(
            !tool.says.is_empty() && !tool.proof.is_empty(),
            "{}",
            tool.name
        );
        if tool.effect != Effect::Looks {
            assert!(tool.undo.is_some(), "{}", tool.name);
        }
    }
    assert_eq!(Menu::None.offers().count(), 0);
}

#[test]
fn bebop_gets_one_answer_about_the_current_view_and_only_its_menu() {
    let local = menu(LocalChat);
    let draw = local[0];
    assert_eq!(draw.fields(), ["alt", "links", "shapes"]);
    let rights = rights(&local);
    let mut slot = Slot::new(CURRENT);
    let mut bebop = |view, value| slot.answer(view, step(draw, value));
    let words = Value::Words("a blue box");
    let old = View {
        revision: 7,
        ..CURRENT
    };
    assert!(bebop(old, words).is_none(), "late");
    let fresh = bebop(CURRENT, words).expect("fresh");
    assert!(bebop(CURRENT, words).is_none(), "duplicate");
    let Decision::Go(permit) = check(fresh, &rights, &[]) else {
        panic!("drawing allowed")
    };
    let (view, drawing, grant) = permit.take();
    assert_eq!(view, CURRENT);
    assert!(grant.is_none(), "no lasting authority");
    assert_eq!(drawing.offer.contract, Contract::LocalDraw);
    assert!(
        matches!(drawing.value, Value::Words("a blue box")),
        "same subject"
    );

    let cloud = menu(ChatGpt);
    for wrong in [
        step(cloud[0], words),
        step(cloud[1], words),
        step(draw, Value::Nothing),
        step(draw, Value::Number(3, "minutes")),
        step(draw, Value::Words("  ")),
    ] {
        let mut slot = Slot::new(CURRENT);
        let answer = slot.answer(CURRENT, wrong).expect("first");
        assert!(
            matches!(check(answer, &rights, &[]), Decision::No),
            "bad answer"
        );
        assert!(
            slot.answer(CURRENT, step(draw, words)).is_none(),
            "final refusal"
        );
    }
}

#[test]
fn short_forms_have_a_byte_limit_and_an_empty_form_is_not_empty_words() {
    let offers = menu(ChatGpt);
    let chosen = reader(ChatGpt);
    let rights = Rights {
        reader: Some(&chosen),
        ..rights(&offers)
    };
    let draw = offers[0];
    let list = offers
        .iter()
        .find(|offer| offer.tool.name == "list_tasks")
        .expect("main only");
    let allowed = |offer, value| {
        let recipient = (offer == *list).then_some(&chosen);
        let call = Step {
            recipient,
            ..step(offer, value)
        };
        matches!(decide(call, &rights, &[]), Decision::Go(_))
    };
    let over = format!("{}a", "é".repeat(8192));
    assert!(allowed(draw, Value::Words(&over[..16 * 1024])), "16 KiB");
    assert!(!allowed(draw, Value::Words(&over)), "one byte over");
    assert!(allowed(*list, Value::Nothing), "empty form");
    assert!(!allowed(*list, Value::Words("")), "no argument allowed");
}

const FILE: Ability = {
    let mut file = ABILITIES[1];
    file.name = "change_file";
    file.effect = Effect::Lasts;
    file.needs_folder = true;
    file.needs_reader = true;
    file
};

const CHANGE: Offer = Offer {
    tool: &FILE,
    contract: Contract::Standard,
};

const LOOK: Offer = Offer {
    tool: &{
        let mut file = FILE;
        file.name = "look_in_folder";
        file.effect = Effect::Looks;
        file
    },
    ..CHANGE
};

#[test]
fn folder_scope_cannot_be_omitted_or_added_by_a_caller() {
    let chosen = reader(ClaudeCode);
    let sum = Menu::Exact.offers().next().expect("sum");
    let offers = [CHANGE, sum];
    let rights = Rights {
        reader: Some(&chosen),
        folders: &[folder(2)],
        ..rights(&offers)
    };
    let missing = Step {
        folder: None,
        ..change_in(2, &chosen)
    };
    let extra = Step {
        folder: Some(Folder(2)),
        ..step(sum, Value::Words("1+2"))
    };
    let extra_reader = Step {
        recipient: Some(&chosen),
        ..step(sum, Value::Words("1+2"))
    };
    for invalid in [missing, extra, extra_reader] {
        assert!(
            matches!(decide(invalid, &rights, &[]), Decision::No),
            "scope mismatch"
        );
    }
}

#[test]
fn saved_text_requires_the_named_reader() {
    let chosen = reader(ChatGpt);
    let menu = menu(ChatGpt);
    let rights = Rights {
        reader: Some(&chosen),
        ..rights(&menu)
    };
    for name in ["read_history", "search_history", "list_tasks"] {
        let offer = *menu
            .iter()
            .find(|a| a.tool.name == name)
            .expect("private tool");
        let value = if name == "list_tasks" {
            Value::Nothing
        } else {
            Value::Words("topic")
        };
        assert!(
            matches!(decide(step(offer, value), &rights, &[]), Decision::No),
            "missing reader: {name}"
        );
        let bound = Step {
            recipient: Some(&chosen),
            ..step(offer, value)
        };
        assert!(
            matches!(decide(bound, &rights, &[]), Decision::Go(_)),
            "bound: {name}"
        );
    }
}

#[test]
fn discardable_local_writes_save_without_asking() {
    for name in ["draft_issue", "create_task"] {
        let tool = ABILITIES
            .iter()
            .find(|a| a.name == name)
            .expect("local write");
        let offer = Offer {
            tool,
            contract: Contract::Standard,
        };
        let action = step(offer, Value::Words("title"));
        assert!(
            matches!(decide(action, &rights(&[offer]), &[]), Decision::Save(_)),
            "{name}"
        );
    }
}

#[test]
fn an_approval_is_for_the_same_view_offer_folder_and_reader() {
    let chosen = reader(ClaudeCode);
    let other = Reader {
        generation: 8,
        ..chosen.clone()
    };
    let different_model = Reader {
        model: "other".into(),
        ..chosen
    };
    let local = reader(LocalChat);
    let rights = Rights {
        reader: Some(&chosen),
        folders: &[folder(2), folder(3)],
        ..rights(&[CHANGE])
    };
    let ask = |rights: &Rights<'_>| {
        let Decision::Ask(question) = decide(change_in(2, &chosen), rights, &[]) else {
            panic!("needs permission")
        };
        assert!(
            matches!(question.step().folder, Some(Folder(2))),
            "original"
        );
        assert!(!question.remembers(), "only this list");
        question.confirm(None)
    };
    for changed in [
        Rights {
            current: View { step: 3, ..CURRENT },
            ..rights
        },
        Rights {
            current: View {
                errand: 5,
                ..CURRENT
            },
            ..rights
        },
        Rights {
            current: View {
                revision: 9,
                ..CURRENT
            },
            ..rights
        },
        Rights {
            folders: &[],
            ..rights
        },
        Rights {
            offered: &[],
            ..rights
        },
        Rights {
            reader: Some(&other),
            ..rights
        },
        Rights {
            reader: Some(&different_model),
            ..rights
        },
        Rights {
            reader: Some(&local),
            ..rights
        },
        Rights {
            reader: None,
            ..rights
        },
    ] {
        assert!(
            matches!(check(ask(&rights), &changed, &[]), Decision::No),
            "revoked"
        );
    }
    let Decision::Save(permit) = check(ask(&rights), &rights, &[]) else {
        panic!("save first")
    };
    let (_, approved, _) = permit.take();
    assert!(
        matches!(approved.value, Value::Words("first change")),
        "exact value"
    );
}

fn change_in(id: u64, recipient: &Reader) -> Step<'_> {
    Step {
        folder: Some(Folder(id)),
        recipient: Some(recipient),
        ..step(CHANGE, Value::Words("first change"))
    }
}

fn look_in(id: u64, recipient: &Reader) -> Step<'_> {
    Step {
        offer: LOOK,
        value: Value::Words("list files"),
        ..change_in(id, recipient)
    }
}

#[test]
fn a_yes_to_a_folder_covers_adding_there_and_each_list_of_changes_still_asks() {
    let chosen = reader(ClaudeCode);
    let mut rights = Rights {
        reader: Some(&chosen),
        folders: &[folder(2)],
        ..rights(&[LOOK, CHANGE])
    };
    let Decision::Ask(folder) = decide(look_in(2, &chosen), &rights, &[]) else {
        panic!("ask to work in this folder")
    };
    assert!(folder.remembers());
    let picked = Some(Cover::ThisFolder);
    let Decision::Go(permit) = check(folder.confirm(picked), &rights, &[]) else {
        panic!("allowed to look")
    };
    let grants = [permit.take().2.expect("folder grant")];
    let [add, change] = [Place::New(1), Place::In(Folder(2), 8)].map(|from| Move {
        file: File { id: 1, version: 1 },
        from,
        to: Place::In(Folder(2), 9),
        kind: Kind::Other,
        picked: By::Person,
        placed: By::Model,
        kept: None,
    });
    let none = BTreeSet::new();
    let (adds, changes) = (
        Reach::of(std::slice::from_ref(&add), &none),
        Reach::of(std::slice::from_ref(&change), &none),
    );
    for _ in 0..2 {
        rights.current.step += 1;
        let step = || {
            let mut slot = Slot::new(rights.current);
            let answer = slot.answer(rights.current, change_in(2, &chosen));
            answer.expect("first answer")
        };
        let Decision::Save(permit) = check::check(step(), &rights, &grants, &adds) else {
            panic!("adding goes ahead, saved first")
        };
        assert!(permit.take().2.is_none(), "nothing more to remember");
        let Decision::Ask(card) = check::check(step(), &rights, &grants, &changes) else {
            panic!("each list of changes asks")
        };
        assert!(!card.remembers(), "only this list");
        let Decision::Save(permit) = check::check(card.confirm(None), &rights, &grants, &changes)
        else {
            panic!("approved the list")
        };
        assert!(permit.take().2.is_none(), "no lasting trust from it");
        assert!(matches!(
            decide(look_in(2, &chosen), &rights, &grants),
            Decision::Go(_)
        ));
    }
}

#[test]
fn a_change_without_an_exact_list_asks_at_every_trust() {
    let chosen = reader(ClaudeCode);
    let rights = Rights {
        reader: Some(&chosen),
        folders: &[folder(2)],
        ..rights(&[CHANGE])
    };
    let full = [Setting {
        folder: Folder(2),
        trust: Trust::Change,
        reader: Some(chosen.clone()),
    }];
    for reach in [Reach::default(), Reach::of(&[], &BTreeSet::new())] {
        let answer = Slot::new(CURRENT).answer(CURRENT, change_in(2, &chosen));
        let decision = check::check(answer.expect("first"), &rights, &full, &reach);
        assert!(matches!(decision, Decision::Ask(card) if !card.remembers()));
    }
}

#[test]
fn grants_follow_only_the_approved_scope_until_revoked() {
    let chosen = reader(ClaudeCode);
    let other = Reader {
        generation: 8,
        ..chosen.clone()
    };
    let mut rights = Rights {
        reader: Some(&chosen),
        folders: &[folder(2), folder(3)],
        ..rights(&[LOOK, CHANGE])
    };
    let first = || look_in(2, &chosen);
    let Decision::Ask(question) = decide(first(), &rights, &[]) else {
        panic!("first use")
    };
    let picked = Some(Cover::ThisFolder);
    let Decision::Go(permit) = check(question.confirm(picked), &rights, &[]) else {
        panic!("approved")
    };
    let grants = [permit.take().2.expect("remember")];
    rights.current.step += 1;
    let again =
        |id, recipient, rights: &Rights<'_>| decide(look_in(id, recipient), rights, &grants);
    assert!(
        matches!(again(2, &chosen, &rights), Decision::Go(_)),
        "remembered"
    );
    assert!(
        matches!(decide(first(), &rights, &[]), Decision::Ask(_)),
        "revoked"
    );
    assert!(
        matches!(again(3, &chosen, &rights), Decision::Ask(_)),
        "other folder"
    );
    assert!(
        matches!(again(4, &chosen, &rights), Decision::No),
        "outside"
    );
    assert!(
        matches!(again(2, &other, &rights), Decision::No),
        "wrong recipient"
    );
    let Decision::Ask(once) = decide(change_in(2, &chosen), &rights, &grants) else {
        panic!("folder access is not approval for changes")
    };
    assert!(!once.remembers(), "one-time card");
    let Decision::Save(permit) = check(once.confirm(None), &rights, &[]) else {
        panic!("approved list")
    };
    assert!(
        permit.take().2.is_none(),
        "a one-time yes cannot become a grant"
    );
    rights.reader = Some(&other);
    assert!(
        matches!(again(2, &other, &rights), Decision::Ask(_)),
        "new account"
    );
}

#[test]
fn irreversible_effects_always_need_a_fresh_yes() {
    const fn example(effect: Effect) -> Ability {
        let mut ability = ABILITIES[1];
        ability.effect = effect;
        ability
    }
    const ACTIONS: [Ability; 4] = [
        example(Effect::Lasts),
        example(Effect::Send),
        example(Effect::Pay),
        example(Effect::DeletePermanently),
    ];
    for tool in &ACTIONS {
        let offer = Offer {
            tool,
            contract: Contract::Standard,
        };
        let offers = [offer];
        let mut rights = rights(&offers);
        for id in 1..=2 {
            rights.current.step = id;
            let action = step(offer, Value::Words("exact action"));
            let Decision::Ask(question) = decide(action, &rights, &[]) else {
                panic!("ask each time")
            };
            let Decision::Save(permit) = check(question.confirm(None), &rights, &[]) else {
                panic!("save first")
            };
            assert!(permit.take().2.is_none(), "no reusable grant");
        }
    }
}

fn sum(expression: &str, reader: &Reader) -> Option<String> {
    let offer = Menu::Exact.offers().next().expect("exact command");
    let offers = [offer];
    let rights = Rights {
        reader: Some(reader),
        ..rights(&offers)
    };
    let Decision::Go(permit) = decide(step(offer, Value::Words(expression)), &rights, &[]) else {
        return None;
    };
    permit.sum()?.render("about")
}

fn answer(input: &str, expected: &str) {
    assert_eq!(
        sum(input, &reader(ChatGpt)).as_deref(),
        Some(expected),
        "{input}"
    );
}

#[test]
fn a_bare_percentage_adjusts_the_running_amount() {
    answer("80 plus 20%", "96");
    answer("$80 minus 20%", "$64.00");
    answer("100 + 10 percent - 10%", "99");
    answer("$80 + 10% of $20", "$82.00");
    answer("80 + 20% * 2", "80.4");
}

#[test]
fn a_date_or_name_needs_explicit_arithmetic_intent() {
    for input in ["What's 9/11?", "what's 24/7?", "7-11", "what is 1984-2000?"] {
        assert_eq!(sum(input, &reader(ChatGpt)), None, "{input}");
    }
    answer("calculate 7-11", "-4");
    answer("calculate 9/11", "about 0.8182");
    answer("9 / 3", "3");
}

#[test]
fn a_number_alone_is_not_a_sum() {
    for input in [
        "What is 911?",
        "what's 1984",
        "what's 42",
        "(-2)",
        "five dollars",
    ] {
        assert_eq!(sum(input, &reader(ChatGpt)), None, "{input}");
    }
    answer("twenty percent", "0.2");
}

#[test]
fn rounding_is_labelled_and_only_happens_at_display() {
    answer("What's 10 divided by 3", "about 3.3333");
    answer("$10 divided by 3", "about $3.33");
    answer("15 percent off $49.99", "about $42.49");
    answer("7.5% of $19.99", "about $1.50");
    answer("-$1 / 8", "about -$0.13");
    answer("$9.999 + $0", "about $10.00");
    answer("$1 / 8 * 8", "$1.00");
}

#[test]
fn answers_group_thousands() {
    answer("$999.99 + $0.01", "$1,000.00");
    answer("-1234567 - 0.5", "-1,234,567.5");
}

#[test]
fn spoken_millions_and_halves() {
    answer("one million two thousand plus three", "1,002,003");
    answer("three and a half times four", "14");
}

#[test]
fn forty_exact_sums_without_sending_a_request() {
    let cases = [
        ("What's 18% of 240?", "43.2"),
        ("what is eighteen percent of two hundred and forty", "43.2"),
        ("How much is 20% off $75?", "$60.00"),
        ("five percent of seventy dollars", "$3.50"),
        ("12.5% of £80", "£10.00"),
        ("7.5% of $19.99", "about $1.50"),
        ("100% of zero", "0"),
        ("50% of (2 + 6)", "4"),
        ("3 / 4 * 100", "75"),
        ("two point five percent of 160", "4"),
        ("$0.10 + $0.20", "$0.30"),
        ("one dollar and nine cents plus eleven cents", "$1.20"),
        ("fifty cents times eight", "$4.00"),
        ("$1,234.56 - $234.56", "$1,000.00"),
        ("€9.99 × 3", "€29.97"),
        ("$4 / $2", "2"),
        ("$1 / 8", "about $0.13"),
        ("$10 / 3 * 3", "$10.00"),
        ("$19.99 - $20", "-$0.01"),
        ("three times two dollars and fifty cents", "$7.50"),
        ("zero plus five", "5"),
        ("nineteen minus twenty-one", "-2"),
        ("negative four times negative six", "24"),
        ("nine divided by twelve", "0.75"),
        ("one over three", "about 0.3333"),
        ("twenty three multiplied by four", "92"),
        ("two hundred and five plus ninety-five", "300"),
        ("one thousand two hundred forty minus forty", "1,200"),
        ("one point zero five plus zero point nine five", "2"),
        ("Calculate 2+3*4", "14"),
        ("(2 + 3) * 4", "20"),
        ("20 ÷ 5 ÷ 2", "2"),
        ("−(7 - 4) * 2", "-6"),
        ("3 - 4 - 5", "-6"),
        ("1 / 3 + 1 / 6", "0.5"),
        ("0.1+0.2", "0.3"),
        (".5 * .25", "0.125"),
        ("calculate 1/10000000000000000000", "0.0000000000000000001"),
        ("9007199254740992+1", "9,007,199,254,740,993"),
        (
            "99999999999999999999 * 99999999999999999999",
            "9,999,999,999,999,999,999,800,000,000,000,000,000,001",
        ),
    ];
    assert_eq!(cases.len(), 40);
    for connection in [ChatGpt, AnthropicKey, ClaudeCode, LocalChat] {
        let reader = reader(connection);
        for (input, exact) in cases {
            assert_eq!(
                sum(input, &reader).as_deref(),
                Some(exact),
                "{connection:?}: {input}"
            );
        }
    }
}

#[test]
fn everyday_arithmetic_and_conversions() {
    for (input, expected) in [
        ("what's 35 plus 10%?", "38.5"),
        ("$65.50 minus 12%", "$57.64"),
        ("20% + 15%", "35%"),
        ("75% - 30%", "45%"),
        ("18% tip on $32.50", "$5.85"),
        ("twenty percent tip on 54", "10.8"),
        ("12.5% off $240", "$210.00"),
        ("one hundred and twenty divided by three", "40"),
        ("two and a half times six", "15"),
        ("two million plus five thousand", "2,005,000"),
        ("one dollar and thirty cents times five", "$6.50"),
        ("$40 / 6", "about $6.67"),
        ("€29.95 + €5.05", "€35.00"),
        ("2 1/3 - 1 1/6", "about 1.1667"),
        ("1 3/4 * 8", "14"),
        ("2400/8", "300"),
        ("81/9", "9"),
        ("500-125", "375"),
        ("calculate 3/5", "0.6"),
        ("12 / 7", "about 1.7143"),
        ("2^10", "1,024"),
        ("3^4 + 5", "86"),
        ("sqrt(81) + sqrt(16)", "13"),
        ("sqrt(2)", "about 1.4142"),
        ("6!", "720"),
        ("55 mod 12", "7"),
        ("(2 + 3) * (7 - 4)", "15"),
        ("1.25 * 0.8", "1"),
        ("6 feet in inches", "72 inches"),
        ("2 miles to km", "about 3.2187 km"),
        ("250 cm in meters", "2.5 meters"),
        ("3 kg to grams", "3,000 grams"),
        ("32 fahrenheit in celsius", "0 celsius"),
        ("100 celsius in fahrenheit", "212 fahrenheit"),
        ("2 hours in minutes", "120 minutes"),
        ("1 week in days", "7 days"),
        ("50 mph to km/h", "80.4672 km/h"),
        ("1 liter in ml", "1,000 ml"),
        ("8 GB to MB", "8,000 MB"),
        ("5 feet 6 inches in cm", "167.64 cm"),
        ("18% of 240", "43.2"),
        ("0.1+0.2", "0.3"),
        ("1/3+1/3+1/3", "1"),
        ("240 + 18%", "283.2"),
        ("100 - 20%", "80"),
        ("15% tip on 86.40", "12.96"),
        ("1,234.50 * 3", "3,703.5"),
        ("5 feet 11 inches in cm", "180.34 cm"),
        ("72 fahrenheit to celsius", "about 22.2222 celsius"),
        ("3 cups in ml", "about 709.7647 ml"),
        ("2^64", "18,446,744,073,709,551,616"),
        ("(12+8)/4", "5"),
        ("sqrt(144)", "12"),
        ("19.99*3", "59.97"),
        ("1 mile in km", "about 1.6093 km"),
        ("60 mph in km/h", "about 96.5606 km/h"),
        ("2.5 kg in lb", "about 5.5116 lb"),
        ("9.99+4.50+12.01", "26.5"),
        ("1200/12", "100"),
        ("3 1/2 + 1 1/4", "4.75"),
        ("45 minutes + 30 minutes in hours", "1.25 hours"),
        ("5!", "120"),
        ("17 mod 5", "2"),
        ("64 GB in MB", "64,000 MB"),
        ("3 x 4", "12"),
        ("12 × 9", "108"),
        ("144 ÷ 12", "12"),
        ("-5 + 3", "-2"),
        ("eighteen percent of 240", "43.2"),
        ("20% discount off 59.90", "11.98"),
        ("350 grams in ounces", "about 12.3459 ounces"),
        ("2 weeks in hours", "336 hours"),
        ("1.1*1.1", "1.21"),
        ("4.35*100", "435"),
        ("1000000*1.05^10", "about 1,628,894.6268"),
        ("180 cm in feet", "about 5.9055 feet"),
        ("7 divided by 2", "3.5"),
        ("12 times 12", "144"),
        ("1.5 liters in cups", "about 6.3401 cups"),
        ("90 km/h in mph", "about 55.9234 mph"),
        ("10% + 5%", "15%"),
        ("$0.905 + $0", "about $0.91"),
        ("$0.00999 + $0", "about $0.01"),
        ("-$0.005 + $0", "about -$0.01"),
        ("68 Fahrenheit to Celsius", "20 celsius"),
        (
            "1000000000000000000000000/3",
            "about 333,333,333,333,333,333,333,333.3333",
        ),
    ] {
        answer(input, expected);
    }
}

#[test]
fn leave_ambiguous_unsupported_and_unbounded_questions_to_the_caller() {
    for input in [
        "what's 7 percent?",
        "what is 3/14?",
        "what's 11-22?",
        "what is 2024-2025?",
        "Jan 1 + 2 days",
        "2d6 + 1",
        "x = 5",
        "2 * pi",
        "10 bananas in apples",
        "2 USD in GBP",
        "1+1 and explain why",
        "sin(0)",
        "100 + random",
        "1;2 + 3",
        "20 meters to minutes",
        "1/0 + 3",
        "sqrt(-4)",
        "9^9^9",
        "1000000!",
        "2**3",
        "100 usd in eur",
        "1/0",
        "9^9^9^9",
        "system(1)",
        "what's 5 percent",
        "ans + 1",
        "2 + today",
        "20% tip",
        "20% discount",
        "0x10+1",
        "12/31/2025",
        "01/01/26",
        "2026-12-25",
        "2026-12-25 + 1",
        "3/2026",
        "8 Gb in MB",
    ] {
        assert_eq!(sum(input, &reader(ChatGpt)), None, "{input}");
    }
}

#[test]
fn work_limits_are_per_question() {
    answer(&format!("1{}", "+1".repeat(48)), "49");
    let calc = |s: &str| sum(s, &reader(ChatGpt));
    assert_eq!(calc(&format!("1{}", "+1".repeat(49))), None);
    assert_eq!(calc(&format!("{}^128", "9".repeat(508))), None);
    answer("1+1", "2");
}

#[test]
fn refuse_incomplete_ambiguous_or_hostile_expressions_in_full() {
    let calc = |s: &str| sum(s, &reader(ChatGpt));
    for bad in [
        "",
        " ",
        "2 +",
        "one divided",
        "two divided by",
        "one thousand and",
        "one thousand two hundred and",
        "two hundred zero",
        "three point",
        "zero over zero",
        "1/(3-3)",
        "1..2",
        "1,23",
        "two three",
        "one dollar and 100 cents",
        "2 $3",
        "€5 + $5",
        "$3 * $2",
        "5 / $1",
        "$4+2",
        "$8%",
        "% of 10",
        "2%%",
        "1+2)",
        "(1+2",
        "()",
        "NaN",
        "inf",
        "1e999999",
        "10^999999",
        "1+2; send it",
        "2\n+3",
        "0xFF",
        "2\u{202e}+3",
        "1\u{0}+1",
        "1 + 🚫",
        "open('x')",
    ] {
        assert_eq!(calc(bad), None, "{bad:?}");
    }
    let limit = format!("{}+0", "9".repeat(510));
    assert_eq!(calc(&limit), Some(["999"; 170].join(",")));
    assert_eq!(calc(&format!(" {limit}")), None);
    let nested = |n| format!("{}1+1{}", "(".repeat(n), ")".repeat(n));
    assert_eq!(calc(&nested(16)).as_deref(), Some("2"));
    assert_eq!(calc(&nested(17)), None);
}
