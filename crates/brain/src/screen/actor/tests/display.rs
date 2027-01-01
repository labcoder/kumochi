use std::num::NonZeroU8;

use kumochi_protocol::geometry::{
    DisplayRef, PointerPath, VisiblePath, VisiblePoint, VisibleTrail,
};

use super::*;

fn display(id: u64, point: PhysicalPoint, ink: Vec<PhysicalPoint>) -> Request {
    Request::Display {
        key: key(id),
        ticket: TicketWire::new(CaptureId(id), id, [91; 16], 30_000, FAR),
        point,
        display: NAMED,
        excluded: 5,
        ink: PointerPath(ink),
    }
}

fn visible_display(id: u64, end: i32) -> Request {
    let path = VisiblePath::try_from(
        [-4, end]
            .map(|x| VisiblePoint {
                point: PhysicalPoint([x, 1]),
                alpha: NonZeroU8::new(128).unwrap(),
            })
            .to_vec(),
    )
    .unwrap();
    Request::DisplayVisible {
        key: key(id),
        ticket: TicketWire::new(CaptureId(id), id, [91; 16], 30_000, FAR),
        point: PhysicalPoint([-3, 1]),
        display: NAMED,
        excluded: 5,
        ink: VisibleTrail {
            display: DisplayRef(DISPLAY),
            path,
        },
    }
}

#[test]
fn visible_display_uses_the_same_wire_tag_in_debug_as_in_release() {
    assert_eq!(
        postcard::to_allocvec(&visible_display(1, -1)).unwrap()[0],
        6
    );
}

#[test]
fn the_worker_refuses_out_of_display_ink_and_seals_valid_ink_at_its_original_opacity() {
    let rig = Rig::start(None, None, None);
    rig.send(1, &visible_display(1, 0));
    assert_eq!(
        rig.reply(),
        (1, Reply::Refused(Refusal::Invalid)),
        "a sample outside the named display must be refused before capture"
    );
    rig.send(2, &visible_display(1, -1));
    assert_eq!(rig.reply(), (2, Reply::Refused(Refusal::Reused)));

    rig.send(3, &visible_display(3, -1));
    rig.acquired(3);
    rig.send(4, &Request::Seal(key(3), MarkDetail::Pack));
    let (id, reply) = rig.reply();
    let Reply::Sealed(sealed, context) = reply else {
        panic!("not sealed: {reply:?}")
    };
    assert_eq!((id, sealed), (4, key(3)));
    let jpeg = image::load_from_memory_with_format(context.jpeg(), image::ImageFormat::Jpeg)
        .unwrap()
        .to_rgb8();
    let pixel = jpeg.get_pixel(1, 1).0;
    assert!(
        pixel
            .into_iter()
            .zip([173, 55, 119])
            .all(|(actual, expected)| actual.abs_diff(expected) < 12),
        "half-opacity pink over gray, allowing for JPEG: {pixel:?}"
    );
    rig.scrubbed();
    rig.finish();
}

/// The worker hands the capturer the display each kind of release named.
/// Mutation: pass none from the actor or the capture thread.
#[test]
fn a_release_s_display_reaches_the_capturer() {
    let rig = Rig::start(None, None, None);
    let mut opaque = display(1, PhysicalPoint([1, 1]), Vec::new());
    let mut visible = visible_display(2, -1);
    for request in [&mut opaque, &mut visible] {
        let (Request::Display { display, .. } | Request::DisplayVisible { display, .. }) = request
        else {
            unreachable!("a display capture");
        };
        *display = GONE;
    }
    for (id, request) in [(1, opaque), (2, visible)] {
        rig.send(id, &request);
        assert_eq!(rig.reply(), (id, Reply::Refused(Refusal::DisplayChanged)));
    }
    rig.finish();
}

/// A release the shell couldn't name a display for could mean any that has the point by now, so it
/// takes no screenshot on either system. Mutation: capture whatever is under the point.
#[test]
fn a_release_that_names_no_display_is_refused_before_capture() {
    let rig = Rig::start(None, None, None);
    let mut opaque = display(1, PhysicalPoint([1, 1]), Vec::new());
    let mut visible = visible_display(2, -1);
    for request in [&mut opaque, &mut visible] {
        let (Request::Display { display, .. } | Request::DisplayVisible { display, .. }) = request
        else {
            unreachable!("a display capture");
        };
        *display = None;
    }
    for (id, request) in [(1, opaque), (2, visible)] {
        rig.send(id, &request);
        assert_eq!(rig.reply(), (id, Reply::Refused(Refusal::DisplayChanged)));
    }
    assert!(rig.sampled.try_recv().is_err(), "nothing was captured");
    rig.finish();
}

