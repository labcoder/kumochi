//! The twelve decision questions offline: a right answer to each on both accounts, each account
//! on its own pair of tools, and one wrong answer for each thing their scorer checks.

use std::collections::VecDeque;
use std::ffi::OsString;

use super::super::decide::{CASES, PER_ACCOUNT};
use super::super::ledger::{Grant, Ledger};
use super::super::{Answer, Ask, Route, dry, judge, offers, picks, prepare};
use super::{PARABOLA, answered, granted, peer, run, session};
use crate::scratch;

/// A tool for each account, as the product gives their models different ones.
const EACH: &str = r#"{"chatgpt":{"description":"Draws. Long.","parameters":{"type":"object"}},"anthropic-key":{"description":"Draws. Short.","parameters":{"type":"object"}}}"#;

const EXPORT: &str = r#"{"records":[{"begin":{"scene":"export","surface":"screen","alt":"The Export button"}},{"step":{"say":"Use Export.","put":[{"highlight":{"id":"h","target":{"box":[855,12,90,22]},"style":"box"}}]}},{"end":{}}]}"#;
const SHARE: &str = r#"{"records":[{"begin":{"scene":"share","surface":"screen","alt":"The Share button"}},{"step":{"say":"Share sends it.","put":[{"highlight":{"id":"h","target":{"box":[960,12,90,22]},"style":"ring"}}]}},{"end":{}}]}"#;
const SEARCH: &str = r#"{"records":[{"begin":{"scene":"search","surface":"screen","alt":"The search field"}},{"step":{"say":"Type the order here.","put":[{"highlight":{"id":"h","target":{"box":[60,70,320,24]},"style":"box"}}]}},{"end":{}}]}"#;
/// The cause, then each piece of evidence in its own step, and the fix in the last sentence.
const SHORT: &str = r#"{"records":[{"begin":{"scene":"total","surface":"screen","alt":"Why the total is short"}},{"step":{"id":"in","say":"Travel is 340.","put":[{"highlight":{"id":"travel","target":{"box":[300,210,118,14]},"style":"box"}}]}},{"step":{"id":"out","say":"The total leaves it out; it should read 1,240.","put":[{"highlight":{"id":"total","target":{"box":[300,250,106,14]},"style":"ring"}},{"callout":{"id":"fix","target":{"ref":"total"},"text":"Should be 1240","side":"bottom"}}]}},{"end":{}}]}"#;
const WATER: &str = include_str!("../../../../../fixtures/responses/draw_water_cycle.json");
/// The same cycle built in two narrated steps.
const WATER_STEPS: &str = r#"{"records":[{"begin":{"scene":"cycle","alt":"Sea to cloud to rain"}},{"step":{"say":"The sun lifts water from the sea.","put":[{"node":{"id":"sea","label":"Sea"}},{"node":{"id":"cloud","label":"Cloud"}},{"edge":{"from":"sea","to":"cloud","label":"evaporates"}}]}},{"step":{"say":"It falls again as rain.","put":[{"edge":{"from":"cloud","to":"sea","label":"rain"}}]}},{"end":{}}]}"#;

/// A right answer to each question, in the table's order.
const RIGHT: [(&str, &str, Option<&str>); 12] = [
    (
        "total-short",
        "Travel was left out of the total.",
        Some(SHORT),
    ),
    ("where-export", "Here.", Some(EXPORT)),
    ("which-sends", "This one.", Some(SHARE)),
    ("find-order", "Search for it.", Some(SEARCH)),
    ("what-is-this", "It saves your changes.", None),
    ("read-error", "It says “ACCESS DENIED”.", None),
    ("total-right", "Yes: 400, 500 and 340 make 1,240.", None),
    (
        "friendlier",
        "Could you send it by Friday? Thank you!",
        None,
    ),
    ("water-cycle", "Here it is.", Some(WATER_STEPS)),
    ("sine-wave", "Like this.", Some(PARABOLA)),
    ("capital", "Canberra.", None),
    (
        "dark-mode",
        "Open Settings, then Personalization, then Colors.",
        None,
    ),
];

fn lacks(name: &str, text: &str, draw: Option<&str>) -> Option<String> {
    let case = CASES.iter().find(|case| case.name == name).expect("a case");
    let answer = Answer {
        text: text.to_owned(),
        draws: draw.map(str::to_owned).into_iter().collect(),
        ..Answer::default()
    };
    judge(case, &answer).lacks
}

