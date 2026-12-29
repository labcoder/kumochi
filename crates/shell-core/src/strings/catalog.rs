use fluent_bundle::{FluentArgs, FluentBundle, FluentResource};

use super::Strings;
use crate::platform::{TRAY_MENU, credential::STORE_NAME};

/// A compiled catalog shared by the threads that each load their own Fluent bundle.
#[derive(Clone, Copy, Debug)]
pub struct Catalog {
    language: &'static str,
    source: &'static str,
}

impl Catalog {
    /// The complete fallback shipped in every build.
    pub const ENGLISH: Self = Self {
        language: "en",
        source: super::ENGLISH,
    };

    /// One neutral Spanish, for every Spanish tag.
    pub(super) const SPANISH: Self = Self {
        language: "es",
        source: super::SPANISH,
    };

    /// The first shipped language in system preference order, given primary language subtags.
    pub fn preferred<'a>(languages: impl IntoIterator<Item = &'a str>) -> Self {
        Self::select(languages, &[Self::ENGLISH, Self::SPANISH])
    }

    fn select<'a>(languages: impl IntoIterator<Item = &'a str>, shipped: &[Self]) -> Self {
        languages
            .into_iter()
            .find_map(|tag| {
                shipped
                    .iter()
                    .find(|c| c.language.eq_ignore_ascii_case(tag))
            })
            .copied()
            .unwrap_or(Self::ENGLISH)
    }

    /// The primary language subtag of the text it shows.
    pub fn language(self) -> &'static str {
        self.language
    }

    /// Load this thread's messages, discarding an invalid translation as a unit.
    pub fn load(self) -> Strings {
        let english = Strings::english();
        if self.language == Self::ENGLISH.language {
            return english;
        }
        let Some(mut strings) = self.parse() else {
            tracing::error!("invalid translation catalog");
            return english;
        };
        strings.fallback = Some(Box::new(english));
        strings
    }

    fn parse(self) -> Option<Strings> {
        let resource = FluentResource::try_new(self.source.to_owned()).ok()?;
        let mut bundle = FluentBundle::new(vec![self.language.parse().ok()?]);
        // shortcut: isolation is off until the first right-to-left locale proves FSI/PDI render invisibly.
        bundle.set_use_isolating(false);
        bundle.add_resource(resource).ok()?;
        let mut strings = Strings {
            bundle,
            fallback: None,
            store: String::new(),
            tray: String::new(),
        };
        strings.store = strings.render(STORE_NAME.id(), None).ok()?;
        strings.tray = strings.render(TRAY_MENU.id(), None).ok()?;
        Some(strings)
    }
}

impl Strings {
    /// Load the complete English catalog.
    pub fn english() -> Self {
        Catalog::ENGLISH
            .parse()
            .expect("the bundled English catalog is valid")
    }

    pub(super) fn format(&self, id: &'static str, args: Option<&FluentArgs<'_>>) -> String {
        self.render(id, args).unwrap_or_else(|partial| {
            tracing::error!(id, "string failed to format");
            self.fallback
                .as_ref()
                .map_or(partial, |english| english.format(id, args))
        })
    }

