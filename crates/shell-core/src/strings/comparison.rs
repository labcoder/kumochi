use std::collections::BTreeMap;

use fluent_syntax::ast::{Entry, Expression, Pattern, PatternElement, VariantKey};

/// Messages the same in every language: names, key names, units and months that spell alike.
const UNCHANGED: [&str; 42] = [
    "date-label[2]",
    "date-label[3]",
    "date-label[5]",
    "date-label[6]",
    "date-label[7]",
    "date-label[9]",
    "date-label[10]",
    "date-label[11]",
    "report-details[windows]",
    "report-details[macos]",
    "keycap-ctrl",
    "keycap-alt",
    "keycap-win",
    "keycap-control",
    "keycap-function",
    "tasks-ago-minutes",
    "tasks-ago-hours",
    "panel-chat",
    "settings-general",
    "settings-models-chat",
    "settings-local-light",
    "settings-local-balanced",
    "settings-local-strong",
    "appearance-kumo-style",
    "github-provider",
    "about-license",
    "voice-juniper",
    "voice-supertonic",
    "voice-language-english",
    "voice-language-spanish",
    "voice-language-french",
    "voice-language-brazilian-portuguese",
    "voice-supertonic-name",
    "voice-graphics-card-name",
    "voice-runtime-package",
    "voice-lfm3-audio",
    "voice-default-model",
    "voice-spoken-replies-name",
    "voice-model-line",
    "accounts-provider",
    "anthropic-provider",
    "claude-provider",
];

fn messages(source: &str) -> Result<BTreeMap<String, Pattern<&str>>, String> {
    let resource = fluent_syntax::parser::parse_runtime(source)
        .map_err(|(_, errors)| format!("invalid catalog: {errors:?}"))?;
    let mut messages = BTreeMap::new();
    for entry in resource.body {
        let (id, value) = match entry {
            Entry::Message(m) if m.attributes.is_empty() => (m.id.name.to_owned(), m.value),
            Entry::Term(t) if t.attributes.is_empty() => (format!("-{}", t.id.name), Some(t.value)),
            _ => return Err("unexpected catalog entry".to_owned()),
        };
        let value = value.ok_or_else(|| format!("{id}: missing value"))?;
        if messages.insert(id.clone(), value).is_some() {
            return Err(format!("{id}: duplicate"));
        }
    }
    Ok(messages)
}

fn compare(english: &str, translation: &str, unchanged: &[&str]) -> Result<(), String> {
    let mut translated = messages(translation)?;
    for (id, source) in messages(english)? {
        let target = translated
            .remove(&id)
            .ok_or_else(|| format!("{id}: missing"))?;
        pattern(&id, &source, &target, unchanged)?;
    }
    if let Some(id) = translated.keys().next() {
        return Err(format!("{id}: extra"));
    }
    Ok(())
}

fn pattern(
    id: &str,
    source: &Pattern<&str>,
    target: &Pattern<&str>,
    unchanged: &[&str],
) -> Result<(), String> {
    let text = |p: &Pattern<&str>| {
        p.elements
            .iter()
            .filter_map(|element| match element {
                PatternElement::TextElement { value } => Some(*value),
                PatternElement::Placeable { .. } => None,
            })
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let words = text(source);
    if words.chars().any(char::is_alphabetic) && words == text(target) && !unchanged.contains(&id) {
        return Err(format!("{id}: untranslated"));
    }
    let mut available = expressions(target);
    for expression in expressions(source) {
        let matches = |other: &&Expression<&str>| match (expression, *other) {
            (Expression::Select { selector: a, .. }, Expression::Select { selector: b, .. }) => {
                a == b
            }
            _ => expression == *other,
        };
        let index = available
            .iter()
            .position(matches)
            .ok_or_else(|| format!("{id}: wrong placeable"))?;
        let other = available.swap_remove(index);
        if let (
            Expression::Select { variants, .. },
            Expression::Select {
                variants: choices, ..
            },
        ) = (expression, other)
        {
            let mut choices: Vec<_> = choices.iter().collect();
            for variant in variants {
                let at = choices
                    .iter()
                    .position(|v| v.key == variant.key && v.default == variant.default)
                    .ok_or_else(|| format!("{id}: wrong branch {:?}", variant.key))?;
                let choice = choices.swap_remove(at);
                let (VariantKey::Identifier { name: key }
                | VariantKey::NumberLiteral { value: key }) = variant.key;
                pattern(
                    &format!("{id}[{key}]"),
                    &variant.value,
                    &choice.value,
                    unchanged,
                )?;
            }
            if !choices.is_empty() {
                return Err(format!("{id}: extra branch"));
            }
        }
    }
    if !available.is_empty() {
        return Err(format!("{id}: extra placeable"));
    }
    Ok(())
}

fn expressions<'a>(p: &'a Pattern<&'a str>) -> Vec<&'a Expression<&'a str>> {
    p.elements
        .iter()
        .filter_map(|element| match element {
            PatternElement::Placeable { expression } => Some(expression),
            PatternElement::TextElement { .. } => None,
        })
        .collect()
}

#[test]
fn spanish_has_every_message_with_its_variables_and_branches() {
    compare(super::ENGLISH, super::SPANISH, &UNCHANGED).expect("the Spanish catalog");
}

/// The brain's sign-in pages, its only text for the person; the rest is for the model or the voice.
#[test]
fn spanish_has_every_sign_in_page() {
    let pages: Vec<_> = include_str!("../../../../locales/en/brain.ftl")
        .lines()
        .filter(|line| line.starts_with("callback-"))
        .collect();
    assert_eq!(pages.len(), 3);
    let spanish = include_str!("../../../../locales/es/brain.ftl");
    compare(&pages.join("\n"), spanish, &[]).expect("the Spanish pages");
}

#[test]
fn only_words_and_order_can_change_in_each_branch() {
    let source = "brand = ACME\n-name = Example\nline = Run { -name } with { $who }\nitems = { $count ->\n    [one] One file\n   *[other] { $count } files\n}\n";
    let good = "brand = ACME\n-name = Zzz\nline = { $who } xxx { -name }\nitems = { $count ->\n   *[other] { $count } yyy\n    [one] Xxx\n}\n";
    let check = |value: &str| compare(source, value, &["brand"]);
    check(good).expect("terms, placeables and branches may move");
    for (from, to, failure) in [
        ("brand = ACME\n", "", "missing"),
        ("brand = ACME", "brand = ACME\nextra = More", "extra"),
        ("-name = Zzz", "-name = Example", "untranslated"),
        ("{ $who }", "{ $whose }", "wrong placeable"),
        ("{ -name }", "{ brand }", "wrong placeable"),
        ("{ -name }", "{ -name } { -name }", "extra placeable"),
        ("[one]", "[two]", "wrong branch"),
        ("[one] Xxx", "[one]  ONE  file", "untranslated"),
        ("yyy", "yyy\n    [two] More", "extra branch"),
        ("{ $count } yyy", "yyy", "wrong placeable"),
        ("{ $who }", "{", "invalid catalog"),
    ] {
        let error = check(&good.replace(from, to)).expect_err("bad translation escaped review");
        assert!(error.contains(failure), "{from} → {to}: {error}");
    }
}
