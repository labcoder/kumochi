use std::cell::RefCell;

use kumochi_shell_core::grants::{Effect, End, Grants, Guide, Offer, Page, Refused, Route, Seen};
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
        let effects = grants.refresh(SETTINGS);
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
/// only when the feature lost its hold for want of the grant. A row whose use the system refused
/// while it reads on says so, with the path and Open Settings. Mutations: offer Allow once macOS
/// won't ask; drop Not now while checking; offer Ask macOS instead without a prompt; say Allowed
/// when a reopen is needed; say Allowed after a refusal.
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

    let screen = Grant::Screen;
    let mut grants = Grants::new(&[screen]);
    let [Effect::Read(_, id)] = grants.refresh(SETTINGS)[..] else {
        panic!("one read");
    };
    let on = Some(seen(Access::On, Offer::Prompt));
    assert_eq!(grants.read(screen, id, on, Page::Current), []);
    assert_eq!(grants.refused(screen), []);
    let refused = GrantRow {
        grant: screen,
        state: grants.row(screen).expect("the screen's row"),
        reopen: false,
    };
    let buttons = [(Button::OpenSettings, false)];
    let sentence = Some(Text::GrantScreenRefused);
    assert_eq!(face(&refused), draws(sentence, true, false, &buttons));
}

/// What the machine saw of a row that reads off decides its line, and every such line comes with
/// the path and Open Settings. The keys' read can lag a grant until Kumochi reopens, so a row
/// whose keys were lost for want of it never says it's still off: it keeps the plain line.
/// Mutations: say "still off" for a row that needs a reopen; show Allow on a lost row; draw
/// limited as allowed.
#[test]
fn an_off_row_says_what_was_seen_and_a_limited_one_says_so() {
    let States { prompt, on, .. } = states();
    let read_again = |grants: &mut Grants, access| {
        let effects = grants.refresh(SETTINGS);
        read(grants, &effects, Some(seen(access, Offer::Settings)));
        row(grants)
    };
    let mut grants = Grants::new(&[Grant::Keys]);
    assert_eq!(
        read_again(&mut grants, Access::Limited).seen.access,
        Access::Limited
    );
    let limited = row(&grants);
    let lost = read_again(&mut grants, Access::Off);
    let effects = grants.press(Grant::Keys, lost.revision, How::Settings);
    let [Effect::Ask(attempt, ..)] = read(
        &mut grants,
        &effects,
        Some(seen(Access::Off, Offer::Prompt)),
    )[..] else {
        panic!("one ask");
    };
    grants.asked(attempt, Ok(Route::Settings(Guide::List)));
    grants.end(attempt, kumochi_shell_core::grants::End::NotNow);
    let asked_askable = row(&grants);
    let asked = RowState {
        prompt: false,
        ..asked_askable
    };
    let settings = |line| Face {
        line: Some(line),
        path: true,
        waiting: false,
        buttons: vec![(Button::OpenSettings, false)],
    };
    for (state, reopen, drawn) in [
        (limited, false, settings(Text::GrantLimited)),
        (lost, false, settings(Text::GrantLost)),
        (lost, true, settings(Text::GrantLost)),
        (asked, false, settings(Text::GrantAsked)),
        (asked_askable, false, settings(Text::GrantAsked)),
        (asked, true, settings(Text::GrantOff)),
        (asked_askable, true, face(&keys(prompt))),
        (on, false, face(&keys(on))),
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
    static DRAWN: std::cell::Cell<&'static [Grant]> = const { std::cell::Cell::new(SETTINGS) };
    static ASKED: RefCell<Vec<GrantPress>> = const { RefCell::new(Vec::new()) };
    static SCREENS: RefCell<Option<async_channel::Receiver<Screen>>> = const { RefCell::new(None) };
    static FIRST: RefCell<Option<Screen>> = const { RefCell::new(None) };
}

fn shown(rows: &[GrantRow], allowed: (u64, Option<Grant>)) -> Screen {
    Screen {
        grants: Arc::new(GrantsDisplay {
            rows: rows.to_vec(),
            allowed,
            pane: ControlPane::default(),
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
            Some(Rc::new(|press| {
                ASKED.with_borrow_mut(|asked| asked.push(press));
            })),
            nsh_core::element::stored(0),
            DRAWN.get(),
        )
    }
}

fn texts(items: &[MountItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn microphone_shows_its_own_switch_in_settings_and_welcome() {
    let States { spent, .. } = states();
    let mic = GrantRow {
        grant: Grant::Microphone,
        state: spent,
        reopen: false,
    };
    for drawn in [SETTINGS, WELCOME] {
        DRAWN.set(drawn);
        let (_core, items, _post) = mount(shown(&[mic], (0, None)));
        DRAWN.set(SETTINGS);
        let words = texts(&items);
        assert!(words.iter().any(|text| text == "Microphone"));
        assert!(words.iter().any(|text| text.ends_with("› Microphone.")));
        assert!(words.iter().any(|text| text.contains("your microphone")));
    }
    let display = shown(&[mic], (0, None)).grants;
    assert_eq!(
        catalog().get(said(&display, Grant::Microphone)),
        "Microphone allowed"
    );
}

#[test]
fn welcome_voice_rereads_the_microphone_on_a_grant_change_and_return_not_every_frame() {
    use crate::platform::settings_view::{VoicePress, welcome_voice};

    thread_local! {
        static READS: Cell<u32> = const { Cell::new(0) };
    }
    struct Voice;
    impl Component for Voice {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let screen = signal(FIRST.take().unwrap());
            let screens = SCREENS.take().unwrap();
            nsh_core::element::spawn(async move {
                while let Ok(next) = screens.recv().await {
                    screen.set(next);
                }
            });
            welcome_voice(
                screen,
                || true,
                |press| {
                    assert!(matches!(press, VoicePress::RefreshMicrophone));
                    READS.set(READS.get() + 1);
                },
            )
        }
    }
    let States { prompt, on, .. } = states();
    let screen = |state| {
        let mic = GrantRow {
            grant: Grant::Microphone,
            state,
            reopen: false,
        };
        let mut screen = shown(&[mic], (0, None));
        screen.welcome.generation = Some(3);
        screen
    };
    let (post, screens) = async_channel::bounded(1);
    FIRST.set(Some(screen(prompt)));
    SCREENS.set(Some(screens));
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(660.0)));
    window(&mut core, Shown::Visible);
    core.mount_root(&Root::new::<Voice>(|| ()));
    core.commit();
    assert_eq!(READS.get(), 1);
    screen_to(&mut core, &post, screen(on));
    assert_eq!(READS.get(), 2);
    let mut same = screen(on);
    same.window += 1;
    screen_to(&mut core, &post, same);
    assert_eq!(READS.get(), 2);
    let mut away = WindowState::default();
    away.visible = true;
    away.focused = false;
    core.set_environment(Environment {
        window_state: Some(away),
        ..Environment::default()
    });
    core.commit();
    assert_eq!(READS.get(), 2);
    window(&mut core, Shown::Visible);
    core.commit();
    assert_eq!(READS.get(), 3);
}

/// A start with a saved microphone has a Voice row on show read its list again, though the hold came
/// from another app, and never one that isn't on show. Mutations: wait for focus; ask from another
/// section or a hidden window.
#[test]
fn a_start_rereads_the_microphone_only_while_settings_shows_voice() {
    use crate::platform::settings_view::{self, PreferencePress, Settings, VoicePress};
    use kumochi_shell_core::presence::navigation::Section;

    thread_local! {
        static READS: Cell<u32> = const { Cell::new(0) };
        static SECTION: Cell<Section> = const { Cell::new(Section::Voice) };
    }
    struct Page;
    impl Component for Page {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let settings = Settings {
                screen: signal(FIRST.take().unwrap()),
                ..Settings::new(crate::platform::shortcut_section)
            };
            let screens = SCREENS.take().unwrap();
            nsh_core::element::spawn(async move {
                while let Ok(next) = screens.recv().await {
                    settings.screen.set(next);
                }
            });
            let window = nsh_core::element::desktop::current_window();
            let visible = nsh_core::element::computed(move || {
                window.state().is_some_and(|state| state.visible)
            });
            settings_view::content(
                settings,
                || SECTION.get(),
                signal(None),
                (px(160.0), settings_view::section_refs()),
                |_| {},
                |_, press| {
                    if let PreferencePress::Voice(VoicePress::RefreshMicrophone) = press {
                        READS.set(READS.get() + 1);
                    }
                },
                |_, _| {},
                (move || visible.get(), |_| {}),
            )
        }
    }
    let mic = GrantRow {
        grant: Grant::Microphone,
        state: states().on,
        reopen: false,
    };
    let screen = |opens| {
        let mut screen = on_view(shown(&[mic], (0, None)), Some(4));
        let mut voice = settings_view::VoiceDisplay::installed([1, 1]);
        voice.microphone.opens = opens;
        screen.voice = Some(Arc::new(voice));
        screen
    };
    for (section, visible, entry, reread) in [
        (Section::Voice, true, 1, 1),
        (Section::Voice, false, 1, 0),
        (Section::Privacy, true, 0, 0),
    ] {
        READS.set(0);
        SECTION.set(section);
        let (post, screens) = async_channel::bounded(1);
        FIRST.set(Some(screen(0)));
        SCREENS.set(Some(screens));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(560.0), Points(900.0)));
        window(&mut core, Shown::Visible);
        core.mount_root(&Root::new::<Page>(|| ()));
        core.commit();
        assert_eq!(READS.get(), entry);
        let mut away = WindowState::default();
        away.visible = visible;
        away.focused = false;
        core.set_environment(Environment {
            window_state: Some(away),
            ..Environment::default()
        });
        core.commit();
        screen_to(&mut core, &post, screen(1));
        assert_eq!(READS.get(), entry + reread, "{section:?} {visible}");
        window(&mut core, Shown::Visible);
        core.commit();
        assert_eq!(READS.get(), 2 * entry + reread, "once on return");
    }
}

