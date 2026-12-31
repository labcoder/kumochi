//! A settled answer drawn as rich text: the pin's Markdown view over the stored text, with every way
//! that text could reach outside the app closed or routed through Kumochi's own checks.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::svg_check::MAX_BLOCKS_PER_ANSWER;
use kumochi_shell_core::threads::chat::RowKey;
use nsh_base::text_view::{Block, CustomNode, Document, Image, Inline, MarkdownStream, Parser};
use nsh_base::{
    MarkdownOptions, TextViewClasses, TextViewCodeAction, TextViewCodeActionEvent,
    TextViewContextMenuSelectEvent, TextViewImageContext, TextViewLinkPressEvent, TextViewLinks,
    TextViewMenuItem, TextViewPart, TextViewParts, text_view, theme,
};
use nsh_core::LiveRegion;
use nsh_core::canvas::{LineCap, LineJoin};
use nsh_core::element::{
    Accessible, AdaptiveColor, ClipboardWrite, FluentBuilder, InContext, IntoElement, Memo,
    Painter, ParentElement, SharedString, Signal, Styled, canvas, color, computed, dynamic, each,
    font_scale, open_url, provide_context, px, relative, set_clipboard_text, set_timeout, signal,
    spawn, text, untracked, use_context, view,
};
use nsh_core::geometry::{Length, bounds, point, size};

use super::row::caption;
use crate::platform::shell::chat::Input;
use crate::platform::shell::chat::{PreviewShown, previewable};
use crate::platform::surface_view::HostKind;
use crate::ui::text::{link_classes, link_menu};
use crate::ui::theme::{Size, Tone, length};

#[path = "answer/diagram.rs"]
pub(super) mod diagram;
#[path = "answer/picture.rs"]
pub(super) mod picture;

/// The schemes an answer's link may open; the app's `openUrl` grant holds the same.
pub(crate) const LINK_SCHEMES: [&str; 3] = ["https", "http", "mailto"];
const COPY_CODE: &str = "copy-code";
/// The link menu's item that asks the brain for this link's preview.
const LOAD_PREVIEW: &str = "loadPreview";
/// The longest picture address shown: a `data:` address can run to megabytes.
const ADDRESS_CHARS: usize = 80;
const NOTE_FOR: Duration = Duration::from_secs(3);
/// How much a code block's Copy code shows at rest; under the pointer or the keyboard it shows in full.
pub(super) const COPY_AT_REST: f32 = 0.75;
/// The share of the chat's width prose may take; code blocks and tables may take all of it.
pub(super) const READING_WIDTH: f32 = 0.85;
/// The most points prose takes across in the docked panel at 100% text, about 80 characters.
const DOCKED_MOST: f32 = 640.0;
/// The parts that hold lines of prose, each held to the reading width of the block it is in. Lists
/// and quotes are not, so a paragraph inside one is narrowed once, not once per level.
const PROSE: [TextViewPart; 2] = [TextViewPart::Paragraph, TextViewPart::Heading];

/// What an answer says about the last press in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Note {
    Copied,
    CopyFailed,
    LinkRefused,
    OpenFailed,
}

/// A note, how many have shown, so an older note's timer can't clear a newer one, and how long
/// each lasts.
#[derive(Clone, Copy)]
pub(crate) struct Notes(Signal<(u64, Option<Note>)>, Duration);

impl Notes {
    pub(crate) fn new(lasts: Duration) -> Self {
        Self(signal((0, None)), lasts)
    }

    pub(crate) fn note(self) -> Option<Note> {
        self.0.with(|(_, note)| *note)
    }

    fn show(self, note: Note) {
        let mut shown = 0;
        self.0.update(|(n, current)| {
            *n = n.wrapping_add(1);
            shown = *n;
            *current = Some(note);
        });
        drop(set_timeout(self.1, move || {
            if self.0.with_untracked(|(n, _)| *n == shown) {
                self.0.update(|(_, current)| *current = None);
            }
        }));
    }

    /// The note under the answer. Its text stays mounted, empty and folded away between notes,
    /// because a screen reader hears a live region's text change, not a text that appears.
    fn caption(self, strings: Rc<Strings>) -> impl IntoElement {
        let note = self.0;
        let shown = move || note.with(|(_, n)| n.is_some());
        view()
            .accessibility_live_region(|| LiveRegion::Polite)
            .select_none()
            .overflow_hidden()
            .h(move || {
                if shown() {
                    Length::Auto
                } else {
                    px(0.0).into()
                }
            })
            .pt(move || {
                px(if shown() {
                    length(Size::GapCard, 6.0)
                } else {
                    0.0
                })
            })
            .child(caption(move || {
                note.with(|(_, n)| {
                    n.map_or_default(|n| {
                        SharedString::from(strings.get(match n {
                            Note::Copied => Text::ChatCopied,
                            Note::CopyFailed => Text::ChatCopyFailed,
                            Note::LinkRefused => Text::ChatLinkRefused,
                            Note::OpenFailed => Text::ChatOpenFailed,
                        }))
                    })
                })
            }))
    }
}

/// A single line break stays a line break, as the plain text showed it while it streamed;
/// standard Markdown would join the lines of a paragraph with spaces.
fn options() -> MarkdownOptions {
    MarkdownOptions {
        html: false,
        math: false,
        preserve_line_breaks: true,
        ..MarkdownOptions::default()
    }
}

/// The answer's Markdown read once, for the view that shows it and the name a reader hears
/// (its `plain_text`, without the marks).
pub(super) fn read(markdown: &str) -> Document {
    let mut document = parsed(markdown);
    diagram::number(&mut document);
    document
}

/// `markdown`'s words without its marks, as a reader hears them.
pub(crate) fn plain(markdown: &str) -> String {
    read(markdown).plain_text()
}

fn parsed(markdown: &str) -> Document {
    Parser::new()
        .options(options())
        .plugin(diagram::Finished)
        .markdown(markdown)
}

pub(super) fn loose_item(markdown: &str) -> bool {
    let doc = Parser::new().options(options()).markdown(markdown);
    matches!(doc.blocks.first(), Some(Block::List { loose: true, .. }))
}

/// How many diagrams of `markdown` count toward the two its answer may show as pictures. Only text
/// with a fence, and a diagram's name or an `&` that can spell one, is parsed.
fn drawable(markdown: &str) -> usize {
    if !["```", "~~~"].iter().any(|fence| markdown.contains(fence)) {
        return 0;
    }
    let lower = markdown.to_ascii_lowercase();
    if !["svg", "mermaid", "&"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return 0;
    }
    diagram::number(&mut parsed(markdown))
}

