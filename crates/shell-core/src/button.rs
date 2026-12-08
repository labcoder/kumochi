//! The button's look and motion, defined once for both shells (Buttons v2).
//!
//! Each shell's button reads these and draws them with its own framework: five kinds, each with
//! a face at rest, under the pointer and pressed, in Day and in Dusk, and one disabled face and
//! focus ring per look. Motion is the timing of the changes between faces; nothing runs at rest.

/// A colour in sRGB with straight alpha, written `0xRRGGBBAA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba(pub u32);

impl Rgba {
    /// Nothing drawn.
    pub const CLEAR: Self = Self(0);

    /// True if it draws nothing.
    #[must_use]
    pub const fn is_clear(self) -> bool {
        self.0.to_be_bytes()[3] == 0
    }

    /// The same colour with no alpha: what a fade to nothing ends on.
    #[must_use]
    pub const fn faded(self) -> Self {
        Self(self.0 & !0xFF)
    }

    /// Its red, green, blue and alpha, each in `0.0..=1.0`.
    #[must_use]
    pub fn channels(self) -> [f32; 4] {
        self.0.to_be_bytes().map(|c| f32::from(c) / 255.0)
    }
}

/// What a button is for, which sets how loud it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The one commitment in a decision area: Save, Continue.
    Primary,
    /// Ordinary actions, and Cancel.
    Secondary,
    /// Lower emphasis: Show details, Copy. Never anything destructive.
    Quiet,
    /// Anything that deletes or can't be undone.
    Destructive,
    /// Text only, for a low-commitment action inside content or beside a status: Not now, Open,
    /// Try again in a chat row. No fill, no edge and no sink; the pointer underlines it. Never
    /// destructive, never the only way forward, never in a dialog.
    Link,
}

impl Kind {
    /// Every kind.
    #[cfg(test)]
    pub(crate) const ALL: [Self; 5] = [
        Self::Primary,
        Self::Secondary,
        Self::Quiet,
        Self::Destructive,
        Self::Link,
    ];

    /// Whether a press sinks it: every kind but a link.
    #[must_use]
    pub const fn sinks(self) -> bool {
        !matches!(self, Self::Link)
    }

    /// The room beside its label in a button of `metrics`, in points: a link keeps only a little.
    #[must_use]
    pub const fn padding_x(self, metrics: Metrics) -> f32 {
        match self {
            Self::Link => 4.0,
            _ => metrics.padding_x,
        }
    }
}

/// A shadow straight below the button (`y` down, `blur` across), or pressed into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub color: Rgba,
    pub y: f32,
    pub blur: f32,
}

impl Shadow {
    /// No shadow.
    pub const NONE: Self = Self {
        color: Rgba::CLEAR,
        y: 0.0,
        blur: 0.0,
    };
}

/// How a button looks in one state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    /// Its fill; clear for none.
    pub fill: Rgba,
    /// Its one-point edge.
    pub edge: Rgba,
    /// Its label's colour.
    pub label: Rgba,
    /// The top light: white at this colour at the top, fading to nothing at [`LIGHT_STOP`].
    pub light: Rgba,
    /// Drawn inside the edge: a one-point highlight along the top at rest and under the pointer,
    /// the depth a press leaves.
    pub inset: Shadow,
    /// Drawn outside: soft depth at rest, the lift (Day) or glow (Dusk) under the pointer.
    pub shadow: Shadow,
}

/// A kind's three active faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Faces {
    pub rest: Face,
    pub hover: Face,
    pub pressed: Face,
}

/// Every button face in one look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub primary: Faces,
    pub secondary: Faces,
    pub quiet: Faces,
    pub destructive: Faces,
    pub link: Faces,
    /// A disabled button of any kind: no fill and no depth, a dashed edge and a lighter label.
    pub disabled: Rgba,
    /// The keyboard focus ring.
    pub ring: Rgba,
}

impl Palette {
    /// A kind's faces.
    #[must_use]
    pub const fn faces(&self, kind: Kind) -> Faces {
        match kind {
            Kind::Primary => self.primary,
            Kind::Secondary => self.secondary,
            Kind::Quiet => self.quiet,
            Kind::Destructive => self.destructive,
            Kind::Link => self.link,
        }
    }
}

/// Where the top light fades out, as a fraction of the height.
pub const LIGHT_STOP: f32 = 0.55;

/// How big a button is. Both sizes share the type, kinds, states, motion and focus ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// Onboarding, dialogs, Settings rows and the erase window.
    Default,
    /// Dense places: the panel header, the peek, task and chat rows, the message box.
    Compact,
}

/// A size's geometry, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub height: f32,
    /// The room beside the label.
    pub padding_x: f32,
    pub radius: f32,
}

