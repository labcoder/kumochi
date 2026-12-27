use std::fs;

use kumochi_protocol::constants::{
    DRAW_ONSET_STAMPS_FILE, DRAW_PAINT_STAMPS_FILE, DRAW_REST_STAMPS_FILE,
    LIVE_CHATGPT_TEXT_STAMPS_FILE,
};

use super::{BrainStep, DrawKey, Shell, Spoken, onsets, paints, parse, report};
use crate::gate::draw_timing::skew::{Display, FILE};
use crate::scratch;

const RECEIPT: &str = concat!(
    "ready 17 1 20\n",
    "draw 17 9 11 0 150 100 110 130 140 155 158\n",
    "draw 17 9 11 1 15 100 120 135 145 160 165\n",
    "draw 17 9 11 2 23 100 122 136 146 170 175\n",
    "draw 17 9 11 3 31 100 124 138 147 180 185\n",
    "final 17 0 0 190\n",
);

#[test]
fn brain_receipt_joins_the_exact_one_call_and_four_keys() {
    let (steps, spoken, lost) = parse(RECEIPT, 17).unwrap();
    assert_eq!(steps.len(), 4);
    assert_eq!(spoken, []);
    assert_eq!(lost, 0);
    assert_eq!(
        steps[0],
        BrainStep {
            key: DrawKey {
                run: 9,
                scene: 11,
                index: 0
            },
            bytes: 150,
            call: 100,
            first: 110,
            close: 130,
            durable: 140,
            pipe: 155,
            shown: 158,
        }
    );
    assert_eq!(
        steps[3].key,
        DrawKey {
            run: 9,
            scene: 11,
            index: 3
        }
    );
    assert_eq!(steps[3].pipe, 180);
    assert_eq!(steps[3].shown, 185);
    assert_eq!(
        parse(RECEIPT, 18).unwrap_err().to_string(),
        "invalid brain draw ready stamp"
    );
    assert_eq!(
        parse(&RECEIPT.replace("ready 17 1 20", "ready 17 1 101"), 17)
            .unwrap_err()
            .to_string(),
        "invalid brain draw step identity or clock order"
    );
    assert_eq!(
        parse(&RECEIPT.replace("9 11 2", "9 12 2"), 17)
            .unwrap_err()
            .to_string(),
        "brain draw steps changed owner, call, or clock order"
    );
    assert_eq!(
        parse(&RECEIPT.replace("11 2 23", "11 1 23"), 17)
            .unwrap_err()
            .to_string(),
        "invalid brain draw step identity or clock order"
    );
    assert_eq!(
        parse(&RECEIPT.replace("136 146", "136 132"), 17)
            .unwrap_err()
            .to_string(),
        "invalid brain draw step identity or clock order"
    );
    assert_eq!(
        parse(&RECEIPT.replace("final 17 0 0", "final 17 1 0"), 17)
            .unwrap_err()
            .to_string(),
        "invalid or nonterminal brain draw final stamp"
    );
    assert_eq!(
        parse(RECEIPT.trim_end(), 17).unwrap_err().to_string(),
        "truncated brain draw receipt"
    );
    assert_eq!(
        parse(&format!("{RECEIPT}ready 17 1 191\n"), 17)
            .unwrap_err()
            .to_string(),
        "invalid or nonterminal brain draw final stamp"
    );
}

#[test]
fn each_step_is_shown_after_its_pipe_commit_and_before_the_next_step_and_the_end() {
    assert_eq!(parse(RECEIPT, 17).unwrap().0[2].shown, 175);
    for (from, to, expected) in [
        (
            "170 175",
            "170 169",
            "invalid brain draw step identity or clock order",
        ),
        (
            "170 175",
            "170 186",
            "brain draw steps changed owner, call, or clock order",
        ),
        (
            "final 17 0 0 190",
            "final 17 0 0 184",
            "invalid or nonterminal brain draw final stamp",
        ),
        (" 180 185", " 180", "invalid brain draw row fields"),
    ] {
        assert_eq!(
            parse(&RECEIPT.replace(from, to), 17)
                .unwrap_err()
                .to_string(),
            expected,
            "{to}"
        );
    }
}

