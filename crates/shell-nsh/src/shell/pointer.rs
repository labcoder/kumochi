//! The peek's pointer rules both docks share over confirmed geometry, fed by each system's input
//! surface: hover told once with a held peek's leave hidden, a press owned by its shape until a
//! matching release, a tap on the bar or corridor that stays on it and near where it began, and
//! the bar's drag: what each step asks of the dock, and which changes to the dock end it.

use std::cell::{Cell, RefCell};

use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::drag::bar::{Action, BarDrag, within_tap};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{Click, Press};
use kumochi_shell_core::presence::wanted::PeekEvent;

use super::{DockGeometry, NativeEvent, Pick, Presentation};

/// The press the pointer holds, whether it hovers the owned shapes, and the bar's drag.
#[derive(Default)]
pub(crate) struct PeekPointer {
    /// The press, and where it began while it may still be a tap on the bar or corridor.
    pressed: Cell<Option<(Press, Option<[i32; 2]>)>>,
    hovered: Cell<bool>,
    drag: RefCell<BarDrag>,
}

/// What a step of the bar's drag asks of the dock.
#[expect(
    clippy::large_enum_variant,
    reason = "made once per pointer event and acted on at once, never stored"
)]
pub(crate) enum Dragged {
    Still,
    /// The preview moved, or the drag was lost and its preview ended: draw the dock again.
    Moved,
    /// Let go: tell `told`, if any. A drop holds its preview until the replay of its stamp, so
    /// one the pump can't hear settles at once.
    Released {
        told: Option<NativeEvent>,
        drop: Option<u64>,
    },
}

/// A change to the dock the bar's drag must hear.
#[derive(Clone, Copy)]
pub(crate) enum DockChange {
    /// A Place replays the drop or overrides the drag.
    Placed,
    Presented(Presentation),
    Hidden,
    Display,
}

impl DockChange {
    /// Whether it ends the bar's drag and press: all but a presentation that still wants the peek,
    /// since a dock wanted hidden draws no preview.
    pub(crate) fn ends_drag(self) -> bool {
        match self {
            Self::Placed | Self::Hidden | Self::Display => true,
            Self::Presented(want) => want.peek.is_none(),
        }
    }
}

