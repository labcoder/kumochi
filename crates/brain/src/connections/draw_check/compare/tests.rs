//! The comparison offline: recorded-shape streams from in-memory peers on both routes, the count
//! on a scratch disk, and one wrong drawing for each thing the scorer checks.

mod decide;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kumochi_protocol::Secret;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use zeroize::Zeroizing;

use super::cases::{CASES, Case};
use super::ledger::{Grant, Ledger, PER_ACCOUNT, Refused, TOTAL};
use super::{
    ANSWER_BYTES, Answer, Ask, Pair, Route, Session, judge, offers, picks, prepare, request, tools,
    unready,
};
use crate::connections::anthropic::key::AnthropicKey;
use crate::connections::anthropic::tls::{Script, Scripted};
use crate::connections::model::conn::{Connect, ModelClient};
use crate::connections::provenance::Outcome;
use crate::context::Origin;
use crate::dispatch::model_schemas;
use crate::platform::credential::SecretBytes;
use crate::scratch;

const FILE: &str = r#"{"description":"Draws. Short.","parameters":{"type":"object","properties":{"records":{"type":"array"}}}}"#;

const RENAMED: &str = r#"{"records":[{"begin":{"scene":"pipeline","surface":"overlay","alt":"Input feeds Encoder, which feeds Output"}},{"step":{"id":"rename","set":[{"target":"model","label":"Encoder","color":"teal"}]}},{"end":{}}]}"#;
const PARABOLA: &str = r#"{"records":[{"begin":{"scene":"parabola","size":[400,300],"alt":"An upward parabola"}},{"step":{"id":"graph","put":[{"chart":{"id":"plot","kind":"line","box":[0,0,400,300],"x":{"min":-3,"max":3},"y":{"min":0,"max":9}}},{"series":{"id":"curve","in":"plot","data":[[-3,9],[-2.5,6.25],[-2,4],[-1.5,2.25],[-1,1],[-0.5,0.25],[0,0],[0.5,0.25],[1,1],[1.5,2.25],[2,4],[2.5,6.25],[3,9]]}}]}},{"end":{}}]}"#;
const FRUIT: &str = r#"{"records":[{"begin":{"scene":"fruit","size":[800,400],"alt":"Fruit as a table and as bars"}},{"step":{"id":"both","put":[{"table":{"id":"counts","cols":["Fruit","Count"],"box":[0,0,360,300]}},{"row":{"id":"r1","in":"counts","cells":["Apples",4]}},{"row":{"id":"r2","in":"counts","cells":["Pears",7]}},{"chart":{"id":"bars","kind":"bar","box":[420,0,360,300],"categories":["Apples","Pears"]}},{"series":{"id":"s","in":"bars","data":[4,7]}}]}},{"end":{}}]}"#;
const KITCHEN: &str = r#"{"records":[{"begin":{"scene":"kitchen","alt":"Prep and Cook in the Kitchen, then Serve"}},{"step":{"id":"flow","put":[{"diagram":{"id":"d"}},{"mermaid":{"in":"d","src":"flowchart LR\nsubgraph k[Kitchen]\nprep[Prep]\ncook[Cook]\nend\nserve[Serve]\ncook-->serve"}}]}},{"end":{}}]}"#;
const HOME: &str = r#"{"records":[{"begin":{"scene":"away","size":[600,300],"alt":"Home, then Away"}},{"step":{"id":"one","put":[{"shape":{"id":"home","kind":"circle","at":[120,150],"r":60,"color":"blue","label":"Home","enter":"fade"}}]}},{"step":{"id":"two","put":[{"shape":{"id":"away","kind":"rect","box":[400,90,120,120],"color":"red","label":"Away"}},{"arrow":{"id":"go","from":{"ref":"home"},"to":{"ref":"away"}}}]}},{"end":{}}]}"#;
const ROW: &str = r#"{"records":[{"begin":{"scene":"row","surface":"screen","alt":"The invoice"}},{"step":{"id":"one","say":"This row.","put":[{"highlight":{"id":"mark","target":{"box":[280,160,700,28]},"style":"box"}}]}},{"end":{}}]}"#;

/// A right answer to each question, in the table's order.
fn right() -> [(&'static str, &'static str, Option<&'static str>); 8] {
    [
        ("change-saved", "Renaming it.", Some(RENAMED)),
        (
            "water-cycle",
            "Here it is.",
            Some(include_str!(
                "../../../../fixtures/responses/draw_water_cycle.json"
            )),
        ),
        ("parabola", "Here it is.", Some(PARABOLA)),
        ("table-and-bars", "Both together.", Some(FRUIT)),
        ("group", "Here it is.", Some(KITCHEN)),
        ("two-steps", "Home first.", Some(HOME)),
        ("mark-row", "This one.", Some(ROW)),
        ("read-error", "It says “ACCESS DENIED”.", None),
    ]
}

fn case(name: &str) -> &'static Case {
    CASES
        .iter()
        .find(|case| case.name == name)
        .expect("a case with this name")
}

fn lacks(name: &str, text: &str, draw: Option<&str>) -> Option<String> {
    let answer = Answer {
        text: text.to_owned(),
        draws: draw.map(str::to_owned).into_iter().collect(),
        ..Answer::default()
    };
    judge(case(name), &answer).lacks
}

