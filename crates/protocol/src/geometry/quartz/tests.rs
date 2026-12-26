use super::*;

fn screen(id: u32, origin: [f64; 2], points: [f64; 2], pixels: [usize; 2]) -> Screen {
    Screen {
        id,
        origin,
        points,
        pixels,
        mirrored: false,
    }
}

/// A built-in display at 2×, at the Quartz origin.
const BUILT_IN: Screen = Screen {
    id: 1,
    origin: [0.0, 0.0],
    points: [1728.0, 1117.0],
    pixels: [3456, 2234],
    mirrored: false,
};

const BUILT_IN_MAPPED: Display = Display {
    id: 1,
    origin: [0, 0],
    points: [1728, 1117],
    bounds: PhysicalRect {
        origin: [0, 0],
        size: [3456, 2234],
    },
    scale: 2,
};

/// An ordinary monitor at 1×.
fn external(origin: [f64; 2]) -> Screen {
    screen(2, origin, [1920.0, 1080.0], [1920, 1080])
}

fn external_mapped(origin: [i32; 2], physical: [i32; 2]) -> Display {
    Display {
        id: 2,
        origin,
        points: [1920, 1080],
        bounds: PhysicalRect {
            origin: physical,
            size: [1920, 1080],
        },
        scale: 1,
    }
}

fn share_a_pixel(a: PhysicalRect, b: PhysicalRect) -> bool {
    (0..2).all(|axis| {
        let [(a0, a1), (b0, b1)] = [a, b].map(|rect| {
            let start = i64::from(rect.origin[axis]);
            (start, start + i64::from(rect.size[axis]))
        });
        a0 < b1 && b0 < a1
    })
}

/// A 1× display beside a 2× one: each keeps its own pixels, and no pixel is on both. Mutations:
/// place each origin at its own scale (right of the built-in then overlaps it), or at the
/// smallest scale (the built-in right of an external primary then overlaps it).
#[test]
fn a_one_x_display_beside_a_two_x_one_maps_each_at_its_own_scale() {
    let beside = [
        ([1728.0, 0.0], [1728, 0], [3456, 0]),
        ([-1920.0, 0.0], [-1920, 0], [-3840, 0]),
        ([-96.0, -1080.0], [-96, -1080], [-192, -2160]),
        ([0.0, 1117.0], [0, 1117], [0, 2234]),
    ];
    for (origin, whole, physical) in beside {
        let mapped = displays(&[BUILT_IN, external(origin)]);
        assert_eq!(
            mapped,
            [BUILT_IN_MAPPED, external_mapped(whole, physical)],
            "{origin:?}"
        );
        assert!(
            !share_a_pixel(mapped[0].bounds, mapped[1].bounds),
            "{origin:?}"
        );
    }

    let mut right = BUILT_IN;
    right.origin = [1920.0, 0.0];
    let mapped = displays(&[external([0.0, 0.0]), right]);
    assert_eq!(
        mapped,
        [
            external_mapped([0, 0], [0, 0]),
            Display {
                origin: [1920, 0],
                bounds: PhysicalRect {
                    origin: [3840, 0],
                    size: [3456, 2234],
                },
                ..BUILT_IN_MAPPED
            },
        ]
    );
    assert!(!share_a_pixel(mapped[0].bounds, mapped[1].bounds));
}

/// What a display's place adds to points × its own scale: nothing at the largest scale, and
/// the rest of the way to its origin below it. Mutation: no offset, the desktop-wide point
/// scaled alone.
#[test]
fn a_display_below_the_largest_scale_is_offset_to_its_place() {
    let offsets = |screens: &[Screen]| -> Vec<[i64; 2]> {
        displays(screens).iter().map(Display::offset).collect()
    };
    assert_eq!(
        offsets(&[BUILT_IN, external([1728.0, 0.0])]),
        [[0, 0], [1728, 0]]
    );
    assert_eq!(
        offsets(&[BUILT_IN, external([-1920.0, 0.0])]),
        [[0, 0], [-1920, 0]]
    );
    assert_eq!(
        offsets(&[BUILT_IN, external([-96.0, -1080.0])]),
        [[0, 0], [-96, -1080]]
    );
    let mut right = BUILT_IN;
    right.origin = [1920.0, 0.0];
    assert_eq!(offsets(&[external([0.0, 0.0]), right]), [[0, 0], [0, 0]]);
}

