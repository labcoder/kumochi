use kumochi_protocol::message::NoticeRevision;
use kumochi_shell_core::presence::typing::ScreenCheck;
use nsh_core::LiveRegion;

use super::*;
use crate::platform::shell::chat::screen_send::{ScreenShown, ScreenWhy};

const OFFERED: ScreenCheck = ScreenCheck {
    target: 1,
    clears: 2,
    pair: 3,
    choice: 4,
    notice: NoticeRevision::FIRST,
};

fn boxed(
    offer: Result<ScreenCheck, ScreenWhy>,
    included: Option<ScreenCheck>,
    gone: Option<Text>,
) -> Composer {
    Composer {
        screen: Some(ScreenShown {
            offer,
            included,
            gone,
            refused: false,
        }),
        ..composer(Some(shown(None, None, Press::Plain)))
    }
}

fn mounted(composer: Composer) -> Mounted {
    Mounted::sized(composer, "look", [520.0, 600.0], 1.0)
}

/// How opaque the latest styles draw `node`, with everything it is in.
fn opacity(mounted: &Mounted, node: NodeId) -> f32 {
    let mut path = Vec::new();
    mounted.core.key_path(node, &mut path);
    path.push(node);
    (path.iter())
        .filter_map(|at| {
            (mounted.items.iter().rev()).find_map(|item| match item {
                MountItem::ViewStyle { id, style } if id == at => Some(style.opacity),
                _ => None,
            })
        })
        .product()
}

/// The button asks the pump for a look as its window takes focus and at no other time: the pump
/// reads on its own as the box starts to show it. Mutations: look as it shows; never look on
/// focus; look as the focus leaves.
#[test]
fn the_screen_button_asks_for_a_look_only_as_its_window_takes_focus() {
    use nsh_core::desktop::WindowState;

    let mut mounted = mounted(boxed(Ok(OFFERED), None, None));
    assert_eq!(LOOKED.take(), 0, "showing is the pump's to see");
    mounted.project(boxed(Err(ScreenWhy::Recording), None, None));
    assert_eq!(LOOKED.take(), 0, "a redraw is no new showing");
    for (focused, looks) in [(false, 0), (true, 1), (false, 0)] {
        let mut window = WindowState::default();
        window.visible = true;
        window.focused = focused;
        mounted.core.set_environment(Environment {
            window_state: Some(window),
            ..Environment::default()
        });
        mounted.settle();
        assert_eq!(LOOKED.take(), looks, "focused: {focused}");
    }

    let _unoffered = Mounted::sized(
        composer(Some(shown(None, None, Press::Plain))),
        "look",
        [520.0, 600.0],
        1.0,
    );
    assert_eq!(LOOKED.take(), 0, "no button, no look");
}

