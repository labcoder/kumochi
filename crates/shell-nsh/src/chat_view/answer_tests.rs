//! A settled answer mounted in a real text view: what untrusted Markdown can and can't reach.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use async_channel::{Receiver, Sender};
use nsh_core::clipboard::{ClipboardBackend, MemoryClipboard};
use nsh_core::element::{
    Component, Environment, IntoElement, NoEvent, Root, Scope, SharedString, computed, signal,
    spawn,
};
use nsh_core::platform::InputModality;
use nsh_core::platform::Os;
use nsh_core::tailwind::state;
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    AccessibilityRole, AttributedText, Command, Core, EventKind, EventPayload, MountItem, NodeId,
    Points, PressEvent, ResolvedTextStyle, Size, TextEngine, TextLayout, ViewKind, ViewProps,
};
use nsh_platform_windows::DWriteTextEngine;

use super::Conversation;
use super::answer::{document, rich};
use crate::platform::app::app_capabilities;
use crate::platform::shell::chat::Chat;
use crate::words::catalog;

thread_local! {
    static BODY: RefCell<Option<(String, Receiver<String>)>> = const { RefCell::new(None) };
}

struct App;

impl Component for App {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (first, changes) = BODY.take().expect("one mounted answer");
        let body = signal(SharedString::from(first));
        spawn(async move {
            while let Ok(next) = changes.recv().await {
                body.set(next.into());
            }
        });
        rich(
            document(computed(move || (body.get(), false))),
            &catalog(),
            Conversation::new(Chat::default()),
            kumochi_shell_core::threads::chat::RowKey::Answer(kumochi_protocol::message::RunId(0)),
            signal(BTreeMap::new()),
            |_| {},
        )
    }
}

/// Everything the core asked the platform for since the mount, and what is mounted now.
struct Mounted {
    core: Core<DWriteTextEngine>,
    clock: Clock,
    _time: ClockGuard,
    clipboard: Arc<MemoryClipboard>,
    changes: Sender<String>,
    text: HashMap<NodeId, Arc<AttributedText>>,
    layouts: HashMap<NodeId, TextLayout>,
    props: HashMap<NodeId, Box<ViewProps>>,
    opacity: HashMap<NodeId, f32>,
    rules: Vec<NodeId>,
    scroll: Option<(NodeId, Points)>,
    parents: HashMap<NodeId, NodeId>,
    /// Every image, video or web view created, image size read, file request or URL opened.
    reached: Vec<String>,
    woken: Arc<AtomicBool>,
}

impl Mounted {
    fn new(markdown: &str) -> Self {
        let (changes, feed) = async_channel::unbounded();
        BODY.replace(Some((markdown.to_owned(), feed)));
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        let mut core = Core::new(
            DWriteTextEngine::default(),
            Size::new(Points(420.0), Points(2000.0)),
        );
        core.set_environment(Environment {
            os: Os::Windows,
            ..Environment::default()
        });
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.set_access(Arc::new(nsh_core::access::Access {
            declared: app_capabilities(),
            granted: None,
        }));
        let clipboard = Arc::new(MemoryClipboard::new(Some("keep this".into())));
        core.set_clipboard(Some(Arc::<MemoryClipboard>::clone(&clipboard)));
        let woken = Arc::new(AtomicBool::default());
        let wake = Arc::clone(&woken);
        core.set_task_notify(Arc::new(move || wake.store(true, Ordering::Relaxed)));
        core.mount_root(&Root::new::<App>(|| ()));
        let mut mounted = Self {
            core,
            clock,
            _time: time,
            clipboard,
            changes,
            text: HashMap::new(),
            layouts: HashMap::new(),
            props: HashMap::new(),
            opacity: HashMap::new(),
            rules: Vec::new(),
            scroll: None,
            parents: HashMap::new(),
            reached: Vec::new(),
            woken,
        };
        mounted.settle();
        mounted
    }

