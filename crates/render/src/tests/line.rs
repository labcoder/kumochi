//! The hold's line: every frame carries it and only a change moves it, a line past the round
//! caps is none, the stage builds it once per change and keeps it through a barrier, its slot
//! is charged once at open, and it draws over every picture.

use kumochi_protocol::{
    geometry::{DisplayRef, PhysicalRect, TrailSample},
    message::GestureId,
};
use kumochi_shell_core::presenter::fixture::{LIVE, rect};
use kumochi_shell_core::voice::line::{CORE, EDGE, PINK, WHITE};
use std::time::Instant;

use super::painter::{presenter_of, shown_host};
use crate::{
    Failure, FrameBuf, HoldLine, Line, Mesh, Painter, Renderer,
    limits::{FRAME_BUFFERS, ROUND_POINTS, ROUND_WIDTH},
    stage::{HOLD_LINE, LineBuf},
};

const POINTS: [[f32; 2]; 3] = [[1.0, 2.0], [5.0, 2.0], [5.0, 6.0]];

fn line() -> Line<'static> {
    Line {
        points: &POINTS,
        width: 4.0,
    }
}

/// What a frame carries of the line: its revision, and its points and width.
type Carried = (u64, Option<(Vec<[f32; 2]>, f32)>);

fn carried(buf: &FrameBuf) -> Carried {
    let line = buf.line();
    let got = line.get().map(|(points, width)| (points.to_vec(), width));
    (line.revision(), got)
}

/// The stage keeps the line's colours and widths as literals, since it names no shell-core;
/// they stay the sampler's and the brain's painter's.
#[test]
fn the_stage_s_line_is_the_sampler_s_colours_and_widths() {
    let rgb = |[red, green, blue]: [u8; 3]| u32::from_be_bytes([0, red, green, blue]);
    assert_eq!(HOLD_LINE, [(rgb(WHITE), 1.0), (rgb(PINK), CORE / EDGE)]);
}

#[test]
fn a_hold_mask_carries_both_radii_and_births_through_a_turn() {
    let mut mesh = Mesh::new();
    mesh.hold_mask(&POINTS, &[0, 500, 1_000], 5.0)
        .expect("a mask for two segments");
    assert_eq!(
        mesh.pieces()
            .iter()
            .map(|p| (p.color.rgb, p.length.to_bits()))
            .collect::<Vec<_>>(),
        [
            (0xff_14_93, 1.5_f32.to_bits()),
            (0xff_ff_ff, 2.5_f32.to_bits())
        ]
    );
    assert_eq!((mesh.vertices().len(), mesh.indices().len()), (32, 72));
    let sample = |i: usize| {
        let v = mesh.vertices()[i];
        (
            [v.at[0], v.at[1], v.along, v.skip, v.reveal].map(f32::to_bits),
            v.piece,
        )
    };
    for (index, values, piece) in [
        (0, [-0.5, 0.5, -1.5, -1.5, 0.0], 0),
        (2, [1.0, 0.5, 0.0, -1.5, 0.0], 0),
        (4, [5.0, 0.5, 0.0, -1.5, 500.0], 0),
        (6, [6.5, 0.5, 1.5, -1.5, 500.0], 0),
        (8, [6.5, 0.5, -1.5, -1.5, 500.0], 0),
        (14, [6.5, 7.5, 1.5, -1.5, 1_000.0], 0),
        (16, [-1.5, -0.5, -2.5, -2.5, 0.0], 1),
    ] {
        assert_eq!(sample(index), (values.map(f32::to_bits), piece));
    }
    assert_eq!(
        mesh.indices().as_chunks::<18>().0,
        [
            [0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5, 4, 5, 6, 6, 5, 7],
            [
                8, 9, 10, 10, 9, 11, 10, 11, 12, 12, 11, 13, 12, 13, 14, 14, 13, 15
            ],
            [
                16, 17, 18, 18, 17, 19, 18, 19, 20, 20, 19, 21, 20, 21, 22, 22, 21, 23
            ],
            [
                24, 25, 26, 26, 25, 27, 26, 27, 28, 28, 27, 29, 28, 29, 30, 30, 29, 31
            ],
        ]
    );
    assert_eq!(mesh.geometry(), None);
}