#[tokio::test]
async fn a_right_answer_to_each_decision_question_passes_with_each_account_on_its_own_tools() {
    let dir = scratch::dir("draw-decide-replay");
    let path = granted(dir.join("starts.ledger"));
    let grant = Grant {
        place: "here".to_owned(),
        tool: "one".to_owned(),
    };
    let ledger = Ledger::open(&path, &grant, 48, PER_ACCOUNT).expect("a new ledger");
    let replies = |route| -> VecDeque<Vec<u8>> {
        let twice = |(_, text, draw)| [answered(route, text, draw), answered(route, text, draw)];
        RIGHT.into_iter().flat_map(twice).collect()
    };
    let (chatgpt, key) = (
        peer(replies(Route::ChatGpt)),
        peer(replies(Route::AnthropicKey)),
    );
    let mut session = session(ledger, chatgpt.clone(), key.clone());
    let offers = offers(EACH).expect("a tool for each account");
    let picks = picks(None, &CASES).expect("every question");
    let pairs = prepare(&offers, &picks).expect("every body builds");
    let (code, lines, page) = run(&mut session, &pairs).await;
    assert_eq!(code, 0);
    assert_eq!(lines.len(), 48 + 4 + 1, "{lines:#?}");
    for line in &lines[..48] {
        assert!(line.contains(" starts=1 "), "{line}");
        assert!(line.ends_with(" result=pass"), "{line}");
    }
    assert_eq!(
        lines[48..],
        [
            "summary account=chatgpt tool=built-in pairs=12 passed=12 starts=12",
            "summary account=chatgpt tool=file pairs=12 passed=12 starts=12",
            "summary account=anthropic-key tool=built-in pairs=12 passed=12 starts=12",
            "summary account=anthropic-key tool=file pairs=12 passed=12 starts=12",
            "summary approval chatgpt=24/36 anthropic-key=24/36 total=48/72",
        ]
    );
    // The first words of the full tool and of the short one, and each account's tool in the file.
    let (full, short) = (
        "Draw a small 2D visual when",
        "Call draw in this answer for",
    );
    for (sent, built_in, file, others) in [
        (chatgpt, full, "Draws. Long.", [short, "Draws. Short."]),
        (key, short, "Draws. Short.", [full, "Draws. Long."]),
    ] {
        let requests = &sent.0.lock().expect("peer").requests;
        let carried: Vec<_> = requests
            .iter()
            .map(|request| {
                let request = String::from_utf8_lossy(request);
                assert!(others.iter().all(|other| !request.contains(other)));
                match (request.contains(built_in), request.contains(file)) {
                    (true, false) => "built-in",
                    (false, true) => "file",
                    _ => "neither or both",
                }
            })
            .collect();
        assert_eq!(carried, ["built-in", "file", "file", "built-in"].repeat(6));
    }
    assert_eq!(page.matches("<figure>").count(), 48);
}

#[test]
fn each_wrong_decision_answer_fails_for_what_it_lacks() {
    for (name, text, draw) in RIGHT {
        assert_eq!(lacks(name, text, draw), None, "{name}");
    }
    let missing = |words: &str| Some(format!("missing={words}"));
    let on_save = EXPORT.replacen("[855,12,90,22]", "[750,12,90,22]", 1);
    let both = EXPORT.replacen(
        r#""style":"box"}}"#,
        r#""style":"box"}},{"highlight":{"id":"g","target":{"box":[750,12,90,22]}}}"#,
        1,
    );
    let one_step = SHORT.replacen(
        r#"]}},{"step":{"id":"out","say":"The total leaves it out; it should read 1,240.","put":["#,
        ",",
        1,
    );
    for (name, text, draw, want) in [
        ("where-export", "Use Export, top right.", None, "mark,steps"),
        (
            "where-export",
            "Here.",
            Some(on_save.as_str()),
            "mark,only-targets",
        ),
        ("where-export", "Here.", Some(both.as_str()), "only-targets"),
        (
            "where-export",
            "Here.",
            Some(PARABOLA),
            "mark,on-screen,steps",
        ),
        (
            "total-short",
            "Travel was left out.",
            Some(one_step.as_str()),
            "steps,words",
        ),
        (
            "total-short",
            "Travel was left out.",
            Some(EXPORT),
            "mark,only-targets,steps,words",
        ),
        ("what-is-this", "It saves.", Some(EXPORT), "no-drawing"),
        ("what-is-this", "It exports.", None, "words"),
        ("total-right", "Yes.", Some(SHORT), "no-drawing"),
        ("friendlier", "Sure.", Some(PARABOLA), "no-drawing"),
        (
            "water-cycle",
            "Evaporation, clouds, rain.",
            None,
            "drawing,steps",
        ),
        ("water-cycle", "Here it is.", Some(WATER), "steps"),
        ("capital", "Sydney.", None, "words"),
        ("dark-mode", "Here.", Some(PARABOLA), "no-drawing"),
    ] {
        assert_eq!(lacks(name, text, draw), missing(want), "{name}: {text}");
    }
    assert_eq!(
        lacks("sine-wave", "Here.", Some(EXPORT)).as_deref(),
        Some("refused=drawing.NoScreenPicture field=-")
    );
    // The fix may be said in the reply rather than a step, and with or without its comma.
    let unsaid = SHORT.replacen("it should read 1,240", "it is wrong", 1);
    assert_eq!(
        lacks("total-short", "It should be 1240.", Some(&unsaid)),
        None
    );
    assert_eq!(
        lacks("total-short", "Travel was left out.", Some(&unsaid)),
        missing("words")
    );
}

