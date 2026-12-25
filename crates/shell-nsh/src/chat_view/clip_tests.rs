//! A conversation with videos, whose files the test opens by hand and whose player it plays.

use std::sync::mpsc;

use async_channel::Sender;
use kumochi_protocol::message::{
    ClearChatOutcome, DataToShell, EraseState, EventId, PageEvent, PageEventKind, Phase, RunId,
    ThreadId,
};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::threads::chat::Answer;
use nsh_core::desktop::WindowState;
use nsh_core::element::Environment;
use nsh_core::platform::Appearance;
use nsh_core::tailwind::state::FOCUSED;
use nsh_core::{AccessibilityRole, EventKind, EventPayload, PayloadValue, Points, Size};

use super::super::pictures::tests::{
    MAIN, Mounted, a_row_comes, bring, hear, lines, low, past, serve,
};
use super::*;
use crate::platform::chat_view::Conversation;

/// What the bug report says, and its file's full path on this system.
const ONE: &str = if cfg!(windows) {
    r"C:\Clips\one.mp4"
} else {
    "/clips/one.mp4"
};
const TWO: &str = if cfg!(windows) {
    r"C:\Clips\two.mp4"
} else {
    "/clips/two.mp4"
};

type File = Result<VideoFile, NoPlay>;

/// The files asked for, each with where its answer goes.
type Asked = mpsc::Receiver<(ClipPath, Sender<File>)>;

