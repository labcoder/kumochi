//! Screen scenes: the gates a screen `begin` meets, its stamp, and the forms it is stored in.
//! A screen scene's boxes stay in memory; neither stored form holds one.

use kumochi_protocol::message::{RunId, SceneId};
use kumochi_scene::record::Surface;
use kumochi_scene::screen::{ScreenSeen, admit, drop_authored_style, stamp, without_boxes};
use kumochi_scene::{Begin, DrawRecord, Record, Tokenizer, parse_draw_input};

use super::{CallError, Drawing, Output, Pend, Pending, Wait};
use crate::context::{ConnectionTag, Geometry, NoCanvas, PictureRecipient};
use crate::engines::{DRAW, Opaque};

/// Whether `draw` may mark the user's screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreenMarks {
    Off,
    On,
}

/// The coordinator's screen-annotation policy, read once at startup.
pub(crate) const SCREEN_MARKS: ScreenMarks = ScreenMarks::On;

impl Drawing {
    /// What a screen scene of `run` may be drawn on, from the run's picture and route. A run
    /// that was never told parses its records without the screen surface.
    /// A skip's `Changed` stays for the rest of the run: a later announcement of the same
    /// picture never reopens it, and only another withdrawal replaces it.
    pub(crate) fn canvas(
        &mut self,
        run: RunId,
        canvas: Result<Geometry, NoCanvas>,
        recipient: Option<&PictureRecipient>,
    ) {
        if run <= self.closed {
            return;
        }
        let ledger = self.ledger(run);
        if canvas.is_err() || ledger.canvas != Some(Err(NoCanvas::Changed)) {
            ledger.canvas = Some(canvas);
            if canvas.is_ok()
                && let Some(recipient) = recipient
            {
                ledger.keep_for(recipient);
            }
        }
    }

    /// `run`'s requests carried protected material for `recipient`, so every scene it draws, on
    /// any surface, is that recipient's. The first recipient (or a subsequent revocation to
    /// `Unknown`) stays for the rest of the run.
    pub(crate) fn author(&mut self, run: RunId, recipient: Option<&PictureRecipient>) {
        if run > self.closed
            && let Some(recipient) = recipient
        {
            self.ledger(run).keep_for(recipient);
        }
    }

    /// `run` is answered by the local server `tag` names, so what it draws is that server's alone.
    pub(crate) fn local_author(&mut self, run: RunId, tag: ConnectionTag) {
        if run > self.closed {
            let ledger = self.ledger(run);
            if ledger.author == super::Author::Public {
                ledger.author = super::Author::Local(tag);
            }
        }
    }

    /// A call's screen `begin`, stamped with its run's picture size and display before a lookup
    /// or a continuation compares it. Refused with a fixed reason when the run sent no picture of
    /// a display that can be marked.
    pub(super) fn stamped(&mut self, at: usize, mut begin: Begin) -> Result<Begin, CallError> {
        let run = self.calls[at].run;
        let canvas = self
            .runs
            .iter()
            .find(|ledger| ledger.run == run)
            .and_then(|ledger| ledger.canvas);
        let geometry = match canvas {
            Some(Ok(geometry)) => geometry,
            Some(Err(NoCanvas::OtherDisplay)) => return Err(CallError::OtherDisplay),
            Some(Err(NoCanvas::Off)) => return Err(CallError::ScreenOff),
            Some(Err(NoCanvas::Changed)) => return Err(CallError::ScreenChanged),
            Some(Err(NoCanvas::NoPicture)) | None => return Err(CallError::NoScreenPicture),
        };
        self.calls[at].picture = Some(geometry.picture);
        stamp(&mut begin, geometry.picture, geometry.display).map_err(CallError::Step)?;
        Ok(begin)
    }

    /// Downgrades every private scene, in-flight private step write, and active protected run
    /// ledger to an authorship no model reads, keeping overlays visible locally and preserving `protected`
    /// storage markers while preventing any of them from reaching a model again.
    pub(crate) fn revoke_private(&mut self) {
        for held in &mut self.scenes {
            if !held.gone && matches!(held.author, super::Author::Private(_)) {
                held.author = held.author.revoked();
            }
        }
        if let Some(Pending {
            wait: Wait::Step(write) | Wait::Prepare { step: write, .. },
            ..
        }) = &mut self.pending
            && matches!(write.author, super::Author::Private(_))
        {
            write.author = write.author.revoked();
        }
        for ledger in &mut self.runs {
            if matches!(ledger.author, super::Author::Private(_)) {
                ledger.author = ledger.author.revoked();
            }
        }
    }

