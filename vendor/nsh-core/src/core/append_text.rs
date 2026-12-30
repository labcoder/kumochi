use super::{Core, Key, NO_KEY, NodeId, TextContext, TextEngine, dirty};
use crate::{AttributedText, style::TextTransform, text::ResolvedTextStyle};
use std::{rc::Rc, sync::Arc};

const CARET: char = '\u{fffc}';
const SLOTS: usize = 3;

pub(super) struct RetainedText {
    raw: Key,
    style: ResolvedTextStyle,
    body: usize,
    caret: bool,
    slots: Vec<Arc<AttributedText>>,
}

impl RetainedText {
    pub(super) fn seed(raw: Key, body: usize, text: &Arc<AttributedText>) -> Option<Self> {
        let style = text.paragraph_strut?;
        let caret = match text.attachments.as_slice() {
            [] => false,
            [a] if a.index.checked_add(1) == Some(text.len_utf16()) => true,
            _ => return None,
        };
        // Each supported run has one unchanged style. Case transforms and
        // italic emoji can change the prefix when followed by new text.
        if style.transform != TextTransform::None
            || style.italic
            || text.spans.len() > 1
            || text.text.len() != body + if caret { CARET.len_utf8() } else { 0 }
        {
            return None;
        }
        Some(Self {
            raw,
            style,
            body,
            caret,
            slots: vec![text.clone()],
        })
    }

    fn publish(&mut self, latest: &Arc<AttributedText>, raw: &str) -> Arc<AttributedText> {
        self.body = raw.len();
        for slot in &mut self.slots {
            if let Some(text) = Arc::get_mut(slot) {
                extend(text, raw, self.style, self.caret);
                return slot.clone();
            }
        }
        let mut cold = (**latest).clone();
        extend(&mut cold, raw, self.style, self.caret);
        let text = Arc::new(cold);
        if self.slots.len() == SLOTS {
            self.slots.remove(0);
        }
        self.slots.push(text.clone());
        text
    }
}

fn extend(text: &mut AttributedText, raw: &str, style: ResolvedTextStyle, caret: bool) {
    let start = text.text.len() - if caret { CARET.len_utf8() } else { 0 };
    if caret {
        text.text.truncate(start);
        text.spans[0].end -= 1;
    }
    text.push(&raw[start..], style);
    if caret {
        text.attachments[0].index = text.len_utf16();
        text.push(CARET.encode_utf8(&mut [0; 3]), style);
    }
}

impl<M: TextEngine> Core<M> {
    pub(super) fn retain_raw_text(&mut self, id: NodeId, retain: bool) -> bool {
        if retain && self.materialize_run(id).is_err() {
            return false;
        }
        let Ok(key) = self.key(id) else { return false };
        let node = &mut self.nodes[key as usize];
        let old = node.rare().retain_text;
        if old != retain {
            node.set_rare(retain, |r| &mut r.retain_text);
            self.mark_text_block(key);
        }
        old
    }

    pub(super) fn append_raw_text(
        &mut self,
        id: NodeId,
        expected_len: usize,
        suffix: &str,
    ) -> bool {
        let Ok(key) = self.key(id) else { return false };
        let raw = &mut self.nodes[key as usize];
        if raw.kind != super::Kind::RawText || !raw.rare().retain_text || raw.text.len() != expected_len {
            return false;
        }
        if !suffix.is_empty() {
            raw.text.push_str(suffix);
            let parent = raw.parent;
            if parent != NO_KEY {
                let block = &self.nodes[parent as usize];
                if block.kind == super::Kind::Text && !block.inline {
                    self.mark(parent, dirty::TEXT_APPEND);
                } else {
                    self.mark_text_block(key);
                }
            }
        }
        true
    }

    pub(super) fn rebuild_text_append(&mut self, key: Key) -> bool {
        let Some(layout) = self.nodes[key as usize].layout else {
            return false;
        };
        let Some(&raw) = self.nodes[key as usize].children.first() else {
            return self.rebuild_text(key);
        };
        let raw_text = &self.nodes[raw as usize].text;
        let Some(super::LeafContext::Text(cx)) = self.layout.get_node_context_mut(layout) else {
            return self.rebuild_text(key);
        };
        let Some(retained) = cx
            .retained
            .as_mut()
            .filter(|r| r.raw == raw && r.body < raw_text.len())
        else {
            return self.rebuild_text(key);
        };
        let unchanged = retained.body;
        cx.text = retained.publish(&cx.text, raw_text);
        let engine = &self.text_engine;
        // Held by this text alone (`prepared_of` shares no append chain), unless a layout still
        // shows it: then the chain starts again.
        let previous = cx.prepared.take().and_then(Rc::into_inner);
        cx.prepared = Some(Rc::new(engine.prepare_append(
            previous,
            &cx.text,
            &cx.alignments,
            &cx.options,
            unchanged,
        )));
        cx.invalidate_text_layout();
        self.layout.mark_dirty(layout);
        self.needs_layout = true;
        true
    }
}

impl<P> TextContext<P> {
    /// The key of its sizes in the measure cache: none while appends leave its hash behind.
    pub(super) fn cache_key(&self) -> Option<u64> {
        self.retained.is_none().then_some(self.layout_hash)
    }

