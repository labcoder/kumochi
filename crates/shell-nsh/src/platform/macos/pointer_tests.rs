use std::sync::Arc;

use kumochi_protocol::message::{DockEdge, DockPosition, GestureId, Permille};
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::platform::macos::keys::MacKeys;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{
    Action, DisplayTop, DockArea, Hit, TextSize, Widths,
};
use kumochi_shell_core::presence::role::Capability;
use kumochi_shell_core::presence::wanted::PeekEvent;
use kumochi_shell_core::voice::gates::CutView;

use kumochi_shell_core::escape::SpeechEscapeOwner;

use super::*;
use crate::platform::shell::pointer::{PullInput, QUEUED_CHECKS};
use crate::platform::shell::{HoldKey, Pick};
use crate::platform::shortcut::tests::Ratchet;
use crate::ui::kumo::pull_body;

const AWAY: fn() -> bool = || false;
const HELD: fn() -> bool = || true;
const ENTERED: Option<Told> = Some(Told::Entered);
const LEFT: Option<Told> = Some(Told::Left);
const CLICKED: Option<Told> = Some(Told::Clicked);
const MOVED: Option<Told> = Some(Told::Moved);
/// On the left side, halfway down.
const SIDE: [i32; 2] = [5, 450];

/// What the pump is told, for comparing.
#[derive(Debug, PartialEq, Eq)]
enum Told {
    Entered,
    Left,
    Clicked,
    Retry(u64),
    Tapped,
    /// The bar's preview moved or ended.
    Moved,
    Dropped {
        from: Position,
        position: DockPosition,
        stamp: u64,
    },
}

fn told(event: Option<NativeEvent>) -> Option<Told> {
    event.map(|event| match event {
        NativeEvent::Pointer(PeekEvent::HoverEntered) => Told::Entered,
        NativeEvent::Pointer(PeekEvent::HoverLeft) => Told::Left,
        NativeEvent::Pointer(PeekEvent::BarTapped) => Told::Tapped,
        NativeEvent::PeekClicked => Told::Clicked,
        NativeEvent::Picked(Pick::Retry(id)) => Told::Retry(id),
        NativeEvent::BarReleased {
            from,
            position,
            stamp,
        } => Told::Dropped {
            from,
            position,
            stamp,
        },
        _ => panic!("only hover, clicks and drops are told"),
    })
}

fn heard(heard: Option<Heard>) -> Option<Told> {
    match heard? {
        Heard::Told(event) => told(Some(event)),
        Heard::Drag(Dragged::Still) => None,
        Heard::Drag(Dragged::Previewed | Dragged::Lost) => Some(Told::Moved),
        Heard::Drag(Dragged::Clicked(click)) => told(click),
        Heard::Drag(Dragged::Dropped { told: event, stamp }) => {
            let told = told(Some(event));
            assert!(
                matches!(told, Some(Told::Dropped { stamp: own, .. }) if own == stamp),
                "a drop awaits its own replay"
            );
            told
        }
    }
}

