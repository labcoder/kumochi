//! The peek's pointer rules both docks share over confirmed geometry, fed by each system's input
//! surface: hover told once with a held peek's leave hidden, a press owned by its shape until a
//! matching release, a tap on the bar or corridor that stays on it and near where it began, and
//! the bar's drag: what each step asks of the dock, and which changes to the dock end it. A press
//! on Kumo waits for the pump to admit it, then holds the pointer for his pull until its one
//! ending.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use kumochi_shell_core::platform::input::Button;
use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::drag::bar::{Action, BarDrag, within_tap};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{self, Click, DockArea, Hit, Press};
use kumochi_shell_core::presence::wanted::PeekEvent;

use super::peek::sized;
use super::pull::Origin;
use super::seat::Perched;
use super::{DockGeometry, NativeEvent, Pick};

/// The press the pointer holds, whether it hovers the owned shapes, and the bar's drag or Kumo's
/// pull, whichever holds the pointer.
#[derive(Default)]
pub(crate) struct PeekPointer {
    /// The press, and where it began while it may still be a tap on the bar or corridor.
    pressed: Cell<Option<(Press, Option<[i32; 2]>)>>,
    hovered: Cell<bool>,
    drag: RefCell<BarDrag>,
    release: RefCell<ReleaseWatch>,
    pull: RefCell<Option<Pull>>,
    /// Where the press on Kumo began and the scale there, while it may still be a click.
    click: Cell<Option<([i32; 2], f32)>>,
}

/// The press on Kumo that has the pointer.
enum Pull {
    /// The pump was asked, over a stamp it can no longer read once the press ends; the pointer
    /// was last `at`.
    Asked {
        stamp: Arc<u64>,
        origin: Origin,
        at: [i32; 2],
    },
    Held(u64, Origin),
}

/// The left button as one check of a held press finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Left {
    Down,
    /// Up, with its release waiting in the queue.
    Released,
    /// Up, with no release waiting.
    Up,
}

/// When a held press's release counts as lost, shared by both docks: the check after the button
/// first reads up gives a late release time to arrive, and the next one in a row with nothing
/// queued ends the press. A queued release is real and only waits to be dispatched, which a
/// dock's timer can run ahead of (the Mac's default-mode watch does), so it gets
/// `QUEUED_CHECKS` checks first. A check that finds the button down, or a newer press, starts
/// the count again. Each dock's own interval bounds the wait: 16 ms on Windows, 100 ms on the
/// Mac.
#[derive(Default)]
struct ReleaseWatch {
    /// The held drag's stamp and the checks in a row that found its button up.
    up: Option<(u64, u8)>,
}

/// How many checks in a row may find a held press's release still queued before it counts as
/// lost: about a second at the Mac's 100 ms watch, and 160 ms on Windows' 16 ms timer.
// shortcut: a release still queued after ten checks counts as lost, so a stalled run loop
// cancels the drag instead of dropping it; upgrade if a real drop is ever cancelled.
pub(crate) const QUEUED_CHECKS: u8 = 10;

impl ReleaseWatch {
    /// One check of `stamp`'s held press: whether its release is lost.
    fn lost(&mut self, stamp: u64, left: Left) -> bool {
        if left == Left::Down {
            self.up = None;
            return false;
        }
        let checks = match self.up {
            Some((held, checks)) if held == stamp => checks.saturating_add(1),
            _ => 1,
        };
        self.up = Some((stamp, checks));
        let bound = if left == Left::Released {
            QUEUED_CHECKS
        } else {
            2
        };
        checks >= bound
    }
}

/// A step of an admitted pull as an input surface reads it, in physical screen pixels. All but a
/// move end it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PullInput {
    Move([i32; 2]),
    /// The left button's own release.
    Up([i32; 2]),
    /// The release of a press that never went far enough to pull him. He keeps his seat, or on the
    /// peek the click opens typing, granted or not.
    Clicked,
    /// The release, over the window the label named: he sits there. Never an input surface's own.
    Landed(Perched),
    /// The admitted press never acquired capture, so no body has to come home.
    Aborted,
    /// The pointer went: capture taken, another button, no release, the dock changed or quit.
    Lost,
    /// Plain Esc, which the pull held.
    Escaped,
}

