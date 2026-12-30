use std::cell::RefCell;
use std::time::Instant;

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::{DataToShell, MAX_PAGE_BYTES, Phase, RunId, ThreadId};
use nsh_core::element::{Component, NoEvent, Root, Scope, element_ref, spawn, view};
use nsh_core::{
    Core, EventKind, EventPayload, MountBatch, MountItem, NodeId, PayloadValue, Points,
    Size as Bounds,
};

use super::super::{Named, RowKey, names};
use super::*;
use crate::platform::TextEngine;
use crate::platform::chat_view::Conversation;
use crate::platform::counting;
use crate::platform::shell::chat::Chat;

#[test]
fn every_split_keeps_unfinished_markdown_literal_and_fence_contents_together() {
    for fragment in [
        "**word",
        "[link](https://example.",
        "| A | B |\n|---|---|\n| 1 |",
        "```rs\n\n# hi\n``",
    ] {
        let mut scan = Scan::default();
        let source = format!("**Ready**\n\n{fragment}");
        for end in 1..=source.len() {
            let tail = scan.update(&source[..end], Selection::Free);
            assert_eq!(tail.start, if end < 11 { 0 } else { 11 });
        }
        assert_eq!(&source[..scan.tail.start], "**Ready**\n\n");
        assert_eq!(&source[scan.tail.start..], fragment);
    }
    let source = "````rust\n\n```\n# code\n```` extra\n````\nNext";
    let mut scan = Scan::default();
    for end in 1..=source.len() {
        scan.update(&source[..end], Selection::Free);
    }
    assert_eq!(&source[scan.tail.start..], "Next");
    for source in [
        "```literal```\n\nNext",
        "   ~~~rust\n\n# code\n   ~~~\nNext",
    ] {
        let mut scan = Scan::default();
        for end in 1..=source.len() {
            scan.update(&source[..end], Selection::Free);
        }
        assert_eq!(&source[scan.tail.start..], "Next");
        assert!(scan.tail.kind == Kind::Prose);
    }
    for (line, expected) in [
        ("###### Head", Kind::Heading(6)),
        ("####### Head", Kind::Prose),
        ("999999999) list", Kind::List),
        ("1000000000) not a list", Kind::Prose),
        ("    ```", Kind::Prose),
        ("```", Kind::Code),
        ("``", Kind::Prose),
    ] {
        assert!(Scan::default().update(line, Selection::Free).kind == expected);
    }
}

#[test]
fn list_continuations_stay_with_their_parent_across_blank_lines() {
    for block in [
        "1. Parent\n\n    - child **one**\n    - child two\n\n2. Next",
        "- Item\n\n    More about **it**.\n\n- Next",
        "1. Install:\n    ```sh\n    npm i\n\n    npm test\n    ```\n2. Run",
        "1. Install:\n\t```sh\n\tnpm i\n\n\tnpm test\n\t```\n2. Run",
        "1. a\n\n1. b\n\n1. c",
        "I was born in\n1987. That was a good year.",
        "Para\n- \nmore",
        "One line\n```inline``` and more",
        "    first\n\n    second",
    ] {
        let mut scan = Scan::default();
        let source = format!("{block}\n\nFollowing");
        let mut pieces = Vec::new();
        let mut from = 0;
        for end in 1..=source.len() {
            let tail = scan.update(&source[..end], Selection::Free);
            if tail.start > from {
                pieces.extend(answer::read(&source[from..tail.start]).blocks);
                from = tail.start;
            }
        }
        assert_eq!(pieces, answer::read(block).blocks, "{block}");
        assert_eq!(&source[from..], "Following");
    }
}

#[test]
fn selection_defers_the_handoff_but_not_retirement() {
    let mut scan = Scan::default();
    let old = scan.update("A **word", Selection::Free);
    let new = "A **word**\n\nNext";
    assert!(scan.update(new, Selection::Held) == old);
    assert_eq!(scan.tail.start, 0);
    assert_eq!(&new[scan.update(new, Selection::Free).start..], "Next");
    assert_eq!(scan.update("", Selection::Held).start, 0);
    assert_eq!(scan.seen, 0);
}

#[derive(Clone, Copy)]
enum Arm {
    Plain,
    Live,
    Whole,
}

const RUN: RunId = RunId(7);
const THREAD: ThreadId = ThreadId(2);

thread_local! {
    static ROW: RefCell<Option<(Arm, Chat, Receiver<()>)>> = const { RefCell::new(None) };
}

struct RowView;

impl Component for RowView {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (arm, chat, changed) = ROW.take().expect("mounted row");
        let reading = chat.reading_life().expect("open conversation");
        let c = Conversation::new(chat);
        let live = LiveText {
            c,
            life: reading,
            run: RUN,
            part: 0,
        };
        let key = RowKey::Answer(RUN);
        spawn(async move {
            while changed.recv().await.is_ok() {
                c.publish();
            }
        });
        let focus = signal(0);
        let current = computed(|| false);
        let strings = c.strings.get();
        let name = names(
            &strings,
            "Kumo".into(),
            Some(Named::Writing(live)),
            focus,
            current,
        );
        let row = match arm {
            Arm::Plain => Tail::default()
                .text(live)
                .accessible(true)
                .label(name)
                .into_element(),
            Arm::Live => show(live, name, focus, current, element_ref()),
            Arm::Whole => {
                let doc = computed(move || {
                    c.live.get();
                    live.with_part(answer::read)
                });
                let pictures = signal(std::collections::BTreeMap::new());
                answer::rich(doc, &strings, c, key, pictures, |_| {}).into_element()
            }
        };
        view().w_full().child(row)
    }
}

struct Mounted {
    core: Core<TextEngine>,
    chat: Chat,
    changed: Sender<()>,
    selection: Option<NodeId>,
}