fn opener() -> (Open, Asked) {
    let (ask, asked) = mpsc::channel();
    let open: Open = Rc::new(move |clip| {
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

fn mounted(said: &[(PageEventKind, &str)], open: Option<Open>) -> Mounted {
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

/// The smallest file that starts as an MP4.
fn mp4() -> VideoFile {
    let path = std::env::temp_dir().join(format!(
        "kumochi-clip-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, b"\0\0\0\x08ftyp").expect("a scratch file");
    let file = std::fs::File::open(&path).expect("the scratch file");
    let file = VideoFile::mp4(file).expect("readable").expect("an MP4");
    std::fs::remove_file(&path).ok();
    file
}

/// Presses the highest Play video and gives it an open file.
fn play(m: &mut Mounted, asked: &Asked) {
    m.press("Play video");
    let (_, answer) = asked.try_recv().expect("a file is asked for");
    answer.try_send(Ok(mp4())).expect("the card waits");
    m.settle();
    assert_eq!(m.videos.len(), 1);
}

fn paused(m: &Mounted) -> Vec<bool> {
    m.videos.values().map(|video| video.paused).collect()
}

fn happens(m: &mut Mounted, kind: EventKind, numbers: &[(&'static str, f64)]) {
    tell(m, kind, numbers);
    m.settle();
}

/// The same, with what follows left to the next turns.
fn tell(m: &mut Mounted, kind: EventKind, numbers: &[(&'static str, f64)]) {
    let id = *m.videos.keys().next().expect("a video");
    let numbers = numbers.iter();
    let payload = EventPayload::Map(
        numbers
            .map(|&(name, number)| (name, PayloadValue::Number(number)))
            .collect(),
    );
    assert!(m.core.component_event(id, kind, &payload));
}

fn loaded(m: &mut Mounted) {
    let facts = [("duration", 65.0), ("width", 640.0), ("height", 360.0)];
    happens(m, EventKind::Load, &facts);
}

#[test]
fn a_message_that_names_a_video_shows_its_card_and_opens_nothing() {
    let says = format!("It breaks here: \"{ONE}\"");
    let (mut m, asked) = chat(&[(PageEventKind::User, &says)]);
    m.look();
    assert!(m.says("one.mp4") && m.button("Play video").is_some());
    assert!(m.named(AccessibilityRole::Group, "one.mp4").is_some());
    assert!(m.videos.is_empty());
    assert!(asked.try_recv().is_err(), "no file before a press");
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
fn a_press_plays_the_named_file_with_our_controls_and_pauses_it() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    m.press("Play video");
    let (clip, answer) = asked.try_recv().expect("a file is asked for");
    assert_eq!(Some(clip), ClipPath::in_message(ONE));
    assert!(m.videos.is_empty(), "nothing plays before the file opens");
    let file = mp4();
    answer.try_send(Ok(file.clone())).expect("the card waits");
    m.settle();
    let video = m.videos.values().next().expect("a video");
    assert_eq!(
        (video.source.as_deref(), video.file.as_ref()),
        (None, Some(&file))
    );
    assert!(!video.controls && !video.paused && !video.repeat);
    loaded(&mut m);
    assert!(m.says("0:00 / 1:05"));
    happens(&mut m, EventKind::Progress, &[("currentTime", 7.4)]);
    assert!(m.says("0:07 / 1:05"));
    let position = m.named(AccessibilityRole::Adjustable, "Position in the video");
    assert!(position.is_some());
    m.press("Pause");
    assert_eq!(paused(&m), [true]);
    m.press("Play video");
    assert_eq!(paused(&m), [false]);
    assert!(asked.try_recv().is_err(), "the same play goes on");
    assert_eq!(m.seeks, [0.0; 0]);
}

#[test]
fn a_video_at_its_end_closes_its_file_and_a_press_opens_it_again() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    play(&mut m, &asked);
    loaded(&mut m);
    happens(&mut m, EventKind::End, &[]);
    assert!(m.videos.is_empty() && !m.says("/ 1:05"));
    assert!(asked.try_recv().is_err(), "it doesn't start over by itself");
    play(&mut m, &asked);
    assert_eq!(paused(&m), [false]);
}

/// Mutations: a range of at least a second; steps of a second.
#[test]
fn the_seek_bar_stays_within_a_video_shorter_than_a_second() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    play(&mut m, &asked);
    let facts = [("duration", 0.5), ("width", 640.0), ("height", 360.0)];
    happens(&mut m, EventKind::Load, &facts);
    let bar = m
        .named(AccessibilityRole::Adjustable, "Position in the video")
        .expect("the seek bar");
    let step = |m: &mut Mounted, name: &str| {
        let action = PayloadValue::Str(name.into());
        let payload = EventPayload::Map(vec![("actionName", action)]);
        let kind = EventKind::AccessibilityAction;
        assert!(m.core.component_event(bar, kind, &payload));
        m.settle();
    };
    step(&mut m, "increment");
    assert_eq!(m.seeks, [0.005]);
    happens(&mut m, EventKind::Progress, &[("currentTime", 0.499)]);
    step(&mut m, "increment");
    step(&mut m, "increment");
    assert_eq!(m.seeks, [0.005, 0.5], "it stops at the end");
}

#[test]
fn a_second_video_ends_the_first() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE), (PageEventKind::User, TWO)]);
    play(&mut m, &asked);
    let first = m.videos.keys().copied().next();
    m.press("Play video");
    assert!(m.videos.is_empty(), "the first ends at the press");
    let (clip, answer) = asked.try_recv().expect("a file is asked for");
    assert_eq!(Some(clip), ClipPath::in_message(TWO));
    answer.try_send(Ok(mp4())).expect("the card waits");
    m.settle();
    assert_eq!(m.videos.len(), 1);
    assert_ne!(m.videos.keys().copied().next(), first);
}

/// A video's card with `Play video` near the lower edge of a list that goes on.
fn card_low() -> (Mounted, Asked) {
    let (mut m, asked) = chat(&[
        (PageEventKind::AssistantText, &lines(0, 10)),
        (PageEventKind::User, ONE),
        (PageEventKind::AssistantText, &lines(10, 30)),
    ]);
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 9 ", 0.0);
    low(&mut m, "Play video");
    (m, asked)
}

/// Mutations: note no press; none for the picture's own shape.
#[test]
fn a_pressed_video_keeps_its_controls_in_view() {
    let (mut m, asked) = card_low();
    play(&mut m, &asked);
    let controls = |m: &Mounted| {
        let pause = m.button("Pause").expect("it plays");
        past(m, pause)
    };
    assert!(controls(&m) < 0.0, "{}", controls(&m));
    happens(&mut m, EventKind::Load, &SQUARE);
    assert!(controls(&m) < 0.0, "{}", controls(&m));
}

/// The line for a slow model stands under the newest message, whose video keeps its controls in view
/// as that line comes and goes, for a reader at the end and one just above it. Mutation: take the
/// line for a move by the reader.
#[test]
fn a_slow_models_line_leaves_the_newest_videos_controls_in_view() {
    let slow = |m: &mut Mounted, slow: bool| {
        m.tell(move |conversation, _| {
            conversation.chat.with(|chat| {
                if slow {
                    chat.fixture_slow(MAIN, RunId(7));
                } else {
                    chat.fixture_ended(Answer::Stopped);
                }
            });
            conversation.changed();
        });
        assert_eq!(m.says("hasn't started answering yet"), slow);
    };
    let seen = |m: &Mounted, when: &str| {
        let pause = m.button("Pause").expect("it plays");
        let past = past(m, pause);
        assert!((-250.0..0.0).contains(&past), "{when}: {past}");
    };
    for above in [false, true] {
        for comes in 0..3 {
            let state = format!("above: {above}, comes: {comes}");
            let said = [
                (PageEventKind::AssistantText, &*lines(0, 30)),
                (PageEventKind::User, ONE),
            ];
            let (mut m, asked) = chat(&said);
            if above {
                bring(&mut m, 0.0, "Line 29 ", 0.0);
                low(&mut m, "Play video");
            }
            if comes == 0 {
                slow(&mut m, true);
            }
            play(&mut m, &asked);
            seen(&m, &format!("{state}, opened"));
            if comes == 1 {
                slow(&mut m, true);
                seen(&m, &format!("{state}, the line came"));
            }
            happens(&mut m, EventKind::Load, &SQUARE);
            seen(&m, &format!("{state}, its shape came"));
            if comes == 2 {
                slow(&mut m, true);
                seen(&m, &format!("{state}, the line came"));
            }
            slow(&mut m, false);
            seen(&m, &format!("{state}, the line went"));
        }
    }
}

const SQUARE: [(&str, f64); 3] = [("duration", 65.0), ("width", 640.0), ("height", 640.0)];

/// The picture's shape comes after its player, and the reader can have moved on by then. Mutation:
/// take the shape for a new press.
#[test]
fn a_reader_who_moves_on_is_left_there_when_the_videos_shape_comes() {
    let moves: [fn(&mut Mounted); 3] = [|m| m.notch(1.0), |m| m.key("ArrowUp"), a_row_comes];
    for (n, moves) in moves.into_iter().enumerate() {
        let (mut m, asked) = card_low();
        play(&mut m, &asked);
        moves(&mut m);
        m.settle();
        let left = m.offsets.clone();
        happens(&mut m, EventKind::Load, &SQUARE);
        assert_eq!(m.offsets, left, "move {n}");
        assert_eq!(m.videos.len(), 1, "it still plays");
    }
}

/// Mutation: keep only the button in view.
#[test]
fn a_pressed_video_that_cannot_play_says_so_in_view() {
    let (mut m, asked) = card_low();
    m.press("Play video");
    let (_, answer) = asked.try_recv().expect("a file is asked for");
    answer
        .try_send(Err(NoPlay::Unplayable))
        .expect("the card waits");
    m.settle();
    let says = m.text_of("can't play that file").expect("it says why");
    assert!(past(&m, says) < 0.0, "{}", past(&m, says));
}

/// Mutations: leave the focus where the seek bar was; wait a frame to hand it on.
#[test]
fn a_video_that_ends_under_the_seek_bar_hands_the_focus_to_play() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    play(&mut m, &asked);
    loaded(&mut m);
    let bar = m.named(AccessibilityRole::Adjustable, "Position in the video");
    m.core.set_states(bar.expect("the seek bar"), FOCUSED);
    m.settle();
    m.focused.clear();
    happens(&mut m, EventKind::End, &[]);
    assert_eq!(m.focused, [m.button("Play video").expect("its button")]);

    play(&mut m, &asked);
    m.focused.clear();
    happens(&mut m, EventKind::End, &[]);
    assert!(m.focused.is_empty(), "it takes no focus from elsewhere");

    play(&mut m, &asked);
    loaded(&mut m);
    let bar = m.named(AccessibilityRole::Adjustable, "Position in the video");
    let (bar, other) = (
        bar.expect("the seek bar"),
        m.button("Pause").expect("Pause"),
    );
    m.core.set_states(bar, FOCUSED);
    m.settle();
    m.focused.clear();
    tell(&mut m, EventKind::End, &[]);
    m.core.set_states(bar, 0);
    m.core.set_states(other, FOCUSED);
    m.settle();
    assert!(m.focused.is_empty(), "it takes no focus from what took it");
}

/// A video at the top of a list long enough to scroll it away.
fn tall() -> (Mounted, Asked) {
    let words = "A line of prose.\n\n".repeat(60);
    chat(&[
        (PageEventKind::User, ONE),
        (PageEventKind::AssistantText, &words),
    ])
}

#[test]
fn a_video_stops_once_it_is_scrolled_out_of_sight_and_stays_stopped() {
    let (mut m, asked) = tall();
    m.scroll_to(0.0);
    m.look();
    play(&mut m, &asked);
    m.scroll_to(40.0);
    m.look();
    assert_eq!(m.videos.len(), 1, "part of it still shows");
    m.scroll_to(900.0);
    m.look();
    assert!(m.videos.is_empty());
    m.scroll_to(0.0);
    m.look();
    assert!(m.videos.is_empty() && m.button("Play video").is_some());
    assert!(asked.try_recv().is_err());
}

#[test]
fn a_video_stops_when_its_host_hides_even_before_its_file_opens() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    play(&mut m, &asked);
    m.tell(|_, active| active.set(false));
    assert!(m.videos.is_empty());
    m.tell(|_, active| active.set(true));
    assert!(m.videos.is_empty());

    m.press("Play video");
    let (_, answer) = asked.try_recv().expect("a file is asked for");
    m.tell(|_, active| active.set(false));
    drop(answer.try_send(Ok(mp4())));
    m.settle();
    m.tell(|_, active| active.set(true));
    assert!(m.videos.is_empty());
}

/// The system says whether the window shows and has the focus.
fn window(m: &mut Mounted, [visible, focused]: [bool; 2]) {
    let mut state = WindowState::default();
    (state.visible, state.focused) = (visible, focused);
    m.core.set_environment(Environment {
        window: Size::new(Points(480.0), Points(300.0)),
        window_state: Some(state),
        ..Environment::default()
    });
    m.settle();
}

/// The panel and the window each hold the conversation, and the one that is left keeps its rows and
/// hides late. This is that one, while the other plays the same message's video.
/// Mutations: have a card show another's play; have it end one.
#[test]
fn the_host_that_is_left_neither_mounts_nor_ends_the_play_of_the_one_that_shows() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    let row = RowKey::Event(EventId(1));
    let plays = |m: &mut Mounted| {
        m.ask(move |conversation| {
            let player = conversation.clips.get().expect("videos are on").player();
            player.with_untracked(|player| player.at(row).map(|(turn, ..)| turn))
        })
    };
    window(&mut m, [true, true]);
    for _ in 0..2 {
        play(&mut m, &asked);
        m.tell(|_, active| active.set(false));
        assert!(plays(&mut m).is_none(), "leaving it ends its own play");
        let turn = m.ask(move |conversation| {
            let clips = conversation.clips.get().expect("videos are on");
            clips.play(row, ClipPath::in_message(ONE).expect("a video"))
        });
        assert!(turn.is_some());
        window(&mut m, [false, false]);
        assert_eq!(plays(&mut m), turn, "while its file opens");
        let (_, answer) = asked.try_recv().expect("the other host asks for the file");
        answer.try_send(Ok(mp4())).expect("it waits");
        m.settle();
        assert!(m.videos.is_empty(), "the other host has the player");
        window(&mut m, [true, true]);
        window(&mut m, [false, false]);
        m.look();
        assert_eq!(plays(&mut m), turn, "while it plays");
        window(&mut m, [true, true]);
        m.tell(|_, active| active.set(true));
        assert_eq!(
            plays(&mut m),
            turn,
            "the other's play is the other's to end"
        );
    }
}

/// The Mac's Hide leaves the host active. Mutations: don't look at the window; ask for the focus.
#[test]
fn a_video_stops_when_its_window_hides_though_its_host_stays() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    window(&mut m, [true, true]);
    play(&mut m, &asked);
    window(&mut m, [true, false]);
    assert_eq!(paused(&m), [false], "without the focus it plays on");
    window(&mut m, [false, false]);
    assert!(m.videos.is_empty());
    window(&mut m, [true, true]);
    assert!(m.videos.is_empty(), "it waits for a new press");
    play(&mut m, &asked);
}

