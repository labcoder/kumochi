//! The peek's pointer rules both docks share over confirmed geometry, fed by each system's input
//! surface: hover told once with a held peek's leave hidden, a press owned by its shape until a
//! matching release, and a tap on the bar or corridor that stays on it and near where it began.

use std::cell::Cell;

use kumochi_shell_core::presence::drag::bar::within_tap;
use kumochi_shell_core::presence::geometry::peek::{Click, Press};
use kumochi_shell_core::presence::wanted::PeekEvent;

use super::{DockGeometry, NativeEvent, Pick};

/// The press the pointer holds and whether it hovers the owned shapes.
#[derive(Default)]
pub(crate) struct PeekPointer {
    /// The press, and where it began while it may still be a tap on the bar or corridor.
    pressed: Cell<Option<(Press, Option<[i32; 2]>)>>,
    hovered: Cell<bool>,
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
}

#[cfg(test)]
mod tests {
    use kumochi_shell_core::presence::geometry::Position;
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
}