impl Mounted {
    fn new(arm: Arm) -> Self {
        Self::mount(arm).0
    }

    fn mount(arm: Arm) -> (Self, MountBatch) {
        let chat = Chat::default();
        chat.fixture_update(|threads, runs| {
            runs.settings(THREAD);
            threads.connected();
            threads.show_for(Some(THREAD));
            runs.apply_state(RUN, THREAD, Phase::Answering, None);
        });
        let (changed, rx) = async_channel::unbounded();
        ROW.replace(Some((arm, chat.clone(), rx)));
        let mut core = Core::new(
            TextEngine::default(),
            Bounds::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(crate::ui::theme::tokens().expect("theme"));
        core.mount_root(&Root::new::<RowView>(|| ()));
        core.run_component_tasks();
        let mount = core.commit().expect("mount");
        let selection = mount.items.iter().find_map(|item| match item {
            MountItem::ViewProps { id, props } if props.selectable_view => Some(*id),
            _ => None,
        });
        (
            Self {
                core,
                chat,
                changed,
                selection,
            },
            mount,
        )
    }

    fn select(&mut self, text: &str) {
        assert!(self.core.component_event(
            self.selection.expect("the row is selectable"),
            EventKind::SelectionChange,
            &EventPayload::Map(vec![("text", PayloadValue::Str(text.to_owned()))])
        ));
    }

    fn frame(&mut self, delta: &str) -> MountBatch {
        self.deliver(delta).expect("changed frame")
    }

    fn deliver(&mut self, delta: &str) -> Option<MountBatch> {
        self.chat.fixture_update(|_, runs| {
            let mut from = 0;
            for part in 1..=3 {
                let end = delta.floor_char_boundary(delta.len() * part / 3);
                if from == end {
                    continue;
                }
                runs.apply_data(
                    DataToShell::AssistantText {
                        run: RUN,
                        delta: delta[from..end].into(),
                    },
                    1,
                );
                from = end;
            }
        });
        self.changed.try_send(()).expect("publish");
        self.core.run_component_tasks();
        self.core.commit()
    }
}

fn words(batch: &MountBatch) -> impl Iterator<Item = (NodeId, &str)> {
    batch.items.iter().filter_map(|item| match item {
        MountItem::Text { id, text, .. } => Some((*id, text.text.as_str())),
        _ => None,
    })
}

#[cfg(any(windows, target_os = "macos"))]
fn paragraph_lines(arm: Arm, markdown: &str, width: f32) -> Vec<String> {
    use nsh_core::TextEngine as _;
    let mut mounted = Mounted::new(arm);
    mounted.core.set_font_scale(1.5);
    mounted
        .core
        .set_viewport(Bounds::new(Points(width), Points(600.)));
    let batch = mounted.frame(&format!("{markdown}\n\nNext."));
    let (text, layout) = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { text, layout, .. } if text.text.contains("vapour") => {
                Some((text, layout))
            }
            _ => None,
        })
        .expect("mounted first paragraph");
    assert!(!text.text.contains('`'));
    TextEngine::default()
        .lines(layout)
        .into_iter()
        .map(|l| text.text_without_attachments(l.start..l.end))
        .collect()
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn punctuation_stays_with_the_last_letter_of_a_styled_word() {
    for arm in [Arm::Live, Arm::Whole] {
        for word in ["vapour", "**vapour**", "`vapour`"] {
            for mark in ['.', ',', ')', ']'] {
                let expected = format!("vapour{mark}");
                let mut wrapped_at_space = false;
                let paragraph = format!(
                    "Water **warms** in the sea and rises as {word}{mark} It cools as it climbs."
                );
                for width in [178., 180., 407., 412., 418., 460., 480., 486., 492.] {
                    let line = paragraph_lines(arm, &paragraph, width)
                        .into_iter()
                        .find(|line| line.contains("vapour"))
                        .expect("the word fits on one line");
                    assert!(line.contains(&expected), "{word}{mark} at {width}: {line}");
                    wrapped_at_space |= line.starts_with(&expected);
                }
                assert!(
                    wrapped_at_space,
                    "a space still allows a break before {word}"
                );
            }
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn inline_padding_keeps_the_words_natural_breaks() {
    for arm in [Arm::Live, Arm::Whole] {
        for (left, right) in [
            ("src/", "`vapour`"),
            ("non-", "`vapour`"),
            ("使用", "`vapour`"),
            ("`vapour`", "函数"),
            ("`vapour`、", "`water`"),
        ] {
            let paragraph = format!("Read **about** the {left}{right} example.");
            let ending = left.replace('`', "");
            let start = right.replace('`', "");
            let wraps = |source: &str| {
                (210_u16..=420).step_by(10).any(|width| {
                    paragraph_lines(arm, source, f32::from(width))
                        .windows(2)
                        .any(|pair| pair[0].ends_with(&ending) && pair[1].starts_with(&start))
                })
            };
            assert!(wraps(&paragraph.replace('`', "")), "plain {left}|{right}");
            assert!(wraps(&paragraph), "padded {left}|{right}");
        }
    }
}

#[test]
fn the_writing_row_owns_one_name_before_and_after_a_split() {
    let (mut m, mount) = Mounted::mount(Arm::Live);
    let owner = m.selection.unwrap();
    assert!(mount.items.iter().any(|item| matches!(item,
        MountItem::ViewProps { id, props } if *id == owner &&
            props.accessibility.accessible == Some(true) &&
            props.accessibility.role == AccessibilityRole::Text
    )));
    let mut hidden = false;
    for batch in [
        mount,
        m.frame("First"),
        m.frame("\n\nNext"),
        m.frame(" word"),
    ] {
        for item in &batch.items {
            if let MountItem::ViewProps { props, .. } = item
                && props
                    .native_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("nsh:append:"))
            {
                hidden = props.accessibility.hidden;
            }
            assert!(!matches!(item, MountItem::AccessibilityLabel { id, .. } if *id == owner));
        }
        assert!(hidden, "the changing text must not announce every append");
    }
    assert!(
        m.core
            .component_event(owner, EventKind::Focus, &EventPayload::None)
    );
    let focused = m.core.commit().expect("focus refreshes the name");
    assert!(focused.items.iter().any(|item| matches!(item,
        MountItem::AccessibilityLabel { id, label: Some(label) } if *id == owner &&
            label.ends_with("First\n\nNext word")
    )));
}

#[test]
fn heading_spacing_matches_the_finished_answer_across_deliveries() {
    let top = |m: &Mounted, batch: &MountBatch| {
        let id = words(batch)
            .find(|(_, text)| text.starts_with("Target"))
            .unwrap()
            .0;
        m.core.measure(id).unwrap().page.y
    };
    for previous in ["Paragraph", "# Earlier"] {
        for marker in ["#", "##", "###", "####", "#####", "######"] {
            let prefix = format!("{previous}\n\n");
            let heading = format!("{marker} Target");
            let mut whole = Mounted::new(Arm::Whole);
            let finished = whole.frame(&format!("{prefix}{heading}\n\nNext"));
            let expected = top(&whole, &finished);
            let mut live = Mounted::new(Arm::Live);
            live.frame(&prefix);
            let open = live.frame(&heading);
            assert_eq!(top(&live, &open), expected, "{previous} then {marker}");
            let closed = live.frame("\n\nNext");
            assert_eq!(top(&live, &closed), expected, "{previous} then {marker}");
        }
    }
}

fn style_at(batch: &MountBatch, word: &str) -> nsh_core::ResolvedTextStyle {
    batch
        .items
        .iter()
        .find_map(|item| {
            let MountItem::Text { text, .. } = item else {
                return None;
            };
            let at = text.text.find(word)?;
            let start = u32::try_from(text.text[..at].encode_utf16().count()).unwrap();
            let end = start + u32::try_from(word.encode_utf16().count()).unwrap();
            text.spans
                .iter()
                .find(|s| s.start <= start && s.end >= end)
                .map(|s| s.style)
        })
        .expect("styled word")
}

#[test]
fn marks_format_before_the_paragraph_ends_but_links_wait_for_the_close() {
    let mut m = Mounted::new(Arm::Live);
    let batch = m.frame("Try **warm");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "Try warm\u{fffc}"
            && text.spans.iter().any(|span| span.style.font_weight >= 600)
    )));
    let pending = m.frame("** [water](https://example.");
    assert!(pending.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "Try warm water\u{fffc}" && text.links.is_empty()
    )));
    let complete = m.frame("org) now");
    assert!(style_at(&complete, "water").decoration.underline);
    assert_eq!(links(&complete), Vec::<&str>::new());
    let closed = m.frame("\n\nNext");
    assert_eq!(links(&closed), ["https://example.org"]);
    assert_eq!(
        style_at(&complete, "water").color,
        style_at(&closed, "water").color
    );
}