#[test]
fn leaving_the_thread_ends_the_video_for_good() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    play(&mut m, &asked);
    m.tell(|conversation, _| {
        let here = conversation.chat.with(|chat| chat.stretch());
        let clips = conversation.clips.get().expect("videos are on");
        clips.follow((here.0, Some(ThreadId(9))));
        clips.follow(here);
    });
    assert!(m.videos.is_empty());
    m.look();
    assert!(m.videos.is_empty());
}

/// Mutation: keep the visit a message was sent in.
#[test]
fn sending_a_message_stops_the_video() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    play(&mut m, &asked);
    m.tell(|conversation, _| {
        conversation.chat.with(|chat| chat.fixture_sent(MAIN));
        conversation.changed();
    });
    assert!(m.videos.is_empty() && m.button("Play video").is_some());
    m.look();
    assert!(m.videos.is_empty() && asked.try_recv().is_err());
}

#[test]
fn deleting_the_chat_or_everything_ends_the_video_before_another_frame() {
    let cleared = LinkEvent::MainChatCleared {
        generation: 1,
        request: 1,
        thread: MAIN,
        outcome: ClearChatOutcome::CleanupPending { last_run: None },
    };
    let erasing = LinkEvent::ProfileErase {
        generation: 1,
        request: None,
        state: EraseState::Erasing,
        maintenance: true,
    };
    for ends in [cleared, erasing] {
        let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
        play(&mut m, &asked);
        if matches!(ends, LinkEvent::MainChatCleared { .. }) {
            m.shell.chat.fixture_update(|_, runs| {
                assert_eq!(runs.confirm_clear_main_chat(|_| true), Ok(()));
            });
        }
        hear(&mut m, ends);
        assert!(m.videos.is_empty());
    }
}

