//! Kumo off his perch. In the hand, the grabbed point is always the pointer's while his width
//! eases to the carried one; let go, he springs home from the pose he had. Every pose is worked
//! out from the instant, so the frames that show it never change where he is.

use std::f64::consts::TAU;
use std::time::Instant;

use super::Motion;
use crate::presence::geometry::peek::{KUMO_SILHOUETTE, KUMO_UNITS};

/// Kumo's width on the open peek, in the hand and on another app, in logical pixels.
pub const PEEK_WIDTH: f64 = 64.0;
pub const HELD_WIDTH: f64 = 48.0;
pub const PERCH_WIDTH: f64 = 32.0;

/// Kumo's spring: how long it takes to respond, in seconds, and its damping.
const RESPONSE: f64 = 0.30;
const DAMPING: f64 = 0.50;
/// How far past a new width he goes on the way to it at most: this many times a wider one, and a
/// narrower one over this.
pub const SWING: f64 = 1.17;
/// What is left of a move, in physical pixels, once it no longer shows.
const REST: f64 = 0.25;

/// Where the drawn cloud stands: the centre of its floor and its width, in physical screen
/// pixels. No width is no body.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Body {
    pub floor: [f64; 2],
    pub width: f64,
}

#[derive(Clone, Copy, Debug)]
enum Aim {
    /// The point grabbed, from the floor's centre in widths, stays at `at`.
    Hand {
        at: [f64; 2],
        grip: [f64; 2],
        width: f64,
    },
    Home(Body),
}

/// One Kumo in the hand or on the way home.
#[derive(Clone, Copy, Debug)]
pub struct Lift {
    aim: Aim,
    /// How far the pose was from the aim at `since`: across, down and in width.
    left: [f64; 3],
    since: Instant,
    motion: Motion,
}

impl Lift {
    /// Grabs the body `shown`, at rest or still on its way home, by the point `at`, to carry it
    /// `width` wide. A press beside the body, as on the perch it hasn't reached, takes hold of the
    /// cloud's nearest point, which springs to the pointer.
    pub fn grab(shown: Body, at: [i32; 2], width: f64, now: Instant) -> Self {
        let at = at.map(f64::from);
        let grip = nearest([0, 1].map(|i| (at[i] - shown.floor[i]) / shown.width));
        Self::toward(Aim::Hand { at, grip, width }, shown, now)
    }

    /// Goes `home` from the pose `shown`, from no hand: his perch went.
    pub fn leave(shown: Body, home: Body, now: Instant) -> Self {
        Self::toward(Aim::Home(home), shown, now)
    }

    fn toward(aim: Aim, shown: Body, now: Instant) -> Self {
        let (Aim::Hand { width, .. } | Aim::Home(Body { width, .. })) = aim;
        let mut lift = Self {
            aim,
            left: [0.0, 0.0, shown.width - width],
            since: now,
            motion: Motion::Full,
        };
        let bare = lift.body(now).floor;
        lift.left[0] = shown.floor[0] - bare[0];
        lift.left[1] = shown.floor[1] - bare[1];
        lift
    }

    /// Eases to `width` around the grabbed point, as on a display of another scale; nothing once let go
    /// or when no change would show.
    pub fn carry(&mut self, width: f64, now: Instant) {
        if let Aim::Hand {
            at,
            grip,
            width: was,
        } = self.aim
            && (was - width).abs() >= REST
        {
            let motion = self.motion;
            *self = Self::toward(Aim::Hand { at, grip, width }, self.body(now), now);
            self.set_motion(motion);
        }
    }

    /// Moves the grabbed point to `to`; nothing once let go.
    pub fn follow(&mut self, to: [i32; 2]) {
        if let Aim::Hand { at, .. } = &mut self.aim {
            *at = to.map(f64::from);
        }
    }

    /// Lets go: the body returns to `home` from the pose it has at `now`.
    pub fn return_to(&mut self, home: Body, now: Instant) {
        let motion = self.motion;
        *self = Self::toward(Aim::Home(home), self.body(now), now);
        self.set_motion(motion);
    }

    /// Reduced motion takes every pose straight to its aim, and full motion goes on from there.
    pub fn set_motion(&mut self, motion: Motion) {
        self.motion = motion;
        if motion == Motion::Reduced {
            self.left = [0.0; 3];
        }
    }

    /// Where it is going back to, once let go.
    pub fn home(&self) -> Option<Body> {
        match self.aim {
            Aim::Hand { .. } => None,
            Aim::Home(home) => Some(home),
        }
    }

    pub fn body(&self, now: Instant) -> Body {
        let part = spring(self.elapsed(now));
        let [x, y, wider] = self.left.map(|left| left * part);
        // The spring goes past by a part of the change, which can be more than all of a small width.
        let eased = |width: f64| {
            let least = if self.left[2] > 0.0 {
                width / SWING
            } else {
                0.0
            };
            (width + wider).max(least)
        };
        let (floor, width) = match self.aim {
            Aim::Hand { at, grip, width } => {
                let width = eased(width);
                ([0, 1].map(|i| at[i] - grip[i] * width), width)
            }
            Aim::Home(home) => (home.floor, eased(home.width)),
        };
        Body {
            floor: [floor[0] + x, floor[1] + y],
            width,
        }
    }