fn links(batch: &MountBatch) -> Vec<&str> {
    let mut links = Vec::new();
    for item in &batch.items {
        if let MountItem::Text { text, .. } = item {
            for i in 0..text.links.len() {
                if let Some(url) = text.link_href(i) {
                    links.push(url);
                }
            }
        }
    }
    links
}

#[test]
fn an_address_stays_inert_until_its_boundary_even_in_a_link_label() {
    for source in [
        "See https://example.org now",
        "See WWW.EXAMPLE.ORG now",
        "See www.example.org now",
        "Write **to** first.last@example.org.uk now",
        "See [https://example.org](https://example.net)",
        "[https://example.org](https://example.net/a(b))",
        "[https://example.org here](https://example.net)",
        "[https://example.org [x]](https://example.net/b)",
        "> See https://example.org now",
        "> - See https://example.org now",
        "> See the [guide][g].\n>\n> [g]: https://example.org",
        "Tea is **hot**.[^1]\n[^1]: See https://example.org",
        "Pick **one**:\n| Name | Link |\n| --- | --- |\n| Tea | https://example.org |",
        "- See [tea](https://example.org/茶)",
        "See [![alt](https://example.org/a)](https://example.net)",
    ] {
        let mut m = Mounted::new(Arm::Live);
        for ch in source.chars() {
            if let Some(batch) = m.deliver(ch.encode_utf8(&mut [0; 4])) {
                for item in &batch.items {
                    match item {
                        MountItem::Text { text, .. } => {
                            assert!(
                                text.links.is_empty() && text.focus_links().is_empty(),
                                "{source}"
                            );
                        }
                        MountItem::ViewProps { props, .. } => assert!(
                            !matches!(
                                props.accessibility.role,
                                AccessibilityRole::Link | AccessibilityRole::ImageButton
                            ),
                            "{source}"
                        ),
                        _ => {}
                    }
                }
            }
        }
        let closed = m.frame("\n\nNext");
        let finished = Mounted::new(Arm::Whole).frame(source);
        let expected = links(&finished);
        assert!(source.contains("![") || !expected.is_empty(), "{source}");
        assert_eq!(links(&closed), expected, "{source}");
    }
}

#[test]
fn a_held_selection_does_not_turn_part_of_an_email_into_a_link() {
    let mut m = Mounted::new(Arm::Live);
    m.frame("Write **to** f");
    m.select("Write");
    let suffix = m.frame("irst.last@example.org.uk now");
    assert_eq!(links(&suffix), Vec::<&str>::new());
    m.select("");
    if let Some(released) = m.core.commit() {
        assert_eq!(links(&released), Vec::<&str>::new());
    }
    assert_eq!(
        links(&m.frame("\n\nNext")),
        ["mailto:first.last@example.org.uk"]
    );
}

