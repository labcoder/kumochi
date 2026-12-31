//! A conversation with thumbnails the test answers by hand and file requests it intercepts.

use std::sync::mpsc;
use std::time::Duration;

use kumochi_protocol::message::{EventId, PageEvent, PageEventKind};
use nsh_core::desktop::WindowState;
use nsh_core::element::Environment;
use nsh_core::geometry::Size;

use super::super::pictures::tests::{Mounted, bring, lines, low, past};
use super::*;

/// What the bug report says, and its file's full path on this system.
const ONE: &str = if cfg!(windows) {
    r"C:\Clips\one.mp4"
} else {
    "/clips/one.mp4"
};

type Asked = mpsc::Receiver<(ClipPath, Sender<ImageSrc>)>;

fn sent<T>(value: T) -> Receiver<T> {
    let (send, receive) = async_channel::bounded(1);
    assert!(send.try_send(value).is_ok());
    receive
}

fn opener() -> (Preview, Asked) {
    let (ask, asked) = mpsc::channel();
    let open: Preview = Rc::new(move |clip| {
        let (tell, told) = async_channel::bounded(1);
        ask.send((clip, tell)).expect("the test waits");
        sent(Ok(told))
    });
    (open, asked)
}

fn chat(said: &[(PageEventKind, &str)]) -> (Mounted, Asked) {
    let (open, asked) = opener();
    (mounted(said, Some(open)), asked)
}

fn mounted(said: &[(PageEventKind, &str)], open: Option<Preview>) -> Mounted {
    Mounted::with_media(events(said), |_| None, open)
}

fn events(said: &[(PageEventKind, &str)]) -> Vec<PageEvent> {
    let events = (1..).zip(said).map(|(id, (kind, text))| PageEvent {
        id: EventId(id),
        created_ms: 0,
        run: None,
        kind: kind.clone(),
        text: (*text).to_owned(),
        cut: false,
        written: *kind == PageEventKind::User,
    });
    events.collect()
}

#[test]
fn no_card_shows_for_kumos_words_or_other_words_or_while_videos_are_off() {
    let (m, _asked) = chat(&[
        (PageEventKind::AssistantText, ONE),
        (PageEventKind::User, "no path in one.mp4"),
        (PageEventKind::User, r"\\server\share\one.mp4"),
        (PageEventKind::User, "//server/share/one.mp4"),
    ]);
    assert_eq!(m.button("Play video"), None);
    let off = mounted(&[(PageEventKind::User, ONE)], None);
    assert!(off.says(ONE));
    assert_eq!(off.button("Play video"), None);
}

#[test]
fn an_ask_about_a_part_whose_label_is_a_path_shows_no_card() {
    let ask = format!("Tell me about this part of the drawing: \u{201c}{ONE}\u{201d}.");
    for written in [true, false] {
        let event = PageEvent {
            id: EventId(1),
            created_ms: 0,
            run: None,
            kind: PageEventKind::User,
            text: ask.clone(),
            cut: false,
            written,
        };
        let (open, _asked) = opener();
        let m = Mounted::with_media(vec![event], |_| None, Some(open));
        assert!(m.says(&ask));
        assert_eq!(m.button("Play video").is_some(), written);
    }
}

#[test]
fn only_a_visible_card_asks_for_a_picture_and_names_it_without_guessing() {
    let words = "A line of prose.\n\n".repeat(60);
    let (mut m, asked) = chat(&[
        (PageEventKind::User, ONE),
        (PageEventKind::AssistantText, &words),
    ]);
    m.scroll_to(240.0);
    let card = m.named(AccessibilityRole::Group, "one.mp4").unwrap();
    let bounds = m.core.measure(card).unwrap();
    assert!(bounds.page.y.0 + bounds.frame.size.height.0 < 0.0);
    m.look();
    assert!(asked.try_recv().is_err());
    m.scroll_to(0.0);
    assert_eq!(m.named(AccessibilityRole::Group, "one.mp4"), Some(card));
    m.look();
    let (clip, answer) = asked.try_recv().expect("a thumbnail request");
    assert_eq!(clip.name(), "one.mp4");
    assert!(m.says("one.mp4") && m.button("Play video").is_some());
    answer
        .try_send(ImageSrc::rgba(4, 2, vec![255; 32]))
        .unwrap();
    m.settle();
    let image = m
        .named(AccessibilityRole::Image, "Picture: one.mp4")
        .unwrap();
    assert_eq!(m.images.get(&image), Some(&[4, 2]));
    assert_eq!(m.opened.len(), 0);
}

#[test]
fn a_hidden_window_waits_until_shown_and_drops_a_pending_picture_on_hide() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    let show = |m: &mut Mounted, visible| {
        let mut state = WindowState::default();
        state.visible = visible;
        m.core.set_environment(Environment {
            window: Size::new(Points(480.0), Points(300.0)),
            window_state: Some(state),
            ..Environment::default()
        });
        m.look();
    };
    show(&mut m, false);
    assert!(asked.try_recv().is_err());
    show(&mut m, true);
    let (_, first) = asked.try_recv().unwrap();
    show(&mut m, false);
    assert!(first.is_closed());
    show(&mut m, true);
    assert!(asked.try_recv().is_ok());
}

