//! The hold's line: every frame carries it and only a change moves it, a line past the round
//! caps is none, the stage builds it once per change and keeps it through a barrier, its slot
//! is charged once at open, and it draws over every picture.

use std::{cell::RefCell, time::Instant};

use kumochi_shell_core::presenter::{
    Frames,
    fixture::{LIVE, rect},
};
use kumochi_shell_core::voice::line::{CORE, EDGE, PINK, WHITE};

use super::painter::{presenter_of, shown_host};
use crate::{
    Event, FrameBuf, Line, LineAck, Mesh, Painter, Piece, Renderer, Report,
    limits::{FRAME_BUFFERS, PICTURES, ROUND_POINTS, ROUND_WIDTH},
    stage::{HOLD_LINE, LineBuf, Submission},
};

const POINTS: [[f32; 2]; 3] = [[1.0, 2.0], [5.0, 2.0], [5.0, 6.0]];
/// The shell's fade, in milliseconds, as the line carries it.
fn fade() -> u32 {
    kumochi_shell_core::input::path::fade_ms()
}
const BORN: [u32; 3] = [0, 500, 1_000];
const NOW: u32 = 1_200;

fn line() -> Line<'static> {
    Line {
        points: &POINTS,
        born: &BORN,
        now: NOW,
        width: 4.0,
        fade: fade(),
    }
}

/// What a frame carries of the line: its revision, and its points, their times, its clock and
/// width.
type Carried = (u64, Option<(Vec<[f32; 2]>, Vec<u32>, u32, f32)>);

fn carried(buf: &FrameBuf) -> Carried {
    let line = buf.line();
    let got = line
        .get()
        .map(|(points, born, now, width, _)| (points.to_vec(), born.to_vec(), now, width));
    (line.revision(), got)
}

/// The stage keeps the line's colours and widths as literals, since it names no shell-core;
/// they stay the sampler's and the brain's painter's.
#[test]
fn the_stage_s_line_is_the_sampler_s_colours_and_widths() {
    let rgb = |[red, green, blue]: [u8; 3]| u32::from_be_bytes([0, red, green, blue]);
    assert_eq!(HOLD_LINE, [(rgb(PINK), CORE / EDGE), (rgb(WHITE), 1.0)]);
}

/// The time each point was given reaches the line's vertices, and vertices off the line carry
/// no time.
/// Mutation: drop the times from the vertices.
#[test]
fn the_line_s_times_reach_its_vertices() {
    let mut mesh = Mesh::new();
    mesh.hold_line(&POINTS, &BORN, 4.0)
        .expect("the line builds");
    let times: Vec<f32> = mesh.vertices().iter().map(|vertex| vertex.born).collect();
    for born in [0.0, 500.0, 1_000.0] {
        assert!(times.contains(&born), "{born} is drawn");
    }
    assert!(times.iter().all(|born| *born >= 0.0), "none off the line");
}

/// The join is one tessellated stroke, not overlapping capsules: at the bend and on a straight
/// stretch, each piece covers a point of the line's middle exactly once, so a faded joint is not
/// blended twice and nothing is missing.
/// Mutation: stroke each pair on its own.
#[test]
fn no_piece_paints_the_line_twice() {
    let mut mesh = Mesh::new();
    mesh.hold_line(&POINTS, &BORN, 4.0)
        .expect("the line builds");
    let covers = |piece: u32, point: [f32; 2]| {
        mesh.indices()
            .chunks(3)
            .filter(|triangle| {
                let Ok(corners) = <[u32; 3]>::try_from(*triangle) else {
                    return false;
                };
                let corners = corners.map(|corner| {
                    let vertex = &mesh.vertices()[usize::try_from(corner).expect("an index")];
                    (vertex.piece, vertex.at)
                });
                corners.iter().all(|(of, _)| *of == piece)
                    && inside(point, corners.map(|(_, at)| at))
            })
            .count()
    };
    // Points on the line's own middle: a straight stretch, then the inside and outside of the
    // bend and both arms.
    for point in [[3.0, 2.3], [4.6, 2.3], [4.6, 1.7], [5.3, 2.6], [5.3, 4.0]] {
        for piece in [0, 1] {
            assert_eq!(
                covers(piece, point),
                1,
                "{point:?} is painted once by piece {piece}"
            );
        }
    }
}