    /// Resets a provisional authorship stamp for a round-1 run whose send was proven unsent
    /// before any draw call or write occurred, so a clean screen-free retry draws as public.
    pub(crate) fn reset_unsent_author(&mut self, run: RunId) {
        if run <= self.closed
            || self.calls.iter().any(|call| call.run == run)
            || self
                .scenes
                .iter()
                .any(|held| held.committers.contains(&Some(run)))
            || matches!(
                &self.pending,
                Some(Pending {
                    wait: Wait::Lookup { run: owner, .. },
                    ..
                }) if *owner == run
            )
            || matches!(
                &self.pending,
                Some(Pending {
                    wait: Wait::Step(write) | Wait::Prepare { step: write, .. },
                    ..
                }) if write.run == run
            )
        {
            return;
        }
        if let Some(ledger) = self
            .runs
            .iter_mut()
            .find(|ledger| ledger.run == run && ledger.untouched())
        {
            ledger.author = super::Author::Public;
        }
    }

    /// Sharing the screen was turned off: every screen scene leaves, every remaining private
    /// overlay drops out of outbound digests while staying visible locally, every call drawing a
    /// screen scene ends as `ScreenOff`, and a later screen `begin` is refused the same way. A
    /// step of theirs still being laid out or written settles without reaching the shell.
    pub(super) fn screen_off(&mut self, out: &mut Output) {
        for ledger in &mut self.runs {
            if ledger.canvas.is_some() {
                ledger.canvas = Some(Err(NoCanvas::Off));
            }
        }
        let calls: Vec<_> = self
            .calls
            .iter()
            .filter(|call| !call.done && call.picture.is_some())
            .map(|call| (call.run, call.id.clone()))
            .collect();
        if let Some(Pending {
            wait: Wait::Step(write),
            ..
        }) = &mut self.pending
            && matches!(write.scene, Pend::New { .. })
            && calls
                .iter()
                .any(|(run, call)| write.run == *run && write.call == *call)
        {
            write.clear_requested = true;
        }
        for (run, call) in calls {
            self.end_early(run, &call, CallError::ScreenOff, out);
        }
        let screens: Vec<SceneId> = self
            .scenes
            .iter()
            .filter(|held| !held.gone && held.state.header().surface == Surface::Screen)
            .map(|held| held.scene)
            .collect();
        self.clear_scenes(&screens, out);
        self.revoke_private();
    }

    /// The shell skipped screen scene `scene` because the screen may have changed since its
    /// picture: its open calls end as `ScreenChanged` the way `screen_off` ends them, after a
    /// step still being written settles, it leaves, and the runs that drew it or were drawing in
    /// it can't begin another screen scene, which the shell would skip too. Any other scene is
    /// left alone.
    pub(super) fn scene_skipped(&mut self, scene: SceneId, out: &mut Output) {
        let Some(at) = self
            .live(scene)
            .filter(|&at| self.scenes[at].state.header().surface == Surface::Screen)
        else {
            return;
        };
        let calls: Vec<_> = self
            .open_in(scene)
            .into_iter()
            .map(|at| (self.calls[at].run, self.calls[at].id.clone()))
            .collect();
        let runs: Vec<RunId> = self.scenes[at]
            .committers
            .iter()
            .flatten()
            .copied()
            .chain(calls.iter().map(|(run, _)| *run))
            .collect();
        for ledger in &mut self.runs {
            if runs.contains(&ledger.run) && matches!(ledger.canvas, Some(Ok(_))) {
                ledger.canvas = Some(Err(NoCanvas::Changed));
            }
        }
        self.latch_refused(at, 0, None);
        self.replacement_failed(scene, out);
        for (run, call) in calls {
            self.end_early(run, &call, CallError::ScreenChanged, out);
        }
        self.clear_scenes(&[scene], out);
    }
}

/// A round's native item as a run that took up a screen hold's picture stores it: a `draw` call,
/// a Responses `function_call` or a Chat Completions `function` call, naming the screen surface
/// keeps its records with every box target replaced when it is one screen scene the surface
/// admits, and none otherwise; one whose arguments don't read or parse whole keeps none. Any other
/// item is stored as it came.
pub(crate) fn stored_item(item: Opaque) -> Opaque {
    store_draw_item(item, DrawDialect::Full)
}

