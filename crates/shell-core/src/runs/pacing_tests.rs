use std::time::{Duration, Instant};

use kumochi_protocol::message::{RunId, SegmentId};

use super::Pacing;
use crate::speaker::{Frontier, SEGMENT_WORDS};

type Case = (&'static str, fn(&mut Pacing, Instant));

fn level(started: Option<u32>, finished: Option<u32>) -> Frontier {
    level_with(started, finished, &[])
}

fn level_with(started: Option<u32>, finished: Option<u32>, unspoken: &[u32]) -> Frontier {
    let mut bits = [0; SEGMENT_WORDS];
    for &id in unspoken {
        let id = usize::try_from(id).expect("test segment id");
        bits[id / 64] |= 1_u64 << (id % 64);
    }
    Frontier {
        run: RunId(1),
        started: started.map(SegmentId),
        finished: finished.map(SegmentId),
        silent: false,
        heard: false,
        unspoken: bits,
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
    pacing.frontier(level_with(None, Some(0), &[0]), ms(t0, 100));
    assert_eq!(
        (pacing.revealed(), pacing.deadline()),
        (5, Some(ms(t0, 500)))
    );
    assert_eq!(pacing.unspoken().collect::<Vec<_>>(), vec![0..5]);
}

#[test]
fn an_ordinary_gap_has_no_unspoken_text() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(0), None), ms(t0, 100));
    pacing.frontier(level(Some(0), Some(0)), ms(t0, 200));
    assert_eq!(
        pacing.unspoken().collect::<Vec<_>>(),
        Vec::<std::ops::Range<usize>>::new()
    );
}

#[test]
fn a_silent_segment_stays_unspoken_when_later_speech_starts() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    // Segment 0 had no audio, and segment 1 is already presented before the first read.
    pacing.frontier(level_with(Some(1), Some(0), &[0]), ms(t0, 100));
    assert_eq!(pacing.revealed(), 10);
    assert_eq!(pacing.unspoken().collect::<Vec<_>>(), vec![0..5]);
    pacing.frontier(level_with(Some(1), Some(1), &[0]), ms(t0, 200));
    assert_eq!(
        pacing.unspoken().collect::<Vec<_>>(),
        vec![0..5],
        "finishing the audible segment adds nothing"
    );
}

#[test]
fn mixed_skips_name_only_their_own_text() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    for (id, end) in [(0, 5), (1, 10), (2, 15)] {
        pacing.text(end, t0);
        pacing.segment(SegmentId(id), u32::try_from(end).expect("test end"), t0);
    }
    pacing.frontier(level_with(Some(1), Some(2), &[0, 2]), t0);
    assert_eq!(pacing.unspoken().collect::<Vec<_>>(), [0..5, 10..15]);
}

#[test]
fn a_zero_length_silent_segment_names_nothing() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.text(5, t0);
    pacing.segment(SegmentId(0), 5, t0);
    pacing.segment(SegmentId(1), 5, t0);
    pacing.frontier(level_with(Some(0), Some(1), &[1]), t0);
    assert_eq!(
        pacing.unspoken().collect::<Vec<_>>(),
        Vec::<std::ops::Range<usize>>::new()
    );
}

#[test]
fn name_state_only_carries_announced_unspoken_segments() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.frontier(level_with(None, Some(0), &[0, 7]), t0);
    assert_eq!(pacing.name_state(), ([0; SEGMENT_WORDS], 0));
    pacing.text(5, t0);
    pacing.segment(SegmentId(0), 5, t0);
    let (bits, ends) = pacing.name_state();
    assert_eq!(ends, 1);
    assert_eq!(
        bits,
        [1, 0, 0, 0],
        "an unannounced segment adds no fingerprint"
    );
}

/// A drawing narration line is added to the reply without a `ReplySegment`. The next text
/// segment's announced end covers the line and its own text, so no bit can name the line alone.
/// shortcut: naming it needs a wire-level range for unsegmented text, which this correction does
/// not add; the line stays hidden while the run is paced.
#[test]
fn an_unsegmented_prefix_has_no_range_of_its_own() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.text(12, t0);
    pacing.segment(SegmentId(0), 12, t0);
    pacing.frontier(level(Some(0), Some(0)), t0);
    assert_eq!(pacing.revealed(), 12);
    assert_eq!(
        pacing.unspoken().collect::<Vec<_>>(),
        Vec::<std::ops::Range<usize>>::new()
    );
}

