//! The backing cards: a picture carries its own card through every list it enters, only a
//! change moves the stage's slot, and the mesh builds them for the draws under each picture.

use std::time::Instant;

use kumochi_protocol::message::SceneId;
use kumochi_scene::{
    GlobalBudget, SceneView,
    display::Paint,
    geom::{Rect, Vec2},
    layout::CardRect,
    theme::{PLATE_LINE_OPACITY, PLATE_OPACITY, Theme},
};
use kumochi_shell_core::presenter::{Backing, Stage};

use super::{filler, fixture};
use crate::{
    FrameBuf, GeometryId, Mesh, Outcome, Stager,
    limits::{BACKING_CARDS, BACKING_INDICES, BACKING_PIECES, BACKING_VERTICES},
    record,
    stage::{Card, Carded, Show, overlaps},
};

fn paint() -> Paint {
    Paint::from(Theme::default().surface).faded(PLATE_OPACITY)
}

fn line() -> Paint {
    Paint::from(Theme::default().line).faded(PLATE_LINE_OPACITY)
}

/// The card a picture at `x` was placed in.
fn placed(x: f32) -> CardRect {
    CardRect(Rect {
        origin: Vec2::new(x, 0.0),
        size: Vec2::new(40.0, 20.0),
    })
}

/// Corner segments at `radius`, as the scene's tolerance counts them.
fn segments(radius: f32) -> u32 {
    u32::try_from(kumochi_scene::display::corner_segments(f64::from(radius))).unwrap_or(u32::MAX)
}

/// The card at `x` as the stage keeps it: origin and size.
fn card_at(x: f32) -> [f32; 4] {
    let CardRect(rect) = placed(x);
    [rect.origin.x, rect.origin.y, rect.size.x, rect.size.y]
}

fn card(x: f32) -> Card {
    let CardRect(rect) = placed(x);
    Card {
        rect: [rect.origin.x, rect.origin.y, rect.size.x, rect.size.y],
        radius: 12.0,
        segments: segments(12.0),
        color: crate::input::color(paint()),
        line: crate::input::color(line()),
    }
}

/// A frame of one picture a listing, the first `backed` of them carrying a card.
fn frame(backed: &[bool]) -> FrameBuf {
    let mut buf = FrameBuf::new();
    for (at, backed) in backed.iter().enumerate() {
        let scene = SceneId(u64::try_from(at).expect("a small place") + 1);
        let x = f32::from(u16::try_from(at).expect("a small place")) * 60.0;
        let card = backed.then(|| Carded {
            card: card_at(x),
            backing: Some(card(x)),
        });
        let listed = buf.picture(scene, GeometryId(scene.0), None, card, None, |list| {
            list.push(filler(0, 0, 1))
        });
        assert_eq!(listed, Ok(true));
    }
    buf
}

#[test]
fn a_picture_carries_its_backing_and_keeps_it_exactly_as_long_as_it_lasts() {
    let now = Instant::now();
    let buf = frame(&[true, false, true]);
    assert_eq!(
        buf.backings(),
        [Some(card(0.0)), Some(card(120.0)), None, None],
        "one card a backed picture, in picture order"
    );
    let mut show = Show::new();
    show.compose(&buf, now, |_| crate::stage::Geometry::Built);
    show.adopt();
    assert_eq!(show.shown().backings(), buf.backings(), "carried whole");
    let keep = [Some(SceneId(3)), None, None, None];
    assert!(show.keep(&keep, None, now), "two pictures left");
    assert_eq!(
        show.shown().backings(),
        [Some(card(120.0)), None, None, None],
        "a picture that left takes its card, and no other stays"
    );
}

#[test]
fn the_stage_overlap_is_the_scenes_own_rect_test() {
    let rects = [
        [0.0, 0.0, 10.0, 10.0],
        [5.0, 5.0, 10.0, 10.0],
        [10.0, 0.0, 10.0, 10.0],
        [-20.0, -20.0, 1.0, 1.0],
        [-5.0, 2.0, 4.0, 4.0],
    ];
    let card = |[x, y, w, h]: [f32; 4]| {
        CardRect(Rect {
            origin: Vec2::new(x, y),
            size: Vec2::new(w, h),
        })
    };
    for a in rects {
        for b in rects {
            assert_eq!(
                overlaps(a, b),
                card(a).0.intersects(card(b).0),
                "{a:?} against {b:?}"
            );
        }
    }
}