/// Mutations: leave the reason out of the name; let an off button be pressed; turn it off while
/// the screen is included; leave the model out of what the chip says; drop the line;
/// leave the row clear; name the button as ever after the system refused a screenshot; turn it
/// off then.
#[test]
fn the_screen_button_says_what_it_does_or_why_not_and_its_row_what_goes() {
    let strings = catalog();
    let goes = "When you send this message, one screenshot of your screen goes to Luna with it.";
    let removed = strings.get(Text::TypedScreenRemoved);
    let (include, leave) = (Text::TypedScreenInclude, Text::TypedScreenRemove);
    let (not_ready, ticked) = (Err(ScreenWhy::NotReady), Some(OFFERED));
    for (offer, included, gone, name, off) in [
        (Ok(OFFERED), None, None, include, false),
        (
            Err(ScreenWhy::Model),
            None,
            None,
            Text::TypedScreenModel,
            true,
        ),
        (not_ready, None, None, Text::TypedScreenNotReady, true),
        (
            Err(ScreenWhy::Setting),
            None,
            None,
            Text::TypedScreenSetting,
            true,
        ),
        (
            Err(ScreenWhy::Window),
            None,
            None,
            Text::TypedScreenWindow,
            true,
        ),
        (
            Err(ScreenWhy::Image),
            None,
            None,
            Text::TypedScreenImage,
            true,
        ),
        (Ok(OFFERED), ticked, None, leave, false),
        (not_ready, ticked, None, leave, false),
        (
            Ok(OFFERED),
            None,
            Some(Text::TypedScreenRemoved),
            include,
            false,
        ),
    ] {
        let state = format!("{offer:?} {included:?} {gone:?}");
        let mut mounted = mounted(boxed(offer, included, gone));
        assert_eq!(mounted.off(&strings.get(name)), off, "{state}");
        assert_eq!(mounted.named(goes).is_some(), included.is_some(), "{state}");
        assert_eq!(mounted.reads(&removed), gone.is_some(), "{state}");
        for words in [strings.get(Text::TypedScreenChip), removed.clone()] {
            if let Some(shown) = mounted.text_of(&words) {
                assert!(
                    (opacity(&mounted, shown) - 1.0).abs() < f32::EPSILON,
                    "{state}"
                );
            }
        }
        mounted.press(&strings.get(name));
        let asked = match (included, offer) {
            (Some(_), _) => vec![ScreenInput::Remove],
            (None, Ok(check)) => vec![ScreenInput::Include(check)],
            (None, Err(_)) => Vec::new(),
        };
        assert_eq!(SCREENED.take(), asked, "{state}");
    }

    let refused = Composer {
        screen: Some(ScreenShown {
            offer: Ok(OFFERED),
            included: None,
            gone: None,
            refused: true,
        }),
        ..boxed(Ok(OFFERED), None, None)
    };
    let hint = strings.get(Text::TypedScreenIncludeRefused);
    let mut mounted = mounted(refused);
    assert!(!mounted.off(&hint), "a press tries again");
    mounted.press(&hint);
    assert_eq!(SCREENED.take(), [ScreenInput::Include(OFFERED)]);
}