#[test]
fn unspoken_bits_wait_for_their_segment_end() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.text(10, t0);
    pacing.frontier(level_with(Some(1), Some(1), &[1]), t0);
    assert_eq!(
        pacing.unspoken().collect::<Vec<_>>(),
        Vec::<std::ops::Range<usize>>::new()
    );
    pacing.segment(SegmentId(0), 5, t0);
    pacing.segment(SegmentId(1), 10, t0);
    assert_eq!(pacing.unspoken().collect::<Vec<_>>(), vec![5..10]);
}

#[test]
fn unspoken_bits_before_pacing_are_remembered() {
    let t0 = Instant::now();
    let mut pacing = Pacing::default();
    pacing.frontier(level_with(None, Some(0), &[0]), t0);
    pacing.spoken();
    pacing.text(5, t0);
    pacing.segment(SegmentId(0), 5, t0);
    assert_eq!(pacing.unspoken().collect::<Vec<_>>(), vec![0..5]);
}

#[test]
fn an_end_before_the_frontier_poll_names_the_whole_reply() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.ended();
    pacing.frontier(level_with(Some(1), Some(1), &[0, 1]), t0);
    assert!(!pacing.paced());
    assert_eq!(
        pacing.unspoken().collect::<Vec<_>>(),
        Vec::<std::ops::Range<usize>>::new()
    );
    assert_eq!(pacing.revealed(), 10);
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
fn late_speech_opens_half_a_second_after_its_segment_waits_on_an_idle_voice() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(0), None), ms(t0, 200));
    assert_eq!(pacing.deadline(), Some(ms(t0, 200 + 32_000)), "playing");
    pacing.frontier(level(Some(0), Some(0)), ms(t0, 1_500));
    assert_eq!(pacing.deadline(), Some(ms(t0, 2_000)), "idle at 1.5 s");
    pacing.tick(ms(t0, 1_999));
    assert_eq!(pacing.revealed(), 5);
    pacing.tick(ms(t0, 2_000));
    assert_eq!(pacing.revealed(), 10);
}

#[test]
fn a_replacement_voice_can_still_pace_the_reply_up_to_the_hidden_text_limit() {
    let t0 = Instant::now();
    let mut sounded = spoken(t0);
    let mut silent = sounded.clone();
    for pacing in [&mut sounded, &mut silent] {
        pacing.tick(ms(t0, 2_999));
        assert_eq!((pacing.revealed(), pacing.paced()), (0, true));
    }
    sounded.frontier(level(Some(0), None), ms(t0, 2_999));
    sounded.tick(ms(t0, 3_000));
    assert_eq!((sounded.revealed(), sounded.paced()), (5, true));
    silent.tick(ms(t0, 3_000));
    assert_eq!((silent.revealed(), silent.paced()), (10, false));
    silent.frontier(level(Some(0), None), ms(t0, 3_001));
    assert_eq!(silent.revealed(), 10, "the voice catches up");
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
    assert_eq!(pacing.deadline(), Some(ms(t0, 2_500)));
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

/// The voice pauses 0.5 s with a sentence waiting, which opens the run, and then goes on.
fn late(t0: Instant) -> Pacing {
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(0), None), t0);
    pacing.frontier(level(Some(0), Some(0)), ms(t0, 1_000));
    pacing.tick(ms(t0, 1_500));
    pacing
}