/// The pictures an answer's row shows now: their names, by their diagrams' places in the row.
pub(super) type Names = Signal<BTreeMap<usize, String>>;

/// What a reader hears of a settled answer, which is what its row shows.
pub(super) fn spoken(document: &Document, names: Names) -> String {
    names.with(|names| diagram::spoken(document, names))
}

/// Range boundaries for one immutable source and its drawn full text.
#[derive(Default)]
pub(super) struct PlainRanges {
    edges: BTreeMap<usize, Edge>,
    written: Prefix,
    streaming: Prefix,
}

enum Edge {
    Written {
        at: usize,
        repaired: OnceCell<Option<usize>>,
    },
    Repaired(Option<usize>),
}

impl PlainRanges {
    /// Prefer the written reading. Streaming repairs an edge inside open syntax, but must
    /// leave its letters intact so the name never substitutes alt text or a link address.
    pub(super) fn text(&mut self, source: &str, ranges: &[Range<usize>], full: &str) -> String {
        let mut out = String::new();
        for range in ranges {
            if range.is_empty() {
                continue;
            }
            if range.start == 0 && range.end == source.len() {
                out.push_str(full);
                continue;
            }
            let start = self.written(source, full, range.start);
            let end = self.written(source, full, range.end);
            let drawn = start
                .zip(end)
                .filter(|(start, end)| start <= end)
                .or_else(|| {
                    let start = self.repaired(source, full, range.start)?;
                    let end = self.repaired(source, full, range.end)?;
                    Some((start, end))
                });
            if let Some((start, end)) = drawn {
                out.push_str(full.get(start..end).unwrap_or_default());
            }
        }
        out
    }

    fn written(&mut self, source: &str, full: &str, at: usize) -> Option<usize> {
        match self.edges.entry(at).or_insert_with(|| {
            let text = self.written.text(source, at, Read::Written);
            match boundary_at(full, source, at, &text) {
                Some(at) => Edge::Written {
                    at,
                    repaired: OnceCell::new(),
                },
                None => Edge::Repaired(self.streaming.boundary(source, full, at, &text)),
            }
        }) {
            Edge::Written { at, .. } => Some(*at),
            Edge::Repaired(_) => None,
        }
    }

    fn repaired(&mut self, source: &str, full: &str, at: usize) -> Option<usize> {
        match self.edges.get(&at)? {
            Edge::Written {
                at: drawn,
                repaired,
            } => *repaired.get_or_init(|| {
                let written = &full[..full.floor_char_boundary(*drawn)];
                self.streaming.boundary(source, full, at, written)
            }),
            Edge::Repaired(at) => *at,
        }
    }

    #[cfg(test)]
    pub(super) fn parses(&self) -> (usize, usize) {
        (self.written.parses, self.streaming.parses)
    }
}

/// Where a source boundary's drawn prefix puts it in `full`. A parser trims the trailing
/// whitespace of a prefix; the whitespace a following word shows is put back, so a range that
/// starts or ends between two sentences keeps exactly the space the drawing has, while a block's
/// closing newline stays syntax.
fn boundary_at(full: &str, source: &str, boundary: usize, text: &str) -> Option<usize> {
    let trimmed = text.trim_end_matches(char::is_whitespace);
    if !full.starts_with(trimmed) {
        return None;
    }
    // Whitespace before a boundary that another word follows is drawn (a sentence's space, a
    // kept line break). Whitespace at a block's edge is the syntax that ends it, and the drawn
    // block does not carry it.
    let followed_by_word = source
        .get(boundary..)?
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace());
    let source_space = if followed_by_word {
        source
            .get(..boundary)?
            .chars()
            .rev()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf8)
            .sum::<usize>()
    } else {
        0
    };
    let full_space = full
        .get(trimmed.len()..)?
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(char::len_utf8)
        .sum::<usize>();
    Some(trimmed.len() + source_space.min(full_space))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// The source as written, for a settled answer.
    Written,
    /// The source with the syntax open at its end closed, as a streaming reply is drawn.
    Streaming,
}

#[derive(Default)]
struct Prefix {
    reader: Option<Box<MarkdownStream>>,
    #[cfg(test)]
    parses: usize,
}

impl Prefix {
    fn text(&mut self, source: &str, end: usize, read: Read) -> String {
        let Some(prefix) = source.get(..end).filter(|p| !p.is_empty()) else {
            return String::new();
        };
        #[cfg(test)]
        {
            self.parses += 1;
        }
        self.reader
            .get_or_insert_with(|| {
                let mut options = options();
                options.streaming = read == Read::Streaming;
                Box::new(MarkdownStream::new(Parser::new().options(options)))
            })
            .update(prefix.to_owned())
            .plain_text()
    }

    fn boundary(&mut self, source: &str, full: &str, at: usize, written: &str) -> Option<usize> {
        let text = self.text(source, at, Read::Streaming);
        let boundary = boundary_at(full, source, at, &text)?;
        letters(written).eq(letters(&text)).then_some(boundary)
    }
}

fn letters(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|c| c.is_alphanumeric())
}

/// A settled row's answer, read again only when its body changes.
pub(super) fn document(body: Memo<(SharedString, bool)>) -> Memo<Document> {
    computed(move || body.with(|(s, _)| read(s)))
}

/// The stored answer, as `read` made it, as one text view, with the note under it. Raw HTML shows
/// as its text, a picture as a line of text, and a link or picture press only reports, to
/// Kumochi's opener.
pub(super) fn rich<S>(
    document: Memo<Document>,
    strings: &Rc<Strings>,
    conversation: super::Conversation,
    key: RowKey,
    names: Names,
    send: S,
) -> impl IntoElement + use<S>
where
    S: Fn(Input) + 'static,
{
    styles(None);
    let notes = Notes::new(NOTE_FOR);
    let links = computed(move || document.with(link_urls));
    let preview_strings = Rc::clone(strings);
    view()
        .child(formatted(
            Source::Settled(
                document,
                picture::Row {
                    conversation,
                    key,
                    names,
                },
            ),
            strings,
            notes,
            move |url| {
                send(Input::LoadPreview { key, url });
            },
        ))
        .child(dynamic(move || {
            previews(conversation, links, key, &preview_strings)
        }))
        .child(notes.caption(Rc::clone(strings)))
}

