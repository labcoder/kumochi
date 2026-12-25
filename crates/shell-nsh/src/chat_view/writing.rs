use std::cell::Cell;
use std::fmt::Write as _;

use nsh_base::theme;
use nsh_core::element::{
    AccessibilityRole, AccessibilityState, Accessible, AnyElement, Element, ElementRef, FontWeight,
    Interactive, IntoElement, Memo, ParentElement, SharedString, Signal, Styled,
    TextSelectionEvent, TextUpdate, append_text, computed, dynamic, px, signal, stored, view, when,
};

use super::answer::Step;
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
    step: Option<Step>,
}

#[derive(Clone, Copy)]
struct List {
    content: usize,
    delimiter: u8,
    step: Step,
    last: usize,
    internal_break: bool,
}

impl List {
    fn at(line: &str, last: usize) -> Option<Self> {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if indent > 3 {
            return None;
        }
        let (token, _) = trimmed.split_once([' ', '\t'])?;
        let delimiter = *token.as_bytes().last()?;
        let number = match delimiter {
            b'-' | b'*' | b'+' if token.len() == 1 => None,
            b'.' | b')' if (2..=10).contains(&token.len()) => {
                let digits = &token[..token.len() - 1];
                if !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                Some(digits.parse().ok()?)
            }
            _ => return None,
        };
        let marker = indent + token.len();
        let mut content = marker;
        for b in line[marker..].bytes() {
            match b {
                b' ' => content += 1,
                b'\t' => content += 4 - content % 4,
                _ => break,
            }
            if content > marker + 4 {
                content = marker + 1;
                break;
            }
        }
        Some(Self {
            content,
            delimiter,
            step: Step {
                number,
                loose: false,
            },
            last,
            internal_break: false,
        })
    }
}