#[test]
fn the_formatted_tail_is_hidden_and_focus_refreshes_the_answer_name() {
    let mut m = Mounted::new(Arm::Live);
    let batch = m.frame("Try **warm** tea");
    let id = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.hidden && props.accessibility.label.is_some() =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("hidden, named writing tail");
    assert!(
        m.core
            .component_event(id, EventKind::Focus, &EventPayload::None)
    );
    let focus = m.core.commit().expect("focus refreshes the name");
    for expected in [m.selection.unwrap(), id] {
        assert!(focus.items.iter().any(|item| matches!(item,
            MountItem::AccessibilityLabel { id, label: Some(label) } if *id == expected && label.contains("warm")
        )));
    }
}

#[test]
fn a_selected_quote_keeps_its_words_and_shows_the_next_ones() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("> **warm** tea");
    let id = words(&first)
        .find(|(_, s)| s.contains("warm tea"))
        .unwrap()
        .0;
    m.select("warm");
    let next = m.frame(" stays hot");
    assert!(words(&next).any(|(node, text)| node == id && text.contains("warm tea stays hot")));
}

#[test]
fn an_open_table_stays_literal_through_inline_marks() {
    for prefix in ["", "Pick **one**:\n", "> Pick **one**:\n> "] {
        let quote = if prefix.starts_with('>') { "> " } else { "" };
        let body =
            format!("{prefix}| Name | Count |\n{quote}| --- | :---: |\n{quote}| **Tea** | `2` |");
        let mut m = Mounted::new(Arm::Live);
        let batch = m.frame(&body);
        assert!(words(&batch).any(|(_, s)| s.strip_suffix('\u{fffc}') == Some(body.as_str())));
    }
    let mut m = Mounted::new(Arm::Live);
    let prose = m.frame("**Tea** | coffee");
    assert!(style_at(&prose, "Tea").font_weight >= 600);
    m.frame("\n--- |");
    let table = m.frame(" ---\n**Tea** | coffee");
    assert!(words(&table).any(|(_, s)| s.starts_with("**Tea** | coffee\n--- | ---")));
    let aligned = "| **Tea** |\n:---:\n| **Kettle** |";
    assert!(matches!(
        answer::read(aligned).blocks.first(),
        Some(Block::Table(_))
    ));
    let table = Mounted::new(Arm::Live).frame(aligned);
    assert!(words(&table).any(|(_, s)| s.strip_suffix('\u{fffc}') == Some(aligned)));
    for prefix in ["|---|", "A | B\n--- | ---"] {
        let mut m = Mounted::new(Arm::Live);
        m.frame(prefix);
        let prose = m.frame(" is **not** a table");
        assert!(style_at(&prose, "not").font_weight >= 600);
    }
}

#[test]
fn an_open_fence_shows_its_code_without_partial_closers() {
    let mut m = Mounted::new(Arm::Live);
    let batch = m.frame("```rs\nlet x = **n;\n``");
    assert!(words(&batch).any(|(_, s)| s == "let x = **n;\n\u{fffc}"));
    let body = m.frame("x");
    assert!(words(&body).any(|(_, s)| s == "let x = **n;\n``x\u{fffc}"));
}

#[test]
fn a_completed_paragraph_stays_mounted_above_the_one_that_changes() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("**One**\n\nTwo **");
    let id = words(&first)
        .find(|(_, s)| *s == "One")
        .expect("formatted word")
        .0;
    assert!(words(&first).any(|(_, s)| s == "Two\u{fffc}"));
    assert!(style_at(&first, "One").font_weight >= 600);
    let prose = style_at(&first, "Two");
    let top = m.core.measure(id).expect("prefix").page.y;
    for (delta, expected) in [
        ("words**", "Two words"),
        ("\n\n# Head", "Head"),
        ("\n- item", "• item"),
        ("\n```rs\nlet n", "let n"),
        (" = 2;", "let n = 2;"),
    ] {
        let next = m.frame(delta);
        let updates = words(&next).collect::<Vec<_>>();
        assert!(
            updates
                .iter()
                .any(|(_, s)| s.strip_suffix('\u{fffc}') == Some(expected)),
            "{updates:?}"
        );
        assert!(!updates.iter().any(|(node, _)| *node == id));
        assert_eq!(m.core.measure(id).expect("same prefix").page.y, top);
        if expected.starts_with("Two") {
            assert!(style_at(&next, "words").font_weight >= 600);
        } else if expected.starts_with("let") {
            let code = style_at(&next, "let");
            assert!(code.font_family.is_some());
            assert_ne!(code.font_family, prose.font_family);
        }
    }
}

#[test]
fn a_later_reference_definition_does_not_rewrite_an_earlier_live_paragraph() {
    let mut m = Mounted::new(Arm::Live);
    let start = "Read [it][ref].\n\nNext";
    let end = "\n\n[ref]: https://example.org\n\nFollowing";
    let first = m.frame(start);
    let id = words(&first)
        .find(|(_, s)| *s == "Read [it][ref].")
        .expect("unresolved link")
        .0;
    let next = m.frame(end);
    assert!(!words(&next).any(|(node, s)| node == id || s == "Read it."));
    assert!(m.core.measure(id).is_some());
    assert!(
        answer::read(&format!("{start}{end}"))
            .plain_text()
            .starts_with("Read it.")
    );
}

#[test]
fn an_open_heading_already_has_its_finished_type() {
    let mut m = Mounted::new(Arm::Live);
    let typography = |batch: MountBatch| {
        batch
            .items
            .into_iter()
            .find_map(|item| match item {
                MountItem::Text { text, .. } if text.text.starts_with("Build notes") => {
                    let style = text.spans[0].style;
                    Some((style.font_size, style.line_height, style.font_weight))
                }
                _ => None,
            })
            .expect("heading")
    };
    let open = typography(m.frame("# Build notes"));
    let closed = typography(m.frame("\n\nNext"));
    assert_eq!(open, closed);
    assert_eq!(open, (Points(27.0), Points(33.75), 600));
}

