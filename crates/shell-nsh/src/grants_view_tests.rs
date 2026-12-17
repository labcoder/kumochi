use std::cell::RefCell;

use kumochi_shell_core::grants::{Effect, Grants, Guide, Offer, Page, Route, Seen};
use nsh_core::desktop::WindowState;
use nsh_core::element::{Component, Environment, NoEvent, Root, Scope, signal};
use nsh_core::{ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, Points, Size};

use super::*;

/// The keys' row in each state a press or a read leaves it in.
struct States {
    unread: RowState,
    failed: RowState,
    prompt: RowState,
    spent: RowState,
    checking: RowState,
    opened: RowState,
    on: RowState,
}

fn read(grants: &mut Grants, effects: &[Effect], seen: Option<Seen>) -> Vec<Effect> {
    let id = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Read(_, id) => Some(*id),
            _ => None,
        })
        .expect("a read");
    grants.read(Grant::Keys, id, seen, Page::Current)
}

fn seen(access: Access, offer: Offer) -> Seen {
    Seen { access, offer }
}

fn row(grants: &Grants) -> RowState {
    grants.row(Grant::Keys).expect("the keys' row")
}

fn states() -> States {
    let refreshed = |answer| {
        let mut grants = Grants::new(&[Grant::Keys]);
        let effects = grants.refresh();
        read(&mut grants, &effects, answer);
        grants
    };
    let unread = row(&Grants::new(&[Grant::Keys]));
    let failed = row(&refreshed(None));
    let mut grants = refreshed(Some(seen(Access::Off, Offer::Prompt)));
    let prompt = row(&grants);
    let spent = row(&refreshed(Some(seen(Access::Off, Offer::Settings))));
    let effects = grants.press(Grant::Keys, prompt.revision, How::Settings);
    let checking = row(&grants);
    let [Effect::Ask(attempt, ..)] = read(
        &mut grants,
        &effects,
        Some(seen(Access::Off, Offer::Prompt)),
    )[..] else {
        panic!("one ask");
    };
    grants.asked(attempt, Ok(Route::Settings(Guide::List)));
    let opened = row(&grants);
    let on = row(&refreshed(Some(seen(Access::On, Offer::Settings))));
    States {
        unread,
        failed,
        prompt,
        spent,
        checking,
        opened,
        on,
    }
}

fn keys(state: RowState) -> GrantRow {
    GrantRow {
        grant: Grant::Keys,
        state,
        reopen: false,
    }
}

/// Each state draws the design's line and buttons: nothing before a read; the path with Open
/// Settings and Check again after a failed one; Allow only while macOS can still ask, else the
/// path and Open Settings; Not now whenever an attempt is open; System Settings' handoff waits,
/// dashed, with Ask macOS instead only while macOS can still ask; and on, with the reopen line
/// only when the feature lost its hold for want of the grant. Mutations: offer Allow once macOS
/// won't ask; drop Not now while checking; offer Ask macOS instead without a prompt; say Allowed
/// when a reopen is needed.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one table of every state a row draws"
)]
fn each_row_state_draws_its_line_and_buttons() {
    let States {
        unread,
        failed,
        prompt,
        spent,
        checking,
        opened,
        on,
    } = states();
    let draws = |line, path, waiting, buttons: &[(Button, bool)]| Face {
        line,
        path,
        waiting,
        buttons: buttons.to_vec(),
    };
    let spent_opened = RowState {
        prompt: false,
        ..opened
    };
    for (state, reopen, drawn) in [
        (unread, false, draws(None, false, false, &[])),
        (
            failed,
            false,
            draws(
                Some(Text::GrantUnchecked),
                true,
                false,
                &[(Button::OpenSettings, false), (Button::CheckAgain, false)],
            ),
        ),
        (
            prompt,
            false,
            draws(
                Some(Text::GrantOff),
                false,
                false,
                &[(Button::Allow, false)],
            ),
        ),
        (
            spent,
            false,
            draws(
                Some(Text::GrantOff),
                true,
                false,
                &[(Button::OpenSettings, false)],
            ),
        ),
        (
            checking,
            false,
            draws(
                None,
                false,
                false,
                &[(Button::Allow, true), (Button::NotNow, false)],
            ),
        ),
        (
            opened,
            false,
            draws(
                Some(Text::GrantFinish),
                true,
                true,
                &[
                    (Button::ShowSettings, false),
                    (Button::AskMacos, false),
                    (Button::NotNow, false),
                ],
            ),
        ),
        (
            spent_opened,
            false,
            draws(
                Some(Text::GrantFinish),
                true,
                true,
                &[(Button::ShowSettings, false), (Button::NotNow, false)],
            ),
        ),
        (
            on,
            false,
            draws(Some(Text::GrantAllowed), false, false, &[]),
        ),
        (on, true, draws(Some(Text::GrantReopen), false, false, &[])),
    ] {
        assert_eq!(
            face(&GrantRow {
                grant: Grant::Keys,
                state,
                reopen,
            }),
            drawn,
            "{state:?} reopen {reopen}"
        );
    }
}