    /// Whether the pose has reached its aim, so only a new aim or a move changes it.
    pub fn settled(&self, now: Instant) -> bool {
        self.swing(now) < REST
    }

    /// The farthest from its aim the pose can still be from `now` on, in physical pixels.
    pub fn swing(&self, now: Instant) -> f64 {
        let [x, y, wider] = self.left;
        let swing = (-decay() * self.elapsed(now)).exp() / (1.0 - DAMPING * DAMPING).sqrt();
        x.hypot(y).max(wider.abs()) * swing
    }

    fn elapsed(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.since).as_secs_f64()
    }
}

/// The point of the cloud nearest to `point`, which is `point` itself on the cloud: both across and
/// down from the floor's centre, in widths.
fn nearest(point: [f64; 2]) -> [f64; 2] {
    let units = f64::from(KUMO_UNITS);
    let [x, y] = [point[0] * units, -point[1] * units];
    let (_, [x, y]) = KUMO_SILHOUETTE
        .map(|part| {
            let [cx, cy, half, radius] = part.map(f64::from);
            let core = x.clamp(cx - (half - radius), cx + (half - radius));
            let (dx, dy) = (x - core, y - cy);
            let far = dx.hypot(dy);
            let kept = (radius / far).min(1.0);
            (far - radius, [core + dx * kept, cy + dy * kept])
        })
        .into_iter()
        .min_by(|(a, _), (b, _)| a.total_cmp(b))
        .expect("the cloud has parts");
    [x / units, -y / units]
}

fn decay() -> f64 {
    DAMPING * TAU / RESPONSE
}