#[test]
fn only_siblings_take_the_running_number_in_an_open_list() {
    let mut m = Mounted::new(Arm::Live);
    let source = "3. Parent\n   1. child a\n   2. child b\n   1987. A good year";
    let first = m.frame(source);
    assert!(words(&first).any(|(_, s)| s.strip_suffix('\u{fffc}') == Some(source)));
    m.select("Parent");
    let held = m.frame("\n1. Next\n   1. again\n1. Last");
    assert!(words(&held).any(|(_, s)| s.ends_with("\n4. Next\n   1. again\n5. Last\u{fffc}")));
}

#[test]
fn a_pipe_in_code_preserves_the_style_and_the_list_marker() {
    for (prefix, shown) in [("", ""), ("- ", "• "), ("8. First\n1. ", "9. ")] {
        let mut m = Mounted::new(Arm::Live);
        let first = m.frame(&format!("{prefix}Run **this**: `ps aux "));
        let id = words(&first).find(|(_, s)| s.contains("ps aux")).unwrap().0;
        let next = m.frame("| grep x` now");
        let (_, text) = words(&next).find(|(node, _)| *node == id).unwrap();
        assert!(text.ends_with('\u{fffc}'));
        assert_eq!(
            text.replace(['\u{fffc}', '\u{2060}'], ""),
            format!("{shown}Run this: ps aux | grep x now")
        );
        assert!(style_at(&next, "this").font_weight >= 600);
        assert!(style_at(&next, "grep").font_family.is_some());
    }
}

#[test]
fn text_arriving_during_a_selection_stops_formatting_at_the_limit() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("**warm** tea");
    let id = words(&first)
        .find(|(_, s)| s.starts_with("warm tea"))
        .unwrap()
        .0;
    m.select("warm");
    let early = m.frame(" with **milk**");
    assert!(style_at(&early, "milk").font_weight >= 600);
    let crossed = m.frame(&format!("{} **sugar**", "\nmore **words**".repeat(180)));
    let (_, text) = words(&crossed).find(|(node, _)| *node == id).unwrap();
    assert!(text.starts_with("warm tea with milk\nmore words"));
    assert!(text.ends_with("more **words** **sugar**\u{fffc}"));
    let later = m.frame("\n**ice**");
    assert!(words(&later).any(|(node, s)| node == id
        && s.starts_with(text.trim_end_matches('\u{fffc}'))
        && s.ends_with("**sugar**\n**ice**\u{fffc}")));
}

#[test]
fn a_closed_backtick_span_does_not_hide_the_rest_of_an_item() {
    let mut m = Mounted::new(Arm::Live);
    let item = m.frame("- First\n   ```x``` text\n   **next**");
    let (_, text) = words(&item).find(|(_, s)| s.contains("First")).unwrap();
    assert_eq!(
        text.replace(['\u{fffc}', '\u{2060}'], ""),
        "• First\n   x text\n   next"
    );
    assert!(style_at(&item, "x").font_family.is_some());
    assert!(style_at(&item, "next").font_weight >= 600);
}

#[test]
fn a_list_grows_in_one_text_even_when_the_marker_arrives_in_pieces() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("Start\n\n- café");
    let (id, _) = words(&first).find(|(_, s)| *s == "• café\u{fffc}").unwrap();
    let pending = m.frame("\n-");
    assert_eq!(
        words(&pending).collect::<Vec<_>>(),
        [(id, "• café\n\u{fffc}")]
    );
    let changed = m.frame("x");
    assert_eq!(
        words(&changed).collect::<Vec<_>>(),
        [(id, "• café\n-x\u{fffc}")]
    );
    let pending = m.frame("\n-");
    assert_eq!(
        words(&pending).collect::<Vec<_>>(),
        [(id, "• café\n-x\n\u{fffc}")]
    );
    let second = m.frame(" two");
    let (closed, _) = words(&second)
        .find(|(_, s)| s.contains("café") && s.contains("-x"))
        .unwrap();
    let (two, _) = words(&second).find(|(_, s)| *s == "• two\u{fffc}").unwrap();
    assert_ne!(closed, two);
    m.select("two");
    let held = m.frame("\n- 三");
    assert_eq!(
        words(&held).collect::<Vec<_>>(),
        [(two, "• two\n• 三\u{fffc}")]
    );
    m.select("");
    let released = m.core.commit().expect("released");
    let (closed, _) = words(&released).find(|(_, s)| *s == "two").unwrap();
    let (three, _) = words(&released)
        .find(|(_, s)| *s == "• 三\u{fffc}")
        .unwrap();
    assert_ne!(closed, three);
    let next = m.frame("\n**strong**");
    assert_eq!(
        words(&next).collect::<Vec<_>>(),
        [(three, "• 三\nstrong\u{fffc}")]
    );
    assert!(style_at(&next, "strong").font_weight >= 600);
    let next = m.frame("\n\nNext");
    assert!(words(&next).any(|(_, s)| s.contains("strong") && !s.contains("**")));
    assert!(words(&next).any(|(_, s)| s == "Next\u{fffc}"));
}