    fn settle(&mut self) {
        for _ in 0..24 {
            self.woken.store(false, Ordering::Relaxed);
            self.core.run_component_tasks();
            let Some(batch) = self.core.commit() else {
                if self.woken.load(Ordering::Relaxed) {
                    continue;
                }
                return;
            };
            for item in batch.items {
                match item {
                    MountItem::Create {
                        kind: kind @ (ViewKind::Image | ViewKind::Video | ViewKind::WebView),
                        ..
                    } => self.reached.push(format!("{kind:?} view")),
                    MountItem::Image { .. } => self.reached.push("image source".into()),
                    MountItem::Command {
                        command: Command::ImageInfo { uri, .. },
                        ..
                    } => self.reached.push(format!("image size {uri}")),
                    MountItem::Command {
                        command: command @ (Command::FileRequest { .. } | Command::OpenUrl { .. }),
                        ..
                    } => self.reached.push(format!("{command:?}")),
                    MountItem::Text {
                        id, text, layout, ..
                    } => {
                        self.text.insert(id, text);
                        self.layouts.insert(id, layout);
                    }
                    MountItem::ViewProps { id, props } => {
                        self.props.insert(id, props);
                    }
                    MountItem::ViewStyle { id, style } => {
                        self.opacity.insert(id, style.opacity);
                        if style.borders.is_visible() {
                            self.rules.push(id);
                        }
                    }
                    MountItem::Insert { parent, child, .. } => {
                        self.parents.insert(child, parent);
                    }
                    MountItem::ScrollContent { id, size } => {
                        self.scroll = Some((id, size.width));
                    }
                    MountItem::AccessibilityLabel { id, label } => {
                        if let Some(props) = self.props.get_mut(&id) {
                            props.accessibility.label = label;
                        }
                    }
                    MountItem::Delete { id } => {
                        self.text.remove(&id);
                        self.props.remove(&id);
                    }
                    _ => {}
                }
            }
        }
        panic!("the answer did not settle");
    }

    fn opened(&mut self) -> Vec<String> {
        let mut opens = Vec::new();
        self.core.take_url_opens(&mut opens);
        opens.into_iter().map(|(_, url)| url).collect()
    }

    fn words(&self) -> Vec<&str> {
        let mut words: Vec<&str> = self
            .text
            .iter()
            .filter(|(id, t)| !t.text.is_empty() && self.core.measure(**id).is_some())
            .map(|(_, t)| t.text.as_str())
            .collect();
        words.sort_unstable();
        words
    }

    fn says(&self, line: &str) -> bool {
        self.words().iter().any(|w| w.contains(line))
    }

    /// The span node of each mounted link, by where it goes.
    fn links(&self) -> HashMap<String, NodeId> {
        self.text
            .values()
            .flat_map(|t| {
                t.link_hrefs.iter().map(|href| {
                    (
                        href.href.to_string(),
                        t.links[usize::try_from(href.link).expect("a link index fits")].node,
                    )
                })
            })
            .collect()
    }

    /// Each mounted link in text order: where it goes, its span's node and whether Tab stops at it.
    fn link_stops(&self) -> Vec<(String, NodeId, bool)> {
        let mut links: Vec<(u32, String, NodeId, bool)> = self
            .text
            .values()
            .flat_map(|t| {
                t.link_hrefs.iter().map(|href| {
                    let link = t.links[usize::try_from(href.link).expect("a link index fits")];
                    (
                        link.start,
                        href.href.to_string(),
                        link.node,
                        link.focus_stop,
                    )
                })
            })
            .collect();
        links.sort_unstable_by_key(|&(start, ..)| start);
        links
            .into_iter()
            .map(|(_, href, node, stop)| (href, node, stop))
            .collect()
    }

    /// The style a link's first character is drawn with.
    fn link_style(&self, node: NodeId) -> ResolvedTextStyle {
        self.text
            .values()
            .find_map(|t| {
                let link = t.links.iter().find(|l| l.node == node)?;
                t.spans
                    .iter()
                    .find(|s| s.start <= link.start && link.start < s.end)
                    .map(|s| s.style)
            })
            .expect("a mounted link")
    }