/// Screen Recording's row shows in Settings and in Welcome with its own words, and a screen reader
/// hears its own line once it's allowed. Mutations: leave the row without words; draw it only in
/// Settings; say another row's line.
#[test]
fn the_screen_recording_row_shows_its_words_in_settings_and_welcome() {
    let States { spent, .. } = states();
    let screen = GrantRow {
        grant: Grant::Screen,
        state: spent,
        reopen: false,
    };
    let app = kumochi_protocol::constants::DISPLAY_NAME;
    for drawn in [SETTINGS, WELCOME] {
        DRAWN.set(drawn);
        let (_core, items, _post) = mount(shown(&[screen], (0, None)));
        DRAWN.set(SETTINGS);
        let texts = texts(&items);
        for line in [
            "Screen Recording".to_owned(),
            format!("Lets {app} take a screenshot when you send one with a hold or a message."),
            "It's in System Settings › Privacy & Security › Screen & System Audio Recording."
                .to_owned(),
        ] {
            assert!(texts.contains(&line), "{line}: {texts:?}");
        }
    }
    let display = shown(&[screen], (0, None)).grants;
    assert_eq!(
        catalog().get(said(&display, Grant::Screen)),
        "Screen Recording allowed"
    );
}

/// The other apps' row shows in Settings, with the pane named as this macOS names it, and never in
/// Welcome, where the keys' row still shows. Mutations: draw it in Welcome; name one pane for
/// every macOS.
#[test]
fn the_other_apps_row_names_its_pane_and_stays_out_of_welcome() {
    let States { spent, .. } = states();
    let control = GrantRow {
        grant: Grant::Control,
        state: spent,
        reopen: false,
    };
    for (pane, path) in [
        (ControlPane::Accessibility, "Accessibility."),
        (
            ControlPane::DeviceControl,
            "Device Control and Data Access.",
        ),
        (ControlPane::Override, "System & App Protection Override."),
    ] {
        let mut screen = shown(&[keys(spent), control], (0, None));
        Arc::make_mut(&mut screen.grants).pane = pane;
        let (_core, items, _post) = mount(screen);
        let texts = texts(&items);
        assert!(texts.iter().any(|text| text == "Other apps"), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|text| text
                    == &format!("It's in System Settings › Privacy & Security › {path}")),
            "{pane:?}: {texts:?}"
        );
    }
    DRAWN.set(WELCOME);
    let (_core, items, _post) = mount(shown(&[keys(spent), control], (0, None)));
    DRAWN.set(SETTINGS);
    let texts = texts(&items);
    assert!(
        texts.iter().any(|text| text == "Input Monitoring"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|text| text == "Other apps"), "{texts:?}");
    assert!(WELCOME.contains(&Grant::Keys) && !WELCOME.contains(&Grant::Control));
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
    assert_eq!(
        ASKED.take(),
        [GrantPress::Check(SETTINGS)],
        "showing reads the rows"
    );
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
    assert_eq!(ASKED.take(), [GrantPress::Check(SETTINGS)]);
}

