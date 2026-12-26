//! Palette resolution shared by preparation and the renderer.
use crate::{
    display::Paint,
    record::{Color, Rgb, Token},
};

/// How opaque the palette's surface is in the halo under ink with no backing: the least that keeps
/// the palette's text inks at AA over a black or a white desktop in both palettes.
pub(crate) const HALO_OPACITY: f32 = 0.9;
/// How opaque the palette's surface is in the plate under a standalone diagram: enough that words
/// behind it don't mix with the diagram's own.
pub const PLATE_OPACITY: f32 = 0.97;
/// How opaque the palette's line color is in the plate's edge: enough to find the plate over a
/// window of nearly its own color, and quieter than the diagram's own lines.
pub const PLATE_LINE_OPACITY: f32 = 0.35;

/// The host-selected scene palette and default text size: [`Theme::default`] is the dark one, for
/// Dusk, and [`Theme::light`] is Day's. Both keep the same size, so a palette never moves layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// Main foreground.
    pub fg: Rgb,
    /// Secondary foreground.
    pub muted: Rgb,
    /// Background.
    pub surface: Rgb,
    /// Raised background.
    pub surface_raised: Rgb,
    /// Default line color.
    pub line: Rgb,
    /// Host accent.
    pub accent: Rgb,
    /// The spotlight's scrim.
    pub scrim: Rgb,
    /// Categorical colors in order, which the named hues share.
    pub series: [Rgb; 8],
    /// Default font size in logical pixels.
    pub font_size: f32,
}
fn rgb(value: u32) -> Rgb {
    value.try_into().expect("palette entries are 24-bit RGB")
}
impl Default for Theme {
    fn default() -> Self {
        Self {
            fg: rgb(0x00f3_f1f8),
            muted: rgb(0x00a9_a4b8),
            surface: rgb(0x001d_1b26),
            surface_raised: rgb(0x002a_2735),
            line: rgb(0x008d_88a0),
            accent: rgb(0x007a_a2ff),
            scrim: rgb(0x000d_0c12),
            series: [
                0x007a_a2ff,
                0x005f_d39a,
                0x00f5_c15c,
                0x00ff_6b7d,
                0x00b2_8cff,
                0x004f_d1d9,
                0x00ff_9a5c,
                0x00f3_8bc8,
            ]
            .map(rgb),
            font_size: 15.0,
        }
    }
}
impl Theme {
    /// Day's palette: dark ink on light surfaces, each hue deepened to keep AA contrast on the
    /// backings drawings paint. The spotlight's scrim stays the dark default's.
    pub fn light() -> Self {
        Self {
            fg: rgb(0x001b_1a2b),
            muted: rgb(0x0055_536b),
            surface: rgb(0x00fa_f9ff),
            surface_raised: rgb(0x00ff_ffff),
            line: rgb(0x0062_5f74),
            accent: rgb(0x004f_48c9),
            series: [
                0x002d_5ac6,
                0x0017_6e45,
                0x0084_5900,
                0x00b2_2c38,
                0x006f_42cd,
                0x000d_6b71,
                0x00a0_4617,
                0x00a9_2e70,
            ]
            .map(rgb),
            ..Self::default()
        }
    }
    /// Resolves a typed color without parsing strings or allocating.
    pub fn resolve(&self, color: &Color) -> Rgb {
        let token = match color {
            Color::Hex(value) => return *value,
            Color::Token(token) => token,
        };
        match token {
            Token::Fg => self.fg,
            Token::White => rgb(0x00f3_f1f8),
            Token::Muted => self.muted,
            Token::Accent => self.accent,
            Token::Surface => self.surface_raised,
            Token::Blue => self.series[0],
            Token::Green => self.series[1],
            Token::Amber => self.series[2],
            Token::Red => self.series[3],
            Token::Purple => self.series[4],
            Token::Teal => self.series[5],
            Token::Orange => self.series[6],
            Token::Pink => self.series[7],
            Token::Gray => self.line,
            Token::Black => rgb(0x0015_141b),
        }
    }
    /// `ink` where it reads at AA on `back`, painted over the surface; elsewhere the better there
    /// of the palette's two inks, its foreground and that surface.
    pub(crate) fn ink_on(&self, back: Paint, ink: Rgb) -> Rgb {
        let back = over(
            channels(back.rgb),
            f64::from(back.opacity),
            channels(self.surface),
        );
        let ratio = |ink| contrast(channels(ink), back);
        if ratio(ink) >= 4.5 {
            ink
        } else if ratio(self.surface) > ratio(self.fg) {
            self.surface
        } else {
            self.fg
        }
    }
    /// The halo under strokes with no backing: the surface, faded so it softens rather than boxes
    /// what it meets.
    pub(crate) fn ink_halo(&self) -> Paint {
        Paint::from(self.surface).faded(HALO_OPACITY)
    }
    /// Deterministic categorical color, cycling after the eight series colors.
    pub fn series(&self, index: usize) -> Rgb {
        self.series[index % self.series.len()]
    }
}

