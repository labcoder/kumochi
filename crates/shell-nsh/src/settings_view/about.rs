//! Settings → About: a large Kumo, the name, version and build, where to read more, and the
//! licenses.

use std::path::PathBuf;

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::constants::{DISPLAY_NAME, DOCUMENTS, HELP_URL, SOURCE_URL};
use kumochi_shell_core::button;
use kumochi_shell_core::strings::Text;
use nsh_base::collapsible;
use nsh_core::element::{
    Accessible, Element as _, IntoElement, ParentElement, SharedString, Signal, Styled, computed,
    element_ref, open_url, px, reduce_motion, signal, spawn, view, when,
};
use nsh_core::{LiveRegion, RevealOptions, ScrollAlignment};

use super::super::erase::Screen;
use crate::platform::chat_view::{COPIED_FOR, Note, Notes, copy};
use crate::platform::{Aids as _, Os};
use crate::ui::button::{Kind, action, compact_link_with_confirmation, growing};
use crate::ui::disclosure::trigger;
use crate::ui::setting::large_text;
use crate::ui::text::{caption, heading, muted};
use crate::ui::theme::{Size, length};
use crate::words::catalog;

/// One of Kumochi's own packaged documents. It is the only way to name what About opens: no path
/// is ever passed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Document {
    License,
    Notices,
    /// The speech models people can install, each under its own license.
    Parakeet,
    Phonon,
    Supertonic,
    Lfm3Audio,
}

impl Document {
    pub(crate) const ALL: [Self; DOCUMENTS.len()] = [
        Self::License,
        Self::Notices,
        Self::Parakeet,
        Self::Phonon,
        Self::Supertonic,
        Self::Lfm3Audio,
    ];

    /// The name the package gives it.
    fn shipped(self) -> &'static str {
        DOCUMENTS[self.index()].1
    }

    /// The shipped name joined to this package's documents directory.
    pub(crate) fn path(self) -> Option<PathBuf> {
        Some(Os::documents_dir(&std::env::current_exe().ok()?)?.join(self.shipped()))
    }

    /// Whether it's there to open. Reads the file system, so never on the UI thread.
    pub(crate) fn found(self) -> bool {
        self.path().is_some_and(|path| path.is_file())
    }

    const fn index(self) -> usize {
        match self {
            Self::License => 0,
            Self::Notices => 1,
            Self::Parakeet => 2,
            Self::Phonon => 3,
            Self::Supertonic => 4,
            Self::Lfm3Audio => 5,
        }
    }

    fn label(self) -> Text {
        match self {
            Self::License => Text::AboutLicense,
            Self::Notices => Text::AboutNotices,
            Self::Parakeet => Text::AboutParakeet,
            Self::Phonon => Text::AboutPhonon,
            Self::Supertonic => Text::AboutSupertonic,
            Self::Lfm3Audio => Text::AboutLfm3Audio,
        }
    }
}

/// What About shows: the documents this build can open, and whether the last one failed to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AboutDisplay {
    pub(crate) shipped: [bool; Document::ALL.len()],
    pub(crate) failed: bool,
}

impl AboutDisplay {
    pub(crate) const fn offers(self, document: Document) -> bool {
        self.shipped[document.index()]
    }
}

pub(super) fn content(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + Copy + 'static,
    kumo: impl IntoElement,
    open: impl Fn(Document) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let found = computed(move || {
        let about = screen.with(|screen| screen.about);
        Document::ALL.map(|document| about.offers(document))
    });
    let failed = computed(move || screen.with(|screen| screen.about.failed));
    let link_failed = signal(false);
    let web = move |label: Text, url: &'static str| {
        action(
            catalog().get(label),
            Kind::Link,
            || false,
            move || {
                link_failed.set(false);
                let opened = open_url(url);
                drop(spawn(async move {
                    if !opened.await {
                        link_failed.set(true);
                    }
                }));
            },
        )
    };
    view()
        .items_center()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .pt(px(24.0))
        .child(kumo)
        .child(heading(
            DISPLAY_NAME,
            Size::TextHeading,
            Size::LeadingHeading,
        ))
        .child(muted(strings.about_version(env!("CARGO_PKG_VERSION"))))
        .child(build())
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .gap(px(8.0))
                .child(web(Text::AboutHelp, HELP_URL))
                .child(web(Text::AboutSource, SOURCE_URL)),
        )
        .child(when(
            move || visible() && found.get().contains(&true),
            move || licenses(found.get(), open.clone()),
        ))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(when(
                    move || failed.get() || link_failed.get(),
                    move || caption(strings.get(Text::AboutOpenFailed)),
                )),
        )
}

