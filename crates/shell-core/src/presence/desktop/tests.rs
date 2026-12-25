use kumochi_protocol::geometry::monitor::{self, Monitor, Replaced};
use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};

use super::{Desktop, Display, Screen, UnsupportedLayout, pointed_among, steady};
use crate::presence::geometry::peek::DisplayTop;

fn screen(id: u32, origin: [f64; 2], points: [f64; 2], pixels: [usize; 2]) -> Screen {
    Screen {
        id,
        origin,
        points,
        pixels,
        mirrored: false,
    }
}

const BUILT_IN: Screen = Screen {
    id: 1,
    origin: [0.0, 0.0],
    points: [1728.0, 1117.0],
    pixels: [3456, 2234],
    mirrored: false,
};

fn two_side_by_side() -> Desktop {
    Desktop::map(&[
        screen(2, [-1280.0, 200.0], [1280.0, 720.0], [2560, 1440]),
        BUILT_IN,
    ])
    .unwrap()
}

#[test]
fn a_built_in_retina_display_maps_at_twice_its_points() {
    let desktop = Desktop::map(&[BUILT_IN]).unwrap();
    assert_eq!(
        *desktop.primary(),
        Display {
            id: 1,
            origin: [0, 0],
            points: [1728, 1117],
            bounds: PhysicalRect {
                origin: [0, 0],
                size: [3456, 2234],
            },
            scale: 2,
        }
    );
}

#[test]
fn only_a_gap_between_both_menu_areas_with_a_safe_inset_is_a_cutout() {
    let desktop = two_side_by_side();
    assert_eq!(
        desktop.display_top([778.25, 780.25, 32.25]),
        Some(DisplayTop {
            width: 3456,
            cutout: Some([1556, 1896, 65])
        })
    );
    for camera in [[0.0, 0.0, 32.0], [778.0, 780.0, 0.0], [864.0, 864.0, 32.0]] {
        assert_eq!(
            desktop.display_top(camera),
            Some(DisplayTop {
                width: 3456,
                cutout: None
            })
        );
    }
}

#[test]
fn a_display_left_of_the_primary_keeps_its_negative_origin() {
    let desktop = two_side_by_side();
    assert_eq!(desktop.primary().id, 1);
    assert_eq!(
        desktop.displays[0].bounds,
        PhysicalRect {
            origin: [-2560, 400],
            size: [2560, 1440],
        }
    );
}

/// A primary that doesn't map leaves nothing to place onto, even beside a display that does or
/// under a mirror's copy that does. Mutations: take the first display that maps for the primary;
/// take any display that maps at the origin for it.
#[test]
fn a_desktop_whose_primary_does_not_map_is_refused() {
    let fractional = screen(1, [0.0, 0.0], [1800.0, 1169.0], [3456, 2234]);
    let uneven = screen(1, [0.0, 0.0], [1728.0, 1117.0], [3456, 2235]);
    let fractional_points = screen(1, [0.0, 0.0], [1728.5, 1117.0], [3456, 2234]);
    let off_origin = screen(1, [0.5, 0.0], [1728.0, 1117.0], [3456, 2234]);
    let no_primary = screen(2, [1728.0, 0.0], [1280.0, 720.0], [2560, 1440]);
    let zero = screen(1, [0.0, 0.0], [0.0, 1117.0], [0, 2234]);
    let beside = screen(2, [1800.0, 0.0], [1280.0, 720.0], [2560, 1440]);
    // A mirror set mid-change: the primary's mode can't be read, and its copy's can.
    let unread = Screen {
        mirrored: true,
        ..screen(1, [0.0, 0.0], [1920.0, 1080.0], [0, 0])
    };
    let copy = Screen {
        mirrored: true,
        ..screen(2, [0.0, 0.0], [1920.0, 1080.0], [1920, 1080])
    };
    assert_eq!(Desktop::map(&[copy, unread]).unwrap().primary().id, 2);
    for screens in [
        &[][..],
        &[fractional][..],
        &[uneven][..],
        &[fractional_points][..],
        &[off_origin][..],
        &[no_primary][..],
        &[zero][..],
        &[fractional, beside][..],
        &[unread, copy][..],
    ] {
        assert_eq!(Desktop::map(screens), Err(UnsupportedLayout), "{screens:?}");
    }
}

