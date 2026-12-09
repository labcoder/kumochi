//! Kumo's conversation notes a committed default model: the user's own change, once.

use kumochi_protocol::message::{
    ConnectionKind, Effort, ModelChoice, ModelSlug, PageEventKind, SettingsOp,
};

use crate::runtime::settings::{BRAIN, Change, Queued, noted_default};
use crate::store::Store;
use crate::test_support::{self, Scratch};

fn choice(model: &str) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(model).expect("valid"),
        effort: Effort::High,
        connection: ConnectionKind::ChatGpt,
    }
}

#[test]
fn only_a_change_the_user_made_is_noted() {
    let (luna, sol) = (choice("gpt-6-luna"), choice("gpt-6-sol"));
    assert_eq!(noted_default(1, Some(&luna), Some(&sol)), Some(sol.clone()));
    assert_eq!(noted_default(1, None, Some(&sol)), Some(sol.clone()));
    assert_eq!(noted_default(1, Some(&sol), Some(&sol)), None, "unchanged");
    assert_eq!(
        noted_default(BRAIN, Some(&luna), Some(&sol)),
        None,
        "a repair"
    );
    assert_eq!(noted_default(1, Some(&luna), None), None);
}

#[tokio::test]
async fn a_picked_default_leaves_one_line_in_kumos_conversation() {
    let scratch = Scratch::new("default-model-note");
    let mut brain = test_support::brain(&scratch, "");
    let picked = choice("gpt-6-sol");
    for _ in 0..2 {
        brain.settings_ops.push_back(Queued {
            change: Change::User(SettingsOp::SetDefaultModel(picked.clone())),
            epoch: brain.epoch + 1,
        });
        brain.drain_settings().await;
    }
    brain.close().await;
    let store = Store::open(&scratch.db()).expect("reopened");
    let main = store.main_thread().expect("main");
    let (rows, _) = store.pages().events_page(main, None, 10).expect("page");
    let kinds: Vec<_> = rows.into_iter().map(|row| row.kind).collect();
    assert_eq!(
        kinds,
        [PageEventKind::ModelChanged {
            choice: Some(picked)
        }]
    );
}