#[test]
fn a_moving_list_keeps_the_pending_picture_and_the_words_below_it_in_place() {
    let (mut m, asked) = chat(&[
        (PageEventKind::User, ONE),
        (PageEventKind::AssistantText, &lines(0, 30)),
    ]);
    m.scroll_to(0.0);
    m.look();
    let (_, answer) = asked.try_recv().unwrap();
    bring(&mut m, 0.0, "Line 0 ", 80.0);
    let before = m.top("Line 0 ");
    answer
        .try_send(ImageSrc::rgba(4, 2, vec![255; 32]))
        .unwrap();
    m.settle();
    assert_eq!(m.images.len(), 1);
    assert_eq!(m.top("Line 0 "), before);
    assert!(asked.try_recv().is_err());
}

#[test]
fn a_busy_preview_retries_without_scrolling_but_not_forever() {
    for free in [false, true] {
        let tries = Rc::new(std::cell::Cell::new(0));
        let count = Rc::clone(&tries);
        let preview: Preview = Rc::new(move |_| {
            count.set(count.get() + 1);
            if free && count.get() == 2 {
                sent(Ok(sent(ImageSrc::rgba(4, 2, vec![255; 32]))))
            } else {
                sent(Err(Busy))
            }
        });
        let mut m = mounted(&[(PageEventKind::User, ONE)], Some(preview));
        for _ in 0..4 {
            m.look();
        }
        assert_eq!(tries.get(), if free { 2 } else { 3 });
        assert_eq!(m.images.len(), usize::from(free));
    }
}

#[test]
fn waiting_for_permission_costs_no_thumbnail_time_and_ends_with_the_card() {
    for leave in [false, true] {
        let (started, pending) = mpsc::channel();
        let preview: Preview = Rc::new(move |_| {
            let (open, waiting) = async_channel::bounded(1);
            started.send(open).unwrap();
            waiting
        });
        let mut m = mounted(&[(PageEventKind::User, ONE)], Some(preview));
        for _ in 0..5 {
            m.look();
        }
        let open = pending.try_recv().unwrap();
        assert!(pending.try_recv().is_err());
        if leave {
            m.tell(|_, active| active.set(false));
            assert!(open.is_closed());
        } else {
            let (send, receive) = async_channel::bounded(1);
            open.try_send(Ok(receive)).unwrap();
            m.look();
            send.try_send(ImageSrc::rgba(4, 2, vec![255; 32])).unwrap();
            m.settle();
            assert_eq!(m.images.len(), 1);
        }
    }
}

#[test]
fn a_late_or_missing_picture_leaves_play_available_without_an_error() {
    for late in [true, false] {
        let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
        m.look();
        let (_, answer) = asked.try_recv().expect("a request");
        if late {
            m.look();
            m.look();
            assert!(answer.is_closed());
        }
        drop(answer);
        m.settle();
        assert!(m.images.is_empty() && !m.says("can't open"));
        assert!(m.button("Play video").is_some());
    }
}

#[test]
fn an_unmounted_card_stops_waiting_for_its_thumbnail() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    m.look();
    let (_, answer) = asked.try_recv().unwrap();
    m.tell(|_, active| active.set(false));
    assert!(answer.is_closed());
}

fn until(m: &mut Mounted, done: impl Fn(&Mounted) -> bool) {
    let start = Instant::now();
    while !done(m) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "a file check finishes"
        );
        std::thread::sleep(Duration::from_millis(1));
        m.settle();
    }
}

#[test]
fn play_checks_again_after_a_refusal_and_hands_the_named_file_to_the_system() {
    let dir = crate::scratch::dir("play-video");
    let file = dir.canonicalize().unwrap().join("one.mp4");
    let path = file.to_str().unwrap();
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let (mut m, _asked) = chat(&[
        (PageEventKind::AssistantText, &lines(0, 10)),
        (PageEventKind::User, path),
        (PageEventKind::AssistantText, &lines(10, 30)),
    ]);
    m.core.set_environment(Environment {
        file_requests: true,
        ..Environment::default()
    });
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 9 ", 0.0);
    low(&mut m, "Play video");
    m.press("Play video");
    until(&mut m, |m| m.says("That file isn't there."));
    assert!(past(&m, m.text_of("That file isn't there.").unwrap()) < 0.0);
    assert_eq!(m.opened.len(), 0);
    std::fs::write(&file, b"\0\0\0\x08ftyp").unwrap();
    let button = m.button("Play video");
    m.press("Play video");
    until(&mut m, |m| !m.opened.is_empty());
    assert_eq!(m.button("Play video"), button);
    m.press("Play video");
    m.look();
    assert!(!m.says("That file isn't there."));
    assert_eq!(m.opened, [std::path::Path::new(path)]);
}
