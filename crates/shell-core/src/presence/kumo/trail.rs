//! The puffs that follow a pulled Kumo: at most three small faceless clouds, earned by how far
//! he travels, each drifting and fading where it was left. Every length is in logical points in
//! one space that stays put for the whole pull. How it fits: docs/development/kumo.md,
//! "The puff trail".

use std::time::{Duration, Instant};

use kumochi_protocol::message::Look;

use super::math::{mix, smoothstep};
use super::{Motion, Rect, Vec2, v2};

/// How far he travels between puffs, and the least time between two.
const GAP: f32 = 25.0;
const INTERVAL: Duration = Duration::from_millis(52);
/// A step shorter than this is jitter, and a pause this long starts the travel again.
const JITTER: f32 = 0.55;
const PAUSE: Duration = Duration::from_millis(120);
/// The cosine between two steps under which he has turned back.
const TURNED: f32 = -0.38;
/// A puff's life, how fast it goes once he turns back, and how old the oldest must be before a
/// new one may take its place.
const LIFE: Duration = Duration::from_millis(305);
const RETIRE: Duration = Duration::from_millis(86);
const REPLACE_AFTER: Duration = LIFE.saturating_sub(Duration::from_millis(40));
/// How far inside the bounds a puff must start.
const INSET: Vec2 = v2(9.0, 8.0);

/// A cloud to draw: the middle of its drawn box and its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cloud {
    pub centre: Vec2,
    pub width: f32,
}

/// One puff at an instant. It has no face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Puff {
    pub cloud: Cloud,
    pub alpha: f32,
}

/// A puff as it was left.
#[derive(Clone, Copy, Debug)]
struct Stamp {
    at: Vec2,
    drift: Vec2,
    width: f32,
    born: Instant,
    retired: Option<Instant>,
}

/// The travel that earns the next puff.
#[derive(Clone, Copy, Debug)]
struct Travel {
    last: (Vec2, Instant),
    heading: Vec2,
    distance: f32,
    emitted: Option<Instant>,
    /// Which of the three sizes and sides comes next.
    next: usize,
}

/// One Kumo's puffs.
#[derive(Debug, Default)]
pub struct Trail {
    travel: Option<Travel>,
    /// A puff keeps its slot for life.
    stamps: [Option<Stamp>; 3],
    reduced: bool,
}

impl Trail {
    /// Reduced motion has no trail: any puffs go at once, and none are earned.
    pub fn set_motion(&mut self, motion: Motion) {
        self.reduced = motion == Motion::Reduced;
        if self.reduced {
            self.travel = None;
            self.stamps = [None; 3];
        }
    }

    /// The pulled body is shown at `centre`, which may earn a puff that starts inside `bounds`.
    /// The first call of a pull only says where it starts from.
    pub fn accept(&mut self, now: Instant, centre: Vec2, bounds: Rect) {
        if self.reduced {
            return;
        }
        let travel = self.travel.get_or_insert(Travel {
            last: (centre, now),
            heading: Vec2::default(),
            distance: 0.0,
            emitted: None,
            next: 0,
        });
        let step = centre - travel.last.0;
        let length = step.len();
        if length < JITTER {
            return;
        }
        let heading = v2(step.x / length, step.y / length);
        if now.saturating_duration_since(travel.last.1) >= PAUSE {
            travel.distance = 0.0;
        }
        travel.last = (centre, now);
        if heading.dot(travel.heading) < TURNED {
            travel.distance = 0.0;
            for stamp in self.stamps.iter_mut().flatten() {
                stamp.retired.get_or_insert(now);
            }
        }
        travel.heading = heading;
        travel.distance += length;
        let soon = travel
            .emitted
            .is_some_and(|at| now.saturating_duration_since(at) < INTERVAL);
        if travel.distance < GAP || soon {
            return;
        }
        travel.distance = 0.0;
        travel.emitted = Some(now);
        let (width, side) = [(14.0, 1.0), (11.0, -1.0), (12.5, 0.5)][travel.next];
        travel.next = (travel.next + 1) % self.stamps.len();
        let Vec2 { x, y } = heading;
        let lead = (26.0 * x).hypot(17.0 * y) + 10.0;
        let at = centre + v2(-x * lead - y * 3.0 * side, -y * lead + x * 3.0 * side);
        let lo = bounds.origin + INSET;
        let hi = bounds.origin + bounds.size - INSET;
        if !(lo.x..=hi.x).contains(&at.x) || !(lo.y..=hi.y).contains(&at.y) {
            return;
        }
        // An empty slot sorts first, then the oldest puff's.
        let born = |slot: &&mut Option<Stamp>| slot.map(|stamp| stamp.born);
        let young = |stamp: Stamp| now.saturating_duration_since(stamp.born) < REPLACE_AFTER;
        let Some(slot) = self.stamps.iter_mut().min_by_key(born) else {
            return;
        };
        if slot.is_some_and(young) {
            return;
        }
        *slot = Some(Stamp {
            at,
            drift: v2(-x * 6.0 - y * 4.0 * side, -y * 5.0 + x * 4.0 * side - 2.0),
            width,
            born: now,
            retired: None,
        });
    }