/// Whether `point` is inside the triangle `corners`, its edges excluded.
fn inside(point: [f32; 2], corners: [[f32; 2]; 3]) -> bool {
    let side = |a: [f32; 2], b: [f32; 2]| {
        (b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0])
    };
    let edges = [
        side(corners[0], corners[1]),
        side(corners[1], corners[2]),
        side(corners[2], corners[0]),
    ];
    edges.iter().all(|edge| *edge > 0.0) || edges.iter().all(|edge| *edge < 0.0)
}

#[test]
fn every_frame_carries_the_line_and_only_a_change_moves_it_and_owes_a_frame() {
    let (_presenter, frames, now) = presenter_of(vec![(LIVE, vec![rect("old")])]);
    let (renderer, inbox) = Renderer::linked(|| {});
    let mut painter = Painter::with(renderer);
    shown_host(&mut painter, &inbox, &frames, now);
    painter.set_line(Some(line()));
    let changed = Line {
        points: &POINTS[..2],
        born: &BORN[..2],
        now: NOW,
        width: 4.0,
        fade: fade(),
    };
    let mut seen = Vec::new();
    for n in 0..FRAME_BUFFERS {
        assert!(
            painter.paint(&frames.borrow(), now).submitted,
            "a frame goes"
        );
        painter.set_line(Some(line()));
        let frame = inbox.frame().expect("a frame is queued");
        seen.push((carried(&frame.buf), painter.owed()));
        if n == 0 {
            painter.set_line(Some(changed));
            assert!(
                !painter.owed(),
                "a line waits: the stage has not shown the last one yet"
            );
            assert_eq!(
                painter.line().map(|line| line.points.to_vec()),
                Some(POINTS.to_vec()),
                "and is dropped, not queued"
            );
            // The stage presents the first frame's line, at a later clock.
            let report = Report::Frame {
                host: frame.host,
                submission: frame.id,
                at: now,
                outcomes: [None; PICTURES],
                taken: None,
                tick: None,
                line: Some(LineAck::Drawn {
                    revision: 1,
                    now: NOW + 100,
                }),
            };
            painter.take(
                Event::frame(&inbox, report, frame.buf, frame.input),
                &frames.borrow(),
                now,
            );
        }
    }
    let first = (1, Some((POINTS.to_vec(), BORN.to_vec(), NOW, 4.0)));
    assert_eq!(
        seen,
        vec![(first, false); FRAME_BUFFERS],
        "each frame carries the one revision, and the same line again owes nothing"
    );
    assert_eq!(
        painter
            .shown_line()
            .map(|line| (line.points.to_vec(), line.born.to_vec(), line.now)),
        Some((POINTS.to_vec(), BORN.to_vec(), NOW + 100)),
        "the shown line is the one presented, at the clock it was drawn at"
    );
    painter.set_line(Some(changed));
    assert!(
        painter.owed(),
        "a changed line owes a frame once the last is shown"
    );
}

/// The shown line follows only a receipt from a frame that still stands, and a blank or empty
/// one clears or frees it: a release carries what the user saw, never ink a stale, refused,
/// deferred or retired frame named, and a refused line goes out again.
/// Mutation: acknowledge before the fence, keep the line on a blank frame, or keep it once the
/// host is lost.
#[test]
fn a_line_receipt_counts_only_from_a_frame_that_still_stands() {
    let drawn: Ack = |revision| {
        Some(LineAck::Drawn {
            revision,
            now: NOW + 100,
        })
    };
    let blank: Ack = |revision| Some(LineAck::Blank { revision });
    let cases: [Case; 7] = [
        (
            "a standing frame",
            |_, _| {},
            drawn,
            Some(POINTS.to_vec()),
            true,
        ),
        ("a blank frame", |_, _| {}, blank, None, true),
        (
            "a refused line",
            |_, _| {},
            |_| {
                Some(LineAck::Drawn {
                    revision: 99,
                    now: NOW,
                })
            },
            None,
            true,
        ),
        (
            "an old connection",
            |painter, _| painter.reconnect(),
            drawn,
            None,
            false,
        ),
        (
            "a frame behind the fence",
            |painter, host| painter.hidden(host),
            drawn,
            None,
            false,
        ),
        (
            "a retired host",
            |painter, host| {
                painter.retire(host, std::time::Instant::now());
            },
            blank,
            None,
            true,
        ),
        (
            "a frame with no line in it",
            |_, _| {},
            |_| None,
            None,
            true,
        ),
    ];
    for (what, before, ack, want, next) in cases {
        assert_eq!(receipt(before, ack), (want, next), "{what}");
    }
}