const SPOKEN_RECEIPT: &str = concat!(
    "ready 17 1 20\n",
    "draw 17 9 11 0 150 100 110 130 140 155 158\n",
    "draw 17 9 11 1 15 100 120 135 145 160 165\n",
    "draw 17 9 11 2 23 100 122 136 146 170 175\n",
    "draw 17 9 11 3 31 100 124 138 147 180 185\n",
    "speech 17 9 0 2400 48000\n",
    "speech 17 9 1 0 48000\n",
    "speech 17 9 2 960 48000\n",
    "final 17 0 0 190\n",
);

#[test]
fn brain_speech_rows_name_each_timing_segment_once_in_order() {
    let (_, spoken, lost) = parse(SPOKEN_RECEIPT, 17).unwrap();
    assert_eq!(lost, 0);
    let (_, partial, lost) = parse(
        &SPOKEN_RECEIPT.replace("speech 17 9 2 960 48000\n", "speech_lost 17 2\n"),
        17,
    )
    .unwrap();
    assert_eq!((partial.len(), lost), (2, 2));
    assert_eq!(
        spoken,
        [
            Spoken {
                samples: 2_400,
                rate: 48_000
            },
            Spoken {
                samples: 0,
                rate: 48_000
            },
            Spoken {
                samples: 960,
                rate: 48_000
            },
        ]
    );
    let fourth = SPOKEN_RECEIPT.replace("final", "speech 17 9 3 1 48000\nfinal");
    for (receipt, expected) in [
        (fourth, "too many brain speech rows"),
        (
            SPOKEN_RECEIPT.replace("speech 17 9 1", "speech 17 9 2"),
            "invalid brain speech row",
        ),
        (
            SPOKEN_RECEIPT.replace("speech 17 9 0", "speech 18 9 0"),
            "invalid brain speech row",
        ),
        (
            SPOKEN_RECEIPT.replace("speech 17 9 0", "speech 17 8 0"),
            "invalid brain speech row",
        ),
        (
            SPOKEN_RECEIPT.replace("960 48000", "960 0"),
            "invalid brain speech row",
        ),
        (
            SPOKEN_RECEIPT.replace("960 48000", "960"),
            "invalid brain draw row fields",
        ),
        (
            SPOKEN_RECEIPT.replace("2400", "-2400"),
            "invalid brain draw row fields",
        ),
        (
            SPOKEN_RECEIPT.replace("final 17 0 0 190\n", ""),
            "missing or invalid brain draw row",
        ),
        (
            SPOKEN_RECEIPT.replace("final", "speech_lost 17 0\nfinal"),
            "invalid brain speech loss row",
        ),
        (
            SPOKEN_RECEIPT.replace("final", "speech_lost 18 1\nfinal"),
            "invalid brain speech loss row",
        ),
        (
            SPOKEN_RECEIPT.replace("final", "speech_lost 17\nfinal"),
            "invalid brain draw row fields",
        ),
        (
            SPOKEN_RECEIPT.replace("final", "speech_lost 17 1\nspeech_lost 17 1\nfinal"),
            "unexpected brain draw row kind",
        ),
    ] {
        assert_eq!(
            parse(&receipt, 17).unwrap_err().to_string(),
            expected,
            "{receipt}"
        );
    }
}

#[test]
fn draw_trial_refuses_to_copy_a_receipt_from_another_brain() {
    let dir = scratch::dir("draw-wrong-brain");
    let source = dir.join("source.stamps");
    fs::write(&source, RECEIPT).unwrap();
    let shell = Shell {
        paints: &dir.join(DRAW_PAINT_STAMPS_FILE),
        pid: 42,
        frequency: 1000,
    };
    let error = report(&dir, &source, 18, shell, None).unwrap_err();
    assert_eq!(error.to_string(), "invalid brain draw ready stamp");
    assert!(!dir.join(LIVE_CHATGPT_TEXT_STAMPS_FILE).exists());
    assert!(!dir.join("draw-timing.txt").exists());
}