/// What a step of the bar's drag asks of the dock.
pub(crate) enum Dragged {
    Still,
    /// The preview moved: draw the dock again.
    Previewed,
    /// The drag ended without a release and its preview with it: draw the dock again.
    Lost,
    /// Let go within the tap: tell the click, if any.
    Clicked(Option<NativeEvent>),
    /// Let go past the tap. The drop holds its preview until its stamp's replay, so one the pump
    /// can't hear settles at once.
    Dropped {
        told: NativeEvent,
        stamp: u64,
    },
}

/// `target` as a click takes it: Kumo is the peek he stands on.
fn clicks(target: Option<Press>) -> Option<Press> {
    target.map(|mut press| {
        if press.hit == Hit::Kumo {
            press.hit = Hit::Peek;
        }
        press
    })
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
        self.pressed.set(clicks(target).map(|press| (press, start)));
    }

    /// Lets go of the press without a click.
    pub(crate) fn drop_press(&self) {
        self.pressed.set(None);
    }

    /// Drops the press once the pointer at `at` leaves its shape, or a tap on the bar or corridor
    /// moves off it or too far.
    pub(crate) fn retain_tap(&self, target: Option<Press>, at: [i32; 2], g: DockGeometry) {
        if self.pressed.get().is_some_and(|(press, start)| {
            Some(press) != clicks(target)
                || start.is_some_and(|start| {
                    !g.shapes.bar_or_corridor(at) || !within_tap(start, at, g.scale)
                })
        }) {
            self.drop_press();
        }
    }

    /// The press on Kumo, while it may still be a click.
    pub(crate) fn may_click(&self) -> Option<(Press, Option<[i32; 2]>)> {
        self.pressed.get().filter(|_| self.click.get().is_some())
    }

    /// Goes on with the `press` a refused pull was asked for, as an ordinary click.
    pub(crate) fn keep_press(&self, press: Option<(Press, Option<[i32; 2]>)>) {
        self.pressed.set(press);
    }

    /// Ends the press on a release over `target`: what to tell if it matches.
    pub(crate) fn release(&self, target: Option<Press>) -> Option<NativeEvent> {
        Some(match self.pressed.take()?.0.released_on(clicks(target))? {
            Click::OpenTyping => NativeEvent::PeekClicked,
            Click::Action(peek::Action::Retry(id)) => NativeEvent::Picked(Pick::Retry(id)),
            Click::Action(peek::Action::Escape(shown)) => NativeEvent::Picked(Pick::Escape(shown)),
            Click::BarTapped => NativeEvent::Pointer(PeekEvent::BarTapped),
        })
    }

    /// Presses the bar at `at` for a drag over `area` at `scale` under `stamp`; whether it took.
    pub(crate) fn press_bar(
        &self,
        at: [i32; 2],
        area: impl Into<DockArea>,
        scale: f32,
        stamp: u64,
    ) -> bool {
        self.drag.borrow_mut().press(at, area, scale, stamp)
    }

    /// The stamp of the bar's press, or of Kumo's admitted one, while it's held.
    pub(crate) fn held_stamp(&self) -> Option<u64> {
        let pull = match &*self.pull.borrow() {
            Some(Pull::Held(stamp, _)) => Some(*stamp),
            _ => None,
        };
        self.drag.borrow().held_stamp().or(pull)
    }

    /// One check of the held bar's button: whether its release is lost and the press must end.
    pub(crate) fn lost(&self, left: Left) -> bool {
        self.held_stamp()
            .is_some_and(|stamp| self.release.borrow_mut().lost(stamp, left))
    }

    /// The stamp of the drop whose replay the pointer waits for, ignoring input.
    pub(crate) fn awaiting_replay(&self) -> Option<u64> {
        self.drag.borrow().awaiting_replay()
    }

    /// Where the bar's drag shows the dock, until its drop is replayed.
    pub(crate) fn preview(&self) -> Option<Position> {
        self.drag.borrow().preview()
    }

    /// The area the dock shown as `g` takes now: what it is sized for, or the one it has while a
    /// press, a drop's replay or an open peek under the pointer holds it still. Each dock asks
    /// again as the pointer lets go, so it takes the newest need.
    pub(crate) fn area(&self, g: DockGeometry) -> DockArea {
        if self.pressed.get().is_some()
            || self.held_stamp().is_some()
            || self.pulling()
            || self.preview().is_some()
            || (self.hovered.get() && g.peek_open())
        {
            g.area
        } else {
            sized(g.area)
        }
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
        if !matches!(action, Action::None | Action::Click) {
            self.drop_press();
        }
        match action {
            Action::None => Dragged::Still,
            Action::Click => Dragged::Clicked(self.release(target)),
            Action::Preview => Dragged::Previewed,
            Action::Lost => Dragged::Lost,
            Action::Save { stamp, position } => {
                let Some(g) = g else {
                    self.cancel_drag();
                    return Dragged::Lost;
                };
                let told = NativeEvent::BarReleased {
                    from: g.position,
                    position,
                    stamp,
                };
                Dragged::Dropped { told, stamp }
            }
        }
    }
}