/// A display at another scale, one that doesn't map, one over the primary's own points or a
/// mirrored primary leaves the primary exactly where it is alone. Mutations: refuse the desktop
/// for any of them; scale the primary's work area or top edge by the desktop's largest scale.
#[test]
fn the_primary_is_placed_onto_whatever_sits_beside_it() {
    let alone = Desktop::map(&[BUILT_IN]).unwrap();
    let one_x = screen(2, [1728.0, 0.0], [1920.0, 1080.0], [1920, 1080]);
    let fractional = screen(2, [1728.0, 0.0], [1440.0, 900.0], [2160, 1350]);
    let over = screen(2, [100.0, 100.0], [800.0, 600.0], [800, 600]);
    for beside in [one_x, fractional, over] {
        let desktop = Desktop::map(&[beside, BUILT_IN]).unwrap();
        assert_eq!(desktop.primary(), alone.primary(), "{beside:?}");
        assert_eq!(
            desktop.work_area([64.0, 0.0, 1664.0, 1080.0]),
            alone.work_area([64.0, 0.0, 1664.0, 1080.0]),
            "{beside:?}"
        );
    }
    let mirrored = Desktop::map(&[Screen {
        mirrored: true,
        ..BUILT_IN
    }])
    .unwrap();
    assert_eq!(mirrored.primary().bounds, alone.primary().bounds);
    assert_eq!(mirrored.primary().scale, 2);

    // The other way round: a 1× primary keeps its own scale beside the 2× built-in.
    let monitor = screen(2, [0.0, 0.0], [1920.0, 1080.0], [1920, 1080]);
    let built_in = Screen {
        origin: [1920.0, 0.0],
        ..BUILT_IN
    };
    let desktop = Desktop::map(&[built_in, monitor]).unwrap();
    assert_eq!(
        desktop.work_area([0.5, 0.0, 1919.0, 1055.0]),
        Some(PhysicalRect {
            origin: [1, 25],
            size: [1918, 1055]
        })
    );
    assert_eq!(
        desktop.display_top([800.0, 900.0, 30.0]),
        Some(DisplayTop {
            width: 1920,
            cutout: Some([800, 1020, 30])
        })
    );
}

/// The pointer on a 1× display beside the 2× primary reads on that display's pixels, and on a
/// display that doesn't map it reads nowhere. Mutation: scale the desktop-wide point.
#[test]
fn a_point_on_a_display_at_another_scale_is_on_that_displays_pixels() {
    let one_x = screen(2, [1728.0, 0.0], [1920.0, 1080.0], [1920, 1080]);
    let desktop = Desktop::map(&[BUILT_IN, one_x]).unwrap();
    let (display, point) = desktop.physical([1738.5, 20.5]).unwrap();
    assert_eq!((display.id, point), (2, PhysicalPoint([3466, 20])));
    let (display, point) = desktop.physical([3647.75, 1079.5]).unwrap();
    assert_eq!((display.id, point), (2, PhysicalPoint([5375, 1079])));
    let (display, point) = desktop.physical([1727.75, 20.5]).unwrap();
    assert_eq!((display.id, point), (1, PhysicalPoint([3455, 41])));

    let fractional = screen(2, [1728.0, 0.0], [1440.0, 900.0], [2160, 1350]);
    let desktop = Desktop::map(&[BUILT_IN, fractional]).unwrap();
    assert_eq!(desktop.physical([1738.5, 20.5]), None);
}

/// A point a hair inside a display's far edge is that display's last pixel, at one scale and at
/// two, whatever the float product rounds to. Mutation: add the display's place before rounding.
#[test]
fn a_point_at_a_displays_far_edge_stays_on_that_display() {
    let desktop = two_side_by_side();
    let (display, point) = desktop.physical([-1e-14, 300.0]).unwrap();
    assert_eq!((display.id, point), (2, PhysicalPoint([-1, 600])));

    let one_x = screen(2, [-1920.0, 0.0], [1920.0, 1080.0], [1920, 1080]);
    let desktop = Desktop::map(&[BUILT_IN, one_x]).unwrap();
    let (display, point) = desktop.physical([-1e-14, 0.0]).unwrap();
    assert_eq!((display.id, point), (2, PhysicalPoint([-1921, 0])));
    assert!(display.bounds.contains(point));
    let (display, point) = desktop.physical([-1920.0, 1079.5]).unwrap();
    assert_eq!((display.id, point), (2, PhysicalPoint([-3840, 1079])));
}

#[test]
fn displays_that_share_an_edge_are_not_an_overlap() {
    let right = screen(2, [1728.0, 0.0], [1280.0, 720.0], [2560, 1440]);
    let desktop = Desktop::map(&[BUILT_IN, right]).unwrap();
    assert_eq!(desktop.displays[1].bounds.origin, [3456, 0]);
}

#[test]
fn a_point_is_given_to_its_display_in_points_before_scaling() {
    let desktop = two_side_by_side();
    let (display, point) = desktop.physical([-0.25, 300.0]).unwrap();
    assert_eq!((display.id, point), (2, PhysicalPoint([-1, 600])));
    let (display, point) = desktop.physical([0.0, 300.0]).unwrap();
    assert_eq!((display.id, point), (1, PhysicalPoint([0, 600])));
    let (display, point) = desktop.physical([100.75, 1116.5]).unwrap();
    assert_eq!((display.id, point), (1, PhysicalPoint([201, 2233])));
}

#[test]
fn a_point_on_no_display_or_not_a_number_has_none() {
    let desktop = two_side_by_side();
    for point in [
        [1728.0, 10.0],
        [10.0, 1117.0],
        [-10.0, 199.5],
        [-1280.5, 300.0],
        [f64::NAN, 10.0],
        [10.0, f64::INFINITY],
    ] {
        assert_eq!(desktop.physical(point), None, "{point:?}");
    }
}

