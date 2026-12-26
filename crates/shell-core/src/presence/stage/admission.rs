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
    offered: Option<Site>,
    rejected: Option<Site>,
}

impl Wait {
    #[must_use]
    pub fn new(opening: u64, now: Instant) -> Self {
        Self {
            opening,
            due: now + WAIT,
            offered: None,
            rejected: None,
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

    #[must_use]
    pub fn held(&self) -> bool {
        self.offered.is_none()
    }

    /// A permit follows either current proof of a clear site or the deadline.
    #[must_use]
    pub fn offer(&mut self, now: Instant, site: Site, clear: Option<Site>) -> Option<Permit> {
        if !self.held() || (now < self.due && (clear != Some(site) || self.rejected == Some(site)))
        {
            return None;
        }
        self.offered = Some(site);
        Some(Permit {
            opening: self.opening,
            due: self.due,
            site,
        })
    }

    /// The dock saw another site. It has no glass to close; wait for new proof or the same due.
    pub fn rejected(&mut self) {
        self.rejected = self.offered.take();
    }
}

/// Passed to the native dock turn: before the deadline the site must still match the proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permit {
    opening: u64,
    due: Instant,
    site: Site,
}

/// The dock found another site instead of consuming the permit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteChanged;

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
        let mut wait = Wait::new(15, at);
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
        assert_eq!(wait.offer(at, site, Some(moved)), None);
        assert_eq!(wait.offer(at, site, None), None);
        let proof = wait
            .offer(at, site, Some(site))
            .expect("the wanted pose is clear");
        assert!(proof.allows(15, site, at));
        assert!(!proof.allows(15, moved, at + Duration::from_millis(99)));
        assert!(proof.allows(15, moved, at + Duration::from_millis(100)));
        assert!(!proof.allows(16, site, at + Duration::from_millis(100)));
        wait.rejected();
        assert_eq!(
            wait.offer(at + Duration::from_millis(99), site, Some(site)),
            None
        );
        assert_eq!(
            wait.offer(at + Duration::from_millis(100), site, None),
            Some(proof)
        );
    }
}
