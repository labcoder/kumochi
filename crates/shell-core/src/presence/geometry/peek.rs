//! Settled placement and pointer ownership for the bare dock peek.

use kumochi_protocol::message::{DockEdge, DockWidth, Permille};

use super::{Position, along_center, rounded};
use crate::escape::Escape;
use crate::presence::kumo::Body;
use crate::presence::line::machine::RowSpans;

/// The centered second-line button's target, in logical pixels on the card.
pub const ACTION_WIDTH: f32 = 80.0;
pub const ACTION_HEIGHT: f32 = 24.0;
pub const ACTION_TOP: f32 = 50.0;
/// The top of the card's first line, in logical pixels on the card.
pub const CARD_TOP: f32 = 27.0;
/// The card's height under that top at 100% text, less [`CARD_FOOT`].
pub const CARD_ROOM: f32 = 61.0;
const CARD_FOOT: f32 = 4.0;

/// The button's width, top and height on a card grown for `text` times the usual text.
pub fn action_box(text: f32) -> [f32; 3] {
    [
        ACTION_WIDTH * text,
        CARD_TOP + (ACTION_TOP - CARD_TOP) * text,
        ACTION_HEIGHT * text,
    ]
}

/// The system's text size in whole percent, from 100 to the 225 Windows stops at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSize(u8);

impl Default for TextSize {
    fn default() -> Self {
        Self::USUAL
    }
}

impl TextSize {
    pub const USUAL: Self = Self(100);

    /// The nearest text size to `factor` times the usual one.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "clamped to 100 through 225"
    )]
    pub fn new(factor: f32) -> Self {
        if factor.is_finite() {
            Self((factor * 100.0).round().clamp(100.0, 225.0) as u8)
        } else {
            Self::default()
        }
    }

    pub fn factor(self) -> f32 {
        f32::from(self.0) / 100.0
    }
}

pub(crate) fn pill_depth(scale: f64) -> i32 {
    rounded(6.0 * scale)
}

/// A paint shape in physical pixels. The rectangle is `[x, y, width, height]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundedRect {
    pub rect: [i32; 4],
    pub radius: f32,
}

/// What a click in the proxy's hit region targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// The band opens the peek on hover or touch/pen tap, never the panel.
    Bar,
    /// A click in the open card or its corridor opens the panel.
    Peek,
    /// The same visible button must still be shown at both ends of the press.
    Action(Action),
    /// Kumo himself: a press pulls him off, and its release clicks nothing.
    Kumo,
}

/// The peek's one button, on its second line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The link's recovery offer.
    Retry(u64),
    /// Esc's `Stop` or `Clear`, as shown, while Windows refuses plain Esc with a drawing shown, and
    /// the connection it was shown for.
    Escape(Escape, u64),
}

/// The hit and input source at one end of a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    /// The shape that owns the point.
    pub hit: Hit,
    /// A touch or pen contact rather than an ordinary mouse button.
    pub touch_or_pen: bool,
}

/// What the dock requests after a matching release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// A contact on the bar keeps the peek open.
    BarTapped,
    /// A click on the card or corridor requests typing.
    OpenTyping,
    Action(Action),
}

impl Press {
    /// Both ends must belong to the same target and input source.
    pub fn released_on(self, target: Option<Self>) -> Option<Click> {
        if Some(self) != target {
            return None;
        }
        match self.hit {
            Hit::Bar => self.touch_or_pen.then_some(Click::BarTapped),
            Hit::Peek => Some(Click::OpenTyping),
            Hit::Action(action) => Some(Click::Action(action)),
            Hit::Kumo => None,
        }
    }
}

/// Which of the bare peek's shapes own input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Rest,
    Open,
}

/// The drawn cloud's width in its own units, whose floor is at 0.
pub const KUMO_UNITS: f32 = 1.82;

/// The cloud's base and three lobes, each a centre and half size in its units, y up.
pub const KUMO_SILHOUETTE: [[f32; 4]; 4] = [
    [0.01, 0.19, 0.56, 0.19],
    [-0.542, 0.365, 0.365, 0.365],
    [-0.021, 0.542, 0.542, 0.542],
    [0.5625, 0.333, 0.354, 0.354],
];

/// The same placement supplies the paint shapes and the hit rows. Kumo is an input shape only
/// where [`Shapes::with_kumo_body`] adds him, the trail never is, and the panel's window owns
/// its own input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shapes {
    pill: RoundedRect,
    card: RoundedRect,
    kumo: [i32; 4],
    panel: RoundedRect,
    band: [i32; 4],
    corridor: [i32; 4],
    /// Kumo where he takes a press; no width where he takes none.
    kumo_body: Body,
    text: TextSize,
}

/// The usable desktop and, where a dock may sit over the menu, the primary display's top; then what
/// the peek and panel are sized for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DockArea {
    pub work: [i32; 4],
    pub top: Option<DisplayTop>,
    /// The text size the peek and panel grow with.
    pub text: TextSize,
    /// How much taller the peek's card is than its usual height, in logical pixels, for the lines a
    /// wrapped shortcut hint adds.
    pub taller: u16,
    pub widths: Widths,
}

/// How wide the peek and the docked panel are at 100% text, in logical pixels, before the text grows
/// them and the work area limits them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Widths {
    pub peek: u16,
    pub panel: u16,
}

impl Default for Widths {
    fn default() -> Self {
        Self::USUAL
    }
}

impl Widths {
    pub const USUAL: Self = Self {
        peek: 340,
        panel: 520,
    };
}

