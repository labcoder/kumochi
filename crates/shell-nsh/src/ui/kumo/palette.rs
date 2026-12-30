//! Kumo's colours, which `kumo.wgsl` takes as data: another palette needs no other program.

use nsh_core::Color;
use nsh_core::color::rgb;
use nsh_core::element::AdaptiveColor;
use nsh_core::shader::UniformValue;

/// One colour by Day and by Dusk, each `0xRRGGBB`.
#[derive(Clone, Copy)]
pub(crate) struct Shade {
    day: u32,
    dusk: u32,
}

impl Shade {
    pub(crate) const fn adaptive(self) -> AdaptiveColor {
        AdaptiveColor::rgb(self.day, self.dusk)
    }
}

const fn both(rgb: u32) -> Shade {
    looks(rgb, rgb)
}

const fn looks(day: u32, dusk: u32) -> Shade {
    Shade { day, dusk }
}

/// Declares the palette and, from the same list, the order and names the shader indexes it by.
macro_rules! palette {
    ($($(#[$doc:meta])* $shade:ident,)*) => {
        pub(crate) struct Palette {
            /// The body in one colour, for the drawings without shading.
            pub(crate) flat: Shade,
            $($(#[$doc])* pub(crate) $shade: Shade,)*
        }

        const NAMES: &[&str] = &[$(stringify!($shade)),*];

        impl Palette {
            const fn shades(&self) -> [Shade; NAMES.len()] {
                [$(self.$shade),*]
            }
        }
    };
}

palette! {
    /// The lit crown.
    pearl,
    /// The lit side.
    cloud,
    /// The bounce on the right shoulder.
    pale,
    /// The sky from below.
    sky,
    /// The side away from the light.
    shade,
    /// The highlight.
    glint,
    /// Just inside the outline.
    edge,
    /// The outline where the light meets it.
    rim,
    /// The thin line that parts him from a pale ground.
    line,
    /// What the air between lays over him.
    haze,
    /// The lit mist, high, low and at his foot.
    mist_high,
    mist_low,
    mist_floor,
    /// Overcast, in the order of the shades above.
    storm_top,
    storm_mid,
    storm_low,
    storm_sky,
    storm_pale,
    storm_veil,
    storm_glint,
    storm_edge,
    storm_rim,
    rain,
    rain_tip,
    rain_edge,
    rain_glint,
    /// Under him.
    shadow,
    /// The eyes and mouth, and under Overcast.
    ink,
    storm_ink,
}

pub(crate) const SKYLIGHT: Palette = Palette {
    flat: looks(0xBA_D8ED, 0xBC_DAEE),
    pearl: both(0xFA_FCFA),
    cloud: both(0xD7_E2E8),
    pale: both(0xA4_DBFB),
    sky: both(0x4A_A5E8),
    shade: both(0x47_759A),
    glint: both(0xFF_FEF6),
    edge: both(0x31_5F8D),
    rim: both(0xE2_F6FF),
    line: both(0x40_5F78),
    haze: looks(0x7C_9FB7, 0xB4_D3EC),
    mist_high: both(0xA0_BFD6),
    mist_low: both(0x3F_7FAF),
    mist_floor: both(0x42_7CB2),
    storm_top: both(0xFC_FCF9),
    storm_mid: both(0xDB_E2E6),
    storm_low: both(0x95_9FA7),
    storm_sky: both(0x9A_C4E3),
    storm_pale: both(0xA2_CAEC),
    storm_veil: both(0xF6_F9FB),
    storm_glint: both(0xFF_FEFA),
    storm_edge: both(0x60_7689),
    storm_rim: both(0xE2_EFF6),
    rain: looks(0x26_7FC3, 0x49_9EDA),
    rain_tip: looks(0x72_C5F1, 0x9F_DDFF),
    rain_edge: both(0x1D_73B1),
    rain_glint: both(0xF3_FDFF),
    shadow: looks(0x38_5165, 0x09_151C),
    ink: both(0x1B_2B39),
    storm_ink: both(0x20_2F3B),
};

impl Palette {
    /// Each shade in the look that shows, in the order `kumo.wgsl` indexes them.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the resolved native dark flag"
    )]
    pub(super) fn colors(&self, dusk: bool) -> [UniformValue; NAMES.len()] {
        self.shades()
            .map(|shade| Color::from(rgb(if dusk { shade.dusk } else { shade.day })).into())
    }
}

/// The names `kumo.wgsl` indexes the colours by, the ground after them.
pub(super) fn indexes() -> String {
    NAMES
        .iter()
        .chain(&["ground"])
        .enumerate()
        .map(|(at, name)| format!("const {}: i32 = {at};\n", name.to_uppercase()))
        .collect::<Vec<_>>()
        .concat()
}
