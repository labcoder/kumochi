//! One bar press in its confirmed work area. Moving only previews; only its release can save.

use kumochi_protocol::message::{DockEdge, DockPosition};

use super::{DragOwner, End, Event, Outcome};
use crate::platform::input::Button;
use crate::presence::geometry::peek::{DockArea, pill_depth};
use crate::presence::geometry::{Position, permille};

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Preview,
    Click,
    Save { stamp: u64, position: DockPosition },
    Lost,
}

#[derive(Default)]
enum Preview {
    #[default]
    Saved,
    Moving(Position),
    AwaitingReplay {
        stamp: u64,
        at: Position,
    },
}

#[derive(Default)]
pub struct BarDrag {
    owner: DragOwner,
    start: [i32; 2],
    area: DockArea,
    scale: f32,
    preview: Preview,
}

impl BarDrag {
    pub fn press(
        &mut self,
        at: [i32; 2],
        area: impl Into<DockArea>,
        scale: f32,
        stamp: u64,
    ) -> bool {
        let area = area.into();
        if area.work[2] <= 0
            || area.work[3] <= 0
            || area.edge(DockEdge::Top)[2] <= 0
            || !scale.is_finite()
            || scale <= 0.0
            || self.awaiting_replay().is_some()
            || self.owner.press(Button::Left, stamp).is_none()
        {
            return false;
        }
        self.start = at;
        self.area = area;
        self.scale = scale;
        true
    }

    pub fn held_stamp(&self) -> Option<u64> {
        self.owner.live.map(|live| live.start)
    }

    pub fn preview(&self) -> Option<Position> {
        match self.preview {
            Preview::Saved => None,
            Preview::Moving(at) | Preview::AwaitingReplay { at, .. } => Some(at),
        }
    }

    pub fn awaiting_replay(&self) -> Option<u64> {
        match self.preview {
            Preview::AwaitingReplay { stamp, .. } => Some(stamp),
            _ => None,
        }
    }

    /// The source closed or changed: neither a held press nor a released preview survives it.
    pub fn cancel(&mut self) -> bool {
        self.owner.handle(Event::SourceClosed);
        !matches!(std::mem::take(&mut self.preview), Preview::Saved)
    }

    /// An unplaced release returns to the saved place, unless a newer gesture owns it.
    pub fn settle(&mut self, stamp: u64) -> bool {
        self.awaiting_replay() == Some(stamp) && self.cancel()
    }

    pub fn handle(&mut self, event: Event<[i32; 2]>) -> Action {
        let Some(live) = self.owner.live else {
            return Action::None;
        };
        let (at, released) = match self.owner.handle_at(event) {
            Outcome::Moved(_, at) => (at, false),
            Outcome::Ended(_, End::Released(at)) => (at, true),
            Outcome::Ended(..) => {
                self.preview = Preview::Saved;
                return Action::Lost;
            }
            Outcome::Ignored => return Action::None,
        };
        let scale = f64::from(self.scale);
        if self.preview().is_none() && within_tap(self.start, at, self.scale) {
            return if released {
                Action::Click
            } else {
                Action::None
            };
        }
        let [x, y, w, h] = self.area.work.map(i64::from);
        let [px, py] = at.map(i64::from);
        let to_top = match self.area.top {
            Some(_) if py < y.max(i64::from(pill_depth(scale))) => 0,
            Some(_) => py,
            None => (py - y).max(0),
        };
        let (_, edge, axis) = [
            (to_top, DockEdge::Top, 0),
            ((y + h - py).max(0), DockEdge::Bottom, 0),
            ((px - x).max(0), DockEdge::Left, 1),
            ((x + w - px).max(0), DockEdge::Right, 1),
        ]
        .into_iter()
        .min_by_key(|&(distance, _, _)| distance)
        .expect("four edges");
        let area = self.area.edge(edge);
        if released {
            let position = Position::snapped(edge, at[axis], area, self.scale)
                .expect("press validated the work area and scale");
            self.preview = Preview::AwaitingReplay {
                stamp: live.start,
                at: self.preview().unwrap_or_else(|| position.into()),
            };
            Action::Save {
                stamp: live.start,
                position,
            }
        } else {
            let along = f64::from(at[axis]) - f64::from(area[axis]);
            let position = Position::Along {
                edge,
                permille: permille(along, area[axis + 2], scale),
            };
            if self.preview() == Some(position) {
                return Action::None;
            }
            self.preview = Preview::Moving(position);
            Action::Preview
        }
    }
}

