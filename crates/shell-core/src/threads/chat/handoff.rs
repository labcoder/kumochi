use super::{Answer, AnswerHandoff, Row, RowKey, Shown, Tail, Threads, WorkRow, answers, is_mine};
use crate::runs::turn::Entry;
use kumochi_protocol::message::{PageEvent, PageEventKind, RunId};
use std::iter::Peekable;

type RowPair = (RowKey, RowKey);

pub(super) fn handoff(
    threads: &Threads,
    run: RunId,
    shown: Option<&Shown>,
    old: &[(RowKey, Row)],
    new: &[(RowKey, Row)],
) -> Option<AnswerHandoff> {
    let belongs = |(key, _): &(RowKey, Row)| matches!(*key, RowKey::Answer(id) | RowKey::AnswerAfter(id, _) | RowKey::Work(id, _) if id == run);
    let live = old.iter().filter(|row| belongs(row)).rev().copied();
    if threads.chat_tail() != Tail::Newest
        || live.clone().next().is_none()
        || new.iter().any(belongs)
    {
        return None;
    }
    let shown = shown.filter(|shown| shown.run == run);
    if shown.is_some_and(|shown| shown.thread.is_some() && shown.thread != threads.open) {
        return None;
    }
    let text = || {
        threads
            .events
            .iter()
            .rev()
            .filter(move |event| answers(event, run))
    };
    let full = shown.filter(|shown| covers(text(), shown));
    let partial = shown.filter(|shown| {
        full.is_none()
            && (shown.cut || shown.pacing.revealed() < shown.turn.reply() || text().any(|e| e.cut))
    });
    let fallback = if let Some(shown) = partial {
        prefix_rows(threads, shown, live.clone().rev(), new)
    } else if full.is_none()
        || live.clone().any(|(key, _)| {
            work_entries(shown, key).is_some_and(|entries| !entries.iter().any(is_call))
        })
    {
        aligned_rows(threads, run, shown, live.clone(), new).unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut ranges = text()
        .rev()
        .scan(full.map_or(0, |shown| shown.turn.reply()), |end, event| {
            let start = end.checked_sub(event.text.len())?;
            let range = start..*end;
            *end = start;
            Some((range, RowKey::Event(event.id)))
        })
        .peekable();
    let mut keys: Vec<RowPair> = Vec::new();
    let mut conflicts = Vec::new();
    for (key, _) in live {
        let fallback_for = || {
            fallback
                .iter()
                .find_map(|&(live, stored)| (live == key).then_some(stored))
        };
        let target = match key {
            RowKey::Work(..) => work_entries(shown, key)
                .filter(|entries| entries.iter().any(is_call))
                .map_or_else(fallback_for, |entries| {
                    let mut candidates = new.iter().filter_map(|&(key, row)| match row {
                        Row::Work(work)
                            if work.run == run && same_calls(threads, work, entries) =>
                        {
                            Some(key)
                        }
                        _ => None,
                    });
                    let candidate = candidates.next()?;
                    candidates.next().is_none().then_some(candidate)
                }),
            _ => match full {
                None => fallback_for(),
                Some(shown) => visible_end(shown, key).and_then(|end| {
                    while ranges.peek().is_some_and(|(range, _)| end <= range.start) {
                        ranges.next();
                    }
                    let (range, key) = ranges.peek()?;
                    (end <= range.end).then_some(*key)
                }),
            },
        };
        if let Some(target) = target
            && !conflicts.contains(&target)
        {
            if let Some(previous) = keys.iter().position(|&(_, stored)| stored == target) {
                keys.remove(previous);
                conflicts.push(target);
            } else {
                keys.push((key, target));
            }
        }
    }
    (!keys.is_empty()).then(|| AnswerHandoff {
        run,
        keys: keys.into(),
    })
}

fn covers<'a>(text: impl Iterator<Item = &'a PageEvent>, shown: &Shown) -> bool {
    let kept = shown.text.as_bytes();
    let mut at = 0_usize;
    for event in text {
        let Some(end) = at.checked_add(event.text.len()) else {
            return false;
        };
        let n = kept.len().saturating_sub(at).min(event.text.len());
        if event.cut || n != 0 && kept[at..at + n] != event.text.as_bytes()[..n] {
            return false;
        }
        at = end;
    }
    at == shown.turn.reply() && kept.len() <= at
}

fn part(key: RowKey) -> Option<usize> {
    match key {
        RowKey::Answer(_) => Some(0),
        RowKey::AnswerAfter(_, n) => usize::try_from(n).ok()?.checked_add(1),
        _ => None,
    }
}

fn visible_end(shown: &Shown, key: RowKey) -> Option<usize> {
    let part = part(key)?;
    let visible = shown.part(part).0;
    (!visible.is_empty()).then(|| shown.turn.part(part).start + visible.len())
}

fn work_entries(shown: Option<&Shown>, key: RowKey) -> Option<&[Entry]> {
    let RowKey::Work(_, n) = key else {
        return None;
    };
    let group = &shown?.turn.groups().get(usize::try_from(n).ok()?)?.1;
    Some(group.entries())
}

fn is_call(entry: &Entry) -> bool {
    matches!(entry, Entry::Call { .. })
}

fn same_calls(threads: &Threads, work: WorkRow, entries: &[Entry]) -> bool {
    let Some((first, last)) = work.events else {
        return false;
    };
    let stored = threads.events.iter().rev().filter_map(|event| {
        if event.run == Some(work.run)
            && (first..=last).contains(&event.id)
            && let PageEventKind::ToolCall { call, tool, .. } = event.kind
        {
            Some((call, tool))
        } else {
            None
        }
    });
    let live = entries.iter().filter_map(|entry| match *entry {
        Entry::Call { call, tool, .. } => Some((call, tool)),
        Entry::Note(_) => None,
    });
    live.clone().eq(stored.clone())
        || (live.clone().count() == stored.clone().count()
            && live
                .clone()
                .all(|id| stored.clone().filter(|&other| other == id).count() == 1)
            && stored
                .clone()
                .all(|id| live.clone().filter(|&other| other == id).count() == 1))
}

