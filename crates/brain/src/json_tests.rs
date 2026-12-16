use serde_json::json;

use super::{members, rows};

#[test]
fn members_are_read_in_order_each_value_exactly_as_written() {
    let object = r#" { "a" : 1.50 , "b\"c":"x\\\"}" ,"d":[{"e":[true]},null], "f":{}, "g":-2e3 } "#;
    assert_eq!(
        members(object),
        Some(vec![
            ("a".to_owned(), "1.50"),
            ("b\"c".to_owned(), r#""x\\\"}""#),
            ("d".to_owned(), r#"[{"e":[true]},null]"#),
            ("f".to_owned(), "{}"),
            ("g".to_owned(), "-2e3"),
        ])
    );
    assert_eq!(members("{}"), Some(Vec::new()));
    for refused in ["[1]", "\"a\"", r#"{"a":1} x"#, r#"{"a":1"#, ""] {
        assert_eq!(members(refused), None, "{refused}");
    }
}

#[test]
fn rows_read_each_member_literally_and_drop_an_ambiguous_one() {
    let body = r#"{"rows":[
        {"a":1,"b":{"$serde_json::private::RawValue":"true"}},
        {"a":1,"a":2,"c":[{"d":0,"d":1}],"e":"kept"},
        {}
    ],"other":0}"#;
    assert_eq!(
        rows(body, "rows"),
        Some(vec![
            json!({"a": 1, "b": {"$serde_json::private::RawValue": "true"}}),
            json!({"e": "kept"}),
            json!({}),
        ])
    );
    assert_eq!(rows(r#"{"rows":[]}"#, "rows"), Some(Vec::new()));
    for refused in [
        r#"{"rows":[{"a":1},2]}"#,
        r#"{"rows":{"a":1}}"#,
        r#"{"rows":[],"rows":[]}"#,
        r#"{"other":[]}"#,
        r#"[{"rows":[]}]"#,
    ] {
        assert_eq!(rows(refused, "rows"), None, "{refused}");
    }
}
