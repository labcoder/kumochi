//! Per-owner retained layouts. DirectWrite still owns shaping and wrapping of the editable tail.

use std::cell::{OnceCell, RefCell};

use nsh_core::{ATTACHMENT_CHAR, AttachmentAlignments, TextOptions};
use windows::Win32::Graphics::DirectWrite::IDWriteTextAnalyzer1;

use super::*;

/// A native preparation, optionally with an append-owned, fixed-width prefix.
pub struct Prepared {
    native: OnceCell<NativePrepared>,
    append: Option<Append>,
}

struct Append {
    text: Arc<AttributedText>,
    body: usize,
    style: ResolvedTextStyle,
    generation: u64,
    prefix: Option<Prefix>,
    /// Tail lines below which no cut is tried, after one failed its check.
    wait: usize,
    tail: OnceCell<NativePrepared>,
    next: RefCell<Option<Next>>,
}

/// What a layout of this preparation leaves for the next one in its chain.
enum Next {
    Settled(Settled),
    /// A cut failed its check: try again once the tail has this many lines.
    Wait(usize),
}

/// Lines a cut settled, to extend the prefix of `from` bytes they were laid out after.
struct Settled {
    from: usize,
    constraint: Points,
    bytes: usize,
    utf16: u32,
    width: Points,
    height: Points,
    runs: Vec<Arc<Run>>,
    lines: Vec<Line>,
}

struct Prefix {
    constraint: Points,
    bytes: usize,
    utf16: u32,
    width: Points,
    height: Points,
    /// Each layout shares these: a frame adds no copy that grows with the text.
    settled: Arc<[Arc<Segment>]>,
}

impl Prepared {
    pub(super) fn plain(native: NativePrepared) -> Self {
        Self {
            native: OnceCell::from(native),
            append: None,
        }
    }

    pub(super) fn append(
        previous: Option<Self>,
        text: &Arc<AttributedText>,
        alignments: &AttachmentAlignments,
        options: &TextOptions,
        unchanged_utf8: usize,
        engine: &DWriteTextEngine,
    ) -> Self {
        let fallback = || Self::plain(engine.prepare_options(text, alignments, options.indent));
        let Some((body, style)) = eligible(text, alignments, options) else {
            return fallback();
        };
        let generation = font_generation();
        let previous = previous.and_then(|p| p.append).filter(|old| {
            old.generation == generation
                && old.style == style
                && old.text.paragraph_strut == text.paragraph_strut
                && old.text.align == text.align
                && old.text.writing_direction == text.writing_direction
                && matches!(
                    (old.text.attachments.first(), text.attachments.first()),
                    (None, None) | (Some(_), Some(_))
                )
                && old
                    .text
                    .attachments
                    .first()
                    .zip(text.attachments.first())
                    .is_none_or(|(a, b)| a.width == b.width && a.height == b.height)
                && unchanged_utf8 == old.body
                && body > old.body
                && text
                    .text
                    .as_bytes()
                    .starts_with(&old.text.text.as_bytes()[..old.body])
        });
        let start = previous.as_ref().map_or(0, |old| old.body);
        if !text.text[start..body].chars().all(retainable) {
            return fallback();
        }
        let (prefix, wait) = previous.map_or((None, 0), |old| match old.next.into_inner() {
            Some(Next::Settled(settled)) => (settled.onto(old.prefix), 0),
            Some(Next::Wait(lines)) => (old.prefix, lines),
            None => (old.prefix, old.wait),
        });
        Self {
            native: OnceCell::new(),
            append: Some(Append {
                text: Arc::clone(text),
                body,
                style,
                generation,
                prefix,
                wait,
                tail: OnceCell::new(),
                next: RefCell::new(None),
            }),
        }
    }

    pub(super) fn native(&self, engine: &DWriteTextEngine) -> &NativePrepared {
        self.native.get_or_init(|| {
            let append = self
                .append
                .as_ref()
                .expect("lazy preparation has an append owner");
            engine.prepare_options(&append.text, &AttachmentAlignments::default(), None)
        })
    }

    #[cfg(test)]
    pub(super) fn has_dwrite(&self) -> bool {
        self.native.get().is_some_and(NativePrepared::has_dwrite)
    }