pub(super) fn prefix(
    batches: Memo<Vec<Batch>>,
    read: impl Fn(Range<usize>) -> (SharedString, f32) + 'static,
    strings: Rc<Strings>,
) -> impl IntoElement {
    styles(None);
    let notes = Notes::new(NOTE_FOR);
    let caption = notes.caption(Rc::clone(&strings));
    view()
        .child(
            view()
                .gap(|| px(length(Size::LeadingBody, 20.0)))
                .child(each(
                    batches,
                    |batch| batch.range.start,
                    move |batch, _| {
                        let batch = batch.get_untracked();
                        let (body, top) = read(batch.range);
                        formatted(
                            Source::Prefix(body, top, batch.step, batch.loose_end),
                            &strings,
                            notes,
                            |_| {},
                        )
                    },
                )),
        )
        .child(caption)
}

pub(super) fn streaming() -> MarkdownOptions {
    MarkdownOptions {
        streaming: true,
        ..options()
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Open(Document);

impl std::fmt::Debug for Open {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Open")
            .field("blocks", &self.0.blocks.len())
            .field("footnotes", &self.0.footnotes.len())
            .finish()
    }
}

impl Open {
    pub(super) fn new(mut document: Document, strings: &Strings) -> Self {
        fn blocks(list: &mut [Block], strings: &Strings) {
            for block in list {
                match block {
                    Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
                        spans(content, strings, None);
                    }
                    Block::Blockquote { children, .. } => blocks(children, strings),
                    Block::List { items, .. } => {
                        for item in items {
                            blocks(&mut item.children, strings);
                        }
                    }
                    Block::Table(table) => {
                        for cell in table.head.iter_mut().chain(table.rows.iter_mut().flatten()) {
                            spans(&mut cell.content, strings, None);
                        }
                    }
                    Block::Details {
                        summary, children, ..
                    } => {
                        spans(summary, strings, None);
                        blocks(children, strings);
                    }
                    Block::CodeBlock(code) => spans(&mut code.content, strings, None),
                    Block::Custom(node) => {
                        spans(&mut node.content, strings, None);
                        blocks(&mut node.children, strings);
                    }
                    _ => {}
                }
            }
        }
        fn spans(list: &mut [Inline], strings: &Strings, target: Option<&str>) {
            for inline in list {
                match inline {
                    Inline::Link { content, url, .. } => {
                        spans(content, strings, Some(url));
                        *inline = Inline::Underline {
                            content: std::mem::take(content),
                        };
                    }
                    Inline::Image(image) => {
                        let address = shown_address(target.unwrap_or(&image.src));
                        *inline = Inline::Underline {
                            content: vec![Inline::text(format!(
                                "{} {address}",
                                strings.picture(&image.alt)
                            ))],
                        };
                    }
                    Inline::FootnoteReference { index, .. } => {
                        *inline = Inline::Superscript {
                            content: vec![Inline::text(index.to_string())],
                        };
                    }
                    Inline::Strong { content }
                    | Inline::Emphasis { content }
                    | Inline::Strikethrough { content }
                    | Inline::Underline { content }
                    | Inline::Highlight { content, .. }
                    | Inline::TextStyle { content, .. }
                    | Inline::Superscript { content }
                    | Inline::Subscript { content }
                    | Inline::Small { content } => spans(content, strings, target),
                    Inline::Custom(node) => {
                        spans(&mut node.content, strings, target);
                        blocks(&mut node.children, strings);
                    }
                    _ => {}
                }
            }
        }
        blocks(&mut document.blocks, strings);
        for note in &mut document.footnotes {
            blocks(&mut note.children, strings);
        }
        Self(document)
    }
}

pub(super) fn writing(
    source: Memo<Open>,
    top: f32,
    indent: Option<f32>,
    caret: impl IntoElement,
) -> nsh_core::element::View {
    styles(indent);
    view().mt(px(top)).child(
        text_view()
            .document(move || Some(source.get().0))
            .selectable(true)
            .streaming_caret(caret)
            .classes(TextViewClasses {
                underline: Some("text-info".into()),
                ..TextViewClasses::default()
            })
            .gap(|| px(length(Size::LeadingBody, 20.0)))
            .text_size(|| px(length(Size::TextBody, 14.0)))
            .line_height(|| px(length(Size::LeadingBody, 20.0)))
            .text_color(|| theme().foreground),
    )
}

#[derive(Clone, PartialEq)]
pub(super) struct Batch {
    pub(super) range: Range<usize>,
    pub(super) step: Option<Step>,
    pub(super) loose_end: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) number: Option<u32>,
    pub(super) loose: bool,
}

pub(super) fn item_margin() -> f32 {
    15.0 * 0.25 - length(Size::LeadingBody, 20.0)
}

enum Source {
    Settled(Memo<Document>, picture::Row),
    Prefix(SharedString, f32, Option<Step>, bool),
}

/// `prose` at an answer's reading width: a share of the block it is in, and in the docked panel no more
/// than [`DOCKED_MOST`], grown with the text.
pub(super) fn reading_width<S: Styled>(prose: S) -> S {
    let prose = prose.w(relative(READING_WIDTH));
    if matches!(use_context(), Some(HostKind::Panel)) {
        prose.max_w(|| px(DOCKED_MOST * font_scale()))
    } else {
        prose
    }
}

