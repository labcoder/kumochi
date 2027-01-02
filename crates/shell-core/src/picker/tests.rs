use kumochi_protocol::message::{
    ConnectionKind::{self, AnthropicKey, ChatGpt, ClaudeCode, LocalChat},
    Effort::{self, High, Low, Max, Medium, XHigh},
    EffortSet, ModelChoice, ModelInfo, ModelName, ModelSlug, SavedChoice,
};

use super::{Chip, Click, DefaultEntry, Key, Outcome, Pick, Picker, changed_line, chip};
use crate::settings::Settings;
use crate::strings::{Strings, Text};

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
        send: Some(Pick::Model(choice)),
        close: false,
    }
}

/// Writes `choice` and closes.
fn closes(choice: ModelChoice) -> Outcome {
    Outcome {
        send: Some(Pick::Model(choice)),
        close: true,
    }
}

const NOTHING: Outcome = Outcome {
    send: None,
    close: false,
};

#[test]
fn the_chip_shows_the_level_that_would_be_sent_without_changing_the_choice() {
    let mut settings = offered();
    let wanted = choice("gpt-a", Max, ChatGpt);
    assert!(matches!(
        chip(&settings, Some(&wanted)),
        Chip::Model {
            effort: Some(Text::EffortHigh),
            ..
        }
    ));
    assert_eq!(wanted.effort, Max);
    assert_eq!(
        chip(&settings, Some(&choice("opus", Low, ClaudeCode))),
        Chip::PickAnother
    );
    let key = ConnectionKind::AnthropicKey;
    for levels in [&[][..], &[Low][..]] {
        settings.set_models(key, vec![info("opus", "Opus", levels)]);
        assert!(matches!(
            chip(&settings, Some(&choice("opus", High, key))),
            Chip::Model {
                effort: Some(Text::EffortProviderDefault),
                ..
            }
        ));
    }
    settings.set_models(ChatGpt, vec![info("gpt-a", "Luna", &[])]);
    assert_eq!(chip(&settings, Some(&wanted)), Chip::PickAnother);
}

#[test]
fn withdrawal_of_the_last_key_model_is_not_a_catalog_still_loading() {
    let mut settings = Settings::default();
    let key = ConnectionKind::AnthropicKey;
    let saved = choice("claude-next", High, key);
    assert_eq!(chip(&settings, Some(&saved)), Chip::Unknown);
    settings.set_models(key, vec![]);
    assert_eq!(chip(&settings, Some(&saved)), Chip::PickAnother);
}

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
    assert_eq!((name.as_str(), effort), ("Luna", Some(Text::EffortHigh)));
    assert_eq!(
        chip(&settings, Some(&choice("plain", Low, ClaudeCode))),
        Chip::PickAnother,
        "Claude Code must list the requested level"
    );
    assert_eq!(
        chip(&settings, Some(&choice("gpt-a", High, ClaudeCode))),
        Chip::PickAnother,
        "the same slug on another connection isn't offered"
    );
    assert_eq!(
        chip(&settings, Some(&choice("gpt-a", High, LocalChat))),
        Chip::PickAnother,
        "a saved local default never reads as the cloud model"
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
    assert_eq!(picker.highlight(&settings), Some(2));
    assert_eq!(picker.levels(&settings), [Medium, High, XHigh, Max]);
    assert_eq!(picker.level_highlight(&settings), None);
    let withdrawn = Picker::open(&settings, Some(choice("gone", Low, ChatGpt)));
    assert_eq!(
        (withdrawn.highlight(&settings), withdrawn.levels(&settings)),
        (None, Vec::new())
    );
}

#[test]
fn catalog_arrival_does_not_order_providers_or_change_the_checked_model() {
    let row = |slug| info(slug, slug, &[]);
    let opened = |settings: &Settings| {
        let picker = Picker::open(settings, Some(choice("shared", Low, ChatGpt)));
        let rows: Vec<_> = picker
            .rows(settings)
            .iter()
            .map(|(connection, model)| (*connection, model.slug.as_str().to_owned()))
            .collect();
        (rows, picker.highlight(settings))
    };
    let mut settings = Settings::default();
    settings.set_models(ClaudeCode, vec![row("shared")]);
    settings.set_models(ChatGpt, vec![row("z-first"), row("shared")]);
    settings.set_models(AnthropicKey, vec![row("key")]);
    let mut rows = [
        (ChatGpt, "z-first"),
        (ChatGpt, "shared"),
        (AnthropicKey, "key"),
        (ClaudeCode, "shared"),
    ]
    .map(|(connection, slug)| (connection, slug.to_owned()))
    .to_vec();
    assert_eq!(opened(&settings), (rows.clone(), Some(1)));

    settings.set_models(ChatGpt, vec![row("z-first"), row("shared")]);
    assert_eq!(opened(&settings), (rows.clone(), Some(1)));

    settings.set_models(ChatGpt, vec![row("shared"), row("z-first")]);
    rows.swap(0, 1);
    assert_eq!(opened(&settings), (rows, Some(0)));
}

