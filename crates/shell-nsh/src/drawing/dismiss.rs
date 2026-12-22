use kumochi_scene::geom::Vec2;
use kumochi_shell_core::presenter::DismissTarget;
use kumochi_shell_core::strings::Text;

use super::{Drawings, Driver, HostId, Instant, PhysicalPoint, PhysicalRect, Placed, Port, owner};

/// What a listed choice is good for: the same drawings, laid out on the same display.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    connection: u64,
    host: HostId,
    display_generation: u64,
    display: PhysicalRect,
    scale: u32,
    stage: Option<Placed>,
}

#[derive(PartialEq)]
pub(crate) struct Offer {
    place: Place,
    /// The whole presented frame a pointer choice is good for; none while anything moves.
    frame: Option<u64>,
    /// Why the choice before this offer took nothing.
    refused: Option<Refused>,
    pub(crate) targets: Vec<(DismissTarget, Option<Text>)>,
    /// Each target's `Presenter::dismiss_birth`, which a later drawing under its id doesn't share.
    births: Vec<u64>,
    pub(crate) names: Vec<Name>,
}

/// What else tells a listed target from the others.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Name {
    /// The drawing's own title: the model's words, so no Debug.
    pub(crate) title: Option<String>,
    /// Its side of the drawings that would read the same.
    pub(crate) side: Option<Text>,
}

/// Why a choice dismissed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The frame the pointer was offered isn't the one on screen, or lacks a step that arrived.
    Moving,
    /// The listed target went, its id is another drawing's, or the display changed.
    Changed,
}

#[cfg(test)]
impl Offer {
    pub(crate) fn for_panel_test() -> Self {
        let (mut painter, _stage) = kumochi_render::fixture::painter();
        let (host, _) = painter.open(Instant::now()).expect("fixture host");
        Self {
            place: Place {
                connection: 1,
                host,
                display_generation: 0,
                display: PhysicalRect {
                    origin: [0, 0],
                    size: [1280, 800],
                },
                scale: 1.0_f32.to_bits(),
                stage: None,
            },
            frame: Some(1),
            refused: None,
            targets: vec![(
                DismissTarget::Card(kumochi_protocol::message::SceneId(1)),
                Some(Text::Center),
            )],
            births: vec![1],
            names: vec![Name::default()],
        }
    }

    /// Two drawings side by side, one with a title.
    pub(crate) fn titled_for_panel_test(title: &str) -> Self {
        let card = |id| DismissTarget::Card(kumochi_protocol::message::SceneId(id));
        Self {
            targets: vec![
                (card(2), Some(Text::BottomCenter)),
                (card(1), Some(Text::BottomCenter)),
            ],
            births: vec![2, 1],
            names: vec![
                Name {
                    title: Some(title.to_owned()),
                    side: None,
                },
                Name {
                    title: None,
                    side: Some(Text::DismissLeft),
                },
            ],
            ..Self::for_panel_test()
        }
    }

    pub(crate) fn refused_for_panel_test() -> Self {
        Self::for_panel_test().after(Refused::Moving)
    }
}

impl Offer {
    pub(crate) fn after(self, refused: Refused) -> Self {
        Self {
            refused: Some(refused),
            ..self
        }
    }