/// Shell 42's stamps for `RECEIPT`'s steps: accepted at 157, 163, 174 and 185, each that many
/// microseconds after its frame was presented, so painted at 156, 163, 172 and 182 at 1 kHz.
const PAINTS: &str = concat!(
    "paint 42 9 11 0 157 1000\n",
    "paint 42 9 11 1 163 0\n",
    "paint 42 9 11 2 174 2000\n",
    "paint 42 9 11 3 185 3000\n",
);

const REST: &str = concat!(
    "rest 42 9 11 0 155 156 other 0 0 0 0 0\n",
    "rest 42 9 11 1 160 161 frame 1 800 300 500 100\n",
    "rest 42 9 11 2 170 170 frame 0 0 0 0 0\n",
    "rest 42 9 11 3 180 182 watchdog 1 1200 0 0 0\n",
);

#[test]
fn a_bad_rest_sidecar_cannot_publish_a_painted_trial() {
    const WRONG_STEP: &str = "shell rest stamp names another shell or step";
    const CLOCK_ORDER: &str = "invalid shell rest clock order";
    const WATCHDOG_AGES: &str = "invalid shell watchdog ages";
    const ROUTE_AGES: &str = "invalid shell rest route or frame ages";
    const INTEGER: &str = "invalid integer";
    const TRUNCATED: &str = "truncated shell rest stamps";

    let input = scratch::dir("rest-input");
    let output = scratch::dir("rest-output");
    let source = input.join("source.stamps");
    let painted = input.join(DRAW_PAINT_STAMPS_FILE);
    let rest = input.join(DRAW_REST_STAMPS_FILE);
    fs::write(&source, RECEIPT).unwrap();
    fs::write(&painted, PAINTS).unwrap();
    let shell = Shell {
        paints: &painted,
        pid: 42,
        frequency: 1000,
    };
    let run = || report(&output, &source, 17, shell, None);
    fs::write(&rest, REST.replace("9 11 0", "9 12 0")).unwrap();
    assert_eq!(run().unwrap_err().to_string(), WRONG_STEP);
    let (first, tail) = REST.split_once('\n').unwrap();
    let (prefix, _) = REST.trim_end().rsplit_once('\n').unwrap();
    for (invalid, expected) in [
        (format!("{tail}{first}\n"), WRONG_STEP),
        (format!("{prefix}\n"), "missing shell rest stamp"),
        (REST.replace("42 9 11 1", "43 9 11 1"), WRONG_STEP),
        (REST.replace("9 11 2", "8 11 2"), WRONG_STEP),
        (REST.replace("11 3", "11 2"), WRONG_STEP),
        (REST.replace("155 156", "154 156"), CLOCK_ORDER),
        (REST.replace("160 161", "162 161"), CLOCK_ORDER),
        (REST.replace("180 182", "180 183"), CLOCK_ORDER),
        (REST.replace("other 0 0", "other 0 1"), WATCHDOG_AGES),
        (REST.replace("watchdog 1 1200", "watchdog 0 0"), ROUTE_AGES),
        (REST.replace("1200 0 0 0", "1200 0 1 0"), ROUTE_AGES),
        (REST.replace("800 300", "200 300"), WATCHDOG_AGES),
        (REST.replace("500 100", "50 100"), ROUTE_AGES),
        (REST.replace("frame 1", "frame 2"), WATCHDOG_AGES),
        (
            REST.replace("rest 42", "paint 42"),
            "invalid shell rest row",
        ),
        (REST.replace("other", "unknown"), ROUTE_AGES),
        (REST.replace("800", "+800"), INTEGER),
        (REST.replace("1200 0 0 0", "1200 0 0"), INTEGER),
        (REST.trim_end().to_owned(), TRUNCATED),
        (format!("{REST}\n"), "extra shell rest stamps"),
        (String::new(), TRUNCATED),
    ] {
        fs::write(&rest, &invalid).unwrap();
        assert_eq!(run().unwrap_err().to_string(), expected, "{invalid}");
        assert!(!output.join(DRAW_REST_STAMPS_FILE).exists());
        assert!(!output.join("draw-timing.txt").exists());
    }
    fs::write(&rest, REST).unwrap();
    fs::create_dir(output.join(DRAW_REST_STAMPS_FILE)).unwrap();
    assert!(run().is_err());
    assert!(!output.join(DRAW_PAINT_STAMPS_FILE).exists());
    assert!(!output.join("draw-timing.txt").exists());
}