/// Windows announces a live region's changed text, never a text that is new, so the line that the
/// screen was removed waits mounted and empty, and its words come as a change. It's said once a
/// conversation, and takes no room while there's nothing to say. Mutations: mount the line with its
/// words; say it again when the box comes back; keep its height while it's empty.
#[test]
fn the_screens_removal_is_announced_as_a_change_and_once() {
    let removed = catalog().get(Text::TypedScreenRemoved);
    let on = |slot, gone| Composer {
        slot: Some((slot, Custody::default().pane())),
        ..boxed(Ok(OFFERED), None, gone)
    };
    let region = |mounted: &Mounted, node| {
        (mounted.items.iter().rev()).find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == node => {
                Some(props.accessibility.live_region)
            }
            _ => None,
        })
    };
    let gone = Some(Text::TypedScreenRemoved);
    let mut mounted = mounted(on(SlotKey::Kumo, None));
    let texts: Vec<_> = (mounted.items.iter())
        .filter_map(|item| match item {
            MountItem::Text { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    let height = |mounted: &Mounted, line| {
        let mut path = Vec::new();
        mounted.core.key_path(line, &mut path);
        let around = path.iter().filter(|id| **id != line);
        let heights = around
            .filter_map(|id| mounted.core.measure(*id))
            .map(|place| place.frame.size.height.0);
        heights.fold(f32::INFINITY, f32::min)
    };
    mounted.step(move |shown, _| shown.set(on(SlotKey::Kumo, gone)));
    let line = mounted.text_of(&removed).expect("the line shows");
    assert!(texts.contains(&line), "its text was mounted before");
    assert_eq!(region(&mounted, line), Some(LiveRegion::Polite));
    assert!(height(&mounted, line) > 0.0, "the line has room");
    let task = SlotKey::Task(kumochi_protocol::message::ThreadId(9));
    mounted.step(move |shown, _| shown.set(on(task, None)));
    assert!(
        height(&mounted, line) < f32::EPSILON,
        "and none while empty"
    );
    mounted.step(move |shown, _| shown.set(on(SlotKey::Kumo, gone)));
    assert_eq!(region(&mounted, line), Some(LiveRegion::None), "not again");
    mounted.step(move |shown, _| shown.set(on(SlotKey::Kumo, None)));
    mounted.step(move |shown, _| shown.set(on(SlotKey::Kumo, gone)));
    assert_eq!(region(&mounted, line), Some(LiveRegion::Polite), "news");
}

/// Mutations: draw the button whatever the pump offers; keep the row's height without a line.
#[test]
fn no_screen_shows_where_typed_messages_cannot_include_it() {
    let mounted = mounted(composer(None));
    assert_eq!(
        mounted.named(&catalog().get(Text::TypedScreenInclude)),
        None
    );
    assert!(!mounted.reads(&catalog().get(Text::TypedScreenChip)));
}

/// Mutations: leave the focus on the pressed button; leave the chip's button without its ask.
#[test]
fn the_chips_button_takes_the_screen_off_and_the_field_gets_the_focus() {
    let mut mounted = mounted(boxed(Ok(OFFERED), Some(OFFERED), None));
    let leave = catalog().get(Text::TypedScreenRemove);
    let both = mounted.all_named(&leave);
    let chip = both.iter().copied().min_by(|a, b| {
        let [a, b] = [a, b].map(|id| mounted.edges(*id)[1]);
        a.total_cmp(&b)
    });
    assert_eq!(both.len(), 2, "the button and the chip's");
    let before = mounted.focuses();
    mounted.press_on(chip.expect("the chip's"));
    assert_eq!(SCREENED.take(), [ScreenInput::Remove]);
    assert_eq!(mounted.focuses(), before + 1);
}

/// A press is queued by its button, and heard after what the pump changed meanwhile. Mutations: keep
/// one button for every ask; leave the focus on a button that's gone.
#[test]
fn a_press_on_a_button_that_has_changed_asks_nothing() {
    let newer = ScreenCheck {
        notice: OFFERED.notice.next(),
        ..OFFERED
    };
    let gone = Some(Text::TypedScreenRemoved);
    let include = catalog().get(Text::TypedScreenInclude);
    for (before, after) in [
        // Taken off, as a clear or a new offer dropped it.
        (
            boxed(Ok(OFFERED), Some(OFFERED), None),
            boxed(Ok(newer), None, gone),
        ),
        // Included, as the offer moved.
        (boxed(Ok(OFFERED), None, None), boxed(Ok(newer), None, None)),
    ] {
        let mut mounted = mounted(before);
        let held = [include.clone(), catalog().get(Text::TypedScreenRemove)];
        let old = (held.iter())
            .flat_map(|name| mounted.all_named(name))
            .max_by(|a, b| {
                let [a, b] = [a, b].map(|id| mounted.edges(*id)[1]);
                a.total_cmp(&b)
            })
            .expect("the button");
        let focuses = mounted.focuses();
        (mounted.core).set_states(old, nsh_core::tailwind::state::FOCUSED);
        mounted.settle();
        mounted.step(move |shown, _| shown.set(after));
        mounted.core.run_frame(nsh_core::time::now());
        mounted.settle();
        assert_eq!(mounted.focuses(), focuses + 1, "the words are next");
        mounted.press_on(old);
        assert_eq!(SCREENED.take(), []);
        mounted.press(&include);
        assert_eq!(SCREENED.take(), [ScreenInput::Include(newer)]);
    }
}

/// The screen button and the chip each go away with the focus in them: the words get it in that same
/// update, once, whatever changes next, and never from a control that took it first or takes it
/// after. Mutations: wait a frame; ask without looking at who has the focus.
#[test]
fn a_screen_control_that_goes_hands_on_only_a_focus_nobody_took() {
    use nsh_core::tailwind::state::FOCUSED;

    let newer = ScreenCheck {
        notice: OFFERED.notice.next(),
        ..OFFERED
    };
    let before = || boxed(Ok(OFFERED), Some(OFFERED), None);
    let dropped = move || boxed(Ok(newer), None, Some(Text::TypedScreenRemoved));
    let not_ready = || boxed(Err(ScreenWhy::NotReady), None, None);
    for of_chip in [true, false] {
        for taken_first in [false, true] {
            let state = format!("chip: {of_chip}, taken first: {taken_first}");
            let mut mounted = mounted(before());
            let mut leave = mounted.all_named(&catalog().get(Text::TypedScreenRemove));
            leave.sort_by(|a, b| mounted.edges(*a)[1].total_cmp(&mounted.edges(*b)[1]));
            let [chip, button] = leave[..] else {
                panic!("the chip's and the button: {leave:?}");
            };
            let goes = if of_chip { chip } else { button };
            let model = mounted.named("Luna").expect("the model chip");
            mounted.core.set_states(goes, FOCUSED);
            mounted.settle();
            let focuses = mounted.focuses();
            if taken_first {
                mounted.core.set_states(goes, 0);
                mounted.core.set_states(model, FOCUSED);
            }
            mounted.step(move |shown, _| shown.set(dropped()));
            let handed = focuses + usize::from(!taken_first);
            assert_eq!(mounted.focuses(), handed, "{state}");
            mounted.step(move |shown, _| shown.set(not_ready()));
            mounted.core.set_states(model, FOCUSED);
            mounted.core.run_frame(nsh_core::time::now());
            mounted.settle();
            assert_eq!(mounted.focuses(), handed, "{state}, after a frame");
        }
    }
}

/// Both buttons, the model, Send and the row above keep apart in the smallest dock with large text.
/// Mutations: leave the row out of the card's least height; let the model's name take the row.
#[test]
fn the_screen_keeps_every_control_whole_in_a_narrow_box() {
    let strings = catalog();
    let model = "A model with a very long name that a connection lists in full, preview";
    let gone = Some(Text::TypedScreenRemoved);
    for (included, gone, font_scale, height) in [
        (Some(OFFERED), None, 1.0, 150.0),
        (Some(OFFERED), None, 1.5, 180.0),
        (Some(OFFERED), None, 2.25, 220.0),
        (None, gone, 1.0, 200.0),
        (None, gone, 2.25, 420.0),
    ] {
        let state = format!("{included:?} {gone:?} at {font_scale}");
        let shown = Composer {
            chip: ChipShown {
                model: ModelShown::Model {
                    name: model.into(),
                    effort: None,
                },
                ..ChipShown::default()
            },
            ..boxed(Ok(OFFERED), included, gone)
        };
        let mounted = Mounted::sized(shown, "look", [360.0, height], font_scale);
        let lowest = |name: &str| {
            let all = mounted
                .all_named(name)
                .into_iter()
                .map(|id| mounted.edges(id));
            all.max_by(|a, b| a[1].total_cmp(&b[1]))
                .unwrap_or_else(|| panic!("{state}: no {name:?}"))
        };
        let screen = lowest(&strings.get(match included {
            Some(_) => Text::TypedScreenRemove,
            None => Text::TypedScreenInclude,
        }));
        let picture = lowest(&strings.get(Text::AttachOpen));
        let (chip, send) = (lowest(model), lowest(&strings.get(Text::MessageSend)));
        let field = (mounted.items.iter())
            .find_map(|item| match item {
                MountItem::Input { id, .. } => Some(mounted.edges(*id)),
                _ => None,
            })
            .expect("the field");
        let row = mounted.text_of(&strings.get(match included {
            Some(_) => Text::TypedScreenChip,
            None => Text::TypedScreenRemoved,
        }));
        let row = mounted.edges(row.expect("the row's words"));
        let state = format!("{state}: {row:?} {field:?} {picture:?} {screen:?} {chip:?} {send:?}");
        assert!(row[2] <= field[2] && row[3] <= field[1], "{state}");
        assert!(field[3] <= screen[1], "{state}");
        assert!(picture[2] <= screen[0] && screen[2] <= chip[0], "{state}");
        assert!(chip[2] <= send[0] && chip[2] - chip[0] > 60.0, "{state}");
        assert!(send[2] <= field[2] && send[3] < height, "{state}");
    }
}

/// A linked new task with the screen included: the app's row, the chip and every control keep apart
/// in the smallest dock, Tab goes through them as they're drawn, and each remove button takes off
/// only its own. Mutations: draw the app's row under the box; let either button ask for the other.
#[test]
fn a_linked_app_and_the_screen_fit_together_and_come_off_apart() {
    let strings = catalog();
    let model = "A model with a very long name that a connection lists in full, preview";
    let app = "Notes for a very long project";
    let mut custody = Custody::default();
    let (slot, pane) = (custody.new_draft(), custody.pane());
    for (font_scale, height) in [(1.0, 240.0), (2.25, 480.0)] {
        let linked = |included| Composer {
            app: Some(kumochi_protocol::message::AppName::new(app).expect("a name")),
            chip: ChipShown {
                model: ModelShown::Model {
                    name: model.into(),
                    effort: None,
                },
                ..ChipShown::default()
            },
            ..boxed(Ok(OFFERED), included, None)
        };
        let mut mounted =
            Mounted::sized(linked(Some(OFFERED)), "look", [360.0, height], font_scale);
        let unlink = mounted.button_reading(&strings.get(Text::TasksUnlink));
        let field = (mounted.items.iter()).find_map(|item| match item {
            MountItem::Input { id, .. } => Some(*id),
            _ => None,
        });
        let mut leave = mounted.all_named(&strings.get(Text::TypedScreenRemove));
        leave.sort_by(|a, b| mounted.edges(*a)[1].total_cmp(&mounted.edges(*b)[1]));
        let [chip, screen] = leave[..] else {
            panic!("the chip's and the button: {leave:?}");
        };
        let stops = mounted.tab_stops();
        let control = |name: &str| {
            let mut named = mounted.all_named(name).into_iter();
            named.find(|id| stops.contains(id)).expect("a control")
        };
        let drawn = [
            unlink.expect("the app's button"),
            chip,
            field.expect("the field"),
            control(&strings.get(Text::AttachOpen)),
            screen,
            control(model),
            control(&strings.get(Text::MessageSend)),
        ];
        let edges = drawn.map(|id| mounted.edges(id));
        let state = format!("{font_scale}: {edges:?}");
        for pair in edges.windows(2) {
            let after = pair[0][2] <= pair[1][0] || pair[0][3] <= pair[1][1];
            assert!(after, "{state}");
        }
        for [left, top, right, bottom] in edges {
            assert!(left >= 0.0 && top >= 0.0, "{state}");
            assert!(right <= 360.0 && bottom <= height, "{state}");
        }
        let line = mounted.text_of(&strings.linked_app(app));
        let line = mounted.edges(line.expect("the app's words"));
        assert!(
            line[2] <= edges[0][0] && line[3] <= edges[1][1],
            "{state} {line:?}"
        );
        assert_eq!(stops, drawn, "{state}");

        mounted.press_on(chip);
        assert_eq!(SCREENED.take(), [ScreenInput::Remove]);
        assert_eq!(UNLINKED.take(), None);
        let next = linked(None);
        mounted.step(move |shown, _| shown.set(next));
        assert!(mounted.reads(&strings.linked_app(app)), "the link stays");
        assert!(!mounted.reads(&strings.get(Text::TypedScreenChip)));
        let next = Composer {
            slot: Some((slot, pane)),
            ..linked(Some(OFFERED))
        };
        mounted.step(move |shown, _| shown.set(next));
        mounted.press(&strings.get(Text::TasksUnlink));
        assert_eq!(UNLINKED.take(), Some(slot));
        assert_eq!(SCREENED.take(), []);
        let next = Composer {
            app: None,
            ..linked(Some(OFFERED))
        };
        mounted.step(move |shown, _| shown.set(next));
        assert!(
            mounted.reads(&strings.get(Text::TypedScreenChip)),
            "the chip stays"
        );
        assert_eq!(
            mounted.button_reading(&strings.get(Text::TasksUnlink)),
            None
        );
    }
}

#[test]
fn a_linked_app_and_the_screen_fit_together_and_come_off_apart_in_spanish() {
    crate::words::in_spanish(a_linked_app_and_the_screen_fit_together_and_come_off_apart);
}