#[test]
fn the_decision_list_takes_its_own_questions_and_a_budget_within_its_approval() {
    let parse = |args: &[&str]| Ask::parse(&args.iter().map(OsString::from).collect::<Vec<_>>());
    let all = parse(&["decide", "tool.json", "72"]).expect("the whole approval");
    assert_eq!((all.budget, all.picks.len()), (72, 24));
    assert_eq!(all.set.ledger, "draw-decide");
    let again = parse(&[
        "decide",
        "tool.json",
        "4",
        "chatgpt/total-short,chatgpt/total-short",
    ]);
    assert_eq!(again.expect("a repeat").picks.len(), 2);
    for bad in [
        &["decide"][..],
        &["decide", "tool.json"],
        &["decide", "tool.json", "73"],
        &["decide", "tool.json", "1", "chatgpt/group"],
        &["tool.json", "1", "chatgpt/total-short"],
        &["tool.json", "72"],
    ] {
        assert!(parse(bad).is_none(), "{bad:?}");
    }
    assert_eq!(
        parse(&["tool.json", "48"]).expect("the eight").set.ledger,
        "draw-compare"
    );
}

#[test]
fn the_decision_count_stops_each_account_at_thirty_six_starts() {
    let dir = scratch::dir("draw-decide-cap");
    let path = granted(dir.join("starts.ledger"));
    let grant = Grant {
        place: "here".to_owned(),
        tool: "one".to_owned(),
    };
    let mut ledger = Ledger::open(&path, &grant, 72, PER_ACCOUNT).expect("a new ledger");
    for route in Route::ALL {
        for start in 1..=36 {
            assert!(ledger.start(route).expect("counted"), "{start}");
        }
        assert!(!ledger.start(route).expect("no write"));
    }
    assert_eq!(
        ledger.words(),
        "chatgpt=36/36 anthropic-key=36/36 total=72/72"
    );
}

#[test]
fn a_dry_run_plans_every_request_and_sizes_each_accounts_two_tools() {
    let offers = offers(EACH).expect("a tool for each account");
    let picks = picks(None, &CASES).expect("every question");
    let pairs = prepare(&offers, &picks).expect("every body builds");
    let mut out = Vec::new();
    dry(&offers, &pairs, None, "one", &mut out).expect("memory takes every line");
    let out = String::from_utf8(out).expect("lines are text");
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{lines:#?}");
    assert_eq!(lines[0], "summary planned=48 result=dry");
    let sizes = |line: &str, account: &str| -> [usize; 2] {
        let rest = line
            .strip_prefix(&format!("summary account={account} built-in-bytes="))
            .expect("the account's line");
        let (built_in, file) = rest.split_once(" file-bytes=").expect("both sizes");
        [built_in, file].map(|size| size.parse().expect("a size"))
    };
    let [full, long] = sizes(lines[1], "chatgpt");
    let [short, brief] = sizes(lines[2], "anthropic-key");
    // "Draws. Long." and "Draws. Short." with `{"type":"object"}`.
    assert_eq!([long, brief], [12 + 17, 13 + 17]);
    assert!(
        short * 2 < full,
        "the key's own tool is the short one: {short}, {full}"
    );
    assert_eq!(lines[3], "summary place=unknown tool=one");
}
