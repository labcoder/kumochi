use std::time::{Duration, Instant};

use kumochi_protocol::message::{RunId, SegmentId};

use super::Pacing;
use crate::speaker::Frontier;

type Case = (&'static str, fn(&mut Pacing, Instant));

fn level(started: Option<u32>, finished: Option<u32>) -> Frontier {
    Frontier {
        run: RunId(1),
        started: started.map(SegmentId),
        finished: finished.map(SegmentId),
        silent: false,
        heard: false,
    }
}

/// A spoken run that received "One. Two. " (10 bytes) and announced both sentences at `t0`.
fn spoken(t0: Instant) -> Pacing {
    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.text(5, t0);
    pacing.segment(SegmentId(0), 5, t0);
    pacing.text(10, t0);
    pacing.segment(SegmentId(1), 10, t0);
    pacing
}

fn ms(t0: Instant, ms: u64) -> Instant {
    t0 + Duration::from_millis(ms)
}

#[test]
fn text_shows_as_playback_reaches_each_segment() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    assert_eq!(pacing.revealed(), 0);
    let mut shown = Vec::new();
    for (started, finished) in [(Some(0), None), (Some(0), Some(0)), (Some(1), Some(0))] {
        pacing.frontier(level(started, finished), ms(t0, 100));
        shown.push(pacing.revealed());
    }
    assert_eq!(shown, [5, 5, 10]);
    pacing.text(14, ms(t0, 200));
    assert_eq!(pacing.revealed(), 10, "text past the reached segment waits");
}

#[test]
fn a_segment_with_no_audio_is_passed_over_and_pacing_goes_on() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(None, Some(0)), ms(t0, 100));
    assert_eq!(
        (pacing.revealed(), pacing.deadline()),
        (5, Some(ms(t0, 1_000)))
    );
}

#[test]
fn text_before_speech_opens_the_run_and_a_late_speech_cannot_hide_it() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.text(5, t0);
    pacing.spoken();
    pacing.text(9, t0);
    pacing.segment(SegmentId(0), 9, t0);
    assert_eq!((pacing.revealed(), pacing.deadline()), (9, None));
}

#[test]
fn a_level_before_pacing_is_remembered_and_applied() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.frontier(level(Some(0), None), t0);
    pacing.spoken();
    pacing.text(5, t0);
    pacing.segment(SegmentId(0), 5, t0);
    assert_eq!(pacing.revealed(), 5);
}

#[test]
fn every_fail_open_shows_all_received_and_stays_open() {
    let t0 = Instant::now();
    let cases: [Case; 7] = [
        ("the run's data ended", |p, _| p.ended()),
        ("speech stopped", |p, _| p.stopped()),
        ("silent playback", |p, t0| {
            p.frontier(
                Frontier {
                    silent: true,
                    ..level(None, None)
                },
                t0,
            );
        }),
        ("a segment out of order", |p, t0| {
            p.segment(SegmentId(1), 10, t0);
        }),
        ("an end past the text received", |p, t0| {
            p.segment(SegmentId(2), 11, t0);
        }),
        ("an end before the last", |p, t0| {
            p.segment(SegmentId(2), 9, t0);
        }),
        ("a second speech", |p, _| p.spoken()),
    ];
    for (why, fail) in cases {
        let mut pacing = spoken(t0);
        fail(&mut pacing, t0);
        pacing.text(12, t0);
        pacing.frontier(level(Some(0), None), t0);
        pacing.segment(SegmentId(2), 12, t0);
        assert_eq!((pacing.revealed(), pacing.deadline()), (12, None), "{why}");
    }
}

#[test]
fn a_stop_before_the_first_frame_still_wins() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.stopped();
    pacing.spoken();
    pacing.text(5, t0);
    assert_eq!(pacing.revealed(), 5);
}

#[test]
fn late_speech_opens_one_second_after_its_segment_waits_on_an_idle_voice() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(0), None), ms(t0, 200));
    assert_eq!(pacing.deadline(), Some(ms(t0, 200 + 32_000)), "playing");
    pacing.frontier(level(Some(0), Some(0)), ms(t0, 1_500));
    assert_eq!(pacing.deadline(), Some(ms(t0, 2_500)), "idle at 1.5 s");
    pacing.tick(ms(t0, 2_499));
    assert_eq!(pacing.revealed(), 5);
    pacing.tick(ms(t0, 2_500));
    assert_eq!(pacing.revealed(), 10);
}

#[test]
fn a_hidden_byte_waits_at_most_three_seconds_of_idle_voice() {
    // Half a sentence arrives at 0 s, its segment at 2.9 s, and no sound comes: open at 3 s.
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.text(4, t0);
    pacing.text(9, ms(t0, 1_000));
    assert_eq!(pacing.deadline(), Some(ms(t0, 3_000)));
    pacing.segment(SegmentId(0), 9, ms(t0, 2_900));
    assert_eq!(pacing.deadline(), Some(ms(t0, 3_000)));
    pacing.tick(ms(t0, 3_000));
    assert_eq!(pacing.revealed(), 9);
}