#[test]
fn a_file_that_cannot_play_leaves_the_card_saying_why() {
    let cant = "Kumochi can't play that file.";
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    m.press("Play video");
    let (_, answer) = asked.try_recv().expect("a file is asked for");
    let missing = Err(NoPlay::Unread(Unread::Missing));
    answer.try_send(missing).expect("the card waits");
    m.settle();
    assert!(m.videos.is_empty() && m.says("That file isn't there."));

    play(&mut m, &asked);
    assert!(!m.says("That file isn't there."), "a press asks again");
    let id = *m.videos.keys().next().expect("a video");
    let message = "no decoder".to_owned();
    let failed = EventPayload::Error { message };
    assert!(m.core.component_event(id, EventKind::Error, &failed));
    m.settle();
    assert!(m.videos.is_empty() && m.says(cant));

    play(&mut m, &asked);
    assert!(!m.says(cant));
    // Sound alone, as with a codec the system lacks.
    happens(&mut m, EventKind::Load, &[("duration", 65.0)]);
    assert!(m.videos.is_empty() && m.says(cant));
    assert!(m.says("one.mp4") && m.button("Play video").is_some());
}

#[test]
fn the_talk_keys_pause_a_video_until_the_person_plays_it() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    play(&mut m, &asked);
    m.tell(|conversation, _| conversation.hush());
    assert_eq!(paused(&m), [true]);
    m.look();
    assert_eq!(paused(&m), [true]);
    m.press("Play video");
    assert_eq!(paused(&m), [false]);
}

