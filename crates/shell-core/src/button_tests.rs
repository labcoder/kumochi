use super::*;

/// The surfaces a button sits on: the window's, and the panel's, the darkest one in Day.
const SURFACES: [(&str, Palette, [Rgba; 2]); 2] = [
    ("Day", DAY, [Rgba(0xFAF9_FFFF), Rgba(0xDDDC_E4FF)]),
    ("Dusk", DUSK, [Rgba(0x1413_1CFF), Rgba(0x201F_2AFF)]),
];

/// `top` composited over the opaque `under`.
fn over(top: Rgba, under: Rgba) -> [f32; 3] {
    let [r, g, b, a] = top.channels();
    let [ur, ug, ub, _] = under.channels();
    [
        r * a + ur * (1.0 - a),
        g * a + ug * (1.0 - a),
        b * a + ub * (1.0 - a),
    ]
}

/// WCAG 2's contrast ratio of two opaque colours.
fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
    let luminance = |rgb: [f32; 3]| {
        let [r, g, b] = rgb.map(|c| {
            if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[test]
fn channels_read_the_hex_in_order() {
    assert_eq!(Rgba(0xFF80_0033).channels(), [1.0, 128.0 / 255.0, 0.0, 0.2]);
    assert_eq!(Rgba::CLEAR.channels(), [0.0; 4]);
}

#[test]
fn contrast_matches_wcag_on_known_pairs() {
    assert!((contrast([0.0; 3], [1.0; 3]) - 21.0).abs() < 1e-3);
    assert!((contrast([1.0; 3], [1.0; 3]) - 1.0).abs() < 1e-6);
}

#[test]
fn every_active_label_reads_at_four_and_a_half_to_one_on_both_surfaces() {
    for (look, palette, surfaces) in SURFACES {
        for surface in surfaces {
            for kind in Kind::ALL {
                let faces = palette.faces(kind);
                for (state, face) in [
                    ("rest", faces.rest),
                    ("hover", faces.hover),
                    ("pressed", faces.pressed),
                ] {
                    let fill = over(face.fill, surface);
                    let ratio = contrast(over(face.label, surface), fill);
                    assert!(
                        ratio >= 4.5,
                        "{look} {kind:?} {state} on {surface:?}: {ratio}"
                    );
                }
            }
        }
    }
}

#[test]
fn every_boxed_kind_at_rest_is_found_by_a_fill_or_an_edge_of_three_to_one() {
    for (look, palette, surfaces) in SURFACES {
        for surface in surfaces {
            let ground = over(surface, surface);
            for kind in Kind::ALL.into_iter().filter(|&kind| kind != Kind::Link) {
                let rest = palette.faces(kind).rest;
                let fill = contrast(over(rest.fill, surface), ground);
                let edge = contrast(over(rest.edge, surface), ground);
                assert!(
                    fill.max(edge) >= 3.0,
                    "{look} {kind:?} on {surface:?}: {fill} {edge}"
                );
            }
        }
    }
}

#[test]
fn the_disabled_face_and_the_ring_stay_at_three_to_one() {
    for (look, palette, surfaces) in SURFACES {
        for surface in surfaces {
            let ground = over(surface, surface);
            let disabled = contrast(over(palette.disabled, surface), ground);
            let ring = contrast(over(palette.ring, surface), ground);
            assert!(
                disabled >= 3.0,
                "{look} disabled on {surface:?}: {disabled}"
            );
            assert!(ring >= 3.0, "{look} ring on {surface:?}: {ring}");
        }
    }
}

#[test]
fn only_a_press_presses_in_and_the_rest_is_raised() {
    for (look, palette, _) in SURFACES {
        for kind in Kind::ALL.into_iter().filter(|&kind| kind != Kind::Link) {
            let faces = palette.faces(kind);
            assert_eq!(faces.pressed.shadow, Shadow::NONE, "{look} {kind:?}");
            assert_eq!(faces.pressed.light, Rgba::CLEAR, "{look} {kind:?}");
            assert!(
                faces.pressed.inset.y > faces.rest.inset.y,
                "{look} {kind:?}"
            );
        }
    }
}

#[test]
fn a_link_is_its_label_alone_at_the_contrast_the_board_states() {
    // Rest, hover and pressed on the window and the panel, from the reference board.
    let board = [
        (DAY, [[6.46, 4.97], [9.86, 7.58], [11.64, 8.96]]),
        (DUSK, [[9.43, 8.33], [14.18, 12.52], [7.26, 6.41]]),
    ];
    for ((look, _, surfaces), (palette, ratios)) in SURFACES.into_iter().zip(board) {
        let faces = palette.faces(Kind::Link);
        for (face, ratios) in [faces.rest, faces.hover, faces.pressed]
            .into_iter()
            .zip(ratios)
        {
            let bare = Face {
                fill: Rgba::CLEAR,
                edge: Rgba::CLEAR,
                label: face.label,
                light: Rgba::CLEAR,
                inset: Shadow::NONE,
                shadow: Shadow::NONE,
            };
            assert_eq!(face, bare, "{look}");
            for (surface, ratio) in surfaces.into_iter().zip(ratios) {
                let ground = over(surface, surface);
                let measured = contrast(over(face.label, surface), ground);
                assert!(
                    (measured - ratio).abs() < 0.01,
                    "{look}: {measured} for {ratio}"
                );
            }
        }
    }
    assert!(!Kind::Link.sinks() && Kind::Secondary.sinks());
    assert_eq!(Kind::Link.padding_x(Size::Default.metrics()), 4.0);
    assert_eq!(Kind::Primary.padding_x(Size::Compact.metrics()), 12.0);
}