impl Pointer {
    fn at(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Told> {
        heard(self.on(contact, holds_peek))
    }

    fn to(&mut self, g: Option<DockGeometry>, at: Option<[i32; 2]>) -> Option<Told> {
        told(self.set(g, native::show(g).unwrap().0, at, AWAY))
    }

    fn held_to(&mut self, g: Option<DockGeometry>, at: Option<[i32; 2]>) -> Option<Told> {
        told(self.set(g, native::show(g).unwrap().0, at, HELD))
    }
}
/// On the band, in the corridor, on the card, and right of the band at rest.
const BAND: [i32; 2] = [700, 10];
const CORRIDOR: [i32; 2] = [700, 40];
const CARD: [i32; 2] = [720, 110];
const BESIDE: [i32; 2] = [800, 10];

/// The top-centre dock on a 1440 by 900 work area at 1x: band 672..768 by 0..24, corridor
/// 672..768 by 0..64, card 550..890 by 64..156.
fn placed(visibility: Visibility) -> DockGeometry {
    DockGeometry::new(
        Position::TopCenter,
        [0, 0, 1440, 900],
        1.0,
        Some(visibility),
    )
    .expect("a geometry")
}

fn pointer(visibility: Visibility) -> Pointer {
    let mut pointer = Pointer::default();
    assert_eq!(pointer.to(Some(placed(visibility)), None), None);
    pointer
}

#[test]
fn the_mask_matches_the_shared_rows_including_every_card_corner() {
    for (scale, area) in [(1.0, [0, 0, 1440, 900]), (2.0, [0, 0, 2880, 1800])] {
        for position in [
            Position::TopCenter,
            Position::MiddleLeft,
            Position::BottomRight,
        ] {
            for visibility in [Visibility::Rest, Visibility::Open] {
                let g = DockGeometry::new(position, area, scale, Some(visibility)).unwrap();
                let regions = Regions::requested(Some(&g));
                let [x, y, width, height] = g.proxy;
                let bounds = regions.bounds.expect("visible mask");
                let mut painted = vec![false; usize::try_from(width + 2).unwrap()];
                for row in y - 1..=y + height {
                    painted.fill(false);
                    for [left, right] in regions.spans(&g, row) {
                        assert!(
                            contains(bounds, [left, row]) && contains(bounds, [right - 1, row])
                        );
                        let at = |v| usize::try_from(v - x + 1).unwrap();
                        painted[at(left)..at(right)].fill(true);
                    }
                    for (offset, &owned) in painted.iter().enumerate() {
                        let at = [x + i32::try_from(offset).unwrap() - 1, row];
                        assert_eq!(
                            owned,
                            g.input_shapes().hit(at, visibility).is_some(),
                            "{position:?} {visibility:?} at {at:?}, scale {scale}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_tracking_notice_checks_the_live_point_not_the_rectangle_it_crossed() {
    let mut pointer = pointer(Visibility::Open);
    let corner = [550, 64];
    native::AT.set(Some(corner));
    assert_eq!(pointer.at(Contact::Tracking, AWAY), None);
    native::AT.set(Some(CARD));
    assert_eq!(pointer.at(Contact::Tracking, AWAY), ENTERED);
    native::AT.set(Some(corner));
    assert_eq!(pointer.at(Contact::Tracking, AWAY), LEFT);
    native::AT.set(None);
}

#[test]
fn the_mask_changes_without_resizing_the_input_window() {
    for scale in [1.0, 2.0] {
        for position in [
            Position::TopCenter,
            Position::BottomRight,
            Position::MiddleLeft,
        ] {
            let mut g =
                DockGeometry::new(position, WITH_MENU, scale, Some(Visibility::Open)).unwrap();
            let open = Regions::requested(Some(&g));
            let [x, y, width, height] = g.shapes.card().rect;
            let card = [x + width / 2, y + height / 2];
            let painted = |regions: Regions, g: &DockGeometry| {
                regions
                    .spans(g, card[1])
                    .any(|[l, r]| (l..r).contains(&card[0]))
            };
            assert!(painted(open, &g));
            g.visibility = Some(Visibility::Rest);
            let rest = Regions::requested(Some(&g));
            assert!(!painted(rest, &g));
            assert_eq!(rest.bounds, open.bounds, "only the pixels change");
            g.visibility = Some(Visibility::Open);
            g.panel = Some(1);
            let grown = Regions::requested(Some(&g));
            assert!(!painted(grown, &g));
            assert_eq!(grown.bounds, open.bounds);
        }
    }
}

#[test]
fn a_stationary_point_loses_the_card_when_the_mask_shrinks() {
    let mut pointer = Pointer::default();
    let open = placed(Visibility::Open);
    let grown = DockGeometry {
        panel: Some(1),
        ..open
    };
    assert_eq!(pointer.to(Some(open), Some(CARD)), ENTERED);
    assert_eq!(pointer.to(Some(grown), Some(CARD)), LEFT);
    assert_eq!(pointer.regions.spans(&grown, CARD[1]).next(), None);
    assert_eq!(pointer.to(Some(open), Some(CARD)), ENTERED);
    assert_eq!(pointer.to(None, Some(CARD)), LEFT);
    assert_eq!(pointer.regions.bounds, None);
}

/// The top-centre bar let go where it stays, under `stamp`.
fn dropped(stamp: u64) -> Told {
    Told::Dropped {
        from: Position::TopCenter,
        position: DockPosition::TopCenter,
        stamp,
    }
}

/// The pump replays the drop the pointer waits on.
fn replayed(pointer: &mut Pointer) {
    let stamp = pointer
        .rules
        .awaiting_replay()
        .expect("a drop awaits replay");
    assert!(pointer.rules.settle(stamp));
}

fn click(pointer: &mut Pointer, down: [i32; 2], up: [i32; 2]) -> Option<Told> {
    assert_eq!(pointer.at(Contact::Down(down), AWAY), None);
    pointer.at(Contact::Up(up), AWAY)
}

#[test]
fn the_pointer_owns_the_band_at_rest_and_the_open_corridor_and_card_unless_a_panel_grew() {
    let band = Some([672, 0, 96, 24]);
    assert_eq!(owned(&placed(Visibility::Rest)), [band, None, None]);
    assert_eq!(
        owned(&placed(Visibility::Open)),
        [Some([672, 0, 96, 64]), None, Some([550, 64, 340, 92])]
    );
    let grown = DockGeometry {
        panel: Some(3),
        ..placed(Visibility::Open)
    };
    assert_eq!(owned(&grown), [band, None, None]);
    let hidden = DockGeometry {
        visibility: None,
        ..placed(Visibility::Open)
    };
    assert_eq!(owned(&hidden), [None; 3]);
}

const WITH_MENU: DockArea = DockArea {
    work: [72, 24, 1928, 1100],
    top: Some(DisplayTop {
        width: 2000,
        cutout: None,
    }),
    text: TextSize::USUAL,
    taller: 0,
    widths: Widths::USUAL,
};

#[test]
fn the_menu_keeps_all_but_the_mark_and_the_open_corridor_resumes_below_it() {
    let mark = Some([968, 0, 64, 6]);
    let mut g =
        DockGeometry::new(Position::TopCenter, WITH_MENU, 1.0, Some(Visibility::Rest)).unwrap();
    assert_eq!(owned(&g), [mark, None, None]);
    g.visibility = Some(Visibility::Open);
    assert_eq!(
        owned(&g),
        [mark, Some([952, 24, 96, 40]), Some([830, 64, 340, 92])]
    );
    let regions = Regions::requested(Some(&g));
    assert_eq!(regions.spans(&g, 0).collect::<Vec<_>>(), [[968, 1032]]);
    assert_eq!(regions.spans(&g, 23).next(), None);
    // Kumo's columns are the corridor's own there, so the row is told for both.
    assert_eq!(regions.spans(&g, 24).collect::<Vec<_>>(), [[952, 1048]; 2]);
    let mut pointer = Pointer::default();
    assert_eq!(pointer.to(Some(g), Some([1000, 0])), ENTERED);
    for point in [[967, 1], [1032, 1], [1000, 6], [1000, 23]] {
        assert_eq!(pointer.target(point), None);
    }
    assert_eq!(click(&mut pointer, [1000, 24], [1000, 24]), CLICKED);
}

#[test]
fn a_half_point_camera_edge_expands_the_window_not_the_hover_or_click_rows() {
    let area = DockArea {
        work: [0, 76, 3456, 2158],
        top: Some(DisplayTop {
            width: 3456,
            cutout: Some([1341, 2115, 64]),
        }),
        ..DockArea::default()
    };
    let g = DockGeometry::new(Position::TopCenter, area, 2.0, Some(Visibility::Open)).unwrap();
    let regions = Regions::requested(Some(&g));
    assert_eq!(regions.approach, Some([1309, 0, 838, 76]));
    assert_eq!(regions.bounds, Some([1308, 0, 840, 440]));
    assert_eq!(regions.spans(&g, 0).next(), None);
    assert_eq!(regions.spans(&g, 64).collect::<Vec<_>>(), [[1664, 1792]]);
}

#[test]
fn approaching_either_side_of_the_cutout_reveals_the_peek_without_taking_menu_clicks() {
    for menu in [0, 76] {
        let area = DockArea {
            work: [0, menu, 2880, 1800 - menu],
            top: Some(DisplayTop {
                width: 2880,
                cutout: Some([1300, 1580, 64]),
            }),
            ..DockArea::default()
        };
        let mut g =
            DockGeometry::new(Position::TopCenter, area, 2.0, Some(Visibility::Rest)).unwrap();
        let mut pointer = Pointer::default();
        assert_eq!(pointer.to(Some(g), None), None);
        for (edge, outside) in [([1268, 0], [1267, 0]), ([1611, 0], [1612, 0])] {
            assert_eq!(pointer.at(Contact::Moved(edge), AWAY), ENTERED);
            let covering = pointer
                .regions
                .panels()
                .filter_map(|(rect, input)| {
                    rect.is_some_and(|rect| contains(rect, edge))
                        .then_some(input)
                })
                .collect::<Vec<_>>();
            assert_eq!(covering, [PanelInput::HoverOnly]);
            assert!(contains(pointer.regions.bounds.unwrap(), edge));
            assert_eq!(pointer.regions.spans(&g, edge[1]).next(), None);
            assert_eq!(pointer.target(edge), None);
            assert_eq!(pointer.at(Contact::Moved(outside), AWAY), LEFT);
        }
        let shoulder = [1299, 0];
        assert_eq!(pointer.to(Some(g), Some(shoulder)), ENTERED);
        g.visibility = Some(Visibility::Open);
        assert_eq!(pointer.to(Some(g), Some(shoulder)), None);
        assert_eq!(pointer.at(Contact::Moved([1299, 64]), AWAY), None);
        assert_eq!(pointer.at(Contact::Moved([1440, 64]), AWAY), None);
        assert_eq!(pointer.target([1440, 64]).map(|p| p.hit), Some(Hit::Bar));
        assert_eq!(click(&mut pointer, [1376, 65], [1375, 65]), None);
        assert_eq!(pointer.at(Contact::Moved([1580, 0]), AWAY), None);
        assert_eq!(pointer.target([1580, 0]), None);
        assert_eq!(pointer.at(Contact::Moved([1580, 76]), AWAY), LEFT);
        assert_eq!(pointer.at(Contact::Moved(shoulder), AWAY), ENTERED);
        let mut regions = native::show(Some(g)).unwrap().0;
        regions.approach = None;
        assert_eq!(
            told(pointer.set(Some(g), regions, Some(shoulder), AWAY)),
            LEFT
        );
        assert_eq!(pointer.at(Contact::Moved(shoulder), AWAY), None);
        assert_eq!(pointer.to(Some(g), Some(shoulder)), ENTERED);
        assert_eq!(pointer.to(None, Some(shoulder)), LEFT);
        assert_eq!(pointer.at(Contact::Moved(shoulder), AWAY), None);
        for position in [Position::TopLeft, Position::BottomCenter] {
            let other = DockGeometry::new(position, area, 2.0, Some(Visibility::Rest)).unwrap();
            assert_eq!(pointer.to(Some(other), Some(shoulder)), None);
        }
    }
}

/// A display an odd number of points wide has no whole point at its middle, so the bar under
/// the housing sits half a point from it, and the housing's sides still reveal its peek.
/// Mutation: take the bar for the centred one only where its middle is the display's.
#[test]
fn the_cutouts_sides_reveal_the_peek_on_a_display_an_odd_number_of_points_wide() {
    let area = DockArea {
        work: [0, 76, 2882, 1724],
        top: Some(DisplayTop {
            width: 2882,
            cutout: Some([1300, 1582, 64]),
        }),
        ..DockArea::default()
    };
    let g = DockGeometry::new(Position::TopCenter, area, 2.0, Some(Visibility::Rest)).unwrap();
    assert_eq!(approach(&g), Some([1268, 0, 346, 76]));
    let mut pointer = Pointer::default();
    assert_eq!(pointer.to(Some(g), None), None);
    for (edge, outside) in [([1268, 0], [1267, 0]), ([1613, 0], [1614, 0])] {
        assert_eq!(pointer.at(Contact::Moved(edge), AWAY), ENTERED);
        assert_eq!(pointer.at(Contact::Moved(outside), AWAY), LEFT);
    }
    let beside = DockGeometry::new(Position::TopLeft, area, 2.0, Some(Visibility::Rest)).unwrap();
    assert_eq!(approach(&beside), None);
}

#[test]
fn the_rectangle_fallback_refuses_a_partial_mask_but_allows_intentionally_absent_panels() {
    let area = DockArea {
        work: [0, 76, 2880, 1724],
        top: Some(DisplayTop {
            width: 2880,
            cutout: Some([1300, 1580, 64]),
        }),
        ..DockArea::default()
    };
    let g = DockGeometry::new(Position::TopCenter, area, 2.0, Some(Visibility::Open)).unwrap();
    let wanted = Regions::requested(Some(&g));
    assert!(wanted.accepts_rectangles(&wanted));
    let mut partial = wanted;
    assert!(partial.clicks[2].take().is_some(), "the open card");
    assert!(!wanted.accepts_rectangles(&partial));
    let mut partial = wanted;
    assert_eq!(partial.approach.take(), Some([1268, 0, 344, 76]));
    assert!(!wanted.accepts_rectangles(&partial));
    let absent = Regions::requested(None);
    assert!(absent.accepts_rectangles(&absent));
}

#[test]
#[should_panic(expected = "Mac display scale must be a positive integer")]
fn the_input_frame_cannot_round_to_whole_points_with_a_fractional_scale() {
    whole_points([0, 0, 64, 6], 1.5);
}

#[test]
fn a_hidden_or_misframed_panel_cannot_synthesize_hover_beside_a_live_card() {
    let g = DockGeometry::new(Position::TopCenter, WITH_MENU, 1.0, Some(Visibility::Open)).unwrap();
    let [mark, corridor, card] = owned(&g);
    let frame = |rect: Option<[i32; 4]>| dock::frame(rect.unwrap(), 1.0, 1124.0).unwrap();
    let regions = Regions {
        clicks: [
            confirmed(mark, frame(mark), Some(frame(corridor))),
            confirmed(corridor, frame(corridor), None),
            confirmed(card, frame(card), Some(frame(card))),
        ],
        approach: None,
        kumo: None,
        bounds: None,
    };
    let mut pointer = Pointer::default();
    assert_eq!(pointer.to(Some(g), Some([1000, 2])), ENTERED);
    assert_eq!(
        told(pointer.set(Some(g), regions, Some([1000, 2]), AWAY)),
        LEFT
    );
    assert_eq!(
        told(pointer.set(Some(g), regions, Some([1000, 32]), AWAY)),
        None
    );
    assert_eq!(pointer.at(Contact::Moved([1000, 2]), AWAY), None);
    assert_eq!(pointer.at(Contact::Moved([1000, 85]), AWAY), ENTERED);
    assert_eq!(pointer.at(Contact::Moved([1000, 32]), AWAY), LEFT);
}

#[test]
fn a_short_release_in_the_menu_gap_reconciles_the_leave_ignored_during_the_press() {
    let g = DockGeometry::new(Position::TopCenter, WITH_MENU, 1.0, Some(Visibility::Open));
    let mut pointer = Pointer::default();
    let mark = [1000, 4];
    let gap = [1000, 8];
    assert_eq!(pointer.to(g, Some(mark)), ENTERED);
    for (holds_peek, leave) in [(AWAY, LEFT), (HELD, None)] {
        assert_eq!(pointer.at(Contact::Down(mark), holds_peek), None);
        assert_eq!(pointer.at(Contact::Left, holds_peek), None);
        assert_eq!(pointer.at(Contact::Dragged(gap), holds_peek), None);
        assert_eq!(pointer.at(Contact::Up(gap), holds_peek), leave);
        assert_eq!(pointer.at(Contact::Left, AWAY), None);
        assert_eq!(pointer.at(Contact::Moved(mark), AWAY), ENTERED);
    }
}

#[test]
fn the_wider_top_strip_never_takes_either_side_dock_with_or_without_a_menu() {
    for (position, left, outside, inside) in [
        (Position::TopLeft, 72, 50, 72),
        (Position::TopRight, 0, 1949, 1927),
    ] {
        for menu in [24, 0] {
            let area = DockArea {
                work: [left, menu, 1928, 1124 - menu],
                ..WITH_MENU
            };
            for visibility in [Visibility::Rest, Visibility::Open] {
                let g = DockGeometry::new(position, area, 1.0, Some(visibility)).unwrap();
                let rects = owned(&g);
                let covered = |point| rects.iter().flatten().any(|&rect| contains(rect, point));
                assert!(covered([outside, 3]), "the mark stays reachable");
                assert!(!covered([outside, 6]), "beside the mark");
                assert!(!covered([outside, 40]), "the side Dock");
                let mut pointer = Pointer::default();
                assert_eq!(pointer.to(Some(g), Some([outside, 40])), None);
                assert_eq!(pointer.target([outside, 3]).map(|p| p.hit), Some(Hit::Bar));
                assert_eq!(
                    pointer.target([inside, 40]).map(|p| p.hit),
                    (visibility == Visibility::Open).then_some(Hit::Peek)
                );
            }
        }
    }
}

#[test]
fn a_side_drag_previews_snaps_and_replays_at_the_same_display_center() {
    let side = Position::MiddleLeft;
    let rest = Some(Visibility::Rest);
    let mut pointer = Pointer::default();
    pointer.to(DockGeometry::new(side, WITH_MENU, 1.0, rest), None);
    assert_eq!(pointer.at(Contact::Down([78, 574]), AWAY), None);
    assert_eq!(pointer.at(Contact::Dragged([1036, 570]), AWAY), MOVED);
    assert_eq!(
        pointer.rules.preview(),
        Some(Position::Along {
            edge: DockEdge::Bottom,
            permille: Permille::MID
        })
    );
    assert_eq!(pointer.at(Contact::Dragged([1000, 0]), AWAY), MOVED);
    let preview = pointer.rules.preview();
    assert_eq!(
        preview,
        Some(Position::Along {
            edge: DockEdge::Top,
            permille: Permille::MID
        })
    );
    let shown = DockGeometry::shown(side, preview, WITH_MENU, 1.0, rest).unwrap();
    assert_eq!(shown.shapes.pill().rect, [968, 0, 64, 6]);
    pointer.to(Some(shown), None);
    assert_eq!(
        pointer.at(Contact::Up([1000, 0]), AWAY),
        Some(Told::Dropped {
            from: side,
            position: DockPosition::TopCenter,
            stamp: 1,
        })
    );
    replayed(&mut pointer);
    let saved = DockGeometry::new(Position::TopCenter, WITH_MENU, 1.0, rest).unwrap();
    assert_eq!(saved.shapes, shown.shapes);
}

#[test]
fn only_a_shape_inside_the_owned_rectangle_is_a_target() {
    let open = pointer(Visibility::Open);
    let card = |press: Option<Press>| press.map(|press| press.hit);
    assert_eq!(card(open.target(CARD)), Some(Hit::Peek));
    assert_eq!(card(open.target(BAND)), Some(Hit::Bar));
    assert_eq!(open.target([551, 65]), None, "the card's rounded corner");
    assert_eq!(open.target([549, 100]), None);
    let rest = pointer(Visibility::Rest);
    assert_eq!(rest.target(CORRIDOR), None);
    assert_eq!(rest.target(CARD), None);
    assert_eq!(card(rest.target([672, 23])), Some(Hit::Bar));
    assert_eq!(rest.target([768, 0]), None);
    assert_eq!(rest.target([700, 24]), None);
    let mut grown = Pointer::default();
    let panel = DockGeometry {
        panel: Some(3),
        ..placed(Visibility::Open)
    };
    grown.to(Some(panel), None);
    assert_eq!(card(grown.target([700, 23])), Some(Hit::Bar));
    assert_eq!(
        grown.target([700, 24]),
        None,
        "the corridor under the panel"
    );
    assert_eq!(grown.target(CARD), None, "the card under the panel");
}

#[test]
fn hovering_tells_entering_and_leaving_once_and_a_held_peek_hides_leaving() {
    let mut rest = pointer(Visibility::Rest);
    assert_eq!(rest.at(Contact::Moved(BAND), AWAY), ENTERED);
    assert_eq!(rest.at(Contact::Moved([701, 11]), AWAY), None);
    assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), LEFT);
    assert_eq!(rest.at(Contact::Left, AWAY), None);
    assert_eq!(rest.at(Contact::Moved(BAND), AWAY), ENTERED);
    assert_eq!(rest.at(Contact::Left, HELD), None);
    assert_eq!(rest.at(Contact::Moved(BAND), HELD), ENTERED);
    assert_eq!(rest.at(Contact::Dragged(BESIDE), AWAY), LEFT);
}

#[test]
fn a_new_dock_reads_where_the_pointer_is_now() {
    let mut pointer = Pointer::default();
    assert_eq!(
        pointer.to(Some(placed(Visibility::Open)), Some(CARD)),
        ENTERED
    );
    assert_eq!(pointer.to(Some(placed(Visibility::Rest)), Some(BAND)), None);
    assert_eq!(pointer.to(Some(placed(Visibility::Rest)), Some(CARD)), LEFT);
    assert_eq!(
        pointer.to(Some(placed(Visibility::Rest)), Some(BAND)),
        ENTERED
    );
    assert_eq!(pointer.to(None, Some(BAND)), LEFT);
    assert_eq!(
        pointer.at(Contact::Moved(BAND), AWAY),
        None,
        "no dock, no hover"
    );
}

#[test]
fn a_card_or_corridor_click_opens_typing_and_a_mouse_click_on_the_bar_does_nothing() {
    let mut open = pointer(Visibility::Open);
    assert_eq!(click(&mut open, CARD, [721, 111]), CLICKED);
    assert_eq!(click(&mut open, CORRIDOR, [705, 40]), CLICKED);
    assert_eq!(click(&mut open, BAND, BAND), None);
    assert_eq!(click(&mut open, CARD, BESIDE), None);
    assert_eq!(click(&mut open, [100, 100], CARD), None);
    assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "no press, no click");
}

#[test]
fn a_press_ends_when_it_leaves_its_shape_moves_past_a_tap_or_the_dock_changes() {
    let mut open = pointer(Visibility::Open);
    open.at(Contact::Down(CARD), AWAY);
    open.at(Contact::Dragged(BESIDE), AWAY);
    assert_eq!(
        open.at(Contact::Up(CARD), AWAY),
        None,
        "dragged off and back"
    );
    open.at(Contact::Down(CORRIDOR), AWAY);
    open.at(Contact::Dragged([706, 40]), AWAY);
    assert_eq!(
        open.at(Contact::Up([700, 40]), AWAY),
        Some(dropped(1)),
        "past a tap, the bar drags"
    );
    replayed(&mut open);
    open.at(Contact::Down(CORRIDOR), AWAY);
    assert_eq!(
        open.at(Contact::Up([707, 40]), AWAY),
        Some(dropped(2)),
        "released past a tap"
    );
    replayed(&mut open);
    open.at(Contact::Down(CARD), AWAY);
    open.at(Contact::Moved(CARD), AWAY);
    assert_eq!(
        open.at(Contact::Up(CARD), AWAY),
        None,
        "a release lost elsewhere"
    );
    open.at(Contact::Down(CARD), AWAY);
    open.at(Contact::Dragged([800, 140]), AWAY);
    assert_eq!(
        open.at(Contact::Up([800, 140]), AWAY),
        CLICKED,
        "a card press may move within the card"
    );
    open.at(Contact::Down(CARD), AWAY);
    open.at(Contact::Left, AWAY);
    assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "left the panel");
    open.at(Contact::Down(CARD), AWAY);
    open.to(Some(placed(Visibility::Open)), Some(CARD));
    assert_eq!(open.at(Contact::Up(CARD), AWAY), CLICKED);
    open.at(Contact::Down(CARD), AWAY);
    let reopened = DockGeometry {
        peek_opening: std::num::NonZeroU64::new(2),
        ..placed(Visibility::Open)
    };
    open.to(Some(reopened), Some(CARD));
    assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "the peek reopened");
}

#[test]
fn beside_the_open_corridor_above_the_card_nothing_is_pressed_or_hovered() {
    let mut open = pointer(Visibility::Open);
    assert_eq!(open.target([671, 10]), None);
    assert_eq!(open.target([768, 63]), None);
    assert_eq!(open.target([600, 30]), None);
    assert_eq!(open.at(Contact::Moved([600, 30]), AWAY), None);
    assert_eq!(click(&mut open, [600, 30], [600, 30]), None);
}

#[test]
fn a_held_peek_hides_the_leave_a_new_dock_reads() {
    let mut pointer = Pointer::default();
    assert_eq!(
        pointer.held_to(Some(placed(Visibility::Rest)), Some(BAND)),
        ENTERED
    );
    assert_eq!(
        pointer.held_to(Some(placed(Visibility::Rest)), Some(BESIDE)),
        None
    );
    assert_eq!(
        pointer.to(Some(placed(Visibility::Rest)), Some(BAND)),
        ENTERED
    );
}

#[test]
fn at_2x_a_tap_and_the_retry_link_scale() {
    let doubled = DockGeometry::new(
        Position::TopCenter,
        [0, 0, 2880, 1800],
        2.0,
        Some(Visibility::Open),
    )
    .expect("a geometry");
    let mut open = Pointer::default();
    open.to(Some(doubled), None);
    assert_eq!(
        click(&mut open, [1400, 80], [1411, 80]),
        CLICKED,
        "11 px is a tap"
    );
    assert_eq!(
        click(&mut open, [1400, 80], [1412, 80]),
        Some(dropped(2)),
        "12 px is not"
    );
    replayed(&mut open);
    let offer = Arc::new(Action::Retry(4));
    open.action = Arc::downgrade(&offer);
    let retried = Some(Told::Retry(4));
    assert_eq!(click(&mut open, [1360, 228], [1519, 275]), retried);
    assert_eq!(click(&mut open, [1360, 228], [1520, 275]), None);
    assert_eq!(click(&mut open, [1359, 228], [1359, 228]), CLICKED);
}

#[test]
fn only_a_live_offer_replaces_the_one_kept() {
    let offer = Arc::new(Action::Retry(9));
    POINTER.with_borrow_mut(|pointer| pointer.to(Some(placed(Visibility::Open)), None));
    action(Arc::downgrade(&offer));
    action(Weak::new());
    let mut kept = POINTER.take();
    assert_eq!(
        click(&mut kept, [680, 114], [680, 114]),
        Some(Told::Retry(9))
    );
}

#[test]
fn a_visible_retry_offer_is_pressed_while_it_lives_and_closing_the_peek_drops_it() {
    let link = [680, 114];
    let mut open = pointer(Visibility::Open);
    let offer = Arc::new(Action::Retry(7));
    open.action = Arc::downgrade(&offer);
    let retried = Some(Told::Retry(7));
    assert_eq!(click(&mut open, link, [759, 137]), retried);
    open.to(Some(placed(Visibility::Rest)), None);
    open.to(Some(placed(Visibility::Open)), None);
    assert_eq!(click(&mut open, link, link), CLICKED);
    open.action = Arc::downgrade(&offer);
    drop(offer);
    assert_eq!(click(&mut open, link, link), CLICKED);
}

#[test]
fn a_bar_dragged_past_six_logical_pixels_previews_and_drops_where_it_is_let_go() {
    let mut rest = pointer(Visibility::Rest);
    assert_eq!(rest.at(Contact::Moved(BAND), AWAY), ENTERED);
    assert_eq!(rest.at(Contact::Down(BAND), AWAY), None);
    assert_eq!(rest.at(Contact::Dragged([705, 10]), AWAY), None, "a tap");
    assert_eq!(rest.rules.preview(), None);
    assert_eq!(rest.at(Contact::Dragged([706, 10]), AWAY), MOVED);
    assert_eq!(
        rest.rules.preview(),
        Some(Position::Along {
            edge: DockEdge::Top,
            permille: Permille::new(489).expect("within the span")
        })
    );
    assert_eq!(rest.at(Contact::Dragged(SIDE), AWAY), MOVED);
    assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), None, "a panel left");
    assert_eq!(rest.at(Contact::Left, AWAY), None);
    let dropped = Some(Told::Dropped {
        from: Position::TopCenter,
        position: DockPosition::MiddleLeft,
        stamp: 1,
    });
    assert_eq!(rest.at(Contact::Up(SIDE), AWAY), dropped);
    assert_eq!(rest.at(Contact::Down(BAND), AWAY), None);
    assert_eq!(rest.rules.held_stamp(), None, "no press before the replay");
    assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), None, "nor hover");
    assert!(!rest.rules.settle(2), "another drop's replay");
    assert!(rest.rules.settle(1));
    assert_eq!(rest.rules.preview(), None);
    assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), LEFT);
}