#[test]
fn the_levels_follow_the_picked_model_never_the_highlight() {
    let settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("gpt-a", Medium, ChatGpt)));
    for _ in 0..3 {
        assert_eq!(picker.key(&settings, Key::Down), NOTHING);
        assert_eq!(picker.levels(&settings), [Low, Medium, High]);
    }
    assert_eq!(picker.highlight(&settings), Some(3));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.highlight(&settings), Some(3), "the list's end holds");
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
    assert_eq!(picker.highlight(&settings), None);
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
    assert_eq!(picker.highlight(&settings), Some(0));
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
        (slugs(&picker, &settings).len(), picker.highlight(&settings)),
        (0, None)
    );
    assert_eq!(picker.key(&settings, Key::Enter), NOTHING);
    picker.search(&settings, "");
    assert_eq!(picker.highlight(&settings), Some(0));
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
    assert_eq!(picker.level_highlight(&settings), Some(High));
    assert_eq!(picker.key(&settings, Key::Up), NOTHING);
    assert_eq!(picker.level_highlight(&settings), Some(Low));
    assert_eq!(picker.key(&settings, Key::Up), NOTHING);
    assert_eq!(
        picker.level_highlight(&settings),
        Some(Low),
        "the first level holds"
    );
    assert_eq!(picker.highlight(&settings), Some(1), "the list didn't move");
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
    assert_eq!(picker.level_highlight(&settings), Some(Medium));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.key(&settings, Key::Left), NOTHING);
    assert_eq!(picker.level_highlight(&settings), None, "back in the list");
    assert_eq!(picker.key(&settings, Key::Right), NOTHING, "Opus again");
    assert_eq!(picker.level_highlight(&settings), Some(Medium));
    assert_eq!(picker.key(&settings, Key::Tab), NOTHING);
    assert_eq!(picker.level_highlight(&settings), None, "Tab goes back too");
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

#[test]
fn a_catalog_change_under_an_open_picker_leaves_no_stale_place() {
    let mut settings = offered();
    let mut picker = Picker::open(&settings, Some(choice("gpt-a", Low, ChatGpt)));
    for _ in 0..3 {
        assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    }
    assert_eq!(
        picker.key(&settings, Key::Tab),
        stays(choice("plain", Low, ClaudeCode))
    );
    settings.set_models(ClaudeCode, vec![info("opus", "Opus", &[Medium, High])]);
    assert_eq!(picker.highlight(&settings), None, "row 3 is gone");
    assert_eq!(picker.key(&settings, Key::Enter), NOTHING);
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.highlight(&settings), Some(0));

    let mut picker = Picker::open(&settings, Some(choice("opus", High, ClaudeCode)));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(
        picker.key(&settings, Key::Right),
        NOTHING,
        "already Opus at High"
    );
    assert_eq!(picker.level_highlight(&settings), Some(High));
    settings.set_models(ClaudeCode, vec![info("opus", "Opus", &[Medium])]);
    assert_eq!(picker.level_highlight(&settings), None, "Opus dropped High");
    assert_eq!(picker.key(&settings, Key::Up), NOTHING);
    assert_eq!(
        picker.highlight(&settings),
        Some(1),
        "the keys are back in the list"
    );
    settings.set_models(ClaudeCode, vec![info("opus", "Opus", &[Medium, High])]);
    assert_eq!(
        picker.level_highlight(&settings),
        None,
        "High is back; the keys aren't"
    );
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.highlight(&settings), Some(2));
}

#[test]
fn the_same_slug_on_two_connections_is_two_models() {
    let mut settings = Settings::default();
    settings.set_models(ChatGpt, vec![info("x", "X", &[Low])]);
    settings.set_models(ClaudeCode, vec![info("x", "X", &[High])]);
    let mut picker = Picker::open(&settings, Some(choice("x", High, ClaudeCode)));
    assert_eq!(picker.highlight(&settings), Some(1));
    assert_eq!(picker.levels(&settings), [High]);
    assert_eq!(
        picker.press_model(&settings, 0, Click::Single),
        stays(choice("x", Low, ChatGpt))
    );
}

#[test]
fn an_empty_catalog_offers_nothing_to_press() {
    let settings = Settings::default();
    let mut picker = Picker::open(&settings, Some(choice("gpt-a", Low, ChatGpt)));
    assert_eq!(slugs(&picker, &settings), Vec::<String>::new());
    assert_eq!(picker.highlight(&settings), None);
    for key in [Key::Down, Key::Right, Key::Tab, Key::Enter] {
        assert_eq!(picker.key(&settings, key), NOTHING, "{key:?}");
    }
    assert_eq!(picker.press_model(&settings, 0, Click::Double), NOTHING);
    assert_eq!(picker.press_level(&settings, Low), NOTHING);
}