fn styles(indent: Option<f32>) {
    let mut parts = PROSE.into_iter().fold(TextViewParts::new(), |parts, part| {
        parts.part(part, reading_width)
    });
    if let Some(indent) = indent {
        parts = parts.part(TextViewPart::Paragraph, move |style| style.ps(px(indent)));
    }
    provide_context(
        parts
            .part(TextViewPart::CodeBlockHeader, |style| {
                style
                    .relative()
                    .self_end()
                    .mb(px(10.0))
                    .opacity(COPY_AT_REST)
            })
            .part(TextViewPart::CodeBlock, |style| {
                let t = theme();
                style
                    .flex_col_reverse()
                    .rounded(px(length(Size::RadiusCard, 10.0)))
                    .bg(t.card)
                    .text_size(px(length(Size::TextCode, 13.0)))
                    .line_height(px(length(Size::LeadingCode, 20.0)))
            })
            .part(TextViewPart::CodeBlockCode, |style| style.pt(px(4.0)))
            // Code in a line keeps the line's pitch: at the body's leading, the monospace face's
            // other ascent and descent would make that line taller. Its own fill and side room
            // make it a chip in either look; the pin's faint tint barely shows.
            .part(TextViewPart::Code, |style| {
                style
                    .line_height(px(length(Size::LeadingCaption, 16.0)))
                    .px(px(4.0))
                    .bg(|| {
                        let t = theme();
                        t.color(Tone::Code.token()).unwrap_or(t.secondary)
                    })
                    .group_focus_visible_named("link", |s| s.bg(link_ink))
            })
            .part(TextViewPart::Link, |style| style.group_named("link"))
            // The library's places for a list's number, its indent of 21 points and its box of 45,
            // grow with the text. A task's box shares the marker's style and keeps its own width.
            .part(TextViewPart::OrderedList, |style| {
                style.ps(|| px(21.0 * (font_scale() - 1.0).max(0.0)))
            })
            .part(TextViewPart::ListMarker, |style| {
                style.w(|| px(45.0 * font_scale().max(1.0)))
            })
            .part(TextViewPart::TaskMarker, |style| style.w(px(15.0)))
            // Hairlines between rows only, at the body's pitch, the first column on the text's edge.
            .part(TextViewPart::Table, |style| {
                style.line_height(px(length(Size::LeadingBody, 20.0)))
            })
            .part(TextViewPart::TableGrid, |style| {
                style
                    .w(Length::Auto)
                    .min_w(Length::Auto)
                    .flex_shrink(1.0)
                    .grid_template_columns("none")
                    .gap_x(px(16.0))
                    .border_t(px(0.0))
                    .border_l(px(0.0))
                    .border_b_1()
            })
            .part(TextViewPart::TableRow, |style| {
                style
                    .absolute()
                    .col_span(1)
                    .left(px(0.0))
                    .right(px(0.0))
                    .top(px(0.0))
                    .border_t_1()
                    .border_color(|| theme().border)
            })
            .part(TextViewPart::TableHead, |style| {
                style
                    .border_t(px(0.0))
                    .bg(|| theme().background.opacity(0.0))
            })
            .part(TextViewPart::TableCell, |style| {
                style.border(px(0.0)).min_w(px(0.0)).px(px(0.0)).py(px(6.0))
            }),
    );
}