/// For opted-in static text only, switch a failing full halo to the other built-in
/// surface if it passes on both grounds. Allow a byte each on the ink and
/// premultiplied ring channels, plus the ring's alpha contribution over white.
pub fn text_halo_rgb(ink: u32, surface: u32, opacity: f32) -> u32 {
    let dark = Theme::default().surface;
    let light = Theme::light().surface;
    let (current, other, margin) = if surface == dark.get() {
        (dark, light, -1.0)
    } else if surface == light.get() {
        (light, dark, 1.0)
    } else {
        return surface;
    };
    let Ok(ink) = Rgb::try_from(ink) else {
        return surface;
    };
    let passes = |ring, margin: f64| {
        let ink = channels(ink).map(|c| (c - margin).clamp(0.0, 255.0));
        [(0.0, margin), (255.0, 2.0 * margin)]
            .into_iter()
            .all(|(ground, error)| {
                let backing = over(channels(ring), f64::from(opacity), [ground; 3]);
                contrast(ink, backing.map(|c| (c + error).clamp(0.0, 255.0))) >= 4.5
            })
    };
    if opacity.to_bits() == HALO_OPACITY.to_bits() && !passes(current, 0.0) && passes(other, margin)
    {
        other.get()
    } else {
        surface
    }
}

/// The two inks words on their item's own fill may take when a color track paints that fill, in the
/// palette whose surface is `surface`: its foreground and that surface, the pair
/// `Theme::ink_on` picks from on a static fill.
pub fn label_inks(surface: u32) -> [u32; 2] {
    let light = Theme::light();
    let fg = if surface == light.surface.get() {
        light.fg
    } else {
        Theme::default().fg
    };
    [fg.get(), surface]
}

/// A color's 8-bit sRGB channels.
fn channels(color: Rgb) -> [f64; 3] {
    [16, 8, 0].map(|shift| f64::from((color.get() >> shift) & 0xff))
}

/// `top` painted at `alpha` over `bottom`, as the painter blends in sRGB.
fn over(top: [f64; 3], alpha: f64, bottom: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| top[i] * alpha + bottom[i] * (1.0 - alpha))
}