#[test]
fn a_coincident_hold_mask_pair_uses_the_first_birth() {
    let mut mesh = Mesh::new();
    mesh.hold_mask(&[POINTS[0]; 2], &[100, 850], 5.0)
        .expect("a mask for a disc");
    assert_eq!((mesh.vertices().len(), mesh.indices().len()), (16, 36));
    assert!(
        mesh.vertices()
            .iter()
            .all(|v| v.reveal.to_bits() == 100.0_f32.to_bits())
    );
}

#[test]
fn a_hold_mask_refuses_invalid_input_without_leaving_geometry() {
    let mut mesh = Mesh::new();
    let births = [0, 500, 1_000];
    for (points, born, width) in [
        (&POINTS[..], &births[..2], 5.0),
        (&POINTS[..2], &births[..], 5.0),
        (&POINTS[..], &births[..], ROUND_WIDTH.next_up()),
        (&POINTS[..], &births[..], -1.0),
        (&POINTS[..], &births[..], f32::NAN),
        (
            &[[0.0, 0.0], [2.0, 0.0], [f32::INFINITY, 0.0]],
            &births[..],
            5.0,
        ),
        (
            &[[0.0, 0.0], [f32::MAX, 0.0], [-f32::MAX, 0.0]],
            &births[..],
            5.0,
        ),
    ] {
        mesh.hold_mask(&POINTS, &births, 5.0)
            .expect("a previous mask");
        assert_eq!(mesh.hold_mask(points, born, width), Err(Failure::Build));
        assert_eq!(
            (
                mesh.vertices().len(),
                mesh.indices().len(),
                mesh.pieces().len()
            ),
            (0, 0, 0)
        );
    }
    for (points, times, width) in [
        (&POINTS[..0], &births[..0], 5.0),
        (&POINTS[..1], &births[..1], 5.0),
        (&POINTS[..], &births[..], 0.0),
    ] {
        mesh.hold_mask(points, times, width).expect("no ink");
        assert_eq!(
            (
                mesh.vertices().len(),
                mesh.indices().len(),
                mesh.pieces().len()
            ),
            (0, 0, 0)
        );
    }
}

#[test]
fn a_full_retracing_hold_mask_fits_the_reservation_without_allocating() {
    let mut mesh = Mesh::new();
    let points: Vec<_> = POINTS[..2]
        .iter()
        .copied()
        .cycle()
        .take(ROUND_POINTS + 1)
        .collect();
    let born = vec![0; points.len()];
    let (result, activity) = super::allocation::activity(|| {
        mesh.hold_mask(&points[..ROUND_POINTS], &born[..ROUND_POINTS], ROUND_WIDTH)
    });
    assert_eq!(result, Ok(()));
    assert_eq!(activity, [0, 0]);
    assert_eq!(
        (
            mesh.vertices().len(),
            mesh.indices().len(),
            mesh.pieces().len()
        ),
        (32_752, 73_692, 2)
    );
    assert_eq!(
        mesh.hold_mask(&points, &born, ROUND_WIDTH),
        Err(Failure::Build)
    );
    assert_eq!(
        (
            mesh.vertices().len(),
            mesh.indices().len(),
            mesh.pieces().len()
        ),
        (0, 0, 0)
    );
    mesh.release();
    let (result, activity) =
        super::allocation::activity(|| mesh.hold_mask(&points[..2], &born[..2], ROUND_WIDTH));
    assert_eq!(result, Err(Failure::Build));
    assert_eq!(activity, [0, 0]);
}

