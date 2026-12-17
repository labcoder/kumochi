//! The English catalog, parsed once per thread and shared by every call site on it.

use std::rc::Rc;

use kumochi_shell_core::strings::Strings;

thread_local! {
    static WORDS: Rc<Strings> = Rc::new(Strings::english());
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
