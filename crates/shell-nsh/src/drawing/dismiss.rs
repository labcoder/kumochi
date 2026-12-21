use kumochi_scene::geom::Vec2;
use kumochi_shell_core::presenter::DismissTarget;
use kumochi_shell_core::strings::Text;

use super::{Drawings, Driver, HostId, Instant, PhysicalPoint, PhysicalRect, Port, owner};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Presentation {
    connection: u64,
    host: HostId,
    submission: u64,
    display_generation: u64,
    display: PhysicalRect,
    scale: u32,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Offer {
    presentation: Presentation,
    pub(crate) targets: Vec<(DismissTarget, Option<Text>)>,
}

#[cfg(test)]
impl Offer {
    pub(crate) fn for_panel_test() -> Self {
        let (mut painter, _stage) = kumochi_render::fixture::painter();
        let (host, _) = painter.open(Instant::now()).expect("fixture host");
        Self {
            presentation: Presentation {
                connection: 1,
                host,
                submission: 1,
                display_generation: 0,
                display: PhysicalRect {
                    origin: [0, 0],
                    size: [1280, 800],
                },
                scale: 1.0_f32.to_bits(),
            },
            targets: vec![(
                DismissTarget::Card(kumochi_protocol::message::SceneId(1)),
                Some(Text::Center),
            )],
        }
    }
}

impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offer")
            .field("targets", &self.targets.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Choice {
    Point(PhysicalPoint),
    Listed(DismissTarget),
}

impl Drawings {
    fn dismiss_presentation(&self, connection: u64) -> Option<Presentation> {
        if self.dirty
            || self.cut
            || self.refuse
            || self.line_drawn()
            || !self.host.counted()
            || !self.scales_agree()
        {
            return None;
        }
        let (host, opened) = self.host_display?;
        let submission = self.painter.presented_submission(self.pose)?;
        let (display, scale) = (self.primary)()?;
        (self.host.tracked() == Some(host)
            && opened.origin == display.origin
            && opened.size == display.size
            && opened.scale.to_bits() == scale.to_bits()
            && scale.is_finite()
            && scale > 0.0)
            .then_some(Presentation {
                connection,
                host,
                submission,
                display_generation: self.display_generation,
                display,
                scale: scale.to_bits(),
            })
    }

    pub(crate) fn offer_dismissal(&self, connection: u64) -> Option<Offer> {
        let presentation = self.dismiss_presentation(connection)?;
        let targets: Vec<_> = self
            .presenter
            .dismiss_targets()
            .into_iter()
            .map(|target| {
                let position = self
                    .presenter
                    .dismiss_target_position(target)
                    .and_then(|point| location(presentation, point));
                (target, position)
            })
            .collect();
        (!targets.is_empty()).then_some(Offer {
            presentation,
            targets,
        })
    }
}

impl Driver<'_> {
    pub(crate) fn dismiss(&mut self, offer: &Offer, choice: Choice, now: Instant) {
        let current = self
            .generation()
            .and_then(|connection| self.drawings.dismiss_presentation(connection));
        if current != Some(offer.presentation) {
            return;
        }
        let target = match choice {
            Choice::Point(point) => logical(
                offer.presentation.display,
                f32::from_bits(offer.presentation.scale),
                point,
            )
            .filter(|at| {
                !self.drawings.panel_site().is_some_and(|site| {
                    let rect = site.bounds();
                    let max = rect.origin + rect.size;
                    (rect.origin.x..max.x).contains(&at.x) && (rect.origin.y..max.y).contains(&at.y)
                })
            })
            .and_then(|point| self.drawings.presenter.pick_dismissal(point)),
            Choice::Listed(target) => Some(target),
        };
        if let Some(target) =
            target.filter(|target| offer.targets.iter().any(|(listed, _)| target == listed))
        {
            let effects = self.drawings.presenter.dismiss_presented(target, now);
            owner::scene_effects(self, effects);
        }
    }
}

fn location(presentation: Presentation, point: Vec2) -> Option<Text> {
    let [width, height] = presentation.display.size;
    let scale = f32::from_bits(presentation.scale);
    let third = |axis, size| {
        let size = f32::from(u16::try_from(size).ok()?);
        let at = axis * scale;
        Some(usize::from(at >= size / 3.0) + usize::from(at >= size * (2.0 / 3.0)))
    };
    let row = third(point.y, height)?;
    let column = third(point.x, width)?;
    Some(Text::POSITIONS[row * 3 + column])
}

fn logical(display: PhysicalRect, scale: f32, point: PhysicalPoint) -> Option<Vec2> {
    let [x, y] = [0, 1].map(|axis| {
        let offset = i64::from(point.0[axis]) - i64::from(display.origin[axis]);
        u16::try_from(offset).ok()
    });
    let (x, y) = (x?, y?);
    let [width, height] = display.size;
    (u32::from(x) < width && u32::from(y) < height)
        .then(|| Vec2::new(f32::from(x) / scale, f32::from(y) / scale))
}

#[cfg(test)]
mod tests {
    use super::{PhysicalPoint, PhysicalRect, Vec2, logical};

    #[test]
    fn the_pointer_is_relative_to_the_same_display_once_at_192_dpi() {
        let display = PhysicalRect {
            origin: [-2000, -500],
            size: [2000, 1000],
        };
        let pick = |point| logical(display, 2.0, PhysicalPoint(point));
        assert_eq!(pick([-1800, -420]), Some(Vec2::new(100.0, 40.0)));
        assert_eq!(pick([-2000, -500]), Some(Vec2::new(0.0, 0.0)));
        assert_eq!(pick([-2001, -500]), None);
        assert_eq!(pick([0, -500]), None);
        assert_eq!(pick([-2000, 500]), None);
    }
}