impl PeekPointer {
    /// What to tell as the pointer is `inside` the owned shapes or not: a change only, and no
    /// leave while a preset holds the peek open.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the pointer is either inside or outside the owned shapes"
    )]
    pub(crate) fn hover(&self, inside: bool, holds_peek: fn() -> bool) -> Option<NativeEvent> {
        let changed = self.hovered.replace(inside) != inside;
        (changed && (inside || !holds_peek())).then_some(NativeEvent::Pointer(if inside {
            PeekEvent::HoverEntered
        } else {
            PeekEvent::HoverLeft
        }))
    }

    /// Forgets the hover without telling it, for a drop that the next move enters again.
    pub(crate) fn forget_hover(&self) {
        self.hovered.set(false);
    }

    /// Holds a press of `target`, begun at `start` when it may become a tap; none drops it.
    pub(crate) fn press(&self, target: Option<Press>, start: Option<[i32; 2]>) {
        self.pressed.set(target.map(|press| (press, start)));
    }

    /// Lets go of the press without a click.
    pub(crate) fn drop_press(&self) {
        self.pressed.set(None);
    }

    /// Drops the press once the pointer at `at` leaves its shape, or a tap on the bar or corridor
    /// moves off it or too far.
    pub(crate) fn retain_tap(&self, target: Option<Press>, at: [i32; 2], g: DockGeometry) {
        if self.pressed.get().is_some_and(|(press, start)| {
            Some(press) != target
                || start.is_some_and(|start| {
                    !g.shapes.bar_or_corridor(at) || !within_tap(start, at, g.scale)
                })
        }) {
            self.drop_press();
        }
    }

    /// Ends the press on a release over `target`: what to tell if it matches.
    pub(crate) fn release(&self, target: Option<Press>) -> Option<NativeEvent> {
        Some(match self.pressed.take()?.0.released_on(target)? {
            Click::OpenTyping => NativeEvent::PeekClicked,
            Click::Retry(id) => NativeEvent::Picked(Pick::Retry(id)),
            Click::BarTapped => NativeEvent::Pointer(PeekEvent::BarTapped),
        })
    }

    /// Presses the bar at `at` for a drag over `area` at `scale` under `stamp`; whether it took.
    pub(crate) fn press_bar(&self, at: [i32; 2], area: [i32; 4], scale: f32, stamp: u64) -> bool {
        self.drag.borrow_mut().press(at, area, scale, stamp)
    }

    /// The stamp of the bar's press while it's held.
    pub(crate) fn held_stamp(&self) -> Option<u64> {
        self.drag.borrow().held_stamp()
    }

    /// The stamp of the drop whose replay the pointer waits for, ignoring input.
    pub(crate) fn awaiting_replay(&self) -> Option<u64> {
        self.drag.borrow().awaiting_replay()
    }

    /// Where the bar's drag shows the dock, until its drop is replayed.
    pub(crate) fn preview(&self) -> Option<Position> {
        self.drag.borrow().preview()
    }

    /// Ends the preview of the drop `stamp`; whether it did.
    pub(crate) fn settle(&self, stamp: u64) -> bool {
        self.drag.borrow_mut().settle(stamp)
    }

    /// Ends the bar's drag and keeps any press; whether a preview ended.
    pub(crate) fn cancel_drag(&self) -> bool {
        self.drag.borrow_mut().cancel()
    }

    /// Ends the bar's drag and any press; whether a preview ended.
    pub(crate) fn cancel(&self) -> bool {
        self.drop_press();
        self.cancel_drag()
    }

    /// Steps the held drag by `event`, over `target` on the dock confirmed as `g`. Past the tap the
    /// drag drops the press; a drop tells where it was let go and the saved place it left.
    pub(crate) fn dragged(
        &self,
        event: Event<[i32; 2]>,
        target: Option<Press>,
        g: Option<DockGeometry>,
    ) -> Dragged {
        let action = self.drag.borrow_mut().handle(event);
        match action {
            Action::None => Dragged::Still,
            Action::Click => Dragged::Released {
                told: self.release(target),
                drop: None,
            },
            Action::Preview | Action::Lost => {
                self.drop_press();
                Dragged::Moved
            }
            Action::Save { stamp, position } => {
                self.drop_press();
                let Some(g) = g else {
                    self.cancel_drag();
                    return Dragged::Moved;
                };
                Dragged::Released {
                    told: Some(NativeEvent::BarReleased {
                        from: g.position,
                        position,
                        stamp,
                    }),
                    drop: Some(stamp),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{DockEdge, DockPosition};
    use kumochi_shell_core::platform::input::Button;
    use kumochi_shell_core::presence::geometry::peek::{Hit, Visibility};

    use super::*;

    const AWAY: fn() -> bool = || false;
    const HELD: fn() -> bool = || true;

    /// What was told, for comparing.
    #[derive(Debug, PartialEq, Eq)]
    enum Told {
        Entered,
        Left,
        Clicked,
        Tapped,
        Retry(u64),
    }

    fn told(event: Option<NativeEvent>) -> Option<Told> {
        event.map(|event| match event {
            NativeEvent::Pointer(PeekEvent::HoverEntered) => Told::Entered,
            NativeEvent::Pointer(PeekEvent::HoverLeft) => Told::Left,
            NativeEvent::Pointer(PeekEvent::BarTapped) => Told::Tapped,
            NativeEvent::PeekClicked => Told::Clicked,
            NativeEvent::Picked(Pick::Retry(id)) => Told::Retry(id),
            _ => panic!("only hover and clicks are told"),
        })
    }

    fn on(hit: Hit) -> Press {
        Press {
            hit,
            touch_or_pen: false,
        }
    }

    /// The open top-centre dock on a 1440 by 900 point display at `scale`: at 1x, corridor
    /// 672..768 by 0..64 and card from y 64.
    fn open(scale: f32, area: [i32; 4]) -> DockGeometry {
        DockGeometry::new(Position::TopCenter, area, scale, Some(Visibility::Open))
            .expect("a geometry")
    }

    #[test]
    fn hover_tells_each_change_once_and_a_held_peek_hides_only_the_leave() {
        let pointer = PeekPointer::default();
        assert_eq!(told(pointer.hover(true, AWAY)), Some(Told::Entered));
        assert_eq!(told(pointer.hover(true, AWAY)), None);
        assert_eq!(told(pointer.hover(false, AWAY)), Some(Told::Left));
        assert_eq!(told(pointer.hover(false, AWAY)), None);
        assert_eq!(told(pointer.hover(true, HELD)), Some(Told::Entered));
        assert_eq!(told(pointer.hover(false, HELD)), None);
        assert_eq!(told(pointer.hover(true, HELD)), Some(Told::Entered));
        pointer.forget_hover();
        assert_eq!(told(pointer.hover(true, AWAY)), Some(Told::Entered));
    }

    #[test]
    fn only_a_release_over_the_pressed_shape_tells_its_click_once() {
        let pointer = PeekPointer::default();
        pointer.press(Some(on(Hit::Peek)), None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Peek)))),
            Some(Told::Clicked)
        );
        assert_eq!(told(pointer.release(Some(on(Hit::Peek)))), None, "used up");
        pointer.press(Some(on(Hit::Retry(5))), None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Retry(5))))),
            Some(Told::Retry(5))
        );
        pointer.press(Some(on(Hit::Retry(5))), None);
        assert_eq!(told(pointer.release(Some(on(Hit::Retry(6))))), None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Retry(5))))),
            None,
            "a refused release uses the press up"
        );
        pointer.press(Some(on(Hit::Peek)), None);
        assert_eq!(told(pointer.release(None)), None);
        assert_eq!(told(pointer.release(Some(on(Hit::Peek)))), None);
        pointer.press(Some(on(Hit::Bar)), None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Bar)))),
            None,
            "a mouse never taps"
        );
        let touch = Some(Press {
            hit: Hit::Bar,
            touch_or_pen: true,
        });
        pointer.press(touch, None);
        assert_eq!(told(pointer.release(touch)), Some(Told::Tapped));
        pointer.press(Some(on(Hit::Peek)), None);
        pointer.press(None, None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Peek)))),
            None,
            "a press of nothing"
        );
        pointer.press(Some(on(Hit::Peek)), None);
        pointer.drop_press();
        assert_eq!(told(pointer.release(Some(on(Hit::Peek)))), None, "dropped");
    }

    #[test]
    fn a_tap_ends_off_its_shape_off_the_bar_or_corridor_or_past_the_scaled_radius() {
        for (scale, area, corridor, near, far) in [
            (1.0, [0, 0, 1440, 900], [700, 40], [705, 40], [706, 40]),
            (2.0, [0, 0, 2880, 1800], [1400, 80], [1411, 80], [1412, 80]),
        ] {
            let g = open(scale, area);
            let pointer = PeekPointer::default();
            let tap = |at| {
                pointer.press(Some(on(Hit::Peek)), Some(corridor));
                pointer.retain_tap(Some(on(Hit::Peek)), at, g);
                told(pointer.release(Some(on(Hit::Peek))))
            };
            assert_eq!(tap(near), Some(Told::Clicked), "{scale}x near");
            assert_eq!(tap(far), None, "{scale}x far");
            pointer.press(Some(on(Hit::Peek)), Some(corridor));
            pointer.retain_tap(None, near, g);
            assert_eq!(
                told(pointer.release(Some(on(Hit::Peek)))),
                None,
                "{scale}x off the shape"
            );
        }
        let g = open(1.0, [0, 0, 1440, 900]);
        let pointer = PeekPointer::default();
        pointer.press(Some(on(Hit::Peek)), Some([700, 60]));
        pointer.retain_tap(Some(on(Hit::Peek)), [700, 64], g);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Peek)))),
            None,
            "onto the card"
        );
        pointer.press(Some(on(Hit::Peek)), None);
        pointer.retain_tap(Some(on(Hit::Peek)), [800, 140], g);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Peek)))),
            Some(Told::Clicked),
            "a card press moves freely on its shape"
        );
    }

    /// The bar pressed on the open top-centre dock at 1x, both as a tap and for a drag.
    fn pressed_bar(stamp: u64) -> (PeekPointer, DockGeometry) {
        let g = open(1.0, [0, 0, 1440, 900]);
        let pointer = PeekPointer::default();
        pointer.press(Some(on(Hit::Peek)), Some([700, 40]));
        assert!(pointer.press_bar([700, 40], g.area, g.scale, stamp));
        (pointer, g)
    }

    fn moved(at: [i32; 2]) -> Event<[i32; 2]> {
        Event::Move {
            at,
            pressed: Some(Button::Left),
        }
    }

    fn up(at: [i32; 2]) -> Event<[i32; 2]> {
        Event::Up {
            at,
            button: Button::Left,
        }
    }

    /// On the left side, halfway down.
    const SIDE: [i32; 2] = [5, 450];

    #[test]
    fn past_the_tap_the_drag_previews_and_its_drop_tells_the_saved_place_it_left() {
        let (pointer, g) = pressed_bar(3);
        assert!(matches!(
            pointer.dragged(moved([705, 40]), None, Some(g)),
            Dragged::Still
        ));
        assert!(matches!(
            pointer.dragged(moved(SIDE), None, Some(g)),
            Dragged::Moved
        ));
        let left_half = Position::Along {
            edge: DockEdge::Left,
            permille: 500,
        };
        assert_eq!(pointer.preview(), Some(left_half));
        assert_eq!(
            told(pointer.release(Some(on(Hit::Peek)))),
            None,
            "the preview dropped the tap"
        );
        let previewing = DockGeometry {
            preview: Some(left_half),
            ..g
        };
        let Dragged::Released {
            told:
                Some(NativeEvent::BarReleased {
                    from,
                    position,
                    stamp,
                }),
            drop: Some(3),
        } = pointer.dragged(up(SIDE), None, Some(previewing))
        else {
            panic!("a drop");
        };
        assert_eq!(
            (from, position, stamp),
            (Position::TopCenter, DockPosition::MiddleLeft, 3)
        );
        assert_eq!(pointer.awaiting_replay(), Some(3));
        assert_eq!(pointer.preview(), Some(left_half));
        assert!(
            !pointer.press_bar([700, 40], g.area, g.scale, 4),
            "awaiting"
        );
        assert!(!pointer.settle(4), "another drop's replay");
        assert!(pointer.settle(3));
        assert_eq!(pointer.preview(), None);
    }

    #[test]
    fn a_release_within_the_tap_clicks_and_a_drop_with_no_dock_ends_the_drag() {
        let (pointer, g) = pressed_bar(1);
        let Dragged::Released { told: click, drop } =
            pointer.dragged(up([703, 40]), Some(on(Hit::Peek)), Some(g))
        else {
            panic!("a release");
        };
        assert_eq!((told(click), drop), (Some(Told::Clicked), None));
        assert_eq!(pointer.held_stamp(), None);
        let (pointer, _) = pressed_bar(2);
        assert!(matches!(
            pointer.dragged(up(SIDE), None, None),
            Dragged::Moved
        ));
        assert_eq!(
            (
                pointer.held_stamp(),
                pointer.awaiting_replay(),
                pointer.preview()
            ),
            (None, None, None)
        );
    }

    #[test]
    fn a_lost_drag_ends_its_preview_and_only_a_full_cancel_drops_the_press() {
        let (pointer, g) = pressed_bar(1);
        pointer.dragged(moved(SIDE), None, Some(g));
        let lost = Event::Move {
            at: SIDE,
            pressed: None,
        };
        assert!(matches!(
            pointer.dragged(lost, None, Some(g)),
            Dragged::Moved
        ));
        assert_eq!((pointer.held_stamp(), pointer.preview()), (None, None));
        let (pointer, _) = pressed_bar(2);
        assert!(!pointer.cancel_drag(), "nothing previewed");
        assert_eq!(pointer.held_stamp(), None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Peek)))),
            Some(Told::Clicked),
            "the press stays"
        );
        let (pointer, g) = pressed_bar(3);
        pointer.dragged(moved(SIDE), None, Some(g));
        pointer.press(Some(on(Hit::Peek)), Some([700, 40]));
        assert!(pointer.cancel());
        assert_eq!(told(pointer.release(Some(on(Hit::Peek)))), None);
    }

    #[test]
    fn every_dock_change_ends_the_drag_but_a_presentation_that_keeps_the_peek() {
        let wants = |panel, peek| DockChange::Presented(Presentation { panel, peek });
        for change in [DockChange::Placed, DockChange::Hidden, DockChange::Display] {
            assert!(change.ends_drag());
        }
        assert!(wants(None, None).ends_drag());
        assert!(wants(Some(1), None).ends_drag());
        assert!(!wants(None, Some(Visibility::Rest)).ends_drag());
        assert!(!wants(Some(1), Some(Visibility::Open)).ends_drag());
    }
}
