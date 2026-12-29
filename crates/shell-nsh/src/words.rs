//! One language per launch, one immutable bundle per thread.

use std::rc::Rc;
use std::sync::OnceLock;

use kumochi_shell_core::strings::{Catalog, Strings};
use nsh_core::platform::Locale;
use time::Date;

static SELECTED: OnceLock<Catalog> = OnceLock::new();

pub(crate) fn select_language() {
    // Read before `set_locale` puts its own language first.
    let languages = nsh_core::element::locale_settings().languages;
    let chosen = SELECTED
        .get_or_init(|| Catalog::preferred(languages.as_slice().iter().map(Locale::language)));
    // NativeShell's own menu labels, in the same language as ours.
    nsh_core::i18n::set_locale(Locale::parse(chosen.language()));
}

thread_local! {
    static WORDS: Rc<Strings> = Rc::new(chosen().load());
}

#[cfg(not(test))]
fn chosen() -> Catalog {
    SELECTED.get().copied().unwrap_or(Catalog::ENGLISH)
}

#[cfg(test)]
thread_local! {
    static CHOSEN: std::cell::Cell<Catalog> = const { std::cell::Cell::new(Catalog::ENGLISH) };
}

#[cfg(test)]
fn chosen() -> Catalog {
    CHOSEN.get()
}

/// Runs a test again in Spanish, whose words are longer, on a thread of its own as each thread keeps
/// the language of its first word.
#[cfg(test)]
pub(crate) fn in_spanish(test: fn()) {
    let spanish = std::thread::spawn(move || {
        CHOSEN.set(Catalog::preferred(["es"]));
        test();
    });
    if let Err(panic) = spanish.join() {
        std::panic::resume_unwind(panic);
    }
}

pub(crate) fn date_label(strings: &Strings, date: Date) -> String {
    strings.date(date.year(), date.month().into(), date.day())
}

/// This thread's catalog. Cloning shares it; the catalog is parsed at most once per thread.
pub(crate) fn catalog() -> Rc<Strings> {
    WORDS.with(Rc::clone)
}

/// Runs `f` with this thread's catalog, without cloning its handle.
pub(crate) fn with_catalog<R>(f: impl FnOnce(&Strings) -> R) -> R {
    WORDS.with(|words| f(words))
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use kumochi_shell_core::strings::{Strings, Text};

    use super::{catalog, with_catalog};

    #[test]
    fn one_catalog_is_parsed_per_thread_and_shared() {
        let first = catalog();
        assert!(Rc::ptr_eq(&first, &catalog()));
        let fresh = Strings::english();
        for text in [
            Text::QuitQuestion,
            Text::ModelUseDefault,
            Text::PeekStoreFull,
        ] {
            assert_eq!(first.get(text), fresh.get(text));
        }
        assert_eq!(
            with_catalog(|words| words.get(Text::QuitQuestion)),
            fresh.get(Text::QuitQuestion)
        );
    }
}