#[test]
fn every_frame_carries_the_line_and_only_a_change_moves_it_and_owes_a_frame() {
    let (_presenter, frames, now) = presenter_of(vec![(LIVE, vec![rect("old")])]);
    let (renderer, inbox) = Renderer::linked(|| {});
    let mut painter = Painter::with(renderer);
    shown_host(&mut painter, &inbox, &frames, now);
    painter.set_line(Some(line()));
    let mut seen = Vec::new();
    for _ in 0..FRAME_BUFFERS {
        assert!(
            painter.paint(&frames.borrow(), now).submitted,
            "a frame goes"
        );
        painter.set_line(Some(line()));
        let frame = inbox.frame().expect("a frame is queued");
        seen.push((carried(&frame.buf), painter.owed()));
    }
    let first = (1, Some((POINTS.to_vec(), 4.0)));
    assert_eq!(
        seen,
        vec![(first, false); FRAME_BUFFERS],
        "each frame carries the one revision, and the same line again owes nothing"
    );
    painter.set_line(Some(Line {
        points: &POINTS[..2],
        width: 4.0,
    }));
    assert!(painter.owed(), "a changed line owes a frame");
}

#[test]
fn a_line_past_the_round_caps_is_no_line_and_one_at_them_is_carried_whole() {
    let at_caps = vec![[3.0, 4.0]; ROUND_POINTS];
    let over = vec![[3.0, 4.0]; ROUND_POINTS + 1];
    let mut line = LineBuf::with_capacity(ROUND_POINTS);
    let mut buf = FrameBuf::new();
    assert!(line.set(Some(Line {
        points: &at_caps,
        width: ROUND_WIDTH,
    })));
    buf.set_line(&line);
    assert_eq!(buf.line().get(), Some((&at_caps[..], ROUND_WIDTH)));
    assert!(line.set(Some(Line {
        points: &over,
        width: ROUND_WIDTH,
    })));
    buf.set_line(&line);
    assert_eq!(
        (buf.line().get(), buf.line().revision()),
        (None, 2),
        "one point over is no line"
    );
    for width in [ROUND_WIDTH + 0.5, -1.0, f32::NAN] {
        let refused = Line {
            points: &POINTS,
            width,
        };
        assert!(!line.set(Some(refused)), "a width off the caps is no line");
    }
    for at in [f32::NAN, f32::INFINITY] {
        let refused = Line {
            points: &[[1.0, 2.0], [at, 3.0]],
            width: 4.0,
        };
        assert!(!line.set(Some(refused)), "a point not finite is no line");
    }
    assert_eq!(buf.reserved(), FrameBuf::BYTES, "nothing grew");
}

#[test]
fn one_fixed_line_reservation_carries_either_format_without_reinterpreting_old_points() {
    let mut requested = LineBuf::with_capacity(ROUND_POINTS);
    let mut frame = FrameBuf::new();
    assert!(requested.set(Some(line())));
    frame.set_line(&requested);
    let legacy = Some((&POINTS[..], 4.0));
    assert_eq!(frame.line().get(), legacy);
    assert_eq!(frame.line().hold().map(|line| line.samples), None);

    let samples = [TrailSample {
        offset: [30, 41],
        born_ms: 76,
    }; 2];
    let hold = HoldLine {
        gesture: GestureId(1),
        display: DisplayRef(PhysicalRect {
            origin: [0; 2],
            size: [100; 2],
        }),
        start: Instant::now(),
        frozen_at: None,
        samples: &samples,
        width: 10.0,
    };
    let (changed, activity) = super::allocation::activity(|| {
        let changed = requested.set_hold(hold);
        frame.set_line(&requested);
        changed
    });
    assert_eq!(
        (changed, activity, requested.reserved()),
        (true, [0, 0], 16_384)
    );
    assert_eq!(frame.line().get(), None);
    assert_eq!(
        frame.line().hold().map(|line| line.samples),
        Some(&samples[..])
    );

    assert!(requested.set(Some(line())));
    frame.set_line(&requested);
    assert_eq!((frame.line().revision(), frame.line().get()), (3, legacy));
    assert_eq!(frame.line().hold().map(|line| line.samples), None);
}

