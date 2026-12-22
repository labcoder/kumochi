//! The label sheet: where each label of one geometry sits on the one label page. Cells pack in
//! rows, left to right, starting a row below when a cell doesn't fit the one it is on. The mesh's
//! results drive the sheet: a part reaches it only after the mesh took that part, so it numbers
//! primitives as the mesh does and never answers `Order` itself.

use std::fmt;

use super::{BuildInput, Color, Failure, GeometryId, LabelHalo, Part, Shape};
use crate::limits::{LABEL_HALO, MAX_LABELS, PAGE, Shelf};

/// The native layouts for one part. Only `paint` may touch the bitmap.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) trait LabelPage {
    type Layout;

    fn layouts(&mut self) -> &mut Vec<Self::Layout>;

    fn shape(
        &mut self,
        text: &str,
        shape: Shape,
        halo: Option<Color>,
    ) -> Option<LabelPlan<Self::Layout>>;

    fn paint(&mut self, placed: &[Placed], layouts: &[Self::Layout]) -> Result<(), Failure>;

    #[cfg(all(test, not(any(windows, target_os = "macos"))))]
    fn wipe(&mut self) -> bool;
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) struct LabelPlan<T> {
    pub(crate) size: [u16; 2],
    pub(crate) scaled: Option<ScaleCell>,
    pub(crate) label: Label,
    pub(crate) layout: T,
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) struct ScaleCell {
    pub(crate) size: [f32; 2],
    pub(crate) ascent: f32,
}

/// Plans the requested scale before painting, falling back to 1× only for a fit refusal.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn draw_labels<P: LabelPage + ?Sized>(
    page: &mut P,
    sheet: &mut Sheet,
    input: &BuildInput,
    part: Part<'_>,
    scale: f32,
) -> Result<(), Failure> {
    sheet.raster(page, input, part, fixed(scale))
}

/// What drawing a label takes besides its cell.
#[derive(Clone, Copy, PartialEq)]
pub struct Label {
    /// The row of its first line's baseline, counted from the cell's top.
    pub baseline: u16,
    /// The column its leftmost ink starts at, counted from the cell's left.
    pub left: u16,
    /// Where the leftmost ink, at the first line's baseline, sits in primitive space, unrounded:
    /// the shape's origin moved by its alignment in the wrapping width and down by its ascent. A
    /// consumer rounds this and subtracts `baseline` to find where the cell's top goes.
    pub anchor: [f32; 2],
    /// Its colour. The RGB is rastered in at full alpha; the opacity is the consumer's to apply.
    pub color: Color,
    /// Whether a record's colour override recolours it: false for a label with colour glyphs.
    pub recolour: bool,
    /// How the sheet's halo rings its glyphs.
    pub halo: LabelHalo,
    /// Texels per primitive unit of its raster, 8.8 fixed: the shader divides its cell and
    /// origin by it, so the label draws at its own size however large it was rastered.
    pub scale: u16,
}

/// Where a label goes and its colour are drawing content: nothing.
impl fmt::Debug for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Label")
    }
}

/// One label's cell on the page and what drawing it takes.
#[derive(Clone, Copy, PartialEq)]
pub struct Placed {
    /// The mesh's number for its primitive, counted across every shape of the geometry.
    pub prim: u32,
    /// Its cell on the page, `[x, y, width, height]`, its margins included.
    pub cell: [u16; 4],
    /// What drawing it takes.
    pub label: Label,
}

impl Placed {
    fn pack(
        packer: &mut Shelf,
        prim: u32,
        [w, h]: [u16; 2],
        label: Label,
    ) -> Result<Self, Failure> {
        let [x, y] = packer.place([w, h]).ok_or(Failure::Label)?;
        Ok(Self {
            prim,
            cell: [x, y, w, h],
            label,
        })
    }

    // Until packed, the tail holds both sizes in `cell` and the scaled baseline in `label.scale`.
    #[cfg(any(windows, target_os = "macos", test))]
    fn pending(
        prim: u32,
        [w, h]: [u16; 2],
        mut label: Label,
        scaled: Option<ScaleCell>,
        at: f32,
    ) -> Self {
        let ([sw, sh], baseline) = if label.halo == LabelHalo::Off {
            scaled
                .and_then(|cell| {
                    let scaled = crate::limits::label_cell(cell.size.map(|side| side * at), 0)?;
                    Some((scaled.size, baseline(cell.ascent * at, scaled.inset[1])?))
                })
                .unwrap_or(([0, 0], 0))
        } else {
            ([w, h], 0)
        };
        label.scale = baseline;
        Self {
            prim,
            cell: [w, h, sw, sh],
            label,
        }
    }