    /// The pull is over: what was left still fades, and nothing more is earned until the next
    /// [`Self::accept`] starts afresh.
    pub fn end(&mut self) {
        self.travel = None;
    }

    /// The puffs to draw at `now` behind the body as it shows, each in the same slot for life.
    /// `look` is the one that shows, Day or Dusk. A puff the body comes back over is gone for good.
    pub fn sample(&mut self, now: Instant, body: Cloud, look: Look) -> [Option<Puff>; 3] {
        // Day's puffs start bigger, show sooner and keep further off, to read on a pale ground.
        let (clearance, onset) = match look {
            Look::Dusk => (6.0, 0.043),
            Look::Day | Look::MatchSystem => (8.0, 0.021),
        };
        self.stamps.each_mut().map(|slot| {
            let stamp = (*slot)?;
            let age = now.saturating_duration_since(stamp.born);
            let retiring = stamp.retired.map(|at| now.saturating_duration_since(at));
            if age >= LIFE || retiring.is_some_and(|gone| gone >= RETIRE) {
                *slot = None;
                return None;
            }
            let age = age.as_secs_f32();
            let spread = 1.0 - (1.0 - age / LIFE.as_secs_f32()).powi(2);
            let centre = stamp.at + v2(stamp.drift.x * spread, stamp.drift.y * spread);
            let away = centre - body.centre;
            let separation = (away.x / (body.width * 0.5 + clearance))
                .hypot(away.y / (body.width * 0.3 + clearance));
            if separation <= 1.0 {
                *slot = None;
                return None;
            }
            let retirement = retiring.map_or(1.0, |gone| {
                1.0 - smoothstep(0.0, RETIRE.as_secs_f32(), gone.as_secs_f32())
            });
            let alpha = 0.86
                * smoothstep(0.0, onset, age)
                * (1.0 - smoothstep(0.068, LIFE.as_secs_f32(), age))
                * retirement
                * smoothstep(1.0, 1.29, separation);
            let width = match look {
                Look::Dusk => stamp.width * mix(0.85, 1.13, spread),
                Look::Day | Look::MatchSystem => {
                    (7.0 + 0.65 * stamp.width) * mix(1.0, 1.13, spread)
                }
            };
            (alpha > 0.0).then_some(Puff {
                cloud: Cloud { centre, width },
                alpha,
            })
        })
    }