    #[expect(
        clippy::field_reassign_with_default,
        reason = "PressEvent is non-exhaustive"
    )]
    fn press(&mut self, node: NodeId, clicks: u32) {
        let mut press = PressEvent::default();
        press.clicks = clicks;
        assert!(
            self.core
                .component_event(node, EventKind::Press, &EventPayload::Press(press)),
            "the mounted control takes the press"
        );
        self.settle();
    }

    fn button(&self, label: &str) -> NodeId {
        self.props
            .iter()
            .find_map(|(&id, p)| (p.accessibility.label.as_deref() == Some(label)).then_some(id))
            .unwrap_or_else(|| panic!("no control named {label}"))
    }

    fn named(&self, role: AccessibilityRole, label: &str) -> NodeId {
        self.props
            .iter()
            .find_map(|(&id, p)| {
                (p.accessibility.role == role && p.accessibility.label.as_deref() == Some(label))
                    .then_some(id)
            })
            .unwrap_or_else(|| panic!("no {role:?} named {label}"))
    }

    fn after(&mut self, wait: Duration) {
        let at = self.clock.now() + wait;
        self.clock.advance_to(at);
        self.settle();
    }
}

const REFUSED: &str = "Only web and email links open from here.";

/// Every way Markdown can name a resource, plus each link form the opener allows.
const RESOURCES: &str = r#"An inline picture ![inline cat](https://img.example/a.png) and one by reference ![ref cat][pic].