fn formatted<S>(
    source: Source,
    strings: &Rc<Strings>,
    notes: Notes,
    load: S,
) -> impl IntoElement + use<S>
where
    S: Fn(String) + 'static,
{
    let pictures = Rc::clone(strings);
    let [open_link, copy_link] = link_menu(strings);
    let mut menu = vec![
        TextViewMenuItem::new(TextViewMenuItem::COPY),
        open_link,
        copy_link,
    ];
    let body = match source {
        Source::Settled(document, row) => {
            menu.push(
                TextViewMenuItem::new(LOAD_PREVIEW).with_label(strings.get(Text::ChatLoadPreview)),
            );
            let card_strings = Rc::clone(strings);
            text_view()
                .document(move || Some(document.with(Clone::clone)))
                .when(row.conversation.pictures.on(), |answer| {
                    answer.render_custom(move |node: &CustomNode| {
                        picture::card(node, row, &card_strings, notes)
                    })
                })
        }
        Source::Prefix(markdown, top, None, false) => text_view()
            .mt(px(top))
            .options(options())
            .markdown(Some(markdown)),
        Source::Prefix(markdown, top, step, loose_end) => {
            let mut doc = Parser::new().options(options()).markdown(&markdown);
            if let Some(step) = step
                && let Some(Block::List { start, loose, .. }) = doc.blocks.first_mut()
            {
                *loose |= step.loose;
                if let Some(number) = step.number {
                    *start = number;
                }
            }
            if loose_end && let Some(Block::List { loose, .. }) = doc.blocks.last_mut() {
                *loose = true;
            }
            text_view()
                .mt(move || px(if step.is_some() { item_margin() } else { top }))
                .document(Some(doc))
        }
    };
    body.selectable(true)
        .links(TextViewLinks::Report)
        // A link tints under the pointer, deepens while pressed and fills when Tab reaches it.
        // Copy code shows quietly at rest and in full under the pointer or with the focus.
        // The pinned Copy code button draws no focus ring, and a ring on its header would also
        // follow a click.
        .classes(|| TextViewClasses {
            code_block_header: Some("focus-within:opacity-100".into()),
            table_grid: Some(format!("auto-cols-[minmax({}px,auto)]", 14.0 * font_scale()).into()),
            ..link_classes()
        })
        // The menu belongs to the text view; Load preview needs the hit-tested URL.
        .context_menu(menu)
        .on_context_menu_select(move |event: &TextViewContextMenuSelectEvent| {
            if event.id.as_ref() == LOAD_PREVIEW
                && let Some(url) = &event.url
                && previewable(url)
            {
                load(url.to_string());
            }
        })
        .code_block_actions(vec![
            TextViewCodeAction::new(COPY_CODE).with_label(strings.get(Text::ChatCopyCode)),
        ])
        .render_code_block_action({
            let word = strings.get(Text::ChatCopy);
            move |_: &TextViewCodeAction| copy_face(word.clone())
        })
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

/// How many diagrams the rows above `key`'s hold of its answer, or None while its first rows may not be
/// loaded. Those rows are settled, so each is read once, and none past the last picture an answer
/// may show.
fn drawable_above(conversation: super::Conversation, key: RowKey) -> Memo<Option<usize>> {
    let rows = computed(move || {
        conversation.page.with(|_| ());
        conversation
            .chat
            .with(|chat| chat.read(|threads, rows, _| rows.answer_above(threads, key)))
    });
    computed(move || {
        let rows = rows.get()?;
        let mut count = 0;
        for &row in &rows {
            if count >= MAX_BLOCKS_PER_ANSWER {
                break;
            }
            count += drawable(&untracked(|| conversation.body(row)).0);
        }
        Some(count)
    })
}

/// The previews of the links asked about in this answer, under its text.
fn previews(
    conversation: super::Conversation,
    links: Memo<Vec<String>>,
    key: RowKey,
    strings: &Rc<Strings>,
) -> impl IntoElement + use<> {
    let shown = conversation.previews(key);
    links.with(|links| {
        let mut rows = view().select_none().flex_col().gap(px(4.0));
        for (_, shown) in in_text(links, shown) {
            rows = rows.child(preview(shown, strings));
        }
        rows
    })
}

/// Every link address in `document`, in the order it reads: the same values a click reports.
fn link_urls(document: &Document) -> Vec<String> {
    fn blocks(list: &[Block], out: &mut Vec<String>) {
        for block in list {
            match block {
                Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
                    inlines(content, out);
                }
                Block::Blockquote { children, .. } => blocks(children, out),
                Block::Details {
                    summary, children, ..
                } => {
                    inlines(summary, out);
                    blocks(children, out);
                }
                Block::List { items, .. } => {
                    for item in items {
                        blocks(&item.children, out);
                    }
                }
                Block::CodeBlock(code) => inlines(&code.content, out),
                Block::Table(table) => {
                    for row in std::iter::once(&table.head).chain(&table.rows) {
                        for cell in row {
                            inlines(&cell.content, out);
                        }
                    }
                }
                Block::Custom(node) => {
                    inlines(&node.content, out);
                    blocks(&node.children, out);
                }
                _ => {}
            }
        }
    }
    fn inlines(content: &[Inline], out: &mut Vec<String>) {
        for inline in content {
            match inline {
                Inline::Link { url, content, .. } => {
                    out.push(url.clone());
                    inlines(content, out);
                }
                Inline::Strong { content }
                | Inline::Emphasis { content }
                | Inline::Strikethrough { content }
                | Inline::Underline { content }
                | Inline::Highlight { content, .. }
                | Inline::Superscript { content }
                | Inline::Subscript { content }
                | Inline::Small { content } => inlines(content, out),
                Inline::Custom(node) => {
                    inlines(&node.content, out);
                    blocks(&node.children, out);
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    blocks(&document.blocks, &mut out);
    for footnote in &document.footnotes {
        blocks(&footnote.children, &mut out);
    }
    out
}

/// The cards this row shows: every part of a run shares its cards, so a part keeps only the
/// links asked about in its own text.
fn in_text(links: &[String], previews: Vec<(String, PreviewShown)>) -> Vec<(String, PreviewShown)> {
    previews
        .into_iter()
        .filter(|(url, _)| links.contains(url))
        .collect()
}

/// One preview: the link's host with its title and description, or what became of the request.
fn preview(shown: PreviewShown, strings: &Rc<Strings>) -> impl IntoElement + use<> {
    let strings = Rc::clone(strings);
    match shown {
        PreviewShown::Loading => caption(strings.get(Text::ChatLoadingPreview)).into_element(),
        PreviewShown::Failed => caption(strings.get(Text::ChatPreviewUnavailable)).into_element(),
        PreviewShown::Loaded(loaded) => {
            let mut card = view()
                .flex_col()
                .gap(px(2.0))
                .p(px(length(Size::GapCard, 8.0)))
                .rounded(px(length(Size::RadiusCard, 8.0)))
                .bg(|| theme().card);
            if let Some(host) = &loaded.host {
                card = card.child(
                    text(host.clone())
                        .text_size(|| px(length(Size::TextCaption, 12.0)))
                        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
                        .text_color(|| theme().muted_foreground),
                );
            }
            if let Some(title) = loaded.title {
                card = card.child(text(title).text_color(|| theme().foreground));
            }
            if let Some(description) = loaded.description {
                card = card.child(
                    text(description)
                        .text_size(|| px(length(Size::TextCaption, 12.0)))
                        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
                        .text_color(|| theme().muted_foreground),
                );
            }
            card.into_element()
        }
    }
}

/// A link's colour: the theme's `info`.
fn link_ink() -> AdaptiveColor {
    let t = theme();
    t.color(Tone::Info.token()).unwrap_or(t.primary)
}

/// What a code block's Copy code shows: two sheets and a short word. Its button keeps the full name.
fn copy_face(word: String) -> impl IntoElement {
    let sheets = canvas(|| {
        let pen = Painter::new()
            .stroke_style(color(theme().foreground))
            .line_width(1.2)
            .line_cap(LineCap::Round)
            .line_join(LineJoin::Round);
        pen.begin_path()
            .round_rect(
                bounds(point(px(5.0), px(5.0)), size(px(7.0), px(7.0))),
                px(1.5),
            )
            .stroke()
            .begin_path()
            .move_to(2.5, 9.0)
            .line_to(2.5, 2.5)
            .line_to(9.0, 2.5)
            .stroke()
    });
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(sheets.size(px(14.0)))
        .child(
            text(word)
                .text_size(|| px(length(Size::TextCaption, 12.0)))
                .text_color(|| theme().foreground),
        )
}

/// Whether Kumochi opens `url`: a web or mail address the platform's opener also takes, never a
/// file, a path, a share or another app's scheme.
fn opens(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        LINK_SCHEMES
            .iter()
            .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    }) && nsh_core::open_url::check_url(url).is_ok()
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
            notes.show(Note::OpenFailed);
        }
    }));
}

pub(crate) fn copy(words: String, notes: Notes) {
    let written = set_clipboard_text(words);
    drop(spawn(async move {
        notes.show(match written.await {
            ClipboardWrite::Failed => Note::CopyFailed,
            // shortcut: Requested is a platform that can't say (not Windows); revisit with the Mac shell.
            ClipboardWrite::Written | ClipboardWrite::Requested => Note::Copied,
        });
    }));
}