/// WCAG 2's contrast ratio of two sRGB colors.
fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let luminance = |color: [f64; 3]| {
        let [r, g, b] = color.map(|channel| {
            let v = channel / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{Item, Prim};
    use serde_json::json;
    #[test]
    fn typed_colors_keep_the_spike_palette_and_host_overrides() {
        let theme = Theme {
            accent: rgb(0x0012_3456),
            ..Theme::default()
        };
        assert_eq!(
            theme.resolve(&Color::Token(Token::Accent)).get(),
            0x0012_3456
        );
        assert_eq!(theme.resolve(&Color::Token(Token::Blue)).get(), 0x007a_a2ff);
        assert_eq!(
            theme.resolve(&Color::Hex(rgb(0x00ab_cdef))).get(),
            0x00ab_cdef
        );
        assert_eq!(theme.series(9).get(), 0x005f_d39a);
    }

    #[test]
    fn a_nonstandard_halo_opacity_keeps_the_supplied_surface() {
        let dark = Theme::default().surface.get();
        let light = Theme::light().surface.get();
        let brown = 0x65_43_21;
        assert_eq!(text_halo_rgb(brown, dark, HALO_OPACITY), light);
        assert_eq!(text_halo_rgb(brown, dark, HALO_OPACITY.next_down()), dark);
    }

    #[test]
    fn both_palettes_keep_aa_contrast_on_the_backings_drawings_paint() {
        let (black, white) = ([0.0; 3], [255.0; 3]);
        assert!((contrast(black, white) - 21.0).abs() < 1e-9);
        for (name, theme) in [("dark", Theme::default()), ("light", Theme::light())] {
            let inks = [(theme.fg, 4.5), (theme.muted, 4.5), (theme.accent, 4.5)]
                .into_iter()
                .chain(theme.series.map(|hue| (hue, 4.5)))
                .chain([(theme.line, 3.0)]);
            let halo = theme.ink_halo();
            for (ink, least) in inks {
                let ink = channels(ink);
                for desktop in [black, white] {
                    let table = over(channels(theme.surface), 0.95, desktop);
                    // A chart's frame, a node, a table row tinted with the ink's own hue, and the
                    // halo under ink with no backing.
                    for backing in [
                        over(channels(theme.surface), 0.92, desktop),
                        over(channels(theme.surface_raised), 0.95, desktop),
                        over(ink, 0.1, table),
                        over(channels(halo.rgb), f64::from(halo.opacity), desktop),
                    ] {
                        let ratio = contrast(ink, backing);
                        assert!(
                            ratio >= least,
                            "{name}: {ink:?} on {backing:?} is {ratio:.2}"
                        );
                    }
                }
            }
        }
    }

    /// Every token a drawing's text can take from the palette, on the plate over a black and a
    /// white desktop. `white`, `black` and `surface` aren't ink colors: each fades on one look's
    /// surfaces, here as anywhere.
    /// Mutation: a plate at 0.92, where Dusk's gray reads 3.96.
    #[test]
    fn every_palette_text_color_keeps_aa_contrast_on_a_drawings_plate() {
        for (name, theme) in [("Dusk", Theme::default()), ("Day", Theme::light())] {
            let plate = Paint::from(theme.surface).faded(PLATE_OPACITY);
            for token in [
                Token::Fg,
                Token::Muted,
                Token::Accent,
                Token::Blue,
                Token::Green,
                Token::Amber,
                Token::Red,
                Token::Purple,
                Token::Teal,
                Token::Orange,
                Token::Pink,
                Token::Gray,
            ] {
                let ink = channels(theme.resolve(&Color::Token(token)));
                for desktop in [[0.0; 3], [255.0; 3]] {
                    let back = over(channels(plate.rgb), f64::from(plate.opacity), desktop);
                    let ratio = contrast(ink, back);
                    assert!(
                        ratio >= 4.5,
                        "{name}: {token:?} over {desktop:?} is {ratio:.2}"
                    );
                }
            }
        }
    }

    /// A desktop of the plate's own color is where the plate alone disappears.
    /// Mutation: no edge, where the ratio is 1.
    #[test]
    fn a_drawings_plate_keeps_a_visible_edge_over_its_own_color() {
        for (name, theme) in [("Dusk", Theme::default()), ("Day", Theme::light())] {
            let surface = channels(theme.surface);
            let edge = over(channels(theme.line), f64::from(PLATE_LINE_OPACITY), surface);
            let ratio = contrast(edge, surface);
            assert!(ratio >= 1.5, "{name}: {ratio:.2}");
        }
    }

    fn prepared_shapes(theme: &Theme, put: &serde_json::Value) -> Vec<Item> {
        use crate::{
            Record, SceneEvent,
            display::WideMeasure,
            layout::{SurfaceGeometry, recover},
            parse_draw_record,
        };
        use std::sync::{Arc, atomic::AtomicBool};

        let Record::Begin(header) =
            parse_draw_record(br#"{"begin":{"scene":"labels","surface":"overlay","alt":""}}"#)
                .expect("header")
        else {
            panic!("begin");
        };
        let record = json!({"step":{"id":"s","put":put}});
        let Record::Step(step) = parse_draw_record(record.to_string().as_bytes()).expect("step")
        else {
            panic!("step");
        };
        let log = [SceneEvent::Step {
            revision: 1,
            step: Arc::new(step),
        }];
        let (_, layout) = recover(
            header,
            &log,
            SurfaceGeometry::Overlay {
                default_canvas: [960.0, 600.0],
            },
            &Arc::new(theme.clone()),
            &mut WideMeasure,
            &AtomicBool::new(false),
            None,
        )
        .expect("prepared drawing");
        layout.items()
    }

    fn label(item: &Item) -> Paint {
        let Some(Prim::Text { color, .. }) = item.primitives.last() else {
            panic!("shape label");
        };
        *color
    }

    fn fill_paint(item: &Item) -> Paint {
        match item.primitives[0] {
            Prim::Rect {
                fill: Some(color), ..
            }
            | Prim::Fill { color, .. } => color,
            _ => panic!("shape fill"),
        }
    }

    fn label_contrast(item: &Item, back: Paint) -> f64 {
        let ink = label(item);
        assert_eq!((item.opacity, back.opacity, ink.opacity), (1.0, 1.0, 1.0));
        contrast(channels(ink.rgb), channels(back.rgb))
    }

    #[test]
    fn shape_labels_meet_aa_on_their_own_palette_fill() {
        for fill in [
            "blue", "green", "amber", "red", "purple", "teal", "orange", "pink", "accent", "fg",
            "muted", "gray", "surface", "white", "black",
        ] {
            for (name, theme) in [("Dusk", Theme::default()), ("Day", Theme::light())] {
                let items = prepared_shapes(
                    &theme,
                    &json!([{"shape":{
                        "id":"a","kind":"rect","box":[0,0,120,40],"width":0,"fill":fill,"label":"A"
                    }}]),
                );
                let ratio = label_contrast(&items[0], fill_paint(&items[0]));
                assert!(ratio >= 4.5, "{name}: label on {fill} is {ratio:.2}");
            }
        }
    }

    /// Mutation: the foreground on every literal fill, where a word on yellow measures 1.0 in Dusk.
    #[test]
    fn labels_on_any_literal_fill_stay_readable() {
        let shapes = [
            json!({"kind":"rect","box":[0,0,120,40]}),
            json!({"kind":"circle","box":[0,0,80,80]}),
            json!({"kind":"polygon","points":[[0,0],[240,0],[120,240]]}),
        ];
        let levels = [0x00, 0x33, 0x66, 0x80, 0x99, 0xcc, 0xff];
        for (name, theme) in [("Dusk", Theme::default()), ("Day", Theme::light())] {
            for (index, (r, g, b)) in levels
                .iter()
                .flat_map(|r| levels.iter().map(move |g| (r, g)))
                .flat_map(|(r, g)| levels.iter().map(move |b| (r, g, b)))
                .enumerate()
            {
                let mut shape = shapes[index % shapes.len()].clone();
                shape["id"] = json!("a");
                shape["label"] = json!("Word");
                shape["fill"] = json!(format!("#{r:02x}{g:02x}{b:02x}"));
                let items = prepared_shapes(&theme, &json!([{"shape":shape}]));
                let ratio = label_contrast(&items[0], fill_paint(&items[0]));
                assert!(ratio >= 3.8, "{name}: {ratio:.2} on {shape}");
            }
        }
    }

    /// Mutations: a row's own color wherever it fades; the foreground where that color reads.
    #[test]
    fn a_row_keeps_its_color_only_where_it_reads() {
        for (name, theme) in [("Dusk", Theme::default()), ("Day", Theme::light())] {
            for (color, day, dusk) in [
                ("red", true, true),
                ("white", false, true),
                ("black", true, false),
                ("#ffff00", false, true),
                ("#000080", true, false),
            ] {
                let keeps = if name == "Day" { day } else { dusk };
                for emphasis in [false, true] {
                    let items = prepared_shapes(
                        &theme,
                        &json!([
                            {"table":{"id":"t","cols":["A"]}},
                            {"row":{"id":"r","in":"t","cells":["B"],"color":color,"emphasis":emphasis}}
                        ]),
                    );
                    let row = items
                        .iter()
                        .find(|item| item.parent.is_some())
                        .expect("row");
                    let words = row
                        .primitives
                        .iter()
                        .find_map(|prim| match prim {
                            Prim::Text { color, .. } => Some(color.rgb),
                            _ => None,
                        })
                        .expect("a cell");
                    let own = theme.resolve(&serde_json::from_value(json!(color)).expect("color"));
                    let expected = if keeps { own } else { theme.fg };
                    assert_eq!(words, expected, "{name}: {color}, emphasis {emphasis}");
                }
            }
        }
    }

    #[test]
    fn shape_labels_contrast_with_a_border_covering_the_entire_fill() {
        for theme in [Theme::default(), Theme::light()] {
            for (fill, border) in [("blue", "surface"), ("surface", "blue")] {
                let items = prepared_shapes(
                    &theme,
                    &json!([{"shape":{
                        "id":"a","kind":"rect","box":[40,40,120,40],"fill":fill,
                        "color":border,"width":20,"label":"A"
                    }}]),
                );
                let Prim::Rect {
                    border: Some((back, _)),
                    ..
                } = items[0].primitives[0]
                else {
                    panic!("bordered label");
                };
                let ratio = label_contrast(&items[0], back);
                assert!(ratio >= 4.5, "label on {border} border is {ratio:.2}");
            }
        }
    }

    #[test]
    fn shape_labels_in_a_polygon_cutout_keep_contrast_on_the_underlying_surface() {
        for theme in [Theme::default(), Theme::light()] {
            let items = prepared_shapes(
                &theme,
                &json!([
                    {"shape":{"id":"s","kind":"rect","box":[0,0,240,240],"fill":"surface","width":0}},
                    {"shape":{"id":"a","kind":"polygon","fill":"blue","width":0,"label":"A",
                        "points":[[0,0],[240,0],[240,40],[40,40],[40,240],[0,240]]}}
                ]),
            );
            let ratio = label_contrast(&items[1], fill_paint(&items[0]));
            assert!(ratio >= 4.5, "label over cutout is {ratio:.2}");
        }
    }

    #[test]
    fn shape_labels_at_the_wrap_cap_cannot_assume_centered_clearance() {
        let long = "W".repeat(400);
        for theme in [Theme::default(), Theme::light()] {
            let wide = |text: &str, width: u16| {
                prepared_shapes(
                    &theme,
                    &json!([{"shape":{
                        "id":"a","kind":"rect","box":[0,0,6400,4600],"fill":"blue",
                        "color":"surface","width":width,"label":text
                    }}]),
                )
            };
            let capped = wide(&long, 2100);
            let Prim::Rect {
                border: Some((back, _)),
                ..
            } = capped[0].primitives[0]
            else {
                panic!("inset border");
            };
            let ratio = label_contrast(&capped[0], back);
            assert!(ratio >= 4.5, "capped label on left border is {ratio:.2}");
            for items in [wide("A", 2100), wide(&long, 0)] {
                assert!(label_contrast(&items[0], fill_paint(&items[0])) >= 4.5);
            }
        }
    }

    #[test]
    fn shape_labels_need_room_for_the_whole_measured_box() {
        for theme in [Theme::default(), Theme::light()] {
            let backed = prepared_shapes(
                &theme,
                &json!([
                    {"shape":{"id":"fit","kind":"rect","box":[0,0,64,45],"fill":"blue","width":0,"label":"AAAAAAAA"}},
                    {"shape":{"id":"round","kind":"circle","box":[240,0,60,60],"fill":"blue","label":"A"}},
                    {"shape":{"id":"wide","kind":"ellipse","box":[320,0,100,40],"fill":"blue","label":"A"}}
                ]),
            );
            assert_eq!(backed.len(), 3);
            for item in &backed {
                assert!(label_contrast(item, fill_paint(item)) >= 4.5);
            }
            let uncertain = prepared_shapes(
                &theme,
                &json!([
                    {"shape":{"id":"wrap","kind":"rect","box":[80,0,64,44],"fill":"blue","width":0,"label":"AAAAAAAA"}},
                    {"shape":{"id":"inset","kind":"rect","box":[160,0,64,40],"fill":"blue","color":"surface","width":12,"label":"A"}},
                    {"shape":{"id":"dashes","kind":"rect","box":[240,0,64,40],"fill":"surface","color":"blue","dash":true,"width":20,"label":"A"}},
                    {"shape":{"id":"radius","kind":"rect","box":[320,0,64,45],"radius":12,"fill":"blue","width":0,"label":"AAAAAAAA"}},
                    {"shape":{"id":"corner","kind":"circle","box":[440,0,40,40],"fill":"blue","width":0,"label":"AAA"}}
                ]),
            );
            assert_eq!(uncertain.len(), 5);
            for item in &uncertain {
                assert_eq!(label(item).rgb, theme.fg);
            }
        }
    }

    #[test]
    fn the_light_palette_keeps_the_layout_and_recolors_every_hue() {
        let (dark, light) = (Theme::default(), Theme::light());
        assert_eq!(light.font_size.to_bits(), dark.font_size.to_bits());
        for (token, index) in [
            (Token::Blue, 0),
            (Token::Green, 1),
            (Token::Amber, 2),
            (Token::Red, 3),
            (Token::Purple, 4),
            (Token::Teal, 5),
            (Token::Orange, 6),
            (Token::Pink, 7),
        ] {
            let color = Color::Token(token);
            assert_eq!(light.resolve(&color), light.series(index));
            assert_ne!(light.resolve(&color), dark.resolve(&color), "{token:?}");
        }
        assert_eq!(light.resolve(&Color::Token(Token::Gray)).get(), 0x0062_5f74);
        assert_eq!(
            light.resolve(&Color::Token(Token::White)).get(),
            0x00f3_f1f8
        );
    }
}
