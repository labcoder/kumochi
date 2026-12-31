//! Kumochi: a window handle names one opening (docs/development/shell-nsh.md).
use super::*;

#[test]
fn stale_open_window_ref_cannot_close_a_mounted_successor() {
    use crate::element::desktop::open_window;
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    c.mount_root(&Root::of::<Empty>());
    let _ = c.commit().unwrap();
    let closes = Rc::new(RefCell::new(Vec::new()));
    let open = |title| {
        let closes = closes.clone();
        open_window(
            window()
                .id("doc")
                .title(title)
                .on_open_change(move |change| closes.borrow_mut().push((title, change.reason))),
        )
        .unwrap()
    };
    let old = {
        let _entered = c.components.runtime.enter();
        open("First")
    };
    assert_eq!(opened_title(&mut c).as_deref(), Some("First"));
    {
        let _entered = c.components.runtime.enter();
        old.close();
    }
    assert_eq!(opened_title(&mut c), None);
    let next = {
        let _entered = c.components.runtime.enter();
        open("Second")
    };
    assert_eq!(opened_title(&mut c).as_deref(), Some("Second"));
    let next_node = {
        let _entered = c.components.runtime.enter();
        let node = next.dialog_root().unwrap().node().unwrap();
        old.close();
        node
    };
    let _ = c.commit();
    {
        let _entered = c.components.runtime.enter();
        assert_eq!(next.dialog_root().unwrap().node(), Some(next_node));
        assert_eq!(*closes.borrow(), [("First", WindowCloseCause::Close)]);
        next.close();
    }
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(|item| matches!(
        item,
        MountItem::Remove { id } | MountItem::Delete { id } if *id == next_node
    )));
    assert_eq!(
        *closes.borrow(),
        [
            ("First", WindowCloseCause::Close),
            ("Second", WindowCloseCause::Close)
        ]
    );
}

#[test]
fn cancel_open_window_before_mount_retires_only_that_opening() {
    use std::cell::Cell;

    use crate::element::desktop::open_window;
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    c.mount_root(&Root::of::<Empty>());
    let _ = c.commit().unwrap();
    let cancelled_renders = Rc::new(Cell::new(0));
    let next = {
        let _entered = c.components.runtime.enter();
        let (old, element, next) = batch(|| {
            let renders = cancelled_renders.clone();
            let old = open_window(window().id("doc").content(move || {
                renders.set(renders.get() + 1);
                text("Cancelled")
            }))
            .unwrap();
            let element = old.dialog_root().unwrap();
            assert_eq!(element.node(), None);
            assert!(element.target().is_some());
            old.focus();
            old.on_close_press(|_| {});
            old.close();
            let next = open_window(window().id("doc").title("Second")).unwrap();
            open_window(window().id("doc").title("Not used")).unwrap();
            (old, element, next)
        });
        let failures = c.components.runtime.take_failures();
        assert!(failures.is_empty(), "{failures:?}");
        assert!(element.target().is_none(), "the unmounted ref must retire");
        old.on_close_press(|_| {});
        old.close();
        next
    };
    let commands = c.commit().map(|b| window_commands(&b)).unwrap_or_default();
    assert_eq!(cancelled_renders.get(), 0);
    let [
        (id, DesktopCommand::OpenWindow(open)),
        (focus, DesktopCommand::Request(WindowRequest::Focus)),
    ] = &commands[..]
    else {
        panic!("only the successor opens and receives focus: {commands:?}");
    };
    assert_eq!(id, focus);
    assert_eq!(open.options.attributes.title.as_deref(), Some("Second"));
    let _entered = c.components.runtime.enter();
    assert_eq!(next.dialog_root().unwrap().node(), Some(*id));
}

#[test]
fn close_and_reopen_the_same_id_before_the_next_commit() {
    use crate::element::desktop::open_window;
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    let mut access = crate::access::Access::all();
    access.declared.windows = Some(crate::access::WindowsGrant {
        max: Some(1),
        ..Default::default()
    });
    c.set_access(std::sync::Arc::new(access));
    c.mount_root(&Root::of::<Empty>());
    let _ = c.commit().unwrap();
    let old = {
        let _entered = c.components.runtime.enter();
        open_window(window().id("doc").title("First")).unwrap()
    };
    let commands = window_commands(&c.commit().unwrap());
    let [(old_node, DesktopCommand::OpenWindow(_))] = &commands[..] else {
        panic!("first opening: {commands:?}");
    };
    {
        let _entered = c.components.runtime.enter();
        batch(|| {
            old.close();
            open_window(window().id("doc").title("Second")).unwrap();
        });
    }
    let batch = c.commit().unwrap();
    let commands = window_commands(&batch);
    let [(next_node, DesktopCommand::OpenWindow(open))] = &commands[..] else {
        panic!("replacement opens without focusing the old window: {commands:?}");
    };
    assert_ne!(next_node, old_node);
    assert_eq!(open.options.attributes.title.as_deref(), Some("Second"));
    assert!(batch.items.iter().any(|item| matches!(
        item,
        MountItem::Remove { id } | MountItem::Delete { id } if id == old_node
    )));
}

#[test]
fn stale_current_window_ref_cannot_close_a_reopened_declaration() {
    use std::cell::Cell;

    use crate::element::desktop::WindowRef;

    thread_local! {
        static TOGGLE: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
        static REFS: RefCell<Vec<WindowRef>> = const { RefCell::new(Vec::new()) };
    }

    #[component]
    fn Reopened() -> impl IntoElement {
        let open = signal(true);
        TOGGLE.set(Some(open));
        window()
            .id("doc")
            .open(open)
            .on_open_change(move |change| open.set(change.open))
            .content(|| {
                REFS.with(|refs| refs.borrow_mut().push(current_window()));
                text("doc")
            })
    }

    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    c.mount_root(&Root::of::<Reopened>());
    let _ = c.commit().unwrap();
    let old = REFS.with(|refs| refs.borrow_mut().pop().unwrap());
    {
        let _entered = c.components.runtime.enter();
        old.close();
    }
    let _ = c.commit().unwrap();
    {
        let _entered = c.components.runtime.enter();
        TOGGLE.get().unwrap().set(true);
    }
    let _ = c.commit().unwrap();
    let next = REFS.with(|refs| refs.borrow_mut().pop().unwrap());
    let node = {
        let _entered = c.components.runtime.enter();
        let node = next.dialog_root().unwrap().node().unwrap();
        old.close();
        node
    };
    let _ = c.commit();
    let _entered = c.components.runtime.enter();
    assert_eq!(next.dialog_root().unwrap().node(), Some(node));
}