/// Kumo's pull, the same on every input surface. A surface asks with [`Self::ask_kumo`], takes the
/// pointer and plain Esc only when the pump's grant comes, and tells whatever [`Self::pulled`]
/// answers; a step that ends the pull is answered once.
impl PeekPointer {
    /// Asks the pump for a pull by the press `stamp` at `at` on `origin`, where `scale` pixels make
    /// a point: what to tell, unless the bar or Kumo already has the pointer.
    pub(crate) fn ask_kumo(
        &self,
        stamp: u64,
        origin: Origin,
        at: [i32; 2],
        scale: f32,
    ) -> Option<NativeEvent> {
        if self.held_stamp().is_some() || self.awaiting_replay().is_some() || self.pulling() {
            return None;
        }
        let stamp = Arc::new(stamp);
        let told = NativeEvent::GrabKumo(Arc::downgrade(&stamp), origin, at);
        self.click.set(Some((at, scale)));
        self.pull.replace(Some(Pull::Asked { stamp, origin, at }));
        Some(told)
    }

    /// Whether the press `stamp` still waits for its grant: a surface checks before it takes the
    /// pointer, and again after.
    pub(crate) fn asked(&self, stamp: u64) -> bool {
        matches!(&*self.pull.borrow(), Some(Pull::Asked { stamp: asked, .. }) if **asked == stamp)
    }

    /// Holds the pointer for the press `stamp`, whose capture took: where the pointer went while
    /// it waited, to tell. A stale grant holds nothing.
    pub(crate) fn hold_kumo(&self, stamp: u64) -> Option<NativeEvent> {
        if !self.asked(stamp) {
            return None;
        }
        let mut pull = self.pull.borrow_mut();
        let Some(Pull::Asked { at, origin, .. }) = *pull else {
            return None;
        };
        *pull = Some(Pull::Held(stamp, origin));
        Some(NativeEvent::Pull(stamp, PullInput::Move(at)))
    }

    /// The perch the press on Kumo that has the pointer was made on, granted or not.
    pub(crate) fn pull_origin(&self) -> Option<Origin> {
        match &*self.pull.borrow() {
            Some(Pull::Asked { origin, .. } | Pull::Held(_, origin)) => Some(*origin),
            None => None,
        }
    }

    /// Whether a press on him off another app's window still waits for its grant.
    pub(crate) fn asked_off_a_seat(&self) -> bool {
        let pull = self.pull.borrow();
        matches!(
            &*pull,
            Some(Pull::Asked {
                origin: Origin::App(_),
                ..
            })
        )
    }

    /// Whether the pull goes on as the dock changes from `old` to `new`. Off the peek that has to
    /// stay as it was. Off another app's window the dock only holds the pointer for it, in pixels
    /// of the same scale.
    pub(crate) fn keeps_pull(&self, old: Option<DockGeometry>, new: Option<DockGeometry>) -> bool {
        let app = matches!(self.pull_origin(), Some(Origin::App(_)));
        old.zip(new).is_some_and(|(old, new)| {
            if app {
                old.scale.to_bits() == new.scale.to_bits()
            } else {
                old.keeps_pull(new)
            }
        })
    }

    /// Whether a press on Kumo has the pointer, granted or not.
    pub(crate) fn pulling(&self) -> bool {
        self.pull.borrow().is_some()
    }