/// What Chat shows of a run a late voice opened stays all of it, whatever the voice then does.
/// Mutations: pace the run again at the next sentence; name what the voice skips once open.
#[test]
fn a_run_a_late_voice_opened_shows_everything_from_then_on() {
    let t0 = Instant::now();
    let mut pacing = late(t0);
    let chat = |pacing: &Pacing| {
        let named = pacing.unspoken().count();
        assert_eq!((pacing.paced(), named), (false, 0));
        assert_eq!(pacing.name_state(), ([0; SEGMENT_WORDS], 0));
        assert_eq!(pacing.deadline(), None);
        pacing.revealed()
    };
    assert_eq!(chat(&pacing), 10);
    pacing.text(20, ms(t0, 1_600));
    assert_eq!(chat(&pacing), 20, "text shows as it comes");
    pacing.unsegmented(10..20, "");
    pacing.text(30, ms(t0, 1_600));
    pacing.segment(SegmentId(2), 30, ms(t0, 1_600));
    assert_eq!(chat(&pacing), 30);
    for (started, finished, unspoken) in [(1, 0, &[][..]), (1, 2, &[2])] {
        let level = level_with(Some(started), Some(finished), unspoken);
        pacing.frontier(level, ms(t0, 1_700));
        assert_eq!(chat(&pacing), 30);
    }
}

/// Mutation: stop following the voice, or its sentences, once the run is open.
#[test]
fn the_sentence_being_said_is_followed_past_a_late_voice() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    assert_eq!(pacing.saying(), None, "before the first sound");
    pacing.frontier(level(Some(0), Some(0)), t0);
    assert_eq!(pacing.saying(), Some(0..5), "through the gap after it");
    let mut pacing = late(t0);
    assert_eq!(pacing.saying(), Some(0..5), "no further than the voice");
    pacing.frontier(level(Some(1), Some(0)), ms(t0, 1_600));
    assert_eq!(pacing.saying(), Some(5..10));
    pacing.text(14, ms(t0, 1_700));
    pacing.segment(SegmentId(2), 14, ms(t0, 1_700));
    pacing.ended();
    pacing.frontier(level(Some(2), Some(1)), ms(t0, 1_800));
    assert_eq!(pacing.saying(), Some(10..14), "one announced since");
}

/// Mutations: keep the last sentence for a drawing's line; start a sentence at the silent line
/// before it; go on after a stop or a hint that can't be true.
#[test]
fn only_a_sentence_of_the_reply_is_being_said() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.text(18, t0);
    pacing.unsegmented(10..18, "");
    pacing.text(23, t0);
    pacing.segment(SegmentId(3), 23, t0);
    pacing.frontier(level(Some(2), Some(1)), t0);
    assert_eq!(pacing.saying(), None, "a drawing's line isn't in the reply");
    pacing.frontier(level(Some(3), Some(2)), t0);
    assert_eq!(pacing.saying(), Some(18..23));
    let ends: [Case; 2] = [
        ("stopped", |pacing, _| pacing.stopped()),
        ("a wrong hint", |pacing, now| {
            pacing.segment(SegmentId(4), 99, now);
        }),
    ];
    for (name, end) in ends {
        let mut pacing = pacing.clone();
        end(&mut pacing, t0);
        assert_eq!(pacing.saying(), None, "{name}");
        pacing.frontier(level(Some(4), Some(3)), t0);
        assert_eq!(pacing.saying(), None, "{name}, for good");
    }
}

#[test]
fn an_idle_run_with_nothing_hidden_arms_nothing() {
    let t0 = Instant::now();
    let mut pacing = spoken(t0);
    pacing.frontier(level(Some(1), Some(1)), t0);
    assert_eq!((pacing.revealed(), pacing.deadline()), (10, None));
}

#[test]
fn silent_line_hints_are_ordered_bounded_and_do_not_advance_reveal() {
    use kumochi_protocol::message::MAX_DRAW_STEPS_PER_RUN;

    let now = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    for end in 1..=MAX_DRAW_STEPS_PER_RUN {
        pacing.text(end, now);
        let end = u32::try_from(end).unwrap();
        pacing.unsegmented(end - 1..end, "");
        assert!(pacing.paced());
    }
    assert_eq!(
        (pacing.revealed(), pacing.deadline()),
        (0, Some(ms(now, 3000)))
    );
    assert_eq!(pacing.unspoken().next(), None);
    pacing.text(65, now);
    pacing.unsegmented(64..65, "");
    assert_eq!((pacing.paced(), pacing.revealed()), (false, 65));
}

