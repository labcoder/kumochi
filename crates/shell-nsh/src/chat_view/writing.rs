use std::cell::Cell;
use std::ops::Range;

use nsh_base::theme;
use nsh_core::element::{
    AccessibilityRole, AccessibilityState, Accessible, AnyElement, Element, ElementRef, FontWeight,
    Interactive, IntoElement, Memo, ParentElement, SharedString, Signal, Styled,
    TextSelectionEvent, TextUpdate, append_text, computed, dynamic, px, relative, signal, stored,
    view, when,
};

use super::{LiveText, answer, caret, stream_update};
use crate::ui::theme::{Size, length};

#[cfg(test)]
#[path = "writing_tests.rs"]
mod tests;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Prose,
    Heading(usize),
    List,
    Code,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Tail {
    start: usize,
    kind: Kind,
}

#[derive(Default)]
struct Scan {
    seen: usize,
    line: usize,
    fence: Option<(u8, usize)>,
    tail: Tail,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Free,
    Held,
}

fn marker(line: &str) -> Kind {
    let bytes = line.as_bytes();
    let space = |at| matches!(bytes.get(at), Some(b' ' | b'\t'));
    match bytes.first() {
        Some(b'#') => {
            let level = bytes.iter().take(7).take_while(|&&b| b == b'#').count();
            if level <= 6 && space(level) {
                return Kind::Heading(level);
            }
        }
        Some(b'-' | b'*' | b'+') if space(1) => return Kind::List,
        Some(b'0'..=b'9') => {
            let n = bytes
                .iter()
                .take(10)
                .take_while(|b| b.is_ascii_digit())
                .count();
            if n <= 9 && matches!(bytes.get(n), Some(b'.' | b')')) && space(n + 1) {
                return Kind::List;
            }
        }
        _ => {}
    }
    Kind::Prose
}

fn fence(line: &str) -> Option<(u8, usize)> {
    let line = line.trim_start_matches(' ');
    let &mark @ (b'`' | b'~') = line.as_bytes().first()? else {
        return None;
    };
    let width = line.bytes().take_while(|&b| b == mark).count();
    (width >= 3).then_some((mark, width))
}

impl Scan {
    fn finish(&mut self, at: usize) {
        if at > self.tail.start {
            self.tail = Tail {
                start: at,
                kind: Kind::Prose,
            };
        }
    }

    fn inspect(&mut self, line: &str, end: Option<usize>) {
        if let Some((mark, width)) = self.fence {
            if let Some(end) = end
                && !line.starts_with("    ")
                && let Some((b, n)) = fence(line)
                && b == mark
                && n >= width
                && line.trim_start_matches(' ')[n..].trim().is_empty()
            {
                self.fence = None;
                self.finish(end);
            }
            return;
        }
        if !line.starts_with("    ")
            && let Some(run) = fence(line)
        {
            if run.0 == b'`' && line.trim_start_matches(' ')[run.1..].contains('`') {
                if self.tail.kind == Kind::Code {
                    self.tail.kind = Kind::Prose;
                }
                return;
            }
            self.finish(self.line);
            self.tail.kind = Kind::Code;
            if end.is_some() {
                self.fence = Some(run);
            }
            return;
        }
        if let Some(end) = end
            && line.trim().is_empty()
        {
            if self.tail.start < self.line {
                self.finish(end);
            } else {
                self.tail.start = end;
            }
            return;
        }
        let kind = marker(line);
        if kind != Kind::Prose && (kind != Kind::List || self.tail.kind != Kind::List) {
            self.finish(self.line);
            self.tail.kind = kind;
        }
        if let Some(end) = end
            && matches!(kind, Kind::Heading(_))
        {
            self.finish(end);
        }
    }

    fn update(&mut self, source: &str, selection: Selection) -> Tail {
        if source.len() < self.seen {
            *self = Self::default();
        }
        if selection == Selection::Free && source.len() > self.seen {
            for (i, _) in source[self.seen..].match_indices('\n') {
                let at = self.seen + i;
                self.inspect(&source[self.line..at], Some(at + 1));
                self.line = at + 1;
            }
            self.inspect(&source[self.line..], None);
            self.seen = source.len();
        }
        self.tail
    }
}

fn list_update(cursor: &Cell<usize>, prior: Option<usize>, body: &str) -> TextUpdate {
    let prior = prior.filter(|_| body.is_char_boundary(cursor.get()));
    let start = prior.map_or(0, |_| cursor.get());
    let mut at = start;
    let mut suffix = String::new();
    for line in body[start..].split_inclusive('\n') {
        if (at == 0 || body.as_bytes()[at - 1] == b'\n') && line.starts_with(['-', '*', '+']) {
            if line.len() == 1 {
                break;
            }
            if marker(line) == Kind::List {
                suffix.push('•');
                suffix.push_str(&line[1..]);
                at += line.len();
                continue;
            }
        }
        suffix.push_str(line);
        at += line.len();
    }
    cursor.set(at);
    match prior {
        None => TextUpdate::Replace(suffix),
        Some(_) if suffix.is_empty() => TextUpdate::Unchanged,
        Some(_) => TextUpdate::Append(suffix),
    }
}

