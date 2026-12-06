use nsh_core::desktop::{DesktopCommand, Display, DisplayId, OpenWindow};
use nsh_core::element::{Component, Environment, NoEvent, Root, Scope, point};
use nsh_core::geometry::Bounds;
use nsh_core::platform::Os;
use nsh_core::storage::Storage;
use nsh_core::{Command, Core, MountItem, Points};
use nsh_platform_windows::DWriteTextEngine;

use super::*;

struct Remembered<const X: i32>;

impl<const X: i32> Component for Remembered<X> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        if X != 0 {
            Storage::set_item(
                "nsh.window:popout",
                format!(r#"{{"bounds":{{"origin":{{"x":{X},"y":150}},"size":{{"width":805,"height":610}}}}}}"#),
            ).expect("the saved placement");
        }
        view().child(declaration().content(view))
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Points> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

fn opens<const X: i32>() -> OpenWindow {
    let mut core = Core::new(DWriteTextEngine::default(), size(px(1.0), px(1.0)));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Environment::default()
    });
    let mut primary = Display::default();
    primary.id = DisplayId::from_name(b"primary");
    primary.primary = true;
    primary.bounds = rect(0.0, 0.0, 1600.0, 1000.0);
    primary.visible_bounds = rect(0.0, 0.0, 1600.0, 970.0);
    core.set_displays(vec![primary].into());
    core.mount_root(&Root::new::<Remembered<X>>(|| ()));
    core.commit()
        .expect("the window mounted")
        .items
        .into_iter()
        .find_map(|item| {
            if let MountItem::Command {
                command: Command::Desktop(command),
                ..
            } = item
                && let DesktopCommand::OpenWindow(open) = *command
            {
                Some(*open)
            } else {
                None
            }
        })
        .expect("the platform's open-window request")
}

#[test]
fn first_open_centers_on_primary_and_kept_bounds_must_be_reachable() {
    let fresh = opens::<0>();
    assert_eq!(fresh.options.kind, WindowKind::Normal);
    assert_eq!(fresh.options.default_position, Some(WindowPosition::Center));
    assert_eq!(
        fresh.options.display,
        Some(DisplayId::from_name(b"primary"))
    );
    assert_eq!(fresh.options.default_size, Some(size(px(920.0), px(720.0))));
    assert_eq!(
        fresh.options.attributes.min_size,
        Some(Some(size(px(520.0), px(480.0))))
    );
    assert_eq!(fresh.options.attributes.taskbar, Some(true));
    assert_eq!(fresh.placement, None);
    assert_eq!(
        opens::<120>().placement.map(|p| p.bounds),
        Some(rect(120.0, 150.0, 805.0, 610.0))
    );
    assert_eq!(
        opens::<1700>().placement.map(|p| p.bounds),
        Some(rect(397.5, 180.0, 805.0, 610.0))
    );
}