#[test]
fn no_debug_output_carries_the_line_s_points() {
    let marked = [[31_337.5, 4_242.5]; 3];
    let (renderer, _inbox) = Renderer::linked(|| {});
    let mut painter = Painter::with(renderer);
    painter.set_line(Some(Line {
        points: &marked,
        width: 4.0,
    }));
    let mut line = LineBuf::with_capacity(ROUND_POINTS);
    line.set(Some(Line {
        points: &marked,
        width: 4.0,
    }));
    let mut buf = FrameBuf::new();
    buf.set_line(&line);
    let public = Line {
        points: &marked,
        width: 4.0,
    };
    let printed = format!("{painter:?} {painter:#?} {buf:?} {buf:#?} {line:?} {public:?}");
    let lists = [31_337.5_f32, 4_242.5].map(|marker| format!("{:?}", marker.to_le_bytes()));
    for marker in ["31337", "4242"]
        .into_iter()
        .chain(lists.iter().map(String::as_str))
    {
        assert!(!printed.contains(marker), "no {marker} in {printed}");
    }
}

#[cfg(windows)]
mod device {
    use kumochi_protocol::message::SceneId;
    use kumochi_scene::{
        display::{Paint, Prim},
        geom::{Rect, Vec2},
        record::Rgb,
    };

    use crate::{
        BatchLease, BuildInput, Drawn, Gpu, GpuFailure, Line, Mesh, Outcome, RenderCache,
        RequestId, View,
        limits::{PICTURES, ROUND_POINTS, ROUND_WIDTH},
        stage::{Control, FrameBuf, LineBuf, Step},
        tests::{
            build, cache, filler, filler_for,
            gpu::shared,
            turn::{Rig, answers, earned, half, long, opened, rest, shape, trace, traced},
        },
    };

    const BUDGET: u64 = 64 * 1024 * 1024;
    /// A device's charge at open, worked by hand once in `tests::gpu`.
    const OPEN: u64 = super::super::gpu::OPEN_BYTES;
    const BLUE: [u8; 4] = [0xFF, 0x00, 0x00, 0xFF];
    /// The core's pink, 0xFF1493, as `[B, G, R, A]`.
    const PINK: [u8; 4] = [0x93, 0x14, 0xFF, 0xFF];

    fn software(budget: u64) -> Gpu {
        Gpu::software(budget).expect("Direct3D 12's software adapter")
    }

    /// Geometry `id`: one opaque 8 by 8 square of `rgb` at the origin.
    fn square(mesh: &mut Mesh, id: u64, rgb: u32) -> RenderCache {
        let fill = Paint {
            rgb: Rgb::try_from(rgb).expect("fixture colour"),
            opacity: 1.0,
        };
        let square = Prim::Rect {
            rect: Rect {
                origin: Vec2::new(0.0, 0.0),
                size: Vec2::new(8.0, 8.0),
            },
            radius: 0.0,
            fill: Some(fill),
            border: None,
        };
        let view = cache(id, 1, &[square]);
        build(&mut BuildInput::new(), mesh, &view).expect("it builds");
        view
    }

