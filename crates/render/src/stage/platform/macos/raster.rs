//! The label raster: one geometry's labels shaped by Core Text and drawn into the one label page,
//! premultiplied BGRA of `limits::PAGE` in a Core Graphics bitmap context, at one pixel per
//! logical pixel. It is made on the stage thread's first label, or at the warm, and lives on that
//! thread.

use std::{ptr, slice, str};

use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGColorSpace,
    CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
};

use super::{super::RasterInitError, text::Shaper};
use crate::limits::{LABEL_HALO, LABEL_TEXT_UNITS, PAGE, label_cell};
use crate::stage::platform::whole;
use crate::stage::{
    BuildInput, Failure, Label, LabelHalo, Part, Shape, Sheet, Weight, colour_glyphs, fixed,
    unfixed, units,
};

/// One geometry's labels on the page.
pub(crate) struct Raster {
    /// Draws into the page, whose bytes it allocates and holds: B, G, R, A in memory, rows from
    /// the top, the bytes a label texture's upload reads in place.
    page: CFRetained<CGContext>,
    shaper: Shaper,
    /// One label's UTF-16 copy, zeroed after each label.
    text16: Vec<u16>,
    /// Whether anything may have been drawn since the page was last cleared.
    dirty: bool,
}

impl Raster {
    /// A raster shaping in `family`; unavailable when the system lacks that family or Core Graphics
    /// refuses the page.
    pub(crate) fn new(family: &str) -> Result<Self, RasterInitError> {
        let shaper = Shaper::new(family).ok_or(RasterInitError::Unavailable)?;
        let space = CGColorSpace::new_device_rgb().ok_or(RasterInitError::Unavailable)?;
        // SAFETY: no data, so Core Graphics allocates the page and frees it with the context;
        // eight bits a channel, four channels a pixel, in the page's sizes.
        let page = unsafe {
            CGBitmapContextCreate(
                ptr::null_mut(),
                usize::from(PAGE[0]),
                usize::from(PAGE[1]),
                8,
                4 * usize::from(PAGE[0]),
                Some(&space),
                CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
            )
        }
        .ok_or(RasterInitError::Unavailable)?;
        // The page is transparent, so text is grey coverage, never smoothed against a backdrop.
        CGContext::set_allows_font_smoothing(Some(&page), false);
        let mut raster = Self {
            page,
            shaper,
            text16: Vec::with_capacity(LABEL_TEXT_UNITS),
            dirty: true,
        };
        // Core Graphics doesn't document what a new page holds, so it is cleared before any label.
        raster.wipe();
        Ok(raster)
    }

    /// Places and draws the labels of `part`, which the mesh has just taken.
    ///
    /// # Errors
    /// [`Failure::Label`] for a label that can't be shaped or placed; the sheet's own failures
    /// otherwise.
    pub(crate) fn extend(
        &mut self,
        sheet: &mut Sheet,
        input: &BuildInput,
        part: Part<'_>,
        scale: f32,
    ) -> Result<(), Failure> {
        sheet.extend(input, part, |sheet, prim, shape| {
            self.dirty = true;
            self.label(sheet, input, prim, shape, scale)
        })
    }

    /// Clears the page if anything may be on it; always clear once it returns.
    pub(crate) fn wipe(&mut self) -> bool {
        if !self.dirty {
            return true;
        }
        let whole = CGRect::new(
            CGPoint::ZERO,
            CGSize::new(f64::from(PAGE[0]), f64::from(PAGE[1])),
        );
        CGContext::clear_rect(Some(&self.page), whole);
        self.dirty = false;
        true
    }

    /// Lends the page's top `rows` rows, in place, to `read`: their bytes, premultiplied BGRA,
    /// which it may change, and the stride between rows. None past the page's rows or without
    /// its bytes.
    pub(crate) fn page<T>(
        &mut self,
        rows: u16,
        read: impl FnOnce(&mut [u8], u32) -> T,
    ) -> Option<T> {
        let data = CGBitmapContextGetData(Some(&self.page));
        let stride = CGBitmapContextGetBytesPerRow(Some(&self.page));
        if data.is_null() || rows > PAGE[1] {
            return None;
        }
        // SAFETY: the context holds `stride` bytes for each of the page's rows at `data` for as
        // long as it lives, past `read`; nothing else reaches them while `&mut self` is lent.
        let bytes =
            unsafe { slice::from_raw_parts_mut(data.cast::<u8>(), stride * usize::from(rows)) };
        Some(read(bytes, u32::try_from(stride).ok()?))
    }

