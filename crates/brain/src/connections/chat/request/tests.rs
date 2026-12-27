//! The body's exact bytes and every refusal; nothing connects.

use serde_json::json;

use super::*;

fn model() -> LocalModelId {
    LocalModelId::new("qwen3-4b").expect("id")
}

fn user(text: &str) -> Message<'_> {
    Message::User {
        text,
        pictures: &[],
    }
}

/// A sealed capture of `len` bytes that starts like a JPEG and holds `fill` after.
fn sealed(len: usize, fill: &[u8]) -> Jpeg {
    let bytes = [0xFF, 0xD8, 0xFF]
        .iter()
        .chain(fill.iter().cycle())
        .take(len)
        .copied()
        .collect();
    Jpeg::sealed(Zeroizing::new(bytes), [8, 8], None)
}

fn json_of(messages: &[Message<'_>], tools: &[ToolSchema]) -> Result<String, Refused> {
    ChatBody::new(
        &model(),
        messages,
        tools,
        MAX_OUTPUT_TOKENS,
        Thinking::Unsaid,
    )
    .map(|body| String::from_utf8(body.json().to_vec()).expect("utf-8"))
}

#[test]
fn a_text_only_body_keeps_its_exact_bytes() {
    let json = json_of(
        &[
            Message::System("Be brief."),
            user("Hi \"there\"\r\nHost: evil"),
        ],
        &[],
    );
    assert_eq!(
        json.as_deref(),
        Ok(
            r#"{"model":"qwen3-4b","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Hi \"there\"\r\nHost: evil"}],"max_tokens":4096,"stream":true}"#
        )
    );
}

#[test]
fn a_body_told_not_to_think_says_so_last() {
    let body = ChatBody::new(
        &model(),
        &[user("Hi")],
        &[],
        MAX_OUTPUT_TOKENS,
        Thinking::Off,
    );
    assert_eq!(
        body.expect("body").json(),
        br#"{"model":"qwen3-4b","messages":[{"role":"user","content":"Hi"}],"max_tokens":4096,"stream":true,"reasoning_effort":"none"}"#
    );
}

#[test]
fn an_offer_a_call_and_its_result_are_written_in_the_documented_shape() {
    let draw = ToolSchema {
        name: "draw",
        description: "Draws on the screen.",
        parameters: json!({"type": "object"}),
    };
    let calls = [Call {
        id: "call_0",
        name: "draw",
        arguments: r#"{"shapes":[]}"#,
    }];
    let json = json_of(
        &[
            user("Draw"),
            Message::Assistant {
                text: "",
                calls: &calls,
            },
            Message::Tool {
                call: "call_0",
                output: r#"{"ok":true}"#,
            },
        ],
        &[draw],
    );
    assert_eq!(
        json.as_deref(),
        Ok(concat!(
            r#"{"model":"qwen3-4b","messages":[{"role":"user","content":"Draw"},"#,
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{\"shapes\":[]}"}}]},"#,
            r#"{"role":"tool","tool_call_id":"call_0","content":"{\"ok\":true}"}],"#,
            r#""tools":[{"type":"function","function":{"name":"draw","description":"Draws on the screen.","parameters":{"type":"object"}}}],"max_tokens":4096,"stream":true}"#,
        ))
    );
}

#[test]
fn a_picture_joins_its_user_message_as_one_data_url_part() {
    let picture = sealed(3, &[]);
    let pictured = ChatBody::new(
        &model(),
        &[Message::User {
            text: "Look",
            pictures: &[Shown {
                label: None,
                picture: &picture,
            }],
        }],
        &[],
        MAX_OUTPUT_TOKENS,
        Thinking::Unsaid,
    )
    .expect("body");
    assert_eq!(
        std::str::from_utf8(pictured.json()),
        Ok(
            r#"{"model":"qwen3-4b","messages":[{"role":"user","content":[{"type":"text","text":"Look"},{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,/9j/"}}]}],"max_tokens":4096,"stream":true}"#
        )
    );
    assert!(pictured.pictured(), "the body says it carries a picture");
    let plain = ChatBody::new(
        &model(),
        &[user("Look")],
        &[],
        MAX_OUTPUT_TOKENS,
        Thinking::Unsaid,
    )
    .expect("body");
    assert!(!plain.pictured(), "a body with no picture says so");
}