    #[test]
    fn the_line_draws_over_every_picture_and_a_cleared_one_draws_nothing() {
        let _one_at_a_time = shared();
        let mut gpu = software(BUDGET);
        let mut mesh = Mesh::new();
        square(&mut mesh, 41, 0xFF_00_00);
        let red = gpu.upload(&mesh, None).expect("it uploads");
        square(&mut mesh, 42, 0x00_00_FF);
        let blue = gpu.upload(&mesh, None).expect("it uploads");
        let mut buf = FrameBuf::new();
        for (scene, built) in [(1, &red), (2, &blue)] {
            let listed = buf.picture(SceneId(scene), built.geometry(), None, None, None, |list| {
                list.push(filler(0, 0, 1))
            });
            assert_eq!(listed, Ok(true));
        }
        mesh.hold_line(&[[0.0, 4.0], [8.0, 4.0]], 4.0)
            .expect("the line builds");
        gpu.write_line(&mesh).expect("the line is written");
        let target = gpu.target(8, 8).expect("a target");
        let view = View {
            origin: [0.0, 0.0],
            scale: 1.0,
        };
        let draw = |gpu: &mut Gpu| {
            let drawn = gpu.draw(&target, &buf, None, &[&red, &blue], view);
            assert_eq!(
                drawn,
                Ok(Drawn {
                    drawn: 2,
                    empty: 0,
                    unbuilt: 0
                })
            );
            let pixels = gpu.read(&target);
            [[4, 0], [4, 4], [4, 7]].map(|[x, y]| pixels[y * 8 + x])
        };
        let lined = draw(&mut gpu);
        gpu.clear_line();
        let cleared = draw(&mut gpu);
        assert_eq!(
            lined,
            [BLUE, PINK, BLUE],
            "the second picture over the first, the line's core over both"
        );
        assert_eq!(cleared, [BLUE; 3], "a cleared line draws nothing");
        gpu.release_target(target).expect("its own target");
        gpu.release_built(red).expect("its own geometry");
        gpu.release_built(blue).expect("its own geometry");
    }

    #[test]
    fn the_line_s_slot_is_charged_once_at_open_and_holds_a_line_at_the_round_caps() {
        let _one_at_a_time = shared();
        assert_eq!(Gpu::software(OPEN - 1).err(), Some(GpuFailure::Budget));
        let mut gpu = software(OPEN);
        assert_eq!(gpu.charged(), OPEN, "the slot is charged at open");
        let zigzag: Vec<[f32; 2]> = (0..ROUND_POINTS)
            .map(|at| {
                [
                    f32::from(u16::try_from(at % 2).expect("0 or 1")) * 40.0,
                    0.0,
                ]
            })
            .collect();
        let mut mesh = Mesh::new();
        mesh.hold_line(&zigzag, ROUND_WIDTH)
            .expect("a line at the caps builds");
        gpu.write_line(&mesh).expect("and fits the slot");
        assert_eq!(
            (gpu.line_len(), gpu.charged()),
            (u32::try_from(mesh.indices().len()).expect("indices"), OPEN),
            "the slot draws every index, and the write charged nothing"
        );
        let over = vec![[0.0, 0.0]; ROUND_POINTS + 1];
        assert!(
            mesh.hold_line(&over, ROUND_WIDTH).is_err(),
            "one more is refused"
        );
    }

    /// Queues a frame for `host` listing each of `views` whole as scenes 1 on and carrying
    /// `line`, with `input`.
    fn send(
        rig: &Rig,
        host: crate::HostId,
        views: &[&RenderCache],
        line: &LineBuf,
        input: Option<BatchLease>,
    ) {
        let mut buf = rig.lease();
        for (scene, view) in (1..).zip(views) {
            let listed = buf.picture(SceneId(scene), view.id(), None, None, None, |list| {
                list.push(filler_for(view, 0))
            });
            assert_eq!(listed, Ok(true));
        }
        buf.set_line(line);
        rig.queue(host, buf, input);
    }

    /// The indices the stage's device draws of the line.
    fn slot(rig: &mut Rig) -> u32 {
        rig.stage.direct().0.line_len()
    }