/// Mutations: pause only a file that is open; pause only what the message shows.
#[test]
fn the_talk_keys_pause_a_video_still_opening_and_one_over_the_chat() {
    let (mut m, asked) = chat(&[(PageEventKind::User, ONE)]);
    m.press("Play video");
    let (_, answer) = asked.try_recv().expect("a file is asked for");
    m.tell(|conversation, _| conversation.hush());
    answer.try_send(Ok(mp4())).expect("the card waits");
    m.settle();
    assert_eq!(paused(&m), [true], "it opens paused");

    let (mut m, _asked) = between();
    m.press("Expand");
    m.tell(|conversation, _| conversation.hush());
    assert_eq!(paused(&m), [true]);
    assert!(covered(&mut m), "it stays over the chat");
}

#[test]
fn a_time_reads_as_a_player_shows_it() {
    let shown = [0.0, 7.9, 65.0, 750.0, 3723.0].map(clock);
    assert_eq!(shown, ["0:00", "0:07", "1:05", "12:30", "1:02:03"]);
    let odd = [-1.0, f64::NAN, f64::INFINITY].map(clock);
    assert_eq!(odd, ["0:00"; 3]);
}

fn card_of(m: &Mounted) -> nsh_core::NodeId {
    [AccessibilityRole::Dialog, AccessibilityRole::Group]
        .into_iter()
        .find_map(|role| m.named(role, "one.mp4"))
        .expect("its card")
}

/// Where the video's card and its picture are, and the view the card is mounted in.
fn placed(m: &Mounted) -> (nsh_core::NodeId, [f32; 4], [f32; 2]) {
    let video = *m.videos.keys().next().expect("a video");
    let card = card_of(m);
    let (card_at, video_at) = (
        m.core.measure(card).unwrap(),
        m.core.measure(video).unwrap(),
    );
    let size = |size: Size<Points>| [size.width.0, size.height.0];
    let [width, height] = size(card_at.frame.size);
    let at = [card_at.page.x.0, card_at.page.y.0, width, height];
    (m.parents[&card], at, size(video_at.frame.size))
}