thread_local! {
    static ASKED: RefCell<Vec<GrantPress>> = const { RefCell::new(Vec::new()) };
    static SCREENS: RefCell<Option<async_channel::Receiver<Screen>>> = const { RefCell::new(None) };
    static FIRST: RefCell<Option<Screen>> = const { RefCell::new(None) };
}

fn shown(rows: &[GrantRow], allowed: (u64, Option<Grant>)) -> Screen {
    Screen {
        grants: Arc::new(GrantsDisplay {
            rows: rows.to_vec(),
            allowed,
        }),
        ..Screen::default()
    }
}

struct Rows;

impl Component for Rows {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let screen = signal(FIRST.take().expect("a first screen"));
        if let Some(screens) = SCREENS.take() {
            nsh_core::element::spawn(async move {
                while let Ok(next) = screens.recv().await {
                    screen.set(next);
                }
            });
        }
        rows(
            screen,
            Rc::new(|press| ASKED.with_borrow_mut(|asked| asked.push(press))),
        )
    }
}

/// Mounts the rows in a focused window, as `first` shows them, with a route for later screens.
fn mount(
    first: Screen,
) -> (
    Core<ApproxTextEngine>,
    Vec<MountItem>,
    async_channel::Sender<Screen>,
) {
    let (post, screens) = async_channel::bounded(1);
    FIRST.set(Some(first));
    SCREENS.set(Some(screens));
    ASKED.take();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(500.0)));
    let mut focused = WindowState::default();
    focused.visible = true;
    focused.focused = true;
    core.set_environment(Environment {
        window_state: Some(focused),
        ..Environment::default()
    });
    core.mount_root(&Root::new::<Rows>(|| ()));
    let items = core.commit().expect("the rows mounted").items;
    (core, items, post)
}

fn button(items: &[MountItem], label: &str) -> nsh_core::NodeId {
    let text = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == label => Some(*id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {label}"));
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == text => Some(*parent),
            _ => None,
        })
        .expect("its button")
}

fn announced(items: &[MountItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                command: Command::Announce(said),
                ..
            } => Some(said.clone()),
            _ => None,
        })
        .collect()
}

/// Showing the rows reads them, and each button sends what its row drew: Allow and Show System
/// Settings the revision, under the section's visit, Not now the open attempt, Check again a read.
/// Mutations: no read on show; send another revision; end another attempt.
#[test]
fn showing_reads_the_rows_and_each_button_sends_what_its_row_drew() {
    let States {
        prompt,
        failed,
        opened,
        ..
    } = states();
    let (mut core, items, _post) = mount(shown(&[keys(prompt)], (0, None)));
    assert_eq!(ASKED.take(), [GrantPress::Check], "showing reads the rows");
    assert!(core.component_event(
        button(&items, "Allow"),
        EventKind::Press,
        &EventPayload::None
    ));
    let [
        GrantPress::Ask {
            grant: Grant::Keys,
            revision,
            how: How::Main,
            ..
        },
    ] = ASKED.take()[..]
    else {
        panic!("one Allow");
    };
    assert_eq!(revision, prompt.revision);

    let (mut core, items, _post) = mount(shown(&[keys(opened)], (0, None)));
    ASKED.take();
    for label in ["Show System Settings", "Ask macOS instead", "Not now"] {
        assert!(core.component_event(button(&items, label), EventKind::Press, &EventPayload::None));
    }
    let (attempt, _) = opened.open.expect("an open attempt");
    let asked = ASKED.take();
    assert!(
        matches!(
            asked[..],
            [
                GrantPress::Ask { how: How::Settings, revision: r1, .. },
                GrantPress::Ask { how: How::Request, revision: r2, .. },
                GrantPress::NotNow(id),
            ] if r1 == opened.revision && r2 == opened.revision && id == attempt
        ),
        "{asked:?}"
    );

    let (mut core, items, _post) = mount(shown(&[keys(failed)], (0, None)));
    ASKED.take();
    assert!(core.component_event(
        button(&items, "Check again"),
        EventKind::Press,
        &EventPayload::None
    ));
    assert_eq!(ASKED.take(), [GrantPress::Check]);
}