    #[test]
    fn an_unchanged_line_is_built_once_and_drawn_in_every_frame() {
        let (mut rig, host, _) = opened();
        let one = shape(1);
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(super::line()));
        trace();
        let mut frames = Vec::new();
        for frame in 0..3 {
            let input = (frame == 0).then(|| rig.batch(&[&one]));
            send(&rig, host, &[&one], &line, input);
            rig.turn();
            let presents = rig.presents();
            let charged = rig.stage.direct().0.charged();
            frames.push((slot(&mut rig) > 0, presents, charged));
        }
        rig.reports();
        let built = traced()
            .into_iter()
            .filter(|step| *step == Step::Line)
            .count();
        assert_eq!(built, 1, "one build for one revision");
        assert!(
            frames.iter().all(|(drawn, ..)| *drawn),
            "the slot draws in every frame: {frames:?}"
        );
        assert!(
            frames
                .windows(2)
                .all(|pair| pair[1].1 > pair[0].1 && pair[1].2 == pair[0].2),
            "each frame presents, and an unchanged line charges nothing: {frames:?}"
        );
    }

    #[test]
    fn the_line_stays_through_a_barrier_until_it_is_cleared_or_the_host_retires() {
        let (mut rig, host, _) = opened();
        rig.warm.request(crate::stage::Warm::Stage);
        let one = shape(1);
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(super::line()));
        send(&rig, host, &[&one], &line, Some(rig.batch(&[&one])));
        rig.turn();
        let (drawn, presents) = (slot(&mut rig), rig.presents());
        let mut keep = [None; PICTURES];
        keep[0] = Some(SceneId(1));
        rig.send(Control::Barrier {
            request: RequestId::next(),
            keep,
            swap: None,
        });
        rig.turn();
        let through = (slot(&mut rig), rig.presents());
        line.set(None);
        send(&rig, host, &[&one], &line, None);
        rig.turn();
        let cleared = slot(&mut rig);
        line.set(Some(super::line()));
        send(&rig, host, &[&one], &line, None);
        rig.turn();
        let again = slot(&mut rig);
        rig.send(Control::Retire {
            request: RequestId::next(),
            host,
        });
        rig.turn();
        let retired = rig.stage.device().map(|gpu| gpu.line_len());
        rig.reports();
        assert!(drawn > 0, "the first frame builds the line");
        assert_eq!(
            through,
            (drawn, presents + 1),
            "the barrier's redraw presents with the line still in its slot"
        );
        assert_eq!(
            (cleared, again),
            (0, drawn),
            "none clears it, and it comes back"
        );
        assert_eq!(retired, Some(0), "the host's retire clears the slot");
    }

    #[test]
    fn a_changed_line_waits_for_an_unfinished_geometry_and_lands_with_its_last_batch() {
        let (mut rig, host, _) = opened();
        let (one, tall) = (shape(1), long(2));
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(super::line()));
        send(&rig, host, &[&one], &line, Some(rig.batch(&[&one])));
        rig.turn();
        let first = slot(&mut rig);
        line.set(Some(Line {
            points: &super::POINTS[..2],
            width: 4.0,
        }));
        trace();
        let (batch, from) = half(&rig, &one, &tall);
        send(&rig, host, &[&one, &tall], &line, Some(batch));
        rig.turn();
        let waiting = (slot(&mut rig), traced());
        trace();
        let batch = rest(&rig, &tall, from);
        send(&rig, host, &[&one, &tall], &line, Some(batch));
        rig.turn();
        let landed = (slot(&mut rig), traced());
        let reports = rig.reports();
        let built = |steps: &[Step]| steps.iter().filter(|step| **step == Step::Line).count();
        assert!(first > 0, "the first line is built");
        assert_eq!(
            (waiting.0, built(&waiting.1)),
            (first, 0),
            "the old line stays while the mesh holds the unfinished geometry"
        );
        assert_eq!(
            built(&landed.1),
            1,
            "the frame that finishes it builds the new revision"
        );
        assert!(
            landed.0 > 0 && landed.0 != first,
            "and the slot holds the new line: {first} then {}",
            landed.0
        );
        assert_eq!(
            answers(&reports).last(),
            Some(&(earned(&[Outcome::Presented, Outcome::Presented]), Some(1))),
            "both scenes present: {reports:?}"
        );
    }
}