#[test]
fn a_plate_draws_under_its_card_and_a_picture_with_no_card_keeps_none() {
    let plate = card(0.0);
    let mut buf = FrameBuf::new();
    let listed = buf.picture(
        SceneId(1),
        GeometryId(1),
        None,
        Some(Carded {
            card: card_at(0.0),
            backing: Some(plate),
        }),
        None,
        |list| list.push(filler(0, 0, 1)),
    );
    assert_eq!(listed, Ok(true));
    assert!(
        buf.plate_draws(&buf.pictures()[0]),
        "a plate with nothing older under its card draws"
    );
    let mut unbacked = FrameBuf::new();
    let listed = unbacked.picture(
        SceneId(1),
        GeometryId(1),
        None,
        Some(Carded {
            card: card_at(0.0),
            backing: None,
        }),
        None,
        |list| list.push(filler(0, 0, 1)),
    );
    assert_eq!(listed, Ok(true));
    assert!(
        !unbacked.plate_draws(&unbacked.pictures()[0]),
        "a card with no plate under it draws none"
    );
}

#[test]
fn a_screen_scale_leaves_a_plates_card_and_rule_alone() {
    let mut buf = FrameBuf::new();
    for scene in 1..=2 {
        let x = f32::from(u16::try_from(scene - 1).expect("a small place")) * 20.0;
        let listed = buf.picture(
            SceneId(scene),
            GeometryId(scene),
            None,
            Some(Carded {
                card: card_at(x),
                backing: Some(card(x)),
            }),
            Some(0.5),
            |list| list.push(filler(0, 0, 1)),
        );
        assert_eq!(listed, Ok(true));
    }
    let [first, second] = buf.pictures() else {
        panic!("two pictures")
    };
    assert_eq!(
        (first.screen, first.card),
        (Some(0.5), Some(card_at(0.0))),
        "the scale and the card both survive"
    );
    assert!(buf.plate_draws(first), "the first plate draws");
    assert!(
        !buf.plate_draws(second),
        "a scale does not let the second plate cover the first"
    );
}

#[test]
fn no_backing_is_no_card_at_the_stage() {
    let buf = frame(&[false, false]);
    assert_eq!(buf.backings(), [None; 4]);
}

#[test]
fn the_backing_mesh_builds_a_fill_and_a_line_a_card() {
    let mut mesh = Mesh::cards();
    let ranges = mesh
        .hold_backing([card(0.0), card(60.0)].into_iter())
        .expect("two cards build");
    assert_eq!(mesh.pieces().len(), 4, "two pieces a card");
    assert_ne!(mesh.vertices(), []);
    let counts: Vec<u32> = ranges.iter().flatten().map(|(_, count)| *count).collect();
    assert_eq!(counts.len(), 2, "a range a card");
    assert_eq!(
        usize::try_from(counts.iter().sum::<u32>()).expect("small"),
        mesh.indices().len(),
        "the ranges cover every index"
    );
    let four = (0..BACKING_CARDS)
        .map(|slot| card(f32::from(u16::try_from(slot).expect("a slot fits u16")) * 60.0));
    mesh.hold_backing(four).expect("four cards build");
    assert!(
        mesh.vertices().len() <= BACKING_VERTICES && mesh.indices().len() <= BACKING_INDICES,
        "the most cards fit the slot"
    );
    let odd = [
        Card {
            rect: [0.0, 0.0, -6.0, f32::NAN],
            radius: f32::NAN,
            segments: 0,
            color: card(0.0).color,
            line: card(0.0).line,
        },
        Card {
            rect: [0.0, 0.0, 6.0, 4.0],
            radius: 12.0,
            segments: segments(12.0),
            color: card(0.0).color,
            line: card(0.0).line,
        },
    ];
    let ranges = mesh.hold_backing(odd.into_iter()).expect("odd cards build");
    assert_eq!(ranges[0], None, "a card that isn't finite draws nothing");
    assert!(ranges[1].is_some(), "a card smaller than its radius clamps");
}