#[test]
fn a_loose_step_styles_its_lines_before_its_sibling_starts() {
    for indent in ["", "  "] {
        let mut m = Mounted::new(Arm::Live);
        let first = format!(
            "{indent}9. **First**\n\n{indent}   - nested **child**\n\n{indent}   More **words**.\n\n{indent}   ```sh\n{indent}   cargo check\n\n{indent}   cargo test\n{indent}   ```"
        );
        let open = m.frame(&first);
        assert!(words(&open).any(|(_, s)| s.starts_with("9. First") && s.ends_with('\u{fffc}')));
        assert!(style_at(&open, "First").font_weight >= 600);
        assert!(style_at(&open, "child").font_weight >= 600);
        assert!(style_at(&open, "words").font_weight >= 600);
        assert!(style_at(&open, "cargo test").font_family.is_some());
        let pending = m.frame(&format!("\n\n{indent}1."));
        assert!(!words(&pending).any(|(_, s)| s == "First"));
        let next = m.frame(" **Second**");
        let drawn = words(&next).map(|(_, s)| s).collect::<Vec<_>>();
        for expected in ["9.", "First", "nested child", "More words."] {
            assert!(drawn.contains(&expected), "{drawn:?}");
        }
        assert!(
            drawn
                .iter()
                .any(|s| s.contains("cargo check\n\ncargo test"))
        );
        assert!(drawn.contains(&"10. Second\u{fffc}"));
        assert!(style_at(&next, "Second").font_weight >= 600);
        let end = m.frame("\n\nFollowing");
        assert!(words(&end).any(|(_, s)| s == "10."));
        assert!(words(&end).any(|(_, s)| s == "Second"));
        assert!(!words(&end).any(|(_, s)| s == "First"));
    }
}

#[test]
fn a_loose_list_keeps_its_count_across_batches_and_a_selection() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("3. **First**");
    let id = words(&first)
        .find(|(_, s)| *s == "3. First\u{fffc}")
        .unwrap()
        .0;
    assert!(style_at(&first, "First").font_weight >= 600);
    m.select("First");
    let held = m.frame("\n\n1. **Second**\n\n1. **Third**");
    assert!(
        words(&held)
            .any(|(node, s)| node == id && s == "3. First\n\n4. Second\n\n5. Third\u{fffc}")
    );
    for word in ["First", "Second", "Third"] {
        assert!(style_at(&held, word).font_weight >= 600);
    }
    m.select("");
    let released = m.core.commit().expect("released");
    let drawn = words(&released).map(|(_, s)| s).collect::<Vec<_>>();
    for expected in ["3.", "First", "4.", "Second", "5. Third\u{fffc}"] {
        assert!(drawn.contains(&expected), "{drawn:?}");
    }
    assert!(style_at(&released, "Third").font_weight >= 600);
    let last = m.frame("\n\n1. Fourth\n\n1. Fifth\n\nFollowing");
    let drawn = words(&last).map(|(_, s)| s).collect::<Vec<_>>();
    for expected in [
        "5.",
        "Third",
        "6.",
        "Fourth",
        "7.",
        "Fifth",
        "Following\u{fffc}",
    ] {
        assert!(drawn.contains(&expected), "{drawn:?}");
    }
}

#[test]
fn live_list_items_take_the_finished_vertical_space() {
    for (first, rest) in [
        ("- First\n- Second", "\n- Third"),
        ("- First", "\n\n- Second\n\n- Third"),
    ] {
        let mut m = Mounted::new(Arm::Live);
        m.frame(first);
        let open = m.frame(rest);
        assert!(words(&open).any(|(_, s)| s.ends_with("Third\u{fffc}")));
        let list = m.core.measure(m.selection.unwrap()).unwrap();
        let mut whole = Mounted::new(Arm::Whole);
        let settled = whole.frame(&format!("{first}{rest}"));
        let id = words(&settled).find(|(_, s)| *s == "Third").unwrap().0;
        let done = whole.core.measure(id).unwrap();
        assert_eq!(list.frame.size.height, done.page.y + done.frame.size.height);
    }
}

#[test]
fn loose_steps_keep_the_space_above_their_nested_lists() {
    check_list_height(&[
        "1. First\n   - child one\n   - child two",
        "\n\n2. Second\n   - x",
        "\n\n3. End",
    ]);
}

#[test]
fn only_a_blank_between_outer_blocks_spaces_later_steps_apart() {
    for first in [
        "- one\n  ```sh\n  a\n\n  b\n  ```",
        "- one\n  - x\n\n  - y",
        "- one\n\n  more",
    ] {
        check_list_height(&[first, "\n- two\n  - x", "\n- End"]);
    }
}

#[test]
fn wrapping_an_item_does_not_add_another_item_gap() {
    for separator in ["\n", "\n\n"] {
        for repeats in [11, 17] {
            let words = "a word ".repeat(repeats);
            let item = format!("- {words}end");
            let next = format!("{separator}{item}");
            check_list_height(&[
                &item,
                &next,
                &next,
                &next,
                &format!("{separator}- {words}End"),
            ]);
        }
    }
}

fn check_list_height(parts: &[&str]) {
    let bottom = |m: &Mounted, batch: &MountBatch| {
        let id = words(batch).find(|(_, s)| s.ends_with("End")).unwrap().0;
        let end = m.core.measure(id).unwrap();
        end.page.y + end.frame.size.height
    };
    let mut m = Mounted::new(Arm::Live);
    for part in parts {
        m.frame(part);
    }
    let open = m
        .core
        .measure(m.selection.unwrap())
        .unwrap()
        .frame
        .size
        .height;
    let closed = m.frame("\n\nNext");
    let mut whole = Mounted::new(Arm::Whole);
    let settled = whole.frame(&parts.concat());
    let expected = bottom(&whole, &settled);
    assert_eq!(open, expected, "{parts:?}");
    assert_eq!(bottom(&m, &closed), expected, "{parts:?}");
}

#[test]
fn changing_the_marker_indent_does_not_restart_the_count() {
    let mut m = Mounted::new(Arm::Live);
    m.frame("1. First");
    m.frame("\n\n  2. Second");
    let next = m.frame("\n\n3. Third");
    assert!(words(&next).any(|(_, s)| s == "3. Third\u{fffc}"));
}

