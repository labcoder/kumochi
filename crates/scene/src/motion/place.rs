//! Presentation state survives activation independently of the animation clock.
use super::{PreparedActivation, SceneView};
use crate::{
    Begin,
    geom::{Affine, Rect},
    layout::{CardBand, CardRect, LayoutState},
    record::{ScreenDisplay, Surface},
    screen,
    text::Finite,
};

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct Placement {
    fit: Fit,
    pub(super) transform: Affine,
}

/// What places the drawing.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Fit {
    /// At its own scale until the host gives a stage.
    #[default]
    Free,
    /// The card and its transform come from the same full-stage fit.
    Stage {
        stage: CardBand,
        band: CardBand,
        card: CardRect,
        edges: CardBand,
    },
    /// A screen scene, which no stage moves: whether it is placed on its overlay.
    Screen { placed: bool },
}

impl Placement {
    fn staged(layout: &LayoutState, room: Option<Rect>, stage: CardBand, band: CardBand) -> Self {
        let (placed, edges, fits) = layout.project_in_band(room, stage, band);
        let (placed, edges) = if fits {
            (placed, edges)
        } else {
            let (placed, edges, _) = layout.project_in_band(room, band, band);
            (placed, edges)
        };
        Self {
            fit: Fit::Stage {
                stage,
                band,
                card: placed.card,
                edges,
            },
            transform: placed.transform,
        }
    }

    pub(super) fn for_layout(self, layout: &LayoutState, room: Option<Rect>) -> Self {
        match self.fit {
            Fit::Stage { stage, band, .. } => Self::staged(layout, room, stage, band),
            Fit::Free | Fit::Screen { .. } => self,
        }
    }
}

/// A free drawing's fit and the exact prefix that was on screen.
#[derive(Clone, Copy, Debug)]
pub struct RecoveryFit {
    room: Rect,
    revision: u32,
    activated: u32,
}

impl SceneView {
    /// The room `layout`, a later step of this view, holds with every step up to `last` prepared,
    /// and its place: where this view is while they all fit there at its scale, else centered on
    /// them. A declared canvas already holds its place.
    fn placed_for(&self, layout: &LayoutState, last: &LayoutState) -> (Option<Rect>, Placement) {
        let at = |room| (room, self.placement.for_layout(layout, room));
        let Some(room) = last.fit_room() else {
            return at(None);
        };
        // Rounding alone can shrink the scale by a few bits.
        let kept = self.placement.transform.0[0] * (1.0 - 1e-6);
        let held = self.layout.fit_room();
        held.map(|held| at(Some(last.room_about(held))))
            .filter(|(_, placement)| placement.transform.0[0] >= kept)
            .unwrap_or_else(|| at(Some(room)))
    }

    /// Keeps the place `shown` had, which this view replaces at a Stop.
    pub fn keep_place_of(&mut self, shown: &Self) {
        self.keep_room(shown.layout.fit_room());
    }

    /// The fit to carry across a reconnect for this drawing on the same stage.
    pub fn recovery_fit(&self) -> Option<RecoveryFit> {
        self.card_geometry()?;
        Some(RecoveryFit {
            room: self.layout.room?,
            revision: self.layout.revision(),
            activated: self.activated,
        })
    }

    /// Recovery can also include steps that hadn't reached the screen yet.
    pub fn restore_fit(&mut self, fit: RecoveryFit) {
        if self.layout.revision() == fit.revision && self.activated == fit.activated {
            self.keep_room(Some(fit.room));
        }
    }

    fn keep_room(&mut self, room: Option<Rect>) {
        self.layout.room = room;
        self.placement = self.placement.for_layout(&self.layout, self.layout.room);
    }

    /// The host box this view fits into, if it isn't free or screen-positioned.
    pub fn band(&self) -> Option<CardBand> {
        match self.placement.fit {
            Fit::Stage { band, .. } => Some(band),
            Fit::Free | Fit::Screen { .. } => None,
        }
    }

    /// The card round all a nonempty 2D drawing can show on the host's stage.
    pub fn card(&self) -> Option<CardRect> {
        let scale = self.placement.transform.0[0];
        self.card_geometry()
            .map(|(card, _)| self.layout.drawn_card(self.layout.room, card, scale))
    }