    /// What the picker says above the list.
    pub(crate) fn notice(&self) -> Option<Text> {
        match self.refused {
            Some(Refused::Changed) => Some(Text::DismissChanged),
            Some(Refused::Moving) => Some(Text::DismissMoving),
            None => self.frame.is_none().then_some(Text::DismissMoving),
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
    /// The whole frame on screen, if it is the newest sample's.
    fn dismiss_frame(&self) -> Option<u64> {
        (!self.dirty)
            .then(|| self.painter.presented_submission(self.pose))
            .flatten()
    }

    fn dismiss_place(&self, connection: u64) -> Option<Place> {
        if self.cut
            || self.refuse
            || self.hold_blocks_dismissal()
            || !self.host.counted()
            || !self.scales_agree()
        {
            return None;
        }
        let (host, opened) = self.host_display?;
        let (display, scale) = (self.primary)()?;
        (self.host.tracked() == Some(host)
            && opened.origin == display.origin
            && opened.size == display.size
            && opened.scale.to_bits() == scale.to_bits()
            && scale.is_finite()
            && scale > 0.0)
            .then_some(Place {
                connection,
                host,
                display_generation: self.display_generation,
                display,
                scale: scale.to_bits(),
                stage: self.placed,
            })
    }

    pub(crate) fn offer_dismissal(&self, connection: u64) -> Option<Offer> {
        let place = self.dismiss_place(connection)?;
        let mut points = Vec::new();
        let (targets, births): (Vec<_>, _) = self
            .presenter
            .dismiss_targets()
            .into_iter()
            .filter_map(|target| {
                let birth = self.presenter.dismiss_birth(target)?;
                let point = self.presenter.dismiss_target_position(target);
                points.push(point);
                let position = point.and_then(|point| location(place, point));
                Some(((target, position), birth))
            })
            .unzip();
        let titles = targets
            .iter()
            .map(|(target, _)| self.presenter.dismiss_title(*target))
            .collect();
        let names = names(&targets, &points, titles);
        (!targets.is_empty()).then_some(Offer {
            place,
            frame: self.dismiss_frame(),
            refused: None,
            targets,
            births,
            names,
        })
    }
}

impl Driver<'_> {
    /// Dismisses the choice. A pointer over nothing dismisses nothing and isn't refused.
    pub(crate) fn dismiss(
        &mut self,
        offer: &Offer,
        choice: Choice,
        now: Instant,
    ) -> Result<(), Refused> {
        let place = self
            .generation()
            .and_then(|connection| self.drawings.dismiss_place(connection));
        if place != Some(offer.place) {
            return Err(Refused::Changed);
        }
        let presenter = &self.drawings.presenter;
        let effects = match choice {
            Choice::Point(_)
                if offer.frame.is_none() || self.drawings.dismiss_frame() != offer.frame =>
            {
                return Err(Refused::Moving);
            }
            Choice::Point(point) => {
                let picked = logical(
                    offer.place.display,
                    f32::from_bits(offer.place.scale),
                    point,
                )
                .filter(|at| {
                    !self.drawings.panel_site().is_some_and(|site| {
                        let rect = site.bounds();
                        let max = rect.origin + rect.size;
                        (rect.origin.x..max.x).contains(&at.x)
                            && (rect.origin.y..max.y).contains(&at.y)
                    })
                })
                .and_then(|point| presenter.pick_dismissal(point))
                .filter(|target| offer.targets.iter().any(|(listed, _)| target == listed));
                let Some(target) = picked else {
                    return Ok(());
                };
                if !presenter.dismiss_shown(target) {
                    return Err(Refused::Moving);
                }
                self.drawings.presenter.dismiss_presented(target, now)
            }
            Choice::Listed(target) => {
                let listed = offer
                    .targets
                    .iter()
                    .zip(&offer.births)
                    .find_map(|((listed, _), birth)| (*listed == target).then_some(*birth));
                if listed.is_none() || presenter.dismiss_birth(target) != listed {
                    return Err(Refused::Changed);
                }
                self.drawings.presenter.dismiss_listed(target, now)
            }
        };
        owner::scene_effects(self, effects);
        Ok(())
    }
}

/// Names `targets`, which stand at `points` under `titles`. Marks go by their numbers alone.
fn names(
    targets: &[(DismissTarget, Option<Text>)],
    points: &[Option<Vec2>],
    titles: Vec<Option<String>>,
) -> Vec<Name> {
    let read = |at: usize| match targets[at] {
        (DismissTarget::Card(_), position) => Some((&titles[at], position)),
        (DismissTarget::Mark(..), _) => None,
    };
    let sides: Vec<_> = (0..targets.len())
        .map(|at| {
            let alike = |other: &usize| read(at).is_some() && read(*other) == read(at);
            let alike = (0..targets.len()).filter(alike);
            side(points[at]?, alike.filter_map(|other| points[other]))
        })
        .collect();
    let named = titles.into_iter().zip(sides);
    named.map(|(title, side)| Name { title, side }).collect()
}

/// Which side of `alike`, itself among them, the drawing at `point` is: along the way they are
/// furthest apart, and none when they lie on one spot or it is the only one.
fn side(point: Vec2, alike: impl Iterator<Item = Vec2>) -> Option<Text> {
    let (low, high) = alike.fold((point, point), |(low, high), at| {
        (
            Vec2::new(low.x.min(at.x), low.y.min(at.y)),
            Vec2::new(high.x.max(at.x), high.y.max(at.y)),
        )
    });
    let across = high.x - low.x >= high.y - low.y;
    let (at, low, high, first, last) = if across {
        (
            point.x,
            low.x,
            high.x,
            Text::DismissLeft,
            Text::DismissRight,
        )
    } else {
        (
            point.y,
            low.y,
            high.y,
            Text::DismissUpper,
            Text::DismissLower,
        )
    };
    (low < high).then_some(if at <= low {
        first
    } else if at >= high {
        last
    } else {
        Text::DismissMiddle
    })
}

fn location(place: Place, point: Vec2) -> Option<Text> {
    let [width, height] = place.display.size;
    let scale = f32::from_bits(place.scale);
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
    use kumochi_protocol::message::SceneId;

    use super::{DismissTarget, PhysicalPoint, PhysicalRect, Text, Vec2, logical, names, side};

    /// Mutations: compare a titled drawing with an untitled one; compare drawings in different
    /// places; no side.
    #[test]
    fn only_drawings_with_one_title_in_one_place_say_their_sides() {
        let (center, top) = (Some(Text::Center), Some(Text::TopCenter));
        let listed = [
            (center, 90.0, None),
            (center, 50.0, Some("Rain")),
            (center, 10.0, None),
            (top, 5.0, None),
            (center, 70.0, Some("Rain")),
            (center, 95.0, Some("Snow")),
        ];
        let targets: Vec<_> = (1..)
            .zip(listed)
            .map(|(id, (position, ..))| (DismissTarget::Card(SceneId(id)), position))
            .collect();
        let points = listed.map(|(_, x, _)| Some(Vec2::new(x, 40.0)));
        let titles = listed.map(|(.., title)| title.map(str::to_owned)).to_vec();
        let named = names(&targets, &points, titles);
        let sides: Vec<_> = named.iter().map(|name| name.side).collect();
        let (left, right) = (Some(Text::DismissLeft), Some(Text::DismissRight));
        assert_eq!(sides, [right, left, left, None, right, None]);
    }

    /// Mutations: compare along the shorter way; call the middle one a side.
    #[test]
    fn drawings_that_read_alike_are_told_apart_by_side() {
        let sides = |at: &[[f32; 2]]| -> Vec<_> {
            let at: Vec<_> = at.iter().map(|&[x, y]| Vec2::new(x, y)).collect();
            at.iter()
                .map(|&point| side(point, at.iter().copied()))
                .collect()
        };
        let (left, middle, right) = (Text::DismissLeft, Text::DismissMiddle, Text::DismissRight);
        assert_eq!(sides(&[[9.0, 5.0]]), [None], "nothing to compare with");
        assert_eq!(
            sides(&[[90.0, 5.0], [10.0, 40.0]]),
            [Some(right), Some(left)]
        );
        assert_eq!(
            sides(&[[50.0, 0.0], [90.0, 0.0], [10.0, 0.0]]),
            [Some(middle), Some(right), Some(left)]
        );
        assert_eq!(
            sides(&[[10.0, 5.0], [12.0, 80.0]]),
            [Some(Text::DismissUpper), Some(Text::DismissLower)]
        );
        assert_eq!(sides(&[[7.0, 7.0], [7.0, 7.0]]), [None, None], "one spot");
    }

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
