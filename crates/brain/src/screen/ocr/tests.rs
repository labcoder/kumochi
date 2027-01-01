use super::*;

fn word(text: &str, left: f32) -> Word {
    Word {
        text: Zeroizing::new(text.into()),
        bounds: [left, 4.0, 6.0, 9.0],
    }
}

#[test]
fn only_a_unique_whole_phrase_on_one_line_moves_a_mark() {
    let lines = vec![
        vec![word("código", 2.0), word("4172.", 12.0)],
        vec![word("4172", 8.0), word("14172", 18.0)],
    ];
    assert_eq!(unique(&lines, "código 4172"), Some([2.0, 4.0, 18.0, 13.0]));
    for absent in ["4172", "172", "4172. 4172", "CÓDIGO", "missing", " "] {
        assert!(unique(&lines, absent).is_none());
    }
    assert!(!format!("{lines:?}").contains("código"));
}