#[test]
fn copy_has_its_own_space_above_a_long_first_line() {
    for scale in [1.0, 1.6] {
        let mut m = Mounted::new(Arm::Whole);
        m.core
            .set_viewport(Bounds::new(Points(320.0), Points(480.0)));
        m.core.set_font_scale(scale);
        let batch = m.frame(&format!("```sh\ncargo test {}\n```", "long".repeat(30)));
        let at = |start: &str| {
            let id = words(&batch).find(|(_, s)| s.starts_with(start)).unwrap().0;
            m.core.measure(id).unwrap()
        };
        let button = at("Copy");
        let line = at("cargo test");
        assert!(
            button.page.y + button.frame.size.height <= line.page.y,
            "{button:?} {line:?}"
        );
    }
}

#[test]
fn the_inline_limit_counts_nested_lines_and_resets_at_the_next_step() {
    for (first, marker, expected, next) in
        [("", "- ", "• ", "• "), ("8. first\n", "1. ", "9. ", "10. ")]
    {
        for held in [false, true] {
            let mut m = Mounted::new(Arm::Live);
            let mut item = format!(
                "{marker}**kettle** 🫖\n    - nested {}",
                "word ".repeat(410)
            );
            item.truncate(2043);
            item.push_str(" warm");
            assert_eq!(item.len(), 2048);
            let opened = m.frame(&format!("{first}{item}"));
            let (id, before) = words(&opened).find(|(_, s)| s.contains("kettle")).unwrap();
            assert!(before.starts_with(&format!("{expected}kettle 🫖")));
            assert!(before.ends_with(" warm\u{fffc}"));
            assert!(style_at(&opened, "kettle").font_weight >= 600);
            if held {
                m.select("warm");
            }
            let crossed = m.frame(" **tea**");
            let (node, after) = words(&crossed).find(|(_, s)| s.contains("kettle")).unwrap();
            assert!(after.ends_with(" warm **tea**\u{fffc}"));
            let plain = if held {
                assert_eq!(node, id);
                assert!(after.starts_with(before.trim_end_matches('\u{fffc}')));
                assert!(style_at(&crossed, "kettle").font_weight >= 600);
                m.select("");
                m.core.commit().expect("release")
            } else {
                crossed
            };
            assert!(words(&plain).any(|(_, s)| s.starts_with(&format!("{expected}**kettle** 🫖"))));
            let more = m.frame(" **hot**");
            assert!(words(&more).any(|(_, s)| s.ends_with(" warm **tea** **hot**\u{fffc}")));
            let sibling = m.frame(&format!("\n{marker}**next**"));
            assert!(words(&sibling).any(|(_, s)| s == format!("{next}next\u{fffc}")));
            assert!(style_at(&sibling, "next").font_weight >= 600);
        }
    }
}

#[test]
fn inline_limit_keeps_a_selection_extended_across_the_crossing() {
    use nsh_core::AttributedText;
    use nsh_core::geometry::Point;
    use nsh_core::selection::{SelectionModel, SelectionTexts, TextPosition};
    use std::sync::Arc;

    struct Prose(
        NodeId,
        Arc<AttributedText>,
        nsh_core::geometry::Bounds<Points>,
    );
    impl SelectionTexts for Prose {
        fn len(&self) -> usize {
            1
        }
        fn content(&self, _: usize) -> &str {
            &self.1.text
        }
        fn key(&self, _: usize) -> u64 {
            u64::from(self.0)
        }
        fn attributed(&self, _: usize) -> Option<&AttributedText> {
            Some(&self.1)
        }
        fn frame(&self, _: usize) -> nsh_core::geometry::Bounds<Points> {
            self.2
        }
        fn offset_at(&self, _: usize, _: Point<Points>) -> u32 {
            unreachable!()
        }
    }
    fn prose(batch: &MountBatch, m: &Mounted) -> Prose {
        batch
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text.contains("kettle") => Some(Prose(
                    *id,
                    Arc::clone(text),
                    m.core.measure(*id).unwrap().frame,
                )),
                _ => None,
            })
            .unwrap()
    }
    let mut m = Mounted::new(Arm::Live);
    let mut body = format!("**kettle** 🫖 {}", "some words ".repeat(200));
    body.truncate(2043);
    body.push_str(" warm");
    assert_eq!(body.len(), 2048);
    let first = prose(&m.frame(&body), &m);
    assert!(first.1.text.starts_with("kettle 🫖 "));
    let start = u32::try_from(
        first.1.text[..first.1.text.rfind("warm").unwrap()]
            .encode_utf16()
            .count(),
    )
    .unwrap();
    let mut selection = SelectionModel::new();
    selection.select_range(
        &first,
        TextPosition::new(0, start),
        TextPosition::new(0, start + 4),
    );
    assert_eq!(selection.text(&first), "warm");
    m.select("warm");
    let crossed = prose(&m.frame(" tea"), &m);
    selection.texts_changed(&crossed);
    assert_eq!(selection.text(&crossed), "warm");
    selection.select_range(
        &crossed,
        TextPosition::new(0, start + 8),
        TextPosition::new(0, start),
    );
    assert_eq!(selection.text(&crossed), "warm tea");
    m.select("warm tea");
    let more = prose(&m.frame(" stays hot"), &m);
    selection.texts_changed(&more);
    assert_eq!(selection.text(&more), "warm tea");
    assert!(more.1.text.ends_with("warm tea stays hot\u{fffc}"));
    m.select("");
    let released = prose(&m.core.commit().expect("release"), &m);
    assert!(released.1.text.starts_with("**kettle** 🫖 "));
    assert!(released.1.text.ends_with("warm tea stays hot\u{fffc}"));
}