#[derive(Default)]
struct Scan {
    seen: usize,
    line: usize,
    fence: Option<(u8, usize)>,
    tail: Tail,
    list: Option<List>,
    sibling: Option<Tail>,
    list_break: bool,
    indented: bool,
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
        Some(b'-' | b'*' | b'+' | b'0'..=b'9' | b' ') if List::at(line, 0).is_some() => {
            return Kind::List;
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

fn partial_item(line: &str) -> bool {
    if matches!(line, "-" | "*" | "+") {
        return true;
    }
    let digits = line.strip_suffix(['.', ')']).unwrap_or(line);
    (1..=9).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

fn interrupts_prose(line: &str) -> bool {
    let Some((mark, rest)) = line.trim_start_matches(' ').split_once([' ', '\t']) else {
        return false;
    };
    !rest.trim_start().is_empty()
        && matches!(mark.trim_start_matches('0'), "-" | "*" | "+" | "1." | "1)")
}

impl Scan {
    fn finish(&mut self, at: usize) {
        if at > self.tail.start {
            self.list = None;
            self.sibling = None;
            self.tail = Tail {
                start: at,
                ..Tail::default()
            };
        }
    }

    fn continuation(&mut self, before: &str, line: &str, end: Option<usize>) -> bool {
        if let Some(list) = &mut self.list {
            if line.trim().is_empty() {
                self.list_break |= end.is_some();
                return true;
            }
            let trimmed = line.trim_start_matches(' ');
            if line.len() - trimmed.len() < list.content {
                if end.is_none() && partial_item(trimmed) {
                    return true;
                }
                if let Some(next) = List::at(line, self.line)
                    && next.delimiter == list.delimiter
                {
                    list.content = next.content;
                    if list.last != self.line {
                        // shortcut: a late blank widens earlier steps only at settle; revisit if that shift matters.
                        list.step.loose = list.step.loose
                            || self.list_break
                            || (list.internal_break && answer::loose_item(&before[list.last..]));
                        list.internal_break = false;
                        list.last = self.line;
                        if let Some(n) = &mut list.step.number {
                            *n += 1;
                        }
                        self.sibling = Some(Tail {
                            start: self.line,
                            kind: Kind::List,
                            step: Some(list.step),
                        });
                    }
                    self.list_break = false;
                    return true;
                }
            }
            if line.starts_with([' ', '\t']) {
                list.internal_break |= self.list_break;
                self.list_break = false;
                return true;
            }
            if self.list_break || marker(line) == Kind::List {
                self.finish(self.line);
            }
            self.list_break = false;
        }
        if self.indented {
            if line.trim().is_empty() || line.starts_with("    ") || line.starts_with('\t') {
                return true;
            }
            self.indented = false;
            self.finish(self.line);
        }
        if self.line == self.tail.start
            && (line.starts_with("    ") || line.starts_with('\t'))
            && !line.trim().is_empty()
        {
            self.indented = true;
            return true;
        }
        false
    }

    fn inspect(&mut self, through_line: &str, end: Option<usize>) {
        let (before, line) = through_line.split_at(self.line);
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
        if self.continuation(before, line, end) {
            return;
        }
        if !line.starts_with("    ")
            && let Some(run) = fence(line)
        {
            if run.0 == b'`' && self.line > self.tail.start && end.is_none() {
                return;
            }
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
        if kind == Kind::List
            && self.tail.kind == Kind::Prose
            && self.line > self.tail.start
            && !interrupts_prose(line)
        {
            return;
        }
        if kind != Kind::Prose && (kind != Kind::List || self.tail.kind != Kind::List) {
            self.finish(self.line);
            self.tail.kind = kind;
            if kind == Kind::List {
                self.list = List::at(line, self.line);
            }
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
                self.inspect(&source[..at], Some(at + 1));
                self.line = at + 1;
            }
            self.inspect(source, None);
            self.seen = source.len();
        }
        self.tail
    }
}

struct Heading {
    size: f32,
    pitch: f32,
    tracking: f32,
    above: f32,
}

impl Heading {
    fn new(level: usize) -> Self {
        let (size, pitch, tracking, above) = match level {
            1 => (27.0, 1.25, -0.02, 1.1),
            2 => (20.0, 1.35, -0.012, 1.6),
            3 => (17.0, 1.35, -0.012, 1.4),
            _ => (15.0, 1.35, -0.012, 1.4),
        };
        Self {
            size,
            pitch,
            tracking,
            above,
        }
    }

    fn margin(source: &str, start: usize) -> f32 {
        let Some(body) = source.get(start..) else {
            return 0.0;
        };
        let first = body
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default();
        let Kind::Heading(level) = marker(first) else {
            return 0.0;
        };
        let before = source[..start].trim_end();
        if before.is_empty() {
            return 0.0;
        }
        let prior = before.rsplit('\n').next().unwrap_or_default();
        let heading = Self::new(level);
        let above = if matches!(marker(prior), Kind::Heading(_)) {
            0.6
        } else {
            heading.above
        };
        (heading.size * above - 15.0 * 0.75).max(0.0)
    }
}

fn list_update(
    cursor: &Cell<usize>,
    prior: Option<usize>,
    body: &str,
    step: Option<Step>,
) -> TextUpdate {
    let prior = prior.filter(|_| body.is_char_boundary(cursor.get()));
    let start = prior.map_or(0, |_| cursor.get());
    let mut at = start;
    let mut suffix = String::new();
    for line in body[start..].split_inclusive('\n') {
        if at == 0
            && let Some(mark) = List::at(line, 0)
            && let Some((_, rest)) = line.trim_start_matches(' ').split_once([' ', '\t'])
        {
            match step.unwrap_or(mark.step).number {
                Some(n) => write!(suffix, "{n}. ").expect("writing to a string"),
                None => suffix.push_str("• "),
            }
            suffix.push_str(rest);
            at += line.len();
            continue;
        }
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
            Kind::List if !body.is_empty() => list_update(cursor, prior, body, self.step),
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
        .native_id(format!(
            "nsh:append:{epoch}:{}:{}:{}:{}",
            thread.0, live.run.0, live.part, self.start
        ))
        .select_text()
        .text_color(|| theme().foreground)
        .child(caret());
        let words = if self.kind == Kind::Code {
            words.w_full()
        } else {
            answer::reading_width(words)
        };
        match self.kind {
            Kind::Code => words
                .font_family(|| {
                    theme()
                        .font_mono
                        .clone()
                        .unwrap_or_else(|| "monospace".into())
                })
                .text_size(|| px(length(Size::TextCode, 13.0)))
                .line_height(|| px(length(Size::LeadingCode, 20.0)))
                .bg(|| theme().card),
            Kind::List => words
                .ps(px(10.0))
                .mt(move || {
                    px(if self.step.is_some() {
                        answer::item_margin()
                    } else {
                        0.0
                    })
                })
                .text_size(|| px(length(Size::TextBody, 14.0)))
                .line_height(|| px(length(Size::LeadingBody, 20.0))),
            Kind::Heading(level) => {
                let h = Heading::new(level);
                let margin = live.with_part(|s| Heading::margin(s, self.start));
                words
                    .mt(px(margin))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(h.size))
                    .line_height(px(h.size * h.pitch))
                    .letter_spacing(px(h.size * h.tracking))
            }
            Kind::Prose => words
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
        live.with_part(|source| {
            scan.with(|scan| {
                let block = scan.update(source, held);
                scan.sibling.unwrap_or(block)
            })
        })
    });
    let end = computed(move || tail.get().start);
    let closed = stored((Vec::<answer::Batch>::new(), None));
    let batches = computed(move || {
        let end = end.get();
        let next = tail.get_untracked().step;
        closed.with(|(ranges, step)| {
            let start = ranges.last().map_or(0, |batch| batch.range.end);
            if end < start {
                ranges.clear();
            } else if live
                .with_part(|source| source.get(start..end).is_some_and(|s| !s.trim().is_empty()))
            {
                ranges.push(answer::Batch {
                    range: start..end,
                    step: *step,
                    loose_end: next.is_some_and(|step| step.loose),
                });
            }
            *step = next;
            ranges.clone()
        })
    });
    let visible = computed(move || batches.with(|ranges| !ranges.is_empty()));
    let name = computed(move || SharedString::from(name()));
    view()
        .element_ref(&target)
        .accessible(true)
        .role(AccessibilityRole::Text)
        .label(move || name.get())
        .on_focus(move |(): &()| focus.update(|n| *n = n.wrapping_add(1)))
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
        })
        .gap(|| px(length(Size::LeadingBody, 20.0)))
        .child(when(
            move || visible.get(),
            move || {
                answer::prefix(
                    batches,
                    move |range| {
                        live.with_part(|source| {
                            let top = Heading::margin(source, range.start);
                            (
                                SharedString::from(
                                    source.get(range).unwrap_or_default().to_owned(),
                                ),
                                top,
                            )
                        })
                    },
                    live.c.strings.get(),
                )
            },
        ))
        .child(dynamic(move || {
            tail.get()
                .text(live)
                .accessibility_elements_hidden(true)
                .label(move || name.get())
                .on_focus(move |(): &()| focus.update(|n| *n = n.wrapping_add(1)))
        }))
        .into_element()
}