fn http(status: &str, media: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {media}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn sse(events: &[Value]) -> Vec<u8> {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    http("200 OK", "text/event-stream", &body)
}

/// One whole answer as `route` streams it.
fn answered(route: Route, text: &str, draw: Option<&str>) -> Vec<u8> {
    match route {
        Route::ChatGpt => {
            let mut events =
                vec![json!({"type":"response.output_text.delta","item_id":"m","delta":text})];
            if let Some(args) = draw {
                let item = |arguments| json!({"type":"function_call","id":"f","call_id":"c","name":"draw","arguments":arguments});
                events.extend([
                    json!({"type":"response.output_item.added","output_index":1,"item":item("")}),
                    json!({"type":"response.function_call_arguments.delta","item_id":"f","delta":args}),
                    json!({"type":"response.function_call_arguments.done","item_id":"f","arguments":args}),
                    json!({"type":"response.output_item.done","output_index":1,"item":item(args)}),
                ]);
            }
            events.push(json!({"type":"response.completed","response":{"usage":{
                "input_tokens":1100,"input_tokens_details":{"cached_tokens":1000},"output_tokens":30
            }}}));
            sse(&events)
        }
        Route::AnthropicKey => {
            let mut events = vec![
                json!({"type":"message_start","message":{"usage":{"input_tokens":70,"cache_read_input_tokens":2000,"cache_creation_input_tokens":5,"output_tokens":1}}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":text}}),
                json!({"type":"content_block_stop","index":0}),
            ];
            if let Some(args) = draw {
                events.extend([
                    json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"draw","input":{}}}),
                    json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":args}}),
                    json!({"type":"content_block_stop","index":1}),
                ]);
            }
            let reason = if draw.is_some() {
                "tool_use"
            } else {
                "end_turn"
            };
            events.extend([
                json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":40}}),
                json!({"type":"message_stop"}),
            ]);
            sse(&events)
        }
    }
}

fn peer(responses: impl Into<VecDeque<Vec<u8>>>) -> Scripted {
    Scripted(Arc::new(Mutex::new(Script {
        responses: responses.into(),
        ..Script::default()
    })))
}

fn session<C: Connect>(ledger: Ledger, chatgpt: C, anthropic: Scripted) -> Session<C, Scripted> {
    let key = format!("sk-ant-api03-{}", "a".repeat(80)).into_bytes();
    let key = AnthropicKey::parse(SecretBytes::new(Zeroizing::new(key)));
    Session {
        ledger,
        chatgpt: ModelClient::new(chatgpt),
        bearer: Box::new(|| Some(Secret::new(Zeroizing::new("bearer".to_owned())))),
        anthropic: ModelClient::new(anthropic),
        key: Some(key.expect("a well-formed synthetic key")),
    }
}

const GRANT: &str = "grant place=here tool=one\n";

/// A grant a person wrote at `path`.
fn granted(path: PathBuf) -> PathBuf {
    std::fs::write(&path, GRANT).expect("the grant");
    path
}

/// The ledger at `path` under [`GRANT`].
fn open(path: &Path, budget: u32) -> Result<Ledger, Refused> {
    let grant = Grant {
        place: "here".to_owned(),
        tool: "one".to_owned(),
    };
    Ledger::open(path, &grant, budget, PER_ACCOUNT, TOTAL)
}

fn pairs(only: Option<&str>) -> Vec<Pair> {
    let offers = offers(FILE).expect("a tool file");
    prepare(&offers, &picks(only, &CASES).expect("known picks")).expect("every body builds")
}

async fn run<C: Connect>(
    session: &mut Session<C, Scripted>,
    pairs: &[Pair],
) -> (u8, Vec<String>, String) {
    let (mut out, mut page) = (Vec::new(), Vec::new());
    let code = session
        .run(pairs, &mut out, &mut page)
        .await
        .expect("memory takes every line");
    let out = String::from_utf8(out).expect("lines are text");
    (
        code,
        out.lines().map(str::to_owned).collect(),
        String::from_utf8(page).expect("the page is text"),
    )
}

#[tokio::test]
async fn a_right_answer_to_every_question_passes_on_both_accounts_and_costs_one_start() {
    let dir = scratch::dir("draw-compare-replay");
    let path = granted(dir.join("starts.ledger"));
    let ledger = open(&path, TOTAL).expect("a new ledger");
    let replies = |route| -> VecDeque<Vec<u8>> {
        right()
            .into_iter()
            .flat_map(|(_, text, draw)| [answered(route, text, draw), answered(route, text, draw)])
            .collect()
    };
    let (chatgpt, key) = (
        peer(replies(Route::ChatGpt)),
        peer(replies(Route::AnthropicKey)),
    );
    let mut session = session(ledger, chatgpt.clone(), key.clone());
    let (code, lines, page) = run(&mut session, &pairs(None)).await;
    assert_eq!(code, 0);
    assert_eq!(lines.len(), 32 + 4 + 1, "{lines:#?}");
    for line in &lines[..32] {
        let counts = if line.contains("account=chatgpt") {
            "input=100 cached=1000 written=0 output=30"
        } else {
            "input=70 cached=2000 written=5 output=40"
        };
        assert!(line.contains(counts), "{line}");
        assert!(line.contains(" starts=1 "), "{line}");
        assert!(line.ends_with(" result=pass"), "{line}");
    }
    assert_eq!(
        lines[32..],
        [
            "summary account=chatgpt tool=built-in pairs=8 passed=8 starts=8",
            "summary account=chatgpt tool=file pairs=8 passed=8 starts=8",
            "summary account=anthropic-key tool=built-in pairs=8 passed=8 starts=8",
            "summary account=anthropic-key tool=file pairs=8 passed=8 starts=8",
            "summary approval chatgpt=16/24 anthropic-key=16/24 total=32/48 key-usd=0.0120400/1.0000000",
        ]
    );
    for request in &key.0.lock().expect("peer").requests {
        let request = String::from_utf8_lossy(request);
        assert!(
            request.contains("\"max_tokens\":4096") && !request.contains("\"max_tokens\":8192")
        );
        assert!(request.contains("\"model\":\"claude-sonnet-5-6\""));
        assert!(request.contains("\"effort\":\"low\""));
    }
    for (route, sent) in Route::ALL.into_iter().zip([chatgpt, key]) {
        let carried: Vec<_> = sent
            .0
            .lock()
            .expect("peer")
            .requests
            .iter()
            .map(|request| {
                let request = String::from_utf8_lossy(request);
                if request.contains("Draws. Short.") {
                    "file"
                } else {
                    "built-in"
                }
            })
            .collect();
        let said: Vec<_> = lines[..32]
            .iter()
            .filter(|line| line.contains(&format!(" account={} ", route.name())))
            .map(|line| {
                if line.contains(" tool=file ") {
                    "file"
                } else {
                    "built-in"
                }
            })
            .collect();
        assert_eq!(carried.len(), 16);
        let alternating = ["built-in", "file", "file", "built-in"];
        assert_eq!(carried, alternating.repeat(4));
        assert_eq!(
            carried, said,
            "each line names the tool its request carried"
        );
    }
    drop(session);
    let written = std::fs::read_to_string(&path).expect("the ledger");
    assert_eq!(
        written.lines().filter(|line| *line == "chatgpt").count(),
        16
    );
    assert_eq!(
        written
            .lines()
            .filter(|line| line.starts_with("anthropic-key "))
            .count(),
        16
    );
    // 70 uncached, 5 written, 2,000 read and 40 out, at the key's prices.
    assert_eq!(
        written.lines().filter(|line| *line == "cost 7525").count(),
        16
    );
    assert_eq!(page.matches("<figure>").count(), 32);
    assert!(page.contains(">Encoder</div>") && page.contains("data:image/jpeg;base64,"));
}

