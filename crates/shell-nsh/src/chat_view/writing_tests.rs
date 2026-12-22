use std::cell::RefCell;
use std::time::Instant;

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::{DataToShell, MAX_PAGE_BYTES, Phase, RunId, ThreadId};
use nsh_core::element::{Component, NoEvent, Root, Scope, element_ref, spawn};
use nsh_core::{
    Core, EventKind, EventPayload, MountBatch, MountItem, NodeId, PayloadValue, Points,
    Size as Bounds,
};

use super::super::{RowKey, names};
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
            Some(live),
            None,
            None,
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
                answer::rich(doc, &strings, c, key, |_| {}).into_element()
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
        Self {
            core,
            chat,
            changed,
            selection,
        }
    }

    fn select(&mut self, text: &str) {
        assert!(self.core.component_event(
            self.selection.expect("the row is selectable"),
            EventKind::SelectionChange,
            &EventPayload::Map(vec![("text", PayloadValue::Str(text.to_owned()))])
        ));
    }

    fn frame(&mut self, delta: &str) -> MountBatch {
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
        self.core.commit().expect("changed frame")
    }
}

fn words(batch: &MountBatch) -> impl Iterator<Item = (NodeId, &str)> {
    batch.items.iter().filter_map(|item| match item {
        MountItem::Text { id, text, .. } => Some((*id, text.text.as_str())),
        _ => None,
    })
}

#[test]
fn a_completed_paragraph_stays_mounted_above_the_one_that_changes() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("**One**\n\nTwo **");
    let id = words(&first)
        .find(|(_, s)| *s == "One")
        .expect("formatted word")
        .0;
    assert!(words(&first).any(|(_, s)| s == "Two **\u{fffc}"));
    let top = m.core.measure(id).expect("prefix").page.y;
    for (delta, expected) in [
        ("words**", "Two **words**"),
        ("\n\n# Head", "Head"),
        ("\n- item", "• item"),
        ("\n```rs\nlet n", "```rs\nlet n"),
        (" = 2;", "```rs\nlet n = 2;"),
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
fn a_list_grows_in_one_text_even_when_the_marker_arrives_in_pieces() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("Start\n\n- café");
    let (id, _) = words(&first).find(|(_, s)| *s == "• café\u{fffc}").unwrap();
    for (delta, expected) in [
        ("\n-", "• café\n"),
        (" two\n- 三", "• café\n• two\n• 三"),
        ("\n**strong**", "• café\n• two\n• 三\n**strong**"),
    ] {
        let next = m.frame(delta);
        assert_eq!(
            words(&next).collect::<Vec<_>>(),
            [(id, format!("{expected}\u{fffc}").as_str())]
        );
    }
    let next = m.frame("\n\nNext");
    assert!(words(&next).any(|(_, s)| s.contains("strong") && !s.contains("**")));
    assert!(words(&next).any(|(_, s)| s == "Next\u{fffc}"));
}

#[test]
fn selecting_the_open_paragraph_keeps_its_node_until_release() {
    let mut m = Mounted::new(Arm::Live);
    let first = m.frame("First\n\n**second");
    let id = words(&first).find(|(_, s)| s.starts_with("**")).unwrap().0;
    m.select("second");
    let next = m.frame("**\n\nThird");
    assert_eq!(
        words(&next).collect::<Vec<_>>(),
        [(id, "**second**\n\nThird\u{fffc}")]
    );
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
#[ignore = "native CPU benchmark: cargo test -p kumochi-shell-nsh --locked --release writing_frame_cost -- --ignored --nocapture --test-threads=1"]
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
