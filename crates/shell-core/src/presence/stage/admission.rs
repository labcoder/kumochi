//! A docked panel waits only for a matching drawing pose, and only for a bounded time.

use std::time::{Duration, Instant};

use kumochi_scene::geom::Rect;

use super::super::geometry::Position;
use super::machine::logical;

const WAIT: Duration = Duration::from_millis(100);

/// The dock geometry the drawing was placed against, before admitting any panel pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Site {
    pub position: Position,
    pub work: [i32; 4],
    pub panel: [i32; 4],
    pub scale: u32,
}

impl Site {
    /// The proposed panel in the drawing stage's coordinates.
    pub fn bounds(self) -> Rect {
        logical(self.panel, f32::from_bits(self.scale))
    }
}

/// One opening's wait. A new site or a new paint does not buy it more time.
#[derive(Debug)]
pub struct Wait {
    opening: u64,
    due: Instant,
    before: u64,
}

impl Wait {
    #[must_use]
    pub fn new(opening: u64, now: Instant, before: u64) -> Self {
        Self {
            opening,
            due: now + WAIT,
            before,
        }
    }

    #[must_use]
    pub fn due(&self) -> Instant {
        self.due
    }

    #[must_use]
    pub fn opening(&self) -> u64 {
        self.opening
    }

    /// A permit follows either an actually presented, current, clear pose or the deadline.
    #[must_use]
    pub fn allow(
        &self,
        now: Instant,
        site: Site,
        current: u64,
        presented: Option<u64>,
        clear: bool,
    ) -> Option<Permit> {
        (now >= self.due || (clear && current > self.before && presented == Some(current)))
            .then_some(Permit {
                opening: self.opening,
                due: self.due,
                site,
            })
    }
}

/// Passed to the native dock turn: before the deadline the site must still match the proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permit {
    opening: u64,
    due: Instant,
    site: Site,
}

impl Permit {
    #[must_use]
    pub fn allows(self, opening: u64, site: Site, now: Instant) -> bool {
        self.opening == opening && (now >= self.due || self.site == site)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_proof_cannot_travel_to_another_opening_or_site() {
        let at = Instant::now();
        let wait = Wait::new(15, at, 7);
        let site = Site {
            position: Position::Center,
            work: [0, 0, 1280, 800],
            panel: [400, 100, 480, 600],
            scale: 1.0_f32.to_bits(),
        };
        let moved = Site {
            panel: [480, 100, 480, 600],
            ..site
        };
        assert_eq!(wait.allow(at, site, 7, Some(7), true), None);
        assert_eq!(wait.allow(at, site, 9, Some(8), true), None);
        assert_eq!(wait.allow(at, site, 9, Some(9), false), None);
        let proof = wait
            .allow(at, site, 9, Some(9), true)
            .expect("the wanted pose is clear");
        assert!(proof.allows(15, site, at));
        assert!(!proof.allows(15, moved, at + Duration::from_millis(99)));
        assert!(proof.allows(15, moved, at + Duration::from_millis(100)));
        assert!(!proof.allows(16, site, at + Duration::from_millis(100)));
    }
}
