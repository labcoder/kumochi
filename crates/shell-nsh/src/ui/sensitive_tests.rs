//! The vendored sensitive input (OSC-1736) as this crate uses it. Native Shell's own tests of it
//! run only in its source tree, so this is what fails in CI if its seal breaks.

use std::cell::RefCell;

use nsh_core::element::{Component, IntoElement, NoEvent, ParentElement, Root, Scope, input, view};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, Op, PasteEvent,
    PayloadValue, Points, Size, ViewKind,
};

const MARKER: &str = "sk-ant-sentinel-1736";

thread_local! {
    static HEARD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn heard(what: String) {
    HEARD.with_borrow_mut(|heard| heard.push(what));
}

struct Field;

impl Component for Field {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        view()
            .child(
                input()
                    .sensitive()
                    .value(MARKER)
                    .on_change(|text: &str| heard(format!("change {text}")))
                    .on_paste(|paste: &PasteEvent| heard(format!("paste {}", paste.text)))
                    .on_key_press(|key: &str| heard(format!("key {key}"))),
            )
            .child(input().on_paste(|paste: &PasteEvent| heard(format!("ordinary {}", paste.text))))
    }
}

#[test]
fn no_text_goes_into_or_out_of_a_sensitive_input() {
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(400.0), Points(200.0)));
    core.mount_root(&Root::new::<Field>(|| ()));
    let mut items = core.commit().expect("the field mounted").items;
    let inputs: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            } => Some(*id),
            _ => None,
        })
        .collect();
    let [field, ordinary] = inputs[..] else {
        panic!("two inputs: {inputs:?}")
    };
    let text = EventPayload::Text {
        text: MARKER.into(),
        count: 1,
        stamp: core.input_stamp(field),
        splice: None,
    };
    let paste = EventPayload::Paste(Box::new(PasteEvent::new(MARKER)));
    core.component_event(field, EventKind::ChangeText, &text);
    core.component_event(field, EventKind::Paste, &paste);
    for key in ["s", "Enter"] {
        let press = EventPayload::Map(vec![("key", PayloadValue::Str(key.into()))]);
        core.component_event(field, EventKind::KeyPress, &press);
    }
    core.apply(Op::Command {
        id: field,
        command: Command::InsertText(MARKER.into()),
    })
    .expect("the field exists");
    // The same paste reaches an ordinary input's listener.
    core.component_event(ordinary, EventKind::Paste, &paste);
    items.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
    assert_eq!(
        HEARD.take(),
        ["key Enter".to_owned(), format!("ordinary {MARKER}")]
    );
    let mounted = format!("{items:?}");
    assert!(!mounted.contains(MARKER), "{mounted}");
}
