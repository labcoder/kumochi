//! Kumochi: file choices owned by the window that asked (docs/development/shell-nsh.md).
use super::*;

#[test]
fn file_request_wrap_keeps_the_first_live_answer() {
    let mut c = core();
    c.set_environment(crate::element::Environment {
        file_requests: true,
        ..Default::default()
    });
    let first = {
        let _entered = c.components.runtime.enter();
        crate::file_dialog::FileDialog::new().open_files()
    };
    c.apply_actions();
    c.components.next_file_request = u32::MAX;
    let _entered = c.components.runtime.enter();
    let others = [(); 3].map(|_| crate::file_dialog::FileDialog::new().open_files());
    c.apply_actions();
    let ids: Vec<_> = file_requests(c.commit().unwrap().items)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids.len(), 4);
    for (index, id) in ids.into_iter().enumerate() {
        c.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(id, vec![note_path(&index.to_string())]),
        );
    }
    for (index, mut answer) in std::iter::once(first).chain(others).enumerate() {
        assert_eq!(
            poll_once(&mut answer),
            std::task::Poll::Ready(Ok(vec![note_path(&index.to_string())]))
        );
    }
}

fn poll_once<F: std::future::Future + Unpin>(future: &mut F) -> std::task::Poll<F::Output> {
    std::pin::Pin::new(future)
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

mod owned_pick {
    use super::*;
    use crate::{
        element::{
            OwnedPaths, Root,
            desktop::{WindowRef, current_window, main_window, window},
            pick_paths_for,
        },
        file_dialog::{
            FileDialog, FileFilter, FileRequest, OpenDialogKind, PickBackend, PickTicket,
        },
    };
    use std::{
        sync::{Arc, mpsc},
        task::Poll,
    };

    thread_local! {
        static WINDOW: Cell<Option<WindowRef>> = const { Cell::new(None) };
    }

    #[component]
    fn PickerWindow() -> impl IntoElement {
        view().child(window().id("picker").content(|| {
            WINDOW.set(Some(current_window()));
            text("Picker")
        }))
    }

    fn mounted() -> (Core<FakeEngine>, WindowRef) {
        let mut c = core();
        c.set_environment(crate::element::Environment {
            os: crate::platform::Os::MacOs,
            file_requests: true,
            ..Default::default()
        });
        c.mount_root(&Root::of::<PickerWindow>());
        c.commit().unwrap();
        (c, WINDOW.take().unwrap())
    }

    fn enable(c: &mut Core<FakeEngine>) -> (PickBackend, mpsc::Receiver<EventPayload>) {
        let (tx, rx) = mpsc::channel();
        let backend: PickBackend = Arc::new(move |event| drop(tx.send(event)));
        c.set_pick_backend(backend.clone());
        (backend, rx)
    }

    fn ask(c: &mut Core<FakeEngine>, window: &WindowRef) -> (OwnedPaths, u32, PickTicket) {
        let _entered = c.components.runtime.enter();
        let pick = pick_paths_for(window, FileDialog::new(), false);
        c.apply_actions();
        let mut items = file_requests(c.commit().unwrap().items);
        assert_eq!(items.len(), 1);
        let (id, FileRequest::OwnedOpen(ticket)) = items.pop().unwrap() else {
            panic!()
        };
        assert_eq!(ticket.control(), pick.control());
        assert_eq!(Some(ticket.owner()), window.dialog_root().unwrap().node());
        (pick, id, ticket)
    }

    fn deliver(c: &mut Core<FakeEngine>, rx: &mpsc::Receiver<EventPayload>, id: u32) {
        let event = rx.try_recv().unwrap();
        assert_eq!(event, EventPayload::file_answer(id, Vec::new()));
        assert!(c.component_event(ROOT_ID, EventKind::FileRequest, &event));
        assert!(!c.components.file_requests.contains_key(&id));
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn refuses_without_a_backend_or_the_original_mounted_window() {
        let (mut c, window) = mounted();
        let _entered = c.components.runtime.enter();
        let mut unsupported = pick_paths_for(&window, FileDialog::new(), false);
        c.apply_actions();
        assert_eq!(
            poll_once(&mut unsupported),
            Poll::Ready(Err("owned file selection is unavailable".into()))
        );
        assert!(unsupported.control().retired());
        let (_backend, _rx) = enable(&mut c);
        let (_other, foreign) = mounted();
        let refuse = |invalid: WindowRef| {
            let mut choice = pick_paths_for(&invalid, FileDialog::new(), false);
            assert_eq!(
                poll_once(&mut choice),
                Poll::Ready(Err("file selection needs a mounted window".into()))
            );
            assert!(choice.control().retired());
        };
        refuse(main_window());
        refuse(foreign);
        window.close();
        assert!(file_requests(c.commit().map(|b| b.items).unwrap_or_default()).is_empty());
        refuse(window);
        c.apply_actions();
        assert!(file_requests(c.commit().map(|b| b.items).unwrap_or_default()).is_empty());
    }

    #[test]
    fn dropped_unpolled_pick_cannot_reach_the_platform() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        {
            let _entered = c.components.runtime.enter();
            drop(pick_paths_for(&window, FileDialog::new(), false));
        }
        c.apply_actions();
        assert!(file_requests(c.commit().map(|b| b.items).unwrap_or_default()).is_empty());
        let (pick, id, ticket) = ask(&mut c, &window);
        let held = ticket.clone();
        drop(ticket);
        assert!(!held.control().retired());
        drop(pick);
        assert!(held.control().revoked() && held.control().retired());
        assert!(held.start(&backend, || panic!()).is_none());
        drop(held);
        deliver(&mut c, &rx, id);
    }

    /// Mutations: pass the caller's dialog on as it is; hand over the first file alone.
    #[test]
    fn a_ticket_carries_its_title_types_and_count_and_asks_only_for_files() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let images = FileFilter::new("Images", ["png", "jpg"]);
        let asked = FileDialog::new()
            .title("Choose an image")
            .filter(images.clone());
        let _entered = c.components.runtime.enter();
        let mut pick = pick_paths_for(&window, asked, true);
        c.apply_actions();
        let (id, request) = file_requests(c.commit().unwrap().items).pop().unwrap();
        let FileRequest::OwnedOpen(ticket) = request else {
            panic!()
        };
        let dialog = ticket.dialog();
        assert_eq!(dialog.kind, OpenDialogKind::Files);
        assert!(dialog.multiple);
        assert_eq!(dialog.title.as_deref(), Some("Choose an image"));
        assert_eq!(dialog.filters, [images]);
        let chosen = vec![note_path("one.png"), note_path("two.png")];
        (ticket.start(&backend, || panic!()).unwrap()).finish(Ok(Some(chosen.clone())));
        deliver(&mut c, &rx, id);
        assert_eq!(poll_once(&mut pick), Poll::Ready(Ok(Some(chosen))));
    }

    #[test]
    fn lost_batch_fails_but_lost_running_work_never_certifies_cleanup() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (mut pick, id, ticket) = ask(&mut c, &window);
        drop(ticket);
        deliver(&mut c, &rx, id);
        assert_eq!(
            poll_once(&mut pick),
            Poll::Ready(Err("file request was not started".into()))
        );
        assert!(pick.control().retired());
        let (mut pick, id, ticket) = ask(&mut c, &window);
        let (tx, closed) = mpsc::channel();
        drop(
            ticket
                .start(&backend, move || tx.send(()).unwrap())
                .unwrap(),
        );
        closed.try_recv().unwrap();
        drop(ticket);
        deliver(&mut c, &rx, id);
        assert_eq!(
            poll_once(&mut pick),
            Poll::Ready(Err("file request lost its completion".into()))
        );
        assert!(pick.control().revoked() && !pick.control().retired());
    }

    #[test]
    fn only_dismissal_is_an_empty_success() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        for (reply, expected) in [
            (Ok(None), Ok(None)),
            (
                Err("setup failed".into()),
                Err("file selection failed".into()),
            ),
            (
                Ok(Some(vec![note_path("chosen.md"), "relative".into()])),
                Err("invalid file selection".into()),
            ),
            (
                Ok(Some(Vec::new())),
                Err("invalid file selection".into()),
            ),
        ] {
            let (mut pick, id, ticket) = ask(&mut c, &window);
            ticket.start(&backend, || panic!()).unwrap().finish(reply);
            deliver(&mut c, &rx, id);
            assert_eq!(poll_once(&mut pick), Poll::Ready(expected));
        }
    }

    #[test]
    fn revoke_discards_success_on_either_side_of_the_wake() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        for before in [true, false] {
            let (mut pick, id, ticket) = ask(&mut c, &window);
            let control = pick.control();
            let running = ticket.start(&backend, || panic!()).unwrap();
            assert!(ticket.clone().start(&backend, || panic!()).is_none());
            running.finish(Ok(Some(vec![note_path("secret.md")])));
            assert!(control.retired());
            let mut shown = format!("{ticket:?} {control:?}");
            assert!(!shown.contains("secret.md"));
            shown.retain(|c| !c.is_ascii_whitespace());
            assert!(!shown.contains("115,101,99,114,101,116"));
            if before {
                control.cancel();
            }
            deliver(&mut c, &rx, id);
            if !before {
                control.cancel();
            }
            assert_eq!(poll_once(&mut pick), Poll::Ready(Ok(None)));
            assert!(rx.try_iter().next().is_none());
        }
    }

    #[test]
    fn cancel_the_task_not_the_handle_and_isolate_reused_ids() {
        let (mut a, window_a) = mounted();
        let (origin_a, rx_a) = enable(&mut a);
        let (pick, id, old) = ask(&mut a, &window_a);
        let control = pick.control();
        let (tx, closed) = mpsc::channel();
        let running = old.start(&origin_a, move || tx.send(()).unwrap()).unwrap();
        let task = {
            let _entered = a.components.runtime.enter();
            spawn(pick)
        };
        a.run_component_tasks();
        task.cancel();
        closed.try_recv().unwrap();
        assert!(control.revoked() && !control.retired());
        drop(a);

        let (mut b, window_b) = mounted();
        let (origin_b, rx_b) = enable(&mut b);
        let (choice, again, new) = ask(&mut b, &window_b);
        assert_eq!(again, id);
        assert_eq!(new.owner(), old.owner());
        assert_ne!(old, new);
        assert!(new.start(&origin_a, || {}).is_none());
        let second = new.start(&origin_b, || panic!()).unwrap();
        let (tx, selected) = mpsc::channel();
        {
            let _entered = b.components.runtime.enter();
            drop(spawn(async move { tx.send(choice.await).unwrap() }));
        }
        b.run_component_tasks();
        running.finish(Ok(Some(vec![note_path("late.md")])));
        control.cancel();
        assert!(control.retired());
        assert_eq!(
            rx_a.try_recv().unwrap(),
            EventPayload::file_answer(id, Vec::new())
        );
        assert!(rx_b.try_iter().next().is_none());
        for paths in [Vec::new(), vec![note_path("forged.md")]] {
            b.component_event(
                ROOT_ID,
                EventKind::FileRequest,
                &EventPayload::file_answer(id, paths),
            );
        }
        b.run_component_tasks();
        assert_eq!(selected.try_recv(), Err(mpsc::TryRecvError::Empty));
        assert!(!new.control().revoked());
        second.finish(Ok(Some(vec![note_path("chosen.md")])));
        deliver(&mut b, &rx_b, again);
        b.run_component_tasks();
        assert_eq!(
            selected.try_recv().unwrap(),
            Ok(Some(vec![note_path("chosen.md")]))
        );
        assert!(!new.control().revoked());
    }

    #[test]
    fn revoke_while_running_does_not_retire_or_authorize_late_success() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (mut pick, id, ticket) = ask(&mut c, &window);
        let control = pick.control();
        let other = control.clone();
        let running = ticket
            .start(&backend, move || {
                assert!(other.revoked());
                other.cancel();
            })
            .unwrap();
        std::thread::spawn(move || control.cancel()).join().unwrap();
        assert!(!ticket.control().retired());
        assert_eq!(poll_once(&mut pick), Poll::Pending);
        running.finish(Ok(Some(vec![note_path("late.md")])));
        deliver(&mut c, &rx, id);
        assert!(ticket.control().retired());
        assert_eq!(poll_once(&mut pick), Poll::Ready(Ok(None)));
    }

    /// What a platform reads just before it shows a dialog it has already started.
    #[test]
    fn a_window_that_closes_after_the_start_revokes_its_choice() {
        let (mut c, window) = mounted();
        let (backend, _rx) = enable(&mut c);
        let (_pick, _, ticket) = ask(&mut c, &window);
        let _running = ticket.start(&backend, || {}).unwrap();
        assert!(!ticket.control().revoked());
        c.detach_id(ticket.owner());
        c.commit();
        assert!(ticket.control().revoked());
    }

    #[test]
    fn a_first_ask_under_a_retained_detached_host_is_refused() {
        let (mut c, window) = mounted();
        let (_backend, _rx) = enable(&mut c);
        let _entered = c.components.runtime.enter();
        let key = c
            .key(window.dialog_root().unwrap().node().unwrap())
            .unwrap();
        let host = c.nodes[key as usize].parent;
        c.detach_id(c.nodes[host as usize].id);
        c.commit();
        assert!(!c.in_tree(key));
        let mut pick = pick_paths_for(&window, FileDialog::new(), false);
        c.apply_actions();
        assert_eq!(
            poll_once(&mut pick),
            Poll::Ready(Err("owned file selection is unavailable".into()))
        );
        assert!(file_requests(c.commit().map(|b| b.items).unwrap_or_default()).is_empty());
    }

    #[test]
    fn a_retained_ancestor_cannot_keep_or_admit_a_pick() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (mut held, id, ticket) = ask(&mut c, &window);
        let key = c.key(ticket.owner()).unwrap();
        let host = c.nodes[key as usize].parent;
        assert_ne!(host, c.root);
        c.detach_id(c.nodes[host as usize].id);
        c.commit();
        assert!(!c.in_tree(key));
        assert!(ticket.start(&backend, || {}).is_none());
        deliver(&mut c, &rx, id);
        assert_eq!(poll_once(&mut held), Poll::Ready(Ok(None)));
        let _entered = c.components.runtime.enter();
        let mut fresh = pick_paths_for(&window, FileDialog::new(), false);
        c.apply_actions();
        assert_eq!(
            poll_once(&mut fresh),
            Poll::Ready(Err("file selection needs a mounted window".into()))
        );
        assert!(fresh.control().retired());
        assert!(file_requests(c.commit().map(|b| b.items).unwrap_or_default()).is_empty());
    }

    #[test]
    fn shutdown_requests_close_before_freeing_the_graph() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (pick, id, ticket) = ask(&mut c, &window);
        let (tx, close) = mpsc::channel();
        let running = ticket
            .start(&backend, move || {
                tx.send(crate::element::engine_id()).unwrap()
            })
            .unwrap();
        drop(c);
        assert_eq!(close.try_recv(), Ok(None));
        assert!(pick.control().revoked() && !pick.control().retired());
        running.finish(Ok(None));
        assert!(pick.control().retired());
        assert_eq!(
            rx.try_recv().unwrap(),
            EventPayload::file_answer(id, Vec::new())
        );
    }

    #[test]
    fn a_waker_can_take_the_choice_synchronously() {
        thread_local! {
            static WAITING: Cell<Option<OwnedPaths>> = const { Cell::new(None) };
        }
        struct Repoll;
        impl std::task::Wake for Repoll {
            fn wake(self: Arc<Self>) {
                let mut choice = WAITING.take().unwrap();
                assert_eq!(
                    poll_once(&mut choice),
                    Poll::Ready(Ok(Some(vec![note_path("chosen.md")])))
                );
            }
        }
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (mut pick, id, ticket) = ask(&mut c, &window);
        let waker = std::task::Waker::from(Arc::new(Repoll));
        let mut cx = std::task::Context::from_waker(&waker);
        assert_eq!(
            std::future::Future::poll(std::pin::Pin::new(&mut pick), &mut cx),
            Poll::Pending
        );
        WAITING.set(Some(pick));
        ticket
            .start(&backend, || {})
            .unwrap()
            .finish(Ok(Some(vec![note_path("chosen.md")])));
        deliver(&mut c, &rx, id);
        assert!(WAITING.take().is_none());
    }

    #[test]
    fn backend_failure_text_never_reaches_the_waiter() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        for cancel in [Some(true), Some(false), None] {
            let (mut pick, id, ticket) = ask(&mut c, &window);
            ticket
                .start(&backend, || {})
                .unwrap()
                .finish(Err("/notes/synthetic-private.md".into()));
            if cancel == Some(true) {
                pick.control().cancel();
            }
            deliver(&mut c, &rx, id);
            if cancel == Some(false) {
                pick.control().cancel();
            }
            assert_eq!(
                poll_once(&mut pick),
                Poll::Ready(Err("file selection failed".into()))
            );
        }
    }

    #[test]
    fn a_retained_window_loses_its_unclaimed_choice_on_detach() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (mut first, id, ticket) = ask(&mut c, &window);
        ticket
            .start(&backend, || panic!())
            .unwrap()
            .finish(Ok(Some(vec![note_path("first.md")])));
        deliver(&mut c, &rx, id);
        assert_eq!(
            poll_once(&mut first),
            Poll::Ready(Ok(Some(vec![note_path("first.md")])))
        );
        let (mut second, id, ticket) = ask(&mut c, &window);
        ticket
            .start(&backend, || panic!())
            .unwrap()
            .finish(Ok(Some(vec![note_path("stale.md")])));
        deliver(&mut c, &rx, id);
        c.detach_id(ticket.owner());
        c.commit();
        assert!(c.key(ticket.owner()).is_ok());
        assert!(!c.windows.contains_key(&ticket.owner()));
        assert!(!first.control().revoked());
        assert_eq!(poll_once(&mut second), Poll::Ready(Ok(None)));
        assert!(second.control().revoked());
    }

    #[test]
    fn dropped_waiters_do_not_accumulate_window_observers() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let count = |c: &Core<FakeEngine>| {
            let _entered = c.components.runtime.enter();
            window.pick_observers()
        };
        let before = count(&c);
        for _ in 0..16 {
            let (pick, id, ticket) = ask(&mut c, &window);
            drop(pick);
            assert!(ticket.start(&backend, || {}).is_none());
            deliver(&mut c, &rx, id);
        }
        assert_eq!(count(&c), before);
    }

    #[test]
    fn an_earlier_graph_slot_can_drop_the_waiter_during_teardown() {
        let mut c = core();
        c.set_environment(crate::element::Environment {
            os: crate::platform::Os::MacOs,
            file_requests: true,
            ..Default::default()
        });
        let waiter = {
            let _entered = c.components.runtime.enter();
            crate::element::stored(None::<OwnedPaths>)
        };
        c.mount_root(&Root::of::<PickerWindow>());
        c.commit().unwrap();
        let control = {
            let _entered = c.components.runtime.enter();
            let pick = pick_paths_for(&WINDOW.take().unwrap(), FileDialog::new(), false);
            let control = pick.control();
            waiter.replace(Some(pick));
            control
        };
        assert!(!control.revoked());
        drop(c);
        assert!(control.revoked() && control.retired());
    }

    #[test]
    fn failed_submission_retires_and_wakes_the_waiter_once() {
        let (mut c, window) = mounted();
        let (_backend, rx) = enable(&mut c);
        let mut pick = {
            let _entered = c.components.runtime.enter();
            pick_paths_for(&window, FileDialog::new(), false)
        };
        let id = c.components.next_file_request;
        let root = c.slots.remove(ROOT_ID as usize).unwrap();
        c.apply_actions();
        c.slots.insert(ROOT_ID as usize, root);
        assert!(pick.control().retired());
        deliver(&mut c, &rx, id);
        assert_eq!(
            poll_once(&mut pick),
            Poll::Ready(Err("file request was not started".into()))
        );
        assert!(file_requests(c.commit().map(|b| b.items).unwrap_or_default()).is_empty());
    }

    #[test]
    fn a_window_disposed_after_the_wake_reclaims_the_choice() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (mut pick, id, ticket) = ask(&mut c, &window);
        ticket
            .start(&backend, || panic!())
            .unwrap()
            .finish(Ok(Some(vec![note_path("stale.md")])));
        deliver(&mut c, &rx, id);
        {
            let _entered = c.components.runtime.enter();
            window.close();
        }
        c.commit();
        assert_eq!(poll_once(&mut pick), Poll::Ready(Ok(None)));
    }

    #[test]
    fn disposal_revokes_held_commands_even_with_a_live_waiter() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (mut pick, id, ticket) = ask(&mut c, &window);
        {
            let _entered = c.components.runtime.enter();
            window.close();
        }
        c.commit();
        assert!(ticket.start(&backend, || panic!()).is_none());
        deliver(&mut c, &rx, id);
        assert_eq!(poll_once(&mut pick), Poll::Ready(Ok(None)));
        let (mut c, window) = mounted();
        let (backend, _rx) = enable(&mut c);
        let (pick, _, ticket) = ask(&mut c, &window);
        drop(c);
        assert!(pick.control().revoked() && pick.control().retired());
        assert!(ticket.start(&backend, || panic!()).is_none());
    }

    type Picked = Poll<Result<Option<Vec<std::path::PathBuf>>, String>>;

    thread_local! {
        static HELD: std::cell::RefCell<Option<OwnedPaths>> = const { std::cell::RefCell::new(None) };
        static SEEN: std::cell::RefCell<Option<Picked>> = const { std::cell::RefCell::new(None) };
    }

    #[component]
    fn PollingPickerWindow() -> impl IntoElement {
        view().child(window().id("picker").content(|| {
            WINDOW.set(Some(current_window()));
            crate::element::cleanup(|| {
                if let Some(mut pick) = HELD.take() {
                    SEEN.set(Some(poll_once(&mut pick)));
                }
            });
            text("Picker")
        }))
    }

    #[test]
    fn a_disposing_window_yields_no_choice_to_its_own_cleanup() {
        let mut c = core();
        c.set_environment(crate::element::Environment {
            os: crate::platform::Os::MacOs,
            file_requests: true,
            ..Default::default()
        });
        c.mount_root(&Root::of::<PollingPickerWindow>());
        c.commit().unwrap();
        let window = WINDOW.take().unwrap();
        let (backend, rx) = enable(&mut c);
        let (pick, id, ticket) = ask(&mut c, &window);
        let control = pick.control();
        ticket
            .start(&backend, || panic!())
            .unwrap()
            .finish(Ok(Some(vec![note_path("secret.md")])));
        deliver(&mut c, &rx, id);
        HELD.set(Some(pick));
        {
            let _entered = c.components.runtime.enter();
            window.close();
        }
        c.commit();
        assert_eq!(SEEN.take(), Some(Poll::Ready(Ok(None))));
        assert!(control.revoked() && control.retired());
    }

    thread_local! {
        static SHOWN: Cell<Option<crate::element::Signal<bool>>> = const { Cell::new(None) };
        static SIBLING_FIRST: Cell<bool> = const { Cell::new(false) };
    }

    #[component]
    fn PollingSibling() -> impl IntoElement {
        crate::element::cleanup(|| {
            if let Some(mut pick) = HELD.take() {
                SEEN.set(Some(poll_once(&mut pick)));
            }
        });
        text("Sibling")
    }

    #[component]
    fn NestedPickerWindow() -> impl IntoElement {
        let shown = signal(true);
        SHOWN.set(Some(shown));
        view().child(when(shown, || {
            let picker = window().id("picker").content(|| {
                WINDOW.set(Some(current_window()));
                text("Picker")
            });
            if SIBLING_FIRST.get() {
                view().child(polling_sibling()).child(picker)
            } else {
                view().child(picker).child(polling_sibling())
            }
        }))
    }

    #[test]
    fn a_disposing_ancestor_yields_no_choice_to_a_sibling_cleanup() {
        for first in [false, true] {
            SIBLING_FIRST.set(first);
            let mut c = core();
            c.set_environment(crate::element::Environment {
                os: crate::platform::Os::MacOs,
                file_requests: true,
                ..Default::default()
            });
            c.mount_root(&Root::of::<NestedPickerWindow>());
            c.commit().unwrap();
            let window = WINDOW.take().unwrap();
            let (backend, rx) = enable(&mut c);
            let (pick, id, ticket) = ask(&mut c, &window);
            let control = pick.control();
            ticket
                .start(&backend, || panic!())
                .unwrap()
                .finish(Ok(Some(vec![note_path("secret.md")])));
            deliver(&mut c, &rx, id);
            HELD.set(Some(pick));
            {
                let _entered = c.components.runtime.enter();
                SHOWN.take().unwrap().set(false);
            }
            c.commit();
            assert_eq!(
                SEEN.take(),
                Some(Poll::Ready(Ok(None))),
                "sibling first: {first}"
            );
            assert!(control.revoked() && control.retired());
        }
    }

    #[test]
    fn a_panicking_close_still_wakes_a_queued_sibling() {
        let (mut c, window) = mounted();
        let (backend, rx) = enable(&mut c);
        let (_a, _, a) = ask(&mut c, &window);
        let (mut b, b_id, _b_ticket) = ask(&mut c, &window);
        let _running = a.start(&backend, || panic!("close failed")).unwrap();
        {
            let _entered = c.components.runtime.enter();
            window.close();
        }
        c.commit();
        deliver(&mut c, &rx, b_id);
        assert_eq!(poll_once(&mut b), Poll::Ready(Ok(None)));
    }

    #[test]
    fn a_close_callback_cannot_start_a_sibling_pick() {
        let (mut c, window) = mounted();
        let (backend, _rx) = enable(&mut c);
        let (_a, _, a) = ask(&mut c, &window);
        let (_b, _, b) = ask(&mut c, &window);
        let (tx, started) = mpsc::channel();
        let sibling = backend.clone();
        let _running = a
            .start(&backend, move || {
                tx.send(b.start(&sibling, || ()).is_some()).unwrap();
            })
            .unwrap();
        {
            let _entered = c.components.runtime.enter();
            window.close();
        }
        c.commit();
        assert_eq!(started.try_iter().collect::<Vec<_>>(), [false]);
    }

    #[test]
    fn an_unwinding_notifier_leaves_no_startable_request() {
        let (mut c, window) = mounted();
        let (_backend, _rx) = enable(&mut c);
        let count = |c: &Core<FakeEngine>| {
            let _entered = c.components.runtime.enter();
            window.pick_observers()
        };
        let observers = count(&c);
        let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let once = armed.clone();
        c.set_task_notify(Arc::new(move || {
            assert!(
                !once.swap(false, std::sync::atomic::Ordering::SeqCst),
                "notifier failed"
            );
        }));
        {
            let _entered = c.components.runtime.enter();
            let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                drop(pick_paths_for(&window, FileDialog::new(), false));
            }));
            assert!(asked.is_err());
        }
        assert!(!armed.load(std::sync::atomic::Ordering::SeqCst));
        c.apply_actions();
        assert!(file_requests(c.commit().map(|b| b.items).unwrap_or_default()).is_empty());
        assert_eq!(count(&c), observers);
    }
}