    /// Steps the pull by `event`: what to tell the pump. A press that ends before its grant is
    /// aborted, unless it is a click on the peek, and never had plain Esc.
    pub(crate) fn pulled(&self, event: Event<[i32; 2]>) -> Option<NativeEvent> {
        let mut pull = self.pull.borrow_mut();
        let moved = match event {
            Event::Move {
                at,
                pressed: Some(Button::Left),
            } => Some(at),
            _ => None,
        };
        let near = |at| move |&(start, scale): &([i32; 2], f32)| within_tap(start, at, scale);
        if let Some(at) = moved {
            self.click.set(self.click.get().filter(near(at)));
        }
        let clicked = matches!(event, Event::Up { button: Button::Left, at }
            if self.click.get().filter(near(at)).is_some());
        let (stamp, ended) = match (pull.as_mut()?, moved) {
            (Pull::Asked { at, .. }, Some(moved)) => {
                *at = moved;
                return None;
            }
            (Pull::Held(stamp, _), Some(moved)) => {
                return Some(NativeEvent::Pull(*stamp, PullInput::Move(moved)));
            }
            // Before its grant he never left his seat, and only the peek has a click to tell.
            (Pull::Asked { stamp, origin, .. }, None) if clicked && *origin == Origin::Dock => {
                (**stamp, PullInput::Clicked)
            }
            (Pull::Asked { stamp, .. }, None) => (**stamp, PullInput::Aborted),
            (Pull::Held(stamp, _), None) => (
                *stamp,
                match event {
                    _ if clicked => PullInput::Clicked,
                    Event::Up {
                        button: Button::Left,
                        at,
                    } => PullInput::Up(at),
                    Event::Escape => PullInput::Escaped,
                    _ => PullInput::Lost,
                },
            ),
        };
        *pull = None;
        Some(NativeEvent::Pull(stamp, ended))
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{DockEdge, DockPosition, Permille};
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
        Escape,
    }