#[test]
fn another_button_or_an_unseen_release_cancels_the_drag_and_its_tap() {
    let mut open = pointer(Visibility::Open);
    open.at(Contact::Down(CORRIDOR), AWAY);
    assert_eq!(open.at(Contact::Other, AWAY), None, "nothing previewed");
    assert_eq!(open.rules.held_stamp(), None);
    assert_eq!(open.at(Contact::Up(CORRIDOR), AWAY), None, "no click");
    open.at(Contact::Down(CORRIDOR), AWAY);
    open.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(open.at(Contact::Other, AWAY), MOVED);
    assert_eq!(open.rules.preview(), None);
    assert_eq!(open.at(Contact::Up(SIDE), AWAY), None, "nothing dropped");
    open.at(Contact::Down(CORRIDOR), AWAY);
    open.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(
        open.at(Contact::Down(BAND), AWAY),
        MOVED,
        "an unseen release"
    );
    assert_eq!(
        (open.rules.held_stamp(), open.rules.preview()),
        (None, None)
    );
    open.at(Contact::Down(CARD), AWAY);
    assert_eq!(open.at(Contact::Other, AWAY), None);
    assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "nor a card click");
}

#[test]
fn its_own_preview_keeps_the_drag_and_forgets_the_hover_and_no_dock_ends_it() {
    let mut rest = Pointer::default();
    assert_eq!(rest.to(Some(placed(Visibility::Rest)), Some(BAND)), ENTERED);
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    let previewing = DockGeometry {
        preview: rest.rules.preview(),
        ..placed(Visibility::Rest)
    };
    let [x, y, ..] = owned(&previewing)[0].expect("the previewed band");
    assert_eq!(rest.to(Some(previewing), Some([x, y])), None, "no hover");
    assert_eq!(rest.to(Some(previewing), Some(BESIDE)), None, "no leave");
    assert_eq!(rest.rules.held_stamp(), Some(1));
    assert_eq!(rest.to(None, None), None);
    assert_eq!(
        (rest.rules.held_stamp(), rest.rules.preview()),
        (None, None)
    );
    assert_eq!(
        rest.to(Some(placed(Visibility::Rest)), Some(BAND)),
        ENTERED,
        "entered again"
    );
}