impl From<DockWidth> for Widths {
    fn from(choice: DockWidth) -> Self {
        match choice {
            DockWidth::Small => Self::USUAL,
            DockWidth::Medium => Self {
                peek: 480,
                panel: 720,
            },
            DockWidth::Large => Self {
                peek: 600,
                panel: 900,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayTop {
    pub width: i32,
    /// The camera housing's left, exclusive right and bottom, on physical pixels.
    pub cutout: Option<[i32; 3]>,
}

impl DisplayTop {
    fn inset(self, left: i32, width: i32) -> i32 {
        match self.cutout {
            Some([lo, hi, bottom]) if left < hi && left + width > lo => bottom,
            _ => 0,
        }
    }
}

impl From<[i32; 4]> for DockArea {
    fn from(work: [i32; 4]) -> Self {
        Self {
            work,
            ..Self::default()
        }
    }
}

impl DockArea {
    pub(crate) fn edge(self, edge: DockEdge) -> [i32; 4] {
        match (edge, self.top) {
            (DockEdge::Top, Some(top)) => {
                [0, 0, top.width, self.work[1].saturating_add(self.work[3])]
            }
            _ => self.work,
        }
    }

    /// The card and the panel grown with the text, before the work area limits them. Whole points, as
    /// they are at 100% text.
    fn grown(self) -> ([f64; 2], [f64; 2]) {
        let text = f64::from(self.text.0) / 100.0;
        let grown = |usual: f64| (usual * text).round();
        let [card, panel] =
            [self.widths.peek, self.widths.panel].map(|usual| grown(f64::from(usual)));
        let foot = f64::from(CARD_TOP + CARD_FOOT) + f64::from(CARD_ROOM) * text;
        let card_height = foot.round() + f64::from(self.taller);
        ([card, card_height], [panel, grown(600.0)])
    }

    pub fn envelope_bounds(self, position: Position) -> [i32; 4] {
        self.edge(position.edge_place().0)
    }
}

impl Position {
    fn edge_place(self) -> (DockEdge, Permille) {
        let (end, mid) = (Permille::MAX, Permille::MID);
        match self {
            Self::TopLeft => (DockEdge::Top, Permille::ZERO),
            Self::TopCenter | Self::Center => (DockEdge::Top, mid),
            Self::TopRight => (DockEdge::Top, end),
            Self::MiddleLeft => (DockEdge::Left, mid),
            Self::MiddleRight => (DockEdge::Right, mid),
            Self::BottomLeft => (DockEdge::Bottom, Permille::ZERO),
            Self::BottomCenter => (DockEdge::Bottom, mid),
            Self::BottomRight => (DockEdge::Bottom, end),
            Self::Along { edge, permille } => (edge, permille),
        }
    }

    /// Place the dock's shapes in a physical work area at its current scale. The card and panel
    /// grow with the text, the panel's width to half the work area. Returns `None` if
    /// the inputs are invalid or the edge insets leave no room for the pill, card and panel:
    /// one place yields every shape or none.
    pub fn peek_shapes(self, area: impl Into<DockArea>, scale: f32) -> Option<Shapes> {
        let area = area.into();
        let [x, y, width, height] = area.work;
        if width <= 0 || height <= 0 || !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let right = x.checked_add(width)?;
        y.checked_add(height)?;
        let (edge, permille) = self.edge_place();
        let ([card_width, card_height], [panel_width, panel_height]) = area.grown();
        let (span, depth, card_span, card_depth, card_inset) = match edge {
            DockEdge::Top => (width, height, card_width, card_height, 64.0),
            DockEdge::Bottom => (width, height, card_width, card_height, 30.0),
            DockEdge::Left | DockEdge::Right => (height, width, card_height, card_width, 30.0),
        };
        let scale = f64::from(scale);
        let px = |dp: f64| rounded(dp * scale);
        let margin = px(12.0);
        let top = area.top.filter(|_| edge == DockEdge::Top);
        if top.is_some_and(|t| x < 0 || y < 0 || right > t.width) {
            return None;
        }
        let bar_span = top.map_or(span, |t| t.width);
        let center = along_center(bar_span, scale, permille);
        // Each shape is a window's frame or is laid out from one.
        let whole = |along: i32| whole(along, scale);
        let bar_start = |size: i32| whole(center - size / 2).clamp(0, bar_span - size);
        let pill_span = px(64.0).min(bar_span);
        let offset = top.map_or(0, |_| x);
        let rise = match top {
            Some(t) => y.checked_sub(t.inset(bar_start(pill_span), pill_span))?,
            None => 0,
        };
        let card_inset = px(card_inset).checked_sub(rise)?.max(0);
        if margin > (span - 1) / 2 || card_inset >= depth || margin >= depth - card_inset {
            return None;
        }
        let card_span = px(card_span).min(span - 2 * margin);
        let card_depth = px(card_depth).min(depth - card_inset - margin);
        let pill_depth = pill_depth(scale);
        let pill_inset = if top.is_some() { -rise } else { px(5.0) };
        if pill_depth == 0 {
            return None;
        }
        let panel_inset = px(24.0).checked_sub(rise.min(0))?;
        let panel_height = px(panel_height).min(height - px(48.0));
        let panel_width = px(panel_width).min(whole(width / 2).max(px(520.0)));
        let (panel_span, panel_depth) = match edge {
            DockEdge::Top | DockEdge::Bottom => (panel_width, panel_height),
            DockEdge::Left | DockEdge::Right => (panel_height, panel_width),
        };
        let panel_span = panel_span.min(span - 2 * margin);
        let panel_depth = panel_depth.min(depth - panel_inset - margin);
        if panel_span <= 0 || panel_depth <= 0 {
            return None;
        }

        let start =
            |size: i32| (whole(center - size / 2) - offset).clamp(margin, span - size - margin);
        let band_span = px(96.0).min(bar_span);
        let band_start = bar_start(band_span) - offset;
        let rect = |[along, inward, span, depth]: [i32; 4]| match edge {
            DockEdge::Top => [x + along, y + inward, span, depth],
            DockEdge::Bottom => [x + along, y + (height - inward - depth), span, depth],
            DockEdge::Left => [x + inward, y + along, depth, span],
            DockEdge::Right => [x + (width - inward - depth), y + along, depth, span],
        };
        let kumo = px(64.0);
        let card_start = start(card_span);
        let card_start = match edge {
            DockEdge::Left | DockEdge::Right => card_start.max(kumo.min(span - card_span - margin)),
            DockEdge::Top | DockEdge::Bottom => card_start,
        };
        let card = RoundedRect::new(
            rect([card_start, card_inset, card_span, card_depth]),
            22.0 * scale,
        );
        let [card_x, card_y, card_width, _] = card.rect;
        let kumo_x = card_x.checked_add(whole((card_width - kumo) / 2))?;
        kumo_x.checked_add(kumo)?;
        Some(Shapes {
            pill: RoundedRect::new(
                rect([
                    bar_start(pill_span) - offset,
                    pill_inset,
                    pill_span,
                    pill_depth,
                ]),
                3.0 * scale,
            ),
            card,
            kumo: [kumo_x, card_y.checked_sub(kumo)?, kumo, kumo],
            panel: RoundedRect::new(
                rect([start(panel_span), panel_inset, panel_span, panel_depth]),
                22.0 * scale,
            ),
            band: rect([band_start, -rise, band_span, px(24.0)]),
            corridor: rect([band_start, -rise, band_span, card_inset + rise]),
            kumo_body: Body::default(),
            text: area.text,
        })
    }
}

/// `along` on the nearest whole logical pixel where the scale has them, the only place a Mac's
/// window sits; unmoved at any other scale.
fn whole(along: i32, scale: f64) -> i32 {
    let step = if scale.fract() == 0.0 {
        rounded(scale)
    } else {
        1
    };
    along
        .saturating_add(step / 2)
        .div_euclid(step)
        .saturating_mul(step)
}

/// The columns Kumo's `body` owns in row `y`: from its leftmost part there to its rightmost, the
/// gaps between them too. The parts are the drawn body's without its soft joins, so on the
/// peek, at up to 225%, neither outline is over a physical pixel outside the other.
pub fn body_span(body: Body, y: i32) -> Option<[i32; 2]> {
    let Body {
        floor: [x, floor],
        width,
    } = body;
    let unit = width / f64::from(KUMO_UNITS);
    if unit <= 0.0 {
        return None;
    }
    let up = (floor - f64::from(y) - 0.5) / unit;
    let mut ends: Option<[f64; 2]> = None;
    for part in KUMO_SILHOUETTE {
        let [cx, cy, half, radius] = part.map(f64::from);
        let dy = up - cy;
        if up < 0.0 || dy.abs() > radius {
            continue;
        }
        let reach = half - radius + (radius * radius - dy * dy).sqrt();
        let [left, right] = ends.unwrap_or([cx, cx]);
        ends = Some([left.min(cx - reach), right.max(cx + reach)]);
    }
    let [left, right] = ends?;
    let [left, right] = [left, right].map(|end| rounded(x + end * unit));
    (left < right).then_some([left, right])
}

/// The whole pixels around every row [`body_span`] gives `body`, `[x, y, width, height]`.
pub fn body_bounds(body: Body) -> [i32; 4] {
    let [x, floor] = body.floor;
    let width = body.width.max(0.0);
    let [left, top] = [x - width, floor - width].map(|side| rounded(side.floor()));
    let [right, bottom] = [x + width, floor].map(|side| rounded(side.ceil()));
    [left, top, right - left, bottom - top]
}

impl Shapes {
    /// These shapes with Kumo's settled `body` taking its own presses; none takes none.
    #[must_use]
    pub fn with_kumo_body(mut self, body: Option<Body>) -> Self {
        self.kumo_body = body.unwrap_or_default();
        self
    }

    fn kumo_span(&self, y: i32) -> Option<[i32; 2]> {
        body_span(self.kumo_body, y)
    }

    pub fn pill(&self) -> RoundedRect {
        self.pill
    }

    pub fn card(&self) -> RoundedRect {
        self.card
    }

    /// Kumo's 64-pixel square, centred on the card's upper side. The square owns no input.
    pub fn kumo(&self) -> [i32; 4] {
        self.kumo
    }

    /// The docked panel's settled rectangle: centred on the bar, 24 from its edge.
    pub fn panel(&self) -> RoundedRect {
        self.panel
    }

    /// Bounding rectangle of the open corridor and card, in physical screen coordinates.
    pub fn bounds(&self) -> [i32; 4] {
        let [cx, cy, cw, ch] = self.card.rect;
        let [x, y, w, h] = self.corridor;
        let left = x.min(cx);
        let top = y.min(cy);
        [
            left,
            top,
            (x + w).max(cx + cw) - left,
            (y + h).max(cy + ch) - top,
        ]
    }

    /// The rectangles that hold every row owned at `visibility`, for an input surface made of
    /// rectangles: the band at rest; the corridor and the card when open, which own every pixel
    /// of the rows but the card's rounded corners.
    pub fn owned_rects(&self, visibility: Visibility) -> [Option<[i32; 4]>; 2] {
        match visibility {
            Visibility::Rest => [Some(self.band), None],
            Visibility::Open => [Some(self.corridor), Some(self.card.rect)],
        }
    }

    /// Pad the bounds by 32 logical pixels, and the card by 78 above it, where Kumo sits with its
    /// light, clipped to the work area used for placement.
    pub fn envelope(&self, area: [i32; 4], scale: f32) -> [i32; 4] {
        let [ax, ay, aw, ah] = area;
        let [x, y, w, h] = self.bounds();
        let px = |dp: f64| rounded(dp * f64::from(scale));
        let pad = px(32.0);
        let perch = self.card.rect[1].saturating_sub(px(78.0));
        let left = x.saturating_sub(pad).max(ax);
        let top = y.saturating_sub(pad).min(perch).max(ay);
        let right = (x + w).saturating_add(pad).min(ax + aw);
        let bottom = (y + h).saturating_add(pad).min(ay + ah);
        [left, top, right - left, bottom - top]
    }

    /// Sorted, disjoint, half-open spans in physical screen coordinates. Only the band is owned
    /// at rest. When open, the corridor already contains the band, and Kumo can add a third span.
    pub fn row_spans(&self, y: i32, visibility: Visibility) -> RowSpans {
        let mut rows = RowSpans::default();
        if visibility == Visibility::Rest {
            rows[0] = span(self.band, y);
            return rows;
        }
        let mut spans = [span(self.corridor, y), self.card.span(y), self.kumo_span(y)];
        spans.sort_unstable();
        let mut last = 0;
        for [left, right] in spans.into_iter().flatten() {
            match &mut rows[last] {
                Some(row) if left <= row[1] => row[1] = row[1].max(right),
                Some(_) => {
                    last += 1;
                    rows[last] = Some([left, right]);
                }
                row => *row = Some([left, right]),
            }
        }
        rows
    }

    /// Classify a point using the same rows the proxy owns. The band takes precedence over Kumo
    /// and the corridor, so clicking the bar never opens the panel, and Kumo over what he stands on.
    pub fn hit(&self, [x, y]: [i32; 2], visibility: Visibility) -> Option<Hit> {
        let contains = |[left, right]: [i32; 2]| (left..right).contains(&x);
        if span(self.band, y).is_some_and(contains) {
            Some(Hit::Bar)
        } else if visibility == Visibility::Open && self.kumo_span(y).is_some_and(contains) {
            Some(Hit::Kumo)
        } else if visibility == Visibility::Open
            && (self.bar_or_corridor([x, y]) || self.card.span(y).is_some_and(contains))
        {
            Some(Hit::Peek)
        } else {
            None
        }
    }

    /// A button refines an already-owned card hit. It never adds a pixel to the mask.
    pub fn hit_with_action(
        &self,
        point: [i32; 2],
        visibility: Visibility,
        scale: f32,
        action: Option<Action>,
    ) -> Option<Hit> {
        let mut hit = self.hit(point, visibility)?;
        if hit == Hit::Peek
            && let Some(action) = action
        {
            let [x, y, width, _] = self.card.rect;
            let px = |dp| rounded(f64::from(dp) * f64::from(scale));
            let [w, top, height] = action_box(self.text.factor()).map(px);
            let w = w.min(width);
            let left = x + (width - w) / 2;
            let dy = i64::from(point[1]) - i64::from(y) - i64::from(top);
            if (left..left + w).contains(&point[0])
                && (0..i64::from(height)).contains(&dy)
                && self
                    .card
                    .span(point[1])
                    .is_some_and(|[l, r]| (l..r).contains(&point[0]))
            {
                hit = Hit::Action(action);
            }
        }
        Some(hit)
    }

    /// Of the confirmed hits, only the band and corridor can start a drag, never the card.
    pub fn bar_or_corridor(&self, [x, y]: [i32; 2]) -> bool {
        span(self.corridor, y).is_some_and(|[left, right]| (left..right).contains(&x))
    }

    /// The visual overlay in every pose: the union of the dock envelope and the padded panel,
    /// clipped to the same work area. The hit proxy uses the smaller dock envelope.
    pub fn panel_envelope(&self, area: [i32; 4], scale: f32) -> [i32; 4] {
        let [ax, ay, aw, ah] = area;
        let [dx, dy, dw, dh] = self.envelope(area, scale);
        let [x, y, w, h] = self.panel.rect;
        let pad = rounded(32.0 * f64::from(scale));
        let left = dx.min(x.saturating_sub(pad).max(ax));
        let top = dy.min(y.saturating_sub(pad).max(ay));
        let right = (dx + dw).max((x + w).saturating_add(pad).min(ax + aw));
        let bottom = (dy + dh).max((y + h).saturating_add(pad).min(ay + ah));
        [left, top, right - left, bottom - top]
    }
}

impl RoundedRect {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a radius of a few dozen points at a display's scale"
    )]
    fn new(rect: [i32; 4], radius: f64) -> Self {
        Self {
            rect,
            radius: radius.min(f64::from(rect[2].min(rect[3])) / 2.0) as f32,
        }
    }

    fn span(self, y: i32) -> Option<[i32; 2]> {
        let [_, top, _, height] = self.rect;
        let [left, right] = span(self.rect, y)?;
        let row = y - top;
        let radius = f64::from(self.radius);
        let dy = radius - (f64::from(row.min(height - 1 - row)) + 0.5);
        if dy <= 0.0 {
            return Some([left, right]);
        }
        let dx = (radius * radius - dy * dy).sqrt();
        let inset = rounded((radius - dx - 0.5).ceil().max(0.0));
        (left + inset < right - inset).then_some([left + inset, right - inset])
    }
}

fn span([x, y, width, height]: [i32; 4], row: i32) -> Option<[i32; 2]> {
    (y..y + height).contains(&row).then_some([x, x + width])
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Click, DisplayTop, DockArea, DockEdge, DockWidth, Escape, Hit, Permille, Position,
        Press, RoundedRect, RowSpans, Shapes, TextSize, Visibility, Widths, body_bounds, body_span,
    };
    use crate::presence::kumo::Body;
    use kumochi_protocol::message::DockPosition;

    const NONE: RowSpans = [None; 4];

    fn place(value: u16) -> Permille {
        Permille::new(value).expect("a test permille is within the span")
    }

    /// Mutations: leave the card at its usual height; grow it over the work area; move its top.
    #[test]
    fn a_wrapped_hint_makes_the_card_taller_inside_the_work_area() {
        let work = [0, 0, 1280, 720];
        let sides = [
            Position::TopCenter,
            Position::BottomCenter,
            Position::MiddleLeft,
            Position::MiddleRight,
        ];
        for position in sides {
            let at = |taller| {
                let area = DockArea {
                    taller,
                    ..work.into()
                };
                position.peek_shapes(area, 2.0).expect("fits")
            };
            let (usual, wrapped, most) = (at(0), at(24), at(u16::MAX));
            assert_eq!(usual.card.rect[2..], [680, 184]);
            assert_eq!(wrapped.card.rect[2..], [680, 232], "{position:?}");
            assert_eq!(wrapped.panel, usual.panel);
            let [_, y, _, height] = most.card.rect;
            assert!(y >= 0 && y + height <= 720, "{position:?}: {most:?}");
        }
        let top = |taller| {
            let area = DockArea {
                taller,
                ..work.into()
            };
            let shapes = Position::TopCenter.peek_shapes(area, 2.0);
            shapes.expect("fits").card.rect[1]
        };
        assert_eq!(top(24), top(0));
    }

    /// A Mac's window sits only on whole logical pixels: `AppKit` floors a frame's half point,
    /// so a dock laid out on an odd pixel at 2x never read back where it was asked and its drag
    /// ended (OSC-1746). The areas, in logical pixels: the display that was seen on, with the
    /// system's dock on the left and the menu under a camera housing; two short ones that clip
    /// a side's panel to an odd height, 599 and 479, whose half is no whole pixel; an odd width
    /// under a housing; and one narrow enough to clip the card to an odd width under Kumo.
    /// Mutations: start each shape, or Kumo on its card, where its centre and half its size fall.
    #[test]
    fn at_a_whole_scale_every_place_puts_every_shape_on_whole_logical_pixels() {
        let areas = [
            ([62, 33, 1666, 1084], 1728, Some([771, 956, 32])),
            ([0, 24, 1280, 647], 1280, None),
            ([0, 24, 800, 527], 800, None),
            ([0, 38, 1441, 862], 1441, Some([650, 791, 32])),
            ([0, 24, 301, 647], 301, None),
        ];
        for (scale, factor) in [(2, 2.0), (3, 3.0)] {
            for (work, width, cutout) in areas {
                let area = DockArea {
                    work: work.map(|side| side * scale),
                    top: Some(DisplayTop {
                        width: width * scale,
                        cutout: cutout.map(|housing| housing.map(|side| side * scale)),
                    }),
                    ..DockArea::default()
                };
                let named = [
                    Position::TopLeft,
                    Position::TopCenter,
                    Position::TopRight,
                    Position::MiddleLeft,
                    Position::Center,
                    Position::MiddleRight,
                    Position::BottomLeft,
                    Position::BottomCenter,
                    Position::BottomRight,
                ];
                let along = [
                    DockEdge::Top,
                    DockEdge::Bottom,
                    DockEdge::Left,
                    DockEdge::Right,
                ]
                .into_iter()
                .flat_map(|edge| {
                    (0..=Permille::MAX.get()).map(move |permille| Position::Along {
                        edge,
                        permille: Permille::new(permille).expect("within the span"),
                    })
                });
                for position in named.into_iter().chain(along) {
                    let shapes = position.peek_shapes(area, factor).expect("fits");
                    let bounds = area.envelope_bounds(position);
                    for rect in [
                        shapes.pill.rect,
                        shapes.card.rect,
                        shapes.kumo,
                        shapes.panel.rect,
                        shapes.band,
                        shapes.corridor,
                        shapes.envelope(bounds, factor),
                        shapes.panel_envelope(bounds, factor),
                    ] {
                        assert!(
                            rect.iter().all(|side| side % scale == 0),
                            "{position:?} in {work:?} at {scale}x: {rect:?}"
                        );
                    }
                }
            }
        }
    }

    /// `kumo.wgsl`'s `sd_body`, in its units: how far a point is outside the drawn body.
    fn drawn(x: f64, y: f64) -> f64 {
        let smin = |a: f64, b: f64, k: f64| {
            let h = (k - (a - b).abs()).max(0.0) / k;
            a.min(b) - h * h * k * 0.25
        };
        let q = [(x - 0.01).abs() - 0.54, (y - 0.19).abs() - 0.17];
        let base = q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - 0.02;
        let lobes = [
            [-0.542, 0.365, 0.365],
            [-0.021, 0.542, 0.542],
            [0.5625, 0.333, 0.354],
        ];
        let body = lobes.into_iter().fold(base, |body, [cx, cy, radius]| {
            smin(body, (x - cx).hypot(y - cy) - radius, 0.05)
        });
        -smin(-body, y, 0.03)
    }

    /// Mutations: a lobe's radius; the floor a row lower.
    #[test]
    fn kumo_s_rows_keep_within_a_pixel_of_the_drawn_body() {
        let side = Position::MiddleLeft
            .peek_shapes([0, 0, 1440, 900], 1.0)
            .expect("the display fits it");
        for (percent, x, floor) in [
            (100, 900.0, 300.3),
            (150, 900.25, 300.8),
            (200, 900.5, 270.06),
            (225, 900.0, 257.56),
        ] {
            let width = 0.64 * f64::from(percent);
            let floor = [x, floor];
            let shapes = side.with_kumo_body(Some(Body { floor, width }));
            let unit = width / 1.82;
            let outside = |x: i32, y: i32| {
                let [across, down] = [(x, floor[0]), (y, floor[1])]
                    .map(|(at, from)| (f64::from(at) + 0.5 - from) / unit);
                drawn(across, -down) * unit
            };
            // Above the card, so a row holds nothing but him.
            for y in 100..320 {
                let row = shapes.row_spans(y, Visibility::Open)[0].unwrap_or([900, 900]);
                for x in (780..row[0]).chain(row[1]..1020) {
                    assert!(
                        outside(x, y) >= -1.0,
                        "drawn, not his: {x}, {y} at {percent}%"
                    );
                }
                if row[0] < row[1] {
                    let ends = [row[0], row[1] - 1].map(|x| outside(x, y));
                    assert!(
                        ends[0].max(ends[1]) <= 1.0,
                        "his, not drawn: {y} at {percent}%"
                    );
                }
            }
        }
    }

    /// Kumo takes only the pixels of his body's outline, over all but the bar, and only when a
    /// body is given. Mutations: his square; the card before him; him before the bar; him at rest.
    #[test]
    fn kumo_owns_his_drawn_body_on_the_open_peek_only_where_he_is_given() {
        use Visibility::{Open, Rest};

        let body = |x, floor| {
            Some(Body {
                floor: [x, floor],
                width: 64.0,
            })
        };
        let bare = |position: Position| {
            position
                .peek_shapes([0, 0, 1440, 900], 1.0)
                .expect("the display fits it")
        };
        let side = bare(Position::MiddleLeft);
        assert_eq!(side.row_spans(372, Open), NONE);
        let pulled = side.with_kumo_body(body(200.0, 410.0));
        assert_eq!(pulled.row_spans(371, Open), NONE, "above his crown");
        assert_eq!(
            pulled.row_spans(372, Open),
            [Some([194, 204]), None, None, None]
        );
        assert_eq!(
            pulled.row_spans(400, Open),
            [Some([169, 232]), None, None, None]
        );
        assert_eq!(pulled.row_spans(372, Rest), NONE);
        assert_eq!(pulled.hit([194, 372], Rest), None);
        let hits = [[194, 372], [204, 372], [169, 400], [168, 400]];
        assert_eq!(
            hits.map(|at| pulled.hit(at, Open)),
            [Some(Hit::Kumo), None, Some(Hit::Kumo), None]
        );
        assert_eq!(pulled.with_kumo_body(None), side);

        let top = bare(Position::TopCenter);
        let pulled = top.with_kumo_body(body(720.0, 70.0));
        assert_eq!(top.hit([720, 40], Open), Some(Hit::Peek));
        let hits = [[720, 23], [720, 40], [690, 40], [720, 68], [720, 71]];
        assert_eq!(
            hits.map(|at| pulled.hit(at, Open)),
            [Hit::Bar, Hit::Kumo, Hit::Peek, Hit::Kumo, Hit::Peek].map(Some)
        );
        assert_eq!(pulled.row_spans(40, Open), top.row_spans(40, Open));
        let press = Press {
            hit: Hit::Kumo,
            touch_or_pen: false,
        };
        assert_eq!(press.released_on(Some(press)), None);
    }

    #[test]
    fn the_owned_rects_are_the_band_at_rest_and_the_corridor_and_card_open_and_hold_every_row() {
        let shapes = Position::TopCenter
            .peek_shapes([0, 0, 1440, 900], 1.0)
            .expect("fits");
        assert_eq!(
            shapes.owned_rects(Visibility::Rest),
            [Some([672, 0, 96, 24]), None]
        );
        assert_eq!(
            shapes.owned_rects(Visibility::Open),
            [Some([672, 0, 96, 64]), Some([550, 64, 340, 92])]
        );
        for visibility in [Visibility::Rest, Visibility::Open] {
            let rects = shapes.owned_rects(visibility);
            for row in -1..=900 {
                for [left, right] in shapes.row_spans(row, visibility).into_iter().flatten() {
                    let held = rects.into_iter().flatten().any(|[x, y, width, height]| {
                        (y..y + height).contains(&row) && x <= left && right <= x + width
                    });
                    assert!(held, "row {row} at {visibility:?}");
                }
            }
        }
    }

    /// An input surface of rectangles, as the Mac's, takes every owned pixel's first press and
    /// over-owns only the card's rounded corners: 102 pixels a corner at radius 22 and 413 at 44,
    /// from the pixel centres outside the circle (OSC-435). An exact surface makes these zero.
    #[test]
    fn the_owned_rects_over_own_only_the_cards_corners_at_every_position() {
        for (scale, factor, corners) in [(1, 1.0, 408), (2, 2.0, 1_652)] {
            let area = [0, 0, 1440 * scale, 900 * scale];
            for position in Position::ALL {
                let shapes = position.peek_shapes(area, factor).expect("fits");
                let [cx, cy, cw, ch] = shapes.card.rect;
                let in_card =
                    |x: i32, y: i32| (cx..cx + cw).contains(&x) && (cy..cy + ch).contains(&y);
                let [x, y, width, height] = shapes.bounds();
                for visibility in [Visibility::Rest, Visibility::Open] {
                    let rects = shapes.owned_rects(visibility);
                    let mut over = 0;
                    for row in y - 1..=y + height {
                        let spans = shapes.row_spans(row, visibility);
                        for column in x - 1..=x + width {
                            let owned = spans
                                .into_iter()
                                .flatten()
                                .any(|[left, right]| (left..right).contains(&column));
                            let held = rects.into_iter().flatten().any(|[rx, ry, rw, rh]| {
                                (rx..rx + rw).contains(&column) && (ry..ry + rh).contains(&row)
                            });
                            assert!(
                                held || !owned,
                                "{position:?} {visibility:?} at {column},{row} x{scale}"
                            );
                            if held && !owned {
                                assert!(
                                    in_card(column, row),
                                    "{position:?} over-owns {column},{row}"
                                );
                                over += 1;
                            }
                        }
                    }
                    let expected = if visibility == Visibility::Open {
                        corners
                    } else {
                        0
                    };
                    assert_eq!(over, expected, "{position:?} {visibility:?} x{scale}");
                }
            }
        }
    }

    /// The card and panel in points on a taskbar's work area, at 100%, 150%, 200% and 225% text.
    #[test]
    fn the_peek_and_panel_grow_with_the_text_inside_the_work_area() {
        let cards = [[340, 92], [510, 123], [680, 153], [765, 168]];
        let sized = |[width, height]: [i32; 2], scale: u8, percent: u8| {
            let area = DockArea {
                text: TextSize::new(f32::from(percent) / 100.0),
                ..[0, 0, width, height - 48 * i32::from(scale)].into()
            };
            let shapes = [
                Position::TopCenter,
                Position::BottomRight,
                Position::MiddleLeft,
            ]
            .map(|at| at.peek_shapes(area, f32::from(scale)).expect("fits"));
            for shape in shapes {
                for rect in [shape.card().rect, shape.panel().rect] {
                    let [x, y, w, h] = rect;
                    let [_, _, right, bottom] = area.work;
                    assert!(x >= 0 && y >= 0 && x + w <= right && y + h <= bottom);
                }
                assert_eq!(shape.card().rect[3], shapes[0].card().rect[3]);
            }
            let points = |[_, _, w, h]: [i32; 4]| [w, h].map(|side| side / i32::from(scale));
            [
                points(shapes[0].card().rect),
                points(shapes[0].panel().rect),
            ]
        };
        for (screen, scale, panels) in [
            (
                [1920, 1080],
                1,
                [[520, 600], [780, 900], [960, 984], [960, 984]],
            ),
            (
                [2560, 1440],
                1,
                [[520, 600], [780, 900], [1040, 1200], [1170, 1344]],
            ),
            (
                [1366, 768],
                1,
                [[520, 600], [683, 672], [683, 672], [683, 672]],
            ),
        ] {
            for ((percent, card), panel) in [100, 150, 200, 225].into_iter().zip(cards).zip(panels)
            {
                assert_eq!(
                    sized(screen, scale, percent),
                    [card, panel],
                    "{screen:?} at {percent}%"
                );
            }
        }
        for (percent, card) in [
            (100, [340, 92]),
            (150, [510, 123]),
            (200, [616, 153]),
            (225, [616, 168]),
        ] {
            assert_eq!(
                sized([1280, 720], 2, percent),
                [card, [520, 264]],
                "{percent}%"
            );
        }
    }

    /// Each choice's card and panel, in points: at 100% text, at 200%, and on a display too small to
    /// tell the wider two apart. Mutations: let the panel's floor follow the choice; let Large pass
    /// half the work area; leave the card at one width.
    #[test]
    fn each_width_choice_sizes_the_peek_and_panel_inside_its_limits() {
        let widths = |choice: DockWidth, screen: [i32; 2], percent: u8| {
            let area = DockArea {
                text: TextSize::new(f32::from(percent) / 100.0),
                widths: Widths::from(choice),
                ..[0, 0, screen[0], screen[1]].into()
            };
            let [top, side] = [Position::TopCenter, Position::MiddleRight]
                .map(|at| at.peek_shapes(area, 1.0).expect("fits"));
            let at = |shapes: Shapes| [shapes.card().rect[2], shapes.panel().rect[2]];
            assert_eq!(at(top), at(side), "{choice:?} on {screen:?}");
            at(top)
        };
        for (screen, percent, [small, medium, large]) in [
            ([2560, 1392], 100, [[340, 520], [480, 720], [600, 900]]),
            ([2560, 1392], 200, [[680, 1040], [960, 1280], [1200, 1280]]),
            ([1728, 1041], 100, [[340, 520], [480, 720], [600, 864]]),
            ([1366, 720], 100, [[340, 520], [480, 683], [600, 683]]),
            ([800, 600], 100, [[340, 520], [480, 520], [600, 520]]),
        ] {
            assert_eq!(widths(DockWidth::Small, screen, percent), small);
            assert_eq!(widths(DockWidth::Medium, screen, percent), medium);
            assert_eq!(widths(DockWidth::Large, screen, percent), large);
        }
    }

    /// At 225% text the wider widths meet the work area's limits: the peek stops at its margins and
    /// the panel at half. Mutations: drop either limit; limit the width before the text grows it.
    #[test]
    fn wider_widths_stop_at_the_work_area_at_the_largest_text() {
        let medium = Widths {
            peek: 480,
            panel: 720,
        };
        let large = Widths {
            peek: 600,
            panel: 900,
        };
        for (screen, widths, card, panel) in [
            ([1280, 800], medium, 1080, [640, 704]),
            ([1280, 800], large, 1256, [640, 704]),
            ([1440, 900], medium, 1080, [720, 804]),
            ([1440, 900], large, 1350, [720, 804]),
        ] {
            let work = [0, 0, screen[0], screen[1] - 48];
            let area = DockArea {
                text: TextSize::new(2.25),
                widths,
                ..work.into()
            };
            for at in [
                Position::TopLeft,
                Position::TopCenter,
                Position::BottomRight,
                Position::MiddleLeft,
                Position::MiddleRight,
            ] {
                let shapes = at.peek_shapes(area, 1.0).expect("fits");
                for [x, y, w, h] in [shapes.card().rect, shapes.panel().rect] {
                    assert!(x >= 12 && x + w <= work[2] - 12, "{screen:?} {at:?}");
                    assert!(y >= 12 && y + h <= work[3] - 12, "{screen:?} {at:?}");
                }
                let side = matches!(at, Position::MiddleLeft | Position::MiddleRight);
                let across = if side { card.min(work[2] - 42) } else { card };
                assert_eq!(shapes.card().rect[2..], [across, 168], "{screen:?} {at:?}");
                assert_eq!(shapes.panel().rect[2..], panel, "{screen:?} {at:?}");
            }
        }
    }

    /// The button's whole drawn box takes the press on a grown card, and nothing past it does.
    #[test]
    fn the_peeks_button_takes_presses_over_its_grown_box() {
        let area = DockArea {
            text: TextSize::new(2.0),
            ..[0, 0, 1440, 900].into()
        };
        let shapes = Position::TopCenter.peek_shapes(area, 1.0).expect("fits");
        let hit = |point| {
            shapes.hit_with_action(point, Visibility::Open, 1.0, Some(Action::Retry(7)))
                == Some(Hit::Action(Action::Retry(7)))
        };
        assert_eq!(shapes.card().rect, [380, 64, 680, 153]);
        assert!(hit([640, 137]) && hit([799, 184]));
        for past in [[639, 137], [800, 184], [640, 136], [799, 185]] {
            assert!(!hit(past), "{past:?}");
        }
    }

    #[test]
    fn retry_requires_the_same_visible_offer_at_both_ends_of_a_card_press() {
        let shapes = Position::TopCenter
            .peek_shapes([0, 0, 1440, 900], 1.0)
            .expect("fits");
        let hit = |point, id: Option<u64>| {
            shapes
                .hit_with_action(point, Visibility::Open, 1.0, id.map(Action::Retry))
                .map(|hit| Press {
                    hit,
                    touch_or_pen: false,
                })
        };
        let down = hit([680, 114], Some(7)).expect("top-left of the link");
        assert_eq!(
            down.released_on(hit([759, 137], Some(7))),
            Some(Click::Action(Action::Retry(7)))
        );
        let escape = |point| {
            shapes
                .hit_with_action(
                    point,
                    Visibility::Open,
                    1.0,
                    Some(Action::Escape(Escape::Stop, 1)),
                )
                .map(|hit| Press {
                    hit,
                    touch_or_pen: false,
                })
        };
        assert_eq!(
            down.released_on(escape([759, 137])),
            None,
            "a press on Retry isn't a click on the Esc button"
        );
        assert_eq!(down.released_on(hit([759, 137], Some(8))), None);
        assert_eq!(down.released_on(hit([759, 137], None)), None);
        assert_eq!(down.released_on(hit([760, 137], Some(7))), None);
        assert_eq!(down.released_on(hit([759, 138], Some(7))), None);
    }

    fn one(span: [i32; 2]) -> RowSpans {
        [Some(span), None, None, None]
    }

    fn two(first: [i32; 2], second: [i32; 2]) -> RowSpans {
        [Some(first), Some(second), None, None]
    }

    struct Placed<'a> {
        position: Position,
        area: [i32; 4],
        scale: f32,
        pill: [i32; 4],
        card: [i32; 4],
        kumo: [i32; 4],
        panel: [i32; 4],
        panel_envelope: [i32; 4],
        rows: &'a [(i32, Visibility, RowSpans)],
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one exact table for every edge at both scales"
    )]
    fn every_edge_places_its_shapes_and_owns_their_exact_rows_at_100_and_150_percent() {
        use Visibility::{Open, Rest};

        let desk = [0, 0, 1440, 900];
        let above_left = [-2160, -1350, 2160, 1350];
        let cases = [
            Placed {
                position: Position::TopCenter,
                area: desk,
                scale: 1.0,
                pill: [688, 5, 64, 6],
                card: [550, 64, 340, 92],
                kumo: [688, 0, 64, 64],
                panel: [460, 24, 520, 600],
                panel_envelope: [428, 0, 584, 656],
                rows: &[
                    (10, Rest, one([672, 768])),
                    (40, Rest, NONE),
                    (40, Open, one([672, 768])),
                    (64, Open, one([567, 873])),
                    (100, Open, one([550, 890])),
                    (156, Open, NONE),
                ],
            },
            // Off centre: the card and panel are pushed 12 inside, and Kumo follows the card.
            Placed {
                position: Position::TopLeft,
                area: desk,
                scale: 1.0,
                pill: [44, 5, 64, 6],
                card: [12, 64, 340, 92],
                kumo: [150, 0, 64, 64],
                panel: [12, 24, 520, 600],
                panel_envelope: [0, 0, 564, 656],
                rows: &[
                    (10, Rest, one([28, 124])),
                    (63, Open, one([28, 124])),
                    (64, Open, one([29, 335])),
                ],
            },
            Placed {
                position: Position::BottomCenter,
                area: desk,
                scale: 1.0,
                pill: [688, 889, 64, 6],
                card: [550, 778, 340, 92],
                kumo: [688, 714, 64, 64],
                panel: [460, 276, 520, 600],
                panel_envelope: [428, 244, 584, 656],
                rows: &[
                    (880, Rest, one([672, 768])),
                    (872, Rest, NONE),
                    (872, Open, one([672, 768])),
                    (869, Open, one([567, 873])),
                    (800, Open, one([550, 890])),
                    (777, Open, NONE),
                ],
            },
            Placed {
                position: Position::MiddleLeft,
                area: desk,
                scale: 1.0,
                pill: [5, 418, 6, 64],
                card: [30, 404, 340, 92],
                kumo: [168, 340, 64, 64],
                panel: [24, 150, 520, 600],
                panel_envelope: [0, 118, 576, 664],
                rows: &[
                    (420, Rest, one([0, 24])),
                    (401, Open, NONE),
                    (403, Open, one([0, 30])),
                    (404, Open, two([0, 30], [47, 353])),
                    (450, Open, one([0, 370])),
                    (495, Open, two([0, 30], [47, 353])),
                    (496, Open, one([0, 30])),
                ],
            },
            Placed {
                position: Position::MiddleRight,
                area: desk,
                scale: 1.0,
                pill: [1429, 418, 6, 64],
                card: [1070, 404, 340, 92],
                kumo: [1208, 340, 64, 64],
                panel: [896, 150, 520, 600],
                panel_envelope: [864, 118, 576, 664],
                rows: &[
                    (420, Rest, one([1416, 1440])),
                    (403, Open, one([1410, 1440])),
                    (404, Open, two([1087, 1393], [1410, 1440])),
                    (450, Open, one([1070, 1440])),
                ],
            },
            Placed {
                position: Position::TopCenter,
                area: above_left,
                scale: 1.5,
                pill: [-1128, -1342, 96, 9],
                card: [-1335, -1254, 510, 138],
                kumo: [-1128, -1350, 96, 96],
                panel: [-1470, -1314, 780, 900],
                panel_envelope: [-1518, -1350, 876, 984],
                rows: &[
                    (-1340, Rest, one([-1152, -1008])),
                    (-1300, Rest, NONE),
                    (-1300, Open, one([-1152, -1008])),
                    (-1254, Open, one([-1308, -852])),
                    (-1200, Open, one([-1335, -825])),
                ],
            },
            Placed {
                position: Position::BottomCenter,
                area: above_left,
                scale: 1.5,
                pill: [-1128, -17, 96, 9],
                card: [-1335, -183, 510, 138],
                kumo: [-1128, -279, 96, 96],
                panel: [-1470, -936, 780, 900],
                panel_envelope: [-1518, -984, 876, 984],
                rows: &[
                    (-10, Rest, one([-1152, -1008])),
                    (-40, Rest, NONE),
                    (-40, Open, one([-1152, -1008])),
                    (-46, Open, one([-1308, -852])),
                    (-100, Open, one([-1335, -825])),
                ],
            },
            Placed {
                position: Position::MiddleLeft,
                area: above_left,
                scale: 1.5,
                pill: [-2152, -723, 9, 96],
                card: [-2115, -744, 510, 138],
                kumo: [-1908, -840, 96, 96],
                panel: [-2124, -1125, 780, 900],
                panel_envelope: [-2160, -1173, 864, 996],
                rows: &[
                    (-700, Rest, one([-2160, -2124])),
                    (-745, Open, one([-2160, -2115])),
                    (-744, Open, two([-2160, -2115], [-2088, -1632])),
                    (-675, Open, one([-2160, -1605])),
                ],
            },
            Placed {
                position: Position::MiddleRight,
                area: above_left,
                scale: 1.5,
                pill: [-17, -723, 9, 96],
                card: [-555, -744, 510, 138],
                kumo: [-348, -840, 96, 96],
                panel: [-816, -1125, 780, 900],
                panel_envelope: [-864, -1173, 864, 996],
                rows: &[
                    (-700, Rest, one([-36, 0])),
                    (-745, Open, one([-45, 0])),
                    (-744, Open, two([-528, -72], [-45, 0])),
                    (-675, Open, one([-555, 0])),
                ],
            },
        ];
        for case in cases {
            let Placed {
                position,
                area,
                scale,
                ..
            } = case;
            let at = format!("{position:?} at {scale}");
            let (pill_radius, radius) = (3.0 * scale, 22.0 * scale);
            let shapes = position.peek_shapes(area, scale).expect("desktop fits");
            assert_eq!(
                shapes.pill(),
                RoundedRect {
                    rect: case.pill,
                    radius: pill_radius
                },
                "{at}"
            );
            assert_eq!(
                shapes.card(),
                RoundedRect {
                    rect: case.card,
                    radius
                },
                "{at}"
            );
            assert_eq!(shapes.kumo(), case.kumo, "{at}");
            assert_eq!(
                shapes.panel(),
                RoundedRect {
                    rect: case.panel,
                    radius
                },
                "{at}"
            );
            assert_eq!(
                shapes.panel_envelope(area, scale),
                case.panel_envelope,
                "{at}"
            );
            for &(y, visibility, spans) in case.rows {
                assert_eq!(
                    shapes.row_spans(y, visibility),
                    spans,
                    "{at}, row {y} {visibility:?}"
                );
            }
        }
    }

    struct Boundary {
        position: Position,
        refused: ([i32; 4], f32),
        accepted: ([i32; 4], f32),
        shape: fn(&Shapes) -> [i32; 4],
        expected: [i32; 4],
    }

    #[test]
    fn each_refusal_boundary_has_an_accepted_neighbour() {
        let card = |s: &Shapes| s.card().rect;
        let desk = [0, 0, 1440, 900];
        let (min, max) = (i32::MIN, i32::MAX);
        let cases = [
            // The card's 64 inset and the 12 margin take 76 of a top edge's depth.
            Boundary {
                position: Position::TopCenter,
                refused: ([0, 0, 1440, 76], 1.0),
                accepted: ([0, 0, 1440, 77], 1.0),
                shape: card,
                expected: [550, 64, 340, 1],
            },
            // Two 12 margins across.
            Boundary {
                position: Position::TopCenter,
                refused: ([0, 0, 24, 900], 1.0),
                accepted: ([0, 0, 25, 900], 1.0),
                shape: card,
                expected: [12, 64, 1, 92],
            },
            // The pill must be at least one pixel deep.
            Boundary {
                position: Position::TopCenter,
                refused: (desk, 0.08),
                accepted: (desk, 0.09),
                shape: |s| s.pill().rect,
                expected: [717, 0, 6, 1],
            },
            // The panel is never taller than the work area less 48.
            Boundary {
                position: Position::MiddleLeft,
                refused: ([0, 0, 1440, 48], 1.0),
                accepted: ([0, 0, 1440, 49], 1.0),
                shape: |s| s.panel().rect,
                expected: [24, 25, 520, 1],
            },
            // The work area's bottom must be a coordinate.
            Boundary {
                position: Position::TopCenter,
                refused: ([0, max - 899, 1440, 900], 1.0),
                accepted: ([0, max - 900, 1440, 900], 1.0),
                shape: card,
                expected: [550, max - 836, 340, 92],
            },
            // So must every side of Kumo's square, which is wider than a one-pixel card.
            Boundary {
                position: Position::TopCenter,
                refused: ([min + 18, 0, 25, 900], 1.0),
                accepted: ([min + 19, 0, 25, 900], 1.0),
                shape: Shapes::kumo,
                expected: [min, 0, 64, 64],
            },
            Boundary {
                position: Position::TopCenter,
                refused: ([max - 44, 0, 25, 900], 1.0),
                accepted: ([max - 45, 0, 25, 900], 1.0),
                shape: Shapes::kumo,
                expected: [max - 64, 0, 64, 64],
            },
            Boundary {
                position: Position::Along {
                    edge: DockEdge::Left,
                    permille: Permille::ZERO,
                },
                refused: ([0, min, 1440, 167], 1.0),
                accepted: ([0, min + 1, 1440, 167], 1.0),
                shape: Shapes::kumo,
                expected: [168, min, 64, 64],
            },
        ];
        for case in cases {
            let ((refused, at), (accepted, scale)) = (case.refused, case.accepted);
            assert_eq!(
                case.position.peek_shapes(refused, at),
                None,
                "{refused:?} at {at}"
            );
            let shapes = case
                .position
                .peek_shapes(accepted, scale)
                .expect("the neighbour fits");
            assert_eq!(
                (case.shape)(&shapes),
                case.expected,
                "{accepted:?} at {scale}"
            );
        }
    }

    #[test]
    fn a_click_requires_matching_ends_and_only_contact_taps_the_bar() {
        let mouse = Press {
            hit: Hit::Bar,
            touch_or_pen: false,
        };
        let tap = Press {
            touch_or_pen: true,
            ..mouse
        };
        let peek = Press {
            hit: Hit::Peek,
            ..mouse
        };
        assert_eq!(mouse.released_on(Some(mouse)), None);
        assert_eq!(tap.released_on(Some(tap)), Some(Click::BarTapped));
        assert_eq!(peek.released_on(Some(peek)), Some(Click::OpenTyping));
        assert_eq!(peek.released_on(Some(mouse)), None);
        assert_eq!(tap.released_on(Some(mouse)), None);
        assert_eq!(peek.released_on(None), None);
    }

    #[test]
    fn saved_places_put_the_pill_on_an_edge_and_keep_the_card_inside() {
        let area = [0, 0, 1440, 900];
        let expected = [
            ([44, 5, 64, 6], [12, 64, 340, 92]),
            ([688, 5, 64, 6], [550, 64, 340, 92]),
            ([1332, 5, 64, 6], [1088, 64, 340, 92]),
            ([5, 418, 6, 64], [30, 404, 340, 92]),
            ([688, 5, 64, 6], [550, 64, 340, 92]),
            ([1429, 418, 6, 64], [1070, 404, 340, 92]),
            ([44, 889, 64, 6], [12, 778, 340, 92]),
            ([688, 889, 64, 6], [550, 778, 340, 92]),
            ([1332, 889, 64, 6], [1088, 778, 340, 92]),
        ];
        for (position, (pill, card)) in Position::ALL.into_iter().zip(expected) {
            let shapes = position.peek_shapes(area, 1.0).expect("desktop fits");
            assert_eq!(
                shapes.pill(),
                RoundedRect {
                    rect: pill,
                    radius: 3.0
                },
                "{position:?}"
            );
            assert_eq!(
                shapes.card(),
                RoundedRect {
                    rect: card,
                    radius: 22.0
                },
                "{position:?}"
            );
        }
    }

    #[test]
    fn side_edge_ends_keep_the_perch_in_the_work_area_without_moving_the_pill() {
        let desk = [0, 0, 1440, 900];
        let above_left = [-2160, -1350, 2160, 1350];
        for (area, scale, edge, permille, pill, kumo, card, envelope) in [
            (
                desk,
                1.0,
                DockEdge::Left,
                Permille::ZERO,
                [5, 44, 6, 64],
                [168, 0, 64, 64],
                [30, 64, 340, 92],
                [0, 0, 402, 188],
            ),
            (
                desk,
                1.0,
                DockEdge::Right,
                Permille::MAX,
                [1429, 792, 6, 64],
                [1208, 714, 64, 64],
                [1070, 778, 340, 92],
                [1038, 700, 402, 200],
            ),
            (
                above_left,
                1.5,
                DockEdge::Right,
                Permille::ZERO,
                [-17, -1284, 9, 96],
                [-348, -1350, 96, 96],
                [-555, -1254, 510, 138],
                [-603, -1350, 603, 282],
            ),
            (
                above_left,
                1.5,
                DockEdge::Left,
                Permille::MAX,
                [-2152, -162, 9, 96],
                [-1908, -279, 96, 96],
                [-2115, -183, 510, 138],
                [-2160, -300, 603, 300],
            ),
        ] {
            let shapes = Position::Along { edge, permille }
                .peek_shapes(area, scale)
                .expect("desktop fits");
            let at = format!("{edge:?} at {permille:?}, scale {scale}");
            assert_eq!(shapes.kumo(), kumo, "{at}");
            assert_eq!(shapes.card().rect, card, "{at}");
            assert_eq!(shapes.pill().rect, pill, "{at}");
            assert_eq!(shapes.envelope(area, scale), envelope, "{at}");
        }
    }

    #[test]
    fn fractional_side_edge_rows_leave_the_rounded_corner_gap_click_through() {
        let area = [-1800, -1125, 1800, 1125];
        for (position, pill, card, corner, middle, band, bounds, envelope) in [
            (
                Position::MiddleLeft,
                [-1794, -602, 8, 80],
                [-1762, -619, 425, 115],
                [Some([-1800, -1762]), Some([-1740, -1359]), None, None],
                [-1800, -1337],
                [-1800, -1770],
                [-1800, -622, 463, 120],
                [-1800, -717, 503, 255],
            ),
            (
                Position::MiddleRight,
                [-14, -602, 8, 80],
                [-463, -619, 425, 115],
                [Some([-441, -60]), Some([-38, 0]), None, None],
                [-463, 0],
                [-30, 0],
                [-463, -622, 463, 120],
                [-503, -717, 503, 255],
            ),
        ] {
            let shapes = position.peek_shapes(area, 1.25).expect("desktop fits");
            assert_eq!(shapes.bounds(), bounds, "{position:?}");
            assert_eq!(shapes.envelope(area, 1.25), envelope, "{position:?}");
            assert_eq!(
                shapes.pill(),
                RoundedRect {
                    rect: pill,
                    radius: 3.75
                },
                "{position:?}"
            );
            assert_eq!(
                shapes.card(),
                RoundedRect {
                    rect: card,
                    radius: 27.5
                },
                "{position:?}"
            );
            assert_eq!(
                shapes.row_spans(-619, Visibility::Open),
                corner,
                "{position:?}"
            );
            assert_eq!(
                shapes.row_spans(-562, Visibility::Open),
                [Some(middle), None, None, None],
                "{position:?}"
            );
            assert_eq!(
                shapes.row_spans(-562, Visibility::Rest),
                [Some(band), None, None, None],
                "{position:?}"
            );
        }
    }

    #[test]
    fn an_along_place_moves_the_pill_card_and_hit_rows_at_fractional_scale() {
        let shapes = Position::from(DockPosition::Along {
            edge: DockEdge::Left,
            permille: place(237),
        })
        .peek_shapes([-1800, -1125, 1800, 1125], 1.25)
        .expect("desktop fits");
        assert_eq!(
            shapes.pill(),
            RoundedRect {
                rect: [-1794, -848, 8, 80],
                radius: 3.75
            }
        );
        assert_eq!(
            shapes.card(),
            RoundedRect {
                rect: [-1762, -865, 425, 115],
                radius: 27.5
            }
        );
        assert_eq!(
            shapes.row_spans(-865, Visibility::Open),
            [Some([-1800, -1762]), Some([-1740, -1359]), None, None]
        );
        assert_eq!(
            shapes.row_spans(-808, Visibility::Rest),
            [Some([-1800, -1770]), None, None, None]
        );
        assert_eq!(
            shapes.row_spans(-808, Visibility::Open),
            [Some([-1800, -1337]), None, None, None]
        );
        assert_eq!(shapes.hit([-1780, -865], Visibility::Open), Some(Hit::Bar));
        assert_eq!(shapes.hit([-1750, -865], Visibility::Open), None);
        assert_eq!(shapes.hit([-1720, -865], Visibility::Open), Some(Hit::Peek));
        assert_eq!(shapes.row_spans(-562, Visibility::Open), [None; 4]);
    }

    #[test]
    fn an_open_peek_takes_clicks_on_the_card_and_corridor_but_not_the_bar() {
        let shapes = Position::TopLeft
            .peek_shapes([0, 0, 1440, 900], 1.0)
            .expect("desktop fits");
        for (point, rest, open) in [
            ([76, 5], Some(Hit::Bar), Some(Hit::Bar)),
            ([76, 23], Some(Hit::Bar), Some(Hit::Bar)),
            ([76, 24], None, Some(Hit::Peek)),
            ([76, 63], None, Some(Hit::Peek)),
            ([76, 64], None, Some(Hit::Peek)),
            ([12, 64], None, None),
            ([182, 63], None, None),
            ([182, 155], None, Some(Hit::Peek)),
            ([182, 156], None, None),
        ] {
            assert_eq!(
                shapes.hit(point, Visibility::Rest),
                rest,
                "{point:?} at rest"
            );
            assert_eq!(
                shapes.hit(point, Visibility::Open),
                open,
                "{point:?} when open"
            );
        }
        assert_eq!(
            shapes.row_spans(63, Visibility::Open),
            [Some([28, 124]), None, None, None]
        );
        assert_eq!(
            shapes.row_spans(64, Visibility::Open),
            [Some([29, 335]), None, None, None]
        );
    }

    #[test]
    fn a_short_edge_centres_the_pill_and_limits_the_card_to_the_work_area() {
        let shapes = Position::TopLeft
            .peek_shapes([0, 0, 140, 110], 1.0)
            .expect("small area still fits");
        assert_eq!(shapes.pill().rect, [38, 5, 64, 6]);
        assert_eq!(
            shapes.card(),
            RoundedRect {
                rect: [12, 64, 116, 34],
                radius: 17.0
            }
        );
    }

    #[test]
    fn the_envelope_keeps_kumo_s_room_above_the_card_inside_the_work_area() {
        let area = [0, 0, 1600, 900];
        let envelope = |position: Position| {
            let shapes = position.peek_shapes(area, 1.0).expect("desktop fits");
            shapes.envelope(area, 1.0)
        };
        // 78 above a bottom card, whose top is 122 from the edge; a top card has only its 64.
        assert_eq!(envelope(Position::BottomCenter), [598, 700, 404, 200]);
        assert_eq!(envelope(Position::TopCenter), [598, 0, 404, 188]);
    }

    #[test]
    fn the_envelope_clips_padding_even_at_coordinate_limits() {
        let area = [i32::MIN, i32::MAX - 110, 140, 110];
        let shapes = Position::TopLeft.peek_shapes(area, 1.0).expect("fits");
        assert_eq!(shapes.bounds(), [i32::MIN + 12, i32::MAX - 110, 116, 98]);
        assert_eq!(shapes.envelope(area, 1.0), area);

        let area = [0, i32::MIN, 1440, 900];
        let shapes = Position::Along {
            edge: DockEdge::Left,
            permille: Permille::ZERO,
        }
        .peek_shapes(area, 1.0)
        .expect("fits");
        assert_eq!(shapes.kumo(), [168, i32::MIN, 64, 64]);
        assert_eq!(shapes.envelope(area, 1.0), [0, i32::MIN, 402, 188]);
    }

    #[test]
    fn unusable_work_areas_and_scales_cannot_own_pixels() {
        for (area, scale) in [
            ([i32::MAX - 1, 0, 2, 900], 1.0),
            ([0, 0, 0, 900], 1.0),
            ([0, 0, 1440, 76], 1.0),
            ([0, 0, 1440, 900], f32::NAN),
            ([0, 0, 1440, 900], 0.0),
        ] {
            assert_eq!(
                Position::TopCenter.peek_shapes(area, scale),
                None,
                "{area:?}, {scale}"
            );
        }
    }

    /// Mutations: cut the box off at his shoulders or his crown; leave no clear pixel beside him.
    #[test]
    fn a_body_s_box_holds_every_row_he_owns_and_clear_pixels_beside_them() {
        for (x, width) in [(300.0, 32.0), (300.5, 32.0), (-41.25, 48.0), (900.0, 80.0)] {
            let body = Body {
                floor: [x, 200.0],
                width,
            };
            let [left, top, across, down] = body_bounds(body);
            let owned = |y| body_span(body, y);
            assert_eq!([owned(top - 1), owned(top + down)], [None, None]);
            let rows: Vec<_> = (top..top + down).filter_map(owned).collect();
            assert!(rows.len() > 10, "{rows:?}");
            for [from, to] in rows {
                assert!(left < from && to < left + across, "{from}..{to}");
            }
        }
    }
}