    #[cfg(any(windows, target_os = "macos", test))]
    fn pack_pending(self, packer: &mut Shelf, scale: Option<u16>) -> Result<Self, Failure> {
        let [w, h, sw, sh] = self.cell;
        let mut label = self.label;
        label.scale = 256;
        let size = if let Some(scale) = scale {
            if label.halo == LabelHalo::Off {
                label.baseline = self.label.scale;
                label.scale = scale;
            }
            [sw, sh]
        } else {
            [w, h]
        };
        Self::pack(packer, self.prim, size, label)
    }
}

/// Where a label goes is drawing content: nothing.
impl fmt::Debug for Placed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Placed")
    }
}

/// A placement with nothing in it, written over each one a wipe forgets.
const WIPED: Placed = Placed {
    prim: 0,
    cell: [0; 4],
    label: Label {
        baseline: 0,
        left: 0,
        anchor: [0.0; 2],
        color: Color {
            rgb: 0,
            opacity: 0.0,
        },
        recolour: false,
        halo: LabelHalo::Off,
        scale: 256,
    },
};

/// Whether `text` holds a character a font draws in its own colours, which a colour override
/// would flatten: Unicode's `Emoji_Presentation` ranges outside the U+1F000 block, the
/// Miscellaneous Symbols and Dingbats blocks, that block, and the emoji presentation selector.
/// Symbols in those blocks that a font draws in one colour are flagged too, so an override
/// misses them.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn colour_glyphs(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(
            u32::from(character),
            0x231A..=0x231B
                | 0x23E9..=0x23EC
                | 0x23F0
                | 0x23F3
                | 0x25FD..=0x25FE
                | 0x2600..=0x27BF
                | 0x2B1B..=0x2B1C
                | 0x2B50
                | 0x2B55
                | 0xFE0F
                | 0x1_F000..=0x1_FAFF
        )
    })
}

/// The page's part `placed` covers, `[width, height]` from its top left.
pub(crate) fn extent(placed: &[Placed]) -> [u16; 2] {
    placed.iter().fold([0, 0], |[width, height], label| {
        let [x, y, w, h] = label.cell;
        [
            width.max(x.saturating_add(w)),
            height.max(y.saturating_add(h)),
        ]
    })
}

/// A raster scale as a label stores it, 8.8 fixed: 1 is 256 and [`MAX_LABEL_SCALE`] is 1,024.
/// Kept between the two, so a label always divides by a real scale.
///
/// [`MAX_LABEL_SCALE`]: crate::limits::MAX_LABEL_SCALE
#[cfg(any(windows, target_os = "macos", test))]
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rounded and clamped to a u16's range first"
)]
pub(crate) fn fixed(scale: f32) -> u16 {
    let scale = if scale.is_finite() { scale } else { 1.0 };
    (scale.clamp(1.0, crate::limits::MAX_LABEL_SCALE) * 256.0).round() as u16
}

/// The scale a stored 8.8 fixed value is, exactly as the label shader decodes it.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn unfixed(value: u16) -> f32 {
    f32::from(value) / 256.0
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn baseline(ascent: f32, top: u16) -> Option<u16> {
    whole(ascent.round() + f32::from(top))
}

#[cfg(any(windows, target_os = "macos", test))]
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a whole value, checked to be in range first"
)]
pub(crate) fn whole(value: f32) -> Option<u16> {
    (0.0..=f32::from(u16::MAX))
        .contains(&value)
        .then_some(value as u16)
}