[![linked cat](https://img.example/c.png)](https://example.com/page)

<img src="https://img.example/d.png">

<video src="https://img.example/e.mp4"></video>

<link rel="stylesheet" href="https://img.example/f.css">

An autolink <https://example.com/auto>, a [file](file:///C:/Windows/win.ini), a [relative path](docs/readme.md),
a [share](<\\\\server\share\x.txt>), a [script](javascript:alert(1)), a [drive path](C:/Windows/notepad.exe),
a [protocol-relative one](//img.example/g.png), [mail](mailto:kumo@example.com) and [plain web](http://example.com/plain).

[pic]: https://img.example/b.png
"#;

#[test]
fn untrusted_markdown_reaches_nothing_until_an_allowed_link_is_pressed() {
    let mut m = Mounted::new(RESOURCES);
    for raw in [
        r#"<img src="https://img.example/d.png">"#,
        r#"<video src="https://img.example/e.mp4"></video>"#,
        r#"<link rel="stylesheet" href="https://img.example/f.css">"#,
    ] {
        assert!(m.says(raw), "raw HTML shows as its text: {raw}");
    }
    for picture in [
        "Picture: inline cat https://img.example/a.png",
        "Picture: ref cat https://img.example/b.png",
        "Picture: linked cat https://example.com/page",
    ] {
        assert!(m.says(picture), "the image hook drew {picture}");
    }
    assert_eq!(m.reached, Vec::<String>::new(), "mounting loaded nothing");
    assert_eq!(m.opened(), Vec::<String>::new(), "mounting opened nothing");

    let links = m.links();
    for blocked in [
        "file:///C:/Windows/win.ini",
        "docs/readme.md",
        r"\\server\share\x.txt",
        "javascript:alert(1)",
        "C:/Windows/notepad.exe",
        "//img.example/g.png",
    ] {
        let node = *links
            .get(blocked)
            .unwrap_or_else(|| panic!("{blocked} is a link"));
        // clicks 0 is a press no pointer made: an assistive technology's, or the context menu's Open link.
        for clicks in [1, 0] {
            m.press(node, clicks);
            assert_eq!(m.opened(), Vec::<String>::new(), "{blocked} stays shut");
            assert!(m.says(REFUSED), "{blocked} says why");
            m.after(Duration::from_secs(4));
            assert!(!m.says(REFUSED), "the note clears");
        }
    }
    for allowed in [
        "https://example.com/auto",
        "mailto:kumo@example.com",
        "http://example.com/plain",
    ] {
        m.press(links[allowed], 0);
        assert_eq!(m.opened(), [allowed]);
        assert!(!m.says(REFUSED));
    }
    let linked_picture = m.named(AccessibilityRole::Link, "linked cat");
    m.press(linked_picture, 1);
    assert_eq!(m.opened(), ["https://example.com/page"]);
    let picture = m.named(AccessibilityRole::ImageButton, "inline cat");
    m.press(picture, 1);
    assert_eq!(
        m.opened(),
        ["https://img.example/a.png"],
        "a press opens the address, a load never happens"
    );
    assert_eq!(m.reached, Vec::<String>::new(), "presses loaded nothing");
}

#[test]
fn each_link_is_a_tab_stop_that_shows_its_focus_and_opens_on_return() {
    let mut m = Mounted::new(
        "See [one](https://example.com/one), then [two](mailto:kumo@example.com) and [three](file:///C:/x.txt).",
    );
    let links = m.link_stops();
    assert_eq!(
        links
            .iter()
            .map(|(href, _, stop)| (href.as_str(), *stop))
            .collect::<Vec<_>>(),
        [
            ("https://example.com/one", true),
            ("mailto:kumo@example.com", true),
            ("file:///C:/x.txt", true),
        ]
    );
    let (one, two, three) = (links[0].1, links[1].1, links[2].1);

    let resting = m.link_style(one);
    assert_eq!(resting.background, None, "an unfocused link has no box");
    m.core.set_input_modality(InputModality::Keyboard);
    m.core.set_states(one, state::FOCUSED);
    m.settle();
    let focused = m.link_style(one);
    assert_eq!(
        focused.background.map(|b| b.color),
        Some(resting.color),
        "Tab's link sits on the link color"
    );
    assert_ne!(focused.color, resting.color, "its words turn to read on it");
    m.core.set_states(one, 0);
    // A blur no focus follows lets go at the next frame.
    m.core.run_frame(m.clock.now());
    m.settle();
    assert_eq!(
        m.link_style(one).background,
        None,
        "the box leaves with the focus"
    );

    // Return presses the focused link as the platform does: a press no pointer made.
    for (node, opened) in [(two, vec!["mailto:kumo@example.com"]), (three, Vec::new())] {
        assert!(
            m.core
                .component_event(node, EventKind::Press, &EventPayload::None),
            "the link takes Return's press"
        );
        m.settle();
        assert_eq!(m.opened(), opened);
    }
    assert!(m.says(REFUSED), "a file link stays shut on Return too");
}

#[test]
fn a_linked_picture_has_one_named_stop_not_an_empty_span_too() {
    let mut m = Mounted::new("See [![cat](https://img.example/c)](https://example.org/page) here.");
    let picture = m.named(AccessibilityRole::Link, "cat");
    assert!(m.props[&picture].focus_stop(true));
    assert!(m.text.values().all(|t| t.focus_links().is_empty()));
    m.press(picture, 0);
    assert_eq!(m.opened(), ["https://example.org/page"]);
}

#[test]
fn a_focused_code_link_reads_on_its_own_fill_in_both_looks() {
    use crate::ui::theme::{Look, appearance, tests::contrast};
    use nsh_core::color::Rgba;

    for look in [Look::Day, Look::Dusk] {
        let mut m = Mounted::new("[`guide`](https://example.org/page)");
        m.core.set_appearance(appearance(look));
        m.core.set_input_modality(InputModality::Keyboard);
        m.core
            .set_states(m.links()["https://example.org/page"], state::FOCUSED);
        m.settle();
        let text = m.text.values().find(|t| t.text.contains("guide")).unwrap();
        let at = text
            .text
            .encode_utf16()
            .position(|u| u == u16::from(b'g'))
            .unwrap();
        let style = text.span_at(u32::try_from(at).unwrap()).unwrap().style;
        let background = m.core.tokens().color("background").unwrap();
        let ground = Rgba::from(if look == Look::Day {
            background.light
        } else {
            background.dark
        });
        let fill = ground.blend(Rgba::from(style.background.unwrap().color));
        let ratio = contrast(fill.blend(Rgba::from(style.color)), fill);
        assert!(ratio >= 4.5, "{look:?}: focused code link {ratio}:1");
    }
}

#[test]
fn copy_code_reports_what_the_clipboard_did() {
    let mut m = Mounted::new("```zzlang\nlet x = 1;\n```\n\nAfter.");
    let code = m
        .text
        .values()
        .find(|t| t.text == "let x = 1;")
        .expect("the code is mounted");
    let prose = m
        .text
        .values()
        .find(|t| t.text == "After.")
        .expect("the prose");
    assert_eq!(
        code.spans.len(),
        1,
        "an unknown language stays one plain run"
    );
    assert!(code.spans[0].style.font_family.is_some());
    assert_ne!(
        code.spans[0].style.font_family,
        prose.spans[0].style.font_family
    );

    let copy = m.button("Copy code");
    m.press(copy, 1);
    assert_eq!(m.clipboard.text().as_deref(), Some("let x = 1;"));
    assert!(m.says("Copied"));
    let (&id, caption) = m.text.iter().find(|(_, t)| t.text == "Copied").unwrap();
    assert_eq!(caption.selectable, Some(false));
    assert_eq!(
        m.props[&m.parents[&id]].accessibility.live_region,
        nsh_core::LiveRegion::Polite
    );

    m.clipboard.set_text(Some("keep this".into()));
    let mut declared = app_capabilities();
    declared.clipboard = false;
    m.core.set_access(Arc::new(nsh_core::access::Access {
        declared,
        granted: None,
    }));
    m.press(copy, 0);
    assert_eq!(m.clipboard.text().as_deref(), Some("keep this"));
    assert!(m.says("Couldn't copy"));
    assert!(!m.says("Copied"));
}

#[test]
fn copy_code_shows_quietly_at_rest_and_in_full_under_the_pointer_or_with_the_focus() {
    let mut m = Mounted::new("```\nlet x = 1;\n```");
    let copy = m.button("Copy code");
    let header = m.parents[&copy];
    let block = m.parents[&header];
    assert_eq!(m.opacity[&header], super::answer::COPY_AT_REST);
    m.core.set_states(block, state::HOVERED);
    m.settle();
    assert_eq!(m.opacity[&header], 1.0, "under the pointer");
    m.core.set_states(block, 0);
    m.settle();
    assert_eq!(m.opacity[&header], super::answer::COPY_AT_REST);
    m.core.set_states(copy, state::FOCUSED);
    m.settle();
    assert_eq!(m.opacity[&header], 1.0, "with the focus");
}

#[test]
fn copy_code_shows_its_short_word_and_keeps_its_full_name() {
    let m = Mounted::new("```\nlet x = 1;\n```");
    let copy = m.button("Copy code");
    let inside: Vec<&str> = m
        .text
        .iter()
        .filter(|(id, _)| {
            std::iter::successors(Some(**id), |n| m.parents.get(n).copied()).any(|n| n == copy)
        })
        .map(|(_, t)| t.text.as_str())
        .collect();
    assert_eq!(inside, ["Copy"]);
}

#[test]
fn a_note_is_cleared_by_its_own_timer_only() {
    let mut m = Mounted::new("[file](file:///x)");
    let file = m.links()["file:///x"];
    m.press(file, 1);
    m.after(Duration::from_secs(2));
    m.press(file, 1);
    m.after(Duration::from_secs(2));
    assert!(m.says(REFUSED), "the first note's timer left the second");
    m.after(Duration::from_secs(1));
    assert!(!m.says(REFUSED));
}

#[test]
fn an_answer_grown_a_byte_at_a_time_ends_as_its_fresh_mount() {
    let answer = "# Plan\n\nSome **bold** and `code`, a [link](https://example.com).\n\n- one\n- two\n  1. nested\n\n| a | b |\n|---|--:|\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n\n> quoted ![pic](https://img.example/p.png)\n";
    let mut grown = Mounted::new("");
    for (cut, _) in answer.char_indices().skip(1) {
        grown
            .changes
            .try_send(answer[..cut].to_owned())
            .expect("feed");
        grown.settle();
    }
    grown.changes.try_send(answer.to_owned()).expect("feed");
    grown.settle();
    let fresh = Mounted::new(answer);
    assert_eq!(grown.words(), fresh.words());
    assert!(fresh.says("fn main() {}"));
    assert_eq!(grown.reached, Vec::<String>::new());
}

#[test]
fn a_note_changes_one_mounted_text_so_a_reader_hears_it() {
    let mut m = Mounted::new("[file](file:///x)");
    let note = |m: &Mounted| {
        let ids: Vec<NodeId> = m
            .text
            .iter()
            .filter(|(_, t)| t.text == REFUSED)
            .map(|(&id, _)| id)
            .collect();
        assert_eq!(ids.len(), 1, "one note text");
        ids[0]
    };
    let file = m.links()["file:///x"];
    m.press(file, 1);
    let first = note(&m);
    m.after(Duration::from_secs(4));
    assert_eq!(m.text[&first].text, "", "the same text empties");
    m.press(file, 1);
    assert_eq!(note(&m), first, "and says the next note");
}

#[test]
fn single_line_breaks_stay_when_an_answer_settles() {
    let m = Mounted::new(
        "Name: Kumo
Role: **helper**

Next paragraph.",
    );
    assert!(
        m.says(
            "Name: Kumo
Role: helper"
        ),
        "{:?}",
        m.words()
    );
    assert!(m.says("Next paragraph."));
}

#[test]
fn a_settled_paragraph_keeps_the_body_line_pitch() {
    let long = "Plain words that run on long enough to wrap onto a second and a third line at this width, as an answer does when it settles, and then a little further still.";
    for answer in [
        long.to_owned(),
        format!("{long} With `code` inside it, it keeps the same pitch as before."),
        format!("{long} With **bold** inside it, it keeps the same pitch as before."),
        format!("{long} With [a link](https://x.example) inside it, it keeps the same pitch."),
    ] {
        let m = Mounted::new(&answer);
        let id = m
            .text
            .iter()
            .find(|(_, t)| t.text.starts_with("Plain words"))
            .map(|(&id, _)| id)
            .expect("the paragraph is mounted");
        let lines = DWriteTextEngine::default().lines(&m.layouts[&id]);
        let tops: Vec<f32> = lines.iter().map(|l| l.y.0).collect();
        assert!(lines.len() >= 3, "{answer}: {tops:?}");
        assert!(
            tops.windows(2).all(|w| (w[1] - w[0] - 20.0).abs() < 0.01),
            "{answer}: {tops:?}"
        );
    }
}

#[test]
fn prose_keeps_one_reading_width_while_a_table_spans_the_answer() {
    let m = Mounted::new(
        "Plain words that run on long enough to wrap onto a second and a third line at this width, as an answer does.

- Listed words that run on long enough to wrap onto a second line at this width, as items do.
  - Nested words that run on long enough to wrap onto a second line at this width, as they do.

> Quoted words that run on long enough to wrap onto a second line at this width, as quotes do.

| Hour | Sky |
|------|----:|
| 7 am | clear in the morning, with scattered clouds in the afternoon and showers expected in the evening, clearing by midnight |",
    );
    let place = |words: &str| {
        let id = m
            .text
            .iter()
            .find_map(|(&id, t)| t.text.starts_with(words).then_some(id))
            .unwrap_or_else(|| panic!("{words} is mounted"));
        let at = m.core.measure(id).expect("laid out");
        (at.page.x.0, at.page.x.0 + at.frame.size.width.0)
    };
    // The answer is 420 wide: prose stops at 85% of it. Inside a list or a quote, a paragraph is
    // narrowed once, to 85% of what its block leaves (an item at 21 has 399, so it ends at
    // 21 + 339), not once per level, so nested prose ends near the same edge.
    assert_eq!(place("Plain words"), (0.0, 357.0));
    assert_eq!(
        ["Listed words", "Nested words", "Quoted words"].map(place),
        [(21.0, 360.0), (42.0, 363.0), (16.0, 359.0)]
    );
    assert_eq!(place("Hour").0, 0.0);
    assert_eq!(place("clear").1, 420.0);
    let (&sky, _) = m
        .text
        .iter()
        .find(|(_, text)| text.text.starts_with("clear"))
        .unwrap();
    assert!(DWriteTextEngine::default().lines(&m.layouts[&sky]).len() > 1);
}

#[test]
fn a_short_table_ends_at_its_last_column_with_room_only_between_columns() {
    let m = Mounted::new("| Hour | Sky |\n|---|---:|\n| 7 am | clear |");
    let engine = DWriteTextEngine::default();
    let at = |word| {
        let (&id, _) = m.text.iter().find(|(_, t)| t.text == word).unwrap();
        let at = m.core.measure(id).unwrap();
        (at.page.x.0, at.page.x.0 + at.frame.size.width.0)
    };
    let (_, end) = at("Hour");
    let (start, right) = at("clear");
    assert_eq!(start - end, 16.0);
    assert_eq!(at("Sky").1, right);
    let width = |word| {
        let t = m.text.values().find(|t| t.text == word).unwrap();
        engine.measure(&engine.prepare(t), None).width.0
    };
    let natural = width("Hour").max(width("7 am")) + 16.0 + width("Sky").max(width("clear"));
    assert!((natural - right).abs() <= 1.0, "{natural} vs {right}");
    let rules: Vec<_> = m
        .rules
        .iter()
        .filter_map(|&id| m.core.measure(id))
        .collect();
    assert_eq!(rules.len(), 2);
    for rule in rules {
        assert_eq!((rule.page.x.0, rule.frame.size.width.0), (0.0, right));
    }
}

#[test]
fn a_long_link_wraps_inside_its_table() {
    let url = format!("https://example.org/{}", "x".repeat(180));
    let m = Mounted::new(&format!(
        "| Unit | Item | Cost |\n|---|---|---:|\n| box | [{url}]({url}) | 17 |"
    ));
    let engine = DWriteTextEngine::default();
    for word in [&*url, "17"] {
        let (&id, _) = m.text.iter().find(|(_, t)| t.text == word).unwrap();
        let frame = m.core.measure(id).unwrap();
        let lines = engine.lines(&m.layouts[&id]);
        assert_eq!(lines.len() > 1, word == url);
        for line in lines {
            let right = frame.page.x.0 + line.x.0 + line.width.0;
            assert!(right <= 420.5, "{right}");
            if word == "17" {
                assert!((right - 420.0).abs() < 1.0, "{right}");
            }
        }
    }
}

#[test]
fn only_a_table_too_wide_for_one_em_per_column_scrolls_sideways() {
    for (n, scale, expected) in [
        (14, 1.0, 420.0),
        (15, 1.0, 434.0),
        (9, 2.0, 420.0),
        (10, 2.0, 424.0),
    ] {
        let head = "| item ".repeat(n);
        let divider = "|---".repeat(n);
        let mut m = Mounted::new(&format!("{head}|\n{divider}|\n{head}|"));
        m.core.set_font_scale(scale);
        m.core.set_environment(Environment {
            os: Os::Windows,
            font_scale: scale,
            ..Environment::default()
        });
        m.settle();
        let (id, width) = m.scroll.expect("the table's scroll view");
        assert_eq!(m.core.measure(id).unwrap().frame.size.width.0, 420.0);
        assert_eq!(width.0, expected, "{n} columns");
        let rules: Vec<_> = m
            .rules
            .iter()
            .filter_map(|&id| m.core.measure(id))
            .map(|rule| rule.frame.size.width)
            .collect();
        assert_eq!(rules, [width, width]);
    }
}

#[test]
fn inline_code_sits_on_its_own_chip_with_room_at_each_side() {
    let m = Mounted::new("Some `cool` words.");
    let tokens = crate::ui::theme::tokens().expect("product theme");
    let color = |name: &str| tokens.color(name).expect(name).light.into();
    let t = m
        .text
        .values()
        .find(|t| t.text.contains("cool"))
        .expect("the paragraph is mounted");
    let at = t.text.find("cool").expect("the code is mounted");
    let at = u32::try_from(t.text[..at].encode_utf16().count()).expect("an offset fits");
    let chip = t
        .spans
        .iter()
        .find(|s| s.start <= at && at < s.end)
        .and_then(|s| s.style.background)
        .map(|b| b.color);
    assert_eq!(chip, Some(color(crate::ui::theme::Tone::Code.token())));
    assert_ne!(chip, Some(color("secondary")));
    assert_eq!(t.background_at(at).unwrap().radius, Points(4.0));
    let room: Vec<(u32, Points)> = t.attachments.iter().map(|a| (a.index, a.width)).collect();
    assert_eq!(
        room,
        [(at - 2, Points(4.0)), (at + 5, Points(4.0))],
        "four points of room on each side of the code, a word joiner between"
    );
}