#[test]
fn rest_uses_the_reconstructed_answer_and_allows_overlapping_preparation() {
    let input = scratch::dir("rest-clocks");
    let output = scratch::dir("rest-rounded");
    let source = input.join("source.stamps");
    let painted = input.join(DRAW_PAINT_STAMPS_FILE);
    let rest = input.join(DRAW_REST_STAMPS_FILE);
    fs::write(&source, RECEIPT.replace("170 175", "160 175")).unwrap();
    fs::write(&painted, PAINTS.replace("3000", "3999")).unwrap();
    let shell = Shell {
        paints: &painted,
        pid: 42,
        frequency: 1000,
    };
    let rows = REST.replace("160 161", "161 162");
    for reversed in ["160 170", "161 161"] {
        fs::write(&rest, rows.replace("170 170", reversed)).unwrap();
        assert_eq!(
            report(&output, &source, 17, shell, None)
                .unwrap_err()
                .to_string(),
            "invalid shell rest clock order"
        );
    }
    fs::write(&rest, rows.replace("170 170", "161 170")).unwrap();
    report(&output, &source, 17, shell, None).unwrap();
    let report = fs::read_to_string(output.join("draw-timing.txt")).unwrap();
    assert!(report.contains("accepted_paint_qpc=182 present_to_accept_us=3999"));
}

#[test]
fn shell_paint_stamps_join_each_step_between_its_pipe_queue_and_shown() {
    let (steps, ..) = parse(RECEIPT, 17).unwrap();
    assert_eq!(
        paints(PAINTS, 42, &steps, 1000).unwrap(),
        [(156, 1000), (163, 0), (172, 2000), (182, 3000)]
    );
    assert_eq!(
        paints(PAINTS, 42, &steps, 2000).unwrap_err().to_string(),
        "shell paint stamp outside its step's pipe queue and shown",
        "at 2 kHz step 3's 3 ms wait is 6 ticks, which puts its paint at 179, before its queue at 180"
    );
    for (invalid, expected) in [
        (
            PAINTS.replace("paint 42 9 11 1", "paint 43 9 11 1"),
            "shell paint stamp names another shell or step",
        ),
        (
            PAINTS.replace("9 11 2 174", "9 12 2 174"),
            "shell paint stamp names another shell or step",
        ),
        (
            PAINTS.replace("9 11 2 174", "9 11 1 174"),
            "shell paint stamp names another shell or step",
        ),
        (
            PAINTS.replace("157 1000", "157 3000"),
            "shell paint stamp outside its step's pipe queue and shown",
        ),
        (
            PAINTS.replace("157 1000", "159 1000"),
            "shell paint stamp outside its step's pipe queue and shown",
        ),
        (
            PAINTS.replace("163 0", "163 -1"),
            "invalid brain draw row fields",
        ),
        (
            PAINTS.replace("paint 42 9 11 3 185 3000\n", ""),
            "missing or invalid brain draw row",
        ),
        (
            format!("{PAINTS}paint 42 9 11 3 185 3000\n"),
            "extra shell paint stamps",
        ),
        (PAINTS.trim_end().to_owned(), "truncated shell paint stamps"),
        (String::new(), "truncated shell paint stamps"),
    ] {
        assert_eq!(
            paints(&invalid, 42, &steps, 1000).unwrap_err().to_string(),
            expected,
            "{invalid}"
        );
    }
}

/// Shell 42's onsets for `PAINTS`: the plot on its own clock, step 1's speech due 2 ms before 162,
/// step 2 fallen back to silence, and none for step 3.
const ONSETS: &str = concat!(
    "onset 42 9 11 0 155 0 0\n",
    "onset 42 9 11 1 162 2000 1\n",
    "onset 42 9 11 2 171 0 0\n",
);