#[test]
fn a_drop_the_pump_cannot_hear_ends_its_preview_and_one_it_hears_waits() {
    POINTER.with_borrow_mut(|pointer| pointer.to(Some(placed(Visibility::Rest)), None));
    drag(BAND, SIDE);
    let_go(SIDE);
    assert_eq!(preview(), None, "never replayed");
    let (notices, heard) = async_channel::unbounded();
    binding::watch(notices);
    drag(BAND, SIDE);
    let left_half = Some(Position::Along {
        edge: DockEdge::Left,
        permille: Permille::MID,
    });
    assert_eq!(preview(), left_half);
    let_go(SIDE);
    assert_eq!(preview(), left_half);
    assert_eq!(
        told(heard.try_recv().ok()),
        Some(Told::Dropped {
            from: Position::TopCenter,
            position: DockPosition::MiddleLeft,
            stamp: 2,
        })
    );
}

#[test]
fn a_screen_point_falls_in_the_physical_pixel_under_it() {
    let rect = [100, 40, 600, 200];
    let frame = super::super::dock::frame(rect, 2.0, 982.0).expect("a frame");
    let top = frame.origin.y + frame.size.height;
    let right = frame.origin.x + frame.size.width;
    assert_eq!(
        physical(NSPoint::new(frame.origin.x, top - 0.25), 2.0, 982.0),
        Some([100, 40])
    );
    assert_eq!(
        physical(
            NSPoint::new(right - 0.25, frame.origin.y + 0.25),
            2.0,
            982.0
        ),
        Some([699, 239])
    );
    assert_eq!(physical(NSPoint::new(1e12, 0.0), 1.0, 900.0), None);
    assert_eq!(physical(NSPoint::new(f64::NAN, 0.0), 1.0, 900.0), None);
}