type Before = fn(&mut Painter, crate::HostId);
type Ack = fn(u64) -> Option<LineAck>;
type Case = (&'static str, Before, Ack, Option<Vec<[f32; 2]>>, bool);

/// A second line, two points, so setting it reshapes the first.
fn changed() -> Line<'static> {
    Line {
        points: &POINTS[..2],
        born: &BORN[..2],
        now: NOW,
        width: 4.0,
        fade: fade(),
    }
}

/// One painted frame's receipt answered by `ack` after `before` touches the painter: the shown
/// line after it, and whether the next line goes.
fn receipt(before: Before, ack: Ack) -> (Option<Vec<[f32; 2]>>, bool) {
    let (_presenter, frames, now) = presenter_of(vec![(LIVE, vec![rect("old")])]);
    let (renderer, inbox) = Renderer::linked(|| {});
    let mut painter = Painter::with(renderer);
    shown_host(&mut painter, &inbox, &frames, now);
    painter.set_line(Some(line()));
    assert!(
        painter.paint(&frames.borrow(), now).submitted,
        "a frame goes"
    );
    let frame = inbox.frame().expect("a frame is queued");
    let revision = frame.buf.line().revision();
    before(&mut painter, frame.host);
    let report = Report::Frame {
        host: frame.host,
        submission: frame.id,
        at: now,
        outcomes: [None; PICTURES],
        taken: None,
        tick: None,
        line: ack(revision),
    };
    painter.take(
        Event::frame(&inbox, report, frame.buf, frame.input),
        &frames.borrow(),
        now,
    );
    let shown = painter.shown_line().map(|line| line.points.to_vec());
    painter.set_line(Some(Line {
        points: &POINTS[..2],
        born: &BORN[..2],
        now: NOW,
        width: 4.0,
        fade: fade(),
    }));
    (shown, painter.owed())
}

/// Answers `frame` as the stage would: `line` is what the frame presented of the hold line,
/// none when it presented nothing.
fn answer(
    painter: &mut Painter,
    inbox: &crate::stage::Inbox,
    frames: &RefCell<Frames>,
    now: Instant,
    frame: Submission,
    line: Option<LineAck>,
) {
    let report = Report::Frame {
        host: frame.host,
        submission: frame.id,
        at: now,
        outcomes: [None; PICTURES],
        taken: None,
        tick: None,
        line,
    };
    let event = Event::frame(inbox, report, frame.buf, frame.input);
    painter.take(event, &frames.borrow(), now);
}

/// The line out is freed only by its own flight: an answer to an older frame leaves A
/// pending, so the next line waits until A was actually presented.
/// Mutation: free the line on any frame's answer.
#[test]
fn an_older_frames_answer_does_not_free_the_line_out() {
    let (_presenter, frames, now) = presenter_of(vec![(LIVE, vec![rect("old")])]);
    let (renderer, inbox) = Renderer::linked(|| {});
    let mut painter = Painter::with(renderer);
    shown_host(&mut painter, &inbox, &frames, now);
    assert!(
        painter.paint(&frames.borrow(), now).submitted,
        "a frame goes"
    );
    let older = inbox.frame().expect("a frame is queued");
    painter.set_line(Some(line()));
    assert!(
        painter.paint(&frames.borrow(), now).submitted,
        "a frame goes"
    );
    let out = inbox.frame().expect("a frame is queued");
    let revision = out.buf.line().revision();
    answer(&mut painter, &inbox, &frames, now, older, None);
    painter.set_line(Some(changed()));
    assert!(!painter.owed(), "the next line waits for A's own flight");
    let drawn = LineAck::Drawn {
        revision,
        now: NOW + 100,
    };
    answer(&mut painter, &inbox, &frames, now, out, Some(drawn));
    painter.set_line(Some(changed()));
    assert!(painter.owed(), "and goes once that flight was answered");
}