#[test]
fn a_second_picture_or_an_unsealed_one_is_refused() {
    let (first, second) = (sealed(3, &[]), sealed(3, &[]));
    let unsealed = Jpeg::new(vec![0xFF, 0xD8, 0xFF]).expect("a JPEG");
    let [one, two, bare] = [&first, &second, &unsealed].map(|picture| {
        [Shown {
            label: None,
            picture,
        }]
    });
    let seen = |pictures| Message::User {
        text: "Look",
        pictures,
    };
    let rows: [(&str, &[Message<'_>], Result<bool, Refused>); 3] = [
        ("one", &[seen(&one)], Ok(true)),
        ("two", &[seen(&one), seen(&two)], Err(Refused)),
        ("unsealed", &[seen(&bare)], Err(Refused)),
    ];
    for (row, messages, expected) in rows {
        let body = ChatBody::new(&model(), messages, &[], MAX_OUTPUT_TOKENS, Thinking::Unsaid)
            .map(|body| body.pictured());
        assert_eq!(body, expected, "{row}");
    }
}

#[test]
fn a_call_without_its_result_or_a_result_without_its_call_is_refused() {
    let call = |id| Call {
        id,
        name: "draw",
        arguments: "{}",
    };
    let (one, two) = ([call("a")], [call("a"), call("b")]);
    let twice = [call("a"), call("a")];
    let asked = |calls| Message::Assistant { text: "", calls };
    let answer = |call| Message::Tool { call, output: "{}" };
    let rows: [(&str, &[Message<'_>], bool); 11] = [
        (
            "paired",
            &[user("Hi"), asked(&two), answer("a"), answer("b")],
            true,
        ),
        (
            "then the user",
            &[user("Hi"), asked(&one), answer("a"), user("Again")],
            true,
        ),
        ("empty", &[], false),
        ("no result", &[user("Hi"), asked(&two), answer("a")], false),
        ("result alone", &[user("Hi"), answer("a")], false),
        (
            "answered twice",
            &[user("Hi"), asked(&one), answer("a"), answer("a")],
            false,
        ),
        (
            "out of order",
            &[user("Hi"), asked(&two), answer("b"), answer("a")],
            false,
        ),
        (
            "repeated in a message",
            &[user("Hi"), asked(&twice), answer("a"), answer("a")],
            false,
        ),
        (
            "repeated across messages",
            &[
                user("Hi"),
                asked(&one),
                answer("a"),
                asked(&one),
                answer("a"),
            ],
            false,
        ),
        (
            "a user before the result",
            &[user("Hi"), asked(&one), user("Wait"), answer("a")],
            false,
        ),
        (
            "ends on the assistant",
            &[
                user("Hi"),
                Message::Assistant {
                    text: "Hello",
                    calls: &[],
                },
            ],
            false,
        ),
    ];
    for (row, messages, built) in rows {
        let body =
            ChatBody::new(&model(), messages, &[], MAX_OUTPUT_TOKENS, Thinking::Unsaid).map(|_| ());
        assert_eq!(body, if built { Ok(()) } else { Err(Refused) }, "{row}");
    }
}

#[test]
fn the_body_and_the_picture_admit_their_exact_limits_and_refuse_one_byte_more() {
    let tools = [ToolSchema {
        name: "draw",
        description: "Draws.",
        parameters: json!({"type": "object"}),
    }];
    let empty = ChatBody::new(
        &model(),
        &[user("")],
        &tools,
        MAX_OUTPUT_TOKENS,
        Thinking::Unsaid,
    )
    .expect("body");
    let room = MAX_REQUEST_BYTES - empty.json().len();
    for (len, fits) in [(room, true), (room + 1, false)] {
        let text = "a".repeat(len);
        let body = ChatBody::new(
            &model(),
            &[user(&text)],
            &tools,
            MAX_OUTPUT_TOKENS,
            Thinking::Unsaid,
        );
        assert_eq!(
            body.map(|body| body.json().len()).ok(),
            fits.then_some(MAX_REQUEST_BYTES),
            "{len}"
        );
    }
    for (len, fits) in [(JPEG_CAP, true), (JPEG_CAP + 1, false)] {
        let picture = sealed(len, b"M");
        let body = ChatBody::new(
            &model(),
            &[Message::User {
                text: "Look",
                pictures: &[Shown {
                    label: None,
                    picture: &picture,
                }],
            }],
            &tools,
            MAX_OUTPUT_TOKENS,
            Thinking::Unsaid,
        );
        assert_eq!(
            body.map(|body| body.pictured()),
            if fits { Ok(true) } else { Err(Refused) },
            "{len}"
        );
    }
}

#[test]
fn debug_never_prints_text_arguments_results_or_picture_bytes() {
    const MARK: &str = "sentinel-7f3a";
    let picture = sealed(64, MARK.as_bytes());
    let calls = [Call {
        id: MARK,
        name: MARK,
        arguments: MARK,
    }];
    let messages = [
        Message::System(MARK),
        Message::User {
            text: MARK,
            pictures: &[Shown {
                label: None,
                picture: &picture,
            }],
        },
        Message::Assistant {
            text: MARK,
            calls: &calls,
        },
        Message::Tool {
            call: MARK,
            output: MARK,
        },
    ];
    let body = ChatBody::new(
        &model(),
        &messages,
        &[],
        MAX_OUTPUT_TOKENS,
        Thinking::Unsaid,
    )
    .expect("body");
    assert!(
        std::str::from_utf8(body.json()).is_ok_and(|json| json.contains(MARK)),
        "the marker reached the body"
    );
    let bytes = format!("{:?}", MARK.as_bytes());
    let list = bytes.trim_matches(['[', ']']);
    for printed in [
        format!("{messages:?}"),
        format!("{calls:?}"),
        format!("{body:?}"),
    ] {
        assert!(
            !printed.contains(MARK) && !printed.contains(list),
            "{printed}"
        );
    }
}

/// A call is stored as its `tool_calls` entry, and only an entry of exactly that shape, in any
/// member order, reads back as a call the encoder sends again.
#[test]
fn a_written_call_reads_back_and_nothing_else_does() {
    let written = Call {
        id: "call_0",
        name: "draw",
        arguments: r#"{"shapes":[]}"#,
    }
    .written();
    assert_eq!(
        written,
        r#"{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{\"shapes\":[]}"}}"#
    );
    let reordered =
        r#"{"function":{"arguments":"{}","name":"draw"},"id":"call_0","type":"function"}"#;
    for entry in [written.as_str(), reordered] {
        let read = Call::stored(entry.as_bytes()).expect("a call");
        assert_eq!(read.id(), "call_0", "{entry}");
    }
    let entry = |id: &str, kind: &str, name: &str, arguments: &str| {
        format!(
            r#"{{"id":"{id}","type":"{kind}","function":{{"name":"{name}","arguments":"{arguments}"}}}}"#
        )
    };
    let longest = "n".repeat(MAX_NAME_BYTES);
    let id = "i".repeat(64);
    let read =
        Call::stored(entry(&id, "function", &longest, "{}").as_bytes()).expect("at the caps");
    let read = read.call();
    assert_eq!(
        (read.id, read.name, read.arguments),
        (id.as_str(), longest.as_str(), "{}")
    );
    for (row, refused) in [
        ("empty id", entry("", "function", "draw", "{}")),
        ("long id", entry(&"i".repeat(65), "function", "draw", "{}")),
        ("non-ASCII id", entry("cäll", "function", "draw", "{}")),
        ("empty name", entry("call_0", "function", "", "{}")),
        (
            "long name",
            entry("call_0", "function", &format!("{longest}n"), "{}"),
        ),
        ("another type", entry("call_0", "tool", "draw", "{}")),
        ("array arguments", entry("call_0", "function", "draw", "[]")),
        (
            "repeated argument",
            entry("call_0", "function", "draw", r#"{\"a\":1,\"a\":2}"#),
        ),
        (
            "no type",
            r#"{"id":"call_0","function":{"name":"draw","arguments":"{}"}}"#.to_owned(),
        ),
        (
            "an extra member",
            r#"{"id":"call_0","type":"function","index":0,"function":{"name":"draw","arguments":"{}"}}"#.to_owned(),
        ),
        (
            "an extra function member",
            r#"{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{}","strict":true}}"#.to_owned(),
        ),
        (
            "parsed arguments",
            r#"{"id":"call_0","type":"function","function":{"name":"draw","arguments":{}}}"#.to_owned(),
        ),
        (
            "a repeated member",
            r#"{"id":"call_0","id":"call_1","type":"function","function":{"name":"draw","arguments":"{}"}}"#.to_owned(),
        ),
    ] {
        assert!(Call::stored(refused.as_bytes()).is_none(), "{row}");
    }
}
