//! A settled answer drawn as rich text: the pin's Markdown view over the stored text, with every way
//! that text could reach outside the app closed or routed through Kumochi's own checks.

use std::rc::Rc;
use std::time::Duration;

use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::text_view::Image;
use nsh_base::{
    MarkdownOptions, TextViewCodeAction, TextViewCodeActionEvent, TextViewImageContext,
    TextViewLinkPressEvent, TextViewLinks, TextViewMenuItem, TextViewPart, TextViewParts,
    text_view, theme,
};
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, ClipboardWrite, InContext, IntoElement, Memo, ParentElement, SharedString, Signal,
    Styled, open_url, provide_context, px, set_clipboard, set_timeout, signal, spawn, text, view,
    when,
};

use super::row::caption;
use crate::platform::settings_view::length;
use crate::ui::theme::Size;

const COPY_CODE: &str = "copy-code";
/// The longest picture address shown: a `data:` address can run to megabytes.
const ADDRESS_CHARS: usize = 80;
const NOTE_FOR: Duration = Duration::from_secs(3);

/// What an answer says about the last press in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Note {
    Copied,
    CopyFailed,
    LinkRefused,
}

/// An answer's note and how many it has shown, so an older note's timer can't clear a newer one.
#[derive(Clone, Copy)]
pub(super) struct Notes(Signal<(u64, Option<Note>)>);

impl Notes {
    pub(super) fn new() -> Self {
        Self(signal((0, None)))
    }

    fn show(self, note: Note) {
        let mut shown = 0;
        self.0.update(|(n, current)| {
            *n = n.wrapping_add(1);
            shown = *n;
            *current = Some(note);
        });
        drop(set_timeout(NOTE_FOR, move || {
            if self.0.with_untracked(|(n, _)| *n == shown) {
                self.0.update(|(_, current)| *current = None);
            }
        }));
    }

    /// The note under the answer. The live region stays mounted, so a reader hears each note.
    pub(super) fn caption(self, strings: Rc<Strings>) -> impl IntoElement {
        let note = self.0;
        view()
            .accessibility_live_region(|| LiveRegion::Polite)
            .child(when(
                move || note.with(|(_, n)| n.is_some()),
                move || {
                    let strings = Rc::clone(&strings);
                    view()
                        .pt(|| px(length(Size::GapCard, 6.0)))
                        .child(caption(move || {
                            note.with(|(_, n)| {
                                n.map_or_default(|n| {
                                    SharedString::from(strings.get(match n {
                                        Note::Copied => Text::ChatCopied,
                                        Note::CopyFailed => Text::ChatCopyFailed,
                                        Note::LinkRefused => Text::ChatLinkRefused,
                                    }))
                                })
                            })
                        }))
                },
            ))
    }
}

/// The stored Markdown as one text view. Raw HTML shows as its text, a picture as a line of text,
/// and a link or picture press only reports, to Kumochi's opener.
pub(super) fn rich(
    body: Memo<(SharedString, bool)>,
    strings: &Rc<Strings>,
    notes: Notes,
) -> impl IntoElement {
    provide_context(TextViewParts::new().part(TextViewPart::CodeBlock, |style| {
        let t = theme();
        style
            .rounded(px(length(Size::RadiusCard, 10.0)))
            .bg(t.card)
            .text_size(px(length(Size::TextCode, 13.0)))
            .line_height(px(length(Size::LeadingCode, 20.0)))
    }));
    let pictures = Rc::clone(strings);
    text_view()
        .markdown(move || Some(body.with(|(s, _)| s.clone())))
        .options(MarkdownOptions {
            html: false,
            math: false,
            ..MarkdownOptions::default()
        })
        .selectable(true)
        .links(TextViewLinks::Report)
        .context_menu(vec![
            TextViewMenuItem::new(TextViewMenuItem::OPEN_LINK)
                .with_label(strings.get(Text::ChatOpenLink)),
            TextViewMenuItem::new(TextViewMenuItem::COPY_LINK)
                .with_label(strings.get(Text::ChatCopyLink)),
        ])
        .code_block_actions(vec![
            TextViewCodeAction::new(COPY_CODE).with_label(strings.get(Text::ChatCopyCode)),
        ])
        .render_image(
            move |InContext(image, around): &InContext<Image, TextViewImageContext>| {
                let address = around.link.as_ref().map_or(image.src.as_str(), |l| &l.url);
                text("")
                    .text_color(|| theme().muted_foreground)
                    .child(text(format!("{} ", pictures.picture(&image.alt))))
                    .child(text(shown_address(address)).underline())
            },
        )
        .on_link_press(move |press: &TextViewLinkPressEvent| open(&press.url, notes))
        .on_image_press(move |image: &Image| open(&image.src, notes))
        .on_code_block_action(move |action: &TextViewCodeActionEvent| {
            if action.id == COPY_CODE {
                copy(action.code.code.clone(), notes);
            }
        })
        .gap(|| px(length(Size::LeadingBody, 20.0)))
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().foreground)
}

/// Whether Kumochi opens `url`: web and mail addresses only, never a file, a path, a share or
/// another app's scheme. The app's `openUrl` grant holds the same three schemes.
pub(super) fn opens(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        ["https", "http", "mailto"]
            .iter()
            .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    })
}

fn open(url: &str, notes: Notes) {
    // shortcut: an in-document anchor (a heading, a footnote) opens nothing yet; scroll to it when asked.
    if url.starts_with('#') {
        return;
    }
    if !opens(url) {
        notes.show(Note::LinkRefused);
        return;
    }
    let opened = open_url(url);
    drop(spawn(async move {
        if !opened.await {
            notes.show(Note::LinkRefused);
        }
    }));
}

fn copy(code: String, notes: Notes) {
    let written = set_clipboard(code);
    drop(spawn(async move {
        notes.show(match written.await {
            ClipboardWrite::Failed => Note::CopyFailed,
            ClipboardWrite::Written | ClipboardWrite::Requested => Note::Copied,
        });
    }));
}

pub(super) fn shown_address(address: &str) -> String {
    match address.char_indices().nth(ADDRESS_CHARS) {
        Some((cut, _)) => format!("{}…", &address[..cut]),
        None => address.to_owned(),
    }
}