    /// Copies a text shape's label and draws it, zeroing the copy on every path.
    fn label(
        &mut self,
        sheet: &mut Sheet,
        input: &BuildInput,
        prim: u32,
        shape: Shape,
        scale: f32,
    ) -> Result<(), Failure> {
        let Shape::Text { text, .. } = shape else {
            return Ok(());
        };
        let text = input
            .text(text)
            .and_then(|bytes| str::from_utf8(bytes).ok())
            .ok_or(Failure::Build)?;
        units(text, &mut self.text16);
        let drawn = self.draw(sheet, prim, shape, text, scale);
        self.text16.fill(0);
        drawn
    }

    /// Shapes the copied label, `text`, places its cell and draws it there, clipped to the cell.
    /// `scale` is how many texels one primitive unit draws at: the label is shaped, rastered and
    /// stored at it, and a label the page would wrap or cut there is refused so the caller can
    /// draw the whole part again at 1. The halo is a fixed ring of texels, so a haloed label
    /// stays at 1 and keeps it exactly. The shaped lines, which keep the text, go when it returns.
    fn draw(
        &mut self,
        sheet: &mut Sheet,
        prim: u32,
        shape: Shape,
        text: &str,
        scale: f32,
    ) -> Result<(), Failure> {
        let Shape::Text {
            origin,
            size,
            bold,
            color,
            max_width,
            align,
            halo,
            ..
        } = shape
        else {
            return Ok(());
        };
        let weight = if bold { Weight::Bold } else { Weight::Regular };
        let ring = halo != LabelHalo::Off && sheet.halo().is_some();
        let scale = if ring { 1.0 } else { scale };
        let stored = fixed(scale);
        // The shader decodes the stored value, so the cell is drawn at exactly its size.
        let scale = unfixed(stored);
        let shaped = self
            .shaper
            .shaped(
                &self.text16,
                size * scale,
                weight,
                max_width.map(|width| width * scale),
                align,
            )
            .ok_or(Failure::Label)?;
        if scale > 1.0 && shaped.limited {
            return Err(Failure::Label);
        }
        let cell =
            label_cell(shaped.size, if ring { LABEL_HALO } else { 0 }).ok_or(Failure::Label)?;
        let [left, top] = cell.inset;
        let baseline = whole(shaped.ascent.round() + f32::from(top)).ok_or(Failure::Label)?;
        let label = Label {
            baseline,
            left,
            anchor: [
                origin[0] + shaped.left / scale,
                origin[1] + shaped.ascent / scale,
            ],
            color,
            recolour: !colour_glyphs(text),
            halo,
            scale: stored,
        };
        let [width, height] = cell.size;
        let [x, y] = sheet.place(prim, cell.size, label)?.map(f32::from);
        let [red, green, blue] = [1, 2, 3].map(|at| f64::from(color.rgb.to_be_bytes()[at]) / 255.0);
        // Core Graphics counts up from the page's bottom, where the sheet counts down from its top.
        let up = |down: f32| f64::from(f32::from(PAGE[1]) - down);
        let cell = CGRect::new(
            CGPoint::new(f64::from(x), up(y + f32::from(height))),
            CGSize::new(f64::from(width), f64::from(height)),
        );
        let top = y + f32::from(baseline) - shaped.ascent;
        let context = Some(&*self.page);
        CGContext::save_g_state(context);
        CGContext::clip_to_rect(context, cell);
        CGContext::set_rgb_fill_color(context, red, green, blue, 1.0);
        for (line, [across, down]) in &shaped.lines {
            let pen = x + f32::from(left) - shaped.left + across;
            CGContext::set_text_position(context, f64::from(pen), up(top + down));
            // SAFETY: a line and the page's context, which outlive the call.
            unsafe { line.draw(&self.page) };
        }
        CGContext::restore_g_state(context);
        Ok(())
    }
}

/// Clears the page once more, so no label's pixels are freed with it.
impl Drop for Raster {
    fn drop(&mut self) {
        self.dirty = true;
        self.wipe();
    }
}

#[cfg(test)]
impl Raster {
    /// The page's pixels, row after row, four bytes each in B, G, R, A order.
    pub(crate) fn read(&mut self) -> Option<Vec<u8>> {
        let row = usize::from(PAGE[0]) * 4;
        self.page(PAGE[1], |bytes, stride| {
            bytes
                .chunks(usize::try_from(stride).unwrap_or(row))
                .flat_map(|line| &line[..row])
                .copied()
                .collect()
        })
    }

    /// The label copy as the last label left it.
    pub(crate) fn scratch(&self) -> &[u16] {
        &self.text16
    }
}