/// C8. Mutations: show Use the default in the default's own picker; keep local models in a
/// chat's; let a search hide the entry.
#[test]
fn a_chats_picker_reaches_use_the_default_above_the_list_and_offers_no_local_model() {
    let mut settings = offered();
    settings.set_models(ConnectionKind::LocalChat, vec![info("here", "Here", &[])]);
    let own = choice("gpt-b", High, ChatGpt);
    let entry = |ticked, highlighted| {
        Some(DefaultEntry {
            ticked,
            highlighted,
        })
    };

    let mut global = Picker::open(&settings, Some(own.clone()));
    assert_eq!(global.default_entry(), None);
    assert_eq!(
        slugs(&global, &settings),
        ["gpt-a", "gpt-b", "opus", "plain", "here"]
    );
    for _ in 0..2 {
        assert_eq!(global.key(&settings, Key::Up), NOTHING);
    }
    assert_eq!(
        global.highlight(&settings),
        Some(0),
        "nothing above the list"
    );

    let mut picker = Picker::for_chat(&settings, &SavedChoice::Chosen(own), None);
    assert_eq!(
        slugs(&picker, &settings),
        ["gpt-a", "gpt-b", "opus", "plain"]
    );
    assert_eq!(
        (picker.highlight(&settings), picker.default_entry()),
        (Some(1), entry(false, false))
    );
    for _ in 0..2 {
        assert_eq!(picker.key(&settings, Key::Up), NOTHING);
    }
    assert_eq!(
        (picker.highlight(&settings), picker.default_entry()),
        (None, entry(false, true))
    );
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.highlight(&settings), Some(0));
    picker.search(&settings, "no such model");
    assert_eq!(picker.key(&settings, Key::Up), NOTHING);
    assert_eq!(
        picker.default_entry(),
        entry(false, true),
        "the search keeps it"
    );
    assert_eq!(
        picker.key(&settings, Key::Enter),
        Outcome {
            send: Some(Pick::Default),
            close: true
        }
    );
    assert_eq!(
        (picker.default_entry(), picker.picked()),
        (entry(true, true), None)
    );
}

/// Mutation: compare a pick with the default the chat follows, as if it were its own choice.
#[test]
fn a_chat_on_the_default_opens_on_the_entry_and_picking_the_defaults_model_sets_it() {
    let settings = offered();
    let luna = choice("gpt-a", High, ChatGpt);
    let mut picker = Picker::for_chat(&settings, &SavedChoice::Inherit, Some(luna.clone()));
    assert_eq!(
        picker.default_entry(),
        Some(DefaultEntry {
            ticked: true,
            highlighted: true
        })
    );
    assert_eq!((picker.highlight(&settings), picker.picked()), (None, None));
    assert_eq!(
        picker.levels(&settings),
        [Low, Medium, High],
        "the default's"
    );
    assert_eq!(
        picker.key(&settings, Key::Enter),
        Outcome {
            send: None,
            close: true
        },
        "it follows the default already"
    );

    let mut picker = Picker::for_chat(&settings, &SavedChoice::Inherit, Some(luna.clone()));
    assert_eq!(picker.key(&settings, Key::Down), NOTHING);
    assert_eq!(picker.key(&settings, Key::Enter), closes(luna.clone()));
    assert_eq!(
        (picker.default_entry(), picker.picked()),
        (
            Some(DefaultEntry {
                ticked: false,
                highlighted: false
            }),
            Some(&luna)
        )
    );
}

#[test]
fn the_debug_never_prints_the_search() {
    let settings = offered();
    let mut picker = Picker::open(&settings, None);
    picker.search(&settings, "MARKER-7f3a");
    let printed = format!("{picker:?}");
    assert!(!printed.contains("MARKER-7f3a"), "{printed}");
    assert!(printed.contains("query_len: 11"), "{printed}");
    let as_list = format!("{:?}", "MARKER-7f3a".as_bytes());
    assert!(
        !printed.contains(as_list.trim_matches(['[', ']'])),
        "{printed}"
    );
}

#[test]
fn a_change_line_names_the_catalogs_model_and_its_level_else_the_id() {
    let settings = offered();
    let strings = Strings::english();
    let line =
        |choice: Option<&ModelChoice>| changed_line(&strings, settings.model_choices(), choice);
    assert_eq!(
        line(Some(&choice("gpt-b", High, ChatGpt))),
        "Now on Terra · High"
    );
    assert_eq!(
        line(Some(&choice("plain", Low, ClaudeCode))),
        "Now on Plain"
    );
    assert_eq!(
        line(Some(&choice("gpt-b", XHigh, ClaudeCode))),
        "Now on gpt-b · Extra high"
    );
    assert_eq!(
        line(Some(&choice("local-0000000000000007", Low, LocalChat))),
        "Now on a model on this computer"
    );
    assert_eq!(line(None), "Now on the default model");
}
