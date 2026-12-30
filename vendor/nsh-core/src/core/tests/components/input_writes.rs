//! Kumochi: stamped input writes, late edits and staged writes (docs/development/shell-nsh.md).
use super::*;

/// An input showing an app's empty text, its stamp advanced by a press.
#[component]
fn Stamped() -> impl IntoElement {
    let stamp = signal(0_u64);
    view()
        .child(input().stamped_value(move || crate::StampedValue {
            text: String::new(),
            stamp: stamp.get(),
            stage: None,
        }))
        .child(view().on_press(move |_: &()| stamp.update(|s| *s += 1)))
}

/// A new stamp sends the text again though it did not change, so the core compares it with the
/// input's last report once more: an edit the app never took is replaced, and with nothing to
/// replace the stamp still goes out, so the input can report the stamp it shows. Mutation:
/// bind the text as a plain `value`, or send a stamp only with a text change.
#[test]
fn a_new_stamp_replaces_an_edit_the_app_never_took() {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Stamped>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<Stamped>().into()),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let find = |kind: ViewKind| {
        batch.items.iter().find_map(|i| match i {
            MountItem::Create { id, kind: k } if *k == kind => Some(*id),
            _ => None,
        })
    };
    let input = find(ViewKind::Input).expect("an input");
    let button = (batch.items.iter())
        .find_map(|i| match i {
            MountItem::Events { id, events } if events.contains(EventKind::Press) => Some(*id),
            _ => None,
        })
        .expect("the button listens to presses");
    let pressed = |c: &mut Core<FakeEngine>| {
        assert!(c.component_event(button, EventKind::Press, &EventPayload::None));
        c.commit().map_or_else(Vec::new, |batch| {
            (batch.items.iter())
                .filter_map(|i| match i {
                    MountItem::InputValue {
                        id,
                        text,
                        count,
                        stamp,
                        ..
                    } if *id == input => Some((text.clone(), *count, *stamp)),
                    _ => None,
                })
                .collect()
        })
    };
    c.input_changed(input, "x", 1);
    assert_eq!(pressed(&mut c), [(String::new(), 1, 1)]);
    assert_eq!(
        pressed(&mut c),
        [(String::new(), 1, 2)],
        "nothing to replace, and the stamp still goes out"
    );
}

