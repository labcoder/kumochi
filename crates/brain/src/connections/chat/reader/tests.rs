//! The reader over synthetic streams in the documented shapes and recorded ones; no socket.

use super::*;

const TEXT: &[u8] = include_bytes!("../../../../fixtures/local/synthetic-llama-server-text.sse");
const LLAMA_SERVER: &[u8] =
    include_bytes!("../../../../fixtures/local/llama-server-b12774-text.sse");
const OLLAMA_THINKING: &[u8] =
    include_bytes!("../../../../fixtures/local/ollama-0.40.19-thinking-text.sse");
const DOCUMENTED_CALL: &[u8] =
    include_bytes!("../../../../fixtures/local/synthetic-documented-tool-call.sse");
const WHOLE_CALL: &[u8] =
    include_bytes!("../../../../fixtures/local/synthetic-whole-tool-call.sse");
const LLAMA_SERVER_CALL: &[u8] =
    include_bytes!("../../../../fixtures/local/llama-server-b12774-tool-call.sse");
const OLLAMA_CALL: &[u8] =
    include_bytes!("../../../../fixtures/local/ollama-0.40.19-tool-call.sse");
const LLAMA_SERVER_ANSWER: &[u8] =
    include_bytes!("../../../../fixtures/local/llama-server-b12774-tool-result-answer.sse");
const OLLAMA_ANSWER: &[u8] =
    include_bytes!("../../../../fixtures/local/ollama-0.40.19-tool-result-answer.sse");
const LLAMA_SERVER_PICTURE: &[u8] =
    include_bytes!("../../../../fixtures/local/llama-server-b12774-picture.sse");
const OLLAMA_PICTURE: &[u8] =
    include_bytes!("../../../../fixtures/local/ollama-0.40.19-picture.sse");

fn chunk(choice: &str) -> String {
    format!("data: {{\"object\":\"chat.completion.chunk\",\"choices\":[{choice}]}}\n\n")
}

fn delta(content: &str) -> String {
    chunk(&format!(
        "{{\"index\":0,\"delta\":{{\"content\":\"{content}\"}},\"finish_reason\":null}}"
    ))
}

/// A chunk whose delta carries these `tool_calls` entries.
fn calls(entries: &str) -> String {
    chunk(&format!(
        "{{\"index\":0,\"delta\":{{\"tool_calls\":[{entries}]}},\"finish_reason\":null}}"
    ))
}

/// The entry that starts call `index` as `id`, naming `name`.
fn start(index: usize, id: &str, name: &str) -> String {
    format!(
        "{{\"index\":{index},\"id\":\"{id}\",\"type\":\"function\",\"function\":{{\"name\":\"{name}\",\"arguments\":\"\"}}}}"
    )
}

/// The entry that carries more of call `index`'s arguments.
fn more(index: usize, arguments: &str) -> String {
    format!("{{\"index\":{index},\"function\":{{\"arguments\":\"{arguments}\"}}}}")
}

const STOP: &str =
    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
const CALLED: &str =
    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n";
const DONE: &str = "data: [DONE]\n\n";

/// A piece the reader handed out, owned.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Got {
    Text(String),
    Started(usize, String, String),
    Arguments(usize, String),
}

/// Each piece fed in order, then the body's end: what was handed out and how it ended.
fn pieces(stream: &[&[u8]]) -> (Vec<Got>, Result<End, Broken>) {
    refusing(stream, |_| false)
}

/// As [`pieces`], to a consumer that breaks at each piece `refuse` names.
fn refusing(stream: &[&[u8]], refuse: impl Fn(&Got) -> bool) -> (Vec<Got>, Result<End, Broken>) {
    let mut reader = Reader::default();
    let mut got = Vec::new();
    let mut on = |piece: Piece<'_>| {
        let piece = match piece {
            Piece::Text(text) => Got::Text(text.to_owned()),
            Piece::CallStarted { index, id, name } => {
                Got::Started(index, id.to_owned(), name.to_owned())
            }
            Piece::CallArguments { index, delta } => Got::Arguments(index, delta.to_owned()),
        };
        let flow = if refuse(&piece) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        };
        got.push(piece);
        flow
    };
    for piece in stream {
        if let Err(broken) = reader.feed(piece, &mut on) {
            return (got, Err(broken));
        }
    }
    (got, reader.finish())
}