    fn told(event: Option<NativeEvent>) -> Option<Told> {
        event.map(|event| match event {
            NativeEvent::Pointer(PeekEvent::HoverEntered) => Told::Entered,
            NativeEvent::Pointer(PeekEvent::HoverLeft) => Told::Left,
            NativeEvent::Pointer(PeekEvent::BarTapped) => Told::Tapped,
            NativeEvent::PeekClicked => Told::Clicked,
            NativeEvent::Picked(Pick::Retry(id)) => Told::Retry(id),
            NativeEvent::Picked(Pick::Escape(_)) => Told::Escape,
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
        pointer.press(Some(on(Hit::Action(peek::Action::Retry(5)))), None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Action(peek::Action::Retry(5)))))),
            Some(Told::Retry(5))
        );
        pointer.press(Some(on(Hit::Action(peek::Action::Retry(5)))), None);
        assert_eq!(
            told(pointer.release(Some(on(Hit::Action(peek::Action::Retry(6)))))),
            None
        );
        assert_eq!(
            told(pointer.release(Some(on(Hit::Action(peek::Action::Retry(5)))))),
            None,
            "a refused release uses the press up"
        );
        let escape = Hit::Action(peek::Action::Escape(
            kumochi_shell_core::escape::Escape::Clear,
        ));
        pointer.press(Some(on(escape)), None);
        assert_eq!(told(pointer.release(Some(on(escape)))), Some(Told::Escape));
        pointer.press(Some(on(escape)), None);
        assert_eq!(told(pointer.release(Some(on(Hit::Peek)))), None);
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

    /// Mutations: drop any one of the holds; hold a peek at rest under the pointer; keep the height
    /// once it is let go.
    #[test]
    fn a_new_height_waits_for_every_hold_the_pointer_has_on_the_dock() {
        use super::super::peek::sizes_changed;

        let g = DockGeometry {
            peek_opening: std::num::NonZeroU64::new(1),
            ..open(1.0, [0, 0, 1440, 900])
        };
        let rest = DockGeometry {
            visibility: Some(Visibility::Rest),
            ..g
        };
        sizes_changed(|sizes| sizes.taller = 24);
        let pointer = PeekPointer::default();
        let taller = |g| pointer.area(g).taller;
        assert_eq!(taller(g), 24);

        pointer.hover(true, AWAY);
        assert_eq!([taller(g), taller(rest)], [0, 24], "under the pointer");
        pointer.hover(false, AWAY);
        assert_eq!(taller(g), 24);

        pointer.press(Some(on(Hit::Peek)), None);
        assert_eq!(taller(g), 0, "pressed");
        pointer.drop_press();
        assert_eq!(taller(g), 24);

        assert!(pointer.press_bar([700, 40], g.area, g.scale, 3));
        assert_eq!(taller(rest), 0, "the bar pressed");
        pointer.dragged(moved(SIDE), None, Some(g));
        assert_eq!(taller(rest), 0, "the bar dragged");
        pointer.dragged(up(SIDE), None, Some(g));
        assert_eq!(taller(rest), 0, "dropped, its replay to come");
        sizes_changed(|sizes| sizes.taller = 48);
        assert!(pointer.settle(3));
        assert_eq!(taller(rest), 48, "the newest height");

        drop(pointer.ask_kumo(4, Origin::Dock, [700, 40], 1.0));
        assert_eq!(taller(g), 0, "Kumo pressed");
        drop(pointer.pulled(Event::SourceClosed));
        assert_eq!(taller(g), 48);
        sizes_changed(|sizes| sizes.taller = 0);
    }

    #[test]
    fn past_the_tap_the_drag_previews_and_its_drop_tells_the_saved_place_it_left() {
        let (pointer, g) = pressed_bar(3);
        assert!(matches!(
            pointer.dragged(moved([705, 40]), None, Some(g)),
            Dragged::Still
        ));
        assert!(matches!(
            pointer.dragged(moved(SIDE), None, Some(g)),
            Dragged::Previewed
        ));
        let left_half = Position::Along {
            edge: DockEdge::Left,
            permille: Permille::MID,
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
        let Dragged::Dropped {
            told:
                NativeEvent::BarReleased {
                    from,
                    position,
                    stamp,
                },
            stamp: 3,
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
        let Dragged::Clicked(click) = pointer.dragged(up([703, 40]), Some(on(Hit::Peek)), Some(g))
        else {
            panic!("a click");
        };
        assert_eq!(told(click), Some(Told::Clicked));
        assert_eq!(pointer.held_stamp(), None);
        let (pointer, g) = pressed_bar(2);
        assert!(matches!(
            pointer.dragged(up(SIDE), None, Some(g)),
            Dragged::Dropped { stamp: 2, .. }
        ));
        assert_eq!(
            told(pointer.release(Some(on(Hit::Peek)))),
            None,
            "a drop with no move first drops the tap too"
        );
        let (pointer, _) = pressed_bar(3);
        assert!(matches!(
            pointer.dragged(up(SIDE), None, None),
            Dragged::Lost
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
            Dragged::Lost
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

    /// Both docks judge a missing release by this table: one more check after the button reads
    /// up with nothing queued, ten while its release is queued, and a down check or a new press
    /// starts over.
    #[test]
    fn a_missing_release_is_lost_after_one_more_check_and_no_later() {
        let (pointer, _) = pressed_bar(1);
        assert!(!pointer.lost(Left::Up), "the first up check waits");
        assert!(pointer.lost(Left::Up), "the second in a row ends it");
        let (pointer, _) = pressed_bar(2);
        // Nine literal checks pin the policy boundary apart from the constant.
        for check in 1..10 {
            assert!(
                !pointer.lost(Left::Released),
                "a queued release waits: check {check}"
            );
        }
        assert!(pointer.lost(Left::Released), "and no more");
        let (pointer, _) = pressed_bar(3);
        assert!(!pointer.lost(Left::Released));
        assert!(
            pointer.lost(Left::Up),
            "a queued release that isn't is lost"
        );
        let (pointer, _) = pressed_bar(4);
        assert!(!pointer.lost(Left::Up));
        assert!(!pointer.lost(Left::Down), "held again");
        assert!(!pointer.lost(Left::Up), "so the count starts over");
        assert!(pointer.lost(Left::Up));
        assert!(!PeekPointer::default().lost(Left::Up), "nothing to lose");
    }

    fn step(told: Option<NativeEvent>) -> Option<(u64, PullInput)> {
        told.map(|told| match told {
            NativeEvent::Pull(stamp, input) => (stamp, input),
            _ => panic!("only a pull's steps are told"),
        })
    }

    /// Mutations: tell a waiting press's moves; let its release drop; keep the stamp alive.
    #[test]
    fn a_press_on_kumo_that_ends_before_its_grant_is_aborted_and_can_t_be_granted() {
        let ends = [up([5, 5]), Event::Escape, Event::SourceClosed];
        for end in ends {
            let pointer = PeekPointer::default();
            let Some(NativeEvent::GrabKumo(press, Origin::Dock, [3, 4])) =
                pointer.ask_kumo(7, Origin::Dock, [3, 4], 1.0)
            else {
                panic!("the press asks for its pull");
            };
            assert_eq!(press.upgrade().as_deref(), Some(&7));
            assert!(pointer.ask_kumo(8, Origin::Dock, [3, 4], 1.0).is_none());
            assert_eq!(step(pointer.pulled(moved([9, 9]))), None);
            assert_eq!(pointer.held_stamp(), None, "it has no capture yet");
            assert_eq!(step(pointer.pulled(end)), Some((7, PullInput::Aborted)));
            assert_eq!(press.upgrade(), None);
            assert!(pointer.hold_kumo(7).is_none() && !pointer.pulling());
            assert_eq!(step(pointer.pulled(end)), None, "told once");
        }
    }

    /// Mutations: end a pull off an app's window as the dock closes or moves; go on in pixels of
    /// another scale, or with no dock; keep a pull off a peek that closed.
    #[test]
    fn only_a_pull_off_the_peek_ends_as_the_dock_changes() {
        use crate::platform::shell::seat::Perched;
        use kumochi_shell_core::presence::geometry::Position;
        use kumochi_shell_core::presence::kumo::Body;

        let dock = |position, scale, visibility| {
            DockGeometry::new(position, [0, 0, 1440, 900], scale, Some(visibility))
        };
        let open = dock(Position::TopCenter, 1.0, Visibility::Open);
        let shut = dock(Position::TopCenter, 1.0, Visibility::Rest);
        let moved = dock(Position::BottomCenter, 1.0, Visibility::Open);
        let scaled = dock(Position::TopCenter, 1.5, Visibility::Open);
        let body = Body {
            floor: [300.0, 200.0],
            width: 32.0,
        };
        let app = Origin::App(Perched { revision: 1, body });
        for (origin, keeps) in [
            (Origin::Dock, [true, false, false, false, false]),
            (app, [true, true, true, false, false]),
        ] {
            for granted in [false, true] {
                let pointer = PeekPointer::default();
                drop(pointer.ask_kumo(7, origin, [3, 4], 1.0));
                assert!(!granted || pointer.hold_kumo(7).is_some());
                let kept =
                    [open, shut, moved, scaled, None].map(|new| pointer.keeps_pull(open, new));
                assert_eq!(kept, keeps, "{origin:?}, granted: {granted}");
            }
        }
    }

    /// On him where he sits, 32 points wide at each scale. Mutations: drop him, or send him home, for a
    /// click; forget that the press went away and came back, before its grant or after; measure the
    /// way in points at another scale.
    #[test]
    fn a_press_on_a_seated_kumo_is_a_click_until_it_goes_past_a_tap() {
        use kumochi_shell_core::presence::kumo::Body;

        for scale in [1.0_f32, 2.0] {
            let far = |points: i32| [300 + points * if scale > 1.5 { 2 } else { 1 }, 200];
            let body = Body {
                floor: [300.0, 200.0],
                width: 32.0 * f64::from(scale),
            };
            let app = Origin::App(Perched { revision: 1, body });
            let quick = PeekPointer::default();
            drop(quick.ask_kumo(7, app, far(0), scale));
            let ended = step(quick.pulled(up(far(0))));
            assert_eq!(ended, Some((7, PullInput::Aborted)), "before its grant");
            let ends = |origin, waiting: &[i32], held: &[i32], at: i32| {
                let pointer = PeekPointer::default();
                drop(pointer.ask_kumo(7, origin, far(0), scale));
                for at in waiting {
                    pointer.pulled(moved(far(*at)));
                }
                assert!(pointer.hold_kumo(7).is_some());
                for at in held {
                    pointer.pulled(moved(far(*at)));
                }
                step(pointer.pulled(up(far(at)))).expect("told").1
            };
            let up = |at| PullInput::Up(far(at));
            assert_eq!(ends(app, &[], &[], 0), PullInput::Clicked);
            assert_eq!(ends(app, &[3], &[5], 5), PullInput::Clicked);
            assert_eq!(
                ends(app, &[], &[], 6),
                up(6),
                "let go past it, no move told"
            );
            assert_eq!(ends(app, &[], &[6], 0), up(0), "and back");
            assert_eq!(ends(app, &[6], &[], 0), up(0), "before its grant");
        }
    }

    /// Mutations: tell no click before the grant, or after it; tell one past the tap, or for a press
    /// that went past it and came back; leave a release to click once Esc ended the press.
    #[test]
    fn a_press_on_kumo_in_the_peek_is_a_click_until_it_goes_past_a_tap() {
        for (scale, inside, outside) in [(1.0, 5, 6), (2.0, 11, 12)] {
            for granted in [false, true] {
                let pressed = || {
                    let pointer = PeekPointer::default();
                    pointer.press(Some(on(Hit::Kumo)), Some([300, 40]));
                    drop(pointer.ask_kumo(7, Origin::Dock, [300, 40], scale));
                    assert!(!granted || pointer.hold_kumo(7).is_some());
                    pointer
                };
                let pull = |at| {
                    if granted {
                        PullInput::Up(at)
                    } else {
                        PullInput::Aborted
                    }
                };
                let [near, far] = [inside, outside].map(|x| [300 + x, 40]);
                let let_go = |at| step(pressed().pulled(up(at)));
                assert_eq!(
                    let_go(near),
                    Some((7, PullInput::Clicked)),
                    "{scale} {granted}"
                );
                assert_eq!(let_go(far), Some((7, pull(far))), "{scale} {granted}");
                let back = pressed();
                back.pulled(moved(far));
                assert_eq!(step(back.pulled(up(near))), Some((7, pull(near))));
                let escaped = pressed();
                assert!(escaped.pulled(Event::Escape).is_some());
                assert_eq!(step(escaped.pulled(up(near))), None, "{scale} {granted}");
            }
        }
    }

    /// Mutations: drop the press with its refused pull; keep one that already went past a tap.
    #[test]
    fn a_press_on_kumo_whose_pull_is_refused_stays_an_ordinary_click() {
        for (went, clicked) in [([305, 40], Some(Told::Clicked)), ([306, 40], None)] {
            let pointer = PeekPointer::default();
            pointer.press(Some(on(Hit::Kumo)), Some([300, 40]));
            drop(pointer.ask_kumo(7, Origin::Dock, [300, 40], 1.0));
            pointer.pulled(moved(went));
            let press = pointer.may_click();
            drop(pointer.pulled(Event::SourceClosed));
            pointer.drop_press();
            pointer.keep_press(press);
            assert_eq!(told(pointer.release(Some(on(Hit::Kumo)))), clicked);
        }
    }

    /// Mutations: drop the moves made while waiting; let a right button's release drop.
    #[test]
    fn a_granted_pull_catches_up_steps_and_ends_once() {
        let right = Event::Up {
            button: Button::Right,
            at: [1, 1],
        };
        for (end, told) in [
            (up([5, 5]), PullInput::Up([5, 5])),
            (Event::Escape, PullInput::Escaped),
            (right, PullInput::Lost),
            (Event::SourceClosed, PullInput::Lost),
        ] {
            let pointer = PeekPointer::default();
            drop(pointer.ask_kumo(7, Origin::Dock, [3, 4], 1.0));
            pointer.pulled(moved([9, 9]));
            assert!(pointer.hold_kumo(6).is_none(), "a stale grant");
            let caught_up = Some((7, PullInput::Move([9, 9])));
            assert_eq!(step(pointer.hold_kumo(7)), caught_up);
            assert_eq!(pointer.held_stamp(), Some(7));
            assert_eq!(
                step(pointer.pulled(moved([2, 2]))),
                Some((7, PullInput::Move([2, 2])))
            );
            assert_eq!(step(pointer.pulled(end)), Some((7, told)));
            assert_eq!(step(pointer.pulled(end)), None);
            assert_eq!(pointer.held_stamp(), None);
        }
    }
}