/// A press whose link to System Settings didn't open leaves the row saying where the permission
/// is, with Open Settings to try the link again and, while macOS can still ask, Ask macOS
/// instead, which asks only when it's pressed. Mutations: forget the link that didn't open; drop
/// Ask macOS instead; offer it once macOS won't ask.
#[test]
fn a_link_that_did_not_open_leaves_the_path_and_ask_macos_instead() {
    let off = Some(seen(Access::Off, Offer::Prompt));
    let mut grants = Grants::new(&[Grant::Keys]);
    let effects = grants.refresh(SETTINGS);
    read(&mut grants, &effects, off);
    let effects = grants.press(Grant::Keys, row(&grants).revision, How::Main);
    let [Effect::Ask(attempt, ..)] = read(&mut grants, &effects, off)[..] else {
        panic!("one ask");
    };
    assert_eq!(
        grants.asked(attempt, Err(Refused::Unopened)),
        [Effect::Release(attempt, End::Refused(Refused::Unopened))]
    );
    let unopened = row(&grants);
    let path = "It's in System Settings › Privacy & Security › Input Monitoring.";

    let (mut core, items, _post) = mount(shown(&[keys(unopened)], (0, None)));
    ASKED.take();
    let drawn = texts(&items);
    assert!(drawn.iter().any(|text| text == path), "{drawn:?}");
    assert!(!drawn.iter().any(|text| text == "Allow"), "{drawn:?}");
    for label in ["Open Settings", "Ask macOS instead"] {
        assert!(core.component_event(button(&items, label), EventKind::Press, &EventPayload::None));
    }
    let asked = ASKED.take();
    assert!(
        matches!(
            asked[..],
            [
                GrantPress::Ask { how: How::Settings, revision: r1, .. },
                GrantPress::Ask { how: How::Request, revision: r2, .. },
            ] if r1 == unopened.revision && r2 == unopened.revision
        ),
        "{asked:?}"
    );
    let effects = grants.press(Grant::Keys, unopened.revision, How::Request);
    assert!(
        matches!(
            read(&mut grants, &effects, off)[..],
            [Effect::Ask(_, Grant::Keys, How::Request)]
        ),
        "the press asks macOS, after its own check"
    );

    let spent = RowState {
        prompt: false,
        ..unopened
    };
    let (_core, items, _post) = mount(shown(&[keys(spent)], (0, None)));
    let drawn = texts(&items);
    assert!(drawn.iter().any(|text| text == path), "{drawn:?}");
    assert!(
        !drawn.iter().any(|text| text == "Ask macOS instead"),
        "{drawn:?}"
    );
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
            [
                GrantPress::Check(_),
                GrantPress::Left(_),
                GrantPress::Check(_)
            ]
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
    let control = |access| {
        let mut state = on;
        state.seen.access = access;
        GrantRow {
            grant: Grant::Control,
            state,
            reopen: false,
        }
    };
    assert_eq!(
        show(shown(&[control(Access::On)], (5, Some(Grant::Control)))),
        ["Access to other apps allowed"]
    );
    assert_eq!(
        show(shown(
            &[control(Access::Limited)],
            (6, Some(Grant::Control))
        )),
        ["Limited to the apps you chose in System Settings."],
        "an attempt that ended on some apps is said as limited"
    );
}