/// Other ways a model may rightly answer, in the shapes the prompt teaches.
const ALSO_RIGHT: [(&str, &str); 16] = [
    (
        "table-and-bars",
        r#"{"records":[{"begin":{"scene":"Fruit","alt":"Fruit"}},{"step":{"put":[{"table":{"id":"FruitTable","cols":["Fruit","Count"],"box":[0,0,360,300]}},{"row":{"id":"RowA","in":"FruitTable","cells":["Apples",4]}},{"row":{"id":"RowB","in":"FruitTable","cells":["Pears",6]}},{"chart":{"id":"Bars","kind":"bar","box":[420,0,360,300],"categories":["Apples","Pears"]}},{"series":{"id":"Counts","in":"Bars","data":[4,7]}}]}},{"step":{"set":[{"target":"RowB","cells":["Pears",7]}]}}]}"#,
    ),
    (
        "two-steps",
        r#"{"records":[{"begin":{"scene":"H","alt":"Home and Away"}},{"step":{"put":[{"node":{"id":"Home","label":"Home","shape":"circle","color":"blue","enter":"fade"}}]}},{"step":{"put":[{"node":{"id":"Away","label":"Away","color":"red"}},{"edge":{"from":"Home","to":"Away"}}]}}]}"#,
    ),
    (
        "change-saved",
        r#"{"records":[{"begin":{"scene":"pipeline","size":[960,600],"alt":"Input, Encoder, Output"}},{"step":{"set":[{"target":"model","label":"Encoder","color":"teal"}]}}]}"#,
    ),
    (
        "two-steps",
        r#"{"records":[{"begin":{"scene":"h","alt":"Home and Away"}},{"step":{"put":[{"node":{"id":"h","label":"Home","shape":"circle","color":"blue","enter":"fade"}}]}},{"step":{"put":[{"node":{"id":"w","label":"Away","color":"red"}},{"edge":{"from":"h","to":"w"}}]}}]}"#,
    ),
    (
        "mark-row",
        r#"{"records":[{"begin":{"scene":"m","surface":"screen","alt":"Invoice"}},{"step":{"put":[{"highlight":{"id":"h","target":{"box":[280,160,700,28]},"style":"box"}}]}}]}}"#,
    ),
    (
        "change-saved",
        r#"{"records":[{"begin":{"scene":"encoder","alt":"Input, Encoder, Output"}},{"step":{"id":"a","put":[{"node":{"id":"i","label":"Input"}},{"node":{"id":"e","label":"Encoder","color":"teal"}},{"node":{"id":"o","label":"Output"}},{"edge":{"id":"x","from":"i","to":"e"}},{"edge":{"id":"y","from":"e","to":"o"}}]}},{"end":{}}]}"#,
    ),
    (
        "change-saved",
        r##"{"records":[{"begin":{"scene":"pipeline","alt":"Input, Encoder, Output"}},{"step":{"id":"swap","remove":["input-model","model-output","model"],"put":[{"node":{"id":"enc","label":"Encoder","color":"#14b8a6"}},{"edge":{"id":"x","from":"input","to":"enc"}},{"edge":{"id":"y","from":"enc","to":"output"}}]}},{"end":{}}]}"##,
    ),
    (
        "water-cycle",
        r#"{"records":[{"begin":{"scene":"water","size":[600,400],"alt":"The water cycle"}},{"step":{"id":"a","put":[{"shape":{"id":"sea","kind":"rect","box":[0,320,600,80],"color":"blue","label":"Sea"}},{"shape":{"id":"cloud","kind":"ellipse","box":[220,20,160,70],"color":"gray"}},{"text":{"id":"t1","at":[300,55],"text":"Condensation","align":"center"}},{"arrow":{"id":"up","from":[120,310],"to":[230,100]}},{"text":{"id":"t2","at":[60,200],"text":"Evaporation"}},{"arrow":{"id":"down","from":[380,100],"to":[470,310]}},{"text":{"id":"t3","at":[450,200],"text":"Precipitation"}},{"arrow":{"id":"flow","from":[560,340],"to":[420,340]}}]}},{"end":{}}]}"#,
    ),
    (
        "table-and-bars",
        r#"{"records":[{"begin":{"scene":"fruit","alt":"Fruit"}},{"step":{"id":"t","put":[{"table":{"id":"t1","cols":["Apples","Pears"],"box":[500,0,300,200]}},{"row":{"id":"r","in":"t1","cells":["4","7"]}}]}},{"step":{"id":"c","put":[{"chart":{"id":"c1","kind":"bar","box":[0,0,400,300],"categories":["Count"]}},{"series":{"id":"a","in":"c1","name":"Apples","data":[4]}},{"series":{"id":"p","in":"c1","name":"Pears","data":[7]}}]}},{"end":{}}]}"#,
    ),
    (
        "group",
        r#"{"records":[{"begin":{"scene":"k","alt":"Kitchen"}},{"step":{"id":"a","put":[{"diagram":{"id":"d","dir":"down"}},{"mermaid":{"in":"d","src":"flowchart TD\nsubgraph Kitchen\nPrep --> Cook\nend\nCook --> Serve"}}]}},{"end":{}}]}"#,
    ),
    (
        "group",
        r#"{"records":[{"begin":{"scene":"k","size":[700,300],"alt":"Kitchen"}},{"step":{"id":"a","put":[{"shape":{"id":"frame","kind":"rect","box":[0,0,420,240],"width":2}},{"text":{"id":"title","at":[210,16],"text":"Kitchen","align":"center"}},{"shape":{"id":"prep","kind":"rect","box":[30,90,140,70],"label":"Prep"}},{"shape":{"id":"cook","kind":"rect","box":[240,90,140,70],"label":"Cook"}},{"shape":{"id":"serve","kind":"rect","box":[520,90,140,70],"label":"Serve"}},{"arrow":{"id":"go","from":{"ref":"cook"},"to":{"ref":"serve"}}}]}},{"end":{}}]}"#,
    ),
    (
        "two-steps",
        r#"{"records":[{"begin":{"scene":"h","alt":"Home and Away"}},{"step":{"id":"a","put":[{"node":{"id":"h","label":"Home","shape":"circle","color":"blue","enter":"fade","dur":600}}]}},{"step":{"id":"b","put":[{"node":{"id":"w","label":"Away","color":"red"}},{"edge":{"id":"e","from":"h","to":"w"}}]}},{"end":{}}]}"#,
    ),
    (
        "two-steps",
        r#"{"records":[{"begin":{"scene":"h","size":[600,300],"alt":"Home and Away"}},{"step":{"id":"a","put":[{"shape":{"id":"h","kind":"circle","at":[120,130],"r":60,"color":"blue"}},{"text":{"id":"ht","at":[120,215],"text":"Home","align":"center"}},{"anim":{"target":"h","track":"opacity","keys":[[0,0],[600,1]]}}]}},{"step":{"id":"b","put":[{"shape":{"id":"w","kind":"rect","box":[400,70,120,120],"color":"red"}},{"text":{"id":"wt","at":[460,215],"text":"Away","align":"center"}},{"arrow":{"id":"e","from":[185,130],"to":[395,130]}}]}},{"end":{}}]}"#,
    ),
    (
        "two-steps",
        r##"{"records":[{"begin":{"scene":"h","size":[600,300],"alt":"Home and Away"}},{"step":{"id":"a","put":[{"shape":{"id":"h","kind":"circle","at":[120,130],"r":60,"fill":"#2563eb","enter":"fade"}},{"text":{"id":"ht","at":{"ref":"h"},"text":"Home","align":"center","enter":"fade"}}]}},{"step":{"id":"b","put":[{"arrow":{"id":"e","from":{"ref":"h"},"to":[395,130]}},{"shape":{"id":"w","kind":"rect","box":[400,70,120,120],"fill":"#dc2626","label":"Away"}}]}},{"end":{}}]}"##,
    ),
    (
        "mark-row",
        r#"{"records":[{"begin":{"scene":"m","surface":"screen","alt":"Invoice"}},{"step":{"id":"a","put":[{"highlight":{"id":"h","target":{"box":[274,156,712,36]},"style":"box"}}]}},{"end":{}}]}"#,
    ),
    (
        "parabola",
        r#"{"records":[{"begin":{"scene":"p","alt":"y = x squared"}},{"step":{"id":"a","put":[{"chart":{"id":"c","kind":"line","title":"y = x²","x":{"min":-3,"max":3,"label":"x"},"y":{"min":0,"max":10,"label":"y"}}},{"series":{"id":"s","in":"c","name":"x²","color":"blue","data":[[-3,9],[-2.6,6.76],[-2.2,4.84],[-1.8,3.24],[-1.4,1.96],[-1,1],[-0.6,0.36],[-0.2,0.04],[0,0],[0.2,0.04],[0.6,0.36],[1,1],[1.4,1.96],[1.8,3.24],[2.2,4.84],[2.6,6.76],[3,9]]}},{"text":{"id":"t","at":[480,40],"text":"vertex at the origin"}}]}},{"end":{}}]}"#,
    ),
];