/// A present is what a receipt proves: a presented blank empties the release after shown
/// ink, a frame that presented nothing leaves it, and renewed movement goes out after a
/// clear.
/// Mutation: keep the shown line on a blank, or clear it on an unpresented frame.
#[test]
fn a_presented_blank_empties_the_release_and_no_present_keeps_it() {
    let (_presenter, frames, now) = presenter_of(vec![(LIVE, vec![rect("old")])]);
    let (renderer, inbox) = Renderer::linked(|| {});
    let mut painter = Painter::with(renderer);
    shown_host(&mut painter, &inbox, &frames, now);
    let paint = |painter: &mut Painter| {
        assert!(
            painter.paint(&frames.borrow(), now).submitted,
            "a frame goes"
        );
        inbox.frame().expect("a frame is queued")
    };
    painter.set_line(Some(line()));
    let shown = paint(&mut painter);
    let revision = shown.buf.line().revision();
    let drawn = LineAck::Drawn { revision, now: NOW };
    answer(&mut painter, &inbox, &frames, now, shown, Some(drawn));
    assert!(painter.shown_line().is_some(), "the ink was presented");
    // The trail clears: the slot draws nothing from the next frame on.
    painter.set_line(None);
    let blank = paint(&mut painter);
    let carried = blank.buf.line().revision();
    answer(
        &mut painter,
        &inbox,
        &frames,
        now,
        blank,
        Some(LineAck::Blank { revision: carried }),
    );
    assert!(
        painter.shown_line().is_none(),
        "a presented blank leaves no ink for the release"
    );
    // Renewed movement after the clear goes out at once.
    painter.set_line(Some(changed()));
    assert!(painter.owed(), "the clear freed the next line");
    let renewed = paint(&mut painter);
    let revision = renewed.buf.line().revision();
    let drawn = LineAck::Drawn { revision, now: NOW };
    answer(&mut painter, &inbox, &frames, now, renewed, Some(drawn));
    assert!(painter.shown_line().is_some(), "the renewed ink is shown");
    // A frame that presented nothing at all proves nothing about the screen.
    painter.set_line(None);
    let unpresented = paint(&mut painter);
    answer(&mut painter, &inbox, &frames, now, unpresented, None);
    assert!(
        painter.shown_line().is_some(),
        "no present leaves the shown ink"
    );
}