thread_local! {
    static PREFERRED: RefCell<Vec<(u64, GrantPress)>> = const { RefCell::new(Vec::new()) };
    static HOSTS: std::cell::Cell<usize> = const { std::cell::Cell::new(1) };
}

/// Settings' shared content on Privacy, as each Settings host mounts it over the same settings,
/// with the keys' row: `HOSTS` copies, as while the panel hands Settings to the pop-out.
struct Privacy;

impl Component for Privacy {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::settings_view::{self, PreferencePress, Settings};
        use kumochi_shell_core::presence::navigation::Section;

        let settings = Settings {
            screen: signal(FIRST.take().expect("a first screen")),
            ..Settings::new(crate::platform::shortcut_section)
        };
        if let Some(screens) = SCREENS.take() {
            nsh_core::element::spawn(async move {
                while let Ok(next) = screens.recv().await {
                    settings.screen.set(next);
                }
            });
        }
        view().children(
            (0..HOSTS.get())
                .map(|_| {
                    settings_view::content(
                        settings,
                        || Section::Privacy,
                        signal(None),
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
                    .into_element()
                })
                .collect::<Vec<_>>(),
        )
    }
}

/// The keys' row on Privacy under settings view 4, in `hosts` Settings hosts of one shown and
/// focused window, with a route for later screens.
fn privacy(
    rows: &[GrantRow],
    allowed: (u64, Option<Grant>),
    hosts: usize,
) -> (
    Core<ApproxTextEngine>,
    Vec<MountItem>,
    async_channel::Sender<Screen>,
) {
    let (post, screens) = async_channel::bounded(1);
    FIRST.set(Some(on_view(shown(rows, allowed), Some(4))));
    SCREENS.set(Some(screens));
    HOSTS.set(hosts);
    PREFERRED.take();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(560.0), Points(900.0)));
    window(&mut core, Shown::Visible);
    core.mount_root(&Root::new::<Privacy>(|| ()));
    let items = core.commit().expect("Privacy mounted").items;
    (core, items, post)
}