    pub(super) fn invalidate_text_layout(&mut self) {
        self.cache = None;
        self.baseline = None;
        self.same_lines = None;
        self.no_ahead = false;
        self.min_content = None;
        self.laid_out = None;
        self.metadata_changed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ApproxPrepared, ApproxTextEngine, AttachmentAlignments, Op, ROOT_ID, Size, Tag, TextLayout,
        TextOptions, geometry::Points, geometry::px,
    };
    use std::cell::RefCell;

    #[test]
    fn held_unicode_snapshots_keep_their_caret_and_a_released_slot_can_catch_up() {
        let style = ResolvedTextStyle::default();
        let mut initial = AttributedText {
            paragraph_strut: Some(style),
            ..Default::default()
        };
        initial.push("é", style);
        initial.push_attachment(Size::new(px(2.0), px(14.0)), style);
        let first = Arc::new(initial);
        let mut retained = RetainedText::seed(7, 2, &first).unwrap();
        let next = retained.publish(&first, "é🙂");
        assert_eq!((&*first.text, first.attachments[0].index), ("é\u{fffc}", 1));
        assert_eq!(
            (&*next.text, next.spans[0].end, next.attachments[0].index),
            ("é🙂\u{fffc}", 4, 3)
        );
        let released = Arc::as_ptr(&first);
        drop(first);
        let latest = retained.publish(&next, "é🙂字");
        assert_eq!(Arc::as_ptr(&latest), released);
        assert_eq!(
            (
                &*latest.text,
                latest.spans[0].end,
                latest.attachments[0].index
            ),
            ("é🙂字\u{fffc}", 5, 4)
        );
        assert_eq!((&*next.text, next.attachments[0].index), ("é🙂\u{fffc}", 3));
        let third = retained.publish(&latest, "é🙂字1");
        let fourth = retained.publish(&third, "é🙂字12");
        assert_eq!(retained.slots.len(), SLOTS);
        assert_eq!(&*third.text, "é🙂字1\u{fffc}");
        assert_eq!(&*fourth.text, "é🙂字12\u{fffc}");
    }

    /// Records the unchanged prefix of each append that continues a chain.
    #[derive(Default)]
    struct Chained(RefCell<Vec<usize>>);

    impl TextEngine for Chained {
        type Prepared = ApproxPrepared;

        fn prepare(&self, text: &AttributedText) -> ApproxPrepared {
            ApproxTextEngine.prepare(text)
        }

        fn prepare_append(
            &self,
            previous: Option<ApproxPrepared>,
            text: &Arc<AttributedText>,
            alignments: &AttachmentAlignments,
            options: &TextOptions,
            unchanged_utf8: usize,
        ) -> ApproxPrepared {
            if previous.is_some() {
                self.0.borrow_mut().push(unchanged_utf8);
            }
            ApproxTextEngine.prepare_with(text, alignments, options)
        }

        fn measure(&self, prepared: &ApproxPrepared, max_width: Option<Points>) -> Size<Points> {
            ApproxTextEngine.measure(prepared, max_width)
        }

        fn layout(&self, prepared: &ApproxPrepared, size: Size<Points>) -> TextLayout {
            ApproxTextEngine.layout(prepared, size)
        }
    }

    #[test]
    fn an_append_reaches_the_engine_with_its_previous_preparation() {
        let mut core = Core::new(Chained::default(), Size::new(px(300.0), px(300.0)));
        for op in [
            Op::Create {
                id: 2,
                tag: Tag::Text,
            },
            Op::CreateText {
                id: 4,
                text: "old".into(),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            Op::Insert {
                parent: 2,
                child: 4,
                before: None,
            },
        ] {
            core.apply(op).unwrap();
        }
        core.retain_raw_text(4, true);
        core.commit();
        assert!(core.append_raw_text(4, 3, " new"));
        core.commit();
        assert!(core.append_raw_text(4, 7, "er"));
        core.commit();
        assert_eq!(*core.text_engine.0.borrow(), [3, 7]);
    }

    #[test]
    fn raw_replacement_never_extends_a_previous_lifetimes_snapshot() {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(300.0), px(300.0)));
        for op in [
            Op::Create {
                id: 2,
                tag: Tag::Text,
            },
            Op::CreateText {
                id: 4,
                text: "old".into(),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            Op::Insert {
                parent: 2,
                child: 4,
                before: None,
            },
        ] {
            core.apply(op).unwrap();
        }
        core.retain_raw_text(4, true);
        core.commit();
        let key = core.key(2).unwrap();
        let layout = core.nodes[key as usize].layout.unwrap();
        let held = core.text_cx(layout).text.clone();
        assert!(core.append_raw_text(4, 3, "🙂"));
        core.commit();
        assert_eq!(&*core.text_cx(layout).text.text, "old🙂");
        core.retain_raw_text(4, false);
        core.apply(Op::SetText {
            id: 4,
            text: "new".into(),
        })
        .unwrap();
        assert!(!core.append_raw_text(4, 3, "discarded"));
        core.retain_raw_text(4, true);
        assert!(core.append_raw_text(4, 3, "🦀"));
        core.commit();
        assert_eq!(&*core.text_cx(layout).text.text, "new🦀");
        assert_eq!(&*held.text, "old");
    }
}
