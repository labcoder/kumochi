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

/// A point on the lower-scale display lands on that display's own pixel, and the display at the
/// largest scale keeps points × scale. Mutation: scale the desktop-wide point alone.
#[test]
fn a_point_takes_its_displays_own_scale_and_place() {
    let [built_in, right] = displays(&[BUILT_IN, external([1728.0, 0.0])])[..] else {
        panic!("both displays map");
    };
    assert_eq!(built_in.physical([100.75, 1116.5]), [201.5, 2233.0]);
    assert_eq!(right.physical([1738.5, 20.5]), [3466.5, 20.5]);
    assert_eq!(right.physical([3647.5, 1079.5]), [5375.5, 1079.5]);
    assert_eq!(
        right.physical([1700.0, -4.0]),
        [3428.0, -4.0],
        "a window hanging off its display stays on that display's scale"
    );

    let [_, left] = displays(&[BUILT_IN, external([-1920.0, 0.0])])[..] else {
        panic!("both displays map");
    };
    assert_eq!(left.physical([-0.5, 0.0]), [-1920.5, 0.0]);
    assert_eq!(left.physical([-1920.0, 1079.0]), [-3840.0, 1079.0]);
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