fn on_view(mut screen: Screen, generation: Option<u64>) -> Screen {
    screen.appearance_generation = generation;
    screen
}

/// Shows the window, or hides it as the Mac's Hide does, without a minimize or a lost focus.
fn window(core: &mut Core<ApproxTextEngine>, shown: Shown) {
    let mut state = WindowState::default();
    state.visible = shown == Shown::Visible;
    state.focused = true;
    core.set_environment(Environment {
        window_state: Some(state),
        ..Environment::default()
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Visible,
    Hidden,
}

/// Hands the mounted view `screen`: what it announced, and every mount item it changed.
fn screen_to(
    core: &mut Core<ApproxTextEngine>,
    post: &async_channel::Sender<Screen>,
    screen: Screen,
) -> Vec<MountItem> {
    post.try_send(screen).expect("room for one screen");
    core.run_component_tasks();
    core.commit().map_or_else(Vec::new, |batch| batch.items)
}

/// Whether the control `label` names is disabled, as last drawn.
fn disabled(items: &[MountItem], label: &str) -> Option<bool> {
    items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { props, .. }
            if props.accessibility.label.as_deref() == Some(label) =>
        {
            Some(props.accessibility.state.disabled)
        }
        _ => None,
    })
}

/// One attempt serves every row and the newest press wins it, so no row is disabled for another
/// row's open handoff: its button stays usable, for a screen reader too, and sends its own press,
/// which the machine takes. Mutation: disable or drop the other row's ask while a handoff is open.
#[test]
fn a_row_s_ask_stays_usable_while_another_row_s_handoff_is_open() {
    let off = Some(seen(Access::Off, Offer::Settings));
    let mut grants = Grants::new(&[Grant::Keys, Grant::Control]);
    for effect in grants.refresh(SETTINGS) {
        let Effect::Read(grant, id) = effect else {
            panic!("only reads");
        };
        grants.read(grant, id, off, Page::Current);
    }
    let display = |grants: &Grants| {
        SETTINGS
            .iter()
            .filter_map(|&grant| {
                Some(GrantRow {
                    grant,
                    state: grants.row(grant)?,
                    reopen: false,
                })
            })
            .collect::<Vec<_>>()
    };
    let other = "Other apps, Open Settings";
    let (mut core, _items, post) = mount(shown(&display(&grants), (0, None)));
    let effects = grants.press(Grant::Keys, row(&grants).revision, How::Settings);
    let [Effect::Ask(attempt, ..)] = read(&mut grants, &effects, off)[..] else {
        panic!("one ask");
    };
    grants.asked(attempt, Ok(Route::Settings(Guide::List)));
    let open = screen_to(&mut core, &post, shown(&display(&grants), (0, None)));
    assert_eq!(disabled(&open, other), Some(false));

    ASKED.take();
    assert!(core.component_event(
        labelled_button(&open, other),
        EventKind::Press,
        &EventPayload::None
    ));
    let drawn = grants.row(Grant::Control).expect("the row").revision;
    assert!(matches!(
        ASKED.take()[..],
        [GrantPress::Ask { grant: Grant::Control, how: How::Settings, revision, .. }]
            if revision == drawn
    ));
    assert!(matches!(
        grants.press(Grant::Control, drawn, How::Settings)[..],
        [
            Effect::Helper(None),
            Effect::Release(ended, End::NotNow),
            Effect::Read(Grant::Control, _)
        ] if ended == attempt
    ));
}