thread_local! {
    /// The edits `Restamped`'s input reported.
    static RESTAMPED: std::cell::RefCell<Vec<crate::StampedEdit>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// An input showing an app's empty text at stamp 7, made again under a new key by a press.
#[component]
fn Restamped() -> impl IntoElement {
    let seat = signal(0_u64);
    view()
        .child(crate::element::dynamic(move || {
            input()
                .key(seat.get().to_string())
                .stamped_value(|| crate::StampedValue {
                    text: String::new(),
                    stamp: 7,
                    stage: None,
                })
                .on_stamped_change(|edit: &crate::StampedEdit| {
                    RESTAMPED.with_borrow_mut(|all| all.push(edit.clone()));
                })
        }))
        .child(view().on_press(move |_: &()| seat.update(|s| *s += 1)))
}

/// A new input made for a stamped value gets the stamp with its first value, even with empty
/// text, so the first key typed there is made on the app's newest write; the stamp a change
/// reports reaches the listener. Mutation: send a new input's value only for non-empty text.
#[test]
fn a_new_input_gets_its_stamp_though_its_text_is_empty() {
    let mut c = core();
    let mut registry = Registry::new();
    registry.register::<Restamped>();
    c.set_components(registry);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Component(std::any::type_name::<Restamped>().into()),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let values = |items: &[MountItem]| -> Vec<(NodeId, String, u64)> {
        (items.iter())
            .filter_map(|i| match i {
                MountItem::InputValue {
                    id, text, stamp, ..
                } => Some((*id, text.clone(), *stamp)),
                _ => None,
            })
            .collect()
    };
    let batch = c.commit().unwrap();
    let first = values(&batch.items);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!((first[0].1.as_str(), first[0].2), ("", 7));
    c.remount();
    assert_eq!(values(&c.commit().unwrap().items), first, "a remount sends the stamp again");
    let button = (batch.items.iter())
        .find_map(|i| match i {
            MountItem::Events { id, events } if events.contains(EventKind::Press) => Some(*id),
            _ => None,
        })
        .expect("the button listens to presses");
    assert!(c.component_event(button, EventKind::Press, &EventPayload::None));
    let made = values(&c.commit().unwrap().items);
    assert_eq!(made.len(), 1, "{made:?}");
    let (input, text, stamp) = made[0].clone();
    assert_ne!(input, first[0].0, "the input is made again");
    assert_eq!((text.as_str(), stamp), ("", 7));
    c.input_changed(input, "a", 1);
    let splice = Some(crate::InputSplice {
        start: 0,
        end: 0,
        inserted: 1,
    });
    let typed = EventPayload::Text {
        text: "a".into(),
        count: 1,
        stamp: 7,
        splice,
    };
    assert!(c.component_event(input, EventKind::ChangeText, &typed));
    assert_eq!(
        RESTAMPED.with_borrow(Clone::clone),
        [crate::StampedEdit {
            text: "a".into(),
            stamp: 7,
            splice,
        }]
    );
}

/// An app value the input already shows only takes its stamp, even when it is stale; one the
/// user typed past is dropped; any other is shown.
#[test]
fn an_app_values_fate_follows_its_text_then_its_count() {
    use crate::ValueFate;
    assert_eq!(ValueFate::of(0, 1, true), ValueFate::Shown);
    assert_eq!(ValueFate::of(1, 1, true), ValueFate::Shown);
    assert_eq!(ValueFate::of(0, 1, false), ValueFate::Stale);
    assert_eq!(ValueFate::of(1, 1, false), ValueFate::Apply);
    assert_eq!(ValueFate::of(2, 1, false), ValueFate::Apply);
}

/// A stamped value's Debug, a stamped edit's and that of the event that carries an edit show
/// no text, and a sensitive input keeps none.
#[test]
fn a_stamped_value_hides_its_text_and_a_sensitive_input_refuses_it() {
    let value = crate::StampedValue {
        text: "SENTINEL-7".into(),
        stamp: 3,
        stage: None,
    };
    let shown = format!("{:?}", Prop::StampedValue(value.clone()));
    assert_eq!(shown, "StampedValue(StampedValue { len: 10, stamp: 3 })");
    assert!(!shown.as_bytes().windows(10).any(|w| w == b"SENTINEL-7"));
    let edit = crate::StampedEdit {
        text: "SENTINEL-8".into(),
        stamp: 4,
        splice: Some(crate::InputSplice {
            start: 0,
            end: 2,
            inserted: 10,
        }),
    };
    let shown = format!("{:?}", [edit]);
    assert_eq!(
        shown,
        "[StampedEdit { len: 10, stamp: 4, \
         splice: Some(InputSplice { start: 0, end: 2, inserted: 10 }) }]"
    );
    assert!(!shown.as_bytes().windows(10).any(|w| w == b"SENTINEL-8"));
    // The event that carries the edit from the input, and the queue entry that carries it on.
    let event = crate::element::JsEvent::Event(
        2,
        EventKind::ChangeText,
        EventPayload::Text {
            text: "SENTINEL-9".into(),
            count: 1,
            stamp: 4,
            splice: Some(crate::InputSplice {
                start: 0,
                end: 2,
                inserted: 10,
            }),
        },
    );
    let shown = format!("{event:?}");
    assert_eq!(
        shown,
        "Event(2, ChangeText, Text { len: 10, count: 1, stamp: 4, \
         splice: Some(InputSplice { start: 0, end: 2, inserted: 10 }) })"
    );
    assert!(!shown.as_bytes().windows(10).any(|w| w == b"SENTINEL-9"));
    let mut c = input_core();
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::Sensitive(true),
        }],
    );
    c.commit();
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::StampedValue(value),
        }],
    );
    assert!(
        !(c.commit().into_iter())
            .flat_map(|batch| batch.items)
            .any(|i| matches!(i, MountItem::InputValue { .. })),
        "no value"
    );
}

#[test]
fn a_join_keeps_the_caret_before_an_append_and_moves_selected_letters() {
    let append = crate::InputSplice {
        start: 5,
        end: 5,
        inserted: 2,
    };
    assert_eq!(append.selection((5, 5)), (5, 5));
    assert_eq!(append.selection((3, 5)), (3, 5));
    assert_eq!(append.selection((5, 8)), (7, 10));
    assert_eq!(append.selection((8, 5)), (10, 7));
    let replace = crate::InputSplice {
        start: 1,
        end: 3,
        inserted: 1,
    };
    assert_eq!(replace.selection((3, 6)), (2, 5));
}

