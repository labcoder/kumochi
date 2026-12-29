//! The request as a chat body and a round's pieces as turn events; nothing connects.

use std::ops::ControlFlow;

use kumochi_protocol::message::LocalModelId;
use zeroize::Zeroizing;

use super::*;
use crate::connections::chat::request::MAX_ARGUMENT_DEPTH;
use crate::context::Jpeg;

fn model() -> LocalModelId {
    LocalModelId::new("local-model").expect("id")
}

fn said(role: Role, text: &str) -> InputItem {
    InputItem::Message {
        role,
        text: text.to_owned(),
    }
}

/// A stored call, its members in the order the store reads them back.
fn stored(id: &str, arguments: &str) -> InputItem {
    let item = serde_json::json!({
        "id": id,
        "type": "function",
        "function": { "name": "draw", "arguments": arguments },
    });
    InputItem::Native(Opaque::new(serde_json::to_vec(&item).expect("json")).expect("small"))
}

fn answered(id: &str, output: &str) -> InputItem {
    InputItem::FunctionOutput {
        call: CallId::new(id).expect("call"),
        output: output.to_owned(),
    }
}

fn picture() -> Jpeg {
    Jpeg::sealed(Zeroizing::new(vec![0xFF, 0xD8, 0xFF]), [8, 8], None)
}

fn request(input: Vec<InputItem>) -> ModelRequest {
    ModelRequest {
        choice: None,
        instructions: "Be brief.".to_owned(),
        input,
        tools: Vec::new(),
    }
}

fn encoded(input: Vec<InputItem>) -> Result<String, Refused> {
    encode(&model(), &request(input), 4_096, Thinking::Unsaid)
        .map(|body| String::from_utf8(body.json().to_vec()).expect("utf-8"))
}

fn drained(mapper: &mut Mapper) -> Vec<TurnEvent> {
    std::iter::from_fn(|| mapper.pop()).collect()
}

fn item(id: &str, name: &str, arguments: &str) -> Opaque {
    Opaque::new(
        Call {
            id,
            name,
            arguments,
        }
        .written()
        .into_bytes(),
    )
    .expect("small")
}