fn shown_address(address: &str) -> String {
    match address.char_indices().nth(ADDRESS_CHARS) {
        Some((cut, _)) => format!("{}…", &address[..cut]),
        None => address.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn debugging_an_open_answer_omits_its_words() {
        let marker = "private phrase";
        let open = super::Open::new(super::read(marker), &super::Strings::english());
        assert_eq!(format!("{open:?}"), "Open { blocks: 1, footnotes: 0 }");
    }

    /// Mutations: the look for a diagram's name minds its case, or skips a name written with a
    /// character reference.
    #[test]
    fn diagrams_are_counted_in_any_case_and_only_in_fences() {
        for (text, count) in [
            ("```SVG\n<svg/>\n```", 1),
            ("```xml\n<svg/>\n```\n\n~~~Mermaid\nflowchart TD\n~~~", 2),
            ("~~~merm&#97;id\nflowchart LR\nA --> B\n~~~", 1),
            ("```rust\nlet svg = 1;\n```", 0),
            ("```rust\nlet x = 1;\n```", 0),
            ("An svg in words", 0),
        ] {
            assert_eq!(super::drawable(text), count, "{text}");
        }
    }

    #[test]
    fn a_part_shows_only_the_links_in_its_own_text() {
        let cards = |urls: &[&str]| -> Vec<(String, PreviewShown)> {
            urls.iter()
                .map(|url| ((*url).to_owned(), PreviewShown::Loading))
                .collect()
        };
        let shown = |text: &str, urls: &[&str]| {
            super::in_text(&super::link_urls(&super::read(text)), cards(urls))
        };
        assert_eq!(
            shown(
                "Read [a](https://a.example/1).",
                &["https://a.example/1", "https://b.example/2"]
            ),
            cards(&["https://a.example/1"])
        );
        assert_eq!(
            shown("Nothing linked here.", &["https://a.example/1"]),
            Vec::new()
        );
        // The parser's address is the click's, even when the source spells it differently.
        assert_eq!(
            shown(
                "See www.start.example/guide",
                &["http://www.start.example/guide"]
            ),
            cards(&["http://www.start.example/guide"])
        );
        // A card belongs to the link it was asked for, not to one whose address starts the same.
        assert_eq!(
            shown("Read [a](https://a.example/10).", &["https://a.example/1"]),
            Vec::new()
        );
    }

    use crate::words::catalog;
    use nsh_core::element::{Component, NoEvent, Root, Scope};
    use nsh_core::platform::InputModality;
    use nsh_core::tailwind::state;
    use nsh_core::{Core, MountBatch, MountItem, NodeId, Points, Size as Extent};

    use super::*;
    use crate::platform::TextEngine;
    use crate::platform::shell::chat::Chat;
    use crate::ui::theme::tokens;

    /// The answer as a mounted conversation row would show it, with nothing to preview.
    fn mounted(document: Memo<Document>, strings: &Rc<Strings>) -> impl IntoElement + use<> {
        rich(
            document,
            strings,
            super::super::Conversation::with_media(
                Chat::default(),
                super::super::Pictures::new(None),
                None,
            ),
            RowKey::Answer(kumochi_protocol::message::RunId(0)),
            signal(BTreeMap::new()),
            |_| {},
        )
    }

    #[test]
    fn answer_svg_image_addresses_never_reach_nativeshells_image_loader() {
        const MARKDOWN: &str = "![diagram from an answer](data:image/svg+xml,%3Csvg%20xmlns=%22http://www.w3.org/2000/svg%22%20width=%221%22%20height=%221%22%3E%3Crect%20width=%221%22%20height=%221%22/%3E%3C/svg%3E)";

        struct Answer<const PHASE: u8>;

        impl<const PHASE: u8> Component for Answer<PHASE> {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let strings = catalog();
                match PHASE {
                    0 => mounted(computed(|| read(MARKDOWN)), &strings).into_element(),
                    1 => formatted(
                        Source::Prefix(MARKDOWN.into(), 0.0, None, false),
                        &strings,
                        Notes::new(NOTE_FOR),
                        |_| {},
                    )
                    .into_element(),
                    _ => writing(
                        computed(move || {
                            let document = Parser::new().options(streaming()).markdown(MARKDOWN);
                            Open::new(document, &strings)
                        }),
                        0.0,
                        None,
                        view(),
                    )
                    .into_element(),
                }
            }
        }

        for (phase, root) in [
            ("settled", Root::of::<Answer<0>>()),
            ("streamed prefix", Root::of::<Answer<1>>()),
            ("still writing", Root::of::<Answer<2>>()),
        ] {
            let mut core = Core::new(
                TextEngine::default(),
                Extent::new(Points(420.0), Points(400.0)),
            );
            core.set_tokens(tokens().expect("the product theme"));
            core.mount_root(&root);
            let batch = core.commit().expect("the answer");
            assert!(batch.items.iter().any(|item| matches!(
                item, MountItem::Text { text, .. } if text.text.contains("diagram from an answer")
            )), "{phase}: the image label is shown");
            assert!(
                !batch.items.iter().any(|item| matches!(
                    item,
                    MountItem::Image { .. }
                        | MountItem::Command {
                            command: nsh_core::Command::ImageInfo { .. },
                            ..
                        }
                )),
                "{phase}: no image source or size request"
            );
        }
    }

    #[test]
    fn copy_reads_at_rest_on_solid_and_blurred_code_blocks() {
        use crate::ui::theme::{Look, appearance, tests::assert_card_text};

        struct Answer;

        impl Component for Answer {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                mounted(computed(|| read("```\nx\n```")), &catalog())
            }
        }

        for look in [Look::Day, Look::Dusk] {
            let mut core = Core::new(
                TextEngine::default(),
                Extent::new(Points(420.0), Points(400.0)),
            );
            core.set_tokens(tokens().expect("the product theme"));
            core.set_appearance(appearance(look));
            core.mount_root(&Root::new::<Answer>(|| ()));
            let batch = core.commit().expect("the answer");
            assert_card_text(&core, &batch.items, look, "Copy", None);
        }
    }

    #[test]
    fn a_finished_diagram_shows_and_reads_as_its_code_block() {
        const WHOLE: &str = "Before\n\n```mermaid\nflowchart LR\nA --> B\n```\n\nAfter";

        struct Answer<const MARKED: bool>;

        impl<const MARKED: bool> Component for Answer<MARKED> {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let document = computed(|| {
                    if MARKED {
                        read(WHOLE)
                    } else {
                        Parser::new().options(options()).markdown(WHOLE)
                    }
                });
                mounted(document, &catalog())
            }
        }

        let shown = |root: &Root| {
            let mut core = Core::new(
                TextEngine::default(),
                Extent::new(Points(420.0), Points(400.0)),
            );
            core.set_tokens(tokens().expect("the product theme"));
            core.mount_root(root);
            let batch = core.commit().expect("the answer");
            batch
                .items
                .iter()
                .filter_map(|item| match item {
                    MountItem::Text { id, text, .. } => {
                        let at = core.measure(*id).expect("laid out");
                        Some((text.text.clone(), at.page, at.frame.size))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let marked = shown(&Root::new::<Answer<true>>(|| ()));
        assert!(marked.iter().any(|(text, ..)| text == "Copy"));
        assert_eq!(marked, shown(&Root::new::<Answer<false>>(|| ())));
        assert_eq!(
            read(WHOLE).plain_text(),
            Parser::new()
                .options(options())
                .markdown(WHOLE)
                .plain_text()
        );
    }

    /// Each link's span node with its text, underline and fill colours.
    fn links(batch: &MountBatch) -> Vec<(NodeId, u32, Option<u32>, Option<u32>)> {
        batch
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } => Some(text),
                _ => None,
            })
            .flat_map(|t| {
                t.links.iter().filter_map(|link| {
                    let span = t
                        .spans
                        .iter()
                        .find(|s| s.start <= link.start && link.start < s.end)?;
                    let style = &span.style;
                    assert!(style.decoration.underline, "a link is underlined");
                    Some((
                        link.node,
                        style.color.0,
                        style.decoration_color.map(|c| c.0),
                        style.background.map(|b| b.color.0),
                    ))
                })
            })
            .collect()
    }

    #[test]
    fn a_link_its_underline_and_its_focus_read_in_info() {
        struct Answer;

        impl Component for Answer {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let body = computed(|| {
                    (
                        SharedString::from("Read [the guide](https://x.example) first."),
                        false,
                    )
                });
                mounted(document(body), &catalog())
            }
        }

        /// Day's `info`, the look a fresh core draws.
        const DAY_INFO: u32 = 0x1A5D_A5FF;
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(420.0), Points(400.0)),
        );
        core.set_tokens(tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Answer>(|| ()));
        let resting = links(&core.commit().expect("the answer"));
        let [(node, ..)] = resting[..] else {
            panic!("one link, not {}", resting.len());
        };
        assert_eq!(resting, [(node, DAY_INFO, Some(DAY_INFO), None)]);

        core.set_input_modality(InputModality::Keyboard);
        core.set_states(node, state::FOCUSED);
        let focused = links(&core.commit().expect("the focused link"));
        assert_eq!(
            focused[0].3,
            Some(DAY_INFO),
            "Tab's link sits on its colour"
        );
        assert_eq!(focused[0].1, 0xFFFF_FFFF, "its words read on the fill");
    }

    #[test]
    fn the_opener_takes_web_and_mail_addresses_only() {
        for url in [
            "https://a.example",
            "HTTP://a.example/x",
            "mailto:a@b.example",
        ] {
            assert!(opens(url), "{url}");
        }
        for url in [
            "",
            "https:",
            "file:///C:/x",
            "FILE:///C:/x",
            "docs/a.md",
            r"\\server\share",
            "//a.example/x",
            "C:/Windows/notepad.exe",
            "javascript:alert(1)",
            "data:text/html,x",
            "ms-settings:privacy",
            "httpss://a.example",
            " https://a.example",
            "https://a.example/a b",
        ] {
            assert!(!opens(url), "{url}");
        }
    }

    #[test]
    fn a_picture_address_shows_at_most_eighty_characters() {
        let exact = "é".repeat(80);
        assert_eq!(shown_address(&exact), exact);
        assert_eq!(shown_address(&"é".repeat(81)), format!("{exact}…"));
        assert_eq!(shown_address(""), "");
        let strings = catalog();
        assert_eq!(strings.picture(""), "Picture");
        assert_eq!(strings.picture(" "), "Picture");
        assert_eq!(strings.picture("a cat"), "Picture: a cat");
    }

    #[test]
    fn a_single_line_break_stays_a_break_outside_code() {
        use nsh_base::text_view::{Block, ColumnAlign, Inline};

        assert_eq!(
            read("one\ntwo\n*three\nfour*").blocks,
            vec![Block::paragraph(vec![
                Inline::text("one"),
                Inline::Break,
                Inline::text("two"),
                Inline::Break,
                Inline::Emphasis {
                    content: vec![Inline::text("three"), Inline::Break, Inline::text("four")],
                },
            ])]
        );
        assert_eq!(
            read("a\r\nb").blocks,
            vec![Block::paragraph(vec![
                Inline::text("a"),
                Inline::Break,
                Inline::text("b")
            ])]
        );
        assert_eq!(
            read("Getting\nstarted\n-------").blocks,
            vec![Block::Heading {
                level: 2,
                content: vec![Inline::text("Getting started")],
                anchor: Some("getting-started".into()),
                align: ColumnAlign::None,
            }]
        );
        assert_eq!(
            read("`one\ntwo`").blocks,
            vec![Block::paragraph(vec![Inline::Code {
                code: "one\ntwo".into()
            }])]
        );
        let [Block::CodeBlock(code)] = &read("```\none\ntwo\n```").blocks[..] else {
            panic!("one code block");
        };
        assert_eq!((code.code.as_str(), code.content.len()), ("one\ntwo", 0));
        assert_eq!(read("").blocks, vec![]);
    }

    #[test]
    fn a_reader_hears_the_text_without_its_marks_and_with_its_line_breaks() {
        assert_eq!(
            read(
                "# Plan\n\nName: **Kumo**\nRole: `helper` [docs](https://x.example)\n\n- one\n- two"
            )
            .plain_text(),
            "Plan\n\nName: Kumo\nRole: helper docs\n\none\ntwo"
        );
        assert_eq!(read("<b>raw</b>").plain_text(), "<b>raw</b>");
        assert_eq!(read("").plain_text(), "");
    }

    /// Mutation: lose the marks past the nesting limit.
    #[test]
    fn a_wall_of_quote_marks_keeps_the_ones_past_the_limit() {
        let marks = |count| ">".repeat(count);
        let deep = |count| format!("{} deep", marks(count));
        assert_eq!(read(&deep(32)).plain_text(), "deep");
        assert_eq!(read(&deep(40)).plain_text(), deep(8));
        assert_eq!(read(&marks(8_000)).plain_text(), marks(7_968));
    }

    /// Mutations: read an unopened footnote as a link's address; read every `[^` so.
    #[test]
    fn a_footnote_past_the_nesting_limit_keeps_its_words() {
        for (line, shown) in [
            ("[^n]: keep", "[^n]: keep"),
            ("[^a]: [^n]: keep", "[^a]: [^n]: keep"),
            ("[n]: address", ""),
            ("[^a b]: address", ""),
        ] {
            let quoted = format!("{}{line}", "> ".repeat(32));
            assert_eq!(read(&quoted).plain_text(), shown, "{line}");
        }
    }

    #[test]
    fn markdown_reads_a_different_list_after_an_open_fence() {
        let answer = read("1. Run this:\n   ```sh\n   npm i\n- Then restart\n");
        assert!(matches!(
            &answer.blocks[..],
            [
                Block::List { ordered: true, .. },
                Block::List { ordered: false, .. }
            ]
        ));
        assert_eq!(answer.plain_text(), "Run this:\nnpm i\n\nThen restart");
    }

    #[test]
    fn markdown_keeps_an_autolink_in_a_heading_after_a_stray_underline() {
        let answer = read("Notes\n===\n===\n<https://example.test>\n-");
        assert_eq!(answer.plain_text(), "Notes\n\n=== https://example.test");
        assert_eq!(link_urls(&answer), ["https://example.test"]);
    }

    #[test]
    fn a_range_is_named_by_its_drawn_words_not_its_marks() {
        let source = "**Hello. World.**";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..8), &full), "Hello.");
        assert_eq!(plain_ranges(source, Some(8..17), &full), " World.");

        let source = "[Hello. World.](https://x.example) tail. More.";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..7), &full), "Hello.");
        assert_eq!(plain_ranges(source, Some(7..40), &full), " World. tail.");
        assert_eq!(plain_ranges(source, Some(40..46), &full), " More.");

        let source = "`Hello. World.` tail. More.";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..7), &full), "Hello.");
        assert_eq!(plain_ranges(source, Some(7..21), &full), " World. tail.");

        let source = "Escaped \\*star. More.";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..15), &full), "Escaped *star.");
    }

    #[test]
    fn a_written_reading_keeps_literal_punctuation() {
        let source = "Use * literally and **bold**";
        let full = read(source).plain_text();
        assert_eq!(full, "Use * literally and bold");
        assert_eq!(plain_ranges(source, Some(0..5), &full), "Use *");
        assert_eq!(plain_ranges(source, Some(4..9), &full), "* lit");

        let source = "a 😀 **b**";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..6), &full), "a 😀");
        assert_eq!(plain_ranges(source, Some(0..7), &full), "a 😀 ");
    }

    #[test]
    fn an_unmapped_range_is_left_out_rather_than_named_by_source() {
        let source = "![alt. text](img.png) tail. More.";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..6), &full), "");
        assert_eq!(plain_ranges(source, Some(6..27), &full), "");
        assert_eq!(
            plain_ranges(source, Some(0..27), &full),
            "alt. text tail.",
            "a whole image is drawn by its alt text"
        );

        let source = "| a. b | c |\n|---|---|\n| d. e | f |\n\nAfter. Text.";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..4), &full), "");
        assert_eq!(plain_ranges(source, Some(4..13), &full), "");
        assert_eq!(plain_ranges(source, Some(0..36), &full), "a. b\tc\nd. e\tf");
        assert_eq!(plain_ranges(source, Some(36..43), &full), "\n\nAfter.");
        assert_eq!(plain_ranges(source, Some(43..49), &full), " Text.");
    }

    #[test]
    fn a_whole_range_is_the_documents_plain_text() {
        let source = "# Plan\n\nName: **Kumo**";
        let full = read(source).plain_text();
        assert_eq!(plain_ranges(source, Some(0..source.len()), &full), full);
        assert_eq!(plain_ranges(source, Some(0..0), &full), "");
    }

    fn plain_ranges(source: &str, range: Option<Range<usize>>, full: &str) -> String {
        range.map_or_else(String::new, |range| {
            PlainRanges::default().text(source, &[range], full)
        })
    }

    fn uncached_range(source: &str, range: Range<usize>, full: &str) -> String {
        if range.is_empty() {
            return String::new();
        }
        if range == (0..source.len()) {
            return full.to_owned();
        }
        let prefixes = |streaming| {
            let mut options = options();
            options.streaming = streaming;
            let parser = Parser::new().options(options).plugin(diagram::Finished);
            [range.start, range.end].map(|at| {
                parser
                    .markdown(source.get(..at).unwrap_or_default())
                    .plain_text()
            })
        };
        let drawn = |[start, end]: &[String; 2]| {
            let start = boundary_at(full, source, range.start, start)?;
            let end = boundary_at(full, source, range.end, end)?;
            (start <= end).then_some(start..end)
        };
        let written = prefixes(false);
        let streaming = prefixes(true);
        drawn(&written)
            .or_else(|| {
                written
                    .iter()
                    .zip(&streaming)
                    .all(|(a, b)| letters(a).eq(letters(b)))
                    .then(|| drawn(&streaming))
                    .flatten()
            })
            .and_then(|range| full.get(range))
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn cached_names_match_the_uncached_parser_on_random_reply_ranges() {
        let fragments = [
            "Hello 😀 世界 and **bold words**.",
            "An *open mark and escaped \\*star",
            "Some `code here` and **more**.",
            "Before ![alt. text](img.png) after.",
            "[link words](https://example.test) and [ref].",
            "| a. b | c |\n| --- | --- |\n| d. e | f |",
            "```mermaid\nflowchart LR\nA --> B\n```",
            "[ref]: https://example.test",
            "> Quoted\n> and continued.",
            "End.\r\nNext &amp; \u{a0} word.",
        ];
        let mut seed = 48_u32;
        let mut pick = |len| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            usize::try_from(seed >> 16).unwrap() % len
        };
        for n in 0..48 {
            let mut parts = fragments.map(|_| "");
            for (index, part) in parts.iter_mut().enumerate() {
                *part = if n < fragments.len() {
                    fragments[(index + n) % fragments.len()]
                } else {
                    fragments[pick(fragments.len())]
                };
            }
            let source = parts.join("\n\n");
            let full = read(&source).plain_text();
            let cuts: Vec<_> = source
                .char_indices()
                .map(|(at, _)| at)
                .chain([source.len()])
                .collect();
            let mut cache = PlainRanges::default();
            let mut start = 0;
            for _ in 0..20 {
                let end = cuts[pick(cuts.len())];
                let range = start.min(end)..start.max(end);
                assert_eq!(
                    cache.text(&source, std::slice::from_ref(&range), &full),
                    uncached_range(&source, range.clone(), &full),
                    "{range:?} of {source:?}"
                );
                start = end;
            }
        }
    }

    #[test]
    fn cached_names_read_shared_edges_once_and_only_repair_when_needed() {
        let source = "First. Second. Third.";
        let full = read(source).plain_text();
        let mut cache = PlainRanges::default();
        assert_eq!(cache.text(source, &[0..6, 6..14], &full), "First. Second.");
        assert_eq!(cache.parses(), (2, 0));
        assert_eq!(
            cache.text(source, &[6..14, 14..21], &full),
            " Second. Third."
        );
        assert_eq!(cache.parses(), (3, 0));
        assert_eq!(cache.text(source, &[0..6, 14..21], &full), "First. Third.");
        assert_eq!(cache.parses(), (3, 0));

        let source = "abc **def** xyz.";
        let full = read(source).plain_text();
        let mut cache = PlainRanges::default();
        for _ in 0..2 {
            assert_eq!(cache.text(source, &[0..8, 8..11], &full), "abc def");
            assert_eq!(cache.parses(), (2, 2));
        }
    }
}
