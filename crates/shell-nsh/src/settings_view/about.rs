//! Settings → About: a large Kumo, the name and version, and where to read more.

use std::path::PathBuf;

use kumochi_protocol::constants::{DISPLAY_NAME, DOCUMENTS, HELP_URL, SOURCE_URL};
use kumochi_shell_core::strings::Text;
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, IntoElement, ParentElement, Signal, Styled, open_url, px, signal, spawn, view, when,
};

use super::super::erase::Screen;
use crate::platform::{Aids as _, Os};
use crate::ui::button::{Kind, action};
use crate::ui::text::{caption, heading, muted};
use crate::ui::theme::{Size, length};
use crate::words::catalog;

/// One of Kumochi's own packaged documents. It is the only way to name what Settings opens: no path
/// is ever passed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Document {
    License,
    Notices,
    /// The license of the voice for Spanish, French and Portuguese, which its license step opens.
    Supertonic,
}

impl Document {
    pub(crate) const ALL: [Self; 3] = [Self::License, Self::Notices, Self::Supertonic];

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
            Self::Supertonic => 2,
        }
    }

    pub(super) fn label(self) -> Text {
        match self {
            Self::License => Text::AboutLicense,
            Self::Notices => Text::AboutNotices,
            Self::Supertonic => Text::VoiceLicenseRead,
        }
    }
}

/// The documents this build can open, and whether the last one failed to.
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
    open: impl Fn(Document) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let label = |text| catalog().get(text);
    let about = screen.with(|screen| screen.about);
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
    let documents = [Document::License, Document::Notices]
        .into_iter()
        .filter(|document| about.offers(*document))
        .map(move |document| {
            let open = open.clone();
            action(
                label(document.label()),
                Kind::Link,
                || false,
                move || {
                    open(document);
                },
            )
        });
    view()
        .items_center()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .pt(px(24.0))
        // shortcut: Kumo rests here with the plain face; cycle the idle and happy moves once the
        // Kumo system draws on the GPU (OSC-925).
        .child(crate::ui::kumo::view::about_face())
        .child(heading(
            DISPLAY_NAME,
            Size::TextHeading,
            Size::LeadingHeading,
        ))
        .child(muted(strings.about_version(env!("CARGO_PKG_VERSION"))))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .gap(px(8.0))
                .child(web(Text::AboutHelp, HELP_URL))
                .child(web(Text::AboutSource, SOURCE_URL))
                .children(documents),
        )
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(when(
                    move || about.failed || link_failed.get(),
                    move || caption(strings.get(Text::AboutOpenFailed)),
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
        assert_eq!(Document::Supertonic.shipped(), "supertonic-license.txt");
    }
}