pub fn within_tap(start: [i32; 2], at: [i32; 2], scale: f32) -> bool {
    let [x, y] = at.map(f64::from);
    (x - f64::from(start[0])).hypot(y - f64::from(start[1])) < 6.0 * f64::from(scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presence::geometry::peek::DisplayTop;
    use kumochi_protocol::message::Permille;

    fn place(value: u16) -> Permille {
        Permille::new(value).expect("a test permille is within the span")
    }

    fn pressed() -> BarDrag {
        let mut drag = BarDrag::default();
        assert!(drag.press([-1080, -1344], [-2160, -1350, 2160, 1350], 1.5, 1));
        drag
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

    #[test]
    fn a_drag_over_either_inset_side_above_the_work_area_stays_on_top() {
        for (left, menu, from, to, permille, position) in [
            (72, 24, 82, 70, Permille::ZERO, DockPosition::TopLeft),
            (0, 24, 1918, 1930, Permille::MAX, DockPosition::TopRight),
            (72, 0, 82, 70, Permille::ZERO, DockPosition::TopLeft),
            (0, 0, 1918, 1930, Permille::MAX, DockPosition::TopRight),
        ] {
            let area = DockArea {
                work: [left, menu, 1928, 1124 - menu],
                top: Some(DisplayTop {
                    width: 2000,
                    cutout: None,
                }),
                ..DockArea::default()
            };
            let mut drag = BarDrag::default();
            assert!(drag.press([from, 3], area, 1.0, 1));
            assert_eq!(drag.handle(moved([to, 3])), Action::Preview);
            let preview = drag.preview();
            let saved = drag.handle(up([to, 3]));
            assert_eq!(
                (preview, saved),
                (
                    Some(Position::Along {
                        edge: DockEdge::Top,
                        permille,
                    }),
                    Action::Save { stamp: 1, position }
                )
            );
        }
    }

    #[test]
    fn six_logical_pixels_latch_and_only_release_snaps() {
        let mut drag = pressed();
        assert_eq!(drag.handle(moved([-1072, -1344])), Action::None);
        assert_eq!(drag.handle(moved([-1071, -1344])), Action::Preview);
        assert_eq!(
            drag.preview(),
            Some(Position::Along {
                edge: DockEdge::Top,
                permille: place(505)
            })
        );
        assert_eq!(
            drag.handle(up([-1080, -1344])),
            Action::Save {
                stamp: 1,
                position: DockPosition::TopCenter
            }
        );
        assert_eq!(drag.handle(up([-1080, -1344])), Action::None);
        let mut drag = pressed();
        assert_eq!(drag.handle(moved([-1073, -1338])), Action::Preview);
        assert_eq!(
            drag.preview(),
            Some(Position::Along {
                edge: DockEdge::Top,
                permille: place(504)
            })
        );
        assert_eq!(
            drag.handle(up([-3, -638])),
            Action::Save {
                stamp: 1,
                position: DockPosition::Along {
                    edge: DockEdge::Right,
                    permille: place(533)
                }
            }
        );
        assert_eq!(pressed().handle(up([-1072, -1344])), Action::Click);
    }

    #[test]
    fn no_lost_drag_can_click_or_save_on_a_later_release() {
        for event in [
            Event::Escape,
            Event::Preempt,
            Event::SourceClosed,
            Event::Move {
                at: [0, 0],
                pressed: None,
            },
            Event::CaptureLost {
                seq: 2,
                released: None,
            },
            Event::Up {
                at: [0, 0],
                button: Button::Right,
            },
        ] {
            let mut drag = pressed();
            assert_eq!(drag.handle(moved([-1080, -4])), Action::Preview);
            assert_eq!(
                drag.preview(),
                Some(Position::Along {
                    edge: DockEdge::Bottom,
                    permille: place(500)
                })
            );
            assert_eq!(drag.handle(event), Action::Lost);
            assert_eq!(drag.preview(), None);
            assert_eq!(drag.handle(up([-1080, -4])), Action::None);
        }
    }

    #[test]
    fn replay_settles_only_its_release_never_a_newer_gesture() {
        let mut drag = pressed();
        let at = [-1080, -4];
        let bottom = Some(Position::Along {
            edge: DockEdge::Bottom,
            permille: place(500),
        });
        drag.handle(moved(at));
        drag.handle(up(at));
        assert_eq!(drag.preview(), bottom);
        assert!(!drag.press(at, [-2160, -1350, 2160, 1350], 1.5, 2));
        assert!(drag.settle(1));
        assert_eq!(drag.preview(), None);
        assert!(drag.press([-1080, -1344], [-2160, -1350, 2160, 1350], 1.5, 3));
        drag.handle(moved(at));
        assert!(!drag.settle(1));
        assert_eq!(drag.preview(), bottom);
        drag.handle(up(at));
        assert!(!drag.settle(1));
        assert_eq!(drag.awaiting_replay(), Some(3));
        assert!(drag.cancel());
        assert!(!drag.settle(3));
        assert_eq!(drag.preview(), None);
    }
}