fn stored_rows<'a>(
    threads: &'a Threads,
    run: RunId,
    new: &'a [(RowKey, Row)],
) -> impl DoubleEndedIterator<Item = (RowKey, Row)> + 'a {
    new.iter()
        .copied()
        .filter(move |(key, row)| match (key, row) {
            (RowKey::Event(id), Row::Kumo(_)) => threads
                .events
                .iter()
                .any(|event| event.id == *id && answers(event, run)),
            (_, Row::Work(work)) => work.run == run,
            _ => false,
        })
}

fn has_origin(threads: &Threads, run: RunId) -> bool {
    threads.before.is_none()
        || threads
            .events
            .iter()
            .any(|event| event.run == Some(run) && is_mine(&event.kind))
}

fn prefix_rows(
    threads: &Threads,
    shown: &Shown,
    live: impl Iterator<Item = (RowKey, Row)>,
    new: &[(RowKey, Row)],
) -> Vec<RowPair> {
    let mut keys = Vec::new();
    if !has_origin(threads, shown.run) {
        return keys;
    }
    let mut live = live.peekable();
    let mut stored = stored_rows(threads, shown.run, new).peekable();
    let mut text = threads
        .events
        .iter()
        .rev()
        .filter(|event| answers(event, shown.run));
    let fence = |key, row| {
        matches!((key, row), (RowKey::Work(..), Row::Work(work))
            if work_entries(Some(shown), key)
                .is_some_and(|entries| entries.iter().any(is_call) && same_calls(threads, work, entries)))
    };
    let mut covered = 0;
    while let Some((key, _)) = live.next() {
        if let RowKey::Work(_, n) = key {
            if usize::try_from(n)
                .ok()
                .and_then(|n| shown.turn.groups().get(n))
                .is_none_or(|(at, _)| *at != covered)
                || !stored.next().is_some_and(|(_, row)| fence(key, row))
            {
                break;
            }
            continue;
        }
        let Some(part) = part(key) else { break };
        let span = shown.turn.part(part);
        let visible = shown.part(part).0.as_bytes();
        if span.start != covered || visible.is_empty() {
            break;
        }
        let part_len = span.len();
        let complete = visible.len() == part_len;
        let Some(target) = prefix_slot(&mut stored, &mut text, visible, part_len) else {
            break;
        };
        if complete
            && !match (live.peek(), stored.peek()) {
                (Some(&(key, _)), Some(&(_, row))) => fence(key, row),
                (None, None) => true,
                _ => false,
            }
        {
            break;
        }
        keys.push((key, target));
        if !complete {
            break;
        }
        covered = span.end;
    }
    keys
}

fn prefix_slot<'a>(
    stored: &mut Peekable<impl Iterator<Item = (RowKey, Row)>>,
    text: &mut impl Iterator<Item = &'a PageEvent>,
    mut visible: &[u8],
    part_len: usize,
) -> Option<RowKey> {
    let complete = visible.len() == part_len;
    let mut first = true;
    loop {
        let (key @ RowKey::Event(id), Row::Kumo(_)) = stored.next()? else {
            return None;
        };
        let event = text.next().filter(|event| event.id == id)?;
        let bytes = event.text.as_bytes();
        let count = visible.len().min(bytes.len());
        if visible[..count] != bytes[..count] {
            return None;
        }
        visible = &visible[count..];
        if visible.is_empty() {
            let next_text = matches!(stored.peek(), Some((_, Row::Kumo(_))));
            return (if complete {
                !event.cut && count == bytes.len() && !next_text
            } else {
                first && !next_text
            })
            .then_some(key);
        }
        if event.cut {
            return None;
        }
        first = false;
    }
}

fn aligned_rows(
    threads: &Threads,
    run: RunId,
    shown: Option<&Shown>,
    live: impl Iterator<Item = (RowKey, Row)>,
    new: &[(RowKey, Row)],
) -> Option<Vec<RowPair>> {
    if shown.is_some_and(|s| s.cut || s.pacing.revealed() < s.turn.reply())
        || threads.events.iter().any(|e| answers(e, run) && e.cut)
    {
        return None;
    }
    let mut stored = stored_rows(threads, run, new).rev().peekable();
    let mut keys = Vec::new();
    let mut lone = false;
    for (key, row) in live {
        if matches!(row, Row::Kumo(Answer::Stopped | Answer::BrokeOff))
            && shown.is_some_and(|shown| visible_end(shown, key).is_none())
        {
            continue;
        }
        let (saved, stored_row) = stored.next()?;
        match (row, stored_row) {
            (Row::Kumo(_), Row::Kumo(_)) => {
                lone =
                    keys.is_empty() && matches!(key, RowKey::Answer(_)) && stored.peek().is_none();
                while matches!(stored.peek(), Some((_, Row::Kumo(_)))) {
                    stored.next();
                }
            }
            (Row::Work(_), Row::Work(work)) if work.tally.calls != 0 || work.tally.notes != 0 => {
                if work_entries(shown, key)
                    .is_some_and(|entries| !same_calls(threads, work, entries))
                {
                    return None;
                }
            }
            _ => return None,
        }
        keys.push((key, saved));
    }
    (stored.next().is_none() && (has_origin(threads, run) || lone && keys.len() == 1))
        .then_some(keys)
}
