//! The app's own design layer: the theme's tokens and the springs, which views name instead of
//! writing raw colours, lengths or timings, and Kumo.

pub(crate) mod attention;
pub(crate) mod button;
pub(crate) mod card;
pub(crate) mod control;
pub(crate) mod disclosure;
pub(crate) mod dropdown;
pub(crate) mod focus;
pub(crate) mod glyph;
pub(crate) mod keycap;
pub(crate) mod kumo;
#[expect(
    dead_code,
    reason = "the panel and window motion tokens are reserved for their surfaces"
)]
pub(crate) mod motion;
pub(crate) mod picker;
pub(crate) mod question;
pub(crate) mod radio;
pub(crate) mod setting;
pub(crate) mod switch;
pub(crate) mod tab;
pub(crate) mod text;
pub(crate) mod theme;
pub(crate) mod written;

#[cfg(test)]
mod sensitive_tests;