fn escapes() -> u32 {
    native::ESCAPES.get()
}

#[test]
fn a_bar_drag_holds_plain_esc_until_it_ends_whichever_way_it_ends() {
    let mut rest = pointer(Visibility::Rest);
    rest.at(Contact::Down(BAND), AWAY);
    assert_eq!(escapes(), 1, "the bar's press takes it");
    rest.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(escapes(), 1, "once");
    rest.at(Contact::Up(SIDE), AWAY);
    assert_eq!(escapes(), 0, "a drop gives it back");
    replayed(&mut rest);
    rest.at(Contact::Down(BAND), AWAY);
    assert_eq!(escapes(), 1);
    assert_eq!(rest.at(Contact::Up(BAND), AWAY), None, "a mouse tap");
    assert_eq!(escapes(), 0, "gives it back too");
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(rest.at(Contact::Other, AWAY), MOVED);
    assert_eq!(escapes(), 0, "and a lost drag");
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(rest.to(None, None), None);
    assert_eq!(escapes(), 0, "and no dock");
    assert_eq!(rest.to(Some(placed(Visibility::Rest)), None), None);
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    assert!(rest.interrupt(), "Esc ends the preview");
    assert_eq!(escapes(), 0, "and the drag's Esc");
    assert_eq!(
        (rest.rules.held_stamp(), rest.rules.preview()),
        (None, None)
    );
    assert_eq!(rest.at(Contact::Up(SIDE), AWAY), None, "nothing dropped");
}

#[test]
fn esc_or_a_cancel_ends_the_shared_pointer_s_drag_and_gives_esc_back() {
    POINTER.with_borrow_mut(|pointer| pointer.to(Some(placed(Visibility::Rest)), None));
    drag(BAND, SIDE);
    assert_eq!((escapes(), preview().is_some()), (1, true));
    escape_pressed();
    assert_eq!((escapes(), preview()), (0, None));
    drag(BAND, SIDE);
    assert!(cancel());
    assert_eq!((escapes(), preview()), (0, None));
    drag(BAND, SIDE);
    assert!(watched(Left::Up), "its release may be queued");
    assert!(!watched(Left::Up));
    assert_eq!((escapes(), preview()), (0, None), "a lost release ends it");
}