    /// Whether another frame is owed: some puff is still to show or fade, as of the last sample.
    pub fn has_puffs(&self) -> bool {
        self.stamps.iter().any(Option::is_some)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use kumochi_protocol::message::Look;

    use super::{Cloud, Puff, Trail};
    use crate::presence::kumo::{Motion, Rect, v2};

    const BOUNDS: Rect = Rect {
        origin: v2(0.0, 0.0),
        size: v2(400.0, 300.0),
    };

    /// A 48 point Kumo pulled sideways, on a clock in milliseconds.
    struct Pull {
        trail: Trail,
        start: Instant,
        look: Look,
    }

    impl Pull {
        fn new(look: Look) -> Self {
            let mut pull = Self {
                trail: Trail::default(),
                start: Instant::now(),
                look,
            };
            pull.to(0, 100.0);
            pull
        }

        fn at(&self, ms: u64) -> Instant {
            self.start + Duration::from_millis(ms)
        }

        /// He is at `x` while the pull lasts.
        fn to(&mut self, ms: u64, x: f32) -> Vec<Puff> {
            let now = self.at(ms);
            self.trail.accept(now, v2(x, 100.0), BOUNDS);
            self.shown(ms, x)
        }

        fn shown(&mut self, ms: u64, x: f32) -> Vec<Puff> {
            let body = Cloud {
                centre: v2(x, 100.0),
                width: 48.0,
            };
            let now = self.at(ms);
            self.trail
                .sample(now, body, self.look)
                .into_iter()
                .flatten()
                .collect()
        }
    }

    /// `[x, y, width, alpha]`, as the approved study's own motion code gave them.
    fn check(puff: Puff, expected: [f32; 4]) {
        let Cloud { centre, width } = puff.cloud;
        for (got, want) in [centre.x, centre.y, width, puff.alpha]
            .into_iter()
            .zip(expected)
        {
            assert!((got - want).abs() < 0.0001, "{got} vs {want}: {puff:?}");
        }
    }

    #[test]
    fn a_pull_leaves_three_puffs_that_fade_while_he_holds() {
        for (look, first) in [
            (Look::Day, [88.613_01, 103.129, 16.234_996, 0.399_308_9]),
            (Look::Dusk, [88.613_01, 103.129, 12.152_835, 0.117_901_6]),
        ] {
            let mut pull = Pull::new(look);
            assert_eq!(pull.to(40, 124.0), []);
            assert!(!pull.trail.has_puffs(), "24 points earn nothing");
            assert_eq!(pull.to(50, 125.0), []);
            assert!(pull.trail.has_puffs(), "the new puff has yet to fade in");
            let puffs = pull.to(60, 135.0);
            assert_eq!(puffs.len(), 1);
            check(puffs[0], first);
            for (ms, x, count) in [
                (100, 166.0, 1),
                (102, 166.0, 1),
                (103, 167.0, 1),
                (123, 179.0, 2),
                (155, 207.0, 2),
                (175, 230.0, 3),
                (207, 240.0, 3),
            ] {
                assert_eq!(pull.to(ms, x).len(), count, "{ms} ms");
            }
            let held = pull.to(220, 240.0);
            assert_eq!(held.len(), 3, "a fourth never takes a young puff's place");
            if look == Look::Day {
                check(held[0], [84.175_49, 104.608_17, 17.782_95, 0.519_229_7]);
                check(held[2], [168.715_13, 101.5, 15.873_771, 0.86]);
            }
            for (ms, count) in [(354, 3), (355, 2), (408, 1), (459, 1), (460, 0)] {
                assert_eq!(pull.to(ms, 240.0).len(), count, "{ms} ms");
                assert_eq!(pull.trail.has_puffs(), count > 0, "{ms} ms");
            }
        }
    }

    #[test]
    fn turning_back_retires_the_trail_and_an_ended_pull_adds_nothing() {
        let mut pull = Pull::new(Look::Day);
        pull.to(50, 130.0);
        for (ms, x, expected) in [
            (
                60,
                180.0,
                Some([93.613_01, 103.129, 16.234_996, 0.399_308_9]),
            ),
            (
                65,
                175.0,
                Some([93.424_35, 103.191_89, 16.300_806, 0.689_504_4]),
            ),
            (
                90,
                157.0,
                Some([92.529_43, 103.490_19, 16.612_984, 0.684_229_3]),
            ),
            (
                145,
                157.0,
                Some([90.844_4, 104.051_87, 17.200_779, 0.011_543_2]),
            ),
            (151, 157.0, None),
            (155, 155.0, None),
            (176, 150.0, Some([191.797_79, 103.265_93, 14.394_588, 0.86])),
        ] {
            let puffs = pull.to(ms, x);
            assert_eq!(puffs.len(), usize::from(expected.is_some()), "{ms} ms");
            if let Some(expected) = expected {
                check(puffs[0], expected);
            }
        }
        pull.trail.end();
        let puffs = pull.shown(266, 110.0);
        assert_eq!(puffs.len(), 1, "what he left still fades");
        check(puffs[0], [194.572_53, 104.190_84, 15.245_276, 0.785_343]);
        assert_eq!(pull.shown(460, 110.0), []);
        assert!(!pull.trail.has_puffs());
        // The next pull starts its travel afresh, not from where the last one ended.
        assert_eq!(pull.to(500, 300.0), []);
        assert!(!pull.trail.has_puffs());
    }

    /// Whoever draws a slot moves it at once and shades it a frame or two later.
    #[test]
    fn a_puff_keeps_its_slot_while_others_end_and_start() {
        for look in [Look::Day, Look::Dusk] {
            let mut pull = Pull::new(look);
            let mut was = [None::<Puff>; 3];
            let (mut starts, mut ends) = (0, 0);
            for frame in 1..=200_u16 {
                let ms = u64::from(frame) * 7;
                // Two points a frame, then at rest until the last is gone.
                let x = 100.0 + 2.0 * f32::from(frame.min(120));
                pull.trail.accept(pull.at(ms), v2(x, 100.0), BOUNDS);
                let body = Cloud {
                    centre: v2(x, 100.0),
                    width: 48.0,
                };
                let shown = pull.trail.sample(pull.at(ms), body, look);
                for (was, now) in was.into_iter().zip(shown) {
                    match (was, now) {
                        (Some(was), Some(now)) => {
                            let moved = (now.cloud.centre - was.cloud.centre).len();
                            assert!(moved < 0.5, "{ms} ms: {moved} points");
                            let peaked = was.alpha > 0.8;
                            assert!(!peaked || was.alpha - now.alpha < 0.1, "{ms} ms: dimmed");
                        }
                        (Some(was), None) => {
                            assert!(was.alpha < 0.1, "{ms} ms: gone at {}", was.alpha);
                            ends += 1;
                        }
                        (None, Some(_)) => starts += 1,
                        (None, None) => {}
                    }
                }
                was = shown;
            }
            assert!(starts > 3, "{starts} puffs, so slots are used again");
            assert_eq!(ends, starts);
        }
    }

    #[test]
    fn a_body_coming_back_over_a_puff_takes_it_away() {
        let mut pull = Pull::new(Look::Day);
        pull.to(50, 130.0);
        assert_eq!(pull.shown(70, 130.0).len(), 1);
        assert_eq!(pull.shown(80, 95.0), []);
        assert!(!pull.trail.has_puffs());
    }

    #[test]
    fn the_oldest_of_three_gives_way_only_once_it_is_nearly_gone() {
        for (ms, replaced) in [(264, false), (265, true)] {
            let mut pull = Pull::new(Look::Day);
            for (ms, x) in [(0, 130.0), (60, 160.0), (120, 190.0)] {
                pull.to(ms, x);
            }
            let puffs = pull.to(ms, 220.0);
            assert_eq!(puffs.len(), if replaced { 2 } else { 3 }, "{ms} ms");
            let later = pull.shown(ms + 20, 220.0);
            assert_eq!(later.len(), 3, "{ms} ms");
            let has_new = later.iter().any(|puff| puff.cloud.centre.x > 170.0);
            assert_eq!(has_new, replaced, "{ms} ms");
        }
    }

    #[test]
    fn jitter_is_no_turn_and_a_pause_starts_the_travel_again() {
        let mut pull = Pull::new(Look::Day);
        pull.to(50, 130.0);
        pull.to(60, 129.5);
        assert_eq!(
            pull.shown(160, 129.5).len(),
            1,
            "half a point back is no turn"
        );
        for (pause, earns) in [(119, true), (120, false)] {
            let mut pull = Pull::new(Look::Day);
            pull.to(10, 120.0);
            pull.to(10 + pause, 130.0);
            assert_eq!(pull.trail.has_puffs(), earns, "{pause} ms");
        }
    }

    #[test]
    fn a_puff_that_would_start_outside_the_bounds_is_not_made() {
        // Rightward, a puff starts 36 points behind him; the left inset is 9.
        for (x, made) in [(45.0, true), (44.5, false)] {
            let mut trail = Trail::default();
            let start = Instant::now();
            trail.accept(start, v2(x - 25.0, 100.0), BOUNDS);
            trail.accept(start, v2(x, 100.0), BOUNDS);
            assert_eq!(trail.has_puffs(), made, "{x}");
        }
    }

    #[test]
    fn reduced_motion_has_no_trail() {
        let mut pull = Pull::new(Look::Day);
        pull.to(50, 130.0);
        assert!(pull.trail.has_puffs());
        pull.trail.set_motion(Motion::Reduced);
        assert!(!pull.trail.has_puffs(), "turned on mid-pull, it clears");
        pull.to(110, 180.0);
        assert_eq!(pull.to(170, 230.0), []);
        assert!(!pull.trail.has_puffs());
        pull.trail.set_motion(Motion::Full);
        pull.to(230, 240.0);
        pull.to(290, 270.0);
        assert!(pull.trail.has_puffs());
    }
}