/// Rings each haloed label of `placed` in `halo`, in place on the page's `pixels`, `stride` bytes a
/// row, once all of them are drawn. Its halo is the disc of [`LABEL_HALO`] pixels around its ink,
/// kept to its cell. A label an override recolours becomes coverage: its ink stays in alpha and
/// the halo under the ink goes in red, so drawing paints each in its own colour. A label with
/// colour glyphs, which an override only fades, gets the halo composited under its ink.
pub(crate) fn ring(placed: &[Placed], halo: Option<Color>, pixels: &mut [u8], stride: u32) {
    let (Some(halo), Ok(stride)) = (halo, usize::try_from(stride)) else {
        return;
    };
    let mut planes = Planes::new();
    for label in placed
        .iter()
        .filter(|label| label.label.halo != LabelHalo::Off)
    {
        ring_one(label, halo, pixels, stride, &mut planes);
    }
}

/// The page's width in pixels.
#[expect(
    clippy::as_conversions,
    reason = "a u16 widens to usize without loss, and From isn't const"
)]
const PAGE_WIDTH: usize = PAGE[0] as usize;
/// Pixels a halo reaches past the ink.
#[expect(
    clippy::as_conversions,
    reason = "a u16 widens to usize without loss, and From isn't const"
)]
const REACH: usize = LABEL_HALO as usize;
/// Rows a ring keeps at once: the row it writes and two on each side.
const SLOTS: usize = 5;
const _: () = assert!(
    LABEL_HALO == 2,
    "the ring's disc is two pixels, its corners cut: rows within one take a run of five, a row two away a run of three"
);

/// A row of nothing, past a cell's top or bottom.
const CLEAR: [u8; PAGE_WIDTH] = [0; PAGE_WIDTH];

/// Five rows of one cell's ink alpha as the raster left it, and each one's widest value within
/// two pixels and within one on its own row, so the disc's rows are maxima of whole runs.
struct Planes {
    alpha: [[u8; PAGE_WIDTH]; SLOTS],
    wide: [[u8; PAGE_WIDTH]; SLOTS],
    narrow: [[u8; PAGE_WIDTH]; SLOTS],
}

impl Planes {
    fn new() -> Self {
        Self {
            alpha: [CLEAR; SLOTS],
            wide: [CLEAR; SLOTS],
            narrow: [CLEAR; SLOTS],
        }
    }

    /// Reads row `y` of `cell`, `width` pixels, from `pixels` into its slot.
    fn load(&mut self, row: &[u8], y: usize, width: usize) {
        let at = y % SLOTS;
        let alpha = &mut self.alpha[at][..width];
        for (slot, texel) in alpha.iter_mut().zip(row.as_chunks::<4>().0) {
            *slot = texel[3];
        }
        let alpha = &self.alpha[at][..width];
        for x in 0..width {
            let near = &alpha[x.saturating_sub(1)..(x + 2).min(width)];
            let far = &alpha[x.saturating_sub(2)..(x + 3).min(width)];
            self.narrow[at][x] = near.iter().copied().max().unwrap_or(0);
            self.wide[at][x] = far.iter().copied().max().unwrap_or(0);
        }
    }
}

/// The bytes of `cell`'s row `y`, `width` pixels of four, in `pixels`.
fn row_of(
    pixels: &mut [u8],
    [left, top]: [usize; 2],
    y: usize,
    width: usize,
    stride: usize,
) -> Option<&mut [u8]> {
    let start = (top + y) * stride + left * 4;
    pixels.get_mut(start..start + width * 4)
}

/// Rings one label's ink. Rows are read ahead of the one written, so a row's alpha is read as the
/// raster left it.
fn ring_one(placed: &Placed, halo: Color, pixels: &mut [u8], stride: usize, planes: &mut Planes) {
    let [left, top, width, height] = placed.cell.map(usize::from);
    let [red, green, blue] = [1, 2, 3].map(|n| f32::from(halo.rgb.to_be_bytes()[n]));
    for ahead in 0..REACH.min(height) {
        if let Some(row) = row_of(pixels, [left, top], ahead, width, stride) {
            planes.load(row, ahead, width);
        }
    }
    for y in 0..height {
        if y + REACH < height
            && let Some(row) = row_of(pixels, [left, top], y + REACH, width, stride)
        {
            planes.load(row, y + REACH, width);
        }
        let wide = |j: Option<usize>| {
            j.filter(|j| *j < height)
                .map_or(&CLEAR, |j| &planes.wide[j % SLOTS])
        };
        let narrow = |j: Option<usize>| {
            j.filter(|j| *j < height)
                .map_or(&CLEAR, |j| &planes.narrow[j % SLOTS])
        };
        let rows = (
            [wide(y.checked_sub(1)), wide(Some(y)), wide(Some(y + 1))],
            [narrow(y.checked_sub(2)), narrow(Some(y + 2))],
        );
        let ink = &planes.alpha[y % SLOTS];
        let Some(row) = row_of(pixels, [left, top], y, width, stride) else {
            continue;
        };
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let most = rows
                .0
                .iter()
                .map(|plane| plane[x])
                .chain(rows.1.iter().map(|plane| plane[x]))
                .max()
                .unwrap_or(0);
            let under = f32::from(most) * f32::from(255 - ink[x]) / 255.0;
            if placed.label.recolour {
                pixel[..3].copy_from_slice(&[0, 0, byte(under)]);
            } else {
                let under = under * halo.opacity / 255.0;
                for (channel, paint) in pixel.iter_mut().zip([blue, green, red, 255.0]) {
                    *channel = byte(f32::from(*channel) + paint * under);
                }
            }
        }
    }
}

