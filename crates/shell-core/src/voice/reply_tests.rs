use std::time::Duration;

use kumochi_protocol::message::Phase;

use super::{Excerpt, Outcome};
use crate::presence::wanted::Ending;
use crate::strings::Text;

fn seconds(count: u64) -> Ending {
    Ending::Read(Duration::from_secs(count))
}

/// The card holds 80 letters, a wide one counting twice, and a cut falls between words unless one
/// word takes most of it. Mutations: cut one letter early or late; count wide letters once; cut
/// inside a word.
#[test]
fn a_reply_is_cut_at_a_word_once_the_card_is_full() {
    let exact = format!("{} {}", "a".repeat(39), "b".repeat(40));
    let long = "c".repeat(81);
    for (reply, text, cut) in [
        ("Yes.", "Yes.", false),
        ("  two\n\n lines\t", "two lines", false),
        (&exact, &exact, false),
        (
            &format!("{} {} c", "a".repeat(39), "b".repeat(38)),
            &format!("{} {} c", "a".repeat(39), "b".repeat(38)),
            false,
        ),
        (&format!("{exact} c"), &format!("{exact}…"), true),
        (
            &format!("{} {}", "a".repeat(41), "b".repeat(39)),
            &format!("{}…", "a".repeat(41)),
            true,
        ),
        (&long, &format!("{}…", "c".repeat(80)), true),
        (&"雲".repeat(40), &"雲".repeat(40), false),
        (&"雲".repeat(41), &format!("{}…", "雲".repeat(40)), true),
    ] {
        let excerpt = Excerpt::of(reply).expect("it has words");
        assert_eq!((excerpt.text.as_str(), excerpt.cut), (text, cut), "{reply}");
    }
    assert_eq!(Excerpt::of(" \n\t"), None);
    assert_eq!(Excerpt::of(""), None);
}

/// Two seconds and one more for every 12 letters, within 6 to 12; a cut one always gets 12.
#[test]
fn a_reply_stays_as_long_as_it_takes_to_read() {
    for (letters, want) in [
        (1, 6),
        (48, 6),
        (49, 7),
        (60, 7),
        (61, 8),
        (80, 9),
        (81, 12),
    ] {
        let excerpt = Excerpt::of(&"a".repeat(letters)).expect("it has words");
        assert_eq!(excerpt.reading(), Duration::from_secs(want), "{letters}");
    }
}

/// What the card shows and for how long, for every way a reply nothing speaks can go. Mutations:
/// wait for a full card's run to end; end a short reply before its run does; call a drawing empty.
#[test]
fn a_reply_nothing_speaks_ends_the_turn_as_its_outcome_says() {
    let short = Excerpt::of("Yes.");
    let full = Excerpt::of(&"a".repeat(81));
    let (done, failed) = (Some(Phase::Done), Some(Phase::Failed));
    let stopped = Some(Phase::Interrupted);
    for (name, ended, words, drawn, want) in [
        ("nothing yet", None, &None, false, None),
        ("drawing", None, &None, true, None),
        ("short, unfinished", None, &short, false, None),
        (
            "full, unfinished",
            None,
            &full,
            false,
            Some((Outcome::Full, None, seconds(12))),
        ),
        (
            "done",
            done,
            &short,
            false,
            Some((Outcome::Said, None, seconds(6))),
        ),
        (
            "done, full",
            done,
            &full,
            true,
            Some((Outcome::Said, None, seconds(12))),
        ),
        (
            "drew only",
            done,
            &None,
            true,
            Some((Outcome::Said, None, Ending::Dropped)),
        ),
        (
            "empty",
            done,
            &None,
            false,
            Some((Outcome::Empty, Some(Text::PeekReplyEmpty), seconds(6))),
        ),
        (
            "stopped",
            stopped,
            &full,
            false,
            Some((Outcome::Stopped, Some(Text::ChatStopped), seconds(6))),
        ),
        (
            "failed",
            failed,
            &full,
            true,
            Some((Outcome::Failed, Some(Text::PeekReplyFailed), Ending::Failed)),
        ),
    ] {
        let got = Outcome::of(ended, words.as_ref(), drawn)
            .map(|outcome| (outcome, outcome.word(), outcome.ending(words.as_ref())));
        assert_eq!(got, want, "{name}");
    }
    let lost = Outcome::BrokeOff;
    assert_eq!(
        (lost.word(), lost.ending(None)),
        (Some(Text::ChatBrokeOff), Ending::Failed)
    );
}

/// Reply text never reaches a log through the excerpt. Mutation: derive its `Debug`.
#[test]
fn an_excerpt_s_debug_output_has_no_reply_text() {
    let excerpt = Excerpt::of("Sentinel words").expect("it has words");
    let bytes = format!("{:?}", b"Sentinel").replace(['[', ']'], "");
    let shown = format!("{excerpt:?}");
    assert_eq!(shown, "Excerpt { text_len: 14, cut: false }");
    assert!(!shown.contains(&bytes));
}
