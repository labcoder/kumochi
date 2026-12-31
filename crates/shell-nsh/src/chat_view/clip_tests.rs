//! A conversation with thumbnails the test answers by hand and file requests it intercepts.

use std::sync::mpsc;
use std::time::Duration;

use async_channel::Sender;
use kumochi_protocol::message::{EventId, PageEvent, PageEventKind};
use nsh_core::element::Environment;

use super::super::pictures::tests::{Mounted, bring, lines, low, past};
use super::*;

/// What the bug report says, and its file's full path on this system.
const ONE: &str = if cfg!(windows) {
    r"C:\Clips\one.mp4"
} else {
    "/clips/one.mp4"
};

type Asked = mpsc::Receiver<(ClipPath, Sender<ImageSrc>)>;

fn opener() -> (Preview, Asked) {
    let (ask, asked) = mpsc::channel();
    let open: Preview = Rc::new(move |clip| {
        let (tell, told) = async_channel::bounded(1);
        ask.send((clip, tell)).expect("the test waits");
        told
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
    m.scroll_to(900.0);
    m.look();
    assert!(asked.try_recv().is_err());
    m.scroll_to(0.0);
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
        assert!(m.images.is_empty() && !m.says("can't play"));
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
    m.press("Play video");
    until(&mut m, |m| !m.opened.is_empty());
    assert_eq!(m.opened, [std::path::Path::new(path)]);
}