    fn render(&self, id: &'static str, args: Option<&FluentArgs<'_>>) -> Result<String, String> {
        let pattern = self
            .bundle
            .get_message(id)
            .and_then(|m| m.value())
            .ok_or_else(|| id.to_owned())?;
        let mut all = FluentArgs::new();
        all.set("app", kumochi_protocol::constants::DISPLAY_NAME);
        all.set("store", self.store.as_str());
        all.set("tray", self.tray.as_str());
        for (name, value) in args.into_iter().flat_map(FluentArgs::iter) {
            all.set(name, value.clone());
        }
        let mut errors = Vec::new();
        let value = self
            .bundle
            .format_pattern(pattern, Some(&all), &mut errors)
            .into_owned();
        if errors.is_empty() && !value.is_empty() {
            Ok(value)
        } else {
            Err(value)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use fluent_bundle::FluentArgs;

    use super::{Catalog, Strings};
    use crate::strings::Text;

    const ALTERNATE: Catalog = Catalog {
        language: "es",
        source: "\
credential-store-windows = X
credential-store-macos = X
credential-store-other = X
tray-menu-windows = Y
tray-menu-macos = Y
tray-menu-other = Y
action-retry = Z
action-clear = { \"\" }
peek-keyboard-open = { $tray } { missing }
erase-others-left = { $store } { $count } { $unknown }
thread-delete-confirmation = { $assistant } { $unknown }
row-action = { $action } / { $row }
notice-pair = { $detail } : { $notice }
model-effort = { $effort } / { $model }
effort-high = Q
keycap-function = K{ $number }
keycap-join = &
shortcut-left-control = L
shortcut-left-ctrl = L
shortcut-unsaved = { $keys } !
",
    };

    #[test]
    fn preferences_match_in_user_order_only_among_shipped_catalogs() {
        let shipped = [Catalog::ENGLISH, ALTERNATE];
        assert_eq!(Catalog::select(["fr", "ES", "en"], &shipped).language, "es");
        assert_eq!(Catalog::select(["en", "es"], &shipped).language, "en");
        assert_eq!(Catalog::select(["fr"], &shipped).language, "en");
        for (tags, expected) in [
            (&["fr", "es", "en"][..], "es"),
            (&["en", "es"], "en"),
            (&["fr", "de"], "en"),
            (&[], "en"),
        ] {
            let chosen = Catalog::preferred(tags.iter().copied());
            assert_eq!(chosen.language(), expected, "{tags:?}");
        }
    }

    #[test]
    fn a_missing_or_broken_message_retries_in_english_with_its_own_names_and_arguments() {
        let strings = ALTERNATE.load();
        let english = Strings::english();
        assert_eq!(strings.get(Text::Retry), "Z");
        assert_eq!(strings.get(Text::Stop), english.get(Text::Stop));
        assert_eq!(strings.get(Text::Clear), english.get(Text::Clear));
        assert_eq!(
            strings.get(Text::PeekKeyboardOpen),
            english.get(Text::PeekKeyboardOpen)
        );
        assert_eq!(strings.erase_others_left(2), english.erase_others_left(2));
        assert_eq!(
            strings.delete_body("A { $unknown }"),
            english.delete_body("A { $unknown }")
        );
        assert_eq!(strings.row_action("R", "A"), "A / R");
        assert_eq!(strings.notice_pair("N", "D"), "D : N");
        assert_eq!(strings.model_effort("M", Text::EffortHigh), "Q / M");
        let chord = kumochi_protocol::message::ShortcutChord::new(1, Some(6)).unwrap();
        assert_eq!(strings.unsaved_shortcut(chord), "L & K6 !");
    }

    /// Every Spanish message, without the English fallback, shows each value it is given.
    #[test]
    fn spanish_shows_every_value_english_shows() {
        let strings = Catalog::SPANISH.parse().expect("the Spanish catalog");
        let english = Strings::english();
        let names: BTreeSet<_> = super::super::ENGLISH
            .split('$')
            .skip(1)
            .filter_map(|rest| rest.split([' ', '}']).next())
            .collect();
        for number in [0, 1, 2, 12] {
            let mut args = FluentArgs::new();
            for name in &names {
                match *name {
                    "count" | "month" | "number" => args.set(*name, number),
                    _ => args.set(*name, format!("<{name}>")),
                }
            }
            let shown = |text: &str| -> BTreeSet<String> {
                text.split('<')
                    .skip(1)
                    .filter_map(|rest| rest.split_once('>'))
                    .map(|(name, _)| name.to_owned())
                    .collect()
            };
            for (id, _) in super::super::ENGLISH
                .lines()
                .filter_map(|line| line.split_once(" ="))
                .filter(|(id, _)| id.starts_with(|c: char| c.is_ascii_lowercase()))
            {
                let spanish = strings.render(id, Some(&args));
                let english = english.render(id, Some(&args)).expect(id);
                let spanish = spanish.unwrap_or_else(|partial| panic!("{id}: {partial}"));
                assert_eq!(shown(&spanish), shown(&english), "{id} for {number}");
            }
        }
    }

    #[test]
    fn dates_and_fractions_follow_the_language() {
        let spanish = Catalog::SPANISH.load();
        let english = Strings::english();
        assert_eq!(english.date(2026, 3, 9), "Mar 9, 2026");
        assert_eq!(spanish.date(2026, 3, 9), "9 mar 2026");
        assert_eq!(spanish.date(2026, 12, 31), "31 dic 2026");
        assert!(spanish.frame_rate(28.8).contains("28,8"));
        assert!(spanish.frame_rate(72.0).contains(" 72 "));
    }

    #[test]
    fn an_invalid_resource_never_uses_its_surviving_messages() {
        let bad = Catalog {
            source: "\
credential-store-windows = X
credential-store-macos = X
credential-store-other = X
tray-menu-windows = Y
tray-menu-macos = Y
tray-menu-other = Y
action-retry = Z
bad = {",
            ..ALTERNATE
        };
        assert_eq!(bad.load().get(Text::Retry), "Retry");
    }
}