/// Mutations: no line; a line outside the card; a line under the fill.
#[test]
fn a_cards_line_runs_one_pixel_inside_its_edge_over_its_fill() {
    let mut mesh = Mesh::cards();
    let card = card(0.0);
    mesh.hold_backing(std::iter::once(card))
        .expect("the card builds");
    let colors: Vec<_> = mesh.pieces().iter().map(|piece| piece.color).collect();
    assert_eq!(colors, [card.color, card.line], "the fill, then its line");
    let [x, y, width, height] = card.rect;
    let depths = mesh
        .vertices()
        .iter()
        .filter(|vertex| vertex.piece == 1)
        .map(|vertex| {
            let [px, py] = vertex.at;
            (px - x)
                .min(py - y)
                .min(x + width - px)
                .min(y + height - py)
        });
    let (mut outer, mut inner) = (f32::MAX, f32::MAX);
    for (at, depth) in depths.enumerate() {
        let side = if at % 2 == 0 { &mut outer } else { &mut inner };
        *side = side.min(depth);
    }
    assert!(outer.abs() < 1e-4, "the line starts at the edge: {outer}");
    assert!((inner - 1.0).abs() < 1e-4, "and ends a pixel in: {inner}");
}

#[test]
fn the_backing_mesh_reserves_only_a_card_set() {
    let cards = Mesh::cards();
    assert_eq!(cards.reserved(), Mesh::CARDS_BYTES);
    assert!(
        cards.reserved()
            <= BACKING_VERTICES * size_of::<crate::stage::Vertex>()
                + BACKING_INDICES * size_of::<u32>()
                + BACKING_PIECES * size_of::<crate::stage::Piece>()
                + size_of::<Mesh>(),
        "no range tables and no picture geometry: {} bytes",
        cards.reserved()
    );
    const {
        assert!(
            Mesh::CARDS_BYTES < Mesh::BYTES / 100,
            "a card set is a hundredth of a picture mesh at most"
        );
    };
    let mut released = cards;
    released.release();
    assert_eq!(
        released.reserved(),
        size_of::<Mesh>(),
        "a cold stage holds none"
    );
    released.reserve();
    assert_eq!(
        released.reserved(),
        Mesh::CARDS_BYTES,
        "and the next open remakes it"
    );
}

#[test]
fn a_composed_picture_earns_its_backing_only_when_presented() {
    let now = Instant::now();
    let buf = frame(&[true]);
    let mut show = Show::new();
    let outcomes = show.compose(&buf, now, |_| crate::stage::Geometry::Absent);
    assert_eq!(outcomes[0], Some(Outcome::Dropped));
    show.adopt();
    assert_eq!(
        show.shown().backings(),
        [None; 4],
        "a picture that didn't draw keeps no card"
    );
}

fn backing() -> Backing {
    Backing {
        card: CardRect(Rect {
            origin: Vec2::new(0.0, 0.0),
            size: Vec2::new(80.0, 60.0),
        }),
        surface: Theme::default().surface,
        line: Theme::default().line,
        radius: 12.0,
    }
}

/// Records `view` with a backing and answers the opacity of the one card listed and of its line, if
/// any.
fn listed_opacity(view: &SceneView) -> Option<[f32; 2]> {
    let frame = fixture::sample(view);
    let mut cache = Stager::new().stage(view);
    let mut buf = FrameBuf::new();
    let backing = backing();
    record(
        &mut buf,
        SceneId(1),
        None,
        Some(backing),
        Some(backing.card),
        &frame,
        &mut *cache,
    )
    .expect("it records");
    let cards: Vec<_> = buf
        .backings()
        .iter()
        .flatten()
        .map(|card| [card.color.opacity, card.line.opacity])
        .collect();
    assert!(cards.len() <= 1, "one picture lists one card");
    cards.first().copied()
}