/// One display that doesn't map takes nothing else with it. Mutation: refuse the whole desktop.
#[test]
fn a_display_that_does_not_map_is_left_out_and_the_others_stay() {
    let fractional = screen(2, [1728.0, 0.0], [1440.0, 900.0], [2160, 1350]);
    let uneven = screen(2, [1728.0, 0.0], [1920.0, 1080.0], [1920, 1081]);
    let unread = screen(2, [1728.0, 0.0], [1920.0, 1080.0], [0, 0]);
    let no_points = screen(2, [1728.0, 0.0], [0.0, 1080.0], [0, 1080]);
    let half_origin = screen(2, [1728.5, 0.0], [1920.0, 1080.0], [1920, 1080]);
    let half_points = screen(2, [1728.0, 0.0], [1920.5, 1080.0], [1920, 1080]);
    let not_a_number = screen(2, [f64::NAN, 0.0], [1920.0, 1080.0], [1920, 1080]);
    for bad in [
        fractional,
        uneven,
        unread,
        no_points,
        half_origin,
        half_points,
        not_a_number,
    ] {
        assert_eq!(displays(&[bad, BUILT_IN]), [BUILT_IN_MAPPED], "{bad:?}");
    }
    assert_eq!(displays(&[]), []);
    assert_eq!(displays(&[fractional]), []);
}

/// The origin is placed at the largest scale, so it must fit there: the last one that does, and
/// one point past it.
#[test]
fn a_display_whose_origin_would_overflow_is_left_out() {
    let far = |x: f64| screen(2, [x, 0.0], [1920.0, 1080.0], [1920, 1080]);
    assert_eq!(
        displays(&[BUILT_IN, far(-1_073_741_824.0)]),
        [
            BUILT_IN_MAPPED,
            external_mapped([-1_073_741_824, 0], [i32::MIN, 0])
        ]
    );
    assert_eq!(
        displays(&[BUILT_IN, far(-1_073_741_825.0)]),
        [BUILT_IN_MAPPED]
    );
}

/// A display left out for its place decides nothing for the others. Mutations: choose the
/// largest scale before asking whether its display can be placed; let a display win an overlap
/// and then fail to be placed.
#[test]
fn a_display_that_cannot_be_placed_changes_nothing_for_the_others() {
    let beside = [BUILT_IN_MAPPED, external_mapped([1728, 0], [3456, 0])];
    // Its scale passes every check of its own, and its origin fits at no scale from there up.
    let vast = screen(3, [101.0, 1200.0], [1.0, 1.0], [44_739_242, 44_739_242]);
    assert_eq!(displays(&[BUILT_IN, external([1728.0, 0.0])]), beside);
    assert_eq!(displays(&[BUILT_IN, external([1728.0, 0.0]), vast]), beside);

    // Two over the same points: the first fits at 1× but not beside the 2× built-in, so the
    // second, which does, is the one kept.
    let small = |id: u32, x: f64| screen(id, [x, 0.0], [8.0, 4.0], [8, 4]);
    let last_that_fits = Display {
        id: 4,
        origin: [-1_073_741_824, 0],
        points: [8, 4],
        bounds: PhysicalRect {
            origin: [i32::MIN, 0],
            size: [8, 4],
        },
        scale: 1,
    };
    assert_eq!(
        displays(&[
            BUILT_IN,
            small(3, -1_073_741_825.0),
            small(4, -1_073_741_824.0)
        ]),
        [BUILT_IN_MAPPED, last_that_fits]
    );
}

/// Hardware mirroring lists one display, which maps like any other. Software mirroring lists
/// every copy over the same points, and only the first is kept. Mutation: refuse a mirrored
/// display.
#[test]
fn a_mirror_sets_display_maps_and_its_copies_are_left_out() {
    let mirrored = Screen {
        mirrored: true,
        ..BUILT_IN
    };
    assert_eq!(displays(&[mirrored]), [BUILT_IN_MAPPED]);

    let copy = Screen {
        mirrored: true,
        ..external([0.0, 0.0])
    };
    assert_eq!(displays(&[mirrored, copy]), [BUILT_IN_MAPPED]);
    assert_eq!(
        displays(&[copy, mirrored]),
        [external_mapped([0, 0], [0, 0])]
    );
}

/// The display at the Quartz origin is the primary, so one listed before it over some of its
/// points never displaces it. Mutation: keep whichever Quartz lists first.
#[test]
fn a_display_over_the_primarys_points_never_displaces_it() {
    let over = screen(3, [100.0, 100.0], [800.0, 600.0], [800, 600]);
    assert_eq!(displays(&[over, BUILT_IN]), [BUILT_IN_MAPPED]);
    let edge = screen(3, [1727.0, 0.0], [800.0, 600.0], [800, 600]);
    assert_eq!(displays(&[edge, BUILT_IN]), [BUILT_IN_MAPPED]);
}
