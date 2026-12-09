use kumochi_protocol::message::{
    ConnectionKind::{self, ChatGpt, ClaudeCode},
    Effort::{self, High, Low, Max, Medium, XHigh},
    EffortSet, ModelChoice, ModelInfo, ModelName, ModelSlug,
};

use super::{Chip, Click, Key, Outcome, Picker, chip};
use crate::settings::Settings;

fn info(slug: &str, name: &str, levels: &[Effort]) -> ModelInfo {
    ModelInfo {
        slug: ModelSlug::new(slug).expect("slug"),
        display_name: ModelName::new(name).expect("name"),
        supported_efforts: EffortSet::new(levels.iter().copied()),
    }
}

fn choice(slug: &str, effort: Effort, connection: ConnectionKind) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(slug).expect("slug"),
        effort,
        connection,
    }
}

/// Claude Code's catalog arrives before `ChatGPT`'s; the list still starts with `ChatGPT`.
fn offered() -> Settings {
    let mut settings = Settings::default();
    settings.set_models(
        ClaudeCode,
        vec![
            info("opus", "Opus", &[Medium, High, XHigh, Max]),
            info("plain", "Plain", &[]),
        ],
    );
    settings.set_models(
        ChatGpt,
        vec![
            info("gpt-a", "Luna", &[Low, Medium, High]),
            info("gpt-b", "Terra", &[Low, High]),
        ],
    );
    settings
}

fn slugs(picker: &Picker, settings: &Settings) -> Vec<String> {
    picker
        .rows(settings)
        .iter()
        .map(|(_, model)| model.slug.as_str().to_owned())
        .collect()
}

/// Writes `choice` and keeps the popover open.
fn stays(choice: ModelChoice) -> Outcome {
    Outcome {
        send: Some(choice),
        close: false,
    }
}

/// Writes `choice` and closes.
fn closes(choice: ModelChoice) -> Outcome {
    Outcome {
        send: Some(choice),
        close: true,
    }
}

const NOTHING: Outcome = Outcome {
    send: None,
    close: false,
};

#[test]
fn the_chip_names_an_offered_choice_and_asks_for_another_once_none_offers_it() {
    let mut settings = Settings::default();
    let luna = choice("gpt-a", High, ChatGpt);
    assert_eq!(
        chip(&settings, Some(&luna)),
        Chip::Unknown,
        "no catalog yet"
    );
    settings = offered();
    assert_eq!(chip(&settings, None), Chip::Unknown);
    let Chip::Model { name, effort } = chip(&settings, Some(&luna)) else {
        panic!("Luna is offered");
    };
    assert_eq!((name.as_str(), effort), ("Luna", Some(High)));
    let Chip::Model { name, effort } = chip(&settings, Some(&choice("plain", Low, ClaudeCode)))
    else {
        panic!("Plain is offered");
    };
    assert_eq!(
        (name.as_str(), effort),
        ("Plain", None),
        "Plain lists no levels"
    );
    assert_eq!(
        chip(&settings, Some(&choice("gpt-a", High, ClaudeCode))),
        Chip::PickAnother,
        "the same slug on another connection isn't offered"
    );
    settings.set_models(ChatGpt, vec![info("gpt-b", "Terra", &[Low, High])]);
    assert_eq!(chip(&settings, Some(&luna)), Chip::PickAnother, "withdrawn");
}

#[test]
fn it_opens_on_the_current_choice_with_the_connections_in_a_fixed_order() {
    let settings = offered();
    let picker = Picker::open(&settings, Some(choice("opus", XHigh, ClaudeCode)));
    assert_eq!(
        slugs(&picker, &settings),
        ["gpt-a", "gpt-b", "opus", "plain"]
    );
    assert_eq!(picker.highlight(), Some(2));
    assert_eq!(picker.levels(&settings), [Medium, High, XHigh, Max]);
    assert_eq!(picker.level_highlight(), None);
    let withdrawn = Picker::open(&settings, Some(choice("gone", Low, ChatGpt)));
    assert_eq!(
        (withdrawn.highlight(), withdrawn.levels(&settings)),
        (None, Vec::new())
    );
}

#[test]
fn the_levels_follow_the_picked_model_never_the_highlight() {
    let settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("gpt-a", Medium, ChatGpt)));
    for _ in 0..3 {
        assert_eq!(picker.key(&settings, Key::Down), NOTHING);
        assert_eq!(picker.levels(&settings), [Low, Medium, High]);
    }
    assert_eq!(picker.highlight(), Some(3));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.highlight(), Some(3), "the list's end holds");
    assert_eq!(picker.picked(), Some(&choice("gpt-a", Medium, ChatGpt)));
}