    #[cfg(test)]
    pub(super) fn lines_capacity(&self) -> usize {
        self.native.get().map_or(0, NativePrepared::lines_capacity)
    }

    fn at_width(
        &self,
        engine: &DWriteTextEngine,
        width: Option<Points>,
    ) -> (&NativePrepared, Option<&Prefix>) {
        let Some((append, prefix)) = self.append.as_ref().and_then(|a| {
            a.prefix
                .as_ref()
                .filter(|p| width == Some(p.constraint) && a.generation == font_generation())
                .map(|p| (a, p))
        }) else {
            return (self.native(engine), None);
        };
        let tail = append.tail.get_or_init(|| {
            engine.prepare_options(
                &append.piece(prefix.bytes, append.text.text.len()),
                &AttachmentAlignments::default(),
                None,
            )
        });
        (tail, Some(prefix))
    }

    pub(super) fn measure(&self, engine: &DWriteTextEngine, width: Option<Points>) -> Size<Points> {
        let (native, prefix) = self.at_width(engine, width);
        let mut size = engine.measure_native(native, width, prefix.map_or(px(0.0), |p| p.height));
        if let Some(prefix) = prefix {
            size.width = size.width.max(prefix.width);
        }
        size
    }

    pub(super) fn layout(
        &self,
        engine: &DWriteTextEngine,
        width: Points,
        policy: ReleasePolicy,
    ) -> WinLayout {
        let (native, prefix) = self.at_width(engine, Some(width));
        // An append chain reads the native line metrics after layout (`promote`).
        let policy = if self.append.is_some() {
            ReleasePolicy::Keep
        } else {
            policy
        };
        let mut suffix = engine.layout_native(native, width, policy);
        if let Some(prefix) = prefix {
            prefix.shift(native, &mut suffix);
        }
        if let Some(append) = &self.append {
            if width.0 > 0.0 && width.0.is_finite() && append.generation == font_generation() {
                append.promote(engine, native, &suffix, prefix, width);
            }
        }
        suffix.settled = prefix.map(|p| Arc::clone(&p.settled));
        suffix
    }
}

impl Prefix {
    fn shift(&self, native: &NativePrepared, suffix: &mut WinLayout) {
        let mut y = self.height;
        for line in &mut suffix.lines {
            let baseline = y.0 + line.info.ascender.0;
            for run in &mut suffix.runs[line.runs.clone()] {
                let run = Arc::get_mut(run).expect("a new native layout owns its runs");
                run.baseline = baseline;
                for index in &mut *run.indices {
                    *index += self.utf16;
                }
            }
            if let [attachment] = &native.attachments[..]
                && (line.info.start..line.info.end).contains(&attachment.index)
                && let [Some((_, top))] = &mut suffix.attachments[..]
            {
                *top = baseline - attachment.top;
            }
            line.info.start += self.utf16;
            line.info.end += self.utf16;
            line.info.y = y;
            y += line.info.height;
        }
        for inline in &mut suffix.inline {
            inline.index += self.utf16;
        }
    }
}

fn eligible(
    t: &AttributedText,
    alignments: &AttachmentAlignments,
    options: &TextOptions,
) -> Option<(usize, ResolvedTextStyle)> {
    let [span] = t.spans.as_slice() else {
        return None;
    };
    let style = span.style;
    if span.start != 0
        || style.hidden
        || style.italic
        || style.letter_spacing.0 != 0.0
        || style.font_variant.0 != 0
        || style.line_height.0 <= 0.0
        || style.line_height.0.fract() != 0.0
        || t.paragraph_strut_or_first() != style
        || t.rtl
        || t.writing_direction == Some(true)
        || t.no_wrap
        || t.max_lines != 0
        || !matches!(t.align, TextAlign::Auto | TextAlign::Left)
        || options.indent.is_some()
        || *alignments != AttachmentAlignments::default()
    {
        return None;
    }
    let body = match t.attachments.as_slice() {
        [] => &*t.text,
        [a] if a.index.checked_add(1) == Some(span.end)
            && a.width.0.is_finite()
            && a.height.0.is_finite() =>
        {
            t.text.strip_suffix(ATTACHMENT_CHAR)?
        }
        _ => return None,
    };
    Some((body.len(), style))
}