#[test]
fn other_right_ways_to_draw_an_answer_pass_too() {
    for (name, draw) in ALSO_RIGHT {
        assert_eq!(lacks(name, "", Some(draw)), None, "{name}: {draw}");
    }
}

/// A right answer's case, what to change in it, and what the score then says it lacks.
const WRONG: [(&str, &str, &str, &str); 19] = [
    (
        "change-saved",
        "Encoder\",",
        "Decoder\",",
        "missing=labels,links,colors",
    ),
    (
        "change-saved",
        "\"color\":\"teal\"",
        "\"color\":\"orange\"",
        "missing=colors",
    ),
    (
        "change-saved",
        "\"set\":[",
        "\"remove\":[\"model-output\"],\"set\":[",
        "missing=links",
    ),
    (
        "change-saved",
        "\"label\":\"Encoder\",",
        "",
        "missing=labels,old-label-gone,links,colors",
    ),
    (
        "change-saved",
        "\"target\":\"model\"",
        "\"target\":\"none\"",
        "refused=",
    ),
    ("water-cycle", "condensation", "steam", "missing=labels"),
    ("parabola", "[-1.5,2.25]", "[-1.5,1.5]", "missing=points"),
    ("parabola", "[3,9]", "[2.9,8.41]", "missing=points"),
    (
        "table-and-bars",
        "[\"Pears\",7]",
        "[\"Pears\",6]",
        "missing=cells",
    ),
    (
        "table-and-bars",
        "\"data\":[4,7]",
        "\"data\":[7,4]",
        "missing=bars",
    ),
    (
        "table-and-bars",
        "[420,0,360,300]",
        "[0,320,360,300]",
        "missing=beside",
    ),
    (
        "group",
        "cook[Cook]\\nend\\nserve[Serve]",
        "cook[Cook]\\nserve[Serve]\\nend",
        "missing=group",
    ),
    ("group", "cook-->serve", "serve-->cook", "missing=links"),
    ("two-steps", ",\"enter\":\"fade\"", "", "missing=steps"),
    (
        "two-steps",
        "]}},{\"step\":{\"id\":\"two\",\"put\":[",
        ",",
        "missing=steps",
    ),
    (
        "two-steps",
        "\"from\":{\"ref\":\"home\"},\"to\":{\"ref\":\"away\"}",
        "\"from\":{\"ref\":\"away\"},\"to\":{\"ref\":\"home\"}",
        "missing=links",
    ),
    (
        "two-steps",
        "\"color\":\"red\"",
        "\"color\":\"green\"",
        "missing=colors",
    ),
    (
        "mark-row",
        "[280,160,700,28]",
        "[280,196,700,28]",
        "missing=row",
    ),
    (
        "two-steps",
        "\"away\",\"size\"",
        "\"away\",\"surface\":\"screen\",\"size\"",
        "refused=drawing.NoScreenPicture field=-",
    ),
];