#[test]
fn malformed_silent_line_hints_fail_open() {
    let now = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.text(2, now);
    pacing.segment(SegmentId(0), 2, now);
    pacing.text(6, now);
    let mut overlaps_segment = pacing.clone();
    overlaps_segment.unsegmented(0..6, "é猫a");
    assert_eq!(
        (overlaps_segment.paced(), overlaps_segment.revealed()),
        (false, 6)
    );
    pacing.unsegmented(2..6, "é猫a");
    assert!(pacing.paced());
    let mut duplicate = pacing.clone();
    duplicate.unsegmented(2..6, "é猫a");
    assert!(!duplicate.paced());
    pacing.segment(SegmentId(1), 6, now);
    assert!(
        !pacing.paced(),
        "a covering segment must end past the marker"
    );

    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.text(6, now);
    for (bad, why) in [
        (3..6, "start inside a character"),
        (0..5, "end before the delivered text"),
        (0..7, "end past the delivered text"),
        (6..6, "empty"),
        (std::ops::Range { start: 7, end: 6 }, "backward"),
    ] {
        let mut copy = pacing.clone();
        copy.unsegmented(bad, "é猫a");
        assert_eq!((copy.paced(), copy.revealed()), (false, 6), "{why}");
    }
}

#[test]
fn the_segment_cap_opens_the_received_text() {
    use kumochi_protocol::message::MAX_SEGMENTS_PER_RUN;

    let now = Instant::now();
    let mut pacing = spoken(now);
    pacing.segment(SegmentId(MAX_SEGMENTS_PER_RUN - 1), 10, now);
    assert!(pacing.paced());
    pacing.text(11, now);
    pacing.segment(SegmentId(MAX_SEGMENTS_PER_RUN), 11, now);
    assert_eq!((pacing.paced(), pacing.revealed()), (false, 11));
}

#[test]
fn audible_segments_do_not_join_separate_silent_lines() {
    let now = Instant::now();
    let mut pacing = Pacing::default();
    pacing.spoken();
    pacing.text(2, now);
    pacing.unsegmented(0..2, "é");
    pacing.text(5, now);
    pacing.segment(SegmentId(0), 5, now);
    pacing.text(7, now);
    pacing.unsegmented(5..7, "éGo.é");
    pacing.text(8, now);
    pacing.segment(SegmentId(2), 8, now);
    pacing.frontier(level(Some(2), Some(2)), now);
    assert_eq!(pacing.unspoken().collect::<Vec<_>>(), [0..2, 5..7]);
}

mod ingress {
    use std::time::{Duration, Instant};

    use kumochi_protocol::message::{DataToShell, Phase, RunId, SegmentId, ThreadId, Work};