/// [`BUILD_ID`] with places a line may break, so large text wraps it whole in a narrow panel.
fn wrappable_build_id() -> String {
    BUILD_ID.split_once('+').map_or_else(
        || BUILD_ID.to_owned(),
        |(version, commit)| {
            let (head, tail) = commit.split_at(commit.len() / 2);
            format!("{version}+\u{200B}{head}\u{200B}{tail}")
        },
    )
}

/// Which build this is, both halves' own id, and a button that copies it.
fn build() -> impl IntoElement {
    let notes = Notes::new(COPIED_FOR);
    let copied = move || notes.note() == Some(Note::Copied);
    let word = move || {
        SharedString::from(catalog().get(match notes.note() {
            Some(Note::Copied) => Text::ChatCopied,
            Some(Note::CopyFailed) => Text::ChatCopyFailed,
            _ => Text::ChatCopy,
        }))
    };
    let copy_button =
        compact_link_with_confirmation(word, copied, catalog().get(Text::ChatCopied).into())
            .accessibility_label(move || {
                Some(if notes.note().is_some() {
                    word()
                } else {
                    catalog().get(Text::SettingsCopyBuild).into()
                })
            })
            .on_press(move || copy(BUILD_ID.to_owned(), notes));
    // One line at the usual text size, stacked at larger text so each part wraps whole.
    view()
        .w_full()
        .items_center()
        .justify_center()
        .text_center()
        .style_when(
            || !large_text(),
            |style| style.flex_row().flex_wrap().gap(px(8.0)),
        )
        .child(muted(catalog().get(Text::SettingsVersion)))
        // A screen reader hears the id without its break points.
        .child(muted(wrappable_build_id()).label(BUILD_ID))
        .child(growing(copy_button, button::Size::Compact))
}

/// The licenses and notices the platform `found`, closed until asked for. Each Settings visit
/// mounts it again, so it never opens by itself.
fn licenses(
    found: [bool; Document::ALL.len()],
    open_document: impl Fn(Document) + Clone + 'static,
) -> impl IntoElement {
    let open = signal(false);
    let section = element_ref();
    let links = Document::ALL
        .into_iter()
        .zip(found)
        .filter(|(_, found)| *found)
        .map(|(document, _)| {
            let open_document = open_document.clone();
            action(
                catalog().get(document.label()),
                Kind::Link,
                || false,
                move || open_document(document),
            )
        });
    // The gap above keeps the line's focus ring in view when the page scrolls to it.
    view().element_ref(&section).w_full().pt(px(4.0)).child(
        collapsible()
            .items_center()
            .open(open)
            .content(
                view()
                    .items_center()
                    .text_center()
                    .pt(px(4.0))
                    .gap(|| px(if large_text() { 8.0 } else { 0.0 }))
                    .children(links),
            )
            .child(trigger(
                catalog().get(Text::AboutLicenses),
                open,
                move || {
                    open.update(|open| *open = !*open);
                    // At large text the list opens below what shows of the page.
                    if open.get_untracked() {
                        section.reveal(
                            RevealOptions::default()
                                .vertical(ScrollAlignment::Nearest)
                                .animated(!reduce_motion()),
                        );
                    }
                },
            )),
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Component, Path};

    use super::Document;

    /// Each document is a bare file name, so joined to the package's documents directory it names
    /// a file in that directory and nowhere else.
    #[test]
    fn each_document_names_one_file_beside_the_executable() {
        for document in Document::ALL {
            let mut parts = Path::new(document.shipped()).components();
            assert!(
                matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none(),
                "{document:?}"
            );
        }
        assert_eq!(Document::Notices.shipped(), "third-party.txt");
        assert_eq!(Document::License.shipped(), "LICENSE.txt");
        assert_eq!(Document::Parakeet.shipped(), "parakeet-license.txt");
        assert_eq!(Document::Phonon.shipped(), "phonon-license.txt");
        assert_eq!(Document::Supertonic.shipped(), "supertonic-license.txt");
        assert_eq!(Document::Lfm3Audio.shipped(), "lfm3-audio-license.txt");
    }
}