#[test]
fn the_work_area_flips_appkit_points_onto_physical_pixels() {
    let desktop = two_side_by_side();
    assert_eq!(
        desktop.work_area([64.0, 0.0, 1664.0, 1080.0]),
        Some(PhysicalRect {
            origin: [128, 74],
            size: [3328, 2160],
        })
    );
}

#[test]
fn a_fractional_work_area_edge_rounds_inwards() {
    let desktop = Desktop::map(&[BUILT_IN]).unwrap();
    assert_eq!(
        desktop.work_area([63.5, 0.25, 1664.0, 1079.5]),
        Some(PhysicalRect {
            origin: [127, 75],
            size: [3328, 2158],
        })
    );
}

#[test]
fn a_work_area_that_is_empty_or_leaves_the_primary_has_none() {
    let desktop = Desktop::map(&[BUILT_IN]).unwrap();
    for visible in [
        [0.0, 0.0, 0.0, 1080.0],
        [0.0, 0.0, 1728.0, 0.4],
        [-1.0, 0.0, 1728.0, 1080.0],
        [-0.25, 0.0, 1728.0, 1080.0],
        [1.0, 0.0, -1_073_741_825.0, 1080.0],
        [0.0, 0.0, 1728.0, -1.0],
        [0.0, 0.0, 1728.25, 1080.0],
        [0.0, -1.0, 1728.0, 1080.0],
        [1.0, 0.0, 1728.0, 1080.0],
        [0.0, 38.0, 1728.0, 1080.0],
        [f64::NAN, 0.0, 1728.0, 1080.0],
    ] {
        assert_eq!(desktop.work_area(visible), None, "{visible:?}");
    }
}

#[test]
fn the_scale_stops_where_the_workers_dpi_would_overflow() {
    let largest = u32::MAX / 96;
    let at = |pixels: u32| {
        Desktop::map(&[screen(
            1,
            [0.0, 0.0],
            [1.0, 1.0],
            [usize::try_from(pixels).unwrap(); 2],
        )])
        .map(|desktop| desktop.primary().scale)
    };
    assert_eq!(largest, 44_739_242);
    assert_eq!(at(largest), Ok(44_739_242));
    assert_eq!(at(largest + 1), Err(UnsupportedLayout));
}

#[test]
fn the_leftmost_pixel_of_the_signed_range_is_a_point() {
    let far = screen(
        2,
        [-1_073_741_824.0, 0.0],
        [1_073_741_824.0, 720.0],
        [2_147_483_648, 1440],
    );
    let desktop = Desktop::map(&[BUILT_IN, far]).unwrap();
    let (display, point) = desktop.physical([-1_073_741_824.0, 10.0]).unwrap();
    assert_eq!((display.id, point), (2, PhysicalPoint([i32::MIN, 20])));
}

/// Another display that takes the first one's place as the pointer is read leaves no answer: the
/// pointer belongs to the first and the point to the other. Mutations: read the arrangement only
/// after the pointer, as before; only before it.
#[test]
fn a_pointer_is_placed_only_on_displays_that_stayed_the_same_around_its_read() {
    let other = Screen { id: 7, ..BUILT_IN };
    let taken = std::cell::Cell::new(false);
    let read = |changes: bool| {
        taken.set(false);
        let arrangement = || Some(if taken.get() { [other] } else { [BUILT_IN] });
        steady(arrangement, || {
            taken.set(changes);
            Some([10.0, 10.0])
        })
    };
    assert_eq!(read(false), Some(([BUILT_IN], [10.0, 10.0])));
    assert_eq!(read(true), None);
}

/// A press whose first or second list missed the path still names the monitor by it, so that a
/// replacement on the same device can't pass afterwards. Mutations: name it by the first list; by
/// the second.
#[test]
fn a_press_names_its_monitor_by_the_path_that_either_list_read() {
    let name = |path: &str| {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        monitor::name(&units(r"\\.\DISPLAY1"), &units(path))
    };
    let [bare, desk, wall] = ["", "desk", "wall"].map(name);
    let at = PhysicalPoint([10, 10]);
    let pointed = |names: [_; 2], at| {
        let mut names = names.into_iter();
        let monitors = || {
            let bounds = PhysicalRect {
                origin: [0, 0],
                size: [1920, 1080],
            };
            let name = names.next()?;
            Some(vec![Monitor { bounds, name }])
        };
        pointed_among(monitors, || Some(at))
    };
    for names in [[bare, desk], [desk, bare], [None, desk], [desk, desk]] {
        let (_, named) = pointed(names, at).expect("one monitor that stayed");
        assert_eq!(named, desk, "{names:?}");
        assert_eq!(monitor::follow(named, wall), Err(Replaced), "{names:?}");
    }
    assert_eq!(pointed([bare, bare], at), Some((at, bare)));
    assert_eq!(pointed([None, None], at), Some((at, None)));
    assert_eq!(pointed([desk, wall], at), None, "another took its place");
    assert_eq!(pointed([desk, desk], PhysicalPoint([-1, 0])), None);
}
