use super::*;
use kumochi_protocol::message::HistoryFailureCause::{AnthropicCredit, ChatGptUsageLimit};

fn failed(id: u64, cause: HistoryFailureCause) -> PageEvent {
    PageEvent {
        kind: PageEventKind::ConnectionFailed {
            failure: HistoryFailure {
                cause,
                delivery: DeliveryProof::NotAccepted,
            },
            screen: None,
        },
        ..event(id, 1)
    }
}

fn with(id: u64, kind: PageEventKind) -> PageEvent {
    PageEvent {
        kind,
        ..event(id, 1)
    }
}

fn read(events: Vec<PageEvent>) -> Threads {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events, None);
    threads
}

#[test]
fn the_plan_card_shows_only_while_the_newest_turn_failed_on_the_plan_limit() {
    let cases = [
        (
            vec![failed(2, ChatGptUsageLimit), event(1, 1)],
            Some(Card::PlanUsedUp { pick: true }),
        ),
        (
            vec![
                with(3, PageEventKind::AssistantText),
                failed(2, ChatGptUsageLimit),
            ],
            Some(Card::PlanUsedUp { pick: true }),
        ),
        (vec![event(3, 1), failed(2, ChatGptUsageLimit)], None),
        (
            vec![
                with(3, PageEventKind::ModelChanged { choice: None }),
                failed(2, ChatGptUsageLimit),
            ],
            None,
        ),
        (
            vec![with(
                2,
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: ChatGptUsageLimit,
                        delivery: DeliveryProof::Unproven,
                    },
                    screen: None,
                },
            )],
            Some(Card::PlanUsedUp { pick: true }),
        ),
        (vec![failed(2, AnthropicCredit)], None),
        (vec![with(2, PageEventKind::FailedUser)], None),
        (Vec::new(), None),
    ];
    for (events, shown) in cases {
        let kinds: Vec<_> = events.iter().map(|e| e.kind.clone()).collect();
        assert_eq!(
            card(
                &read(events),
                CardFacts {
                    picks: true,
                    ..CardFacts::default()
                }
            ),
            shown,
            "{kinds:?}"
        );
    }
}

#[test]
fn a_live_answer_hides_the_plan_card_and_no_model_wins_over_it() {
    use Connected::{Nothing, Something};
    let facts = |connected, live| CardFacts {
        connected,
        live,
        picks: true,
    };
    let threads = read(vec![failed(2, ChatGptUsageLimit)]);
    assert_eq!(card(&threads, facts(Something, true)), None);
    assert_eq!(
        card(&threads, CardFacts::default()),
        Some(Card::PlanUsedUp { pick: false }),
        "a box whose pick lands elsewhere offers no pick"
    );
    assert_eq!(card(&threads, facts(Nothing, false)), Some(Card::NoModel));
    assert_eq!(card(&threads, facts(Nothing, true)), Some(Card::NoModel));
    assert_eq!(card(&open(), facts(Nothing, false)), Some(Card::NoModel));
    assert_eq!(
        card(&open(), facts(Something, false)),
        None,
        "nothing read yet"
    );
}