/// A round's text and its calls become one assistant message, its results follow it in call
/// order, and the round's text that the store split in two stays one message.
#[test]
fn a_stored_round_is_sent_as_one_assistant_message_then_its_results() {
    let json = encoded(vec![
        said(Role::User, "Draw"),
        said(Role::Assistant, "Draw"),
        said(Role::Assistant, "ing."),
        stored("call_0", "{}"),
        stored("call_1", r#"{"shapes":[]}"#),
        answered("call_0", "one"),
        answered("call_1", "two"),
        said(Role::Assistant, "Done."),
        said(Role::User, "Next"),
    ]);
    assert_eq!(
        json.as_deref(),
        Ok(concat!(
            r#"{"model":"local-model","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Draw"},"#,
            r#"{"role":"assistant","content":"Drawing.","tool_calls":["#,
            r#"{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{}"}},"#,
            r#"{"id":"call_1","type":"function","function":{"name":"draw","arguments":"{\"shapes\":[]}"}}]},"#,
            r#"{"role":"tool","tool_call_id":"call_0","content":"one"},{"role":"tool","tool_call_id":"call_1","content":"two"},"#,
            r#"{"role":"assistant","content":"Done."},{"role":"user","content":"Next"}],"max_tokens":4096,"stream":true}"#,
        ))
    );
}

/// A round with no text before its call sends an assistant message whose content is empty.
#[test]
fn a_call_with_no_text_before_it_gets_an_empty_assistant_message() {
    let json = encoded(vec![
        said(Role::User, "Draw"),
        stored("call_0", "{}"),
        answered("call_0", "one"),
        said(Role::User, "Next"),
    ]);
    assert_eq!(
        json.as_deref(),
        Ok(concat!(
            r#"{"model":"local-model","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Draw"},"#,
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{}"}}]},"#,
            r#"{"role":"tool","tool_call_id":"call_0","content":"one"},{"role":"user","content":"Next"}],"max_tokens":4096,"stream":true}"#,
        ))
    );
}

/// The screen's lines join the user message they follow, each as a `Kumochi note:`, beside its
/// picture or without one. Mutation: refuse a developer line after its user message.
#[test]
fn a_screens_lines_join_their_user_message_as_notes() {
    let pictured = encoded(vec![
        said(Role::User, "Look"),
        InputItem::Image(picture()),
        said(Role::Developer, "A picture."),
        said(Role::Developer, "Pointed."),
    ]);
    assert_eq!(
        pictured.as_deref(),
        Ok(concat!(
            r#"{"model":"local-model","messages":[{"role":"system","content":"Be brief."},"#,
            r#"{"role":"user","content":[{"type":"text","text":"Look\n\nKumochi note:\nA picture.\n\nKumochi note:\nPointed."},"#,
            r#"{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,/9j/"}}]}],"max_tokens":4096,"stream":true}"#,
        ))
    );
    let unseen = encoded(vec![
        said(Role::User, "Look"),
        said(Role::Developer, "None."),
    ]);
    assert_eq!(
        unseen.as_deref(),
        Ok(concat!(
            r#"{"model":"local-model","messages":[{"role":"system","content":"Be brief."},"#,
            r#"{"role":"user","content":"Look\n\nKumochi note:\nNone."}],"max_tokens":4096,"stream":true}"#,
        ))
    );
}

/// Mutation: write every label before the first picture.
#[test]
fn several_pictures_join_their_user_message_each_after_its_label() {
    let label = |at| InputItem::ImageLabel(format!("Image {at}:"));
    let other = Jpeg::sealed(Zeroizing::new(vec![0xFF, 0xD8, 0xFF, 1]), [8, 8], None);
    let pictured = encoded(vec![
        said(Role::User, "Look"),
        label(1),
        InputItem::Image(picture()),
        label(2),
        InputItem::Image(other),
        said(Role::Developer, "Two."),
    ]);
    assert_eq!(
        pictured.as_deref(),
        Ok(concat!(
            r#"{"model":"local-model","messages":[{"role":"system","content":"Be brief."},"#,
            r#"{"role":"user","content":[{"type":"text","text":"Look\n\nKumochi note:\nTwo."},"#,
            r#"{"type":"text","text":"Image 1:"},{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,/9j/"}},"#,
            r#"{"type":"text","text":"Image 2:"},{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,/9j/AQ=="}}]}],"max_tokens":4096,"stream":true}"#,
        ))
    );
}

#[test]
fn what_a_chat_body_cannot_carry_is_refused() {
    let call = CallId::new("call_0").expect("call");
    let chatgpt =
        br#"{"type":"function_call","call_id":"call_0","name":"draw","arguments":"{}"}"#.to_vec();
    let rows: Vec<(&str, Vec<InputItem>)> = vec![
        (
            "developer line with no user message",
            vec![said(Role::Developer, "Note"), said(Role::User, "Hi")],
        ),
        (
            "developer line after an answer",
            vec![
                said(Role::User, "Hi"),
                said(Role::Assistant, "Hello"),
                said(Role::Developer, "Note"),
            ],
        ),
        (
            "history call",
            vec![
                said(Role::User, "Hi"),
                InputItem::FunctionCall {
                    call,
                    name: "draw".to_owned(),
                    arguments: "{}".to_owned(),
                },
            ],
        ),
        (
            "screen draw",
            vec![
                said(Role::User, "Hi"),
                InputItem::ScreenDraw(Opaque::new(chatgpt.clone()).expect("small")),
            ],
        ),
        (
            "another route's item",
            vec![
                said(Role::User, "Hi"),
                InputItem::Native(Opaque::new(chatgpt).expect("small")),
            ],
        ),
        (
            "picture with no user message",
            vec![InputItem::Image(picture()), said(Role::User, "Hi")],
        ),
        (
            "picture after an answer",
            vec![
                said(Role::User, "Hi"),
                said(Role::Assistant, "Hello"),
                InputItem::Image(picture()),
            ],
        ),
        (
            "second picture",
            vec![
                said(Role::User, "Hi"),
                InputItem::Image(picture()),
                InputItem::Image(picture()),
            ],
        ),
        (
            "call without its result",
            vec![said(Role::User, "Hi"), stored("call_0", "{}")],
        ),
    ];
    for (row, input) in rows {
        assert_eq!(encoded(input), Err(Refused), "{row}");
    }
}

/// Text arrives as it streams, each call starts and grows as its pieces arrive, and only the
/// round's end makes each call ready with its stored item, in index order.
#[test]
fn a_rounds_pieces_become_events_in_order_and_its_calls_ready_at_its_end() {
    let mut mapper = Mapper::new(&request(Vec::new()));
    for piece in [
        Piece::Text("Hi"),
        Piece::Text(" there"),
        Piece::CallStarted {
            index: 0,
            id: "call_a",
            name: "draw",
        },
        Piece::CallArguments {
            index: 0,
            delta: r#"{"a""#,
        },
        Piece::CallStarted {
            index: 1,
            id: "call_b",
            name: "launch_rockets",
        },
        Piece::CallArguments {
            index: 1,
            delta: "{}",
        },
        Piece::CallArguments {
            index: 0,
            delta: ":1}",
        },
    ] {
        assert_eq!(mapper.piece(piece), ControlFlow::Continue(()));
    }
    let (a, b) = (
        CallId::new("call_a").expect("call"),
        CallId::new("call_b").expect("call"),
    );
    assert_eq!(
        drained(&mut mapper),
        vec![
            TurnEvent::TextDelta("Hi there".to_owned()),
            TurnEvent::ToolCallStarted {
                call: a.clone(),
                name: ToolName::Draw,
            },
            TurnEvent::ToolArgsDelta {
                call: a.clone(),
                delta: r#"{"a""#.to_owned(),
            },
            TurnEvent::ToolCallStarted {
                call: b.clone(),
                name: ToolName::Unknown,
            },
            TurnEvent::ToolArgsDelta {
                call: b.clone(),
                delta: "{}".to_owned(),
            },
            TurnEvent::ToolArgsDelta {
                call: a.clone(),
                delta: ":1}".to_owned(),
            },
        ]
    );
    assert_eq!(mapper.end(End::ToolCalls), Ok(()));
    let first =
        br#"{"id":"call_a","type":"function","function":{"name":"draw","arguments":"{\"a\":1}"}}"#;
    assert_eq!(
        drained(&mut mapper),
        vec![
            TurnEvent::ToolCallReady {
                call: a,
                args: r#"{"a":1}"#.to_owned(),
            },
            TurnEvent::OutputItem {
                index: 0,
                item: Opaque::new(first.to_vec()).expect("small"),
            },
            TurnEvent::ToolCallReady {
                call: b,
                args: "{}".to_owned(),
            },
            TurnEvent::OutputItem {
                index: 1,
                item: item("call_b", "launch_rockets", "{}"),
            },
        ]
    );
    let read = Call::stored(first).expect("the stored item reads back");
    assert_eq!(
        (read.call().id, read.call().name, read.call().arguments),
        ("call_a", "draw", r#"{"a":1}"#)
    );
}

#[test]
fn a_round_that_stops_readies_nothing() {
    let mut mapper = Mapper::new(&request(Vec::new()));
    assert_eq!(mapper.piece(Piece::Text("Hi")), ControlFlow::Continue(()));
    assert_eq!(mapper.end(End::Stop), Ok(()));
    assert_eq!(
        drained(&mut mapper),
        vec![TurnEvent::TextDelta("Hi".to_owned())]
    );
}

/// A server that reuses a call id the request sent back can't make the call ledger confuse the
/// new call with the answered one.
#[test]
fn a_call_reusing_an_id_the_request_sent_is_refused() {
    let request = request(vec![
        said(Role::User, "Draw"),
        stored("call_0", "{}"),
        answered("call_0", "one"),
        said(Role::User, "Again"),
    ]);
    for (id, flow) in [
        ("call_0", ControlFlow::Break(())),
        ("call_1", ControlFlow::Continue(())),
    ] {
        let mut mapper = Mapper::new(&request);
        let started = mapper.piece(Piece::CallStarted {
            index: 0,
            id,
            name: "draw",
        });
        assert_eq!(started, flow, "{id}");
    }
}

/// Every call of a round must read as one JSON object within its depth and item limits, or the
/// round fails and none of its calls, not even an earlier good one, becomes ready.
#[test]
fn arguments_that_are_not_one_object_fail_the_round_and_ready_no_call() {
    let deep = |depth: usize| format!("{}{{{}", "{\"a\":".repeat(depth - 1), "}".repeat(depth));
    let overhead = Call {
        id: "call_b",
        name: "draw",
        arguments: r#"{"a":""}"#,
    }
    .written()
    .len();
    let sized = |len: usize| format!(r#"{{"a":"{}"}}"#, "x".repeat(len - overhead));
    let rows: Vec<(String, Result<(), Broken>)> = vec![
        (String::new(), Err(Broken::Protocol)),
        ("[]".to_owned(), Err(Broken::Protocol)),
        ("\"text\"".to_owned(), Err(Broken::Protocol)),
        ("{".to_owned(), Err(Broken::Protocol)),
        (r#"{"a":1,"a":2}"#.to_owned(), Err(Broken::Protocol)),
        ("{} {}".to_owned(), Err(Broken::Protocol)),
        (deep(MAX_ARGUMENT_DEPTH), Ok(())),
        (deep(MAX_ARGUMENT_DEPTH + 1), Err(Broken::Protocol)),
        (sized(Opaque::MAX), Ok(())),
        (sized(Opaque::MAX + 1), Err(Broken::Protocol)),
    ];
    for (arguments, ended) in rows {
        let mut mapper = Mapper::new(&request(Vec::new()));
        for piece in [
            Piece::CallStarted {
                index: 0,
                id: "call_a",
                name: "draw",
            },
            Piece::CallArguments {
                index: 0,
                delta: "{}",
            },
            Piece::CallStarted {
                index: 1,
                id: "call_b",
                name: "draw",
            },
            Piece::CallArguments {
                index: 1,
                delta: &arguments,
            },
        ] {
            assert_eq!(mapper.piece(piece), ControlFlow::Continue(()));
        }
        assert_eq!(drained(&mut mapper).len(), 4);
        assert_eq!(mapper.end(End::ToolCalls), ended, "{}", arguments.len());
        let ready = drained(&mut mapper).len();
        assert_eq!(
            ready,
            if ended.is_ok() { 4 } else { 0 },
            "{}",
            arguments.len()
        );
    }
}

#[test]
fn debug_never_prints_text_or_arguments() {
    const MARKER: &str = "MARKER-7f3a";
    let mut mapper = Mapper::new(&request(vec![stored(
        "call_0",
        &format!(r#"{{"m":"{MARKER}"}}"#),
    )]));
    for piece in [
        Piece::Text(MARKER),
        Piece::CallStarted {
            index: 0,
            id: "call_a",
            name: "draw",
        },
        Piece::CallArguments {
            index: 0,
            delta: MARKER,
        },
    ] {
        assert_eq!(mapper.piece(piece), ControlFlow::Continue(()));
    }
    let call = Call::stored(item("call_b", "draw", &format!(r#"{{"m":"{MARKER}"}}"#)).bytes())
        .expect("stored");
    let printed = format!("{mapper:?} {call:?}");
    assert!(!printed.contains(MARKER), "{printed}");
    assert!(
        !printed.contains(&format!("{:?}", MARKER.as_bytes())),
        "{printed}"
    );
}