impl Size {
    /// Its geometry.
    #[must_use]
    pub const fn metrics(self) -> Metrics {
        match self {
            Self::Default => Metrics {
                height: 36.0,
                padding_x: 16.0,
                radius: 9.0,
            },
            Self::Compact => Metrics {
                height: 28.0,
                padding_x: 12.0,
                radius: 8.0,
            },
        }
    }
}
/// Its label's size, in points.
pub const LABEL_SIZE: f32 = 14.0;
/// Its label's weight; a disabled label is [`DISABLED_WEIGHT`].
pub const LABEL_WEIGHT: u16 = 600;
/// A disabled label's weight.
pub const DISABLED_WEIGHT: u16 = 500;
/// The focus ring's width and the gap inside it, in points. The gap shows the surface.
pub const RING: f32 = 2.0;

/// The timing of every change between faces. Keyboard activation and the focus ring don't
/// animate.
pub mod motion {
    /// The strong ease-out every timed change uses, as CSS `cubic-bezier` control points.
    pub const EASE_OUT: [f32; 4] = [0.23, 1.0, 0.32, 1.0];
    /// The pointer arriving, in milliseconds.
    pub const HOVER_IN_MS: f32 = 120.0;
    /// The pointer leaving: slower, so a sweep across a row leaves a trail, not a flicker.
    pub const HOVER_OUT_MS: f32 = 200.0;
    /// A press sinking in.
    pub const PRESS_MS: f32 = 100.0;
    /// How far a press sinks the button.
    pub const PRESS_SCALE: f32 = 0.97;
    /// The release springs back: its stiffness and damping coefficient, at unit mass.
    pub const RELEASE_SPRING: (f32, f32) = (500.0, 30.0);
    /// Where a shell has no spring, the release runs this long on [`RELEASE_EASE`].
    pub const RELEASE_MS: f32 = 220.0;
    /// The release's small bounce, as `cubic-bezier` control points.
    pub const RELEASE_EASE: [f32; 4] = [0.34, 1.36, 0.64, 1.0];
    /// Turning enabled or disabled, and with less motion the release's colours.
    pub const STATE_MS: f32 = 160.0;
    /// One turn of the loading spinner, at a constant pace.
    pub const SPIN_MS: f32 = 700.0;
}

const fn rgba(v: u32) -> Rgba {
    Rgba(v)
}

const fn shadow(color: u32, y: f32, blur: f32) -> Shadow {
    Shadow {
        color: Rgba(color),
        y,
        blur,
    }
}

/// The one-point top highlight in `color`.
const fn highlight(color: u32) -> Shadow {
    shadow(color, 1.0, 0.0)
}

/// A link's face: its label alone.
const fn text_face(label: u32) -> Face {
    face(0, 0, label, 0, Shadow::NONE, Shadow::NONE)
}

const fn face(fill: u32, edge: u32, label: u32, light: u32, inset: Shadow, shadow: Shadow) -> Face {
    Face {
        fill: rgba(fill),
        edge: rgba(edge),
        label: rgba(label),
        light: rgba(light),
        inset,
        shadow,
    }
}

/// Day, on the window's or the panel's surface.
pub const DAY: Palette = Palette {
    primary: Faces {
        rest: face(
            0x4F48_C9FF,
            0x4F48_C9FF,
            0xFFFF_FFFF,
            0xFFFF_FF24,
            highlight(0xFFFF_FF38),
            shadow(0x1B1A_2B38, 1.0, 2.0),
        ),
        hover: face(
            0x3027_B1FF,
            0x3027_B1FF,
            0xFFFF_FFFF,
            0xFFFF_FF42,
            highlight(0xFFFF_FF42),
            shadow(0x3027_B161, 4.0, 12.0),
        ),
        pressed: face(
            0x2116_A5FF,
            0x2116_A5FF,
            0xFFFF_FFFF,
            0,
            shadow(0x0000_0059, 2.0, 4.0),
            Shadow::NONE,
        ),
    },
    secondary: Faces {
        rest: face(
            0xFFFF_FFFF,
            0x6E6B_84FF,
            0x1B1A_2BFF,
            0,
            Shadow::NONE,
            shadow(0x1B1A_2B1F, 1.0, 2.0),
        ),
        hover: face(
            0xE6E4_FAFF,
            0x4F48_C9FF,
            0x1B1A_2BFF,
            0,
            Shadow::NONE,
            shadow(0x4F48_C933, 4.0, 12.0),
        ),
        pressed: face(
            0xD9D6_F5FF,
            0x4F48_C9FF,
            0x1B1A_2BFF,
            0,
            shadow(0x1B1A_2B2E, 2.0, 4.0),
            Shadow::NONE,
        ),
    },
    quiet: Faces {
        rest: face(0, 0x4F48_C9FF, 0x342C_A3FF, 0, Shadow::NONE, Shadow::NONE),
        hover: face(
            0x4F48_C938,
            0x4F48_C9FF,
            0x342C_A3FF,
            0,
            Shadow::NONE,
            Shadow::NONE,
        ),
        pressed: face(
            0x4F48_C94D,
            0x3027_B1FF,
            0x342C_A3FF,
            0,
            shadow(0x4F48_C933, 2.0, 3.0),
            Shadow::NONE,
        ),
    },
    destructive: Faces {
        rest: face(
            0xC418_3AFF,
            0xC418_3AFF,
            0xFFFF_FFFF,
            0xFFFF_FF24,
            highlight(0xFFFF_FF33),
            shadow(0x780A_1E4D, 1.0, 2.0),
        ),
        hover: face(
            0x9609_25FF,
            0x9609_25FF,
            0xFFFF_FFFF,
            0xFFFF_FF42,
            highlight(0xFFFF_FF3D),
            shadow(0xC418_3A66, 4.0, 12.0),
        ),
        pressed: face(
            0x8403_1DFF,
            0x8403_1DFF,
            0xFFFF_FFFF,
            0,
            shadow(0x0000_0061, 2.0, 4.0),
            Shadow::NONE,
        ),
    },
    link: Faces {
        rest: text_face(0x4F48_C9FF),
        hover: text_face(0x342C_A3FF),
        pressed: text_face(0x2116_A5FF),
    },
    disabled: rgba(0x716E_86FF),
    ring: rgba(0x4F48_C9FF),
};

