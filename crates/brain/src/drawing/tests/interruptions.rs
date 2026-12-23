//! Which drawings are left after every interruption of a redraw that replaces an old one. The store
//! double keeps a deleted thread's scenes, so a restart after a delete isn't read here.

use super::*;
use crate::drawing::RedrawPolicy;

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
    RunFails,
    StoreFails,
    StepRefused,
    SceneRefused,
    Cleared,
    Deleted,
    BrainLost,
    Replaced,
    LateStop,
}

/// Which redraw: a cloud model's or Claude Code's with a free place on the stage, one with every
/// place taken, or one from a model on this computer, which replaces the old drawing as it is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Roomy,
    Full,
    Local,
}

/// Until a redraw has shown, nothing but the user's own clear or delete leaves the person with no
/// drawing, now or after a restart.
#[test]
#[expect(clippy::too_many_lines, reason = "each cell is one path, start to end")]
fn an_interrupted_redraw_never_leaves_no_drawing() {
    use Happens as H;
    let (mut wrong, mut cells) = (Vec::new(), 0);
    for (way, moment) in [Way::Roomy, Way::Full, Way::Local]
        .into_iter()
        .flat_map(|way| {
            [Moment::Asked, Moment::Saving, Moment::Saved, Moment::Shown]
                .map(|moment| (way, moment))
        })
    {
        for event in [
            H::Stop,
            H::RunFails,
            H::StoreFails,
            H::StepRefused,
            H::SceneRefused,
            H::Cleared,
            H::Deleted,
            H::BrainLost,
            H::Replaced,
            H::LateStop,
        ] {
            // Only a cloud model's or Claude Code's redraw with a free place keeps the old drawing until the new one shows.
            if way != Way::Roomy
                && matches!(moment, Moment::Saving | Moment::Saved)
                && matches!(
                    event,
                    H::Stop | H::StepRefused | H::SceneRefused | H::LateStop
                )
            {
                continue;
            }
            let mut drawing = Drawing::default();
            let mut store = Store {
                unprepared: true,
                ..Store::default()
            };
            store.run(
                &mut drawing,
                call(1, "old", args("old", &[text("old", "old")])),
            );
            store.run(
                &mut drawing,
                Input::StepReady {
                    run: RunId(1),
                    scene: SceneId(1),
                    index: 0,
                },
            );
            store.run(
                &mut drawing,
                Input::StepShown {
                    run: RunId(1),
                    scene: SceneId(1),
                    index: 0,
                },
            );
            let mut new = SceneId(2);
            if way == Way::Full {
                for name in ["x", "y", "z"] {
                    let mut other = call(1, name, args(name, &[text(name, name)]));
                    if let Input::Call { thread, .. } = &mut other {
                        *thread = ThreadId(8);
                    }
                    store.run(&mut drawing, other);
                    for input in [
                        Input::StepReady {
                            run: RunId(1),
                            scene: new,
                            index: 0,
                        },
                        Input::StepShown {
                            run: RunId(1),
                            scene: new,
                            index: 0,
                        },
                    ] {
                        store.run(&mut drawing, input);
                    }
                    new.0 += 1;
                }
            }
            store.run(&mut drawing, closed(1));
            let mut all = Vec::new();
            let mut open = drawing
                .handle_with(
                    Input::CheckedCall {
                        thread: THREAD,
                        run: RunId(2),
                        call: CallId::new("new").expect("id"),
                        records: crate::dispatch::validate_draw(&replacement_args(
                            "new",
                            &[text("new", "new")],
                        ))
                        .expect("preflight")
                        .records,
                    },
                    if way == Way::Local {
                        RedrawPolicy::Legacy
                    } else {
                        RedrawPolicy::AfterPaint
                    },
                )
                .expect("lookup");
            if moment >= Moment::Saving {
                let answer = store.answer(&sent(&open).expect("lookup").1);
                open = reply(&mut drawing, &open, Ok(answer));
                open = settle_prepared(&mut drawing, open);
            }
            if moment >= Moment::Saved {
                let answer = store.answer(&sent(&open).expect("write").1);
                let out = reply(&mut drawing, &open, Ok(answer));
                all.extend(trace(&out));
                store.settle(&mut drawing, out);
            }
            if moment >= Moment::Shown {
                store.run(
                    &mut drawing,
                    Input::StepReady {
                        run: RunId(2),
                        scene: new,
                        index: 0,
                    },
                );
                store.run(
                    &mut drawing,
                    Input::StepShown {
                        run: RunId(2),
                        scene: new,
                        index: 0,
                    },
                );
            }
            let saved = moment >= Moment::Saved;
            let interrupted = || Input::CallFinished {
                thread: THREAD,
                run: RunId(2),
                call: CallId::new("new").expect("id"),
                error: Some(CallError::Interrupted),
            };
            let drop_run = || Input::RunClosed {
                run: RunId(2),
                loss: Loss::Drop,
            };
            let shown = u32::from(moment == Moment::Shown);
            let cuts = |drawing: &Drawing| {
                let cuts = drawing
                    .scenes
                    .iter()
                    .filter(|held| held.scene == SceneId(1) || held.scene == new)
                    .map(|held| {
                        let old = held.scene == SceneId(1);
                        let name = if old { "old" } else { "new" };
                        let live = old || shown == 1;
                        SceneCut {
                            scene: held.scene,
                            cut: cut(
                                u32::from(live),
                                if live {
                                    vec![held.state.handle(&wire(name)).expect("live")]
                                } else {
                                    vec![]
                                },
                            ),
                        }
                    })
                    .collect();
                Input::StopScenes {
                    run: RunId(2),
                    cuts: SceneCuts::new(cuts).expect("few"),
                }
            };
            let inputs = match event {
                H::Stop => vec![interrupted(), cuts(&drawing), drop_run()],
                H::RunFails => vec![interrupted(), closed(2)],
                H::StoreFails if !saved => vec![],
                H::StepRefused if saved => vec![
                    Input::StepFailed {
                        run: RunId(2),
                        scene: new,
                        index: 0,
                        reason: SceneFailure::Timeout,
                        cut: cut(0, vec![]),
                    },
                    closed(2),
                ],
                H::SceneRefused if saved => {
                    vec![Input::SceneFailed { scene: new }, closed(2)]
                }
                H::Cleared => vec![
                    Input::Clear {
                        scenes: vec![SceneId(1), new],
                    },
                    drop_run(),
                ],
                H::Deleted => vec![Input::ThreadDeleted { thread: THREAD }, drop_run()],
                H::BrainLost => vec![],
                H::Replaced => vec![interrupted(), drop_run()],
                H::LateStop if saved => vec![closed(2), cuts(&drawing)],
                _ => continue,
            };
            let failed = event == H::StoreFails;
            for input in inputs {
                match drawing.handle(input) {
                    Ok(out) => {
                        all.extend(trace(&out));
                        let out = store.settle(&mut drawing, out);
                        all.extend(trace(&out));
                    }
                    Err(stale) => all.push(format!("{stale:?}")),
                }
            }
            if !saved && event != H::BrainLost {
                let answer = if failed {
                    Err(())
                } else {
                    Ok(store.answer(&sent(&open).expect("pending").1))
                };
                match drawing.handle(Input::Written {
                    serial: serial(&open),
                    reply: answer,
                }) {
                    Ok(out) => {
                        let out = store.settle(&mut drawing, out);
                        all.extend(trace(&out));
                    }
                    Err(stale) => all.push(format!("{stale:?}")),
                }
            }
            let live: Vec<_> = drawing
                .scenes
                .iter()
                .filter(|held| held.scene == SceneId(1) || held.scene == new)
                .map(|held| {
                    (
                        held.scene.0,
                        held.state.handle(&wire("old")).is_some()
                            || held.state.handle(&wire("new")).is_some(),
                    )
                })
                .collect();
            let (recovered, _) = Drawing::recover(store.visible());
            let kept: Vec<_> = recovered
                .scenes
                .iter()
                .filter(|held| held.scene == SceneId(1) || held.scene == new)
                .map(|held| {
                    (
                        held.scene.0,
                        held.state.handle(&wire("old")).is_some()
                            || held.state.handle(&wire("new")).is_some(),
                    )
                })
                .collect();
            cells += 1;
            let taken = matches!(event, H::Cleared | H::Deleted);
            if taken && !live.is_empty() {
                wrong.push(format!("CAME BACK: {way:?} | {moment:?} | {event:?}"));
            }
            if !taken && moment < Moment::Shown && (live.is_empty() || kept.is_empty()) {
                wrong.push(format!(
                    "BOTH LOST: {way:?} | {moment:?} | {event:?} | {}",
                    all.join("; ")
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {cells} cells\n{}",
        wrong.len(),
        wrong.join("\n")
    );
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
