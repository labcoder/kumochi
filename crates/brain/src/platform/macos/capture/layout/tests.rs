use super::*;

fn screen(id: u32, origin: [f64; 2], points: [f64; 2], scale: usize) -> Screen {
    Screen {
        id,
        origin,
        points,
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "test fixtures are small whole numbers"
        )]
        pixels: points.map(|side| side as usize * scale),
        mirrored: false,
    }
}

fn rect(origin: [i32; 2], size: [u32; 2]) -> PhysicalRect {
    PhysicalRect { origin, size }
}

#[test]
fn one_uniform_scale_maps_points_to_pixels_including_negative_origins() {
    let screens = [
        screen(1, [0.0, 0.0], [1440.0, 900.0], 2),
        screen(2, [-1280.0, -200.0], [1280.0, 800.0], 2),
    ];
    assert_eq!(
        display_at(&screens, PhysicalPoint([-1, -400]), DisplayId::new(2)),
        Ok(Display {
            id: 2,
            origin: [-1280, -200],
            points: [1280, 800],
            bounds: rect([-2560, -400], [2560, 1600]),
            scale: 2,
        })
    );
    assert_eq!(
        display_at(&screens, PhysicalPoint([2879, 1799]), DisplayId::new(1))
            .map(|display| display.id),
        Ok(1)
    );
}

/// A capture of a 1× display beside a 2× one is that display's own pixels at its own DPI.
/// Mutation: take the DPI from the desktop's largest scale.
#[test]
fn a_display_at_another_scale_is_captured_at_its_own_dpi() {
    let screens = [
        screen(1, [0.0, 0.0], [1440.0, 900.0], 2),
        screen(2, [1440.0, 0.0], [1920.0, 1080.0], 1),
    ];
    let one_x = Display {
        id: 2,
        origin: [1440, 0],
        points: [1920, 1080],
        bounds: rect([2880, 0], [1920, 1080]),
        scale: 1,
    };
    assert_eq!(
        display_at(&screens, PhysicalPoint([2880, 0]), DisplayId::new(2)),
        Ok(one_x)
    );
    assert_eq!(
        display_at(&screens, PhysicalPoint([4799, 1079]), DisplayId::new(2)),
        Ok(one_x)
    );
    assert_eq!(
        covering(&screens, 2, one_x.bounds),
        Some((one_x.bounds, 96))
    );
    assert_eq!(
        display_at(&screens, PhysicalPoint([2879, 1079]), DisplayId::new(1))
            .map(|display| display.dpi()),
        Ok(192)
    );
    assert_eq!(
        display_at(&screens, PhysicalPoint([2880, 1080]), None),
        Err(Refusal::Layout),
        "below the 1× display is no display's pixel"
    );
}

/// A display that doesn't map, or is mirrored, refuses a point on it and takes nothing else
/// with it. Mutation: refuse the whole arrangement.
#[test]
fn a_display_that_cannot_be_captured_refuses_only_its_own_points() {
    let main = screen(1, [0.0, 0.0], [1440.0, 900.0], 2);
    let beside = screen(2, [1440.0, 0.0], [1920.0, 1080.0], 1);
    let mut mirrored = beside;
    mirrored.mirrored = true;
    let mut fractional = beside;
    fractional.pixels = [2880, 1620];
    let mut uneven = beside;
    uneven.pixels = [1920, 1081];
    let mut half = beside;
    half.origin = [1440.5, 0.0];
    let copy = screen(2, [1439.0, 0.0], [1280.0, 800.0], 2);
    for (bad, named, refusal) in [
        (mirrored, DisplayId::new(2), Refusal::Mirrored),
        (fractional, None, Refusal::Layout),
        (uneven, None, Refusal::Layout),
        (half, None, Refusal::Layout),
        (copy, None, Refusal::Layout),
    ] {
        let screens = [main, bad];
        assert_eq!(
            display_at(&screens, PhysicalPoint([0, 0]), DisplayId::new(1))
                .map(|display| display.id),
            Ok(1),
            "{bad:?}"
        );
        assert_eq!(
            display_at(&screens, PhysicalPoint([2900, 10]), named),
            Err(refusal),
            "{bad:?}"
        );
        assert_eq!(
            covering(&screens, 2, rect([2880, 0], [1920, 1080])),
            None,
            "{bad:?}"
        );
    }
    let mut alone = main;
    alone.mirrored = true;
    for (screens, named, refusal) in [
        (&[][..], None, Refusal::Layout),
        (&[alone][..], DisplayId::new(1), Refusal::Mirrored),
    ] {
        assert_eq!(
            display_at(screens, PhysicalPoint([0, 0]), named),
            Err(refusal),
            "{screens:?}"
        );
    }
}

#[test]
fn a_point_on_no_display_including_the_far_edge_refuses_layout() {
    let screens = [screen(1, [0.0, 0.0], [1440.0, 900.0], 2)];
    for point in [[2880, 0], [0, 1800], [-1, 0], [0, -1]] {
        assert_eq!(
            display_at(&screens, PhysicalPoint(point), None),
            Err(Refusal::Layout)
        );
    }
}

#[test]
fn the_seal_finds_the_same_display_only_while_the_arrangement_holds() {
    let bounds = rect([0, 0], [2880, 1800]);
    let screens = [screen(1, [0.0, 0.0], [1440.0, 900.0], 2)];
    assert_eq!(covering(&screens, 1, bounds), Some((bounds, 192)));
    let moved = [screen(1, [0.0, 0.0], [1280.0, 800.0], 2)];
    assert_eq!(covering(&moved, 1, bounds), None);
    let mixed = [screens[0], screen(2, [3000.0, 0.0], [1920.0, 1080.0], 1)];
    assert_eq!(covering(&mixed, 1, bounds), Some((bounds, 192)));
    let mut mirrored = screens;
    mirrored[0].mirrored = true;
    assert_eq!(covering(&mirrored, 1, bounds), None);
    let swapped = [
        screen(2, [0.0, 0.0], [1440.0, 900.0], 2),
        screen(1, [1440.0, 0.0], [1440.0, 900.0], 2),
    ];
    assert_eq!(covering(&swapped, 1, bounds), None);
    assert_eq!(covering(&swapped, 2, bounds), Some((bounds, 192)));
}

/// A release names the display it means. Another one there, one with no name, and one that has
/// left all refuse. Mutations: compare no name; take a release with none.
#[test]
fn only_the_display_the_shell_named_is_captured() {
    let screens = [
        screen(1, [0.0, 0.0], [1440.0, 900.0], 2),
        screen(2, [1440.0, 0.0], [1920.0, 1080.0], 1),
    ];
    let (on_two, beside) = (PhysicalPoint([2900, 10]), PhysicalPoint([4800, 0]));
    assert_eq!(
        display_at(&screens, on_two, DisplayId::new(2)).map(|display| display.id),
        Ok(2)
    );
    for (point, named) in [
        (on_two, DisplayId::new(1)),
        (on_two, DisplayId::new(2 + (1 << 32))),
        (on_two, None),
        (beside, DisplayId::new(2)),
    ] {
        assert_eq!(
            display_at(&screens, point, named),
            Err(Refusal::DisplayChanged),
            "{point:?}"
        );
    }
}