#[test]
fn a_model_press_picks_it_and_stays_open_keeping_the_level_or_the_nearest_below() {
    let settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("gpt-a", Medium, ChatGpt)));
    assert_eq!(
        picker.press_model(&settings, 1, Click::Single),
        stays(choice("gpt-b", Low, ChatGpt)),
        "Terra lists no Medium: the nearest below"
    );
    assert_eq!(picker.levels(&settings), [Low, High]);
    assert_eq!(
        picker.press_model(&settings, 1, Click::Single),
        NOTHING,
        "already picked"
    );
    assert_eq!(
        picker.press_level(&settings, High),
        closes(choice("gpt-b", High, ChatGpt))
    );
    assert_eq!(
        picker.press_model(&settings, 2, Click::Single),
        stays(choice("opus", High, ClaudeCode)),
        "Opus lists High: kept across connections"
    );
    assert_eq!(
        picker.press_model(&settings, 3, Click::Double),
        closes(choice("plain", High, ClaudeCode)),
        "a double-click closes; a model with no levels keeps the level"
    );
    assert_eq!(
        picker.press_model(&settings, 4, Click::Single),
        NOTHING,
        "no such row"
    );
}

#[test]
fn the_first_pick_with_nothing_chosen_starts_low() {
    let settings = offered();
    let mut picker = Picker::open(&settings, None);
    assert_eq!(picker.highlight(), None);
    assert_eq!(
        picker.press_model(&settings, 2, Click::Single),
        stays(choice("opus", Medium, ClaudeCode)),
        "Opus's lowest is Medium"
    );
}

#[test]
fn a_level_press_closes_and_one_the_model_doesnt_list_does_nothing() {
    let settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("gpt-b", Low, ChatGpt)));
    assert_eq!(picker.press_level(&settings, Medium), NOTHING);
    assert_eq!(
        picker.press_level(&settings, Low),
        Outcome {
            send: None,
            close: true
        },
        "the same level closes with nothing to write"
    );
    let mut none = Picker::open(&settings, None);
    assert_eq!(none.press_level(&settings, Low), NOTHING);
}

#[test]
fn search_filters_only_the_list_and_keeps_the_picked_models_levels() {
    let settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("opus", XHigh, ClaudeCode)));
    picker.search(&settings, "  LUN ");
    assert_eq!(slugs(&picker, &settings), ["gpt-a"], "by name, in any case");
    assert_eq!(picker.query(), "  LUN ");
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(
        picker.levels(&settings),
        [Medium, High, XHigh, Max],
        "Opus's, though hidden"
    );
    picker.search(&settings, "gpt-");
    assert_eq!(
        slugs(&picker, &settings),
        ["gpt-a", "gpt-b"],
        "slugs match too"
    );
    picker.search(&settings, "nothing");
    assert_eq!(
        (slugs(&picker, &settings).len(), picker.highlight()),
        (0, None)
    );
    assert_eq!(picker.key(&settings, Key::Enter), NOTHING);
    picker.search(&settings, "");
    assert_eq!(picker.highlight(), Some(0));
}

#[test]
fn the_keys_pick_a_model_move_to_its_levels_and_commit_one() {
    let settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("gpt-a", High, ChatGpt)));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(
        picker.key(&settings, Key::Tab),
        stays(choice("gpt-b", High, ChatGpt))
    );
    assert_eq!(picker.level_highlight(), Some(High));
    assert_eq!(picker.key(&settings, Key::Up), NOTHING);
    assert_eq!(picker.level_highlight(), Some(Low));
    assert_eq!(picker.key(&settings, Key::Up), NOTHING);
    assert_eq!(picker.level_highlight(), Some(Low), "the first level holds");
    assert_eq!(picker.highlight(), Some(1), "the list didn't move");
    assert_eq!(
        picker.key(&settings, Key::Enter),
        closes(choice("gpt-b", Low, ChatGpt))
    );

    let mut picker = Picker::open(&settings, Some(choice("gpt-a", Low, ChatGpt)));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(
        picker.key(&settings, Key::Right),
        stays(choice("opus", Medium, ClaudeCode))
    );
    assert_eq!(picker.level_highlight(), Some(Medium));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.key(&settings, Key::Left), NOTHING);
    assert_eq!(picker.level_highlight(), None, "back in the list");
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(
        picker.key(&settings, Key::Enter),
        closes(choice("plain", Medium, ClaudeCode))
    );
}

#[test]
fn escape_closes_and_keeps_what_was_picked() {
    let settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("gpt-a", Low, ChatGpt)));
    assert_eq!(
        picker.press_model(&settings, 2, Click::Single),
        stays(choice("opus", Medium, ClaudeCode))
    );
    assert_eq!(
        picker.key(&settings, Key::Escape),
        Outcome {
            send: None,
            close: true
        }
    );
    assert_eq!(picker.picked(), Some(&choice("opus", Medium, ClaudeCode)));
}
