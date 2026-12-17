use kumochi_scene::{Record, parse_record};

use super::*;

fn record(json: &str) -> Record {
    parse_record(json.as_bytes()).expect("a fixture record")
}

#[test]
fn a_replay_whose_prefix_fails_logs_only_its_code_and_field() {
    const SENTINEL: &str = "zqxprivatestep";
    let logs = crate::test_support::Captured::default();
    let _logging = logs.install();
    let Record::Begin(header) =
        record(r#"{"begin":{"v":1,"scene":"diagram","surface":"overlay","alt":"diagram"}}"#)
    else {
        panic!("a begin");
    };
    let step = |json: String| match record(&json) {
        Record::Step(step) => Arc::new(step),
        _ => panic!("a step"),
    };
    let log = vec![
        SceneEvent::Step {
            revision: 1,
            step: step(format!(
                r#"{{"step":{{"id":"{SENTINEL}","remove":["{SENTINEL}"]}}}}"#
            )),
        },
        SceneEvent::Step {
            revision: 2,
            step: step(
                r#"{"step":{"id":"next","put":[{"shape":{"id":"a","kind":"rect","box":[0,0,10,10]}}]}}"#
                    .to_owned(),
            ),
        },
    ];
    let job = PrepareJob {
        serial: 1,
        input: Shared(Arc::new(Mutex::new(Some(StepInput::Replay {
            header,
            log,
            theme: Arc::new(Theme::default()),
            revision: 2,
        })))),
        cancel: Arc::default(),
        metrics: None,
    };
    assert_eq!(job.outcome(), Prepared::Failed);
    let text = logs.text();
    let lines: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(_, line)| line.trim_start())
        .collect();
    assert_eq!(
        lines,
        [
            "WARN kumochi_brain::drawing::prepare: the brain couldn't lay out a step \
             error=remove[0]: scene.UnknownRef"
        ]
    );
    crate::test_support::assert_no_preview(&text, SENTINEL);
}