#[test]
fn a_narrated_trial_measures_each_paint_from_its_stamped_onset() {
    let (input, dir) = (scratch::dir("onset-input"), scratch::dir("onset-output"));
    let source = input.join("source.stamps");
    let painted = input.join(DRAW_PAINT_STAMPS_FILE);
    let onsets = input.join(DRAW_ONSET_STAMPS_FILE);
    fs::write(&source, SPOKEN_RECEIPT).unwrap();
    fs::write(&painted, PAINTS).unwrap();
    fs::write(input.join(DRAW_REST_STAMPS_FILE), REST).unwrap();
    let shell = Shell {
        paints: &painted,
        pid: 42,
        frequency: 1000,
    };
    let display = Display {
        refresh_hz: 60,
        max_frame_rate: 60,
    };
    let run = || report(&dir, &source, 17, shell, Some(display));
    assert_eq!(run().unwrap_err().to_string(), "missing shell onset stamps");
    let other = "shell onset stamp names another shell or step";
    let outside = "shell onset stamp outside its step's pipe queue and paint";
    for (invalid, expected) in [
        (ONSETS.replace("42 9 11 1", "43 9 11 1"), other),
        (ONSETS.replace("42 9 11 1", "42 8 11 1"), other),
        (ONSETS.replace("9 11 1", "9 12 1"), other),
        (ONSETS.replace("9 11 1", "9 11 4"), other),
        (
            ONSETS.replace("9 11 2", "9 11 1"),
            "duplicate shell onset stamp",
        ),
        (ONSETS.replace("162 2000", "159 2000"), outside),
        (ONSETS.replace("162 2000", "164 2000"), outside),
        (
            ONSETS.replace("2000 1", "2000 2"),
            "invalid shell onset stamp",
        ),
        (ONSETS.trim_end().to_owned(), "truncated shell onset stamps"),
    ] {
        fs::write(&onsets, &invalid).unwrap();
        assert_eq!(run().unwrap_err().to_string(), expected, "{invalid}");
        assert!(!dir.join(FILE).exists());
    }
    fs::write(&onsets, ONSETS).unwrap();
    run().unwrap();
    let skew = fs::read_to_string(dir.join(FILE)).unwrap();
    let rows: Vec<_> = skew
        .lines()
        .map(|line| line.split(" refresh_hz=60 max_frame_rate=60 ").collect())
        .collect::<Vec<Vec<_>>>();
    assert_eq!(
        rows[..3],
        [
            [
                "skew run=9 scene=11 index=1 state=measured",
                "onset_us=60000 paint_us=63000 skew_us=3000 derived_gap_us=NA",
            ],
            [
                "skew run=9 scene=11 index=2 state=silent",
                "onset_us=NA paint_us=72000 skew_us=NA derived_gap_us=NA",
            ],
            [
                "skew run=9 scene=11 index=3 state=missing",
                "onset_us=NA paint_us=82000 skew_us=NA derived_gap_us=NA",
            ],
        ]
    );
    assert!(skew.ends_with(" met=inconclusive\n"));
    assert_eq!(
        fs::read_to_string(dir.join(DRAW_ONSET_STAMPS_FILE)).unwrap(),
        ONSETS
    );
    let report = fs::read_to_string(dir.join("draw-timing.txt")).unwrap();
    assert!(report.contains("painted=4/4\nspeech_rows=3 speech_lost=0\nNarrated: "));
    assert!(
        !report.contains("after-delay"),
        "the Plain recipe's step 3 delay isn't the narrated recipe's"
    );
    assert!(report.ends_with(&skew));
}