#[test]
fn a_refused_esc_leaves_the_drag_going_without_it() {
    let mut rest = pointer(Visibility::Rest);
    native::REFUSE.set(true);
    rest.at(Contact::Down(BAND), AWAY);
    assert_eq!(rest.rules.held_stamp(), Some(1), "the bar is held");
    assert_eq!(rest.at(Contact::Dragged(SIDE), AWAY), MOVED);
    assert_eq!(rest.at(Contact::Up(SIDE), AWAY), Some(dropped_at_side(1)));
    assert_eq!(native::ASKED.get(), 1, "the drag asked once");
    replayed(&mut rest);
    native::REFUSE.set(false);
    rest.at(Contact::Down(BAND), AWAY);
    assert_eq!(escapes(), 1, "the next drag asks again");
}

#[test]
fn esc_with_no_drag_in_progress_leaves_a_press_alone() {
    let mut open = pointer(Visibility::Open);
    assert_eq!(open.at(Contact::Down(CARD), AWAY), None);
    assert!(!open.interrupt());
    assert_eq!(open.at(Contact::Up(CARD), AWAY), CLICKED);
    assert_eq!(native::ASKED.get(), 0, "only the bar's press asks for Esc");
}

/// Plain Esc's effects the pump heard from the pointer's lease.
fn plain_escapes(heard: &async_channel::Receiver<NativeEvent>) -> Vec<KeyEffect> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|event| match event {
            NativeEvent::PlainEscape(effect) => Some(effect),
            _ => None,
        })
        .collect()
}

/// A shown drawing holds the drag's one plain Esc through the keys' ask; its presses reach the
/// pump, the typing panel's while that has the keyboard, and a drag held with it takes the press.
/// Mutations: leave the Mac's keys holding no Esc, or the lease unarmed, or tell a drag's press.
#[test]
fn a_shown_drawing_holds_the_drags_plain_esc_and_its_presses_reach_the_pump() {
    use crate::platform::{Keys as _, Os};
    let (notices, heard) = async_channel::unbounded();
    binding::watch(notices);
    POINTER.with_borrow_mut(|pointer| pointer.to(Some(placed(Visibility::Rest)), None));
    Os::escape(EscapeAsk::Hold);
    assert_eq!(escapes(), 1, "the drawing's ask takes it");
    escape_pressed();
    native::OWNER.set(SpeechEscapeOwner::Panel);
    escape_pressed();
    assert_eq!(
        plain_escapes(&heard),
        [
            KeyEffect::Escape(SpeechEscapeOwner::Outside),
            KeyEffect::Escape(SpeechEscapeOwner::Panel)
        ]
    );
    drag(BAND, SIDE);
    assert_eq!(
        (escapes(), native::ASKED.get()),
        (1, 1),
        "the drag shares it"
    );
    escape_pressed();
    assert_eq!(preview(), None, "the press ends the drag");
    assert_eq!(plain_escapes(&heard), [], "and isn't the drawing's");
    assert_eq!(escapes(), 1, "the drawing still holds it");
    Os::escape(EscapeAsk::Release);
    assert_eq!(escapes(), 0, "given back");
}

/// The system's refusal of the drawing's plain Esc, and its end, reach the pump. Mutation: tell
/// the pump nothing.
#[test]
fn a_refused_drawings_plain_esc_is_told_to_the_pump_and_so_is_its_end() {
    let (notices, heard) = async_channel::unbounded();
    binding::watch(notices);
    native::REFUSE.set(true);
    draw(EscapeAsk::Hold);
    assert_eq!(escapes(), 0);
    draw(EscapeAsk::Release);
    assert_eq!(
        plain_escapes(&heard),
        [
            KeyEffect::EscapeRefused(true),
            KeyEffect::EscapeRefused(false)
        ]
    );
}

/// While one of ours is in front, a drawing gives plain Esc back and takes it again once another
/// app's is; a drag holds it whichever is. Mutation: leave the lease's front alone.
#[test]
fn a_window_of_ours_in_front_takes_the_drawings_plain_esc_but_not_the_drags() {
    POINTER.with_borrow_mut(|pointer| pointer.to(Some(placed(Visibility::Rest)), None));
    draw(EscapeAsk::Hold);
    assert_eq!(escapes(), 1);
    front(Front::Ours);
    assert_eq!(escapes(), 0, "given back while ours is in front");
    drag(BAND, SIDE);
    assert_eq!(escapes(), 1, "the drag holds it anyway");
    escape_pressed();
    assert_eq!(escapes(), 0, "and gives it back as it ends");
    front(Front::Other);
    assert_eq!(escapes(), 1, "held again for the drawing");
}

/// The top-centre bar let go on the left side, under `stamp`.
fn dropped_at_side(stamp: u64) -> Told {
    Told::Dropped {
        from: Position::TopCenter,
        position: DockPosition::MiddleLeft,
        stamp,
    }
}

#[test]
fn a_drag_whose_release_never_comes_ends_at_the_second_check_in_a_row_that_finds_the_button_up() {
    let mut rest = pointer(Visibility::Rest);
    assert_eq!(rest.watch(Left::Up), Watch::Stop, "no drag");
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(rest.watch(Left::Down), Watch::Again);
    assert_eq!(
        rest.watch(Left::Up),
        Watch::Again,
        "its release may be queued"
    );
    assert_eq!(rest.watch(Left::Down), Watch::Again, "held again");
    assert_eq!(rest.watch(Left::Up), Watch::Again);
    assert_eq!(escapes(), 1);
    assert_eq!(rest.watch(Left::Up), Watch::Lost(true));
    assert_eq!(
        (escapes(), rest.rules.held_stamp(), rest.rules.preview()),
        (0, None, None)
    );
    assert_eq!(rest.at(Contact::Up(SIDE), AWAY), None, "nothing dropped");
    assert_eq!(rest.watch(Left::Up), Watch::Stop);
}

#[test]
fn a_release_heard_after_one_check_drops_and_an_earlier_drag_s_check_counts_for_nothing() {
    let mut rest = pointer(Visibility::Rest);
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(rest.watch(Left::Up), Watch::Again);
    assert_eq!(rest.at(Contact::Up(SIDE), AWAY), Some(dropped_at_side(1)));
    replayed(&mut rest);
    rest.at(Contact::Down(BAND), AWAY);
    assert_eq!(rest.watch(Left::Up), Watch::Again, "a new drag");
    assert_eq!(escapes(), 1);
}

/// A release that never arrives ends the drag after one more check with nothing queued, or ten
/// while it is still queued: the old wait for a queued release was unbounded, and a real one
/// deserves time to be dispatched.
#[test]
fn a_release_waiting_behind_a_busy_main_thread_is_bounded() {
    let mut rest = pointer(Visibility::Rest);
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    assert_eq!(escapes(), 1);
    for check in 1..QUEUED_CHECKS {
        assert_eq!(rest.watch(Left::Released), Watch::Again, "check {check}");
    }
    assert_eq!(rest.watch(Left::Released), Watch::Lost(true), "and no more");
    assert_eq!(
        (escapes(), rest.rules.held_stamp(), rest.rules.preview()),
        (0, None, None)
    );
    assert_eq!(rest.at(Contact::Up(SIDE), AWAY), None, "nothing dropped");
}

/// A real release seen still queued is not lost: it gets its longer wait, and the up arriving
/// after the ninth check drops. Nine is literal so the policy boundary is pinned apart from
/// the constant. Mutation: end the press on the first queued check.
#[test]
fn a_queued_release_still_drops_when_it_arrives() {
    let mut rest = pointer(Visibility::Rest);
    rest.at(Contact::Down(BAND), AWAY);
    rest.at(Contact::Dragged(SIDE), AWAY);
    for check in 1..10 {
        assert_eq!(rest.watch(Left::Released), Watch::Again, "check {check}");
    }
    assert_eq!(rest.at(Contact::Up(SIDE), AWAY), Some(dropped_at_side(1)));
}