/// Privacy's other parts redraw from every screen, but its rows stay mounted: their visit, its
/// read on show and their announcement's count outlive a screen that changes something else.
/// Mutation: draw the rows inside a part that reads the screen.
#[test]
fn a_screen_update_leaves_the_rows_mounted_and_reads_nothing() {
    let States { on, .. } = states();
    let (mut core, _items, post) = privacy(&[keys(on)], (3, Some(Grant::Keys)), 1);
    assert!(matches!(PREFERRED.take()[..], [(4, GrantPress::Check(_))]));
    let mut other = on_view(shown(&[keys(on)], (3, Some(Grant::Keys))), Some(4));
    other.assistant = "Mochi".into();
    screen_to(&mut core, &post, other);
    assert_eq!(PREFERRED.take(), []);
}

/// While the panel hands Settings to the pop-out, both hosts show Privacy for a moment: an attempt
/// allowed then is said once, not once per host. Mutation: let each mount announce for itself.
#[test]
fn two_hosts_showing_the_row_announce_an_allowed_attempt_once() {
    let States { on, .. } = states();
    let (mut core, _items, post) = privacy(&[keys(on)], (3, Some(Grant::Keys)), 2);
    let items = screen_to(
        &mut core,
        &post,
        on_view(shown(&[keys(on)], (4, Some(Grant::Keys))), Some(4)),
    );
    assert_eq!(announced(&items), ["Input Monitoring allowed"]);
}

/// A hidden window's rows say nothing of an attempt allowed meanwhile, and showing the window
/// again doesn't replay it. Mutation: announce whatever the window's state.
#[test]
fn rows_in_a_hidden_window_announce_nothing_then_or_on_return() {
    let States { on, .. } = states();
    let (mut core, _items, post) = privacy(&[keys(on)], (3, Some(Grant::Keys)), 1);
    window(&mut core, Shown::Hidden);
    core.commit();
    let allowed = on_view(shown(&[keys(on)], (4, Some(Grant::Keys))), Some(4));
    assert_eq!(
        announced(&screen_to(&mut core, &post, allowed)),
        Vec::<String>::new()
    );
    window(&mut core, Shown::Visible);
    core.commit();
    let mut reopen = keys(on);
    reopen.reopen = true;
    let back = on_view(shown(&[reopen], (4, Some(Grant::Keys))), Some(4));
    assert_eq!(
        announced(&screen_to(&mut core, &post, back)),
        Vec::<String>::new()
    );
}

/// While the link reconnects there's no settings view to send under, so the row's buttons are
/// disabled, as Clear chat is; they work again once a view returns. Mutation: leave them enabled.
#[test]
fn the_row_s_buttons_are_disabled_while_there_is_no_settings_view() {
    let States { prompt, .. } = states();
    let (mut core, items, post) = privacy(&[keys(prompt)], (0, None), 1);
    assert_eq!(disabled(&items, "Input Monitoring, Allow"), Some(false));
    let offline = screen_to(
        &mut core,
        &post,
        on_view(shown(&[keys(prompt)], (0, None)), None),
    );
    assert_eq!(disabled(&offline, "Input Monitoring, Allow"), Some(true));
    let back = screen_to(
        &mut core,
        &post,
        on_view(shown(&[keys(prompt)], (0, None)), Some(5)),
    );
    assert_eq!(disabled(&back, "Input Monitoring, Allow"), Some(false));
    PREFERRED.take();
    assert!(core.component_event(
        labelled_button(&back, "Input Monitoring, Allow"),
        EventKind::Press,
        &EventPayload::None
    ));
    assert!(
        matches!(
            PREFERRED.take()[..],
            [(5, GrantPress::Ask { how: How::Main, .. })]
        ),
        "the press goes out under the new view"
    );
}

fn labelled_button(items: &[MountItem], label: &str) -> nsh_core::NodeId {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(label) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {label}"))
}

/// Privacy shows the keys' row and hands its presses on as the settings view's grant presses,
/// the route both Settings hosts gate by their admission. Mutation: route them as Privacy's own.
#[test]
fn privacy_hands_its_rows_presses_on_under_the_settings_view() {
    let States { prompt, .. } = states();
    let (mut core, items, _post) = privacy(&[keys(prompt)], (0, None), 1);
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
                (4, GrantPress::Check(_)),
                (4, GrantPress::Ask { grant: Grant::Keys, how: How::Main, revision, .. }),
            ] if revision == prompt.revision
        ),
        "{preferred:?}"
    );
}
