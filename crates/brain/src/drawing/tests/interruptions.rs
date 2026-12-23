//! Which drawings are left after every interruption of a redraw that replaces an old one.

use super::*;
use crate::drawing::RedrawPolicy;

const OLD: SceneId = SceneId(1);
const NEW: SceneId = SceneId(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Moment {
    Asked,
    Saving,
    Saved,
    Shown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Happens {
    Stop,
    LateStop,
    RunFails,
    StoreFails,
    StepFails,
    SceneFails,
    BrainLost,
    Cleared,
    Deleted,
}

fn show(store: &mut Store, drawing: &mut Drawing, run: u64, scene: SceneId) {
    let (run, index) = (RunId(run), 0);
    store.run(drawing, Input::StepReady { run, scene, index });
    store.run(drawing, Input::StepShown { run, scene, index });
}

fn settle_prepared(drawing: &mut Drawing, out: Output) -> Output {
    let job = out.effects.iter().find_map(|effect| match effect {
        Effect::PrepareDrawing(job) => Some(job.clone()),
        _ => None,
    });
    match job {
        Some(job) => drawing.handle(job.run()).expect("prepared"),
        None => out,
    }
}

/// Whether the old or the new drawing still has something to show.
fn any(drawing: &Drawing) -> bool {
    drawing.scenes.iter().any(|held| {
        ["old", "new"]
            .iter()
            .any(|name| held.state.handle(&wire(name)).is_some())
    })
}

/// The stop's cuts for the scenes on the stage, each with what it had shown.
fn cuts(drawing: &Drawing, moment: Moment) -> Input {
    let cuts = drawing.scenes.iter().map(|held| {
        let name = if held.scene == OLD { "old" } else { "new" };
        let shown = held.scene == OLD || moment == Moment::Shown;
        let handles = shown.then(|| held.state.handle(&wire(name)).expect("live"));
        SceneCut {
            scene: held.scene,
            cut: cut(u32::from(shown), handles.into_iter().collect()),
        }
    });
    Input::StopScenes {
        run: RunId(2),
        cuts: SceneCuts::new(cuts.collect()).expect("few"),
    }
}

/// What the drawing hears of the event, if it can happen at the moment.
fn inputs(event: Happens, moment: Moment, drawing: &Drawing) -> Option<Vec<Input>> {
    use {Happens::*, Moment::*};
    let interrupted = Input::CallFinished {
        thread: THREAD,
        run: RunId(2),
        call: CallId::new("new").expect("id"),
        error: Some(CallError::Interrupted),
    };
    let dropped = Input::RunClosed {
        run: RunId(2),
        loss: Loss::Drop,
    };
    Some(match event {
        Stop => vec![interrupted, cuts(drawing, moment), dropped],
        LateStop if moment >= Saved => vec![closed(2), cuts(drawing, moment)],
        RunFails => vec![interrupted, closed(2)],
        StoreFails if moment < Saved => vec![],
        StepFails if moment >= Saved => vec![
            Input::StepFailed {
                run: RunId(2),
                scene: NEW,
                index: 0,
                reason: SceneFailure::Timeout,
                cut: cut(0, vec![]),
            },
            closed(2),
        ],
        SceneFails if moment >= Saved => vec![Input::SceneFailed { scene: NEW }, closed(2)],
        BrainLost => vec![],
        Cleared => vec![
            Input::Clear {
                scenes: vec![OLD, NEW],
            },
            dropped,
        ],
        Deleted => vec![Input::ThreadDeleted { thread: THREAD }, dropped],
        _ => return None,
    })
}

/// Until a redraw with a free place has shown, nothing but the user's own clear or delete leaves
/// the person with no drawing, now or after a restart.
#[test]
fn an_interrupted_redraw_never_leaves_no_drawing() {
    use {Happens::*, Moment::*};
    let events = [
        Stop, LateStop, RunFails, StoreFails, StepFails, SceneFails, BrainLost, Cleared, Deleted,
    ];
    let mut wrong = Vec::new();
    for (moment, event) in [Asked, Saving, Saved, Shown]
        .into_iter()
        .flat_map(|moment| events.map(|event| (moment, event)))
    {
        let mut drawing = Drawing::default();
        let mut store = Store {
            unprepared: true,
            ..Store::default()
        };
        let old = call(1, "old", args("old", &[text("old", "old")]));
        store.run(&mut drawing, old);
        show(&mut store, &mut drawing, 1, OLD);
        store.run(&mut drawing, closed(1));
        let args = replacement_args("new", &[text("new", "new")]);
        let redraw = Input::CheckedCall {
            thread: THREAD,
            run: RunId(2),
            call: CallId::new("new").expect("id"),
            records: crate::dispatch::validate_draw(&args)
                .expect("preflight")
                .records,
        };
        let mut open = drawing
            .handle_with(redraw, RedrawPolicy::AfterPaint)
            .expect("lookup");
        if moment >= Saving {
            let answer = store.answer(&sent(&open).expect("lookup").1);
            open = reply(&mut drawing, &open, Ok(answer));
            open = settle_prepared(&mut drawing, open);
        }
        if moment >= Saved {
            let answer = store.answer(&sent(&open).expect("write").1);
            let out = reply(&mut drawing, &open, Ok(answer));
            store.settle(&mut drawing, out);
        }
        if moment >= Shown {
            show(&mut store, &mut drawing, 2, NEW);
        }
        let Some(inputs) = inputs(event, moment, &drawing) else {
            continue;
        };
        for input in inputs {
            if let Ok(out) = drawing.handle(input) {
                store.settle(&mut drawing, out);
            }
        }
        if moment < Saved && event != BrainLost {
            let (serial, write) = sent(&open).expect("pending");
            let reply = (event != StoreFails)
                .then(|| store.answer(&write))
                .ok_or(());
            if let Ok(out) = drawing.handle(Input::Written { serial, reply }) {
                store.settle(&mut drawing, out);
            }
        }
        let restarted = Drawing::recover(store.visible()).0;
        if matches!(event, Cleared | Deleted) {
            if any(&drawing) {
                wrong.push(format!("CAME BACK: {moment:?} | {event:?}"));
            }
        } else if moment < Shown && !(any(&drawing) && any(&restarted)) {
            wrong.push(format!("BOTH LOST: {moment:?} | {event:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