/// A press lost just outside the corridor before its drag previews leaves the hover where it
/// was: ending it reads the pointer's own place, so the peek is told the leave once. Mutation:
/// don't re-read the hover on a lost press.
#[test]
fn a_press_lost_before_its_preview_tells_the_hover_it_could_not() {
    let mut open = pointer(Visibility::Open);
    assert_eq!(open.at(Contact::Moved(CARD), AWAY), ENTERED);
    assert_eq!(open.at(Contact::Down([767, 60]), AWAY), None);
    assert_eq!(open.at(Contact::Dragged([768, 60]), AWAY), None);
    native::AT.set(Some([768, 60]));
    assert_eq!(open.watch(Left::Up), Watch::Again);
    assert_eq!(open.watch(Left::Up), Watch::Lost(false));
    assert_eq!(
        open.told
            .drain(..)
            .map(|event| told(Some(event)))
            .collect::<Vec<_>>(),
        [LEFT],
        "the leave the held press hid"
    );
    assert_eq!(
        (open.rules.held_stamp(), open.rules.preview()),
        (None, None)
    );
    assert_eq!(open.at(Contact::Up([768, 60]), AWAY), None, "no click");
}

/// Kumo on the open top-centre peek, above the card, and clear of the peek.
const KUMO: [i32; 2] = [720, 40];
const CLEAR: [i32; 2] = [100, 500];

/// `g` with Kumo taking presses, as the switch will have it, and the regions that go with it.
fn with_kumo(mut g: DockGeometry) -> (DockGeometry, Regions) {
    g.shapes = g.shapes.with_kumo_body(pull_body(g));
    (g, Regions::with_pull(Some(&g), true))
}

/// The switch adds Kumo's body to the open mask, inside the work area, and no other pixel; the
/// window keeps one size. Mutations: leave his rectangle unclipped, or out of the target; keep the
/// peek's own bounds.
#[test]
fn a_kumo_who_can_be_pulled_adds_only_his_body_to_the_mask() {
    let (mut added, mut hidden) = (0, 0);
    // Under a menu as tall as a camera housing, which hides his crown at the top.
    let menu = |points: i32| DockArea {
        work: [0, 40 * points, 1440 * points, 860 * points],
        top: Some(DisplayTop {
            width: 1440 * points,
            cutout: None,
        }),
        ..DockArea::default()
    };
    for (scale, area) in [
        (1.0, DockArea::from([0, 0, 1440, 900])),
        (2.0, DockArea::from([0, 0, 2880, 1800])),
        (1.0, menu(1)),
        (2.0, menu(2)),
    ] {
        for position in [
            Position::TopCenter,
            Position::MiddleLeft,
            Position::BottomRight,
        ] {
            let bounds = [Visibility::Rest, Visibility::Open].map(|visibility| {
                let bare = DockGeometry::new(position, area, scale, Some(visibility)).unwrap();
                let (g, regions) = with_kumo(bare);
                let peek = Regions::with_pull(Some(&bare), false);
                let bounds = regions.bounds.expect("a window");
                let pointer = Pointer {
                    geometry: Some(g),
                    regions,
                    ..Pointer::default()
                };
                let [x, y, width, height] = g.proxy;
                for row in y..y + height {
                    let row_of = |regions: &Regions, g| regions.spans(g, row).collect::<Vec<_>>();
                    let [all, bare] = [row_of(&regions, &g), row_of(&peek, &bare)];
                    for column in x..x + width {
                        let at = [column, row];
                        let on = |spans: &[[i32; 2]]| {
                            spans.iter().any(|&[l, r]| (l..r).contains(&column))
                        };
                        let body = g.shapes.hit(at, visibility) == Some(Hit::Kumo);
                        let his = body && contains(area.work, at);
                        added += i32::from(his && !on(&bare));
                        hidden += i32::from(body && !his);
                        assert_eq!(on(&all), on(&bare) || his, "{position:?} {at:?}");
                        let hit = pointer.target(at).map(|press| press.hit);
                        assert_eq!(hit == Some(Hit::Kumo), his, "{position:?} {at:?}");
                        assert!(!his || contains(bounds, at), "{position:?} {at:?}");
                    }
                }
                bounds
            });
            assert_eq!(bounds[0], bounds[1], "{position:?}: only the pixels change");
        }
    }
    assert!(added > 0 && hidden > 0, "both cases are met");
}

/// The thread's pointer on the open peek, pressed on Kumo with his hover told, the press's stamp
/// and what the pump hears next.
fn pressed_kumo() -> (u64, async_channel::Receiver<NativeEvent>) {
    let (notices, heard) = async_channel::unbounded();
    binding::watch(notices);
    native::AT.set(Some(KUMO));
    let stamp = press_kumo(&heard);
    (stamp, heard)
}

/// Opens the peek afresh and presses Kumo on it.
fn press_kumo(heard: &async_channel::Receiver<NativeEvent>) -> u64 {
    let (g, regions) = with_kumo(placed(Visibility::Open).confirmed_after(None));
    with_pointer(|pointer| {
        pointer.set(Some(g), regions, Some(KUMO), AWAY);
    });
    hear(Contact::Down(KUMO));
    let Ok(NativeEvent::GrabKumo(press, Origin::Dock, KUMO)) = heard.try_recv() else {
        panic!("the press asks for its pull");
    };
    assert_eq!(escapes(), 0, "and takes nothing yet");
    press.upgrade().map(|stamp| *stamp).expect("it waits")
}

/// What the pump hears of the pull, of a leave, and of any Esc, in order.
#[derive(Debug, PartialEq)]
enum Step {
    Pull(u64, PullInput),
    HoverLeft,
    HoldEnded,
    PlainEscape,
}

fn steps(heard: &async_channel::Receiver<NativeEvent>) -> Vec<Step> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|event| match event {
            NativeEvent::Pull(stamp, input) => Some(Step::Pull(stamp, input)),
            NativeEvent::Pointer(PeekEvent::HoverLeft) => Some(Step::HoverLeft),
            NativeEvent::Hold {
                key: HoldKey::End { .. },
                ..
            } => Some(Step::HoldEnded),
            NativeEvent::PlainEscape(_) => Some(Step::PlainEscape),
            _ => None,
        })
        .collect()
}

/// Mutations: hold him with no grant; drop what he missed while waiting; tell the leave during the
/// pull; keep Esc after it.
#[test]
fn a_granted_pull_holds_esc_follows_the_pointer_and_tells_the_leave_as_it_ends() {
    let (stamp, heard) = pressed_kumo();
    hear(Contact::Dragged([700, 300]));
    grant_pull(stamp + 1);
    assert_eq!((steps(&heard), escapes()), (vec![], 0), "another's grant");
    grant_pull(stamp);
    assert_eq!(escapes(), 1);
    native::AT.set(Some(CLEAR));
    hear(Contact::Tracking);
    hear(Contact::Dragged(CLEAR));
    hear(Contact::Up(CLEAR));
    assert_eq!(
        steps(&heard),
        [
            Step::Pull(stamp, PullInput::Move([700, 300])),
            Step::Pull(stamp, PullInput::Move(CLEAR)),
            Step::Pull(stamp, PullInput::Up(CLEAR)),
            Step::HoverLeft
        ]
    );
    assert_eq!(escapes(), 0);
    grant_pull(stamp);
    assert_eq!((steps(&heard), escapes()), (vec![], 0), "a late grant");
}

/// Mutations: tell the release before the give-back; tell it whatever the give-back found.
#[test]
fn a_release_whose_escape_isn_t_given_back_is_lost() {
    let (stamp, heard) = pressed_kumo();
    grant_pull(stamp);
    native::KEEP.set(true);
    hear(Contact::Up(KUMO));
    hear(Contact::Up(KUMO));
    assert_eq!(
        steps(&heard),
        [
            Step::Pull(stamp, PullInput::Move(KUMO)),
            Step::Pull(stamp, PullInput::Lost)
        ]
    );
}

