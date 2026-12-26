//! Compile the same rules as a separate test target, without the brain's module tree.

#[path = "mod.rs"]
mod agent;

use agent::ability::{ABILITIES, Ability, Contract, Effect, Menu, Offer};
use agent::check::{Decision, Folder, Grant, Reader, Rights, Slot, Step, Value, View, check};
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
        reader: None,
        outside_content: false,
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

fn decide<'a>(step: Step<'a>, rights: &Rights<'_>, grants: &[Grant]) -> Decision<'a> {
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
    let rights = rights(&offers);
    let draw = offers[0];
    let list = offers
        .iter()
        .find(|offer| offer.tool.name == "list_tasks")
        .expect("main only");
    let allowed =
        |offer, value| matches!(decide(step(offer, value), &rights, &[]), Decision::Go(_));
    let over = format!("{}a", "é".repeat(8192));
    assert!(allowed(draw, Value::Words(&over[..16 * 1024])), "16 KiB");
    assert!(!allowed(draw, Value::Words(&over)), "one byte over");
    assert!(allowed(*list, Value::Nothing), "empty form");
    assert!(!allowed(*list, Value::Words("")), "no argument allowed");
}

#[test]
fn an_approval_is_for_the_same_view_offer_folder_and_reader() {
    let menu = menu(ClaudeCode);
    let draft = menu[1];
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
        folders: &[Folder(2), Folder(3)],
        ..rights(&menu)
    };
    let ask = |rights: &Rights<'_>| {
        let Decision::Ask(question) = decide(draft_in(draft, 2, &chosen), rights, &[]) else {
            panic!("needs permission")
        };
        assert!(
            matches!(question.step().folder, Some(Folder(2))),
            "original"
        );
        assert!(question.remembers(), "the card must say what is remembered");
        question.confirm()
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
            offered: &menu[..1],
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
        matches!(approved.value, Value::Words("first draft")),
        "exact value"
    );
}

fn draft_in(draft: Offer, id: u64, recipient: &Reader) -> Step<'_> {
    Step {
        folder: Some(Folder(id)),
        recipient: Some(recipient),
        ..step(draft, Value::Words("first draft"))
    }
}

#[test]
fn grants_follow_only_the_approved_scope_until_revoked() {
    let menu = menu(ClaudeCode);
    let chosen = reader(ClaudeCode);
    let other = Reader {
        generation: 8,
        ..chosen.clone()
    };
    let mut rights = Rights {
        reader: Some(&chosen),
        folders: &[Folder(2), Folder(3)],
        ..rights(&menu)
    };
    let first = || draft_in(menu[1], 2, &chosen);
    let Decision::Ask(question) = decide(first(), &rights, &[]) else {
        panic!("first use")
    };
    let Decision::Save(permit) = check(question.confirm(), &rights, &[]) else {
        panic!("approved")
    };
    let grants = [permit.take().2.expect("remember")];
    rights.current.step += 1;
    let again = |id, recipient, rights: &Rights<'_>| {
        decide(draft_in(menu[1], id, recipient), rights, &grants)
    };
    assert!(
        matches!(again(2, &chosen, &rights), Decision::Save(_)),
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
    rights.outside_content = true;
    let Decision::Ask(once) = again(2, &chosen, &rights) else {
        panic!("outside instructions")
    };
    assert!(!once.remembers(), "one-time card");
    rights.outside_content = false;
    let Decision::Save(permit) = check(once.confirm(), &rights, &[]) else {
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
    const ACTIONS: [Ability; 3] = [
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
            let Decision::Save(permit) = check(question.confirm(), &rights, &[]) else {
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
    permit.sum()
}

#[test]
fn forty_exact_sums_without_sending_a_request() {
    let cases = [
        ("What's 18% of 240?", "43.2"),
        ("what is eighteen percent of two hundred and forty", "43.2"),
        ("How much is 20% off $75?", "$60.00"),
        ("five percent of seventy dollars", "$3.50"),
        ("12.5% of £80", "£10.00"),
        ("7.5% of $19.99", "$1.49925"),
        ("100% of zero", "0"),
        ("50% of (2 + 6)", "4"),
        ("3 / 4 * 100", "75"),
        ("two point five percent of 160", "4"),
        ("$0.10 + $0.20", "$0.30"),
        ("one dollar and nine cents plus eleven cents", "$1.20"),
        ("fifty cents times eight", "$4.00"),
        ("$1,234.56 - $234.56", "$1000.00"),
        ("€9.99 × 3", "€29.97"),
        ("$4 / $2", "2"),
        ("$1 / 8", "$0.125"),
        ("$10 / 3 * 3", "$10.00"),
        ("$19.99 - $20", "-$0.01"),
        ("three times two dollars and fifty cents", "$7.50"),
        ("zero plus five", "5"),
        ("nineteen minus twenty-one", "-2"),
        ("negative four times negative six", "24"),
        ("nine divided by twelve", "0.75"),
        ("one over three", "1/3"),
        ("twenty three multiplied by four", "92"),
        ("two hundred and five plus ninety-five", "300"),
        ("one thousand two hundred forty minus forty", "1200"),
        ("one point zero five plus zero point nine five", "2"),
        ("Calculate 2+3*4", "14"),
        ("(2 + 3) * 4", "20"),
        ("20 ÷ 5 ÷ 2", "2"),
        ("−(7 - 4) * 2", "-6"),
        ("3 - 4 - 5", "-6"),
        ("1 / 3 + 1 / 6", "0.5"),
        ("0.1+0.2", "0.3"),
        (".5 * .25", "0.125"),
        ("1/10000000000000000000", "1/10000000000000000000"),
        ("9007199254740992+1", "9007199254740993"),
        (
            "99999999999999999999 * 99999999999999999999",
            "9999999999999999999800000000000000000001",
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
    assert_eq!(calc(&"9".repeat(512)), Some("9".repeat(512)));
    assert_eq!(calc(&"9".repeat(513)), None);
    let nested = |n| format!("{}2{}", "(".repeat(n), ")".repeat(n));
    assert_eq!(calc(&nested(16)).as_deref(), Some("2"));
    assert_eq!(calc(&nested(17)), None);
}