    use super::{level, level_with};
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
    fn a_silent_drawing_prefix_is_named_without_the_audible_suffix() {
        let mut runs = Runs::for_chat_history();
        let mut line = "猫".repeat(341);
        line.push('é');
        for message in [
            DataToShell::ReplySpeech {
                run: RUN,
                spoken: true,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: line.clone().into(),
            },
            DataToShell::ReplyUnsegmented {
                run: RUN,
                text_start: 0,
                text_end: 1025,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "\n\nGo.".into(),
            },
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(0),
                text_end: 1030,
            },
        ] {
            assert_eq!(runs.apply_data(message, 1), 0);
        }
        assert_eq!(
            runs.apply_state(RUN, ThreadId(1), Phase::Answering, None)
                .credit,
            5
        );
        assert_eq!(shown(&runs), "");
        runs.frontier(
            crate::speaker::Frontier {
                heard: true,
                ..level(Some(0), Some(0))
            },
            Instant::now(),
        );
        let view = runs.shown().unwrap();
        assert!(view.pacing.paced());
        assert_eq!(view.part(0).0, format!("{line}\n\nGo."));
        assert_eq!(view.part(0).0.len(), 1030);
        let named = view.unspoken(0).collect::<Vec<_>>();
        runs.speech_stopped(RUN);
        assert!(!runs.shown().unwrap().pacing.paced());
        assert_eq!(shown(&runs).len(), 1030);
        assert_eq!(named, std::slice::from_ref(&(0..1025)));
    }

    #[test]
    fn a_skipped_segment_cannot_hide_a_valid_line_with_a_mid_character_start() {
        let mut runs = Runs::for_chat_history();
        runs.apply_state(RUN, ThreadId(1), Phase::Answering, None);
        let line = format!("\n\n{}é", "猫".repeat(341));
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
            assert_eq!(runs.apply_data(message, 1), 1);
        }
        runs.frontier(level(Some(0), None), Instant::now());
        assert_eq!(shown(&runs), "Caf");
        runs.frontier(
            crate::speaker::Frontier {
                unspoken: [2, 0, 0, 0],
                ..level(Some(0), Some(1))
            },
            Instant::now(),
        );
        for message in [
            DataToShell::AssistantText {
                run: RUN,
                delta: line.clone().into(),
            },
            DataToShell::ReplyUnsegmented {
                run: RUN,
                text_start: 5,
                text_end: 1032,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "\n\nGo.".into(),
            },
        ] {
            assert_eq!(runs.apply_data(message, 1), 1);
        }
        assert_eq!(shown(&runs), "Caf");
        runs.apply_data(
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(1),
                text_end: 1037,
            },
            1,
        );
        let view = runs.shown().unwrap();
        assert!(view.pacing.paced());
        assert_eq!(view.part(0).0, format!("Café{line}\n\nGo."));
        assert_eq!(
            view.unspoken(0).collect::<Vec<_>>(),
            std::slice::from_ref(&(5..1037))
        );
    }

    #[test]
    fn a_silent_line_is_rebased_and_clipped_to_its_retained_part() {
        use kumochi_protocol::message::{MAX_PAGE_BYTES, Tool, Work};

        let mut runs = Runs::for_chat_history();
        runs.apply_state(RUN, ThreadId(1), Phase::Answering, None);
        let split = MAX_PAGE_BYTES - 4;
        let start = u32::try_from(split).unwrap();
        for message in [
            DataToShell::ReplySpeech {
                run: RUN,
                spoken: true,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "p".repeat(split).into(),
            },
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(0),
                text_end: start,
            },
            DataToShell::Work {
                run: RUN,
                work: Work::CallStarted {
                    call: 0,
                    tool: Tool::Draw,
                },
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "é猫".into(),
            },
            DataToShell::ReplyUnsegmented {
                run: RUN,
                text_start: start,
                text_end: start + 5,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "\n\nGo.".into(),
            },
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(1),
                text_end: start + 10,
            },
        ] {
            runs.apply_data(message, 1);
        }
        runs.frontier(level(Some(1), Some(1)), Instant::now());
        let view = runs.shown().unwrap();
        assert!(view.pacing.paced());
        assert_eq!(view.part(1), ("é", true));
        assert_eq!(view.unspoken(0).next(), None);
        assert_eq!(
            view.unspoken(1).collect::<Vec<_>>(),
            std::slice::from_ref(&(0..2))
        );
    }

    #[test]
    fn an_unspoken_segment_names_only_its_part_after_work() {
        let mut runs = Runs::for_chat_history();
        runs.apply_state(RUN, ThreadId(1), Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech {
                run: RUN,
                spoken: true,
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "First. ".into(),
            },
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(0),
                text_end: 7,
            },
            DataToShell::Work {
                run: RUN,
                work: Work::Note("Drawing".into()),
            },
            DataToShell::AssistantText {
                run: RUN,
                delta: "Second.".into(),
            },
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(1),
                text_end: 14,
            },
        ] {
            runs.apply_data(message, 1);
        }
        runs.frontier(level_with(Some(1), Some(1), &[1]), Instant::now());
        let shown = runs.shown().expect("the run shows");
        assert!(shown.pacing.paced());
        assert_eq!((shown.part(0).0, shown.part(1).0), ("First. ", "Second."));
        assert_eq!(shown.unspoken(0).next(), None);
        let mut after = shown.unspoken(1);
        assert_eq!(after.next(), Some(0..7));
        assert_eq!(after.next(), None);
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
        runs.apply_data(
            DataToShell::ReplySegment {
                run: RUN,
                segment: SegmentId(1),
                text_end: 5,
            },
            1,
        );
        runs.frontier(level_with(Some(1), Some(0), &[0]), Instant::now());
        let shown = runs.shown().expect("the reply is shown");
        assert!(shown.pacing.paced());
        assert_eq!(shown.part(0).0, "Café");
        assert_eq!(shown.unspoken(0).next(), Some(0..3));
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