/// The text handed out, and how the stream ended.
fn read(stream: &[&[u8]]) -> (String, Result<End, Broken>) {
    let (got, end) = pieces(stream);
    let text = got
        .into_iter()
        .filter_map(|got| match got {
            Got::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    (text, end)
}

/// Strings joined, then the body's end.
fn joined(stream: &[&str]) -> (Vec<Got>, Result<End, Broken>) {
    pieces(&[stream.concat().as_bytes()])
}

/// `stream` fed whole and one byte at a time; both must agree.
fn whole_and_split(stream: &[u8]) -> (Vec<Got>, Result<End, Broken>) {
    let whole = pieces(&[stream]);
    let bytes: Vec<&[u8]> = stream.chunks(1).collect();
    assert_eq!(pieces(&bytes), whole, "split byte by byte");
    whole
}

fn started(index: usize, id: &str) -> Got {
    Got::Started(index, id.to_owned(), "draw".to_owned())
}

fn arguments(index: usize, arguments: &str) -> Got {
    Got::Arguments(index, arguments.to_owned())
}

#[test]
fn a_text_stream_completes_once_after_stop_and_done_however_it_is_split() {
    assert_eq!(
        read(&[TEXT]),
        ("Hello from loopback.".to_owned(), Ok(End::Stop))
    );
    let bytes: Vec<&[u8]> = TEXT.chunks(1).collect();
    assert_eq!(
        read(&bytes),
        ("Hello from loopback.".to_owned(), Ok(End::Stop))
    );
    let crlf = String::from_utf8_lossy(TEXT).replace('\n', "\r\n");
    assert_eq!(
        read(&[crlf.as_bytes()]),
        ("Hello from loopback.".to_owned(), Ok(End::Stop))
    );
}

#[test]
fn recorded_streams_hand_out_only_their_answer_however_they_are_split() {
    for recorded in [LLAMA_SERVER, OLLAMA_THINKING] {
        assert_eq!(
            read(&[recorded]),
            ("Hello from loopback.".to_owned(), Ok(End::Stop))
        );
        let bytes: Vec<&[u8]> = recorded.chunks(1).collect();
        assert_eq!(
            read(&bytes),
            ("Hello from loopback.".to_owned(), Ok(End::Stop))
        );
    }
}

#[test]
fn a_call_split_across_deltas_starts_once_and_keeps_every_argument_byte() {
    assert_eq!(
        whole_and_split(DOCUMENTED_CALL),
        (
            vec![
                started(0, "call_synthetic_0"),
                arguments(0, "{\"shapes\""),
                arguments(0, ":[]}"),
            ],
            Ok(End::ToolCalls)
        )
    );
}

#[test]
fn a_call_that_arrives_whole_in_one_delta_reads_the_same() {
    assert_eq!(
        whole_and_split(WHOLE_CALL),
        (
            vec![
                started(0, "call_synthetic_0"),
                arguments(0, "{\"shapes\":[]}")
            ],
            Ok(End::ToolCalls)
        )
    );
}

/// llama-server streams a call's argument pieces after a start that carries the first one;
/// Ollama sends the call whole in one delta. Both end on `tool_calls` after reasoning only.
#[test]
fn recorded_calls_start_once_and_keep_every_argument_byte_however_they_are_split() {
    for (recorded, id, pieces, args) in [
        (
            LLAMA_SERVER_CALL,
            "zTRP3o3FWgFLK1H6Omk6a67X5bJj14JX",
            33,
            r#"{"shapes":[{"kind": "circle", "x": 100, "y": 200, "color": "red"}]}"#,
        ),
        (
            OLLAMA_CALL,
            "l1Z9tktqRHKDagAN9cmdDPBUuBrcNpL2",
            1,
            r#"{"shapes":[{"color":"red","kind":"circle","x":100,"y":200}]}"#,
        ),
    ] {
        let (got, end) = whole_and_split(recorded);
        assert_eq!(end, Ok(End::ToolCalls), "{id}");
        assert_eq!(got.first(), Some(&started(0, id)), "{id}");
        let joined: Vec<&str> = got[1..]
            .iter()
            .map(|piece| match piece {
                Got::Arguments(0, delta) => delta.as_str(),
                other => panic!("{id}: {other:?} after the start"),
            })
            .collect();
        assert_eq!(
            (joined.len(), joined.concat()),
            (pieces, args.to_owned()),
            "{id}"
        );
    }
}

#[test]
fn recorded_answers_after_a_result_or_a_picture_hand_out_only_their_text() {
    for (recorded, answer) in [
        (
            LLAMA_SERVER_ANSWER,
            "I have drawn a red circle at x 100, y 200 on your screen.",
        ),
        (
            OLLAMA_ANSWER,
            "I've drawn a red circle at x 100, y 200 on your screen.",
        ),
        (LLAMA_SERVER_PICTURE, "It is a red circle."),
        (OLLAMA_PICTURE, "It is a red circle."),
    ] {
        let (got, end) = whole_and_split(recorded);
        let text: Vec<&str> = got
            .iter()
            .map(|piece| match piece {
                Got::Text(text) => text.as_str(),
                other => panic!("{answer}: {other:?} in an answer"),
            })
            .collect();
        assert_eq!((text.concat(), end), (answer.to_owned(), Ok(End::Stop)));
    }
}

#[test]
fn two_calls_start_in_index_order_and_keep_their_own_arguments() {
    let stream = [
        delta("Two."),
        calls(&[start(0, "a", "draw"), start(1, "b", "draw")].join(",")),
        calls(&more(1, "{}")),
        delta(" More."),
        calls(&[more(0, "{"), more(0, "}")].join(",")),
        CALLED.to_owned(),
        DONE.to_owned(),
    ];
    assert_eq!(
        whole_and_split(stream.concat().as_bytes()),
        (
            vec![
                Got::Text("Two.".to_owned()),
                started(0, "a"),
                started(1, "b"),
                arguments(1, "{}"),
                Got::Text(" More.".to_owned()),
                arguments(0, "{"),
                arguments(0, "}"),
            ],
            Ok(End::ToolCalls)
        )
    );
}

#[test]
fn a_stream_finishes_on_stop_with_no_call_or_on_tool_calls_with_one() {
    let call = calls(&start(0, "a", "draw"));
    let finish = |reason: &str| {
        chunk(&format!(
            "{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"{reason}\"}}"
        ))
    };
    let (tool, function, filter, length) = (
        finish("tool"),
        finish("function_call"),
        finish("content_filter"),
        finish("length"),
    );
    let rows: [(&str, &[&str], Result<End, Broken>); 13] = [
        ("stop", &[&delta("Hi"), STOP, DONE], Ok(End::Stop)),
        ("tool_calls", &[&call, CALLED, DONE], Ok(End::ToolCalls)),
        (
            "stop with a call",
            &[&call, STOP, DONE],
            Err(Broken::Protocol),
        ),
        (
            "tool_calls with none",
            &[&delta("Hi"), CALLED, DONE],
            Err(Broken::Protocol),
        ),
        ("tool", &[&call, &tool, DONE], Err(Broken::Protocol)),
        (
            "function_call",
            &[&call, &function, DONE],
            Err(Broken::Protocol),
        ),
        (
            "content_filter",
            &[&call, &filter, DONE],
            Err(Broken::Protocol),
        ),
        (
            "length with a call",
            &[&call, &length, DONE],
            Err(Broken::Incomplete),
        ),
        (
            "a second finish",
            &[&call, CALLED, CALLED, DONE],
            Err(Broken::Protocol),
        ),
        (
            "length after tool_calls",
            &[&call, CALLED, &length, DONE],
            Err(Broken::Protocol),
        ),
        (
            "length after stop",
            &[&delta("Hi"), STOP, &length, DONE],
            Err(Broken::Protocol),
        ),
        (
            "a call after the finish",
            &[&delta("Hi"), STOP, &call, DONE],
            Err(Broken::Protocol),
        ),
        (
            "more arguments after the finish",
            &[&call, CALLED, &calls(&more(0, "{}")), DONE],
            Err(Broken::Protocol),
        ),
    ];
    for (row, stream, end) in rows {
        assert_eq!(joined(stream).1, end, "{row}");
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one row for each way a call breaks its shape"
)]
fn a_call_that_breaks_its_shape_fails_the_stream_and_stays_failed() {
    let first = start(0, "a", "draw");
    let rows: [(&str, String); 20] = [
        (
            "no id",
            r#"{"index":0,"type":"function","function":{"name":"draw","arguments":""}}"#.to_owned(),
        ),
        ("an empty id", start(0, "", "draw")),
        ("a non-ASCII id", start(0, "c\u{e4}ll", "draw")),
        (
            "a mistyped id",
            r#"{"index":0,"id":7,"function":{"name":"draw"}}"#.to_owned(),
        ),
        (
            "a repeated id",
            [first.as_str(), &start(1, "a", "draw")].join(","),
        ),
        (
            "an id on a later entry",
            [
                first.as_str(),
                r#"{"index":0,"id":"a","function":{"arguments":"x"}}"#,
            ]
            .join(","),
        ),
        (
            "a name on a later entry",
            [
                first.as_str(),
                r#"{"index":0,"function":{"name":"draw","arguments":"x"}}"#,
            ]
            .join(","),
        ),
        (
            "a type on a later entry",
            [
                first.as_str(),
                r#"{"index":0,"type":"function","function":{"arguments":"x"}}"#,
            ]
            .join(","),
        ),
        (
            "no name",
            r#"{"index":0,"id":"a","type":"function","function":{"arguments":""}}"#.to_owned(),
        ),
        ("an empty name", start(0, "a", "")),
        ("a first index past zero", start(1, "a", "draw")),
        (
            "a later entry for the next index, with no id",
            [first.as_str(), &more(1, "x")].join(","),
        ),
        (
            "arguments for an index past the next",
            [first.as_str(), &more(2, "x")].join(","),
        ),
        (
            "a mistyped index",
            r#"{"index":"0","id":"a","function":{"name":"draw"}}"#.to_owned(),
        ),
        (
            "a negative index",
            r#"{"index":-1,"id":"a","function":{"name":"draw"}}"#.to_owned(),
        ),
        (
            "arguments that aren't a string",
            r#"{"index":0,"id":"a","function":{"name":"draw","arguments":{}}}"#.to_owned(),
        ),
        (
            "a type other than function",
            r#"{"index":0,"id":"a","type":"custom","function":{"name":"draw"}}"#.to_owned(),
        ),
        ("an entry that isn't an object", "7".to_owned()),
        (
            "another member",
            r#"{"index":0,"id":"a","function":{"name":"draw"},"extra":1}"#.to_owned(),
        ),
        (
            "another function member",
            r#"{"index":0,"id":"a","function":{"name":"draw","strict":true}}"#.to_owned(),
        ),
    ];
    let legacy = chunk(
        r#"{"index":0,"delta":{"function_call":{"name":"draw","arguments":"{}"}},"finish_reason":null}"#,
    );
    let unlisted = chunk(r#"{"index":0,"delta":{"tool_calls":{}},"finish_reason":null}"#);
    let streams = rows
        .iter()
        .map(|(row, entries)| (*row, calls(entries)))
        .chain([
            ("a legacy function_call", legacy),
            ("tool_calls that aren't a list", unlisted),
        ]);
    for (row, bad) in streams {
        let mut reader = Reader::default();
        assert_eq!(
            reader.feed(bad.as_bytes(), &mut |_| ControlFlow::Continue(())),
            Err(Broken::Protocol),
            "{row}"
        );
        let mut later = Vec::new();
        assert_eq!(
            reader.feed(TEXT, &mut |piece| {
                later.push(format!("{piece:?}"));
                ControlFlow::Continue(())
            }),
            Err(Broken::Protocol),
            "{row}"
        );
        assert_eq!(
            (later.len(), reader.finish()),
            (0, Err(Broken::Protocol)),
            "{row}"
        );
    }
}

/// A consumer that takes no calls fails the stream at the first one, so what follows it, an error
/// or the length limit included, can't change the outcome, wherever the reads split.
#[test]
fn a_piece_the_consumer_refuses_fails_the_stream_there_however_it_is_split() {
    let call = |finish: &str| {
        chunk(&format!(
            "{{\"index\":0,\"delta\":{{\"tool_calls\":[{}]}},\"finish_reason\":{finish}}}",
            start(0, "a", "draw")
        ))
    };
    let error = "data: {\"error\":{\"message\":\"x\"}}\n\n";
    let rows = [
        (
            "then an error",
            [delta("Hi"), call("null"), error.to_owned()].concat(),
        ),
        (
            "with the length limit in its choice",
            [delta("Hi"), call("\"length\"")].concat(),
        ),
        (
            "then text and its finish",
            [
                delta("Hi"),
                call("null"),
                delta("late"),
                CALLED.to_owned(),
                DONE.to_owned(),
            ]
            .concat(),
        ),
    ];
    for (row, stream) in rows {
        for cut in 0..=stream.len() {
            let (head, tail) = stream.as_bytes().split_at(cut);
            assert_eq!(
                refusing(&[head, tail], |got| !matches!(got, Got::Text(_))),
                (
                    vec![Got::Text("Hi".to_owned()), started(0, "a")],
                    Err(Broken::Protocol)
                ),
                "{row}, cut at {cut}"
            );
        }
    }
}

#[test]
fn a_stream_cut_anywhere_inside_a_call_is_truncated() {
    for cut in 0..DOCUMENTED_CALL.len() {
        assert_eq!(
            pieces(&[&DOCUMENTED_CALL[..cut]]).1,
            Err(Broken::Truncated),
            "cut at {cut}"
        );
    }
}

#[test]
fn the_call_caps_admit_their_exact_limits_and_refuse_one_more() {
    for (count, end) in [
        (MAX_CALLS, Ok(End::ToolCalls)),
        (MAX_CALLS + 1, Err(Broken::Protocol)),
    ] {
        let mut stream: Vec<String> = (0..count)
            .map(|index| calls(&start(index, &format!("c{index}"), "draw")))
            .collect();
        stream.extend([CALLED.to_owned(), DONE.to_owned()]);
        let (got, ended) = pieces(&[stream.concat().as_bytes()]);
        assert_eq!(
            (got.len(), ended),
            (count.min(MAX_CALLS), end),
            "{count} calls"
        );
    }
    let long = |len| "n".repeat(len);
    let rows = [
        (
            "a 64-byte id",
            start(0, &long(CallId::MAX), "draw"),
            Ok(End::ToolCalls),
        ),
        (
            "a 65-byte id",
            start(0, &long(CallId::MAX + 1), "draw"),
            Err(Broken::Protocol),
        ),
        (
            "a 64-byte name",
            start(0, "a", &long(MAX_NAME_BYTES)),
            Ok(End::ToolCalls),
        ),
        (
            "a 65-byte name",
            start(0, "a", &long(MAX_NAME_BYTES + 1)),
            Err(Broken::Protocol),
        ),
    ];
    for (row, entry, end) in rows {
        assert_eq!(joined(&[&calls(&entry), CALLED, DONE]).1, end, "{row}");
    }
    // The id "a" and the name "draw" count too; the arguments come in four deltas.
    let room = MAX_CALL_BYTES - "a".len() - "draw".len();
    for (len, end) in [
        (room, Ok(End::ToolCalls)),
        (room + 1, Err(Broken::Protocol)),
    ] {
        let quarter = len / 4;
        let parts = [quarter, quarter, quarter, len - 3 * quarter];
        let mut stream = vec![calls(&start(0, "a", "draw"))];
        stream.extend(parts.iter().map(|part| calls(&more(0, &"x".repeat(*part)))));
        stream.extend([CALLED.to_owned(), DONE.to_owned()]);
        let (got, ended) = pieces(&[stream.concat().as_bytes()]);
        let kept: usize = got
            .iter()
            .map(|got| match got {
                Got::Arguments(_, arguments) => arguments.len(),
                _ => 0,
            })
            .sum();
        let before_last = len - parts[3];
        assert_eq!(
            (kept, ended),
            (if end.is_ok() { len } else { before_last }, end),
            "{len} argument bytes"
        );
    }
}

#[test]
fn anything_but_text_then_stop_then_done_fails_and_keeps_earlier_text() {
    let hi = delta("Hi");
    let function = chunk(
        r#"{"index":0,"delta":{"function_call":{"name":"x","arguments":"{}"}},"finish_reason":null}"#,
    );
    let length = chunk(r#"{"index":0,"delta":{},"finish_reason":"length"}"#);
    let tool_stop = chunk(r#"{"index":0,"delta":{},"finish_reason":"tool_calls"}"#);
    let second = chunk(r#"{"index":1,"delta":{"content":"x"},"finish_reason":null}"#);
    let two = format!(
        "data: {{\"choices\":[{0},{0}]}}\n\n",
        r#"{"index":0,"delta":{"content":"x"},"finish_reason":null}"#
    );
    let empty = "data: {\"choices\":[]}\n\n".to_owned();
    let no_delta = chunk(r#"{"index":0,"finish_reason":null}"#);
    let number = chunk(r#"{"index":0,"delta":{"content":7},"finish_reason":null}"#);
    let repeated = "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\",\"finish_reason\":null}]}\n\n".to_owned();
    let error = "data: {\"error\":{\"code\":500,\"message\":\"secret-detail\",\"type\":\"server_error\"}}\n\n".to_owned();
    let refusal =
        chunk(r#"{"index":0,"delta":{"content":null,"refusal":"no"},"finish_reason":null}"#);
    let audio =
        chunk(r#"{"index":0,"delta":{"audio":{"id":"a","data":"AAAA"}},"finish_reason":null}"#);
    let user = chunk(r#"{"index":0,"delta":{"role":"user","content":"x"},"finish_reason":null}"#);
    let cases: [(&[&str], Broken); 17] = [
        (&[&hi, &refusal, STOP, DONE], Broken::Protocol),
        (&[&hi, &audio, STOP, DONE], Broken::Protocol),
        (&[&hi, &user, STOP, DONE], Broken::Protocol),
        (&[&hi, &function], Broken::Protocol),
        (&[&hi, &length, DONE], Broken::Incomplete),
        (&[&hi, &tool_stop], Broken::Protocol),
        (&[&hi, &second], Broken::Protocol),
        (&[&hi, &two], Broken::Protocol),
        (&[&hi, &empty], Broken::Protocol),
        (&[&hi, &no_delta], Broken::Protocol),
        (&[&hi, &number], Broken::Protocol),
        (&[&hi, &repeated], Broken::Protocol),
        (&[&hi, &error], Broken::Provider),
        (&[&hi, DONE], Broken::Protocol),
        (&[&hi, STOP, STOP], Broken::Protocol),
        (&[&hi, STOP, &delta("more")], Broken::Protocol),
        (&[&hi, "data: not json\n\n"], Broken::Protocol),
    ];
    for (stream, broken) in cases {
        let pieces: Vec<&[u8]> = stream.iter().map(|piece| piece.as_bytes()).collect();
        assert_eq!(read(&pieces), ("Hi".to_owned(), Err(broken)), "{stream:?}");
        let joined = stream.concat();
        assert_eq!(
            read(&[joined.as_bytes()]),
            ("Hi".to_owned(), Err(broken)),
            "{stream:?}"
        );
    }
}

#[test]
fn reasoning_is_dropped_and_only_the_answer_is_handed_out() {
    let thinking = chunk(
        r#"{"index":0,"delta":{"role":"assistant","content":null,"reasoning_content":"hmm","refusal":null},"finish_reason":null}"#,
    );
    let ollama = chunk(
        r#"{"index":0,"delta":{"role":"assistant","content":"","reasoning":"hmm"},"finish_reason":null}"#,
    );
    let stream = [thinking.as_str(), &ollama, &delta("Hi"), STOP, DONE].concat();
    assert_eq!(read(&[stream.as_bytes()]), ("Hi".to_owned(), Ok(End::Stop)));
}

/// A role or a delta that says nothing isn't the model's first output; each kind of output is.
#[test]
fn only_what_the_model_produced_is_heard() {
    let of = |delta: &str| chunk(&format!(r#"{{"index":0,"delta":{delta}}}"#));
    for (stream, heard) in [
        (": keep-alive\n\n".to_owned(), false),
        (of(r#"{"role":"assistant"}"#), false),
        (of(r#"{"role":"assistant","content":""}"#), false),
        (of(r#"{"content":null,"reasoning":""}"#), false),
        (of(r#"{"reasoning_content":"","tool_calls":[]}"#), false),
        (of("{}"), false),
        (of(r#"{"reasoning":"hm"}"#), true),
        (of(r#"{"reasoning_content":"hm"}"#), true),
        (delta("Hi"), true),
        (calls(&start(0, "a", "draw")), true),
        (STOP.to_owned(), true),
    ] {
        let mut reader = Reader::default();
        reader
            .feed(stream.as_bytes(), &mut |_| ControlFlow::Continue(()))
            .expect("valid");
        assert_eq!(reader.heard(), heard, "{stream}");
    }
}

#[test]
fn data_after_done_fails_in_the_same_read_or_a_later_one() {
    let hi = delta("Hi");
    let after = [hi.as_str(), STOP, DONE, &delta("late")];
    assert_eq!(read(&[after.concat().as_bytes()]).1, Err(Broken::Protocol));
    let pieces: Vec<&[u8]> = after.iter().map(|piece| piece.as_bytes()).collect();
    assert_eq!(read(&pieces).1, Err(Broken::Protocol));
    assert_eq!(
        read(&[[hi.as_str(), STOP, DONE, DONE].concat().as_bytes()]).1,
        Err(Broken::Protocol)
    );
    let quiet = [hi.as_str(), STOP, DONE, ": keep-alive\n\n"].concat();
    assert_eq!(read(&[quiet.as_bytes()]), ("Hi".to_owned(), Ok(End::Stop)));
    let called = [calls(&start(0, "a", "draw")).as_str(), CALLED, DONE].concat();
    for (row, after, end) in [
        ("a cut comment", ": keep", Ok(End::ToolCalls)),
        (
            "a cut data line",
            "data: {\"choices\"",
            Err(Broken::Protocol),
        ),
        (
            "a data line with no blank line",
            "data: {}\n",
            Err(Broken::Protocol),
        ),
        ("a cut field name", "da", Err(Broken::Protocol)),
    ] {
        let stream = [called.as_str(), after].concat();
        assert_eq!(self::pieces(&[stream.as_bytes()]).1, end, "{row}");
    }
}

#[test]
fn a_stream_without_done_is_truncated() {
    let hi = delta("Hi");
    assert_eq!(read(&[]), (String::new(), Err(Broken::Truncated)));
    assert_eq!(
        read(&[hi.as_bytes()]),
        ("Hi".to_owned(), Err(Broken::Truncated))
    );
    let stopped = [hi.as_str(), STOP].concat();
    assert_eq!(
        read(&[stopped.as_bytes()]),
        ("Hi".to_owned(), Err(Broken::Truncated))
    );
    let partial = [hi.as_str(), STOP, "data: [DONE]"].concat();
    assert_eq!(
        read(&[partial.as_bytes()]),
        ("Hi".to_owned(), Err(Broken::Truncated))
    );
}

#[test]
fn a_failure_stays_failed_after_valid_bytes() {
    let mut reader = Reader::default();
    let mut text = String::new();
    let mut on = |piece: Piece<'_>| {
        if let Piece::Text(delta) = piece {
            text.push_str(delta);
        }
        ControlFlow::Continue(())
    };
    let bad = "data: {\"choices\":[]}\n\n";
    assert_eq!(reader.feed(bad.as_bytes(), &mut on), Err(Broken::Protocol));
    assert_eq!(reader.feed(TEXT, &mut on), Err(Broken::Protocol));
    assert_eq!(reader.finish(), Err(Broken::Protocol));
    assert_eq!(text, "");
}

#[test]
fn the_text_cap_admits_its_exact_limit_and_refuses_one_byte_more() {
    for (len, end) in [
        (MAX_TEXT_BYTES, Ok(End::Stop)),
        (MAX_TEXT_BYTES + 1, Err(Broken::Protocol)),
    ] {
        let half = len / 2;
        let stream = [
            delta(&"a".repeat(half)),
            delta(&"b".repeat(len - half)),
            STOP.to_owned(),
            DONE.to_owned(),
        ]
        .concat();
        let (text, got) = read(&[stream.as_bytes()]);
        assert_eq!(got, end);
        assert_eq!(text.len(), if end.is_ok() { len } else { half });
    }
}

#[test]
fn debug_and_errors_carry_no_stream_text_or_arguments() {
    const MARK: &str = "sentinel-7f3a";
    let mut reader = Reader::default();
    let mut printed = Vec::new();
    let error = format!("data: {{\"error\":{{\"message\":\"{MARK}\"}}}}\n\n");
    let call = calls(&[start(0, MARK, MARK), more(0, MARK)].join(","));
    reader
        .feed([delta(MARK), call].concat().as_bytes(), &mut |piece| {
            printed.push(format!("{piece:?}"));
            ControlFlow::Continue(())
        })
        .expect("text and a call");
    assert_eq!(printed.len(), 3, "a text piece, a start and its arguments");
    let failure = reader
        .feed(error.as_bytes(), &mut |_| ControlFlow::Continue(()))
        .expect_err("error");
    let bytes = format!("{:?}", MARK.as_bytes());
    let list = bytes.trim_matches(['[', ']']);
    printed.extend([format!("{reader:?}"), format!("{failure:?}")]);
    for printed in printed {
        assert!(
            !printed.contains(MARK) && !printed.contains(list),
            "{printed}"
        );
    }
}

/// How long the reader takes over each recording, fed whole, as the before-and-after workload
/// for a change to the reader.
#[test]
#[ignore = "a timing run for the reference machine, not a check: CARGO_PROFILE_DEV_OPT_LEVEL=3 \
            cargo test -p kumochi-brain --lib --locked -- --ignored --exact --nocapture \
            connections::chat::reader::tests::replaying_the_recorded_streams"]
fn replaying_the_recorded_streams() {
    const ROUNDS: u32 = 20_000;
    for (name, recorded) in [("llama-server", LLAMA_SERVER), ("ollama", OLLAMA_THINKING)] {
        let mut bytes = 0;
        let began = std::time::Instant::now();
        for _ in 0..ROUNDS {
            let mut reader = Reader::default();
            reader
                .feed(recorded, &mut |piece| {
                    if let Piece::Text(text) = piece {
                        bytes += text.len();
                    }
                    ControlFlow::Continue(())
                })
                .expect("a recording reads");
            assert_eq!(reader.finish(), Ok(End::Stop));
        }
        let each = began.elapsed() / ROUNDS;
        println!(
            "{name}: {} ns per stream, {bytes} text bytes",
            each.as_nanos()
        );
    }
}