impl Tail {
    fn update(self, prior: Option<usize>, source: &str, cursor: &Cell<usize>) -> TextUpdate {
        let Some(body) = source.get(self.start..) else {
            return TextUpdate::Replace(String::new());
        };
        match self.kind {
            Kind::Heading(n) => stream_update(prior, body.get(n + 1..).unwrap_or_default()),
            Kind::List if !body.is_empty() => list_update(cursor, prior, body),
            _ => stream_update(prior, body),
        }
    }

    fn text(self, live: LiveText) -> nsh_core::element::Text {
        let (epoch, thread) = live.life;
        let cursor = Cell::new(0);
        let words = append_text(move |prior| {
            live.c.live.get();
            live.with_part(|source| self.update(prior, source, &cursor))
        })
        .native_id(&format!(
            "nsh:append:{epoch}:{}:{}:{}:{}",
            thread.0, live.run.0, live.part, self.start
        ))
        .select_text()
        .text_color(|| theme().foreground)
        .w(relative(answer::READING_WIDTH))
        .child(caret());
        match self.kind {
            Kind::Code => words
                .w_full()
                .font_family(|| {
                    theme()
                        .font_mono
                        .clone()
                        .unwrap_or_else(|| "monospace".into())
                })
                .text_size(|| px(length(Size::TextCode, 13.0)))
                .line_height(|| px(length(Size::LeadingCode, 20.0)))
                .bg(|| theme().card),
            Kind::Heading(level) => {
                let (size, pitch, tracking) = match level {
                    1 => (27.0, 1.25, -0.02),
                    2 => (20.0, 1.35, -0.012),
                    3 => (17.0, 1.35, -0.012),
                    _ => (15.0, 1.35, -0.012),
                };
                words
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(size))
                    .line_height(px(size * pitch))
                    .letter_spacing(px(size * tracking))
            }
            _ => words
                .text_size(|| px(length(Size::TextBody, 14.0)))
                .line_height(|| px(length(Size::LeadingBody, 20.0))),
        }
    }
}

impl LiveText {
    fn with_part<T>(self, f: impl FnOnce(&str) -> T) -> T {
        self.read(|shown| f(shown.map_or("", |s| s.part(self.part).0)))
    }
}

pub(super) fn show(
    live: LiveText,
    name: impl Fn() -> String + 'static,
    focus: Signal<u64>,
    current: Memo<bool>,
    target: ElementRef,
) -> AnyElement {
    let held = signal(Selection::Free);
    let scan = stored(Scan::default());
    let tail = computed(move || {
        live.c.live.get();
        let held = held.get();
        live.with_part(|source| scan.with(|scan| scan.update(source, held)))
    });
    let end = computed(move || tail.get().start);
    let closed = stored(Vec::<Range<usize>>::new());
    let batches = computed(move || {
        let end = end.get();
        closed.with(|ranges| {
            let start = ranges.last().map_or(0, |range| range.end);
            if end < start {
                ranges.clear();
            } else if live
                .with_part(|source| source.get(start..end).is_some_and(|s| !s.trim().is_empty()))
            {
                ranges.push(start..end);
            }
            ranges.clone()
        })
    });
    let visible = computed(move || batches.with(|ranges| !ranges.is_empty()));
    let name = computed(move || SharedString::from(name()));
    view()
        .element_ref(&target)
        .label(move || name.get())
        .accessibility_state(move || AccessibilityState {
            selected: current.get(),
            ..Default::default()
        })
        .selectable(true)
        .on_text_selection_change(move |selection: &TextSelectionEvent| {
            held.set(if selection.dragging || !selection.text.is_empty() {
                Selection::Held
            } else {
                Selection::Free
            });
            focus.update(|n| *n = n.wrapping_add(1));
        })
        .gap(|| px(length(Size::LeadingBody, 20.0)))
        .child(when(
            move || visible.get(),
            move || {
                answer::prefix(
                    batches,
                    move |range| {
                        live.with_part(|source| {
                            SharedString::from(source.get(range).unwrap_or_default().to_owned())
                        })
                    },
                    live.c.strings.get(),
                )
            },
        ))
        .child(dynamic(move || {
            let words = tail
                .get()
                .text(live)
                .on_focus(move |(): &()| focus.update(|n| *n = n.wrapping_add(1)));
            if visible.get() {
                words
            } else {
                words
                    .accessible(true)
                    .role(AccessibilityRole::Text)
                    .label(move || name.get())
            }
        }))
        .into_element()
}