/// What is left of a move `t` seconds after it began at rest, of 1.
fn spring(t: f64) -> f64 {
    let turn = TAU / RESPONSE * (1.0 - DAMPING * DAMPING).sqrt();
    let (sin, cos) = (turn * t).sin_cos();
    (-decay() * t).exp() * (cos + decay() / turn * sin)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const HOME: Body = Body {
        floor: [720.0, 70.0],
        width: 64.0,
    };

    fn near(got: Body, want: Body) -> bool {
        let [x, y] = [0, 1].map(|i| (got.floor[i] - want.floor[i]).abs());
        x.max(y).max((got.width - want.width).abs()) < 1e-9
    }

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    /// Mutations: spring the point after the pointer; keep the grip in pixels.
    #[test]
    fn the_grabbed_point_never_leaves_the_pointer_while_the_body_eases_to_the_carried_width() {
        let start = Instant::now();
        let mut lift = Lift::grab(HOME, [736, 54], 48.0, start);
        assert!(near(lift.body(start), HOME), "a grab moves nothing");
        for (ms, at) in [(0, [736, 54]), (40, [900, 300]), (90, [-400, 1200])] {
            lift.follow(at);
            let body = lift.body(after(start, ms));
            // Grabbed a quarter of a width right of the floor's centre and a quarter above it.
            let held = [
                body.floor[0] + body.width / 4.0,
                body.floor[1] - body.width / 4.0,
            ];
            for (held, at) in held.into_iter().zip(at) {
                assert!(
                    (held - f64::from(at)).abs() < 1e-9,
                    "{ms} ms: {held} at {at}"
                );
            }
        }
        let later = after(start, 1000);
        assert!(!lift.settled(start) && lift.settled(later));
        assert!((lift.body(later).width - 48.0).abs() < 0.25);
    }

    /// From the hand on a display of 350% to the closed bar on one of 100%, and back. Mutations: damp
    /// the spring less; let him go past a small width by a part of the change; hold him to it from
    /// the start as he grows.
    #[test]
    fn he_goes_past_a_new_width_by_a_part_of_that_width_at_most() {
        let start = Instant::now();
        let bar = Body {
            width: 22.4,
            ..HOME
        };
        let held = Body {
            floor: [900.0, 400.0],
            width: 168.0,
        };
        let widths = |lift: Lift| (0..1000).map(move |ms| lift.body(after(start, ms)).width);

        let narrowest = widths(Lift::leave(held, bar, start)).fold(f64::MAX, f64::min);
        assert!(
            (22.4 / SWING..22.4 * 0.9).contains(&narrowest),
            "{narrowest}"
        );
        let mut lift = Lift::grab(held, [900, 390], 48.0, start);
        lift.carry(22.4, start);
        assert!(widths(lift).all(|width| width >= 22.4 / SWING));

        let lift = Lift::grab(bar, [720, 60], 168.0, start);
        assert!(near(lift.body(start), bar), "a grab moves nothing");
        let widest = widths(lift).fold(0.0, f64::max);
        assert!(widest > 168.0 * 1.1 && widest <= 168.0 * SWING, "{widest}");
    }

    /// Mutations: start the return from the pointer's pose at full width; from home.
    #[test]
    fn a_body_let_go_starts_from_its_own_pose_and_comes_to_rest_at_home() {
        let start = Instant::now();
        let mut lift = Lift::grab(HOME, [720, 60], 48.0, start);
        lift.follow([900, 400]);
        let dropped = after(start, 50);
        let shown = lift.body(dropped);
        assert_eq!(lift.home(), None);
        lift.return_to(HOME, dropped);
        assert_eq!(lift.home(), Some(HOME));
        assert!(near(lift.body(dropped), shown));
        lift.follow([0, 0]);
        assert!(near(lift.body(dropped), shown), "let go, no move counts");
        assert!(!lift.settled(after(dropped, 300)));
        let rest = after(dropped, 1000);
        assert!(lift.settled(rest));
        let body = lift.body(rest);
        assert!((body.floor[0] - 720.0).abs() < 0.25 && (body.floor[1] - 70.0).abs() < 0.25);
    }

    /// Mutations: jump to the new width; let the grabbed point slip as he grows; spring him where
    /// motion is reduced; start over for a width he has; grow him on the way home.
    #[test]
    fn a_new_carried_width_eases_in_around_the_grabbed_point() {
        let start = Instant::now();
        let mut lift = Lift::grab(HOME, [736, 54], 48.0, start);
        lift.follow([900, 300]);
        let crossed = after(start, 60);
        let shown = lift.body(crossed);
        lift.carry(96.0, crossed);
        assert!(near(lift.body(crossed), shown), "no jump");
        let once = lift;
        for ms in [100, 200, 1060] {
            lift.carry(96.0, after(start, ms));
            let body = lift.body(after(start, ms));
            assert!(near(body, once.body(after(start, ms))), "{ms} ms");
            let held = [
                body.floor[0] + body.width / 4.0,
                body.floor[1] - body.width / 4.0,
            ];
            assert!((held[0] - 900.0).abs() < 1e-9 && (held[1] - 300.0).abs() < 1e-9);
        }
        assert!((lift.body(after(start, 1060)).width - 96.0).abs() < 0.25);

        lift.set_motion(Motion::Reduced);
        lift.carry(48.0, crossed);
        assert!((lift.body(crossed).width - 48.0).abs() < 1e-9 && lift.settled(crossed));

        lift.return_to(HOME, crossed);
        lift.carry(96.0, crossed);
        assert_eq!(lift.home(), Some(HOME));
    }

    /// Mutation: hold him by where the point is on his perch.
    #[test]
    fn a_grab_during_the_return_holds_the_point_it_took_on_the_body_shown() {
        let start = Instant::now();
        let shown = Body {
            floor: [736.0, 80.0],
            width: 56.0,
        };
        // An eighth of the shown width right of its centre, and a quarter above its floor.
        let lift = Lift::grab(shown, [743, 66], 48.0, start);
        assert!(near(lift.body(start), shown));
        for ms in [40, 90, 200, 1000] {
            let body = lift.body(after(start, ms));
            let held = Body {
                floor: [743.0 - body.width / 8.0, 66.0 + body.width / 4.0],
                ..body
            };
            assert!(near(body, held), "{ms} ms");
        }
    }

    /// Mutations: hold him by a point off his body; by a corner of the box around him.
    #[test]
    fn a_grab_beside_the_body_brings_the_edge_of_its_nearest_lobe_to_the_pointer() {
        let start = Instant::now();
        let shown = Body {
            floor: [900.0, 400.0],
            width: 50.0,
        };
        // Level with him, the left lobe is nearest; from above on the left, the crown.
        let lobes = [
            ([720, 410], [-0.542, 0.365, 0.365]),
            ([720, 60], [-0.021, 0.542, 0.542]),
        ];
        for (at, [across, up, radius]) in lobes {
            let lift = Lift::grab(shown, at, 48.0, start);
            assert!(near(lift.body(start), shown));
            let body = lift.body(after(start, 1000));
            let unit = body.width / 1.82;
            let lobe = [body.floor[0] + across * unit, body.floor[1] - up * unit];
            let [x, y] = [0, 1].map(|i| f64::from(at[i]) - lobe[i]);
            assert!((x.hypot(y) - radius * unit).abs() < 0.25, "{at:?}");
        }
    }

    /// Mutation: keep the distance reduced motion skipped, and spring it again.
    #[test]
    fn full_motion_goes_on_from_the_pose_reduced_motion_went_to() {
        let start = Instant::now();
        let mut lift = Lift::grab(HOME, [720, 70], 48.0, start);
        lift.set_motion(Motion::Reduced);
        lift.set_motion(Motion::Full);
        let held = Body {
            width: 48.0,
            ..HOME
        };
        let soon = after(start, 50);
        assert!(near(lift.body(soon), held) && lift.settled(soon));
    }

    #[test]
    fn reduced_motion_is_at_its_aim_at_once() {
        let start = Instant::now();
        let mut lift = Lift::grab(HOME, [720, 70], 48.0, start);
        lift.set_motion(Motion::Reduced);
        lift.follow([900, 400]);
        let held = Body {
            floor: [900.0, 400.0],
            width: 48.0,
        };
        assert!(near(lift.body(start), held) && lift.settled(start));
        lift.return_to(HOME, start);
        assert!(near(lift.body(start), HOME) && lift.settled(start));
    }
}