pub(crate) fn stored_small_item(item: Opaque) -> Opaque {
    store_draw_item(item, DrawDialect::Small)
}

#[derive(Clone, Copy)]
enum DrawDialect {
    Full,
    Small,
}

fn store_draw_item(item: Opaque, dialect: DrawDialect) -> Opaque {
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(item.bytes()) else {
        return item;
    };
    let call = match value["type"].as_str() {
        Some("function_call") => "",
        Some("function") => "/function",
        _ => return item,
    };
    let arguments = format!("{call}/arguments");
    let name = value.pointer(&format!("{call}/name"));
    if name.and_then(serde_json::Value::as_str) != Some(DRAW) {
        return item;
    }
    let written = value
        .pointer(&arguments)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .as_bytes();
    if matches!(dialect, DrawDialect::Small) {
        if super::small::screen_safe(written) {
            return item;
        }
        return with_arguments(&mut value, &arguments, "{}".to_owned()).unwrap_or(item);
    }
    let Some(records) = kept(written) else {
        return item;
    };
    // shortcut: the last fallback keeps the item as it came, which holds no box only because the
    // Responses parser and the chat mapper each serialise an item before `Opaque::new`, whose only
    // refusal is length, so emptying its arguments shrinks it; recheck for another producer.
    with_arguments(
        &mut value,
        &arguments,
        serde_json::json!({ "records": records }).to_string(),
    )
    .or_else(|| with_arguments(&mut value, &arguments, r#"{"records":[]}"#.to_owned()))
    .unwrap_or(item)
}

fn with_arguments(value: &mut serde_json::Value, arguments: &str, args: String) -> Option<Opaque> {
    *value.pointer_mut(arguments)? = args.into();
    Opaque::new(serde_json::to_vec(value).ok()?).ok()
}

/// The records a `draw` call's arguments are stored with; `None` when the envelope reads whole,
/// every record parses as the reducer parses it with the screen surface offered, the first is a
/// `begin`, and none names the screen. Arguments that don't read or parse whole keep nothing, text
/// after the records array included, and so does any other envelope that isn't a screen `begin`,
/// steps the screen surface admits for new model output and an optional `end` last; those steps lose
/// their boxes and the style and label places Kumochi chooses.
fn kept(args: &[u8]) -> Option<Vec<serde_json::Value>> {
    let mut tokenizer = Tokenizer::new();
    let mut input = args;
    let mut records = Vec::new();
    loop {
        let next = tokenizer
            .next(&mut input)
            .map(|record| record.map(|record| parse_draw_input(record.bytes, record.index)));
        match next {
            Ok(Some(Ok(record))) => records.push(record),
            Ok(None) if tokenizer.finish().is_ok() => break,
            _ => return Some(Vec::new()),
        }
    }
    let screen = |record: &DrawRecord| matches!(&record.record, Record::Begin(begin) if begin.surface == Surface::Screen);
    if matches!(
        records.first().map(|input| &input.record),
        Some(Record::Begin(_))
    ) && !records.iter().any(screen)
        && records.iter().all(|input| input.target_text.is_empty())
    {
        return None;
    }
    let last = records.len().saturating_sub(1);
    let mut kept = Vec::new();
    for (index, input) in records.iter().enumerate() {
        let record = &input.record;
        let value = match record {
            Record::Begin(_) if index == 0 && screen(input) => serde_json::to_value(record),
            Record::Step(step) if index > 0 => {
                let mut step = step.clone();
                drop_authored_style(&mut step);
                if admit(&step, [f32::INFINITY; 2], ScreenSeen::default()).is_err() {
                    return Some(Vec::new());
                }
                serde_json::to_value(Record::Step(without_boxes(&step)))
            }
            Record::End(_) if index > 0 && index == last => serde_json::to_value(record),
            _ => return Some(Vec::new()),
        };
        let Ok(mut value) = value else {
            return Some(Vec::new());
        };
        if input.step_position.is_some()
            && let Some(step) = value["step"].as_object_mut()
        {
            step.remove("id");
        }
        for &slot in input.omitted_ids() {
            if let Some(op) = value["step"]["put"][slot].as_object_mut() {
                for object in op.values_mut().filter_map(|object| object.as_object_mut()) {
                    object.remove("id");
                }
            }
        }
        kept.push(value);
    }
    Some(kept)
}