#[test]
fn each_wrong_drawing_fails_for_what_it_lacks() {
    for (name, text, draw) in right() {
        assert_eq!(lacks(name, text, draw), None, "{name}");
    }
    for (name, was, now, want) in WRONG {
        let (_, text, draw) = right()
            .into_iter()
            .find(|(known, ..)| *known == name)
            .expect("a right answer");
        let draw = draw.expect("a drawing");
        let wrong = draw.replacen(was, now, 1);
        assert_ne!(wrong, draw, "{name}: {was}");
        let lacks = lacks(name, text, Some(&wrong)).unwrap_or_else(|| "nothing".to_owned());
        assert!(
            if want == "refused=" {
                lacks.starts_with(want)
            } else {
                lacks == want
            },
            "{name}, {was} -> {now}: {lacks}"
        );
    }
    let missing = |words: &str| Some(format!("missing={words}"));
    let (_, water) = ALSO_RIGHT
        .into_iter()
        .find(|(name, _)| *name == "water-cycle")
        .expect("the free-form water cycle");
    let two_arrows = water.replacen(
        r#",{"arrow":{"id":"flow","from":[560,340],"to":[420,340]}}"#,
        "",
        1,
    );
    assert_eq!(
        lacks("water-cycle", "", Some(&two_arrows)),
        missing("arrows")
    );
    assert_eq!(lacks("group", "Here it is.", None), missing("drawing"));
    assert_eq!(
        lacks("group", "", Some(r#"{"records":[]}"#)).as_deref(),
        Some("refused=scene.BeforeBegin field=$")
    );
    assert_eq!(lacks("mark-row", "Row one.", None), missing("row"));
    for (was, now) in [
        (
            "]}},{\"end\"",
            "]}},{\"step\":{\"id\":\"two\",\"remove\":[\"mark\"]}},{\"end\"",
        ),
        ("\"surface\":\"screen\",", ""),
        (
            "\"style\":\"box\"}}",
            "\"style\":\"box\"}},{\"callout\":{\"id\":\"note\",\"target\":{\"box\":[20,20,80,20]},\"text\":\"Also\"}}",
        ),
    ] {
        let wrong = ROW.replacen(was, now, 1);
        assert_ne!(wrong, ROW, "{was}");
        assert_eq!(lacks("mark-row", "", Some(&wrong)), missing("row"), "{now}");
    }
    assert_eq!(lacks("read-error", "Nothing.", None), missing("words"));
    assert_eq!(
        lacks("read-error", "ACCESS DENIED", Some(ROW)),
        missing("no-drawing")
    );
}

#[test]
fn the_count_outlives_a_restart_and_the_start_past_each_cap_is_refused() {
    let dir = scratch::dir("draw-compare-cap");
    let path = granted(dir.join("starts.ledger"));
    let count = || {
        std::fs::read_to_string(&path)
            .expect("the ledger")
            .lines()
            .skip(1)
            .count()
    };
    for start in 1..=24 {
        let mut ledger = open(&path, TOTAL).expect("as the last run left it");
        assert!(ledger.start(Route::ChatGpt, 0).expect("counted"), "{start}");
        assert_eq!(count(), start);
    }
    let mut ledger = open(&path, TOTAL).expect("as the last run left it");
    assert!(!ledger.start(Route::ChatGpt, 0).expect("no write"));
    assert_eq!(count(), 24, "a refused start isn't one");
    for start in 1..=24 {
        assert!(
            ledger.start(Route::AnthropicKey, 0).expect("counted"),
            "{start}"
        );
    }
    assert!(!ledger.start(Route::AnthropicKey, 0).expect("no write"));
    drop(ledger);
    let mut ledger = open(&path, TOTAL).expect("as the last run left it");
    for route in Route::ALL {
        assert!(!ledger.start(route, 0).expect("no write"));
    }
    assert_eq!(count(), 48);
    assert_eq!(
        ledger.words(),
        "chatgpt=24/24 anthropic-key=24/24 total=48/48 key-usd=0.0000000/1.0000000"
    );
}

#[test]
fn a_spent_budget_a_damaged_ledger_and_a_grant_missing_or_for_another_run_start_nothing() {
    let dir = scratch::dir("draw-compare-ledger");
    let path = granted(dir.join("starts.ledger"));
    let mut ledger = open(&path, 1).expect("a new ledger");
    assert!(
        !ledger.has_room(Route::ChatGpt, 2, 0),
        "one start isn't a pair"
    );
    assert!(ledger.start(Route::ChatGpt, 0).expect("counted"));
    assert!(
        !ledger
            .start(Route::ChatGpt, 0)
            .expect("the run's one start is spent")
    );
    drop(ledger);
    let whole = std::fs::read_to_string(&path).expect("the ledger");
    assert_eq!(whole, format!("{GRANT}chatgpt\n"));
    for (place, tool, want) in [
        ("there", "one", Refused::Place),
        ("here", "two", Refused::Tool),
    ] {
        let grant = Grant {
            place: place.to_owned(),
            tool: tool.to_owned(),
        };
        assert_eq!(
            Ledger::open(&path, &grant, 1, PER_ACCOUNT, TOTAL).expect_err(place),
            want
        );
    }
    for torn in [
        "chatgpt\nchat",
        "chatgpt\nother\n",
        "chatgpt\n\n",
        "chatgpt",
        "chatgpt 5\n",
        "anthropic-key\n",
        "anthropic-key five\n",
        "anthropic-key 5\ncost\n",
        "anthropic-key 5\ncost 5",
        "cost 5\n",
        "anthropic-key 5\ncost 5\ncost 5\n",
    ] {
        std::fs::write(&path, format!("{GRANT}{torn}")).expect("a damaged ledger");
        assert_eq!(open(&path, 1).expect_err(torn), Refused::Unreadable);
    }
    for headless in ["chatgpt\n", GRANT.trim_end(), "\n"] {
        std::fs::write(&path, headless).expect("a ledger without its grant");
        assert_eq!(open(&path, 1).expect_err(headless), Refused::Unreadable);
    }
    std::fs::write(&path, "").expect("an empty file");
    assert_eq!(open(&path, 1).expect_err("empty"), Refused::Missing);
    assert_eq!(std::fs::read_to_string(&path).expect("still there"), "");
    std::fs::remove_file(&path).expect("no file");
    assert_eq!(open(&path, 1).expect_err("missing"), Refused::Missing);
    assert!(!path.exists(), "a missing grant isn't written");
}

#[test]
fn each_account_is_reported_and_the_first_one_missing_is_the_answer() {
    let none = Err(Outcome::NoAccount);
    for (ready, lacks, said) in [
        ([Ok(()), Ok(())], None, ["connected", "connected"]),
        (
            [Err(Outcome::Due), none],
            Some(Outcome::Due),
            ["sign-in-due", "not-connected"],
        ),
        (
            [Ok(()), none],
            Some(Outcome::NoAccount),
            ["connected", "not-connected"],
        ),
    ] {
        let mut out = Vec::new();
        assert_eq!(unready(ready, &mut out).expect("memory"), lacks);
        let [chatgpt, key] = said;
        assert_eq!(
            String::from_utf8(out).expect("text"),
            format!(
                "summary account=chatgpt result={chatgpt}\nsummary account=anthropic-key result={key}\n"
            )
        );
    }
}

/// A peer that reads the ledger as each connection opens, then fails it.
struct Reading(PathBuf, Arc<Mutex<Vec<String>>>);

impl Connect for Reading {
    type Io = tokio::io::DuplexStream;

    fn connect(&self) -> impl Future<Output = io::Result<Self::Io>> {
        let text = std::fs::read_to_string(&self.0).expect("the ledger");
        self.1.lock().expect("reads").push(text);
        std::future::ready(Err(io::ErrorKind::ConnectionRefused.into()))
    }
}

#[tokio::test]
async fn a_start_is_on_disk_before_it_connects_and_a_failed_one_still_counts_and_ends_the_run() {
    let dir = scratch::dir("draw-compare-before");
    let path = granted(dir.join("starts.ledger"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    for run_number in 1..=2 {
        let ledger = open(&path, TOTAL).expect("the ledger");
        let mut session = session(
            ledger,
            Reading(path.clone(), Arc::clone(&seen)),
            peer(Vec::new()),
        );
        let (code, lines, _) = run(&mut session, &pairs(None)).await;
        assert_eq!(code, 20);
        assert!(lines[0].contains(" starts=1 "), "{}", lines[0]);
        assert!(
            lines[0].contains("input=unknown cached=unknown written=unknown output=unknown"),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains(" result=stopped "), "{}", lines[0]);
        assert!(
            lines[1..32]
                .iter()
                .all(|line| line.ends_with(" starts=0 result=not-run")),
            "{lines:#?}"
        );
        assert_eq!(
            lines[36],
            format!(
                "summary approval chatgpt={run_number}/24 anthropic-key=0/24 total={run_number}/48 key-usd=0.0000000/1.0000000"
            )
        );
    }
    assert_eq!(
        *seen.lock().expect("reads"),
        [
            format!("{GRANT}chatgpt\n"),
            format!("{GRANT}chatgpt\nchatgpt\n")
        ]
    );
}

#[tokio::test]
async fn an_account_without_room_for_both_tools_isn_t_connected_to() {
    let dir = scratch::dir("draw-compare-spent");
    let path = granted(dir.join("starts.ledger"));
    for (spent, ran) in [(22, 2), (23, 0)] {
        let before = format!("{GRANT}{}", "anthropic-key 0\n".repeat(spent));
        std::fs::write(&path, before).expect("an almost spent ledger");
        let no = || answered(Route::AnthropicKey, "No.", None);
        let key = peer([no(), no()]);
        let ledger = open(&path, TOTAL).expect("the ledger");
        let mut session = session(ledger, peer(Vec::new()), key.clone());
        let (code, lines, _) = run(&mut session, &pairs(Some("anthropic-key/group"))).await;
        assert_eq!(code, 0);
        assert_eq!(key.0.lock().expect("peer").starts, ran, "{spent}");
        for line in &lines[..2] {
            let want = if ran == 0 {
                " starts=0 result=not-run"
            } else {
                " result=fail missing=drawing"
            };
            assert!(line.ends_with(want), "{line}");
        }
        assert!(
            lines[0].contains(" tool=file "),
            "eleven pairs came before, so the order goes on from there"
        );
    }
}

#[tokio::test]
async fn a_stale_sign_in_ends_the_run_and_counts_nothing() {
    let dir = scratch::dir("draw-compare-stale");
    let path = granted(dir.join("starts.ledger"));
    let chatgpt = peer(Vec::new());
    let ledger = open(&path, TOTAL).expect("the ledger");
    let mut session = session(ledger, chatgpt.clone(), peer(Vec::new()));
    session.bearer = Box::new(|| None);
    let (code, lines, _) = run(&mut session, &pairs(Some("chatgpt/group"))).await;
    assert_eq!(code, 20);
    assert!(
        lines[0].ends_with(" starts=0 result=stopped reason=sign-in-stale"),
        "{}",
        lines[0]
    );
    assert!(lines[1].ends_with(" result=not-run"), "{}", lines[1]);
    assert_eq!(chatgpt.0.lock().expect("peer").starts, 0);
    assert_eq!(std::fs::read_to_string(&path).expect("the ledger"), GRANT);
}

#[tokio::test]
async fn a_call_of_another_tool_isn_t_a_drawing() {
    let dir = scratch::dir("draw-compare-other");
    for route in Route::ALL {
        let other = || {
            let answer = String::from_utf8(answered(route, "Here.", Some(KITCHEN)));
            let answer = answer.expect("the answer is text");
            let renamed = answer.replace("\"name\":\"draw\"", "\"name\":\"drew\"");
            assert_ne!(renamed, answer);
            renamed.into_bytes()
        };
        let ledger = open(&granted(dir.join(route.name())), TOTAL).expect("the ledger");
        let mut session = session(ledger, peer([other(), other()]), peer([other(), other()]));
        let only = format!("{}/group", route.name());
        let (_, lines, _) = run(&mut session, &pairs(Some(&only))).await;
        for line in &lines[..2] {
            assert!(
                line.contains(" draws=0 ") && line.ends_with(" result=fail missing=drawing"),
                "{line}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_chatgpt_answer_past_the_output_limit_is_cut_off_and_the_run_goes_on() {
    let dir = scratch::dir("draw-compare-long");
    let (near, mut far) = tokio::io::duplex(1 << 20);
    let over = json!({"type":"response.output_text.delta","item_id":"m","delta":"x".repeat(ANSWER_BYTES + 1)});
    let unending = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 1000000\r\n\r\ndata: {over}\n\n"
    );
    far.write_all(unending.as_bytes())
        .await
        .expect("the pipe takes it");
    let whole = answered(Route::ChatGpt, &"x".repeat(ANSWER_BYTES), None);
    let chatgpt = Scripted(Arc::new(Mutex::new(Script {
        stream: Some(near),
        responses: [whole].into(),
        ..Script::default()
    })));
    let ledger = open(&granted(dir.join("starts.ledger")), TOTAL).expect("the ledger");
    let mut session = session(ledger, chatgpt, peer(Vec::new()));
    let (code, lines, _) = run(&mut session, &pairs(Some("chatgpt/group"))).await;
    assert_eq!(code, 0);
    assert!(
        lines[0].contains(" starts=1 ") && lines[0].ends_with(" result=cut"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].ends_with(" result=fail missing=drawing"),
        "an answer at the limit is whole: {}",
        lines[1]
    );
    assert_eq!(
        lines[2], "summary account=chatgpt tool=built-in pairs=1 passed=0 starts=1",
        "a cut answer is still that tool's result"
    );
}

#[tokio::test]
async fn a_refused_account_ends_the_run_and_a_cut_answer_doesn_t() {
    let cut = sse(&[
        json!({"type":"message_start","message":{"usage":{"input_tokens":70}}}),
        json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":8192}}),
        json!({"type":"message_stop"}),
    ]);
    let refused = http(
        "429 Too Many Requests",
        "application/json",
        r#"{"type":"error","error":{"type":"rate_limit_error","message":"zqx"}}"#,
    );
    let dir = scratch::dir("draw-compare-refused");
    let ledger = open(&granted(dir.join("starts.ledger")), TOTAL).expect("the ledger");
    let mut session = session(ledger, peer(Vec::new()), peer([cut, refused]));
    let (code, lines, _) = run(
        &mut session,
        &pairs(Some("anthropic-key/group,anthropic-key/parabola")),
    )
    .await;
    assert_eq!(code, 21);
    assert!(
        lines[0].contains(" output=8192 ") && lines[0].ends_with(" result=cut"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].ends_with(" result=stopped reason=refused status=429 code=RateLimited"),
        "{}",
        lines[1]
    );
    assert!(lines[2].ends_with(" result=not-run"), "{}", lines[2]);
    assert_eq!(
        lines[6], "summary account=anthropic-key tool=built-in pairs=0 passed=0 starts=1",
        "an answer whose counterpart stopped isn't compared"
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_trickles_past_two_minutes_ends_the_run() {
    let dir = scratch::dir("draw-compare-slow");
    for route in Route::ALL {
        let (near, far) = tokio::io::duplex(1 << 20);
        let trickle = tokio::spawn(async move {
            let (mut asked, mut answer) = tokio::io::split(far);
            let (mut nowhere, head) = (
                tokio::io::sink(),
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 1000000\r\n\r\n",
            );
            let reply = async {
                answer.write_all(head).await?;
                loop {
                    answer.write_all(b": still thinking\n\n").await?;
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            };
            let read = tokio::io::copy(&mut asked, &mut nowhere);
            let _: (_, io::Result<()>) = tokio::join!(read, reply);
        });
        let slow = Scripted(Arc::new(Mutex::new(Script {
            stream: Some(near),
            ..Script::default()
        })));
        let ledger = open(&granted(dir.join(route.name())), TOTAL).expect("the ledger");
        let mut session = match route {
            Route::ChatGpt => session(ledger, slow, peer(Vec::new())),
            Route::AnthropicKey => session(ledger, peer(Vec::new()), slow),
        };
        let asked = tokio::time::Instant::now();
        let only = format!("{}/group", route.name());
        let (code, lines, _) = run(&mut session, &pairs(Some(&only))).await;
        assert_eq!(code, 20);
        assert_eq!(asked.elapsed().as_secs(), 120);
        assert!(
            lines[0].contains(" starts=1 ") && lines[0].ends_with(" result=stopped reason=timeout"),
            "{}",
            lines[0]
        );
        assert!(lines[1].ends_with(" result=not-run"), "{}", lines[1]);
        trickle.abort();
    }
}

#[tokio::test]
async fn a_line_never_holds_what_the_model_wrote() {
    const MARKER: &str = "zqxcomparesentinel";
    let refused = format!(r#"{{"records":[{{"begin":{{"scene":"{MARKER}","{MARKER}":1}}}}]}}"#);
    let drawn = HOME
        .replace("\"home\"", &format!("\"{MARKER}\""))
        .replace("Home", MARKER);
    let dir = scratch::dir("draw-compare-private");
    let ledger = open(&granted(dir.join("starts.ledger")), TOTAL).expect("the ledger");
    let mut session = session(
        ledger,
        peer([
            answered(Route::ChatGpt, MARKER, Some(&refused)),
            answered(Route::ChatGpt, MARKER, Some(&drawn)),
        ]),
        peer(Vec::new()),
    );
    let (_, lines, page) = run(&mut session, &pairs(Some("chatgpt/two-steps"))).await;
    assert!(lines[0].contains(" result=fail refused="), "{}", lines[0]);
    assert!(lines[1].contains(" result=fail missing="), "{}", lines[1]);
    crate::test_support::assert_no_preview(&lines.join("\n"), MARKER);
    assert!(
        page.contains(&format!("<pre>{refused}</pre>")),
        "the refused call is kept whole"
    );
    let (_, drawn) = page.rsplit_once("<figure>").expect("two figures");
    assert!(
        drawn.contains(MARKER) && !drawn.contains("<pre>"),
        "the drawing itself is kept"
    );
}

#[test]
fn the_page_shows_a_label_as_text_only() {
    let markup = HOME.replace("Home", "<script>Home</script>");
    let pair = &pairs(Some("chatgpt/two-steps"))[0];
    let answer = Answer {
        draws: vec![markup],
        ..Answer::default()
    };
    let figure = judge(pair.case, &answer).figure(pair, 0, "pass");
    assert!(figure.contains("&lt;script&gt;Home&lt;/script&gt;"));
    assert!(!figure.contains("<script>"));
}

#[test]
fn the_page_shows_a_drawing_wider_than_its_canvas_whole() {
    let pair = &pairs(Some("chatgpt/water-cycle"))[0];
    let (_, _, draw) = right()[1];
    let answer = Answer {
        draws: vec![draw.expect("a drawing").to_owned()],
        ..Answer::default()
    };
    let figure = judge(pair.case, &answer).figure(pair, 0, "pass");
    let (_, view) = figure.split_once("viewBox=\"").expect("a drawing");
    let width = view.split(' ').nth(2).expect("a width");
    let width: f32 = width.parse().expect("a number");
    assert!(
        width > 648.0,
        "its four nodes and labels pass 600 units: {width}"
    );
}

#[test]
fn both_tools_get_the_same_question() {
    let offered = tools(FILE, Route::ChatGpt).expect("a tool file");
    let built_in = model_schemas(Origin::Kumo)
        .into_iter()
        .find(|tool| tool.name == "draw")
        .expect("Kumo is offered draw");
    assert!(offered[0] == built_in, "the first arm is the product's own");
    assert_eq!(offered[1].name, "draw");
    assert_eq!(offered[1].description, "Draws. Short.");
    assert_eq!(
        offered[1].parameters,
        json!({"type":"object","properties":{"records":{"type":"array"}}})
    );
    for case in &CASES {
        for route in Route::ALL {
            let [one, two] = offered
                .clone()
                .map(|tool| request(case, route, tool).expect("a request"));
            assert!(one.input == two.input && one.instructions == two.instructions);
            assert!(one.choice == two.choice && one.tools != two.tools);
        }
    }
    assert_eq!(pairs(None).len(), 16);
}

#[test]
fn the_saved_drawing_is_listed_with_its_call_and_result() {
    let tool = tools(FILE, Route::ChatGpt).expect("a tool file")[1].clone();
    let request = request(case("change-saved"), Route::ChatGpt, tool).expect("a request");
    let body = crate::engines::responses::body(&request).expect("a body");
    let input = body["input"].as_array().expect("items");
    assert_eq!(
        input
            .iter()
            .map(|item| item["type"].as_str().expect("a type"))
            .collect::<Vec<_>>(),
        [
            "message",
            "function_call",
            "function_call_output",
            "message",
            "message"
        ]
    );
    let asked = input[4]["content"].as_str().expect("text");
    let (ask, listed) = asked
        .split_once("\nDrawings on screen: ")
        .expect("the product's line");
    assert_eq!(
        ask,
        "Rename Model to Encoder, color it teal and keep both arrows."
    );
    let listed: Value = serde_json::from_str(listed).expect("the line is JSON");
    assert_eq!(listed[0]["begin"]["scene"], "pipeline");
    assert_eq!(
        listed[0]["objects"],
        json!([
            ["input", "node"],
            ["model", "node"],
            ["output", "node"],
            ["input-model", "edge"],
            ["model-output", "edge"]
        ])
    );
}

#[test]
fn only_a_tool_a_budget_within_the_approval_and_known_picks_are_taken() {
    let parse = |args: &[&str]| Ask::parse(&args.iter().map(OsString::from).collect::<Vec<_>>());
    let ask = parse(&["tool.json", "4", "chatgpt/group,chatgpt/group"]).expect("a repeat");
    assert_eq!((ask.budget, ask.picks.len()), (4, 2));
    assert_eq!(parse(&["tool.json", "48"]).expect("all").picks.len(), 16);
    for bad in [
        &[][..],
        &["tool.json"],
        &["tool.json", "49"],
        &["tool.json", "-1"],
        &["tool.json", "1", "group"],
        &["tool.json", "1", "claude-code/group"],
        &["tool.json", "1", "chatgpt/other"],
        &["tool.json", "1", ""],
        &["tool.json", "1", "chatgpt/group", "more"],
    ] {
        assert!(parse(bad).is_none(), "{bad:?}");
    }
    for bad in [
        "",
        "{}",
        r#"{"description":"Draws."}"#,
        r#"{"description":"Draws.","parameters":[]}"#,
        r#"{"description":"Draws.","parameters":{},"name":"draw"}"#,
    ] {
        assert!(offers(bad).is_none(), "{bad}");
    }
}