/// Whether `c` keeps a retained piece's assumptions: a left-to-right paragraph, and no
/// attachment mark in the body. Shaping and breaking at a cut are checked where it is made.
fn retainable(c: char) -> bool {
    !matches!(
        c,
        '\u{0590}'..='\u{08FF}'
            | '\u{FB1D}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFF}'
            | '\u{10800}'..='\u{10FFF}'
            | '\u{1E800}'..='\u{1EFFF}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | ATTACHMENT_CHAR
    )
}

impl Settled {
    fn onto(self, prefix: Option<Prefix>) -> Option<Prefix> {
        let mut prefix = match prefix {
            Some(p) if p.bytes == self.from && p.constraint == self.constraint => p,
            p if self.from != 0 => return p,
            _ => Prefix {
                constraint: self.constraint,
                bytes: 0,
                utf16: 0,
                width: px(0.0),
                height: px(0.0),
                settled: Arc::new([]),
            },
        };
        let segment = Arc::new(Segment {
            runs: self.runs,
            lines: self.lines,
        });
        prefix.settled = prefix.settled.iter().cloned().chain([segment]).collect();
        prefix.width = prefix.width.max(self.width);
        prefix.height = self.height;
        prefix.bytes += self.bytes;
        prefix.utf16 += self.utf16;
        Some(prefix)
    }
}

impl Append {
    fn piece(&self, from: usize, to: usize) -> AttributedText {
        let text = &self.text.text[from..to];
        let mut piece = AttributedText {
            paragraph_strut: self.text.paragraph_strut,
            align: self.text.align,
            writing_direction: Some(false),
            ..Default::default()
        };
        if text.ends_with(ATTACHMENT_CHAR)
            && let Some(a) = self.text.attachments.first()
        {
            piece.push(text.trim_end_matches(ATTACHMENT_CHAR), self.style);
            piece.push_attachment(Size::new(a.width, a.height), self.style);
        } else {
            piece.push(text, self.style);
        }
        piece
    }

    fn promote(
        &self,
        engine: &DWriteTextEngine,
        native: &NativePrepared,
        suffix: &WinLayout,
        prefix: Option<&Prefix>,
        width: Points,
    ) {
        if self.next.borrow().is_some() {
            return;
        }
        let lines = native.transient.lines.borrow();
        // Avoid typesetting stable segments more frequently than every four lines, and
        // leave two lines of lookahead to keep the unfinished word and its wrap in the tail.
        if lines.len() < self.wait.max(6) || lines.len() != suffix.lines.len() {
            return;
        }
        let mut end: u32 = lines.iter().take(lines.len() - 2).map(|l| l.length).sum();
        for (i, line) in lines
            .iter()
            .enumerate()
            .take(lines.len() - 2)
            .skip(3)
            .rev()
            .take(8)
        {
            let cut = end as usize;
            let hard =
                line.newlineLength == 1 && native.text.get(cut.saturating_sub(1)) == Some(&10);
            let soft = !hard
                && line.trailingWhitespaceLength == 1
                && ordinary_space(native.text.as_slice(), cut)
                && suffix
                    .runs
                    .get(suffix.lines[i].runs.clone())
                    .and_then(|runs| runs.last())
                    .zip(suffix.runs.get(suffix.lines[i + 1].runs.start))
                    .is_some_and(|(before, after)| {
                        !before.rtl()
                            && !after.rtl()
                            && !after.font.color
                            && before.font.face.0.as_raw() == after.font.face.0.as_raw()
                            && simple_break(engine, &after.font.face.0, &native.text[cut - 2..=cut])
                    });
            if hard || soft {
                let start = prefix.map_or(0, |p| p.bytes);
                let delta = utf8_at(&self.text.text[start..self.body], end);
                if let Some(delta) = delta {
                    let native_prefix = engine.prepare_options(
                        &self.piece(start, start + delta),
                        &AttachmentAlignments::default(),
                        None,
                    );
                    let size = engine.measure_native(&native_prefix, Some(width), px(0.0));
                    let checked = native_prefix.transient.lines.borrow();
                    let count = i + 1;
                    if checked.len() == count + usize::from(hard)
                        && checked[..count].iter().zip(&lines[..count]).all(|(a, b)| {
                            a.length == b.length
                                && a.trailingWhitespaceLength == b.trailingWhitespaceLength
                                && a.newlineLength == b.newlineLength
                        })
                    {
                        self.next.replace(Some(Next::Settled(Settled {
                            from: start,
                            constraint: width,
                            bytes: delta,
                            utf16: end,
                            width: size.width,
                            height: suffix.lines[count].info.y,
                            runs: suffix.runs[..suffix.lines[i].runs.end].to_vec(),
                            lines: suffix.lines[..count].to_vec(),
                        })));
                        return;
                    }
                    // One check per attempt, so a reply that never settles costs no more.
                    break;
                }
            }
            end -= line.length;
        }
        self.next.replace(Some(Next::Wait(lines.len() + 4)));
    }
}