/// A row drawn before its window lost the focus still presses under a live claim once the focus
/// is back, though nothing redrew it. Mutation: take the claim when the row is drawn.
#[test]
fn a_press_after_the_focus_comes_back_carries_a_live_claim() {
    let States { prompt, .. } = states();
    let (mut core, items, _post) = mount(shown(&[keys(prompt)], (0, None)));
    for focused in [false, true] {
        let mut state = WindowState::default();
        state.visible = true;
        state.focused = focused;
        core.set_environment(Environment {
            window_state: Some(state),
            ..Environment::default()
        });
        core.commit();
    }
    assert!(
        matches!(
            ASKED.take()[..],
            [GrantPress::Check, GrantPress::Left(_), GrantPress::Check]
        ),
        "showing, leaving and coming back"
    );
    assert!(core.component_event(
        button(&items, "Allow"),
        EventKind::Press,
        &EventPayload::None
    ));
    let [GrantPress::Ask { ref visit, .. }] = ASKED.take()[..] else {
        panic!("one Allow");
    };
    assert!(visit.live(), "the press claims the visit as it is now");
}

/// An attempt that ends allowed while the rows show is said once; one that ended before they
/// showed isn't. Mutations: announce the count found on mount; announce on every screen.
#[test]
fn an_allowed_attempt_is_announced_once_while_its_row_shows() {
    let States { on, .. } = states();
    let (mut core, items, post) = mount(shown(&[keys(on)], (3, Some(Grant::Keys))));
    assert_eq!(
        announced(&items),
        Vec::<String>::new(),
        "an earlier attempt"
    );
    let mut show = |screen| {
        post.try_send(screen).expect("room for one screen");
        core.run_component_tasks();
        core.commit()
            .map_or_else(Vec::new, |batch| announced(&batch.items))
    };
    assert_eq!(
        show(shown(&[keys(on)], (4, Some(Grant::Keys)))),
        ["Input Monitoring allowed"]
    );
    let mut reopen = keys(on);
    reopen.reopen = true;
    assert_eq!(
        show(shown(&[reopen], (4, Some(Grant::Keys)))),
        Vec::<String>::new()
    );
}

thread_local! {
    static PREFERRED: RefCell<Vec<(u64, GrantPress)>> = const { RefCell::new(Vec::new()) };
}

/// Settings' shared content on Privacy, as both Settings hosts mount it, with the keys' row.
struct Privacy;

impl Component for Privacy {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::settings_view::{self, PreferencePress, Settings};
        use kumochi_shell_core::presence::navigation::Section;

        let mut screen = FIRST.take().expect("a first screen");
        screen.appearance_generation = Some(4);
        settings_view::content(
            Settings {
                screen: signal(screen),
                ..Settings::new(crate::platform::shortcut_section)
            },
            || Section::Privacy,
            (px(160.0), settings_view::section_refs()),
            |_| {},
            |generation, press| {
                if let PreferencePress::Grant(press) = press {
                    PREFERRED.with_borrow_mut(|all| all.push((generation, press)));
                }
            },
            |_, _| {},
            (|| true, |_| {}),
        )
    }
}

/// Privacy shows the keys' row and hands its presses on as the settings view's grant presses,
/// the route both Settings hosts gate by their admission. Mutation: route them as Privacy's own.
#[test]
fn privacy_hands_its_rows_presses_on_under_the_settings_view() {
    let States { prompt, .. } = states();
    FIRST.set(Some(shown(&[keys(prompt)], (0, None))));
    PREFERRED.take();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(560.0), Points(900.0)));
    let mut focused = WindowState::default();
    focused.visible = true;
    focused.focused = true;
    core.set_environment(Environment {
        window_state: Some(focused),
        ..Environment::default()
    });
    core.mount_root(&Root::new::<Privacy>(|| ()));
    let items = core.commit().expect("Privacy mounted").items;
    assert!(core.component_event(
        button(&items, "Allow"),
        EventKind::Press,
        &EventPayload::None
    ));
    let preferred = PREFERRED.take();
    assert!(
        matches!(
            preferred[..],
            [
                (4, GrantPress::Check),
                (4, GrantPress::Ask { grant: Grant::Keys, how: How::Main, revision, .. }),
            ] if revision == prompt.revision
        ),
        "{preferred:?}"
    );
}