#[test]
fn two_edits_join_into_the_one_range_that_covers_both() {
    let edit = |start, end, inserted| crate::InputSplice {
        start,
        end,
        inserted,
    };
    // A letter typed over itself, then four more after it.
    assert_eq!(edit(0, 1, 1).then(edit(1, 1, 4)), Some(edit(0, 1, 5)));
    // An append, then a Backspace inside it.
    assert_eq!(edit(1, 1, 4).then(edit(4, 5, 0)), Some(edit(1, 1, 3)));
    // The later edit before the earlier one.
    assert_eq!(edit(2, 3, 1).then(edit(0, 1, 1)), Some(edit(0, 3, 3)));
    // The later edit after it: the text between counts as replaced by itself.
    assert_eq!(edit(0, 1, 2).then(edit(4, 5, 0)), Some(edit(0, 4, 4)));
    assert_eq!(edit(0, 0, u32::MAX).then(edit(1, 1, 1)), None);
    let last = edit(u32::MAX, u32::MAX, 0);
    assert_eq!(last.then(edit(u32::MAX, u32::MAX, 1)), None);
    assert_eq!(edit(3, 2, 0).then(edit(0, 0, 1)), None);
}

#[test]
fn a_stage_waiting_offscreen_reaches_the_first_native_view() {
    let mut c = core();
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("height", StyleValue::Number(100.0))],
    );
    apply(&mut c, child_view(4, 2, 3040.0, &[]));
    apply(&mut c, child_view(6, 4, 3000.0, &[]));
    add(
        &mut c,
        8,
        Tag::Input,
        4,
        &[("height", StyleValue::Number(40.0))],
    );
    assert!(!created_in(&c.commit().unwrap()).contains(&8));
    let stage = crate::InputStage::new(None);
    c.apply(Op::SetProp {
        id: 8,
        prop: Prop::StampedValue(crate::StampedValue {
            stamp: 5,
            text: "new".into(),
            stage: Some(stage.clone()),
        }),
    })
    .unwrap();
    c.commit();
    c.set_scroll_offset(2, point(Points::ZERO, Points(2940.0)), 0);
    let batch = c.commit().unwrap();
    assert!(created_in(&batch).contains(&8));
    let values: Vec<_> = batch
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::InputValue {
                id: 8,
                text,
                count,
                stamp,
                stage,
            } => Some((text.as_str(), *count, *stamp, stage.as_ref())),
            _ => None,
        })
        .collect();
    assert_eq!(values, [("new", 0, 5, Some(&stage))]);
    assert!(values[0].3.unwrap().claim());
    assert!(stage.cancel());
}

#[test]
fn a_stage_compares_against_the_edits_seen_when_requested() {
    let mut c = core();
    add(&mut c, 2, Tag::Input, ROOT_ID, &[]);
    c.commit().unwrap();
    c.input_changed(2, "a", 1);
    let stage = crate::InputStage::new(None);
    c.apply(Op::SetProp {
        id: 2,
        prop: Prop::StampedValue(crate::StampedValue {
            stamp: 5,
            text: "new".into(),
            stage: Some(stage.clone()),
        }),
    })
    .unwrap();
    c.input_changed(2, "ab", 2);
    let batch = c.commit().unwrap();
    let values: Vec<_> = batch
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::InputValue {
                id: 2,
                count,
                stamp,
                stage,
                ..
            } => Some((*count, *stamp, stage.as_ref())),
            _ => None,
        })
        .collect();
    assert_eq!(values, [(1, 5, Some(&stage))]);
}

#[test]
fn a_stage_can_be_shown_or_cancelled_only_once() {
    let stage = crate::InputStage::new(None);
    let mount = stage.clone();
    assert!(!stage.cancel());
    assert!(!mount.claim());
    let stage = crate::InputStage::new(None);
    assert!(stage.claim());
    assert!(stage.cancel());
    assert!(!stage.claim());
    let refused = crate::InputStage::new(None);
    assert!(refused.claim());
    refused.failed();
    assert!(!refused.cancel());
    assert!(!refused.claim());
}