#[test]
fn a_segment_that_starts_and_ends_between_two_reads_still_restarts_the_idle_clocks() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(0), Some(0)), ms(t0, 2_000));
    assert_eq!(pacing.deadline(), Some(ms(t0, 3_000)));
}

#[test]
fn a_started_segment_that_ends_nothing_for_32_seconds_opens_the_run() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(0), None), t0);
    pacing.tick(ms(t0, 31_999));
    assert_eq!(pacing.revealed(), 5);
    pacing.tick(ms(t0, 32_000));
    assert_eq!(pacing.revealed(), 10);
}

#[test]
fn an_idle_run_with_nothing_hidden_arms_nothing() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(1), Some(1)), t0);
    assert_eq!((pacing.revealed(), pacing.deadline()), (10, None));
}

mod ingress {
    use std::time::{Duration, Instant};

    use kumochi_protocol::message::{DataToShell, Phase, RunId, SegmentId, ThreadId};

    use super::level;
    use crate::runs::Runs;

    const RUN: RunId = RunId(1);
    type Stop = (&'static str, fn(&mut Runs));

    fn shown(runs: &Runs) -> &str {
        runs.shown().expect("the run shows").part(0).0
    }

    /// A spoken run that received "One. Two." and announced its first sentence.
    fn spoken() -> Runs {
        spoken_in(Runs::for_chat_history())
    }

    fn spoken_in(mut runs: Runs) -> Runs {
        runs.apply_state(RUN, ThreadId(1), Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech {
                run: RUN,
                spoken: true,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "One. ".into(),
            },
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(0),
                text_end: 5,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "Two.".into(),
            },
        ] {
            runs.apply_data(message, 1);
        }
        runs
    }

    #[test]
    fn a_spoken_reply_shows_each_sentence_as_playback_reaches_it() {
        let mut runs = spoken();
        assert_eq!(shown(&runs), "");
        runs.frontier(level(Some(0), None), Instant::now());
        assert_eq!(shown(&runs), "One. ");
        runs.apply_data(DataToShell::RunEnd { run: RUN }, 1);
        assert_eq!(shown(&runs), "One. Two.");
    }

    #[test]
    fn a_segment_end_inside_a_character_shows_the_text_before_it() {
        let mut runs = Runs::for_chat_history();
        runs.apply_state(RUN, ThreadId(1), Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech {
                run: RUN,
                spoken: true,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "Café".into(),
            },
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(0),
                text_end: 4,
            },
        ] {
            runs.apply_data(message, 1);
        }
        runs.frontier(level(Some(0), None), Instant::now());
        assert_eq!(shown(&runs), "Caf");
    }

    #[test]
    fn an_unspoken_reply_streams_as_before() {
        let mut runs = Runs::for_chat_history();
        runs.apply_state(RUN, ThreadId(1), Phase::Answering, None);
        runs.apply_data(
            DataToShell::AssistantText {
                run: RUN,
                delta: "One.".into(),
            },
            1,
        );
        assert_eq!((shown(&runs), runs.pace_deadline()), ("One.", None));
    }

    #[test]
    fn every_stop_and_the_lost_link_show_all_received() {
        let stops: [Stop; 7] = [
            ("Esc", |runs| drop(runs.stop())),
            ("Esc on its own speech", |runs| {
                drop(runs.stop_owned(crate::runs::RunTail {
                    run: RUN,
                    thread: ThreadId(1),
                    control_closed: false,
                    data_ended: false,
                }));
            }),
            ("no more segments", |runs| {
                runs.apply_data(
                    DataToShell::ReplySpeech {
                        run: RUN,
                        spoken: false,
                    },
                    1,
                );
            }),
            ("the worker stopped playing", |runs| {
                runs.frontier(
                    crate::speaker::Frontier {
                        silent: true,
                        ..level(None, None)
                    },
                    Instant::now(),
                );
            }),
            ("a hold over the run", |runs| drop(runs.fence_run(RUN))),
            ("the brain revoked speech", |runs| runs.speech_stopped(RUN)),
            ("the hidden text stalled", |runs| {
                runs.pace(Instant::now() + Duration::from_secs(4));
            }),
        ];
        for (why, stop) in stops {
            let mut runs = spoken();
            stop(&mut runs);
            assert_eq!(shown(&runs), "One. Two.", "{why}");
        }
        // Chat's preview goes with the link and history reads again; the presence keeps it.
        let mut runs = spoken_in(Runs::default());
        runs.disconnected();
        assert_eq!(shown(&runs), "One. Two.", "the link is lost");
    }
}