/// Dusk, on the window's or the panel's surface.
pub const DUSK: Palette = Palette {
    primary: Faces {
        rest: face(
            0xB8B2_F7FF,
            0xB8B2_F7FF,
            0x1515_1BFF,
            0xFFFF_FF24,
            highlight(0xFFFF_FF66),
            shadow(0x0000_0080, 1.0, 2.0),
        ),
        hover: face(
            0xE1DF_FCFF,
            0xE1DF_FCFF,
            0x1515_1BFF,
            0xFFFF_FF42,
            highlight(0xFFFF_FF8C),
            shadow(0xB8B2_F773, 0.0, 18.0),
        ),
        pressed: face(
            0xA19B_DFFF,
            0xA19B_DFFF,
            0x1515_1BFF,
            0,
            shadow(0x1515_1B66, 2.0, 4.0),
            Shadow::NONE,
        ),
    },
    secondary: Faces {
        rest: face(
            0x2C2A_3BFF,
            0x7D7A_96FF,
            0xF5F3_FFFF,
            0,
            highlight(0xFFFF_FF14),
            shadow(0x0000_0073, 1.0, 2.0),
        ),
        hover: face(
            0x403C_5CFF,
            0xB8B2_F7FF,
            0xF5F3_FFFF,
            0,
            highlight(0xFFFF_FF1A),
            shadow(0xB8B2_F740, 0.0, 14.0),
        ),
        pressed: face(
            0x2422_33FF,
            0xB8B2_F7FF,
            0xF5F3_FFFF,
            0,
            shadow(0x0000_0080, 2.0, 4.0),
            Shadow::NONE,
        ),
    },
    quiet: Faces {
        rest: face(0, 0xB8B2_F7FF, 0xC9C4_FAFF, 0, Shadow::NONE, Shadow::NONE),
        hover: face(
            0xB8B2_F72E,
            0xB8B2_F7FF,
            0xC9C4_FAFF,
            0,
            Shadow::NONE,
            shadow(0xB8B2_F740, 0.0, 12.0),
        ),
        pressed: face(
            0xB8B2_F742,
            0xE1DF_FCFF,
            0xC9C4_FAFF,
            0,
            shadow(0x0000_0066, 2.0, 3.0),
            Shadow::NONE,
        ),
    },
    destructive: Faces {
        rest: face(
            0xD229_3CFF,
            0xFF7A_88FF,
            0xFFFF_FFFF,
            0xFFFF_FF24,
            highlight(0xFFFF_FF38),
            shadow(0x0000_0080, 1.0, 2.0),
        ),
        hover: face(
            0xAD19_2CFF,
            0xFFA3_ADFF,
            0xFFFF_FFFF,
            0xFFFF_FF42,
            highlight(0xFFFF_FF42),
            shadow(0xFF5C_6E73, 0.0, 18.0),
        ),
        pressed: face(
            0x9E13_25FF,
            0xFF7A_88FF,
            0xFFFF_FFFF,
            0,
            shadow(0x0000_006B, 2.0, 4.0),
            Shadow::NONE,
        ),
    },
    link: Faces {
        rest: text_face(0xB8B2_F7FF),
        hover: text_face(0xE1DF_FCFF),
        pressed: text_face(0xA19B_DFFF),
    },
    disabled: rgba(0x7A77_8FFF),
    ring: rgba(0xB8B2_F7FF),
};

#[cfg(test)]
#[path = "button_tests.rs"]
mod tests;