/// A channel's value, rounded and kept to a byte.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rounded and clamped to a byte's range first"
)]
fn byte(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

/// One geometry's labels on the page, in a list reserved once and reused for the next geometry.
pub struct Sheet {
    placed: Vec<Placed>,
    packer: Shelf,
    /// The paint under its haloed labels, once for the geometry.
    halo: Option<Color>,
    /// The mesh's number for the next shape of the geometry being built.
    next_prim: u32,
    /// The geometry being built.
    building: Option<GeometryId>,
    /// The geometry its last finished build holds.
    built: Option<GeometryId>,
}

impl Sheet {
    /// Bytes its list reserves, boxed; the page is `limits::PAGE_BYTES`.
    pub const BYTES: usize = size_of::<Self>() + MAX_LABELS * size_of::<Placed>();

    /// Reserves the list at its cap.
    pub fn new() -> Self {
        Self {
            placed: Vec::with_capacity(MAX_LABELS),
            packer: Shelf::EMPTY,
            halo: None,
            next_prim: 0,
            building: None,
            built: None,
        }
    }

    /// Starts placing the geometry `id`'s labels in place of whatever this sheet held.
    pub fn begin(&mut self, id: GeometryId) {
        self.placed.clear();
        self.packer = Shelf::EMPTY;
        self.next_prim = 0;
        self.building = Some(id);
        self.built = None;
    }

    /// Numbers the shapes of `part`, which the mesh has just taken, as the mesh does, and hands
    /// `label` each text with its number to place. The batch isn't wiped here.
    ///
    /// # Errors
    /// The first failure `label` answers, and [`Failure::Build`] for an object whose shapes the
    /// batch doesn't hold, which a part the mesh took can't be. The caller then cancels the
    /// build, the mesh's with it.
    pub fn extend(
        &mut self,
        input: &BuildInput,
        part: Part<'_>,
        mut label: impl FnMut(&mut Self, u32, Shape) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        self.halo = part.halo;
        let mut next = self.next_prim;
        let result = Self::walk(input, part, &mut next, |prim, shape| {
            label(self, prim, shape)
        });
        self.next_prim = next;
        result
    }

    fn walk(
        input: &BuildInput,
        part: Part<'_>,
        next: &mut u32,
        mut visit: impl FnMut(u32, Shape) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        for object in part.objects {
            for shape in input.shapes(object).ok_or(Failure::Build)? {
                let prim = *next;
                *next = prim.checked_add(1).ok_or(Failure::Build)?;
                if matches!(shape, Shape::Text { .. }) {
                    visit(prim, *shape)?;
                }
            }
        }
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos", test))]
    fn raster<P: LabelPage + ?Sized>(
        &mut self,
        page: &mut P,
        input: &BuildInput,
        part: Part<'_>,
        scale: u16,
    ) -> Result<(), Failure> {
        let start = self.placed.len();
        let mut layouts = std::mem::take(page.layouts());
        let fit = self.plan(page, &mut layouts, input, part, scale);
        let result = fit.and_then(|(packer, next)| {
            if !layouts.is_empty() {
                page.paint(&self.placed[start..], &layouts)?;
            }
            self.packer = packer;
            self.next_prim = next;
            self.halo = part.halo;
            Ok(())
        });
        layouts.clear();
        *page.layouts() = layouts;
        if result.is_err() {
            self.discard_from(start);
        }
        result
    }

    #[cfg(any(windows, target_os = "macos", test))]
    fn plan<P: LabelPage + ?Sized>(
        &mut self,
        page: &mut P,
        layouts: &mut Vec<P::Layout>,
        input: &BuildInput,
        part: Part<'_>,
        scale: u16,
    ) -> Result<(Shelf, u32), Failure> {
        let start = self.placed.len();
        let (mut packer, mut next) = (self.packer, self.next_prim);
        let density = unfixed(scale);
        Self::walk(input, part, &mut next, |prim, shape| {
            let Shape::Text { text, .. } = shape else {
                return Err(Failure::Build);
            };
            if self.placed.len() == MAX_LABELS {
                return Err(Failure::Label);
            }
            let text = input
                .text(text)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .ok_or(Failure::Build)?;
            let LabelPlan {
                size,
                scaled,
                label,
                layout,
            } = page.shape(text, shape, part.halo).ok_or(Failure::Label)?;
            let placed = if scale == 256 {
                Placed::pack(&mut packer, prim, size, label)?
            } else {
                Placed::pending(prim, size, label, scaled, density)
            };
            self.placed.push(placed);
            layouts.push(layout);
            Ok(())
        })?;
        if scale > 256 {
            let pending = &mut self.placed[start..];
            let mut preview = packer;
            let scaled = pending.iter().all(|label| {
                let [_, _, w, h] = label.cell;
                w != 0 && preview.place([w, h]).is_some()
            });
            for label in pending {
                *label = label.pack_pending(&mut packer, scaled.then_some(scale))?;
            }
        }
        Ok((packer, next))
    }

    #[cfg(any(windows, target_os = "macos", test))]
    fn discard_from(&mut self, start: usize) {
        self.placed[start..].fill(WIPED);
        self.placed.truncate(start);
    }

    /// Places primitive `prim`'s label in a cell of `size`, its margin included, and answers the
    /// cell's corner.
    ///
    /// # Errors
    /// [`Failure::Label`] past [`MAX_LABELS`] labels or for a cell the page can't take; nothing
    /// is placed.
    pub fn place(&mut self, prim: u32, size: [u16; 2], label: Label) -> Result<[u16; 2], Failure> {
        let placed = Placed::pack(&mut self.packer, prim, size, label)?;
        self.placed.push(placed);
        Ok([placed.cell[0], placed.cell[1]])
    }

    /// Ends the build with the mesh's; it can't fail. Its labels stay until the next `begin`.
    pub fn finish(&mut self) {
        if let Some(id) = self.building.take() {
            self.built = Some(id);
        }
    }

    /// The geometry its last finished build holds; none before one finishes and from the next
    /// `begin` on.
    pub fn geometry(&self) -> Option<GeometryId> {
        self.built
    }

    /// Drops the build in progress and the labels it placed, so a failed or cut geometry keeps
    /// none. A finished build stays.
    pub fn cancel(&mut self) {
        if self.building.take().is_some() {
            self.placed.clear();
            self.packer = Shelf::EMPTY;
        }
    }

    /// Overwrites every placement and forgets the build, finished or not, so nothing of a
    /// geometry's labels stays once it is uploaded, cut or replaced.
    pub fn wipe(&mut self) {
        self.placed.fill(WIPED);
        self.placed.clear();
        self.packer = Shelf::EMPTY;
        self.halo = None;
        self.built = None;
    }

    /// The paint under its haloed labels; none for a geometry without a halo.
    pub fn halo(&self) -> Option<Color> {
        self.halo
    }

    /// Every label placed, in primitive order.
    pub fn placed(&self) -> &[Placed] {
        &self.placed
    }

    /// The bytes its list really reserves.
    #[cfg(test)]
    pub(crate) fn reserved(&self) -> usize {
        size_of::<Self>() + self.placed.capacity() * size_of::<Placed>()
    }
}

impl Default for Sheet {
    fn default() -> Self {
        Self::new()
    }
}

/// Counts only: where labels go is the drawing's.
impl fmt::Debug for Sheet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sheet")
            .field("placed", &self.placed.len())
            .finish_non_exhaustive()
    }
}