#[test]
fn a_last_onset_counts_only_once_its_sentence_ended() {
    const LAST: &str = "onset 42 9 11 3 181 0 1\n";
    const ENDED: &str = "ended 42 9 11 3\n";
    let (steps, ..) = parse(RECEIPT, 17).unwrap();
    let joined = paints(PAINTS, 42, &steps, 1000).unwrap();
    let read = |text: &str| onsets(text, 42, &steps, &joined, 1000);
    let last = |text: &str| read(text).unwrap()[3].onset.map(|onset| onset.qpc);
    assert_eq!(last(LAST), None, "the quit came before its speech ended");
    assert_eq!(last(&format!("{LAST}{ENDED}")), Some(181));
    assert_eq!(last(&format!("{ENDED}{LAST}")), Some(181));
    let silent = read(&LAST.replace("0 1", "0 0")).unwrap()[3].onset;
    assert!(silent.is_some_and(|onset| !onset.conducted));
    let other = "shell speech end names another shell or step";
    for (invalid, expected) in [
        (ENDED.replace("42 9", "43 9"), other),
        (ENDED.replace("42 9", "42 8"), other),
        (ENDED.replace("11 3", "12 3"), other),
        (ENDED.replace("11 3", "11 2"), other),
        (ENDED.repeat(2), "duplicate shell speech end"),
    ] {
        assert_eq!(read(&invalid).unwrap_err().to_string(), expected);
    }
}

#[test]
fn a_trial_is_timed_to_each_step_shown_and_its_accepted_paint() {
    let dir = scratch::dir("draw-stamped");
    let source = dir.join("source.stamps");
    fs::write(&source, RECEIPT).unwrap();
    let input = scratch::dir("draw-stamped-input");
    let painted = input.join("paint.stamps");
    fs::write(&painted, PAINTS).unwrap();
    fs::write(input.join(DRAW_REST_STAMPS_FILE), REST).unwrap();
    let shell = Shell {
        paints: &painted,
        pid: 42,
        frequency: 1000,
    };
    report(&dir, &source, 17, shell, None).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join(DRAW_REST_STAMPS_FILE)).unwrap(),
        format!("frequency 1000\n{REST}")
    );
    assert_eq!(
        fs::read_to_string(dir.join(LIVE_CHATGPT_TEXT_STAMPS_FILE)).unwrap(),
        RECEIPT
    );
    assert_eq!(
        fs::read_to_string(dir.join(DRAW_PAINT_STAMPS_FILE)).unwrap(),
        PAINTS
    );
    let report = fs::read_to_string(dir.join("draw-timing.txt")).unwrap();
    assert!(
        report
            .lines()
            .any(|line| line == "cold_launch_ready_to_first_shown_ms=138.000000"),
        "the pair's ready to step 0 shown: {report}"
    );
    assert!(!dir.join(FILE).exists());
    assert!(report.contains("present not matched"));
    assert!(report.contains("Step 3 has an authored after-delay of 200 ms."));
    assert!(report.contains("run=9 scene=11 call_to_first_step_ms=10.000000"));
    let steps: Vec<_> = report
        .lines()
        .filter(|line| line.starts_with("step="))
        .collect();
    assert_eq!(
        steps[0],
        "step=0 source=recorded argument_bytes=150 first_argument_to_close_ms=20.000000 \
         close_to_durable_ms=10.000000 durable_to_pipe_queue_ms=15.000000 \
         pipe_queue_to_shown_ms=3.000000 first_step_byte_to_shown_ms=48.000000 \
         call_to_first_shown_ms=58.000000 accepted_paint_qpc=156 present_to_accept_us=1000 \
         first_step_byte_to_accepted_paint_ms=46.000000 call_to_first_paint_ms=56.000000"
    );
    let shown: Vec<_> = steps
        .iter()
        .map(|step| {
            step.split_whitespace()
                .find_map(|field| field.strip_prefix("first_step_byte_to_shown_ms="))
        })
        .collect();
    assert_eq!(
        shown,
        [
            Some("48.000000"),
            Some("45.000000"),
            Some("53.000000"),
            Some("61.000000")
        ]
    );
    let accepted: Vec<_> = steps
        .iter()
        .map(|step| {
            step.split_whitespace()
                .find_map(|field| field.strip_prefix("first_step_byte_to_accepted_paint_ms="))
        })
        .collect();
    assert_eq!(
        accepted,
        [
            Some("46.000000"),
            Some("43.000000"),
            Some("50.000000"),
            Some("58.000000")
        ]
    );
    assert!(report.ends_with("shown=4/4\npainted=4/4\n"));
    fs::remove_file(&painted).unwrap();
    assert_eq!(
        super::report(&dir, &source, 17, shell, None)
            .unwrap_err()
            .to_string(),
        "missing shell paint stamps"
    );
}