#[test]
fn a_card_fades_with_its_diagram_s_ink_and_not_unrelated_art() {
    let steps = |opacity: f32| {
        vec![format!(
            r#"{{"id":"a","put":[{{"diagram":{{"id":"d","opacity":{opacity}}}}},{{"node":{{"id":"n","in":"d","label":"N"}}}},{{"shape":{{"id":"s","kind":"rect","box":[0,0,10,10]}}}}]}}"#
        )]
    };
    let dark = fixture::view("s", &steps(0.0), &mut GlobalBudget::default());
    assert_eq!(
        listed_opacity(&dark),
        None,
        "an invisible diagram earns no card, however visible the unrelated art is"
    );
    let half = fixture::view("s", &steps(0.5), &mut GlobalBudget::default());
    let listed = listed_opacity(&half).expect("a half-visible diagram is backed");
    for (opacity, whole) in listed.into_iter().zip([PLATE_OPACITY, PLATE_LINE_OPACITY]) {
        assert!(
            (opacity - whole / 2.0).abs() < 1e-4,
            "the diagram's ink fades the card and its line, not the opaque rectangle: {opacity}"
        );
    }
    let mixed = fixture::view(
        "s",
        &[r#"{"id":"a","put":[{"diagram":{"id":"d","opacity":0}},{"node":{"id":"n","in":"d","label":"N"}},{"table":{"id":"t","cols":["A"]}},{"diagram":{"id":"inner","in":"t"}},{"node":{"id":"m","in":"inner","label":"M"}}]}"#.to_owned()],
        &mut GlobalBudget::default(),
    );
    assert_eq!(
        listed_opacity(&mixed),
        None,
        "a diagram nested under a table is not the standalone root, so its ink doesn't count"
    );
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
        BuildInput, Color, Drawn, Gpu, Mesh, RenderCache, View,
        stage::{Card, Carded, FrameBuf},
        tests::{build, cache, filler, gpu::shared},
    };

    const BUDGET: u64 = 64 * 1024 * 1024;
    /// The ink's red, the plate's green and its line's blue, as `[B, G, R, A]`.
    const RED: [u8; 4] = [0x00, 0x00, 0xFF, 0xFF];
    const GREEN: [u8; 4] = [0x00, 0xFF, 0x00, 0xFF];
    const BLUE: [u8; 4] = [0xFF, 0x00, 0x00, 0xFF];
    /// A pixel nothing painted.
    const NONE: [u8; 4] = [0; 4];

    /// The plate a picture of the test carries, green over the whole target.
    fn plate() -> Card {
        Card {
            rect: [0.0, 0.0, 8.0, 8.0],
            radius: 0.0,
            segments: 0,
            color: Color {
                rgb: 0x00_FF_00,
                opacity: 1.0,
            },
            line: Color {
                rgb: 0x00_00_FF,
                opacity: 1.0,
            },
        }
    }

    /// Geometry `id`: one opaque `w` by `h` square of `rgb` at the origin.
    fn square(mesh: &mut Mesh, id: u64, rgb: u32, [w, h]: [f32; 2]) -> RenderCache {
        let fill = Paint {
            rgb: Rgb::try_from(rgb).expect("fixture colour"),
            opacity: 1.0,
        };
        let square = Prim::Rect {
            rect: Rect {
                origin: Vec2::new(0.0, 0.0),
                size: Vec2::new(w, h),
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
    fn a_plate_draws_under_its_picture_and_a_cleared_one_draws_nothing() {
        let _one_at_a_time = shared();
        let mut gpu = Gpu::software(BUDGET).expect("Direct3D 12's software adapter");
        let mut mesh = Mesh::new();
        let red = square(&mut mesh, 41, 0xFF_00_00, [4.0, 4.0]);
        // The upload comes before the plate rebuilds the mesh.
        let red_built = gpu.upload(&mesh, None).expect("it uploads");
        let mut buf = FrameBuf::new();
        let card = [0.0, 0.0, 8.0, 8.0];
        let listed = buf.picture(
            SceneId(1),
            red.id(),
            None,
            Some(Carded {
                card,
                backing: Some(plate()),
            }),
            None,
            |list| list.push(filler(0, 0, 1)),
        );
        assert_eq!(listed, Ok(true));
        let mut plates = Mesh::cards();
        let ranges = plates
            .hold_backing([plate()].into_iter())
            .expect("the card builds");
        gpu.write_backing(&plates, &ranges)
            .expect("the card is written");
        let target = gpu.target(8, 8).expect("a target");
        let view = View {
            origin: [0.0, 0.0],
            scale: 1.0,
        };
        let draw = |gpu: &mut Gpu| {
            let drawn = gpu.draw(&target, &buf, None, &[&red_built], view);
            assert_eq!(
                drawn,
                Ok(Drawn {
                    drawn: 1,
                    empty: 0,
                    unbuilt: 0
                })
            );
            let pixels = gpu.read(&target);
            [[1, 1], [6, 6], [7, 7]].map(|[x, y]| pixels[y * 8 + x])
        };
        let backed = draw(&mut gpu);
        gpu.clear_backing();
        let cleared = draw(&mut gpu);
        assert_eq!(
            backed,
            [RED, GREEN, BLUE],
            "the ink over its plate, and the plate's line at its edge"
        );
        assert_eq!(cleared, [RED, NONE, NONE], "a cleared plate draws nothing");
        gpu.release_target(target).expect("its own target");
        gpu.release_built(red_built).expect("its own geometry");
    }
}