/// Mutations: pull with no Esc; skip any one check; keep the Esc taken as the button went up.
#[test]
fn a_grant_that_finds_no_button_or_no_esc_aborts_the_press_once() {
    let (mut stamp, heard) = pressed_kumo();
    for refuse in [
        || native::REFUSE.set(true),
        || native::TRUSTED.set(false),
        || native::PRESSED.set(false),
        || native::LET_GO.set(true),
    ] {
        refuse();
        grant_pull(stamp);
        assert_eq!(steps(&heard), [Step::Pull(stamp, PullInput::Aborted)]);
        assert_eq!(escapes(), 0);
        native::REFUSE.set(false);
        native::TRUSTED.set(true);
        native::PRESSED.set(true);
        hear(Contact::Up(KUMO));
        assert!(matches!(heard.try_recv(), Ok(NativeEvent::PeekClicked)));
        stamp = press_kumo(&heard);
    }
}

/// A press that waits is aborted and a held one lost, each once, by whatever takes the pointer or
/// the peek from it; the same peek drawn again keeps both and holds back the leave. Mutations: skip the pull in `cancel`, in
/// `set` or in the watch; end it on any redraw.
#[test]
fn anything_that_takes_the_pointer_or_the_peek_ends_a_pull_once() {
    let (mut stamp, heard) = pressed_kumo();
    let (link, _requests) = LinkHandle::recording();
    let lose: [(&str, &dyn Fn()); 7] = [
        ("another button", &press_other),
        ("the dock's cancel", &|| assert!(!cancel())),
        ("a quit", &cancel_pull),
        ("no release", &|| {
            assert!((0..20).any(|_| !watched(Left::Up)));
        }),
        ("a new opening", &|| {
            let (g, regions) = with_kumo(placed(Visibility::Open).confirmed_after(None));
            with_pointer(|pointer| pointer.set(Some(g), regions, Some(KUMO), AWAY));
        }),
        ("a hidden dock", &|| drop(hide())),
        ("a link on its way out", &|| {
            keys::watch_with(
                link.clone(),
                async_channel::unbounded().0,
                CutView::default(),
                Capability::Available,
                |deliver, lost| Ok(MacKeys::portless(deliver, lost)),
            );
            assert!(watched(Left::Down));
            assert!(link.begin_quit());
            assert!(!watched(Left::Down));
        }),
    ];
    for (why, lose) in lose {
        for granted in [false, true] {
            if !granted && why == "a link on its way out" {
                continue;
            }
            if granted {
                grant_pull(stamp);
                assert_eq!(steps(&heard), [Step::Pull(stamp, PullInput::Move(KUMO))]);
            }
            with_pointer(|pointer| {
                let (g, regions) = (pointer.geometry, pointer.regions);
                assert!(pointer.set(g, regions, Some(CLEAR), AWAY).is_none());
            });
            assert_eq!(escapes(), u32::from(granted));
            lose();
            let ended = if granted {
                PullInput::Lost
            } else {
                PullInput::Aborted
            };
            assert_eq!(steps(&heard), [Step::Pull(stamp, ended)], "{why}");
            assert_eq!(escapes(), 0, "{why}");
            stamp = press_kumo(&heard);
        }
    }
}

/// The pull's Esc cancels what the keys still track before its ending is told, and is no one
/// else's; a press still waiting never took it, so the shown drawing hears it. Mutations: end the
/// pull first; tell the pump a plain Esc too; swallow the drawing's.
#[test]
fn esc_ends_a_pull_after_the_keys_and_a_waiting_press_leaves_it_to_the_drawing() {
    let _ratchet = Ratchet::at(0, 41);
    let (route, heard) = async_channel::unbounded();
    binding::watch(route.clone());
    let (link, _requests) = LinkHandle::recording();
    keys::watch_with(
        link.clone(),
        route,
        CutView::default(),
        Capability::Available,
        |deliver, lost| Ok(MacKeys::portless(deliver, lost)),
    );
    native::AT.set(Some(KUMO));
    let stamp = press_kumo(&heard);
    draw(EscapeAsk::Hold);
    escape_pressed();
    assert_eq!(
        steps(&heard),
        [Step::Pull(stamp, PullInput::Aborted), Step::PlainEscape]
    );
    draw(EscapeAsk::Release);
    let stamp = press_kumo(&heard);
    draw(EscapeAsk::Hold);
    grant_pull(stamp);
    assert_eq!(escapes(), 1, "shared with the drawing");
    link.track_input(GestureId(1));
    steps(&heard);
    escape_pressed();
    assert_eq!(
        steps(&heard),
        [Step::HoldEnded, Step::Pull(stamp, PullInput::Escaped)]
    );
    assert_eq!(escapes(), 1, "the drawing's still");
}

/// Mutations: take a press on no seat; tell the dock what the handle hears; leave a press waiting on a
/// handle that goes; hold him for a seat he isn't on; take the pressed panel away under the drag, or
/// leave it pixels; leave it up after.
#[test]
fn a_press_on_the_handle_asks_for_his_seat_and_keeps_its_panel_until_the_drag_is_over() {
    use crate::platform::macos::handle::{self, native::BODY, native::UP};
    use crate::platform::shell::seat::Perched;
    use kumochi_shell_core::platform::host::HostId;
    use kumochi_shell_core::presence::kumo::Body;

    let (notices, heard) = async_channel::unbounded();
    binding::watch(notices);
    let (g, regions) = with_kumo(placed(Visibility::Open).confirmed_after(None));
    with_pointer(|pointer| pointer.set(Some(g), regions, Some(CLEAR), AWAY));
    let press = |contact| {
        if let Some(heard) =
            with_pointer(|pointer| pointer.on_handle(contact, handle::seat(), AWAY))
        {
            act(heard);
        }
    };
    // Where a press on the dock would take him off the peek.
    let at = KUMO;
    press(Contact::Down(at));
    assert!(heard.try_recv().is_err(), "nobody sits there");

    let host = HostId {
        window: 9,
        process: 8,
        thread: 0,
    };
    let body = Body {
        floor: [300.0, 200.0],
        width: 32.0,
    };
    let seat = Perched { revision: 4, body };
    let asked = || {
        assert!(handle::grip(Some((host, seat))));
        press(Contact::Tracking);
        press(Contact::Moved(at));
        assert!(heard.try_recv().is_err(), "no press yet");
        press(Contact::Down(at));
        let Ok(NativeEvent::GrabKumo(press, Origin::App(asked), point)) = heard.try_recv() else {
            panic!("the handle asks for the seat");
        };
        assert_eq!((asked, point), (seat, at));
        press.upgrade().map(|stamp| *stamp).expect("it waits")
    };
    let aborted = |stamp| [Step::Pull(stamp, PullInput::Aborted)];
    let stamp = asked();
    assert!(handle::retire());
    assert_eq!(steps(&heard), aborted(stamp), "gone with the handle");
    let stamp = asked();
    grant_pull(stamp);
    assert_eq!(steps(&heard), aborted(stamp), "nobody sits there any more");
    assert_eq!(escapes(), 0);

    let stamp = asked();
    with_pointer(|pointer| pointer.rules.hold_kumo(stamp).map(drop));
    for _ in 0..2 {
        assert!(!handle::retire());
        assert_eq!((UP.get(), BODY.get(), handle::shown()), (true, None, None));
    }
    press(Contact::Dragged([700, 300]));
    press(Contact::Up([700, 300]));
    assert_eq!(
        steps(&heard),
        [
            Step::Pull(stamp, PullInput::Move([700, 300])),
            Step::Pull(stamp, PullInput::Up([700, 300]))
        ]
    );
    assert!(handle::retire());
    assert!(!UP.get());
}