#[test]
fn a_line_past_the_round_caps_is_no_line_and_one_at_them_is_carried_whole() {
    let at_caps = vec![[3.0, 4.0]; ROUND_POINTS];
    let fades = vec![200; ROUND_POINTS];
    let over = vec![[3.0, 4.0]; ROUND_POINTS + 1];
    let mut line = LineBuf::with_capacity(ROUND_POINTS);
    let mut buf = FrameBuf::new();
    assert!(line.set(Some(Line {
        points: &at_caps,
        born: &fades,
        now: NOW,
        width: ROUND_WIDTH,
        fade: fade(),
    })));
    buf.set_line(&line);
    assert_eq!(
        buf.line().get(),
        Some((&at_caps[..], &fades[..], NOW, ROUND_WIDTH, fade()))
    );
    assert!(line.set(Some(Line {
        points: &over,
        born: &fades,
        now: NOW,
        width: ROUND_WIDTH,
        fade: fade(),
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
            born: &BORN,
            now: NOW,
            width,
            fade: fade(),
        };
        assert!(!line.set(Some(refused)), "a width off the caps is no line");
    }
    for at in [f32::NAN, f32::INFINITY] {
        let refused = Line {
            points: &[[1.0, 2.0], [at, 3.0]],
            born: &[255, 255],
            now: NOW,
            width: 4.0,
            fade: fade(),
        };
        assert!(!line.set(Some(refused)), "a point not finite is no line");
    }
    assert_eq!(buf.reserved(), FrameBuf::BYTES, "nothing grew");
}

#[test]
fn no_debug_output_carries_the_line_s_points() {
    let marked = [[31_337.5, 4_242.5]; 3];
    let (renderer, _inbox) = Renderer::linked(|| {});
    let mut painter = Painter::with(renderer);
    painter.set_line(Some(Line {
        points: &marked,
        born: &[255; 3],
        now: NOW,
        width: 4.0,
        fade: fade(),
    }));
    let mut line = LineBuf::with_capacity(ROUND_POINTS);
    line.set(Some(Line {
        points: &marked,
        born: &[255; 3],
        now: NOW,
        width: 4.0,
        fade: fade(),
    }));
    let mut buf = FrameBuf::new();
    buf.set_line(&line);
    let public = Line {
        points: &marked,
        born: &[255; 3],
        now: NOW,
        width: 4.0,
        fade: fade(),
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

/// Along a straight run the edge keeps exactly the samples the core does not cover: its mask
/// is signed across the path, so the interpolation crosses zero on it and reads within one
/// exactly under the core. A cap's fan and a join's miter carry every vertex at a radius, which
/// no linear mask can name the core's shape with: those wait on the attachment ruling.
/// Mutation: drop the side's sign, so every vertex of the edge reads positive.
#[test]
fn the_edge_keeps_exactly_the_samples_the_core_does_not_cover() {
    let paths = [vec![[1.0, 4.0], [8.0, 4.0]]];
    let width = 4.0;
    let core_half = width * CORE / EDGE / 2.0;
    let edge_half = width / 2.0;
    for path in paths {
        let born = vec![0; path.len()];
        let mut mesh = Mesh::new();
        mesh.hold_line(&path, &born, width)
            .expect("the line builds");
        let edge = u32::try_from(
            mesh.pieces()
                .iter()
                .position(Piece::under_core)
                .expect("the edge is the piece drawn under the core"),
        )
        .expect("a piece index");
        // The path's own span: its caps are where the edge's fan cannot be masked, which the
        // attachment ruling covers.
        let (low, high) = path.iter().fold(
            ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
            |(lo, hi), at| {
                (
                    [lo[0].min(at[0]), lo[1].min(at[1])],
                    [hi[0].max(at[0]), hi[1].max(at[1])],
                )
            },
        );
        let mut checked = 0;
        let mut y = low[1] - edge_half;
        while y <= high[1] + edge_half {
            let mut x = low[0];
            while x <= high[0] {
                let at = [x, y];
                let away = distance(at, &path);
                let end = |point: [f32; 2]| (at[0] - point[0]).hypot(at[1] - point[1]);
                let near_end = path.iter().any(|point| end(*point) < edge_half);
                // The edge's cap fans carry every vertex at the edge's radius, so no linear
                // mask can name the core's disc there: the attachment ruling covers them.
                if !near_end && (away - core_half).abs() > 0.05 {
                    for mask in masks(&mesh, edge, at) {
                        assert_eq!(
                            mask.abs() <= 1.0,
                            away <= core_half,
                            "{at:?} is {away} from the path, masked {mask}"
                        );
                        checked += 1;
                    }
                }
                x += 0.25;
            }
            y += 0.25;
        }
        assert!(checked > 40, "enough samples were covered: {checked}");
        assert!(edge_half > core_half);
    }
}

/// The edge's masks at `at`: one for each triangle of piece `edge` covering it, interpolated
/// as the shader interpolates them.
fn masks(mesh: &Mesh, edge: u32, at: [f32; 2]) -> Vec<f32> {
    mesh.indices()
        .chunks(3)
        .filter_map(|triangle| {
            let [a, b, c] = <[u32; 3]>::try_from(triangle)
                .ok()?
                .map(|corner| &mesh.vertices()[usize::try_from(corner).expect("an index")]);
            if [a, b, c].iter().any(|vertex| vertex.piece != edge) {
                return None;
            }
            interpolate(
                [a, b, c].map(|vertex| vertex.at),
                [a, b, c].map(|vertex| vertex.reveal),
                at,
            )
        })
        .collect()
}

/// `values` at the corners `corners` of the triangle, linearly at `at`; none outside it.
fn interpolate(corners: [[f32; 2]; 3], values: [f32; 3], at: [f32; 2]) -> Option<f32> {
    let [first, second, third] = corners;
    let [to_second, to_third, to_at] = [
        [second[0] - first[0], second[1] - first[1]],
        [third[0] - first[0], third[1] - first[1]],
        [at[0] - first[0], at[1] - first[1]],
    ];
    let area = to_second[0] * to_third[1] - to_third[0] * to_second[1];
    if area == 0.0 {
        return None;
    }
    let second_share = (to_at[0] * to_third[1] - to_third[0] * to_at[1]) / area;
    let third_share = (to_second[0] * to_at[1] - to_at[0] * to_second[1]) / area;
    let first_share = 1.0 - second_share - third_share;
    let shares = [first_share, second_share, third_share];
    shares.iter().all(|share| *share >= 0.0).then(|| {
        shares
            .iter()
            .zip(values)
            .map(|(share, value)| share * value)
            .sum()
    })
}

/// How far `at` is from `path`, its ends round.
fn distance(at: [f32; 2], path: &[[f32; 2]]) -> f32 {
    path.windows(2)
        .map(|pair| {
            let [a, b] = [pair[0], pair[1]];
            let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
            let length = dx * dx + dy * dy;
            let t = if length == 0.0 {
                0.0
            } else {
                (((at[0] - a[0]) * dx + (at[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
            };
            (at[0] - (a[0] + dx * t)).hypot(at[1] - (a[1] + dy * t))
        })
        .fold(f32::INFINITY, f32::min)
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
        BatchLease, BuildInput, Drawn, Gpu, GpuFailure, Line, LineAck, Mesh, Outcome, RenderCache,
        RequestId, View,
        limits::{LINE_PIECES, PICTURES, ROUND_POINTS, ROUND_WIDTH},
        stage::{Control, FrameBuf, LineBuf, Step},
        tests::{
            build, cache, filler, filler_for,
            gpu::shared,
            turn::{Rig, answers, earned, half, long, opened, rest, shape, trace, traced},
        },
    };

    const BUDGET: u64 = 64 * 1024 * 1024;
    /// A device's charge at open, worked by hand: 6,001 records of 64 bytes, and the line's slot
    /// of an edge and a core, each 19 vertices of 32 bytes and 60 indices of 4 a point for 2,048
    /// points, and 2 pieces of 32.
    const OPEN: u64 = 6_001 * 64 + 2 * 19 * 2_048 * 32 + 2 * 60 * 2_048 * 4 + 2 * 32;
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
            let listed = buf.picture(SceneId(scene), built.geometry(), None, |list| {
                list.push(filler(0, 0, 1))
            });
            assert_eq!(listed, Ok(true));
        }
        // Fresh ink, born a moment into the hold: at the slot's clock its age is 0.
        let points = [[0.0, 4.0], [8.0, 4.0]];
        let born = [100, 100];
        mesh.hold_line(&points, &born, 4.0)
            .expect("the line builds");
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(Line {
            points: &points,
            born: &born,
            now: 100,
            width: 4.0,
            fade: super::fade(),
        }));
        gpu.write_line(&mesh, &line).expect("the line is written");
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
        // The frame carries no line of its own: the clock the shader reads is the slot's.
        gpu.set_line_clock(100 + 1_500);
        let faded = draw(&mut gpu);
        gpu.clear_line();
        let cleared = draw(&mut gpu);
        assert_eq!(
            lined,
            [BLUE, PINK, BLUE],
            "the second picture over the first, the line's core over both"
        );
        assert_eq!(
            faded, [BLUE; 3],
            "at the fade's end the line draws nothing, from the slot's clock alone"
        );
        assert_eq!(cleared, [BLUE; 3], "a cleared line draws nothing");
        gpu.release_target(target).expect("its own target");
        gpu.release_built(red).expect("its own geometry");
        gpu.release_built(blue).expect("its own geometry");
    }

    /// At a partial fade, the bend's core pixel is blended once, like a straight stretch's:
    /// both read the same colour, and the packer wrote the fade it reads. A second blend at the
    /// joint, or a dropped fade word, would take green from 10 to 15.
    /// Mutation: blend each segment's visit, or pack seven words for eight.
    #[test]
    fn a_bend_paints_its_joint_once_at_a_partial_fade() {
        let _one_at_a_time = shared();
        let mut gpu = software(BUDGET);
        let mut mesh = Mesh::new();
        let points = [[1.0, 4.0], [4.0, 4.0], [4.0, 7.0]];
        // Born 250 ms into the hold, drawn at 1,000: three quarters of a second old, half faded.
        let born = [250, 250, 250];
        mesh.hold_line(&points, &born, 4.0)
            .expect("the line builds");
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(Line {
            points: &points,
            born: &born,
            now: 1_000,
            width: 4.0,
            fade: super::fade(),
        }));
        gpu.write_line(&mesh, &line).expect("the line is written");
        let mut buf = FrameBuf::new();
        buf.set_line(&line);
        let target = gpu.target(8, 8).expect("a target");
        let view = View {
            origin: [0.0, 0.0],
            scale: 1.0,
        };
        assert_eq!(
            gpu.draw(&target, &buf, None, &[], view),
            Ok(Drawn {
                drawn: 0,
                empty: 0,
                unbuilt: 0
            })
        );
        let pixels = gpu.read(&target);
        let bend = pixels[4 * 8 + 4];
        let straight = pixels[4 * 8 + 2];
        assert_eq!(
            bend, straight,
            "the joint is blended as often as a straight stretch"
        );
        // Pink at 128 of 255 over nothing: green is 20 * 128 / 255 = 10.
        assert_eq!(straight[1], 10);
        gpu.release_target(target).expect("its own target");
    }

    /// A refused upload claims nothing and the next line is written at once: the slot forgets
    /// the revision it never drew.
    /// Mutation: keep the revision on a refused write.
    #[test]
    fn a_refused_upload_claims_nothing_and_the_next_line_is_written() {
        let _one_at_a_time = shared();
        let mut gpu = software(BUDGET);
        let paint = Paint {
            rgb: Rgb::try_from(0xFF_00_00).expect("fixture colour"),
            opacity: 1.0,
        };
        let bordered = || Prim::Rect {
            rect: Rect {
                origin: Vec2::new(0.0, 0.0),
                size: Vec2::new(8.0, 8.0),
            },
            radius: 0.0,
            fill: Some(paint),
            border: Some((paint, 1.0)),
        };
        let mut mesh = Mesh::new();
        let view = cache(43, 1, &[bordered(), bordered()]);
        build(&mut BuildInput::new(), &mut mesh, &view).expect("it builds");
        assert!(
            mesh.pieces().len() > LINE_PIECES,
            "more pieces than the line's slot holds"
        );
        let points = [[0.0, 4.0], [8.0, 4.0]];
        let born = [0, 0];
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(Line {
            points: &points,
            born: &born,
            now: 0,
            width: 4.0,
            fade: super::fade(),
        }));
        assert_eq!(gpu.write_line(&mesh, &line), Err(GpuFailure::Budget));
        assert_eq!(gpu.line_ack(), None, "a refused upload claims nothing");
        mesh.hold_line(&points, &born, 4.0)
            .expect("the line builds");
        assert_eq!(gpu.write_line(&mesh, &line), Ok(()));
        assert_eq!(
            gpu.line_ack(),
            Some(LineAck::Drawn {
                revision: line.revision(),
                now: 0
            })
        );
    }

    /// A crossing keeps the strongest ink, not the first drawn: a fresh leg crosses an old one
    /// and the pixel is the old, stronger leg's, equal to a stretch of it alone. First-hit would
    /// keep the fresh one, drawn first.
    /// Mutation: keep the first fragment at a sample, as a stencil does.
    #[test]
    fn a_crossing_keeps_the_strongest_ink_of_its_two_legs() {
        let _one_at_a_time = shared();
        let mut gpu = software(BUDGET);
        let mut mesh = Mesh::new();
        // An X: the first leg is fresh and the second old, and they cross in the middle.
        let points = [[1.0, 4.0], [7.0, 7.0], [1.0, 7.0], [7.0, 4.0]];
        // 1,400 ms into the hold: the first leg is 1,400 ms old, the second 200.
        let born = [0, 0, 1_200, 1_200];
        mesh.hold_line(&points, &born, 4.0)
            .expect("the line builds");
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(Line {
            points: &points,
            born: &born,
            now: 1_400,
            width: 4.0,
            fade: super::fade(),
        }));
        gpu.write_line(&mesh, &line).expect("the line is written");
        let mut buf = FrameBuf::new();
        buf.set_line(&line);
        let target = gpu.target(8, 8).expect("a target");
        let view = View {
            origin: [0.0, 0.0],
            scale: 1.0,
        };
        assert_eq!(
            gpu.draw(&target, &buf, None, &[], view),
            Ok(Drawn {
                drawn: 0,
                empty: 0,
                unbuilt: 0
            })
        );
        let pixels = gpu.read(&target);
        // The crossing at (4, 5.5), and one pixel on each leg alone.
        let crossing = pixels[5 * 8 + 4];
        let old = pixels[6 * 8 + 2];
        let fresh = pixels[4 * 8 + 2];
        assert_eq!(crossing, old, "the crossing is the stronger leg's ink");
        assert_ne!(crossing, fresh, "not the leg drawn first");
        gpu.release_target(target).expect("its own target");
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
        let born = vec![0; ROUND_POINTS];
        let mut mesh = Mesh::new();
        mesh.hold_line(&zigzag, &born, ROUND_WIDTH)
            .expect("a line at the caps builds");
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(Line {
            points: &zigzag,
            born: &born,
            now: 0,
            width: ROUND_WIDTH,
            fade: super::fade(),
        }));
        gpu.write_line(&mesh, &line).expect("and fits the slot");
        assert_eq!(
            (gpu.line_len(), gpu.charged()),
            (u32::try_from(mesh.indices().len()).expect("indices"), OPEN),
            "the slot draws every index, and the write charged nothing"
        );
        let over = vec![[0.0, 0.0]; ROUND_POINTS + 1];
        assert!(
            mesh.hold_line(&over, &vec![0; ROUND_POINTS + 1], ROUND_WIDTH)
                .is_err(),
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
            let listed = buf.picture(SceneId(scene), view.id(), None, |list| {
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

    /// The same line at a moved clock draws at the new clock, and the stage rebuilds nothing:
    /// the slot's record carries the clock, the mesh and its upload stay.
    /// Mutation: fold the clock into the line's revision, or draw at the buffer's clock.
    #[test]
    fn a_clock_only_change_draws_at_the_new_clock_without_rebuilding_the_line() {
        let (mut rig, host, _) = opened();
        let one = shape(1);
        let mut line = LineBuf::with_capacity(ROUND_POINTS);
        line.set(Some(super::line()));
        send(&rig, host, &[&one], &line, None);
        rig.turn();
        let first = slot(&mut rig);
        line.set_clock(super::NOW + 500);
        trace();
        send(&rig, host, &[&one], &line, None);
        rig.turn();
        let steps = traced();
        let ack = rig.stage.direct().0.line_ack();
        rig.reports();
        assert!(first > 0, "the first line is built");
        assert!(
            steps.contains(&Step::Present),
            "the frame is drawn: a clock alone still presents"
        );
        assert_eq!(
            steps.iter().filter(|step| **step == Step::Line).count(),
            0,
            "a clock-only change rebuilds nothing"
        );
        assert_eq!(
            ack,
            Some(LineAck::Drawn {
                revision: 1,
                now: super::NOW + 500
            }),
            "the slot keeps its revision and draws at the new clock"
        );
    }

    #[test]
    fn the_line_stays_through_a_barrier_until_it_is_cleared_or_the_host_retires() {
        let (mut rig, host, _) = opened();
        rig.warm.store(true, std::sync::atomic::Ordering::Release);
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
            born: &super::BORN[..2],
            now: super::NOW,
            width: 4.0,
            fade: super::fade(),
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