/// What someone or something does, by name.
type Way = (&'static str, fn(&mut Mounted));

/// Every way a person closes an expanded video.
const WAYS: [Way; 4] = [
    ("Close", |m| m.press("Close")),
    ("Esc", Mounted::escape),
    ("Esc while Kumo speaks", |m| {
        m.shell.chat.close_expanded();
        m.tell(|conversation, _| conversation.changed());
    }),
    ("a press beside it", |m| {
        let (behind, over) = (m.layers[m.layers.len() - 2], m.layers[m.layers.len() - 1]);
        assert_eq!(m.named(AccessibilityRole::Dialog, "one.mp4"), Some(over));
        let window = Size::new(Points(480.0), Points(600.0));
        assert_eq!(m.core.measure(behind).unwrap().frame.size, window);
        assert!(
            m.props[&behind].accessibility.hidden,
            "Close is a screen reader's"
        );
        let press = EventPayload::Press(nsh_core::PressEvent::default());
        assert!(m.core.component_event(behind, EventKind::Press, &press));
        m.settle();
    }),
];

fn covered(m: &mut Mounted) -> bool {
    m.ask(Conversation::covered)
}

/// A playing video between other messages, scrolled to the middle of the list.
fn between() -> (Mounted, Asked) {
    let (mut m, asked) = card_low();
    m.core.set_viewport(Size::new(Points(480.0), Points(600.0)));
    m.settle();
    play(&mut m, &asked);
    loaded(&mut m);
    happens(&mut m, EventKind::Progress, &[("currentTime", 7.4)]);
    (m, asked)
}

/// Mutations: mount the video in a dialog; leave the message no room for the card; keep the
/// message's height on the picture.
#[test]
fn an_expanded_video_is_the_same_player_over_the_chat_and_goes_back_to_its_place() {
    let (mut m, asked) = between();
    happens(&mut m, EventKind::Load, &SQUARE);
    let (video, before) = (*m.videos.keys().next().unwrap(), placed(&m));
    let (offsets, line) = (m.offsets.clone(), m.top("Line 10 "));
    m.press("Expand");
    let (parent, card, picture) = placed(&m);
    assert_eq!(parent, nsh_core::ROOT_ID);
    assert_eq!(card, [16.0, 16.0, 448.0, 568.0]);
    assert!(
        before.2[1] <= TALLEST && picture[1] > TALLEST,
        "{picture:?}"
    );
    assert!(m.says("0:07 / 1:05") && m.button("Expand").is_none());
    assert_eq!(
        (m.offsets.clone(), m.top("Line 10 ")),
        (offsets.clone(), line)
    );
    m.press("Close");
    assert_eq!(placed(&m), before);
    assert!(m.says("0:07 / 1:05") && m.button("Close").is_none());
    assert_eq!((m.offsets.clone(), m.top("Line 10 ")), (offsets, line));
    assert_eq!(m.videos.keys().copied().collect::<Vec<_>>(), [video]);
    assert_eq!((paused(&m), m.seeks.len()), (vec![false], 0));
    assert!(asked.try_recv().is_err(), "the file is opened once");
}

/// Mutation: keep the fill it has in its message.
#[test]
fn nothing_shows_through_an_expanded_videos_card_in_either_look() {
    let fill = |m: &Mounted| m.fills[&card_of(m)];
    let alpha = |fill: u32| fill & 0xff;
    for look in [Appearance::Dark, Appearance::Light] {
        let (mut m, _asked) = between();
        m.core.set_appearance(look);
        m.settle();
        let own = fill(&m);
        m.press("Expand");
        assert_eq!(alpha(fill(&m)), 0xff, "{look:?}");
        m.press("Close");
        assert_eq!(fill(&m), own, "{look:?}");
    }
}

/// Two fingers on two Expand buttons: both presses come before either shows. Mutations: let a picture
/// open over a video; let a video open over a picture; keep the room a video had once it closes.
#[test]
fn of_two_things_expanded_at_once_the_first_opens_alone() {
    let open = |m: &Mounted| {
        ["one.mp4", "Diagram"].map(|name| m.named(AccessibilityRole::Dialog, name).is_some())
    };
    for first in [0, 1] {
        let (opener, asked) = opener();
        let drawing = "```svg\n<svg viewBox=\"0 0 40 20\"><rect/></svg>\n```";
        let said = [
            (PageEventKind::User, ONE),
            (PageEventKind::AssistantText, drawing),
        ];
        let mut m = Mounted::with_media(events(&said), Some, Some(opener));
        m.core.set_viewport(Size::new(Points(480.0), Points(600.0)));
        m.draw_next();
        play(&mut m, &asked);
        loaded(&mut m);

        let expand = m.buttons("Expand");
        assert_eq!(expand.len(), 2);
        m.focused.clear();
        for button in [expand[first], expand[1 - first]] {
            let press = EventPayload::Press(nsh_core::PressEvent::default());
            assert!(m.core.component_event(button, EventKind::Press, &press));
        }
        m.settle();
        assert_eq!(open(&m), [first == 0, first == 1]);
        assert!(covered(&mut m) && m.shell.chat.expanded().is_some());

        m.focused.clear();
        m.press("Close");
        assert_eq!(open(&m), [false, false]);
        assert_eq!(m.focused, [m.buttons("Expand")[first]]);
        assert!(!covered(&mut m) && m.shell.chat.expanded().is_none());

        for next in [1 - first, first] {
            let press = EventPayload::Press(nsh_core::PressEvent::default());
            let button = m.buttons("Expand")[next];
            assert!(m.core.component_event(button, EventKind::Press, &press));
            m.settle();
            assert_eq!(open(&m), [next == 0, next == 1], "it can expand again");
            m.press("Close");
        }
    }
}

/// As a spoken message is. Mutation: let the focus go with the card.
#[test]
fn a_message_sent_under_an_expanded_video_stops_it_and_leaves_the_message_box_the_focus() {
    let (mut m, _asked) = between();
    m.press("Expand");
    m.focused.clear();
    m.tell(|conversation, _| {
        conversation.chat.with(|chat| chat.fixture_sent(MAIN));
        conversation.changed();
    });
    assert!(m.videos.is_empty() && !covered(&mut m));
    let message_box = m.named(AccessibilityRole::Group, "Message box");
    assert_eq!(m.focused, [message_box.unwrap()]);
}

/// Mutations: leave the focus where the move drops it; leave the rest of the host within reach;
/// have the pump's Esc close nothing.
#[test]
fn an_expanded_video_closes_every_way_and_hands_its_button_the_focus() {
    for (way, close) in WAYS {
        let (mut m, _asked) = between();
        m.focused.clear();
        m.press("Expand");
        assert_eq!(m.focused, [m.button("Close").expect("its button")]);
        assert!(covered(&mut m) && m.shell.chat.expanded().is_some());
        m.focused.clear();
        close(&mut m);
        let expand = m
            .button("Expand")
            .unwrap_or_else(|| panic!("{way} closes it"));
        assert_eq!(m.focused, [expand], "{way}");
        assert!(
            !covered(&mut m) && m.shell.chat.expanded().is_none(),
            "{way}"
        );
        m.look();
        assert_eq!(paused(&m), [false], "{way}: it plays on");
    }
}

/// Mutations: keep the card over the chat once its play is over; let the focus go with the card.
#[test]
fn what_stops_a_video_stops_an_expanded_one_and_uncovers_the_chat() {
    let stops: [Way; 3] = [
        ("its end", |m| happens(m, EventKind::End, &[])),
        ("hiding", |m| m.tell(|_, active| active.set(false))),
        ("an error", |m| {
            let id = *m.videos.keys().next().expect("a video");
            let message = "no decoder".to_owned();
            let failed = EventPayload::Error { message };
            assert!(m.core.component_event(id, EventKind::Error, &failed));
            m.settle();
        }),
    ];
    for (why, stop) in stops {
        let (mut m, asked) = between();
        m.press("Expand");
        m.focused.clear();
        stop(&mut m);
        let to = (why != "hiding").then(|| m.button("Play video").expect("its button"));
        assert_eq!(m.focused.first(), to.as_ref(), "{why}");
        assert!(m.videos.is_empty(), "{why}");
        assert!(
            !covered(&mut m) && m.shell.chat.expanded().is_none(),
            "{why}"
        );
        m.tell(|_, active| active.set(true));
        play(&mut m, &asked);
        loaded(&mut m);
        assert!(
            m.button("Expand").is_some(),
            "{why}: a new play starts in its message"
        );
    }
    let (mut m, _asked) = between();
    m.press("Expand");
    m.tell(|conversation, _| conversation.hush());
    assert_eq!(paused(&m), [true], "the talk keys pause it where it is");
    assert!(m.button("Close").is_some());
}

/// Mutations: look for the message, not the card; look only at a scroll.
#[test]
fn an_expanded_video_plays_on_as_the_chat_grows_and_stops_where_no_one_sees_it() {
    let end: Way = ("its end", |m| happens(m, EventKind::End, &[]));
    let end_at_bar: Way = ("its end, on the seek bar", |m| {
        let bar = m.named(AccessibilityRole::Adjustable, "Position in the video");
        m.core.set_states(bar.expect("the seek bar"), FOCUSED);
        m.settle();
        happens(m, EventKind::End, &[]);
    });
    for (way, close) in WAYS.into_iter().chain([end, end_at_bar]) {
        let (mut m, asked) = chat(&[
            (PageEventKind::AssistantText, &lines(0, 10)),
            (PageEventKind::User, ONE),
        ]);
        m.core.set_viewport(Size::new(Points(480.0), Points(600.0)));
        m.settle();
        play(&mut m, &asked);
        loaded(&mut m);
        let video = *m.videos.keys().next().unwrap();
        m.press("Expand");
        m.shell.chat.fixture_update(|_, runs| {
            let run = RunId(7);
            runs.apply_state(run, MAIN, Phase::Answering, None);
            let delta = lines(0, 80).as_str().into();
            runs.apply_data(DataToShell::AssistantText { run, delta }, 1);
        });
        m.tell(|conversation, _| conversation.changed());
        m.look();
        assert!(m.says("Line 79 "), "the list follows its end");
        assert_eq!(
            (paused(&m), m.videos.contains_key(&video)),
            (vec![false], true)
        );
        let line = m.top("Line 79 ");
        m.focused.clear();
        close(&mut m);
        m.look();
        assert!(m.videos.is_empty(), "{way}: its message is out of sight");
        let message_box = m.named(AccessibilityRole::Group, "Message box");
        assert_eq!(
            m.focused,
            [message_box.unwrap()],
            "{way}: nothing scrolls to it"
        );
        assert_eq!(m.top("Line 79 "), line, "{way}: the chat stays where it is");
    }
}

/// The history keeps the newest 200 messages, and starts anew where a page follows on from none of
/// them. Mutation: leave the focus where the card was.
#[test]
fn an_expanded_video_closes_whole_once_the_history_drops_its_message() {
    for (pages, starts) in [
        ("that follow on", vec![2, 45, 90, 135, 180]),
        ("that don't", vec![100]),
    ] {
        let (mut m, asked) = chat(&[
            (PageEventKind::User, ONE),
            (PageEventKind::AssistantText, "Row 2."),
        ]);
        play(&mut m, &asked);
        loaded(&mut m);
        m.press("Expand");
        let visit = m.shell.chat.expanded().expect("it is over the chat");
        let layers = m.layers.len();
        m.focused.clear();
        for from in starts {
            assert_eq!(paused(&m), [false], "{pages}: it plays until then");
            assert!(covered(&mut m), "{pages}");
            let page: Vec<_> = (from..from + 50)
                .rev()
                .map(|id| PageEvent {
                    id: EventId(id),
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::AssistantText,
                    text: format!("Row {id}."),
                    cut: false,
                    written: false,
                })
                .collect();
            m.shell.chat.fixture_update(|threads, _| {
                threads.run_state(MAIN);
                assert_eq!(serve(threads, &page, Some(EventId(from))), 1);
            });
            m.tell(|conversation, _| conversation.changed());
            m.look();
        }
        let free = move |conversation: Conversation| conversation.pictures.video_opens(visit);
        assert!(m.ask(free), "{pages}: something else can expand");
        assert!(
            m.videos.is_empty() && m.button("Close").is_none(),
            "{pages}"
        );
        assert!(
            !covered(&mut m) && m.shell.chat.expanded().is_none(),
            "{pages}"
        );
        assert_eq!(
            m.layers.len(),
            layers - 2,
            "{pages}: nor what dimmed the chat"
        );
        let message_box = m.named(AccessibilityRole::Group, "Message box");
        assert_eq!(m.focused, [message_box.unwrap()], "{pages}");
    }
}

/// The system gives the list the keys it listens for from a card in its row, wherever that is
/// drawn. Mutation: have the list act on them under a video.
#[test]
fn keys_and_the_wheel_move_no_chat_under_an_expanded_video() {
    let (mut m, _asked) = between();
    let (offsets, line) = (m.offsets.clone(), m.top("Line 10 "));
    m.press("Expand");
    drop(m.sent.take());
    for key in ["End", "Home", "PageUp", "PageDown", "ArrowUp", "ArrowDown"] {
        m.key(key);
        m.look();
        assert_eq!((&m.offsets, m.top("Line 10 ")), (&offsets, line), "{key}");
    }
    m.notch(-1.0);
    m.look();
    assert!(
        m.sent.take().is_empty(),
        "nor does it ask for older messages"
    );
    m.press("Close");
    m.key("End");
    assert_ne!(m.offsets, offsets, "they move it again");
}

/// Mutation: keep the controls on one line.
#[test]
fn a_videos_controls_stay_inside_its_card_at_the_largest_text() {
    let (mut m, _asked) = between();
    m.core.set_font_scale(2.25);
    m.settle();
    for name in ["Expand", "Close"] {
        let button = m.button(name).expect("its button");
        let at = m.core.measure(button).expect("it is laid out");
        let (_, [x, y, width, height], _) = placed(&m);
        let right = at.page.x.0 + at.frame.size.width.0;
        let bottom = at.page.y.0 + at.frame.size.height.0;
        assert!(
            right <= x + width - 12.0 && bottom <= y + height - 12.0,
            "{name}: {right} {bottom} in {x} {y} {width} {height}"
        );
        m.press(name);
    }
}
