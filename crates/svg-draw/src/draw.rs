//! The drawing itself, with `resvg` on the CPU. It reads no file and no address: both of the
//! renderer's image lookups answer nothing, it has no resources folder, and text is set only in
//! the [`Fonts`] given. It bounds neither time nor memory, so it runs only in the drawing worker,
//! which is ended at a deadline and capped by its job.

use std::fmt;
use std::sync::Arc;

use resvg::tiny_skia::{Pixmap, PremultipliedColorU8, Transform};
use resvg::usvg::fontdb::{Database, Family, Query};
use resvg::usvg::{FontResolver, ImageHrefResolver, Options, Tree};

use crate::{Fit, MAX_PIXELS, Picture, Refusal, warnings};

/// The only faces text is set in. A family an SVG names picks among them, never a file.
#[derive(Clone)]
pub struct Fonts {
    faces: Arc<Database>,
    text: String,
}

impl Fonts {
    /// The faces in `files`, with `text` for any family they don't hold and `mono` for a
    /// `monospace` one. None when they hold no `text` face.
    #[must_use]
    pub fn new(files: impl IntoIterator<Item = Vec<u8>>, text: &str, mono: &str) -> Option<Self> {
        let mut faces = Database::new();
        for file in files {
            faces.load_font_data(file);
        }
        faces.set_serif_family(text);
        faces.set_sans_serif_family(text);
        faces.set_cursive_family(text);
        faces.set_fantasy_family(text);
        faces.set_monospace_family(mono);
        faces.query(&Query {
            families: &[Family::Name(text)],
            ..Query::default()
        })?;
        Some(Self {
            faces: Arc::new(faces),
            text: text.to_owned(),
        })
    }

    /// No faces: an SVG with text is refused.
    #[must_use]
    pub fn none() -> Self {
        Self {
            faces: Arc::new(Database::new()),
            text: String::new(),
        }
    }
}

impl fmt::Debug for Fonts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fonts")
            .field("faces", &self.faces.len())
            .finish_non_exhaustive()
    }
}

/// Draws `svg` at the largest size `fit` allows, on nothing: what the SVG leaves bare is
/// transparent. A warning refuses the picture, but none doesn't prove it whole, since the renderer
/// drops some things without a word; the shell's check refuses those it knows of first.
///
/// # Errors
/// [`Refusal`].
pub fn draw(svg: &str, fit: Fit, fonts: &Fonts) -> Result<Picture, Refusal> {
    let (drawn, warnings) =
        warnings::counted(|| render(svg, fit, fonts)).ok_or(Refusal::Incomplete)?;
    let picture = drawn?;
    let blank = picture
        .rgba
        .iter()
        .skip(3)
        .step_by(4)
        .all(|alpha| *alpha == 0);
    if warnings > 0 || blank {
        return Err(Refusal::Incomplete);
    }
    Ok(picture)
}

fn render(svg: &str, fit: Fit, fonts: &Fonts) -> Result<Picture, Refusal> {
    let fallback = FontResolver::default_fallback_selector();
    let options = Options {
        font_family: fonts.text.clone(),
        fontdb: Arc::clone(&fonts.faces),
        font_resolver: FontResolver {
            // It warns when another face has the character, which is no loss. When none has, the
            // text layout gives its own warning.
            select_fallback: Box::new(move |character, used, faces| {
                warnings::uncounted(|| fallback(character, used, faces))
            }),
            ..FontResolver::default()
        },
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Options::default()
    };
    let tree = Tree::from_str(svg, &options).map_err(|_| Refusal::Invalid)?;
    let natural = [tree.size().width(), tree.size().height()];
    let size = fitted(natural, fit);
    let mut pixels = Pixmap::new(size[0], size[1]).ok_or(Refusal::Invalid)?;
    let [across, down] = [0, 1].map(|side| pixels_f32(size[side]) / natural[side]);
    resvg::render(
        &tree,
        Transform::from_scale(across, down),
        &mut pixels.as_mut(),
    );
    Ok(Picture {
        rgba: straight(&pixels),
        size,
    })
}

fn straight(pixels: &Pixmap) -> Vec<u8> {
    let straight = pixels.pixels().iter().map(PremultipliedColorU8::demultiply);
    straight
        .flat_map(|pixel| [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()])
        .collect()
}

/// The pixels a drawing of `natural` SVG units takes: its own shape, as large as `fit` and
/// [`MAX_PIXELS`] allow, and at least one pixel each way.
fn fitted(natural: [f32; 2], fit: Fit) -> [u32; 2] {
    let [width, height] = natural.map(f64::from);
    let scale = f64::from(fit.scale)
        .min(f64::from(fit.width) / width)
        .min(f64::from(fit.height) / height)
        .min((f64::from(MAX_PIXELS) / width / height).sqrt());
    let across = whole(width * scale).clamp(1, fit.width);
    let down = whole(height * scale).clamp(1, fit.height.min(MAX_PIXELS / across));
    [across, down]
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a rounded side, which the cast saturates and the caller clamps"
)]
fn whole(side: f64) -> u32 {
    side.round() as u32
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a picture's side is far below where an f32 loses whole numbers"
)]
fn pixels_f32(side: u32) -> f32 {
    side as f32
}

#[cfg(test)]
#[path = "draw_tests.rs"]
mod tests;