#[test]
fn a_display_frame_commits_with_its_monitors_bounds() {
    let rig = Rig::start(None, None, None);
    rig.send(
        1,
        &display(1, PhysicalPoint([1, 1]), vec![PhysicalPoint([2, 2]); 2]),
    );
    let (request, reply) = rig.reply();
    let Reply::Acquired(actual, meta) = reply else {
        panic!("not acquired: {reply:?}")
    };
    assert_eq!(
        (request, actual, meta.capture, meta.display, meta.dpi),
        (1, key(1), CaptureId(1), DISPLAY, 120)
    );
    assert_eq!(rig.reply(), (1, Reply::Complete(key(1))));
    rig.finish();
}

#[test]
fn a_plain_seal_keeps_the_same_jpeg_without_packing_detail() {
    let picture = |seal| {
        let rig = Rig::start(None, None, None);
        rig.send(1, &display(1, PhysicalPoint([1, 1]), Vec::new()));
        assert!(matches!(rig.reply(), (1, Reply::Acquired(..))));
        assert_eq!(rig.reply(), (1, Reply::Complete(key(1))));
        rig.send(2, &seal);
        let (2, Reply::Sealed(_, context)) = rig.reply() else {
            panic!("expected a sealed picture")
        };
        rig.scrubbed();
        rig.finish();
        context.into_jpeg()
    };
    let plain = picture(Request::Seal(key(1), MarkDetail::Skip));
    let named = picture(Request::Seal(key(1), MarkDetail::Pack));
    assert!(plain.detail().is_none() && named.detail().is_some());
    assert_eq!(plain.capture(), named.capture());
}

#[test]
fn a_sealed_display_paints_the_path_its_request_carried() {
    let rig = Rig::start(None, None, None);
    // The fake's 4×3 frame is its monitor at one image pixel per physical pixel, from x = -4.
    let corner = PhysicalPoint([-4, 0]);
    rig.send(1, &display(1, PhysicalPoint([1, 1]), vec![corner, corner]));
    assert!(matches!(rig.reply(), (1, Reply::Acquired(..))));
    assert_eq!(rig.reply(), (1, Reply::Complete(key(1))));
    rig.send(2, &Request::Seal(key(1), MarkDetail::Pack));
    let (id, reply) = rig.reply();
    let Reply::Sealed(sealed, context) = reply else {
        panic!("not sealed: {reply:?}")
    };
    assert_eq!((id, sealed), (2, key(1)));
    assert_eq!(
        context.ink(),
        Some(crate::screen::ink::InkBounds {
            left: 0,
            top: 0,
            right: 3,
            bottom: 3,
            focus: [0, 0],
        })
    );
    rig.scrubbed();
    rig.finish();
}

#[test]
fn a_display_that_changed_refuses_and_scrubs_its_frame() {
    let rig = Rig::start(None, None, None);
    rig.send(1, &display(1, PhysicalPoint([-1, 1]), Vec::new()));
    assert_eq!(rig.reply(), (1, Reply::Refused(Refusal::DisplayChanged)));
    rig.scrubbed();
    rig.finish();
}

#[test]
fn a_display_ticket_is_spent_once_and_an_older_one_is_stale() {
    let rig = Rig::start(None, None, None);
    rig.send(1, &display(2, PhysicalPoint([1, 1]), Vec::new()));
    assert!(matches!(rig.reply(), (1, Reply::Acquired(..))));
    assert_eq!(rig.reply(), (1, Reply::Complete(key(2))));
    rig.send(2, &display(2, PhysicalPoint([1, 1]), Vec::new()));
    assert_eq!(rig.reply(), (2, Reply::Refused(Refusal::Reused)));
    rig.send(3, &display(1, PhysicalPoint([1, 1]), Vec::new()));
    assert_eq!(rig.reply(), (3, Reply::Refused(Refusal::Stale)));
    rig.finish();
}

#[test]
fn a_path_over_the_limit_is_refused_and_still_spends_its_ticket() {
    let rig = Rig::start(None, None, None);
    let over = vec![PhysicalPoint([1, 1]); kumochi_protocol::geometry::MAX_PATH_POINTS + 1];
    rig.send(1, &display(1, PhysicalPoint([1, 1]), over));
    assert_eq!(rig.reply(), (1, Reply::Refused(Refusal::Invalid)));
    rig.send(2, &display(1, PhysicalPoint([1, 1]), Vec::new()));
    assert_eq!(rig.reply(), (2, Reply::Refused(Refusal::Reused)));
    let full = vec![PhysicalPoint([1, 1]); kumochi_protocol::geometry::MAX_PATH_POINTS];
    rig.send(3, &display(3, PhysicalPoint([1, 1]), full));
    assert!(matches!(rig.reply(), (3, Reply::Acquired(..))));
    assert_eq!(rig.reply(), (3, Reply::Complete(key(3))));
    rig.finish();
}
