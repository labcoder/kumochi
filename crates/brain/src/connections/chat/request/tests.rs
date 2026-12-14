//! The body's exact bytes and every refusal; nothing connects.

use serde_json::json;

use super::*;

fn model() -> ModelSlug {
    ModelSlug::new("qwen3-4b").expect("slug")
}

fn user(text: &str) -> Message<'_> {
    Message::User {
        text,
        picture: None,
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
    Jpeg::sealed(
        Zeroizing::new(bytes),
        [8, 8],
        #[cfg(windows)]
        None,
    )
}

fn json_of(messages: &[Message<'_>], tools: &[ToolSchema]) -> Result<String, Refused> {
    ChatBody::new(&model(), messages, tools)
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
            r#"{"model":"qwen3-4b","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Hi \"there\"\r\nHost: evil"}],"stream":true}"#
        )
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
            r#""tools":[{"type":"function","function":{"name":"draw","description":"Draws on the screen.","parameters":{"type":"object"}}}],"stream":true}"#,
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
            picture: Some(&picture),
        }],
        &[],
    )
    .expect("body");
    assert_eq!(
        std::str::from_utf8(pictured.json()),
        Ok(
            r#"{"model":"qwen3-4b","messages":[{"role":"user","content":[{"type":"text","text":"Look"},{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,/9j/"}}]}],"stream":true}"#
        )
    );
    assert!(pictured.pictured(), "the body says it carries a picture");
    let plain = ChatBody::new(&model(), &[user("Look")], &[]).expect("body");
    assert!(!plain.pictured(), "a body with no picture says so");
}

#[test]
fn a_second_picture_or_an_unsealed_one_is_refused() {
    let (first, second) = (sealed(3, &[]), sealed(3, &[]));
    let unsealed = Jpeg::new(vec![0xFF, 0xD8, 0xFF]).expect("a JPEG");
    let seen = |picture| Message::User {
        text: "Look",
        picture: Some(picture),
    };
    let rows: [(&str, &[Message<'_>], Result<bool, Refused>); 3] = [
        ("one", &[seen(&first)], Ok(true)),
        ("two", &[seen(&first), seen(&second)], Err(Refused)),
        ("unsealed", &[seen(&unsealed)], Err(Refused)),
    ];
    for (row, messages, expected) in rows {
        let body = ChatBody::new(&model(), messages, &[]).map(|body| body.pictured());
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
        let body = ChatBody::new(&model(), messages, &[]).map(|_| ());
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
    let empty = ChatBody::new(&model(), &[user("")], &tools).expect("body");
    let room = MAX_REQUEST_BYTES - empty.json().len();
    for (len, fits) in [(room, true), (room + 1, false)] {
        let text = "a".repeat(len);
        let body = ChatBody::new(&model(), &[user(&text)], &tools);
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
                picture: Some(&picture),
            }],
            &tools,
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
            picture: Some(&picture),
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
    let body = ChatBody::new(&model(), &messages, &[]).expect("body");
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