    /// What [`Self::card_geometry`] and [`Self::card`] will be once a later step leaves this view
    /// at `layout`, with every step up to `last` prepared.
    pub fn after(
        &self,
        layout: &LayoutState,
        last: &LayoutState,
    ) -> Option<[(CardRect, CardBand); 2]> {
        let (room, placement) = self.placed_for(layout, last);
        let Fit::Stage { card, edges, .. } = placement.fit else {
            return None;
        };
        let shown = layout.drawn_card(room, card, placement.transform.0[0]);
        Some([(card, edges), (shown, shown.0.into())])
    }

    /// The card of the whole fit, a declared canvas's empty parts included, which the drawing
    /// reserves on the host's stage, and its unrounded bounds for cutting free bands.
    pub fn card_geometry(&self) -> Option<(CardRect, CardBand)> {
        let Fit::Stage { card, edges, .. } = self.placement.fit else {
            return None;
        };
        (!self.paint.is_empty() && self.view.is_none()).then_some((card, edges))
    }

    /// Snaps the drawing into a host-selected box without preparing it again.
    pub fn set_stage(&mut self, stage: Rect) -> bool {
        self.set_band(stage, stage.into())
    }

    /// Fits against the whole stage, then moves into a free band without re-dividing rounded pixels.
    pub fn set_band(&mut self, stage: Rect, band: CardBand) -> bool {
        if matches!(self.placement.fit, Fit::Screen { .. }) {
            return false;
        }
        let placement = Placement::staged(&self.layout, self.layout.room, stage.into(), band);
        if self.placement == placement {
            return false;
        }
        self.placement = placement;
        true
    }

    /// Places a screen scene on an overlay covering `overlay`, through
    /// [`screen::placement`] with the header's stamped display and size. From then on the view
    /// ignores `set_stage`. Returns whether it is placed. When it isn't (no overlay display
    /// known, another display, an unstamped header), the view paints nothing until a later call
    /// places it. A header that isn't a screen scene's changes nothing.
    pub fn set_screen(&mut self, header: &Begin, overlay: Option<ScreenDisplay>) -> bool {
        if header.surface != Surface::Screen {
            return false;
        }
        let placed =
            header
                .display
                .zip(header.size)
                .zip(overlay)
                .and_then(|((display, size), overlay)| {
                    screen::placement(display, size.map(Finite::get), overlay)
                });
        self.placement.fit = Fit::Screen {
            placed: placed.is_some(),
        };
        self.placement.transform = placed.unwrap_or_default();
        placed.is_some()
    }

    /// Whether the view paints: not while its screen scene can't be placed.
    pub(super) fn placed(&self) -> bool {
        self.placement.fit != Fit::Screen { placed: false }
    }
}

impl Placement {
    /// The scale a placed screen scene draws at, before the window's own: its placement's area
    /// square root. Entrance motion scales an object about its pivot, so a frame sampled
    /// mid-entrance draws smaller, but the placement is where it settles. None for any other
    /// scene, or one not placed on its overlay.
    pub(super) fn screen_scale(self) -> Option<f32> {
        match self.fit {
            Fit::Screen { placed: true } => {
                let [a, b, c, d, ..] = self.transform.0;
                let scale = (a * d - b * c).abs().sqrt();
                scale.is_finite().then_some(scale)
            }
            _ => None,
        }
    }
}

impl PreparedActivation {
    /// Places the candidate of the view `shown` with every step up to `last` in mind.
    pub fn place_after(&mut self, shown: &SceneView, last: &LayoutState) {
        let (view, ..) = &mut *self.0;
        (view.layout.room, view.placement) = shown.placed_for(&view.layout, last);
    }

    /// Places the candidate before installation, without changing its source view.
    pub fn set_stage(&mut self, stage: Rect) {
        self.set_band(stage, stage.into());
    }

    /// Places the candidate in a band at its full-stage scale.
    pub fn set_band(&mut self, stage: Rect, band: CardBand) {
        let (view, ..) = &mut *self.0;
        view.set_band(stage, band);
    }
}