fn ordinary_space(text: &[u16], cut: usize) -> bool {
    cut >= 2
        && text[cut - 1] == u16::from(b' ')
        && [cut - 2, cut].into_iter().all(|i| {
            text.get(i)
                .and_then(|u| char::from_u32(u32::from(*u)))
                .is_some_and(char::is_alphabetic)
        })
}

fn simple_break(engine: &DWriteTextEngine, face: &IDWriteFontFace, units: &[u16]) -> bool {
    // SAFETY: the factory is live and is used on its engine thread.
    let Ok(analyzer) = (unsafe { engine.factory.CreateTextAnalyzer() }) else {
        return false;
    };
    let Ok(analyzer) = analyzer.cast::<IDWriteTextAnalyzer1>() else {
        return false;
    };
    let (mut simple, mut read) = (BOOL::default(), 0);
    let length = units.len() as u32;
    // SAFETY: DirectWrite reads exactly `length` UTF-16 units; both out values are local.
    let result = unsafe {
        analyzer.GetTextComplexity(
            PCWSTR(units.as_ptr()),
            length,
            face,
            &mut simple,
            &mut read,
            None,
        )
    };
    result.is_ok() && simple.as_bool() && read == length
}

fn utf8_at(text: &str, units: u32) -> Option<usize> {
    let mut remaining = units;
    for (i, c) in text.char_indices() {
        if remaining == 0 {
            return Some(i);
        }
        remaining = remaining.checked_sub(c.len_utf16() as u32)?;
    }
    (remaining == 0).then_some(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::geometry::point;

    fn source(body: &str, style: ResolvedTextStyle) -> Arc<AttributedText> {
        let mut text = AttributedText::default();
        text.push(body, style);
        text.push_attachment(Size::new(px(2.0), px(14.0)), style);
        Arc::new(text)
    }

    fn first_run(layout: &TextLayout) -> &Arc<Run> {
        layout
            .downcast::<WinLayout>()
            .unwrap()
            .runs()
            .next()
            .unwrap()
    }

    fn compare(
        engine: &DWriteTextEngine,
        text: &AttributedText,
        p: &Prepared,
        width: Points,
    ) -> TextLayout {
        let full = engine.prepare(text);
        let size = engine.measure(&full, Some(width));
        assert_eq!(engine.measure(p, Some(width)), size);
        let size = Size::new(width, size.height);
        let actual = engine.layout(p, size);
        let expected = engine.layout(&full, size);
        let lines = engine.lines(&expected);
        assert_eq!(
            engine.lines(&actual),
            lines,
            "identical wraps and UTF-16 offsets"
        );
        assert_eq!(engine.attachments(&actual), engine.attachments(&expected));
        let glyphs = |layout: &TextLayout| -> Vec<u32> {
            let l = layout.downcast::<WinLayout>().unwrap();
            l.runs().flat_map(|r| r.indices.iter().copied()).collect()
        };
        assert_eq!(
            glyphs(&actual),
            glyphs(&expected),
            "paint draws every glyph once"
        );
        let mut native_boxes = Vec::new();
        let mut retained_boxes = Vec::new();
        let end = text.len_utf16();
        engine.range_rects(&expected, 3..end, &mut native_boxes);
        engine.range_rects(&actual, 3..end, &mut retained_boxes);
        assert_eq!(
            retained_boxes, native_boxes,
            "selection crosses the retained seam"
        );
        for line in lines {
            for x in [line.x, line.x + line.width / 2.0, line.x + line.width] {
                let probe = point(x, line.y + line.height / 2.0);
                let expected_hit = engine.hit_test(&expected, probe);
                assert_eq!(engine.hit_test(&actual, probe), expected_hit);
                assert_eq!(
                    engine.caret_rect(&actual, expected_hit),
                    engine.caret_rect(&expected, expected_hit)
                );
            }
        }
        actual
    }

    #[test]
    fn append_reuses_native_soft_lines_and_keeps_full_geometry() {
        let _fonts = crate::text::tests::REGISTERING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let engine = DWriteTextEngine::default();
        let style = ResolvedTextStyle {
            font_size: px(14.0),
            line_height: px(20.0),
            ..Default::default()
        };
        let mut body = "The sea is blue. The coast is clear. Café. ".repeat(24);
        let alignments = AttachmentAlignments::default();
        let options = TextOptions::default();
        let width = px(170.0);
        let initial = source(&body, style);
        let mut prepared = engine.prepare_append(None, &initial, &alignments, &options, 0);
        let mut previous = compare(&engine, &initial, &prepared, width);
        for delta in ["A", "qui", "te dif", "ferent café. ", "La côte change."] {
            let unchanged = body.len();
            body.push_str(delta);
            let text = source(&body, style);
            prepared =
                engine.prepare_append(Some(prepared), &text, &alignments, &options, unchanged);
            let next = compare(&engine, &text, &prepared, width);
            let old_run = first_run(&previous);
            let new_run = first_run(&next);
            assert!(
                Arc::ptr_eq(old_run, new_run),
                "the first native glyph run was not recorded again"
            );
            previous = next;
        }
        let ordinary = body.len();
        for _ in 0..6 {
            let unchanged = body.len();
            body.push_str(
                "Notes (v2): \"quoted\" \u{2014} `code`, *bold* 🙂 50% / #x_y 漢字かな.\n- ",
            );
            let text = source(&body, style);
            prepared =
                engine.prepare_append(Some(prepared), &text, &alignments, &options, unchanged);
            assert!(
                prepared.append.is_some(),
                "reply punctuation keeps the chain"
            );
            let next = compare(&engine, &text, &prepared, width);
            assert!(Arc::ptr_eq(first_run(&previous), first_run(&next)));
            previous = next;
        }
        let settled = prepared.append.as_ref().and_then(|a| a.prefix.as_ref());
        assert!(
            settled.is_some_and(|p| p.bytes > ordinary),
            "cuts settle in reply punctuation"
        );
        assert!(
            settled
                .zip(previous.downcast::<WinLayout>().unwrap().settled.as_ref())
                .is_some_and(|(prefix, laid_out)| Arc::ptr_eq(&prefix.settled, laid_out)),
            "a layout shares the settled lines instead of copying them"
        );
        let text = source(&body, style);
        let resized = compare(&engine, &text, &prepared, px(128.0));
        assert!(
            !Arc::ptr_eq(first_run(&previous), first_run(&resized)),
            "resizing must run native layout at the new width"
        );
        let mut replacement = body.clone();
        replacement.replace_range(..1, "M");
        let replaced = source(&replacement, style);
        let prepared =
            engine.prepare_append(Some(prepared), &replaced, &alignments, &options, body.len());
        let replaced_layout = compare(&engine, &replaced, &prepared, width);
        assert!(
            !Arc::ptr_eq(first_run(&previous), first_run(&replaced_layout)),
            "an equal-length replacement cannot reuse its predecessor's glyphs"
        );
        body = replacement;
        let unchanged = body.len();
        body.push_str(" عربي \u{2067}שלום\u{2069} 🧑🏽‍🎨 cafe\u{0301}");
        let text = source(&body, style);
        let prepared =
            engine.prepare_append(Some(prepared), &text, &alignments, &options, unchanged);
        assert!(
            prepared.append.is_none(),
            "right-to-left text and bidi controls need full analysis"
        );
        compare(&engine, &text, &prepared, width);
    }
}
