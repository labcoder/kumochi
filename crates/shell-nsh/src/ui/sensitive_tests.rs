//! The vendored sensitive input (OSC-1736) as this crate uses it. Native Shell's own tests of it
//! run only in its source tree, so this is what fails in CI if its seal breaks.

use std::cell::RefCell;

use nsh_core::element::{Component, IntoElement, NoEvent, Root, Scope, input};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, Op, PayloadValue, Points,
    Size, ViewKind,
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
        input()
            .sensitive()
            .value(MARKER)
            .on_change(|text: &str| heard(format!("change {text}")))
            .on_key_press(|key: &str| heard(format!("key {key}")))
    }
}

#[test]
fn no_text_goes_into_or_out_of_a_sensitive_input() {
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(400.0), Points(200.0)));
    core.mount_root(&Root::new::<Field>(|| ()));
    let mut items = core.commit().expect("the field mounted").items;
    let field = items
        .iter()
        .find_map(|item| match item {
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            } => Some(*id),
            _ => None,
        })
        .expect("an input");
    let text = |text: &str| EventPayload::Text {
        text: text.into(),
        count: 1,
    };
    core.component_event(field, EventKind::ChangeText, &text(MARKER));
    core.component_event(field, EventKind::Paste, &text(MARKER));
    for key in ["s", "Enter"] {
        let press = EventPayload::Map(vec![("key", PayloadValue::Str(key.into()))]);
        core.component_event(field, EventKind::KeyPress, &press);
    }
    core.apply(Op::Command {
        id: field,
        command: Command::InsertText(MARKER.into()),
    })
    .expect("the field exists");
    items.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
    assert_eq!(HEARD.take(), ["key Enter"]);
    let mounted = format!("{items:?}");
    assert!(!mounted.contains(MARKER), "{mounted}");
}
