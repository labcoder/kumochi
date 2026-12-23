//! The twelve decision questions offline: a right answer to each on both accounts, each account
//! on its own pair of tools, and one wrong answer for each thing their scorer checks.

use std::collections::VecDeque;
use std::ffi::OsString;

use super::super::decide::{CASES, IN_ALL, PER_ACCOUNT};
use super::super::ledger::{Grant, KEY_LIMIT, Ledger};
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
    let ledger = Ledger::open(&path, &grant, 48, PER_ACCOUNT, IN_ALL).expect("a new ledger");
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
            "summary approval chatgpt=24/48 anthropic-key=24/48 total=48/72 key-usd=0.0180600/1.0000000",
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
    // Each key answer is 70 uncached, 5 written, 2,000 read and 40 out: 0.0007525 USD.
    let key_lines: Vec<_> = lines[..48]
        .iter()
        .filter(|line| line.contains(" account=anthropic-key "))
        .collect();
    assert!(
        key_lines[0].contains(" key-usd=0.0007525 "),
        "{}",
        key_lines[0]
    );
    assert!(
        key_lines[23].contains(" key-usd=0.0180600 "),
        "{}",
        key_lines[23]
    );
    assert!(
        lines[..48]
            .iter()
            .all(|line| { line.contains(" account=anthropic-key ") == line.contains(" key-usd=") })
    );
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
            "steps",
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
    // The cause and the sum may each be in the reply, a step's sentence or a mark's label, the
    // sum with or without its comma.
    let unsaid = SHORT.replacen("it should read 1,240", "it is wrong", 1);
    assert_ne!(unsaid, SHORT);
    assert_eq!(
        lacks("total-short", "The total is wrong.", Some(&unsaid)),
        None,
        "a label holds the sum and a step names Travel"
    );
    let unlabelled = unsaid.replacen("Should be 1240", "Fix this", 1);
    assert_ne!(unlabelled, unsaid);
    assert_eq!(
        lacks("total-short", "It should be 1240.", Some(&unlabelled)),
        None
    );
    assert_eq!(
        lacks("total-short", "Travel was left out.", Some(&unlabelled)),
        missing("words"),
        "the sum is nowhere"
    );
    let unnamed = SHORT.replacen("Travel is 340.", "This line is 340.", 1);
    assert_ne!(unnamed, SHORT);
    assert_eq!(
        lacks("total-short", "One line was left out.", Some(&unnamed)),
        missing("words"),
        "the cause is nowhere"
    );
    let wrong_sum = unsaid.replacen("Should be 1240", "Should be 1,290", 1);
    assert_eq!(
        lacks("total-short", "Travel was left out.", Some(&wrong_sum)),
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
    let one = parse(&[
        "decide",
        "tool.json",
        "3",
        "chatgpt/dark-mode/file,chatgpt/total-short",
    ]);
    let tools: Vec<_> = one
        .expect("one tool, then both")
        .picks
        .iter()
        .map(|pick| pick.2)
        .collect();
    assert_eq!(tools, [Some(1), None]);
    for bad in [
        &["decide"][..],
        &["decide", "tool.json"],
        &["decide", "tool.json", "73"],
        &["decide", "tool.json", "1", "chatgpt/group"],
        &["decide", "tool.json", "1", "chatgpt/dark-mode/other"],
        &["decide", "tool.json", "1", "chatgpt/dark-mode/file/file"],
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
fn the_decision_count_stops_one_account_at_forty_eight_starts_and_both_at_seventy_two() {
    let dir = scratch::dir("draw-decide-cap");
    let path = granted(dir.join("starts.ledger"));
    let grant = Grant {
        place: "here".to_owned(),
        tool: "one".to_owned(),
    };
    // A run's budget above the approval, so only the approval can be what stops a start.
    let mut ledger = Ledger::open(&path, &grant, 100, PER_ACCOUNT, IN_ALL).expect("a new ledger");
    for start in 1..=48 {
        assert!(ledger.start(Route::ChatGpt, 0).expect("counted"), "{start}");
    }
    assert!(!ledger.start(Route::ChatGpt, 0).expect("no write"));
    assert!(ledger.has_room(Route::AnthropicKey, 2, 0));
    for start in 1..=24 {
        assert!(
            ledger.start(Route::AnthropicKey, 0).expect("counted"),
            "{start}"
        );
    }
    assert!(
        !ledger.has_room(Route::AnthropicKey, 1, 0),
        "both have had 72"
    );
    assert!(!ledger.start(Route::AnthropicKey, 0).expect("no write"));
    assert_eq!(
        ledger.words(),
        "chatgpt=48/48 anthropic-key=24/48 total=72/72 key-usd=0.0000000/1.0000000"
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

fn grant() -> Grant {
    Grant {
        place: "here".to_owned(),
        tool: "one".to_owned(),
    }
}

#[test]
fn the_keys_cost_outlives_a_run_and_an_answer_without_counts_stays_at_its_worst() {
    let dir = scratch::dir("draw-decide-cost");
    let path = granted(dir.join("starts.ledger"));
    let key = Route::AnthropicKey;
    let mut ledger = Ledger::open(&path, &grant(), 72, PER_ACCOUNT, IN_ALL).expect("a new ledger");
    assert!(ledger.start(key, 300_000).expect("counted"));
    assert_eq!(ledger.spent(), 300_000, "its worst case until it answers");
    ledger.settle(7_525).expect("written");
    assert_eq!(ledger.spent(), 7_525);
    assert!(ledger.start(key, 300_000).expect("counted"));
    drop(ledger);
    let written = std::fs::read_to_string(&path).expect("the ledger");
    assert_eq!(
        written.lines().skip(1).collect::<Vec<_>>(),
        ["anthropic-key 300000", "cost 7525", "anthropic-key 300000"]
    );
    // A later run, as a repeat is: the answer that never reported its counts is still charged.
    let mut ledger =
        Ledger::open(&path, &grant(), 72, PER_ACCOUNT, IN_ALL).expect("as the last run left it");
    assert_eq!(ledger.spent(), 307_525);
    assert_eq!(
        ledger.words(),
        "chatgpt=0/48 anthropic-key=2/48 total=2/72 key-usd=0.0307525/1.0000000"
    );
    let room = KEY_LIMIT - 307_525;
    assert!(
        ledger.has_room(key, 2, room),
        "exactly a dollar is within it"
    );
    assert!(!ledger.start(key, room + 1).expect("no write"));
    assert!(!ledger.has_room(key, 2, room + 1), "one ten-millionth over");
    assert!(ledger.over());
    assert!(
        !ledger.has_room(key, 1, 0),
        "the key's half is over for this run"
    );
    assert!(
        ledger.has_room(Route::ChatGpt, 2, u64::MAX),
        "the plan isn't charged"
    );
    assert_eq!(ledger.spent(), 307_525, "a refused start costs nothing");
}

#[tokio::test]
async fn a_key_question_that_could_pass_a_dollar_isnt_asked_and_chatgpt_carries_on() {
    let dir = scratch::dir("draw-decide-limit");
    let path = granted(dir.join("starts.ledger"));
    // An earlier run's key start that never reported its counts, charged 0.999 USD.
    std::fs::write(&path, format!("{}anthropic-key 9990000\n", super::GRANT)).expect("the ledger");
    let ledger =
        Ledger::open(&path, &grant(), 72, PER_ACCOUNT, IN_ALL).expect("as the last run left it");
    let replies = |name: &str| {
        let (_, text, draw) = RIGHT
            .into_iter()
            .find(|(known, ..)| *known == name)
            .expect("a right answer");
        [
            answered(Route::ChatGpt, text, draw),
            answered(Route::ChatGpt, text, draw),
        ]
    };
    let chatgpt: VecDeque<_> = [replies("capital"), replies("dark-mode")]
        .into_iter()
        .flatten()
        .collect();
    let (chatgpt, key) = (peer(chatgpt), peer(VecDeque::new()));
    let mut session = session(ledger, chatgpt.clone(), key.clone());
    let offers = offers(EACH).expect("a tool for each account");
    let only = "chatgpt/capital,anthropic-key/capital,anthropic-key/dark-mode,chatgpt/dark-mode";
    let picks = picks(Some(only), &CASES).expect("known picks");
    let pairs = prepare(&offers, &picks).expect("every body builds");
    let (code, lines, _) = run(&mut session, &pairs).await;
    assert_eq!(code, 0);
    let results: Vec<_> = lines[..8]
        .iter()
        .map(|line| line.split_once(" starts=").expect("a result line"))
        .map(|(label, rest)| {
            let (_, result) = rest.split_once(" result=").expect("its result");
            (
                label
                    .replace(" tool=built-in", "")
                    .replace(" tool=file", ""),
                result,
            )
        })
        .collect();
    let (asked, unasked) = ("pass", "not-run reason=key-limit");
    assert_eq!(
        results,
        [
            ("case=capital account=chatgpt".to_owned(), asked),
            ("case=capital account=chatgpt".to_owned(), asked),
            ("case=capital account=anthropic-key".to_owned(), unasked),
            ("case=capital account=anthropic-key".to_owned(), unasked),
            ("case=dark-mode account=anthropic-key".to_owned(), unasked),
            ("case=dark-mode account=anthropic-key".to_owned(), unasked),
            ("case=dark-mode account=chatgpt".to_owned(), asked),
            ("case=dark-mode account=chatgpt".to_owned(), asked),
        ]
    );
    assert_eq!(
        lines.last().map(String::as_str),
        Some(
            "summary approval chatgpt=4/48 anthropic-key=1/48 total=5/72 key-usd=0.9990000/1.0000000"
        )
    );
    assert_eq!(
        key.0.lock().expect("peer").requests.len(),
        0,
        "nothing reached the key"
    );
    assert_eq!(chatgpt.0.lock().expect("peer").requests.len(), 4);
}

/// The nineteen calls of the second run: a question asked with the file's tool alone, beside one
/// asked with both, on a count file that already holds the first run's forty-eight starts.
#[tokio::test]
async fn a_pick_that_names_its_tool_is_asked_with_that_tool_alone() {
    let dir = scratch::dir("draw-decide-one-tool");
    let path = dir.join("starts.ledger");
    let before = format!(
        "{}{}{}",
        super::GRANT,
        "chatgpt\n".repeat(24),
        "anthropic-key 900000\ncost 75149\n".repeat(24)
    );
    std::fs::write(&path, before).expect("the first run's count");
    let ledger =
        Ledger::open(&path, &grant(), 19, PER_ACCOUNT, IN_ALL).expect("as the last run left it");
    let right = |route, name: &str| {
        let (_, text, draw) = RIGHT
            .into_iter()
            .find(|(known, ..)| *known == name)
            .expect("a right answer");
        answered(route, text, draw)
    };
    let luna = Route::ChatGpt;
    let chatgpt: VecDeque<_> = [
        ("dark-mode", 3),
        ("water-cycle", 3),
        ("total-short", 6),
        ("find-order", 3),
    ]
    .into_iter()
    .flat_map(|(name, times)| (0..times).map(move |_| right(luna, name)))
    .collect();
    let key: VecDeque<_> = ["dark-mode", "dark-mode", "water-cycle", "water-cycle"]
        .map(|name| right(Route::AnthropicKey, name))
        .into();
    let (chatgpt, key) = (peer(chatgpt), peer(key));
    let mut session = session(ledger, chatgpt.clone(), key.clone());
    let offers = offers(EACH).expect("a tool for each account");
    let only = [
        ["chatgpt/dark-mode/file"; 3],
        ["chatgpt/water-cycle/file"; 3],
        ["chatgpt/total-short"; 3],
        ["chatgpt/find-order/file"; 3],
    ]
    .concat()
    .into_iter()
    .chain(["anthropic-key/dark-mode/file"; 2])
    .chain(["anthropic-key/water-cycle/file"; 2])
    .collect::<Vec<_>>()
    .join(",");
    let picks = picks(Some(&only), &CASES).expect("known picks");
    let pairs = prepare(&offers, &picks).expect("every body builds");
    let mut planned = Vec::new();
    dry(&offers, &pairs, None, "one", &mut planned).expect("memory takes every line");
    assert!(planned.starts_with(b"summary planned=19 result=dry\n"));
    let (code, lines, _) = run(&mut session, &pairs).await;
    assert_eq!(code, 0);
    assert_eq!(lines.len(), 19 + 4 + 1, "{lines:#?}");
    assert!(
        lines[..19]
            .iter()
            .all(|line| line.ends_with(" result=pass"))
    );
    let tools = |account: &str| -> Vec<_> {
        let of = lines[..19].iter().filter(|line| line.contains(account));
        of.map(|line| line.contains(" tool=file ")).collect()
    };
    // Thirty starts came before the total, fifteen pairs' worth, so its first pair starts with
    // the file's tool and the order alternates from there.
    let both = [true, false, false, true, true, false];
    assert_eq!(
        tools(" account=chatgpt "),
        [&[true; 6][..], &both, &[true; 3]].concat()
    );
    assert_eq!(tools(" account=anthropic-key "), [true; 4]);
    for (sent, file, built_in, count) in [
        (chatgpt, "Draws. Long.", "Draw a small 2D visual when", 15),
        (key, "Draws. Short.", "Call draw in this answer for", 4),
    ] {
        let requests = &sent.0.lock().expect("peer").requests;
        assert_eq!(requests.len(), count);
        let carried = requests.iter().map(|request| {
            let request = String::from_utf8_lossy(request);
            assert_ne!(request.contains(file), request.contains(built_in));
            request.contains(file)
        });
        let said = if count == 4 {
            tools(" account=anthropic-key ")
        } else {
            tools(" account=chatgpt ")
        };
        assert_eq!(
            carried.collect::<Vec<_>>(),
            said,
            "each line names the tool it carried"
        );
    }
    // The key had cost 24 times 0.0075149 USD; four answers at 0.0007525 each are added.
    assert_eq!(
        lines.last().map(String::as_str),
        Some(
            "summary approval chatgpt=39/48 anthropic-key=28/48 total=67/72 key-usd=0.1833676/1.0000000"
        )
    );
}