#[test]
fn selecting_the_open_paragraph_keeps_its_node_until_release() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("First\n\n**second");
    let id = words(&first)
        .find(|(_, s)| *s == "second\u{fffc}")
        .unwrap()
        .0;
    assert!(style_at(&first, "second").font_weight >= 600);
    m.select("second");
    let next = m.frame("**\n\nThird");
    assert_eq!(
        words(&next).collect::<Vec<_>>(),
        [(id, "second\n\nThird\u{fffc}")]
    );
    assert!(style_at(&next, "second").font_weight >= 600);
    assert!(style_at(&next, "Third").font_weight < 600);
    m.select("");
    let released = m.core.commit().expect("catch up after release");
    assert!(words(&released).any(|(_, s)| s == "second"));
    assert!(words(&released).any(|(_, s)| s == "Third\u{fffc}"));
}

fn sample(label: &str, arm: Arm, text: &str, start: usize) {
    let mut mounted = Mounted::new(arm);
    mounted.frame(&text[..start]);
    let mut times = Vec::new();
    let mut peak = 0;
    let mut from = start;
    for frame in 1..=144 {
        let end = start + (text.len() - start) * frame / 144;
        let requests = counting::made();
        let now = Instant::now();
        let batch = mounted.frame(&text[from..end]);
        let elapsed = now.elapsed();
        if frame > 24 {
            peak = peak.max(counting::made() - requests);
            times.push(elapsed);
        }
        let count = words(&batch)
            .filter(|(_, s)| s.ends_with('\u{fffc}'))
            .count();
        if matches!(arm, Arm::Whole) {
            assert!(words(&batch).any(|(_, s)| s.ends_with('x')));
        } else {
            assert_eq!(count, 1, "one changed tail in {label} frame {frame}");
        }
        from = end;
    }
    times.sort_unstable();
    println!(
        "{label}: p50 {:?} p95 {:?} max {:?}, peak {peak} allocations",
        times[59], times[113], times[119]
    );
}

fn handoff_height(markdown: &str) {
    let mut m = Mounted::new(Arm::Live);
    let open = m.frame(markdown);
    let id = words(&open)
        .find(|(_, s)| s.ends_with('\u{fffc}'))
        .unwrap()
        .0;
    let before = m.core.measure(id).expect("open text").frame.size.height.0;
    let settled = m.frame("\n\nNext");
    let id = words(&settled)
        .find(|(_, s)| s.starts_with("Measure"))
        .unwrap()
        .0;
    let after = m
        .core
        .measure(id)
        .expect("styled paragraph")
        .frame
        .size
        .height
        .0;
    println!(
        "{} bytes: open {before} pt, closed {after} pt, delta {} pt",
        markdown.len(),
        after - before
    );
}

#[test]
#[ignore = "native CPU benchmark: cargo test -p kumochi-shell-nsh --locked --profile bundle writing_frame_cost -- --ignored --nocapture --test-threads=1 (macOS: replace --profile bundle with --release)"]
fn writing_frame_cost() {
    for (label, unit, len) in [
        (
            "one paragraph",
            "Some words without any hard breaks. ",
            MAX_PAGE_BYTES,
        ),
        (
            "paragraphs",
            "A **formatted** paragraph with `code` and a [link](https://example.org).\n\n",
            MAX_PAGE_BYTES,
        ),
        (
            "list",
            "- First **step** with a `command` to try.\n",
            MAX_PAGE_BYTES,
        ),
        ("code 1k", "    let x = 42;\n", 2048),
        ("code 8k", "    let x = 42;\n", 16_384),
    ] {
        let mut text = if label.starts_with("code") {
            "```rust\n".to_owned()
        } else {
            String::new()
        };
        text.push_str(&unit.repeat(len.div_ceil(unit.len())));
        text.truncate(len);
        for (arm, name) in [(Arm::Plain, "before"), (Arm::Live, "after")] {
            sample(&format!("{label} {name}"), arm, &text, len / 2);
        }
    }
    let mut steps = String::from("1. **Check** the first step.");
    let start = steps.len();
    for step in 2..=12 {
        steps.push_str("\n\n1. **Check** the next step with `cargo`.");
        if step % 3 == 0 {
            steps.push_str("\n\n    ```sh\n    cargo test\n    ```");
        }
    }
    steps.push_str("\n\nDone.");
    for (arm, label) in [
        (Arm::Plain, "loose steps plain"),
        (Arm::Live, "loose steps live"),
    ] {
        sample(label, arm, &steps, start);
    }
    let mut tight = String::from("- **Check** the first step.");
    let start = tight.len();
    tight.push_str(&"\n- **Check** the next step.".repeat(39));
    tight.push_str("\n\nDone.");
    sample("tight steps live", Arm::Live, &tight, start);
    for len in [200, 500, 1_000, 4_000] {
        let text = format!("**Already bold** {}", "x".repeat(len + 60));
        for (arm, name) in [
            (Arm::Live, "append"),
            (Arm::Whole, "whole formatted paragraph"),
        ] {
            sample(
                &format!("{name} near {len}"),
                arm,
                &text[..len + 60],
                len - 84,
            );
        }
    }
    handoff_height("Measure **bold** and `code`.");
    handoff_height(&format!(
        "Measure {}[a link](https://example.org/long-url)",
        "a word ".repeat(120)
    ));
    let code = format!("```rust\n{}```\n\n", "let x = 42;\n".repeat(2000));
    let mixed = format!("{code}{}", "Following prose. ".repeat(320));
    for (arm, name) in [(Arm::Plain, "before"), (Arm::Live, "after")] {
        sample(
            &format!("after closed code {name}"),
            arm,
            &mixed,
            code.len(),
        );
    }
    let mut first = Vec::new();
    for _ in 0..20 {
        let mut m = Mounted::new(Arm::Whole);
        let now = Instant::now();
        let batch = m.frame(&code);
        first.push(now.elapsed());
        assert!(words(&batch).any(|(_, s)| s.contains("let x = 42;")));
    }
    first.sort_unstable();
    println!(
        "first display of long finished code: p50 {:?} p95 {:?} max {:?}",
        first[9], first[18], first[19]
    );
}
