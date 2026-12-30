//! Delete everything in the pump: the switch that offers it, one confirmation per opening,
//! the maintenance window that holds the profile, and the restart that ends the shell once.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::message::{
    AppearanceSettings, AssistantName, Backdrop, Category, ControlToBrain, DockPosition,
    EraseState, ErrorKey, Incarnation, KumoRate, Look, Remaining, SettingsOp, UserError,
};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, LinkState, Session};
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::wanted::{Front, PeekEvent};
use kumochi_shell_core::runs::{EraseStatus, Maintenance, Models, Notice};
use kumochi_shell_core::settings::{AppearanceChange, Update};
use nsh_core::element::{Component, IntoElement, NoEvent, Root, Scope, signal};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, KeyEvent, MountItem, NodeId, Points, ROOT_ID,
    Size,
};

use super::tests::settings_at;
use super::{
    Act, Begun, DockGeometry, NativeEvent, Next, Owed, Pick, Quit, SettingsPress, Shell, TypingAsk,
    TypingEvent,
};
use crate::platform::backstop::{Backstop, Ending, Limit};
use crate::platform::erase::{Page, Press, Screen};
use crate::platform::settings_view::Settings;
use crate::platform::welcome_view::WelcomeInput;
use crate::words::catalog;

fn recording() -> (LinkHandle, Receiver<ControlToBrain>) {
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    (link, controls)
}

pub(super) fn sent(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    std::iter::from_fn(|| heard.try_recv().ok()).collect()
}

#[expect(clippy::fn_params_excessive_bools, reason = "the wire's one bit")]
fn erase(request: u32, remove_models: bool) -> ControlToBrain {
    ControlToBrain::EraseProfile {
        request,
        remove_models,
    }
}

fn connect(shell: &mut Shell, generation: u64) {
    shell.apply(LinkEvent::Connected(Session::detached(
        generation,
        Incarnation(1),
    )));
}

/// Connection `generation` with its ordinary settings, so the profile is open.
fn open(shell: &mut Shell, generation: u64) {
    connect(shell, generation);
    shell.apply(settings_at(generation, DockPosition::Center));
}

fn fresh(generation: u64) -> LinkEvent {
    let mut event = settings_at(generation, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut event else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = false;
    event
}

#[test]
fn only_a_current_fresh_profile_opens_the_first_run_window() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 2);
    shell.apply(fresh(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Hidden);

    shell.apply(fresh(2));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
    let window = shell.screen.window;
    close(&mut shell);
    assert_eq!(shell.screen.page, Page::Hidden);
    connect(&mut shell, 3);
    shell.apply(fresh(3));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Hidden);
    assert_eq!(shell.screen.window, window);
    assert!(!sent(&heard).iter().any(|frame| matches!(
        frame,
        ControlToBrain::Settings(kumochi_protocol::message::SettingsOp::FinishOnboarding)
    )));

    let mut existing = Shell::new(LinkHandle::detached());
    open(&mut existing, 1);
    existing.erase_screen();
    assert_eq!(existing.screen.page, Page::Hidden);

    let mut fresh_launch = Shell::new(LinkHandle::detached());
    connect(&mut fresh_launch, 1);
    let mut event = fresh(1);
    let LinkEvent::Settings { view, .. } = &mut event else {
        unreachable!("the fixture sends settings")
    };
    view.appearance.look = Look::Dusk;
    fresh_launch.apply(event);
    fresh_launch.erase_screen();
    assert_eq!(fresh_launch.screen.page, Page::Welcome(Welcome::Language));
    assert_eq!(fresh_launch.screen.welcome.notice, None);
    let appearance = fresh_launch
        .owed
        .iter()
        .position(
            |owed| matches!(owed, Owed::Next(Next::Appearance(saved)) if saved.look == Look::Dusk),
        )
        .expect("saved Dusk appearance");
    let welcome = fresh_launch
        .owed
        .iter()
        .position(|owed| {
            matches!(owed, Owed::Next(Next::Screen(screen)) if screen.page == Page::Welcome(Welcome::Language))
        })
        .expect("Welcome opens");
    assert!(appearance < welcome);
}

fn welcome_input(shell: &mut Shell, generation: u64, input: WelcomeInput) {
    let Page::Welcome(step) = shell.screen.page else {
        panic!("the welcome must be shown");
    };
    shell.native(
        NativeEvent::Welcome {
            window: shell.screen.window,
            generation,
            step,
            input,
        },
        Instant::now(),
    );
    shell.erase_screen();
}

#[test]
fn welcome_and_privacy_agree_on_whether_a_talk_hold_can_share_the_screen() {
    use nsh_core::element::{ParentElement, px, view};

    use crate::drawing::tests::{staged, system_dark};
    use crate::platform::{settings_view, welcome_view};

    thread_local! {
        static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
    }

    struct Disclosures;

    impl Component for Disclosures {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let screen = SCREEN.take().expect("the pump's screen");
            let settings = Settings::new(|_| view().into_element());
            let window = screen.window;
            settings.screen.set(screen);
            view()
                .child(welcome_view::welcome(
                    Welcome::Shortcut,
                    window,
                    settings,
                    |_| {},
                    |_, _, _, _| {},
                ))
                .child(settings_view::content(
                    settings,
                    || kumochi_shell_core::presence::navigation::Section::Privacy,
                    signal(None),
                    (px(160.0), settings_view::section_refs()),
                    |_| {},
                    |_, _| {},
                    |_, _| {},
                    (|| true, |_| {}),
                ))
        }
    }

    let capable = "With screen sharing on, releasing the talk shortcut can send one screenshot of the display under your pointer with your words to your selected model, if it supports screenshots. If you use Claude Code, its local process handles the image and may keep a copy. The image isn’t saved in chat history.";
    let save_only = "The shortcut can’t take or send screenshots in this session. The setting saves your choice, which may apply after a restart.";
    for (drawing, counter, hears, expected) in [
        (false, Some(false), true, save_only),
        (false, Some(true), true, save_only),
        (true, Some(false), true, save_only),
        (true, Some(true), false, save_only),
        (true, Some(true), true, capable),
        #[cfg(any(windows, target_os = "macos"))]
        (true, None, true, capable),
    ] {
        let (link, heard) = recording();
        let mut shell = if drawing {
            let (painter, _stage) = kumochi_render::fixture::painter();
            Shell::drawing(
                link,
                super::Drawings::new(staged(), painter, Box::new(|_| {}), system_dark),
            )
        } else {
            Shell::new(link)
        };
        shell.voice_models.speech_input = hears;
        if let Some(counter) = counter {
            shell.counter = counter.then_some::<fn() -> i64>(|| 0);
        } else {
            assert!(<crate::platform::Os as crate::platform::Watch>::INPUT_COUNTER.is_some());
            assert_eq!(
                <crate::platform::Os as crate::platform::Watch>::RELEASE_COUNTER.is_some(),
                expected == capable,
                "the platform's own release counter"
            );
        }
        shell.show(Page::Welcome(Welcome::Shortcut));
        shell.erase_screen();
        SCREEN.set(Some(shell.screen));

        let mut core = Core::new(ApproxTextEngine, Size::new(Points(620.0), Points(900.0)));
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.mount_root(&Root::new::<Disclosures>(|| ()));
        let items = core.commit().expect("disclosures mounted").items;
        let texts: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } => Some(text.text.as_str()),
                _ => None,
            })
            .collect();
        let copy: Vec<_> = texts
            .iter()
            .copied()
            .filter(|text| *text == capable || *text == save_only)
            .collect();
        assert_eq!(
            copy,
            [expected, expected],
            "drawing={drawing}, counter={counter:?}, hears={hears}"
        );
        assert!(texts.contains(&"You can turn screen sharing off in Settings → Privacy."));
        assert!(!texts.iter().any(|text| text.contains("Try it here")));
        assert_eq!(sent(&heard), []);
    }
}

const COMPLETE: &str = "This profile’s local data was deleted.";

fn mounted_erase_receipt(screen: &Screen) -> Vec<String> {
    thread_local! {
        static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
    }

    struct AppPage;

    impl Component for AppPage {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let screen = SCREEN.take().expect("the pump's screen");
            let window = screen.window;
            let settings = Settings::new(crate::platform::shortcut_section);
            settings.screen.set(screen);
            crate::platform::erase::content(window, settings, |_| {}, |_, _, _, _| {}, |_| {})
        }
    }

    SCREEN.set(Some(screen.clone()));
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(620.0)));
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.mount_root(&Root::new::<AppPage>(|| ()));
    core.commit()
        .expect("the app page mounted")
        .items
        .into_iter()
        .filter_map(|item| match item {
            MountItem::Text { text, .. }
                if text.text.starts_with(COMPLETE) || text.text.contains("sign-in entr") =>
            {
                Some(text.text.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_erase_receipt_belongs_to_the_first_visit_to_language() {
    for (remote_confirmed, others, lines) in [
        (true, 0, vec![COMPLETE.to_owned()]),
        (
            false,
            3,
            vec![COMPLETE.to_owned(), catalog().erase_others_left(3)],
        ),
    ] {
        let mut shell = Shell::new(LinkHandle::detached());
        let state = EraseState::Complete {
            remote_confirmed,
            others,
        };
        let receipt = |generation| LinkEvent::ProfileErase {
            generation,
            request: None,
            state,
            maintenance: false,
        };
        let maintenance = if remote_confirmed {
            None
        } else {
            connect(&mut shell, 1);
            shell.apply(erased(1, None, state));
            shell.apply(LinkEvent::State(LinkState::Reconnecting));
            shell.erase_screen();
            assert_eq!(shell.screen.page, Page::Maintenance);
            assert_eq!(shell.screen.welcome.notice, None);
            assert_eq!(mounted_erase_receipt(&shell.screen), Vec::<String>::new());
            Some(shell.screen.window)
        };
        connect(&mut shell, 2);
        shell.apply(receipt(2));
        shell.erase_screen();
        assert_eq!(
            shell.screen.page,
            maintenance.map_or(Page::Hidden, |_| Page::Maintenance)
        );
        shell.apply(fresh(2));
        shell.erase_screen();
        assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
        if let Some(window) = maintenance {
            press(&mut shell, Press::Close { window });
            press(&mut shell, Press::Unshown { window });
        }
        let expected = Some(Notice { others });
        assert_eq!(shell.screen.welcome.notice, expected);
        assert_eq!(mounted_erase_receipt(&shell.screen), lines);
        let welcome_window = shell.screen.window;
        shell.apply(LinkEvent::State(LinkState::Reconnecting));
        welcome_input(&mut shell, 2, WelcomeInput::Continue);
        assert_eq!(shell.screen.welcome.notice, expected);
        connect(&mut shell, 3);
        shell.apply(fresh(3));
        shell.erase_screen();
        welcome_input(&mut shell, 2, WelcomeInput::Continue);
        assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
        assert_eq!(shell.screen.window, welcome_window);
        assert_eq!(shell.screen.welcome.notice, expected);
        welcome_input(&mut shell, 3, WelcomeInput::Continue);
        assert_eq!(shell.screen.page, Page::Welcome(Welcome::Greeting));
        assert_eq!(shell.chat.runs().erase_notice(), None);
        assert_eq!(mounted_erase_receipt(&shell.screen), Vec::<String>::new());
        shell.apply(receipt(3));
        welcome_input(&mut shell, 3, WelcomeInput::Back);
        assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
        assert_eq!(shell.screen.welcome.notice, None);
        assert_eq!(mounted_erase_receipt(&shell.screen), Vec::<String>::new());
    }
}

#[test]
fn finish_later_while_offline_spends_the_receipt_without_finishing() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(LinkEvent::ProfileErase {
        generation: 1,
        request: None,
        state: EraseState::Complete {
            remote_confirmed: false,
            others: 0,
        },
        maintenance: false,
    });
    shell.apply(fresh(1));
    shell.erase_screen();
    assert_eq!(shell.screen.welcome.notice, Some(Notice { others: 0 }));
    sent(&heard);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    close(&mut shell);
    assert_eq!(shell.screen.page, Page::Hidden);
    assert_eq!(shell.chat.runs().erase_notice(), None);
    connect(&mut shell, 2);
    shell.apply(fresh(2));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Hidden);
    assert_eq!(sent(&heard), []);
}

#[test]
fn greeting_saves_a_name_without_advancing_until_continue() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(fresh(1));
    shell.erase_screen();
    sent(&heard);
    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(
            SettingsOp::CompleteOnboardingStep(kumochi_protocol::message::OnboardingStep::Language)
        )]
    );
    let LinkEvent::Settings { view, .. } = fresh(1) else {
        unreachable!("fixture settings");
    };
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    let sentinel = "SENTINEL-NAME";
    let event = NativeEvent::Welcome {
        window: shell.screen.window,
        generation: 1,
        step: Welcome::Greeting,
        input: WelcomeInput::Name(sentinel.to_owned()),
    };
    let printed = format!("{event:?}");
    assert!(!printed.contains(sentinel));
    assert!(!printed.contains(format!("{:?}", sentinel.as_bytes()).trim_matches(['[', ']'])));
    shell.native(event, Instant::now());
    welcome_input(&mut shell, 1, WelcomeInput::SaveName);
    let name = AssistantName::new(sentinel).expect("valid name");
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetAssistantName(
            name.clone()
        ))]
    );
    assert!(shell.screen.welcome.saving);
    welcome_input(
        &mut shell,
        1,
        WelcomeInput::Name("Not yet editable".to_owned()),
    );
    assert_eq!(shell.screen.assistant, sentinel);
    welcome_input(&mut shell, 1, WelcomeInput::Back);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
    assert_eq!(sent(&heard), []);

    let mut event = fresh(1);
    let LinkEvent::Settings { view, answer, .. } = &mut event else {
        unreachable!("the fixture sends settings")
    };
    view.assistant_name = name;
    *answer = true;
    shell.apply(event);
    shell.erase_screen();
    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert!(!shell.screen.welcome.saving);
    assert_eq!(shell.screen.assistant, sentinel);
    close(&mut shell);
    assert_eq!(shell.screen.page, Page::Hidden);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(
            SettingsOp::CompleteOnboardingStep(kumochi_protocol::message::OnboardingStep::Language)
        )]
    );
}

#[test]
fn reopening_the_app_after_finish_later_resumes_the_saved_step_once() {
    let mut shell = Shell::new(LinkHandle::detached());
    connect(&mut shell, 1);
    let mut event = fresh(1);
    let LinkEvent::Settings { view, .. } = &mut event else {
        unreachable!()
    };
    view.onboarding_from = kumochi_protocol::message::OnboardingStep::YourName;
    shell.apply(event);
    press(&mut shell, Press::FinishLater { window: 1 });
    assert_eq!(shell.page, Page::Hidden);
    for _ in 0..2 {
        shell.native(NativeEvent::ReopenApp, Instant::now());
        assert_eq!(shell.page, Page::Welcome(Welcome::YourName));
        assert_eq!(shell.window, 2);
    }
    press(&mut shell, Press::FinishLater { window: 2 });
    shell.link.begin_quit();
    shell.native(NativeEvent::ReopenApp, Instant::now());
    assert_eq!(shell.page, Page::Hidden);
}

#[test]
fn welcome_resumes_saved_progress_and_only_ready_can_finish() {
    use kumochi_protocol::message::{ErrorKey, OnboardingStep};

    for (from, step) in [
        (OnboardingStep::Greeting, Welcome::Greeting),
        (OnboardingStep::YourName, Welcome::YourName),
        (OnboardingStep::Accounts, Welcome::Connect),
        (OnboardingStep::Permissions, Welcome::Voice),
        (OnboardingStep::Voice, Welcome::Voice),
        (OnboardingStep::Shortcut, Welcome::Shortcut),
        (OnboardingStep::Ready, Welcome::Ready),
    ] {
        let (link, heard) = recording();
        let mut shell = Shell::new(link);
        shell.grants = kumochi_shell_core::grants::Grants::new(&[]);
        connect(&mut shell, 1);
        let mut event = fresh(1);
        let LinkEvent::Settings { view, .. } = &mut event else {
            unreachable!("fixture settings");
        };
        view.onboarding_from = from;
        shell.apply(event);
        shell.erase_screen();
        sent(&heard);
        assert_eq!(shell.screen.page, Page::Welcome(step));
        welcome_input(&mut shell, 1, WelcomeInput::Finish);
        if step == Welcome::Ready {
            welcome_input(&mut shell, 1, WelcomeInput::Finish);
            assert_eq!(
                sent(&heard),
                [ControlToBrain::Settings(SettingsOp::FinishOnboarding)]
            );
            assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
            assert!(shell.screen.welcome.saving);
            welcome_input(&mut shell, 1, WelcomeInput::Back);
            press(&mut shell, Press::FinishLater { window: 1 });
            assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
            assert_eq!(sent(&heard), []);
            let LinkEvent::Settings { mut view, .. } = fresh(1) else {
                unreachable!("fixture settings");
            };
            shell.apply(LinkEvent::Error {
                generation: 1,
                error: ErrorKey::SettingsRefused.into(),
            });
            shell.apply(LinkEvent::Settings {
                generation: 1,
                view: view.clone(),
                answer: true,
            });
            shell.erase_screen();
            assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
            assert!(!shell.screen.welcome.saving);
            assert!(shell.screen.welcome.finish_error);
            welcome_input(&mut shell, 1, WelcomeInput::Finish);
            assert_eq!(
                sent(&heard),
                [ControlToBrain::Settings(SettingsOp::FinishOnboarding)]
            );
            view.onboarded = true;
            shell.apply(LinkEvent::Settings {
                generation: 1,
                view,
                answer: true,
            });
            shell.erase_screen();
            assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
            shell.native(
                NativeEvent::Tick,
                Instant::now() + super::welcome::DEPARTURE,
            );
            shell.erase_screen();
            assert_eq!(shell.screen.page, Page::Hidden);
        } else {
            assert_eq!(sent(&heard), []);
            close(&mut shell);
            assert_eq!(shell.screen.page, Page::Hidden);
            assert_eq!(sent(&heard), []);
        }
    }
}

/// Settings for a profile whose Welcome is at Ready, its dock saved at the bottom left.
fn at_ready(generation: u64) -> LinkEvent {
    let mut event = settings_at(generation, DockPosition::BottomLeft);
    let LinkEvent::Settings { view, .. } = &mut event else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = false;
    view.onboarding_from = kumochi_protocol::message::OnboardingStep::Ready;
    event
}

/// Ready asks for a model only once every account reads not set up, and stops when one is
/// connected with the page open. Mutations: ask before the accounts are heard; read them once.
#[test]
fn ready_knows_whether_a_model_can_answer() {
    use kumochi_protocol::message::{AccountView, ClaudeCodeView, ConnectionsView, KeyView};

    let (mut shell, _heard) = ready_over_a_dock(Instant::now());
    let asks = |shell: &mut Shell| {
        shell.erase_screen();
        assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
        shell.screen.welcome.needs_model
    };
    assert!(!asks(&mut shell), "no account heard yet");
    shell.apply(LinkEvent::Account {
        generation: 1,
        view: AccountView::SignedOut {
            revocation_unconfirmed: false,
        },
    });
    for (anthropic, needs) in [(KeyView::Missing, true), (KeyView::Ready, false)] {
        shell.apply(LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic,
                anthropic_revision: None,
                claude_code: ClaudeCodeView::NotFound,
            },
        });
        assert_eq!(asks(&mut shell), needs);
    }
}

/// The brain's answer that finishes the profile `at_ready` opened.
fn finished(generation: u64) -> LinkEvent {
    let mut event = at_ready(generation);
    let LinkEvent::Settings { view, answer, .. } = &mut event else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = true;
    *answer = true;
    event
}

/// Welcome on Ready over a placed dock, with nothing owed or sent yet.
fn ready_over_a_dock(now: Instant) -> (Shell, Receiver<ControlToBrain>) {
    let (mut shell, heard) = placed_with_a_profile(now);
    shell.apply(at_ready(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
    sent(&heard);
    shell.owed.clear();
    (shell, heard)
}

fn opens_peek(shell: &Shell) -> bool {
    shell.owed.iter().any(
        |owed| matches!(owed, Owed::Next(Next::Present(p)) if p.peek == Some(Visibility::Open)),
    )
}

/// The brain's accepted finish for what Ready's Finish asked, and the wake the leave armed.
fn leave_begun(shell: &mut Shell, heard: &Receiver<ControlToBrain>) -> Instant {
    welcome_input(shell, 1, WelcomeInput::Finish);
    assert_eq!(
        sent(heard),
        [ControlToBrain::Settings(SettingsOp::FinishOnboarding)]
    );
    let before = Instant::now();
    shell.apply(finished(1));
    let after = Instant::now();
    shell.erase_screen();
    let wakes: Vec<_> = shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Wake(at)) => Some(*at),
            _ => None,
        })
        .collect();
    let [until] = wakes[..] else {
        panic!("one wake for the leave, not {wakes:?}");
    };
    assert!(
        (before + super::welcome::DEPARTURE..=after + super::welcome::DEPARTURE).contains(&until),
        "the leave lasts the departure"
    );
    until
}

/// Requirement 2.7 without a moving window: an accepted finish this window asked for keeps Ready
/// up while Kumo leaves toward the dock, then closes it and opens the peek in one turn. Mutation:
/// close on the accepted view (main's behaviour), or drop the landing.
#[test]
fn an_asked_finish_keeps_ready_while_kumo_leaves_then_opens_the_peek() {
    let now = Instant::now();
    let (mut shell, heard) = ready_over_a_dock(now);
    let until = leave_begun(&mut shell, &heard);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
    assert_eq!(
        shell.screen.welcome.leaving,
        Some([-1, 1]),
        "toward the saved bottom-left dock"
    );
    assert!(shell.screen.welcome.saving, "the page's buttons are off");
    assert!(!opens_peek(&shell), "nothing opens over Welcome");

    shell.owed.clear();
    welcome_input(&mut shell, 1, WelcomeInput::Back);
    let early = until
        .checked_sub(Duration::from_millis(1))
        .expect("the leave began after the clock's start");
    shell.native(NativeEvent::Woke(until), early);
    shell.erase_screen();
    assert_eq!(
        shell.screen.page,
        Page::Welcome(Welcome::Ready),
        "neither a press nor an early wake ends the leave"
    );
    assert!(
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Wake(at)) if *at == until)),
        "an early wake is asked for again"
    );

    shell.owed.clear();
    shell.native(NativeEvent::Woke(until), until);
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Hidden);
    assert_eq!(shell.screen.welcome.leaving, None);
    assert!(opens_peek(&shell), "Kumo arrives on the dock's peek");
    assert_eq!(sent(&heard), [], "the leave sends the brain nothing");

    shell.owed.clear();
    shell.native(NativeEvent::Tick, until + Duration::from_millis(1));
    assert!(!presents(&shell), "the landing happens once");
}

/// Only a finish this window asked for plays the leave; a link drop keeps the ask (the landing a
/// reconnect used to lose), and closing the window or Esc mid-leave lands at once.
#[test]
fn an_unasked_finish_closes_quietly_and_an_asked_one_survives_a_reconnect_and_a_close() {
    let now = Instant::now();
    let (mut shell, _) = ready_over_a_dock(now);
    shell.apply(finished(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Hidden);
    assert!(!opens_peek(&shell), "nothing this window asked for");
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Wake(_)))),
        "no leave was armed"
    );

    let exits: [fn(u64) -> Press; 2] = [
        |window| Press::Close { window },
        |window| Press::WelcomeEscape { window },
    ];
    for exit in exits {
        let (mut shell, heard) = ready_over_a_dock(now);
        welcome_input(&mut shell, 1, WelcomeInput::Finish);
        sent(&heard);
        connect(&mut shell, 2);
        shell.apply(finished(2));
        shell.erase_screen();
        assert_eq!(
            shell.screen.page,
            Page::Welcome(Welcome::Ready),
            "a finish the brain took before the drop still plays the leave"
        );
        assert_eq!(shell.screen.welcome.leaving, Some([-1, 1]));
        shell.owed.clear();
        let window = shell.screen.window;
        press(&mut shell, exit(window));
        assert_eq!(shell.screen.page, Page::Hidden);
        assert!(opens_peek(&shell), "leaving early lands at once");
        shell.owed.clear();
        shell.native(
            NativeEvent::Tick,
            Instant::now() + super::welcome::DEPARTURE,
        );
        assert!(!presents(&shell), "and its wake lands nothing more");
    }
}

#[test]
fn continue_records_each_step_without_requiring_an_account_or_name() {
    use kumochi_protocol::message::OnboardingStep;

    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    shell.grants = kumochi_shell_core::grants::Grants::new(&[]);
    connect(&mut shell, 1);
    shell.apply(fresh(1));
    shell.erase_screen();
    let window = shell.screen.window;
    sent(&heard);

    for (recorded, next) in [
        (OnboardingStep::Language, Welcome::Greeting),
        (OnboardingStep::Greeting, Welcome::YourName),
        (OnboardingStep::YourName, Welcome::Connect),
        (OnboardingStep::Accounts, Welcome::Voice),
        (OnboardingStep::Voice, Welcome::Shortcut),
        (OnboardingStep::Shortcut, Welcome::Ready),
    ] {
        welcome_input(&mut shell, 1, WelcomeInput::Continue);
        assert_eq!(shell.screen.page, Page::Welcome(next));
        assert_eq!(shell.screen.window, window);
        assert_eq!(
            sent(&heard),
            [ControlToBrain::Settings(
                SettingsOp::CompleteOnboardingStep(recorded)
            )]
        );
    }
}

#[test]
fn welcome_with_grant_rows_records_permissions_without_waiting_for_access() {
    use kumochi_protocol::message::OnboardingStep;
    use kumochi_shell_core::grants::{Grant, Grants};
    use kumochi_shell_core::onboarding::WelcomePages;

    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    shell.grants = Grants::new(&[Grant::Keys, Grant::Screen]);
    connect(&mut shell, 1);
    let LinkEvent::Settings { mut view, .. } = fresh(1) else {
        unreachable!("fixture settings");
    };
    view.onboarding_from = OnboardingStep::Accounts;
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view: view.clone(),
        answer: false,
    });
    shell.erase_screen();
    sent(&heard);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Connect));
    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Permissions));
    assert_eq!(shell.screen.welcome.pages, WelcomePages::WithPermissions);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(
            SettingsOp::CompleteOnboardingStep(OnboardingStep::Accounts)
        )]
    );
    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Voice));
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(
            SettingsOp::CompleteOnboardingStep(OnboardingStep::Permissions)
        )]
    );
    welcome_input(&mut shell, 1, WelcomeInput::Back);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Permissions));

    let mut resumed = Shell::new(LinkHandle::detached());
    resumed.grants = Grants::new(&[Grant::Keys]);
    connect(&mut resumed, 1);
    view.onboarding_from = OnboardingStep::Permissions;
    resumed.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: false,
    });
    assert_eq!(resumed.page, Page::Welcome(Welcome::Permissions));
}

#[test]
fn welcome_keeps_your_name_until_the_save_succeeds() {
    use kumochi_protocol::message::{ErrorKey, NameError, OnboardingStep, UserError, UserName};
    use kumochi_shell_core::settings::Error;

    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    let LinkEvent::Settings { mut view, .. } = fresh(1) else {
        unreachable!("fixture settings");
    };
    view.onboarding_from = OnboardingStep::YourName;
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view: view.clone(),
        answer: false,
    });
    shell.erase_screen();
    sent(&heard);
    let page = Page::Welcome(Welcome::YourName);

    welcome_input(&mut shell, 1, WelcomeInput::Name("two\nlines".to_owned()));
    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert_eq!(shell.screen.page, page);
    assert_eq!(
        shell.screen.welcome.error,
        Some(Error::Validation(NameError::NotOneLine))
    );
    assert_eq!(sent(&heard), []);

    let name = UserName::new("Casey").expect("fixture name");
    let refused = UserError::from(ErrorKey::SettingsRefused);
    welcome_input(&mut shell, 1, WelcomeInput::Name(name.as_str().to_owned()));
    welcome_input(&mut shell, 1, WelcomeInput::SaveName);
    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert_eq!(shell.screen.page, page);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetUserName(Some(
            name.clone()
        )))]
    );
    shell.apply(LinkEvent::Error {
        generation: 1,
        error: refused.clone(),
    });
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view: view.clone(),
        answer: true,
    });
    shell.erase_screen();
    assert_eq!(shell.screen.page, page);
    assert_eq!(shell.screen.welcome.error, Some(Error::Brain(refused)));
    assert_eq!(sent(&heard), []);

    welcome_input(&mut shell, 1, WelcomeInput::Name(name.as_str().to_owned()));
    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert_eq!(shell.screen.page, page);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetUserName(Some(
            name.clone()
        )))]
    );
    view.user_name = Some(name);
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Connect));
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(
            SettingsOp::CompleteOnboardingStep(OnboardingStep::YourName)
        )]
    );
}

/// Leaving Welcome with a name still being typed, by Finish later or the window's close button, saves
/// one that is valid and drops one that isn't. Mutations: save nothing on the way out; keep the edit.
#[test]
fn leaving_welcome_saves_a_valid_name_and_drops_an_invalid_one() {
    use kumochi_protocol::message::{OnboardingStep, UserName};

    let later = |shell: &mut Shell| {
        let window = shell.screen.window;
        press(shell, Press::FinishLater { window });
    };
    let casey = UserName::new("Casey").expect("fixture name");
    for leave in [later, close] {
        for (typed, saved) in [("Casey", Some(casey.clone())), ("two\nlines", None)] {
            let (link, heard) = recording();
            let mut shell = Shell::new(link);
            connect(&mut shell, 1);
            let mut event = fresh(1);
            let LinkEvent::Settings { view, .. } = &mut event else {
                unreachable!("fixture settings");
            };
            view.onboarding_from = OnboardingStep::YourName;
            shell.apply(event);
            shell.erase_screen();
            sent(&heard);
            welcome_input(&mut shell, 1, WelcomeInput::Name(typed.to_owned()));
            leave(&mut shell);
            assert_eq!(shell.screen.page, Page::Hidden, "{typed:?}");
            let kept = saved.is_some();
            let ops: Vec<_> = saved
                .map(|name| ControlToBrain::Settings(SettingsOp::SetUserName(Some(name))))
                .into_iter()
                .collect();
            assert_eq!(sent(&heard), ops, "{typed:?}");
            let field = Welcome::YourName.field().expect("the name's field");
            assert_eq!(shell.prefs.value(field) == typed, kept, "{typed:?}");
        }
    }
}

/// A Finish the connection couldn't take says so and leaves Ready open to press again. Mutation:
/// take an unsent finish as asked.
#[test]
fn an_unsent_finish_says_so_and_can_be_pressed_again() {
    let mut link = LinkHandle::detached();
    let heard = link.record_controls_bounded();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(at_ready(1));
    shell.erase_screen();
    let session = shell.session.clone().expect("connected");
    while shell
        .link
        .send_control(&session, ControlToBrain::ScreenOfferFor(None))
    {}
    welcome_input(&mut shell, 1, WelcomeInput::Finish);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Ready));
    assert!(shell.screen.welcome.finish_error, "it says so");
    assert!(!shell.screen.welcome.saving, "nothing is on its way");
    assert!(!sent(&heard).contains(&ControlToBrain::Settings(SettingsOp::FinishOnboarding)));

    welcome_input(&mut shell, 1, WelcomeInput::Finish);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::FinishOnboarding)]
    );
    assert!(shell.screen.welcome.saving);
    assert!(!shell.screen.welcome.finish_error);
}

fn press(shell: &mut Shell, press: Press) {
    shell.native(NativeEvent::Erase(press), Instant::now());
    shell.erase_screen();
}

/// The close button of the app window the root was last told about.
fn close(shell: &mut Shell) {
    let window = shell.screen.window;
    press(shell, Press::Close { window });
}

/// The app window the root was last told about never showed.
fn unshown(shell: &mut Shell) {
    let window = shell.screen.window;
    press(shell, Press::Unshown { window });
}

/// Opens the typing panel and activates it, the Settings host the user presses in.
fn activated_panel(shell: &mut Shell, now: Instant) -> u64 {
    shell.native(NativeEvent::OpenTyping, now);
    let id = shell.panel().expect("the panel opens").opening.id();
    shell.native(NativeEvent::Typing(TypingEvent::Shown(id)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(id)), now);
    shell.erase_screen();
    id
}

/// A press in panel `id`'s Settings.
fn in_panel(shell: &mut Shell, id: u64, press: SettingsPress) {
    let now = Instant::now();
    shell.native(NativeEvent::Typing(TypingEvent::Settings(id, press)), now);
    shell.erase_screen();
}

/// The user leaves panel `id`, which hides it.
fn leave_panel(shell: &mut Shell, id: u64) {
    let now = Instant::now();
    shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(id, Front::Other)),
        now,
    );
    shell.native(NativeEvent::Typing(TypingEvent::Hidden(id)), now);
    assert!(shell.panel().is_none(), "the departure closed the panel");
}

/// Connection 1's ordinary profile with its typing panel shown and activated.
fn with_panel(now: Instant) -> (Shell, Receiver<ControlToBrain>, u64) {
    let (mut shell, heard) = super::capture_tests::connected(now);
    shell.apply(settings_at(1, DockPosition::Center));
    let panel = activated_panel(&mut shell, now);
    (shell, heard, panel)
}

fn pick(shell: &mut Shell, pick: Pick) {
    shell.native(NativeEvent::Picked(pick), Instant::now());
    shell.erase_screen();
}

/// The final button of a confirmation made under `opening`, as every Settings host hands it on.
fn confirm(shell: &mut Shell, opening: u64, models: Models) {
    shell.confirm_erase(opening, models);
    shell.erase_screen();
}

fn erased(generation: u64, request: Option<u32>, state: EraseState) -> LinkEvent {
    LinkEvent::ProfileErase {
        generation,
        request,
        state,
        maintenance: true,
    }
}

fn left(category: Category) -> Remaining {
    let mut remaining = Remaining::default();
    remaining.add(category);
    remaining
}

/// Try again on `offer`, keeping the recorded models choice.
fn kept_choice(offer: u64) -> Press {
    Press::TryAgain {
        offer,
        models: Models::Keep,
    }
}

/// The Try again the maintenance page shows.
fn offer(shell: &Shell) -> u64 {
    match shell.screen.status {
        EraseStatus::Maintenance(Maintenance::Incomplete {
            retry: Some(offer), ..
        }) => offer,
        other => panic!("no Try again shows: {other:?}"),
    }
}

/// On a platform whose brain erases, Privacy's row is available, the final button is enabled and
/// its press sends one confirmation with the checkbox as it stood.
#[test]
fn a_platform_that_erases_sends_the_confirmation() {
    let (mut shell, heard, panel) = with_panel(Instant::now());
    assert!(shell.screen.offered, "the final button shows enabled");
    assert_eq!(shell.screen.status, EraseStatus::Available);
    sent(&heard);
    let opening = shell
        .screen
        .opening
        .expect("an open profile shows an opening");
    in_panel(
        &mut shell,
        panel,
        SettingsPress::ConfirmErase {
            opening,
            models: Models::Remove,
        },
    );
    assert_eq!(sent(&heard), [erase(1, true)]);
    assert_eq!(shell.screen.status, EraseStatus::Requesting);
}

/// Where the platform's brain doesn't erase, the final button shows disabled and a press sends
/// nothing and spends nothing: the opening still takes the press once the platform does.
#[test]
fn a_platform_that_cannot_erase_disables_the_final_button_and_sends_nothing() {
    let (mut shell, heard, panel) = with_panel(Instant::now());
    shell.delete_everything = false;
    shell.erase_screen();
    assert!(!shell.screen.offered, "the final button shows disabled");
    sent(&heard);
    let opening = shell
        .screen
        .opening
        .expect("an open profile shows an opening");
    let press = SettingsPress::ConfirmErase {
        opening,
        models: Models::Remove,
    };
    in_panel(&mut shell, panel, press.clone());
    assert_eq!(sent(&heard), [], "the platform doesn't erase");
    assert_eq!(shell.screen.status, EraseStatus::Available);
    shell.delete_everything = true;
    in_panel(&mut shell, panel, press);
    assert_eq!(sent(&heard), [erase(1, true)]);
}

/// The pump issues an opening when the profile opens and takes one press for it: a press for
/// another opening, a repeat or a press from before a reconnect sends nothing, and only a press
/// for the current opening does.
#[test]
fn one_confirmation_per_opening_with_its_choice() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    shell.delete_everything = true;
    connect(&mut shell, 1);
    assert_eq!(
        shell.opening, None,
        "nothing to confirm before the profile opens"
    );
    shell.apply(settings_at(1, DockPosition::Center));
    assert_eq!(shell.erase_status(), EraseStatus::Available);
    sent(&heard);
    let opening = shell.opening.expect("the open profile's opening");
    confirm(&mut shell, opening + 1, Models::Remove);
    assert_eq!(sent(&heard), [], "not the pump's opening");
    confirm(&mut shell, opening, Models::Remove);
    assert_eq!(sent(&heard), [erase(1, true)]);
    assert_eq!(shell.erase_status(), EraseStatus::Requesting);
    assert!(shell.inert(), "nothing else of the profile answers now");
    confirm(&mut shell, opening, Models::Keep);
    assert_eq!(sent(&heard), [], "that opening's press was spent");
    let current = shell.opening.expect("a fresh opening");
    confirm(&mut shell, current, Models::Keep);
    assert_eq!(sent(&heard), [], "one per connection");

    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    assert_eq!(shell.opening, None, "a lost connection ends the opening");
    open(&mut shell, 2);
    sent(&heard);
    let reopened = shell.opening.expect("the reopened profile's opening");
    assert_ne!(reopened, current);
    confirm(&mut shell, current, Models::Keep);
    assert_eq!(sent(&heard), [], "a press from before the reconnect");
    confirm(&mut shell, reopened, Models::Keep);
    assert_eq!(sent(&heard), [erase(1, false)], "the checkbox as it stood");
}

/// An erase, once asked, ends the open permission attempt, so no helper or read outlives the
/// profile. Mutation: keep the attempt across the erase.
#[test]
fn an_asked_erase_ends_the_open_permission_attempt() {
    use kumochi_shell_core::grants::{Grant, Grants, How};
    let (link, _heard) = recording();
    let mut shell = Shell::new(link);
    shell.delete_everything = true;
    connect(&mut shell, 1);
    shell.apply(settings_at(1, DockPosition::Center));
    shell.grants = Grants::new(&[Grant::Keys]);
    let revision = shell.grants.row(Grant::Keys).expect("the row").revision;
    shell.grants.press(Grant::Keys, revision, How::Main);
    assert!(shell.grants.open().is_some(), "an attempt");
    let opening = shell.opening.expect("the open profile's opening");
    confirm(&mut shell, opening, Models::Keep);
    assert!(shell.inert());
    assert_eq!(shell.grants.open(), None);
}

/// An erase that may be recorded ends the shell for a fresh one: once, with no quit after it.
#[test]
fn restarting_ends_the_shell_once_and_never_quits() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    open(&mut shell, 1);
    sent(&heard);
    assert!(
        shell
            .apply(LinkEvent::State(LinkState::Restarting))
            .is_none()
    );
    assert!(
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::Restart)))
    );
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::Quit))),
        "never a Quit"
    );
    shell.owed.clear();
    assert!(
        shell.closed().is_none(),
        "the channel's end asks nothing more"
    );
    assert!(shell.apply(LinkEvent::State(LinkState::Failed)).is_none());
    shell.owed.clear();
    pick(&mut shell, Pick::Quit);
    assert!(
        !shell.owed.iter().any(|owed| matches!(owed, Owed::Act(_))),
        "a later Quit asks nothing"
    );
    assert_eq!(sent(&heard), []);
}

/// The restart's own row shows before the shell ends, since nothing shows after.
#[test]
fn restarting_tells_the_window_before_it_ends() {
    let (mut shell, _heard, _) = with_panel(Instant::now());
    shell.owed.clear();
    assert!(
        shell
            .apply(LinkEvent::State(LinkState::Restarting))
            .is_none()
    );
    let order: Vec<_> = shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Screen(screen)) => Some(format!("screen {:?}", screen.link)),
            Owed::Act(Act::Restart) => Some("restart".to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["screen Restarting", "restart"]);
}

/// A shell with its dock placed and showing at rest and its profile open.
pub(super) fn placed_with_a_profile(now: Instant) -> (Shell, Receiver<ControlToBrain>) {
    let (mut shell, heard) = super::capture_tests::connected(now);
    shell.apply(settings_at(1, DockPosition::Center));
    let geometry = DockGeometry::new(
        Position::Center,
        [0, 0, 1440, 900],
        1.0,
        Some(Visibility::Rest),
    )
    .expect("desktop fits");
    shell.native(NativeEvent::DockPlaced(Some(geometry)), now);
    shell.owed.clear();
    (shell, heard)
}

fn presents(shell: &Shell) -> bool {
    shell
        .owed
        .iter()
        .any(|owed| matches!(owed, Owed::Next(Next::Present(_))))
}

/// Delete everything confirms in the panel that showed it: only the active panel's own opening,
/// under the pump's current erase opening, is admitted.
#[test]
fn only_the_active_panel_can_save_appearance_or_confirm_an_erase() {
    let now = Instant::now();
    let (mut shell, heard) = placed_with_a_profile(now);
    shell.native(NativeEvent::OpenTyping, now);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.owed.clear();
    let before = shell
        .opening
        .expect("an open profile keeps an erase opening with no app window");
    let delete = |opening| SettingsPress::ConfirmErase {
        opening,
        models: Models::Remove,
    };
    let appearance = SettingsPress::Appearance {
        generation: 1,
        change: AppearanceChange::Look(Look::Day),
    };
    let panel_press = |shell: &mut Shell, id, press| {
        shell.native(NativeEvent::Typing(TypingEvent::Settings(id, press)), now);
        shell.erase_screen();
    };
    panel_press(&mut shell, 1, appearance.clone());
    panel_press(&mut shell, 1, delete(before));
    assert_eq!(sent(&heard), [], "shown but not yet activated");

    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    let opening = shell.opening.expect("the visit's opening");
    panel_press(&mut shell, 1, delete(before));
    assert_eq!(sent(&heard), [], "an opening from before the visit");
    panel_press(&mut shell, 2, appearance.clone());
    panel_press(&mut shell, 2, delete(opening));
    assert_eq!(sent(&heard), [], "another panel's opening");

    panel_press(&mut shell, 1, appearance);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetLook(Look::Day))]
    );
    panel_press(&mut shell, 1, delete(opening + 1));
    assert_eq!(sent(&heard), [], "not the pump's erase opening");
    shell.owed.clear();
    panel_press(&mut shell, 1, delete(opening));
    assert_eq!(sent(&heard), [erase(1, true)]);
    assert!(
        shell.panel().is_some_and(|panel| panel.activated),
        "the panel shows the request's progress"
    );
    panel_press(&mut shell, 1, delete(opening));
    assert_eq!(sent(&heard), [], "one press per opening");
}

/// Anything that ends the panel ends its confirmation: a press queued under it erases nothing,
/// though the erase opening is still current, and the next panel confirms under its own.
#[test]
fn a_departed_panel_s_confirmation_erases_nothing() {
    let now = Instant::now();
    let (mut shell, heard) = placed_with_a_profile(now);
    shell.native(NativeEvent::OpenTyping, now);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    let opening = shell.opening.expect("an erase opening");
    let queued = TypingEvent::Settings(
        1,
        SettingsPress::ConfirmErase {
            opening,
            models: Models::Keep,
        },
    );
    shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
        now,
    );
    shell.native(NativeEvent::Typing(TypingEvent::Hidden(1)), now);
    assert!(shell.panel().is_none(), "the departure closed the panel");
    shell.native(NativeEvent::Typing(queued.clone()), now);
    assert_eq!(sent(&heard), []);
    assert_eq!(shell.opening, Some(opening), "nothing spent it");

    shell.native(NativeEvent::OpenTyping, now);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(2)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(2)), now);
    shell.native(NativeEvent::Typing(queued), now);
    assert_eq!(sent(&heard), [], "the queued press names the old panel");
    shell.native(
        NativeEvent::Typing(TypingEvent::Settings(
            2,
            SettingsPress::ConfirmErase {
                opening,
                models: Models::Keep,
            },
        )),
        now,
    );
    assert_eq!(sent(&heard), [], "panel 1's opening ended with its visit");
    let visit = shell.opening.expect("panel 2's own opening");
    assert_ne!(visit, opening);
    shell.native(
        NativeEvent::Typing(TypingEvent::Settings(
            2,
            SettingsPress::ConfirmErase {
                opening: visit,
                models: Models::Keep,
            },
        )),
        now,
    );
    assert_eq!(sent(&heard), [erase(1, false)]);
}

fn refused(generation: u64) -> LinkEvent {
    LinkEvent::ProfileErase {
        generation,
        request: Some(1),
        state: EraseState::Busy,
        maintenance: false,
    }
}

#[cfg(windows)]
#[test]
fn shader_saves_stop_before_erase_is_sent_and_resume_on_failure_or_refusal() {
    use crate::platform::Os;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Wake, Waker};

    struct OnSend(AtomicBool);
    impl Wake for OnSend {
        fn wake(self: Arc<Self>) {
            assert_eq!(
                Os::shader_admission(),
                None,
                "the link already sees the erase"
            );
            self.0.store(true, Ordering::Relaxed);
        }
    }

    let (mut shell, heard) = placed_with_a_profile(Instant::now());
    assert_eq!(Os::shader_admission(), Some(1));
    sent(&heard);
    let on_send = Arc::new(OnSend(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&on_send));
    let mut next = std::pin::pin!(heard.recv());
    assert!(
        next.as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    let opening = shell.opening.unwrap();
    confirm(&mut shell, opening, Models::Keep);
    assert!(on_send.0.load(Ordering::Relaxed));
    assert_eq!(sent(&heard), [erase(1, false)]);
    assert_eq!(Os::shader_admission(), None);
    shell.apply(refused(1));
    assert_eq!(Os::shader_admission(), Some(1));
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    assert_eq!(Os::shader_admission(), None);

    let (mut shell, heard) = placed_with_a_profile(Instant::now());
    let opening = shell.opening.unwrap();
    drop(heard);
    confirm(&mut shell, opening, Models::Keep);
    assert!(matches!(shell.erase_status(), EraseStatus::NotSent(_)));
    assert_eq!(Os::shader_admission(), Some(1));
}

/// Panel 1, shown and activated, confirms under its visit's opening.
fn confirmed_in_panel(now: Instant) -> (Shell, Receiver<ControlToBrain>) {
    let (mut shell, heard) = placed_with_a_profile(now);
    close(&mut shell);
    shell.native(NativeEvent::OpenTyping, now);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    let opening = shell.opening.expect("the visit's opening");
    let confirm = SettingsPress::ConfirmErase {
        opening,
        models: Models::Keep,
    };
    shell.native(NativeEvent::Typing(TypingEvent::Settings(1, confirm)), now);
    shell.erase_screen();
    assert_eq!(sent(&heard), [erase(1, false)]);
    assert_eq!(shell.erase_status(), EraseStatus::Requesting);
    (shell, heard)
}

/// The brain's refusal reads in the row of the host that asked, which stayed up: no app window.
#[test]
fn a_refusal_reads_in_the_host_that_asked() {
    let now = Instant::now();
    let (mut shell, _heard) = confirmed_in_panel(now);
    shell.apply(refused(1));
    shell.erase_screen();
    assert_eq!(
        shell.screen.status,
        EraseStatus::Refused(kumochi_shell_core::runs::Refusal::Busy)
    );
    assert!(shell.panel().is_some(), "the panel stays");
    assert_eq!(shell.page, Page::Hidden, "no app window opens for it");
}

/// A refusal is never lost: once the host that asked has closed, the app window shows it until
/// its Close, once.
#[test]
fn a_refusal_after_the_host_closed_shows_in_the_app_window() {
    let now = Instant::now();
    let (mut shell, _heard) = confirmed_in_panel(now);
    shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
        now,
    );
    shell.native(NativeEvent::Typing(TypingEvent::Hidden(1)), now);
    assert!(shell.panel().is_none(), "the user left the panel");
    shell.erase_screen();
    assert_eq!(shell.page, Page::Hidden, "nothing shows while it's asked");
    shell.apply(refused(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Refused);
    assert_eq!(
        shell.screen.status,
        EraseStatus::Refused(kumochi_shell_core::runs::Refusal::Busy)
    );
    close(&mut shell);
    assert_eq!(shell.screen.page, Page::Hidden);
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Hidden, "shown once");

    let (mut shell, _heard) = confirmed_in_panel(now);
    shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
        now,
    );
    shell.apply(refused(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Refused);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.erase_screen();
    assert_eq!(
        shell.screen.page,
        Page::Hidden,
        "the page leaves once the status moves on"
    );
}

/// The pop-out window confirms in place too, and only while the pump admits it.
#[test]
fn the_popout_confirms_where_delete_was_pressed() {
    use kumochi_shell_core::presence::wanted::{Event, Tab, WindowReport};

    let now = Instant::now();
    let (mut shell, heard) = super::capture_tests::connected(now);
    shell.apply(settings_at(1, DockPosition::Center));
    shell.surface(Event::OpenWindow(Tab::Settings), now);
    let window = shell.popout().expect("window opening").generation;
    let before = shell
        .opening
        .expect("an open profile has an erase opening though no app window ever showed");
    let delete = |opening| {
        super::WindowEvent::Settings(
            window,
            SettingsPress::ConfirmErase {
                opening,
                models: Models::Keep,
            },
        )
    };
    shell.native(NativeEvent::Window(delete(before)), now);
    assert_eq!(sent(&heard), [], "not shown yet");
    shell.window_event(super::WindowEvent::Report(window, WindowReport::Shown), now);
    let opening = shell.opening.expect("the visit's opening");
    shell.native(NativeEvent::Window(delete(before)), now);
    assert_eq!(sent(&heard), [], "an opening from before the visit");
    shell.owed.clear();
    shell.native(NativeEvent::Window(delete(opening)), now);
    assert_eq!(sent(&heard), [erase(1, false)]);
    assert!(shell.inert());
    let hides = |shell: &Shell| {
        shell.owed.iter().any(|owed| {
            matches!(
                owed,
                Owed::Next(Next::Window(super::WindowAsk::Hide(hidden))) if *hidden == window
            )
        })
    };
    shell.erase_screen();
    assert!(!hides(&shell), "the pop-out shows the request's progress");
    assert_eq!(shell.page, Page::Hidden, "no app window opens for it");
    shell.apply(erased(1, Some(1), EraseState::Erasing));
    shell.erase_screen();
    assert!(hides(&shell), "maintenance withdraws the pop-out");
    assert_eq!(shell.page, Page::Maintenance);
}

#[test]
fn a_queued_panel_appearance_press_cannot_write_the_reconnected_profile() {
    let now = Instant::now();
    let (mut shell, heard) = placed_with_a_profile(now);
    shell.native(NativeEvent::OpenTyping, now);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    let queued = TypingEvent::Settings(
        1,
        SettingsPress::Appearance {
            generation: 1,
            change: AppearanceChange::Look(Look::Day),
        },
    );

    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    open(&mut shell, 2);
    assert_eq!(shell.panel().expect("panel stayed open").opening.id(), 1);
    shell.native(NativeEvent::Typing(queued), now);
    assert_eq!(
        sent(&heard),
        [],
        "a press made under generation 1 cannot write generation 2"
    );
    shell.native(
        NativeEvent::Typing(TypingEvent::Settings(
            1,
            SettingsPress::Appearance {
                generation: 2,
                change: AppearanceChange::Look(Look::Dusk),
            },
        )),
        now,
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetLook(Look::Dusk))]
    );
}

#[test]
fn settings_in_the_popout_tracks_the_new_profile_after_reconnect() {
    use kumochi_shell_core::presence::wanted::{Event, Tab, WindowReport};

    let now = Instant::now();
    let (mut shell, heard) = super::capture_tests::connected(now);
    shell.apply(settings_at(1, DockPosition::Center));
    shell.surface(Event::OpenWindow(Tab::Settings), now);
    let window = shell.popout().expect("window opening").generation;
    shell.window_event(super::WindowEvent::Report(window, WindowReport::Shown), now);
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Hidden);
    assert_eq!(shell.screen.appearance_generation, Some(1));
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    open(&mut shell, 2);
    shell.erase_screen();
    assert_eq!(shell.screen.appearance_generation, Some(2));
    shell.native(
        NativeEvent::Window(super::WindowEvent::Settings(
            window,
            SettingsPress::Appearance {
                generation: 2,
                change: AppearanceChange::Look(Look::Dusk),
            },
        )),
        now,
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetLook(Look::Dusk))]
    );
}

#[test]
fn deferring_welcome_returns_chat_to_the_placed_dock() {
    let now = Instant::now();
    let (mut shell, _) = placed_with_a_profile(now);
    shell.apply(fresh(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
    shell.owed.clear();
    shell.native(NativeEvent::OpenTyping, now);
    assert!(shell.panel().is_none());
    close(&mut shell);
    assert_eq!(shell.screen.page, Page::Hidden);
    shell.native(NativeEvent::OpenTyping, now);
    assert!(
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Typing(TypingAsk::Open { .. }))))
    );
}

#[test]
fn a_stopped_link_offers_retry_without_opening_peek_over_welcome() {
    let now = Instant::now();
    let opens_peek = |shell: &Shell| {
        shell.owed.iter().any(
            |owed| matches!(owed, Owed::Next(Next::Present(p)) if p.peek == Some(Visibility::Open)),
        )
    };
    for stopped in [LinkState::Failed, LinkState::StoreFull, LinkState::Busy] {
        let (mut ordinary, _) = placed_with_a_profile(now);
        assert!(ordinary.apply(LinkEvent::State(stopped)).is_none());
        assert!(opens_peek(&ordinary));

        let (mut shell, _) = placed_with_a_profile(now);
        shell.apply(fresh(1));
        shell.erase_screen();
        shell.owed.clear();
        assert!(shell.apply(LinkEvent::State(stopped)).is_none());
        shell.erase_screen();
        assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
        assert!(
            shell
                .owed
                .iter()
                .any(|owed| matches!(owed, Owed::Next(Next::Offer(Some(1)))))
        );
        assert!(!opens_peek(&shell));
    }
}

/// Once an erase is asked, the profile's surfaces stop answering: hovering or tapping the dock
/// opens no peek, and an open typing panel stays, shown or asked, until maintenance withdraws it.
#[test]
fn an_erase_request_quiets_the_profile_and_maintenance_withdraws_it() {
    let now = Instant::now();
    let (mut ordinary, _) = placed_with_a_profile(now);
    ordinary.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    assert!(presents(&ordinary), "the fixture's hover opens the peek");

    for shown in [true, false] {
        let (mut shell, heard) = placed_with_a_profile(now);
        shell.native(NativeEvent::OpenTyping, now);
        if shown {
            shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
            shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
        }
        assert!(shell.panel().is_some(), "the panel is asked or shown");
        shell.owed.clear();
        let opening = shell.opening.expect("an open profile has an opening");
        confirm(&mut shell, opening, Models::Keep);
        let erases: Vec<_> = sent(&heard)
            .into_iter()
            .filter(|message| matches!(message, ControlToBrain::EraseProfile { .. }))
            .collect();
        assert_eq!(erases, [erase(1, false)]);
        let hides = |shell: &Shell| {
            shell
                .owed
                .iter()
                .any(|owed| matches!(owed, Owed::Next(Next::Typing(TypingAsk::Hide { .. }))))
        };
        assert!(!hides(&shell), "the request alone withdraws nothing");
        shell.apply(erased(1, Some(1), EraseState::Erasing));
        shell.erase_screen();
        assert!(
            hides(&shell),
            "maintenance withdraws the panel, shown or not"
        );
        shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
        assert!(shell.panel().is_none(), "a late Shown brings nothing back");
    }

    let (mut shell, heard) = placed_with_a_profile(now);
    let opening = shell.opening.expect("an open profile has an opening");
    confirm(&mut shell, opening, Models::Keep);
    assert_eq!(
        sent(&heard)
            .into_iter()
            .filter(|message| matches!(message, ControlToBrain::EraseProfile { .. }))
            .count(),
        1
    );
    shell.owed.clear();
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    shell.native(NativeEvent::Pointer(PeekEvent::BarTapped), now);
    assert!(!presents(&shell), "no peek while the erase is asked");
}

/// A restart takes the one ask, and if it outstays the grace the process still ends as one.
#[test]
fn a_restart_takes_the_one_ask_without_marking_quit() {
    let (fired, ending) = std::sync::mpsc::channel();
    let backstop = Backstop::arm(
        Limit::Start(Instant::now()),
        Duration::from_millis(50),
        Duration::from_secs(600),
        move |end| fired.send(end).expect("the test is listening"),
    )
    .expect("the backstop starts");
    let link = LinkHandle::detached();
    let owner = Quit::new(backstop, Some(link.clone()));
    assert!(matches!(owner.restart(), Some(Begun::Restart)));
    assert!(
        owner.begin().is_none(),
        "a quit after the restart does nothing"
    );
    assert!(owner.restart().is_none());
    assert!(
        !link.is_quitting(),
        "the link that ended is never told Quit"
    );
    assert_eq!(
        ending.recv_timeout(Duration::from_secs(30)),
        Ok(Ending::Restart)
    );
}

/// A quit asked after the link decided a restart, before the pump heard it, ends as the restart.
#[test]
fn a_quit_after_the_link_decided_a_restart_restarts() {
    let backstop = Backstop::arm(
        Limit::Start(Instant::now()),
        Duration::from_secs(600),
        Duration::from_secs(600),
        |_| {},
    )
    .expect("the backstop starts");
    let link = LinkHandle::detached();
    link.mark_restarting();
    let owner = Quit::new(backstop, Some(link.clone()));
    assert!(matches!(owner.begin(), Some(Begun::Restart)));
    assert!(!link.is_quitting(), "no Quit is marked");
    assert!(
        owner.restart().is_none(),
        "the restart's own ask finds it taken"
    );
}

/// A maintenance page no window can show ends the shell on the bounded quit, with the erase
/// still owed; a Welcome that can't show just closes.
#[test]
fn a_page_no_window_shows_never_waits() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(fresh(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
    unshown(&mut shell);
    assert_eq!(shell.screen.page, Page::Hidden);
    assert!(!shell.quit);

    let mut maintenance = Shell::new(LinkHandle::detached());
    connect(&mut maintenance, 1);
    maintenance.apply(erased(1, None, EraseState::Erasing));
    maintenance.erase_screen();
    maintenance.owed.clear();
    unshown(&mut maintenance);
    assert!(
        maintenance
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::Quit)))
    );
    assert_eq!(
        maintenance.erase_status(),
        EraseStatus::Maintenance(Maintenance::Erasing),
        "the erase stays owed"
    );
    assert_eq!(sent(&heard), []);
}

/// Closing the maintenance window is the one quit, even while the page offers the link's Retry:
/// the erase stays owed for the brain's next start, nothing is asked of the brain, and the offer
/// is spent.
#[test]
fn closing_maintenance_quits_and_leaves_the_erase_owed() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(erased(1, None, EraseState::Erasing));
    shell.erase_screen();
    shell.apply(LinkEvent::State(LinkState::Failed));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Maintenance);
    let retry = shell
        .screen
        .retry
        .expect("the page offers the link's Retry");
    shell.owed.clear();
    close(&mut shell);
    assert!(shell.quit);
    assert_eq!(
        shell
            .owed
            .iter()
            .filter(|owed| matches!(owed, Owed::Act(Act::Quit)))
            .count(),
        1
    );
    assert_eq!(
        shell.erase_status(),
        EraseStatus::Maintenance(Maintenance::Starting),
        "the erase stays owed"
    );
    assert_eq!(sent(&heard), []);
    shell.owed.clear();
    pick(&mut shell, Pick::Retry(retry));
    assert!(shell.owed.is_empty(), "the Retry went with the quit");
}

/// A close or unshown press about an app window the page has since left changes nothing: the
/// window shown after it stays, and only its own report ends it.
#[test]
fn a_press_about_an_earlier_window_changes_nothing() {
    let mut shell = Shell::new(LinkHandle::detached());
    connect(&mut shell, 1);
    shell.apply(fresh(1));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Language));
    let welcome = shell.screen.window;
    shell.apply(erased(1, None, EraseState::Erasing));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Maintenance);
    assert_ne!(shell.screen.window, welcome);
    shell.owed.clear();
    press(&mut shell, Press::Unshown { window: welcome });
    press(&mut shell, Press::Close { window: welcome });
    assert_eq!(shell.screen.page, Page::Maintenance);
    let quits = |shell: &Shell| {
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::Quit)))
    };
    assert!(!quits(&shell));
    unshown(&mut shell);
    assert!(quits(&shell));
}

/// The window's screen carries the assistant's name, so the pump's carrier prints its length.
#[test]
fn the_screen_never_prints_the_assistant_s_name() {
    let marker = "SENTINEL-NAME";
    let next = Next::Screen(Box::new(Screen {
        assistant: marker.to_owned(),
        ..Screen::default()
    }));
    let printed = format!("{next:?}");
    assert!(!printed.contains(marker), "as text");
    let bytes = format!("{:?}", marker.as_bytes());
    assert!(
        !printed.contains(bytes.trim_matches(['[', ']'])),
        "as a byte list"
    );
}

#[test]
fn appearance_projects_initial_live_and_reconnected_settings_but_not_stale_views() {
    fn view(shell: &mut Shell, generation: u64, look: Look, backdrop: Backdrop, update: Update) {
        let LinkEvent::Settings { mut view, .. } = settings_at(generation, DockPosition::Center)
        else {
            panic!("settings fixture");
        };
        view.appearance = AppearanceSettings {
            look,
            backdrop,
            ..AppearanceSettings::default()
        };
        shell.apply(LinkEvent::Settings {
            generation,
            view,
            answer: update == Update::Answer,
        });
    }

    fn published(shell: &mut Shell) -> Vec<AppearanceSettings> {
        shell
            .owed
            .drain(..)
            .filter_map(|event| match event {
                Owed::Next(Next::Appearance(value)) => Some(value),
                _ => None,
            })
            .collect()
    }

    let mut shell = Shell::new(LinkHandle::detached());
    connect(&mut shell, 1);
    view(
        &mut shell,
        1,
        Look::Dusk,
        Backdrop::Blurred,
        Update::Unsolicited,
    );
    assert_eq!(
        published(&mut shell),
        [AppearanceSettings {
            look: Look::Dusk,
            backdrop: Backdrop::Blurred,
            kumo_rate: KumoRate::Balanced,
            ..AppearanceSettings::default()
        }]
    );
    view(&mut shell, 1, Look::Day, Backdrop::Blurred, Update::Answer);
    view(&mut shell, 1, Look::Day, Backdrop::Solid, Update::Answer);
    assert_eq!(
        published(&mut shell),
        [
            AppearanceSettings {
                look: Look::Day,
                backdrop: Backdrop::Blurred,
                kumo_rate: KumoRate::Balanced,
                ..AppearanceSettings::default()
            },
            AppearanceSettings {
                look: Look::Day,
                backdrop: Backdrop::Solid,
                kumo_rate: KumoRate::Balanced,
                ..AppearanceSettings::default()
            },
        ]
    );

    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    connect(&mut shell, 2);
    view(
        &mut shell,
        1,
        Look::MatchSystem,
        Backdrop::Blurred,
        Update::Unsolicited,
    );
    assert_eq!(published(&mut shell), []);
    view(
        &mut shell,
        2,
        Look::Day,
        Backdrop::Solid,
        Update::Unsolicited,
    );
    assert_eq!(
        published(&mut shell),
        [AppearanceSettings {
            look: Look::Day,
            backdrop: Backdrop::Solid,
            kumo_rate: KumoRate::Balanced,
            ..AppearanceSettings::default()
        }]
    );
}

#[test]
fn appearance_saves_require_the_current_settings_generation_and_drawable_blur() {
    let (mut shell, heard, panel) = with_panel(Instant::now());
    sent(&heard);
    let appearance = |generation, change| SettingsPress::Appearance { generation, change };
    in_panel(
        &mut shell,
        panel,
        appearance(1, AppearanceChange::Look(Look::Day)),
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetLook(Look::Day))]
    );
    assert_eq!(
        shell.prefs.view().unwrap().appearance.look,
        Look::MatchSystem
    );
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    connect(&mut shell, 2);
    let LinkEvent::Settings {
        mut view,
        generation,
        ..
    } = settings_at(2, DockPosition::Center)
    else {
        panic!("settings fixture");
    };
    view.appearance.backdrop = Backdrop::Solid;
    shell.apply(LinkEvent::Settings {
        view,
        generation,
        answer: false,
    });
    shell.erase_screen();
    sent(&heard);
    in_panel(
        &mut shell,
        panel,
        appearance(1, AppearanceChange::Look(Look::Dusk)),
    );
    in_panel(
        &mut shell,
        panel,
        appearance(2, AppearanceChange::Backdrop(Backdrop::Blurred)),
    );
    assert_eq!(sent(&heard), []);
    shell.native(NativeEvent::Drawable(Backdrop::Blurred), Instant::now());
    in_panel(
        &mut shell,
        panel,
        appearance(2, AppearanceChange::Backdrop(Backdrop::Blurred)),
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetBackdrop(
            Backdrop::Blurred
        ))]
    );
}

/// A panel over settings that saved Solid.
fn with_solid_saved(now: Instant) -> (Shell, Receiver<ControlToBrain>, u64) {
    let (mut shell, heard) = super::capture_tests::connected(now);
    let LinkEvent::Settings {
        mut view,
        generation,
        answer,
    } = settings_at(1, DockPosition::Center)
    else {
        panic!("settings fixture");
    };
    view.appearance.backdrop = Backdrop::Solid;
    shell.apply(LinkEvent::Settings {
        view,
        generation,
        answer,
    });
    let panel = activated_panel(&mut shell, now);
    (shell, heard, panel)
}

#[test]
fn a_backdrop_save_is_sent_only_while_the_system_draws_it() {
    let (mut shell, heard, panel) = with_solid_saved(Instant::now());
    sent(&heard);
    let backdrop = |choice| SettingsPress::Appearance {
        generation: 1,
        change: AppearanceChange::Backdrop(choice),
    };
    shell.native(NativeEvent::Drawable(Backdrop::Glass), Instant::now());
    in_panel(&mut shell, panel, backdrop(Backdrop::Blurred));
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetBackdrop(
            Backdrop::Blurred
        ))],
        "Blurred is below the Glass a system draws"
    );

    let (mut late, heard, panel) = with_solid_saved(Instant::now());
    sent(&heard);
    late.native(NativeEvent::Drawable(Backdrop::Glass), Instant::now());
    late.native(NativeEvent::Drawable(Backdrop::Solid), Instant::now());
    in_panel(&mut late, panel, backdrop(Backdrop::Glass));
    assert_eq!(
        sent(&heard),
        [],
        "a Glass press after the system fell to Solid"
    );
}

#[cfg(target_os = "macos")]
impl Shell {
    fn first_light_voice() -> (Self, Receiver<ControlToBrain>) {
        use kumochi_protocol::message::OnboardingStep;

        let (link, heard) = recording();
        let mut shell = Self::with_chat(
            link,
            super::chat::Chat::default(),
            super::CutView::default(),
        );
        shell.voice_models = super::VoiceModels::NONE;
        connect(&mut shell, 1);
        let mut event = fresh(1);
        let LinkEvent::Settings { view, .. } = &mut event else {
            unreachable!("fixture settings");
        };
        view.onboarding_from = OnboardingStep::Voice;
        view.hold_to_talk = true;
        view.talk_back = true;
        shell.apply(event);
        shell.erase_screen();
        assert_eq!(shell.screen.page, Page::Welcome(Welcome::Voice));
        sent(&heard);
        (shell, heard)
    }

    pub(crate) fn first_light_voice_screen() -> Screen {
        Self::first_light_voice().0.screen
    }
}

#[cfg(target_os = "macos")]
#[test]
fn first_light_voice_refuses_old_presses_without_starting_work_or_changing_choices() {
    use kumochi_protocol::message::{PartState, SttUnload, VoiceView};

    use crate::platform::settings_view::VoicePress;

    let (mut shell, heard) = Shell::first_light_voice();
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        },
    });
    shell.check.start = Some(Box::new(|_, _| panic!("capture must not start")));
    let window = shell.screen.window;
    for choice in [
        VoicePress::UseVoice(false),
        VoicePress::SpeakAnswers(false),
        VoicePress::Idle(SttUnload::After15Min),
        VoicePress::RefreshMicrophone,
        VoicePress::PlaySample,
        VoicePress::CheckMicrophone,
    ] {
        press(
            &mut shell,
            Press::WelcomeVoice {
                window,
                generation: 1,
                press: choice,
            },
        );
    }
    assert_eq!(sent(&heard), []);
    assert!(!shell.owed.iter().any(|work| matches!(
        work,
        Owed::Next(Next::Check(_)) | Owed::Act(Act::Preview(..))
    )));
    // Listing a microphone before permission isn't enough to open it.
    let ticket = microphone_check_ticket(&mut shell);
    shell.microphone_observed(
        ticket,
        super::voice_settings::Observation::Available {
            devices: std::sync::Arc::new([]),
            access: kumochi_shell_core::settings::MicrophoneAccess::Unasked,
        },
    );
    press(
        &mut shell,
        Press::WelcomeVoice {
            window,
            generation: 1,
            press: VoicePress::CheckMicrophone,
        },
    );
    assert!(
        !shell
            .owed
            .iter()
            .any(|work| matches!(work, Owed::Next(Next::Check(_))))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn welcome_checks_the_allowed_mac_microphone_locally_without_a_model() {
    use crate::platform::check_source::CheckAsk;
    use crate::platform::settings_view::VoicePress;

    let (mut shell, heard) = Shell::first_light_voice();
    let window = shell.screen.window;
    let voice = |shell: &mut Shell, press| {
        shell.erase_pressed(
            Press::WelcomeVoice {
                window,
                generation: 1,
                press,
            },
            Instant::now(),
        );
    };
    voice(&mut shell, VoicePress::RefreshMicrophone);
    let ticket = microphone_check_ticket(&mut shell);
    shell.microphone_observed(
        ticket,
        super::voice_settings::Observation::Available {
            devices: std::sync::Arc::new([]),
            access: kumochi_shell_core::settings::MicrophoneAccess::Allowed,
        },
    );
    voice(&mut shell, VoicePress::CheckMicrophone);
    voice(&mut shell, VoicePress::CheckMicrophone);
    assert_eq!(
        shell
            .owed
            .iter()
            .filter(|owed| matches!(owed, Owed::Next(Next::Check(CheckAsk::Listen(..)))))
            .count(),
        1
    );
    assert_eq!(sent(&heard), []);
}

/// Speech input is offered only in the builds whose brain starts its worker; any other Mac build
/// says it has none and refuses a hold with that sentence. Replies install in all of them.
#[test]
#[cfg(target_os = "macos")]
fn mac_voice_offers_speech_input_only_where_its_worker_runs() {
    use kumochi_protocol::message::{PartState, VoiceView};
    use kumochi_shell_core::settings::VoiceAction;
    use kumochi_shell_core::strings::Text;

    let hears = kumochi_protocol::constants::ProductIdentity::ACTIVE.mac_speech()
        && cfg!(not(feature = "first-light"));

    let (link, _) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(fresh(1));
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: PartState::NotInstalled,
            multilingual: None,
            gpu: None,
        },
    });
    let refused = shell.prefs.hold_to_talk_notice(shell.voice_models);
    assert_eq!(refused == Some(Text::VoiceInputUnsupported), !hears);
    let section = shell.prefs.voice_section(shell.voice_host());
    assert_eq!(section.hearing_you.supported, hears);
    let hearing = section.hearing_you.setup.map(|setup| setup.action);
    assert_eq!(hearing, hears.then_some(VoiceAction::Install));
    let install = section
        .talking_back
        .setup
        .expect("replies can be installed");
    assert_eq!(install.action, VoiceAction::Install);
}

/// The brain's switch alone would leave these rows hidden.
#[test]
#[cfg(target_os = "macos")]
fn mac_voice_shows_the_languages_once_the_brain_offers_their_voice() {
    use kumochi_protocol::message::{PartState, SpokenLanguage, VoiceView};
    use kumochi_shell_core::settings::VoiceAction;

    let (link, _) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(fresh(1));
    for multilingual in [None, Some(PartState::NotInstalled)] {
        shell.apply(LinkEvent::Voice {
            generation: 1,
            view: VoiceView {
                speech_input: PartState::NotInstalled,
                spoken_replies: PartState::NotInstalled,
                multilingual,
                gpu: None,
            },
        });
        let section = shell.prefs.voice_section(shell.voice_host());
        let shown = section.languages.map(|languages| {
            let install = languages.model.setup.expect("the voice can be installed");
            (languages.language.choice, install.action)
        });
        let expected = (Some(SpokenLanguage::English), VoiceAction::Install);
        assert_eq!(shown, multilingual.map(|_| expected));
    }
}

#[test]
#[cfg(windows)]
fn windows_voice_offers_both_models_and_refreshes_the_microphone() {
    use crate::platform::settings_view::VoicePress;
    use kumochi_protocol::message::{PartState, VoiceView};
    use kumochi_shell_core::settings::VoiceAction;
    use kumochi_shell_core::strings::Text;

    let hears = kumochi_protocol::voice::WINDOWS_SPEECH;
    let (link, _) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(fresh(1));
    shell.show(Page::Welcome(Welcome::Voice));
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: PartState::NotInstalled,
            multilingual: None,
            gpu: None,
        },
    });
    let refused = shell.prefs.hold_to_talk_notice(shell.voice_models);
    assert_eq!(refused == Some(Text::VoiceInputUnsupported), !hears);
    let section = shell.prefs.voice_section(shell.voice_host());
    assert_eq!(section.hearing_you.supported, hears);
    let hearing = section.hearing_you.setup.map(|setup| setup.action);
    assert_eq!(hearing, hears.then_some(VoiceAction::Install));
    let install = section
        .talking_back
        .setup
        .expect("replies can be installed");
    assert_eq!(install.action, VoiceAction::Install);
    let window = shell.window;
    press(
        &mut shell,
        Press::WelcomeVoice {
            window,
            generation: 1,
            press: VoicePress::RefreshMicrophone,
        },
    );
    assert_eq!(microphone_check_ticket(&mut shell), 1);
}

#[test]
fn settings_rechecks_each_model_before_acting_on_a_stale_row() {
    use crate::platform::settings_view::VoicePress;
    use kumochi_protocol::message::{PartState, VoiceView};

    let (mut shell, heard, panel) = with_panel(Instant::now());
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        },
    });
    let wired = shell.prefs.voice_section(shell.voice_host());
    let install = wired.hearing_you.setup.expect("install speech input");
    let remove = wired.talking_back.remove.expect("remove replies");
    sent(&heard);
    shell.voice_models = super::VoiceModels::NONE;
    for press in [
        VoicePress::Model(install),
        VoicePress::Model(remove),
        VoicePress::SpeakAnswers(true),
        VoicePress::UseVoice(false),
    ] {
        in_panel(
            &mut shell,
            panel,
            SettingsPress::Voice {
                generation: 1,
                press,
            },
        );
    }
    assert_eq!(sent(&heard), []);
    shell.voice_models.speech_input = true;
    in_panel(
        &mut shell,
        panel,
        SettingsPress::Voice {
            generation: 1,
            press: VoicePress::UseVoice(false),
        },
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetHoldToTalk(false))]
    );
}

/// The host installs the other voice and saves a language only where the brain offers that voice.
#[test]
fn the_other_voice_and_its_language_are_taken_only_where_offered() {
    use crate::platform::settings_view::VoicePress;
    use kumochi_protocol::message::{PartState, SpokenLanguage, VoiceView};
    use kumochi_protocol::voice::VoicePart;

    let (mut shell, heard, panel) = with_panel(Instant::now());
    shell.voice_models = super::VoiceModels::BOTH;
    let offer = |shell: &mut Shell, multilingual| {
        shell.apply(LinkEvent::Voice {
            generation: 1,
            view: VoiceView {
                speech_input: PartState::NotInstalled,
                spoken_replies: PartState::Ready,
                multilingual,
                gpu: None,
            },
        });
    };
    let press = |shell: &mut Shell, press| {
        let press = SettingsPress::Voice {
            generation: 1,
            press,
        };
        in_panel(shell, panel, press);
        sent(&heard)
    };
    offer(&mut shell, None);
    sent(&heard);
    let spanish = VoicePress::Language(SpokenLanguage::Spanish);
    assert_eq!(press(&mut shell, spanish), []);
    offer(&mut shell, Some(PartState::NotInstalled));
    let section = shell.prefs.voice_section(shell.voice_host());
    let install = section.languages.expect("offered").model.setup;
    let install = install.expect("install the voice");
    assert_eq!(
        press(&mut shell, VoicePress::Model(install)),
        [ControlToBrain::Settings(SettingsOp::InstallVoice(
            VoicePart::SpokenRepliesMultilingual
        ))]
    );
    assert_eq!(
        press(&mut shell, spanish),
        [ControlToBrain::Settings(SettingsOp::SetSpokenLanguage(
            SpokenLanguage::Spanish
        ))]
    );
    offer(&mut shell, None);
    assert_eq!(press(&mut shell, VoicePress::Model(install)), []);
}

#[test]
fn the_graphics_cards_voice_is_installed_only_where_offered() {
    use crate::platform::settings_view::VoicePress;
    use kumochi_protocol::message::{CardVoice, PartState, VoiceView};
    use kumochi_protocol::voice::VoicePart;

    let (mut shell, heard, panel) = with_panel(Instant::now());
    shell.voice_models = super::VoiceModels::BOTH;
    let offer = |shell: &mut Shell, gpu| {
        shell.apply(LinkEvent::Voice {
            generation: 1,
            view: VoiceView {
                speech_input: PartState::NotInstalled,
                spoken_replies: PartState::Ready,
                multilingual: None,
                gpu,
            },
        });
    };
    let absent = CardVoice {
        state: PartState::NotInstalled,
        setup: true,
        files: false,
    };
    offer(&mut shell, Some(absent));
    let section = shell.prefs.voice_section(shell.voice_host());
    let install = section.graphics_card.expect("offered").setup;
    let press = SettingsPress::Voice {
        generation: 1,
        press: VoicePress::Model(install.expect("install the voice")),
    };
    let part = VoicePart::SpokenRepliesGpu;
    let sends = [ControlToBrain::Settings(SettingsOp::InstallVoice(part))];
    for (gpu, sends) in [(None, &[][..]), (Some(absent), &sends)] {
        offer(&mut shell, gpu);
        sent(&heard);
        in_panel(&mut shell, panel, press.clone());
        assert_eq!(sent(&heard), sends);
    }
}

#[test]
fn voice_choices_from_an_older_settings_generation_are_not_sent() {
    use crate::platform::settings_view::VoicePress;

    let now = Instant::now();
    let (mut shell, heard) = super::capture_tests::connected(now);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    open(&mut shell, 2);
    let panel = activated_panel(&mut shell, now);
    sent(&heard);
    for generation in [1, 2] {
        in_panel(
            &mut shell,
            panel,
            SettingsPress::Voice {
                generation,
                press: VoicePress::UseVoice(false),
            },
        );
    }
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetHoldToTalk(false))]
    );
}

#[test]
fn welcome_voice_refuses_model_setup_and_removal_but_saves_choices() {
    use kumochi_protocol::message::{OnboardingStep, PartState, VoiceView};

    use crate::platform::settings_view::VoicePress;

    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    shell.voice_models = super::VoiceModels::BOTH;
    connect(&mut shell, 1);
    let mut event = fresh(1);
    let LinkEvent::Settings { view, .. } = &mut event else {
        unreachable!("fixture settings");
    };
    view.onboarding_from = OnboardingStep::Voice;
    shell.apply(event);
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        },
    });
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Voice));
    sent(&heard);
    let section = shell.prefs.voice_section(shell.voice_host());
    let install = section.hearing_you.setup.expect("speech input installs");
    let remove = section.talking_back.remove.expect("spoken replies remove");
    let window = shell.screen.window;
    for choice in [
        VoicePress::Model(install),
        VoicePress::Model(remove),
        VoicePress::UseVoice(false),
    ] {
        press(
            &mut shell,
            Press::WelcomeVoice {
                window,
                generation: 1,
                press: choice,
            },
        );
    }
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetHoldToTalk(false))]
    );
}

#[test]
fn leaving_welcome_voice_retires_its_microphone_check() {
    use kumochi_protocol::message::OnboardingStep;

    use super::voice_settings::{Observation, Work};
    use crate::platform::settings_view::VoicePress;

    let (link, _) = recording();
    let mut shell = Shell::new(link);
    shell.devices = super::voice_settings::Devices::with::<true, true>();
    connect(&mut shell, 1);
    let mut event = fresh(1);
    let LinkEvent::Settings { view, .. } = &mut event else {
        unreachable!("fixture settings");
    };
    view.onboarding_from = OnboardingStep::Voice;
    shell.apply(event);
    shell.erase_screen();
    let window = shell.screen.window;
    let voice = |shell: &mut Shell, choice| {
        press(
            shell,
            Press::WelcomeVoice {
                window,
                generation: 1,
                press: choice,
            },
        );
    };
    voice(&mut shell, VoicePress::RefreshMicrophone);
    let refresh = microphone_check_ticket(&mut shell);
    shell.microphone_observed(refresh, Observation::Blocked);
    let revision = shell.microphone_view().revision;
    voice(&mut shell, VoicePress::MicrophonePrivacy(revision));
    let privacy = microphone_check_ticket(&mut shell);

    welcome_input(&mut shell, 1, WelcomeInput::Continue);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Shortcut));
    welcome_input(&mut shell, 1, WelcomeInput::Back);
    assert_eq!(shell.screen.page, Page::Welcome(Welcome::Voice));
    shell.owed.clear();
    shell.microphone_observed(privacy, Observation::Blocked);
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Microphone(Work::Privacy(_)))))
    );
}

pub(super) fn microphone_check_ticket(shell: &mut Shell) -> u64 {
    use super::voice_settings::Work;
    shell
        .owed
        .drain(..)
        .find_map(|owed| match owed {
            Owed::Next(Next::Microphone(Work::Observe(ticket))) => Some(ticket),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_closed_settings_host_cannot_open_microphone_privacy() {
    use super::voice_settings::{Observation, Work};
    use crate::platform::settings_view::VoicePress;

    let (mut shell, _, panel) = with_panel(Instant::now());
    let choose = |shell: &mut Shell, press| {
        in_panel(
            shell,
            panel,
            SettingsPress::Voice {
                generation: 1,
                press,
            },
        );
        microphone_check_ticket(shell)
    };
    let initial = choose(&mut shell, VoicePress::RefreshMicrophone);
    shell.microphone_observed(initial, Observation::Blocked);
    let revision = shell.microphone_view().revision;
    let check = choose(&mut shell, VoicePress::MicrophonePrivacy(revision));
    leave_panel(&mut shell, panel);
    assert_ne!(activated_panel(&mut shell, Instant::now()), panel);
    shell.microphone_observed(check, Observation::Blocked);
    assert_eq!(
        shell.owed.iter().find_map(|owed| match owed {
            Owed::Next(Next::Microphone(Work::Privacy(ticket))) => Some(*ticket),
            _ => None,
        }),
        None
    );
    assert!(!shell.microphone_view().busy);
}

#[test]
fn a_replacement_settings_host_refreshes_after_an_old_observation() {
    use super::voice_settings::Observation;
    use crate::platform::settings_view::VoicePress;

    let (mut shell, _, first) = with_panel(Instant::now());
    let refresh = |shell: &mut Shell, panel| {
        in_panel(
            shell,
            panel,
            SettingsPress::Voice {
                generation: 1,
                press: VoicePress::RefreshMicrophone,
            },
        );
    };
    refresh(&mut shell, first);
    let old = microphone_check_ticket(&mut shell);
    leave_panel(&mut shell, first);
    let second = activated_panel(&mut shell, Instant::now());
    refresh(&mut shell, second);
    shell.microphone_observed(old, Observation::Blocked);
    shell.erase_screen();
    assert_eq!(shell.microphone_view().observed, Observation::Unknown);
    let current = microphone_check_ticket(&mut shell);
    assert_eq!(current, old + 1);
    shell.microphone_observed(current, Observation::Unavailable);
    shell.erase_screen();
    assert_eq!(shell.microphone_view().observed, Observation::Unavailable);
    assert!(!shell.microphone_view().busy);
}

#[test]
fn microphone_save_waits_for_a_fresh_endpoint_and_the_committed_reply() {
    use super::voice_settings::Observation;
    use crate::platform::settings_view::VoicePress;
    use kumochi_protocol::message::MicrophoneId;

    let (mut shell, heard, panel) = with_panel(Instant::now());
    sent(&heard);
    let id = MicrophoneId::new("endpoint-sentinel").unwrap();
    let found = || microphone_found(id.clone());
    let choose = |shell: &mut Shell, intent| {
        in_panel(
            shell,
            panel,
            SettingsPress::Voice {
                generation: 1,
                press: intent,
            },
        );
    };
    choose(&mut shell, VoicePress::RefreshMicrophone);
    let ticket = microphone_check_ticket(&mut shell);
    shell.native(
        NativeEvent::MicrophoneObserved(ticket, found()),
        Instant::now(),
    );
    let old = shell.microphone_view().revision;
    choose(
        &mut shell,
        VoicePress::Microphone {
            revision: old,
            item: Some(0),
        },
    );
    let recheck = microphone_check_ticket(&mut shell);
    shell.native(
        NativeEvent::MicrophoneObserved(recheck, Observation::Unavailable),
        Instant::now(),
    );
    assert_eq!(shell.microphone_view().observed, Observation::Unavailable);
    assert_eq!(sent(&heard), []);
    assert!(shell.microphone_view().failed);

    choose(&mut shell, VoicePress::RefreshMicrophone);
    let ticket = microphone_check_ticket(&mut shell);
    shell.native(
        NativeEvent::MicrophoneObserved(ticket, found()),
        Instant::now(),
    );
    choose(
        &mut shell,
        VoicePress::Microphone {
            revision: old,
            item: Some(0),
        },
    );
    assert!(!shell.microphone_view().busy);
    let revision = shell.microphone_view().revision;
    choose(
        &mut shell,
        VoicePress::Microphone {
            revision,
            item: Some(0),
        },
    );
    let recheck = microphone_check_ticket(&mut shell);
    shell.native(
        NativeEvent::MicrophoneObserved(recheck, found()),
        Instant::now(),
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetMicrophone(Some(
            id.clone()
        )))]
    );
    assert_eq!(shell.microphone_view().selected, None);
    assert!(shell.microphone_view().busy);
    let mut answer = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings {
        answer: reply,
        view,
        ..
    } = &mut answer
    else {
        unreachable!("the fixture sends settings")
    };
    *reply = true;
    view.microphone = Some(id.clone());
    shell.apply(answer);
    let view = shell.microphone_view();
    assert_eq!(view.selected, Some(id));
    assert!(!view.busy);
    let diagnostics = format!("{shell:?}");
    assert!(!diagnostics.contains("endpoint-sentinel"));
    assert!(!diagnostics.contains("friendly-sentinel"));
}

fn microphone_found(
    id: kumochi_protocol::message::MicrophoneId,
) -> super::voice_settings::Observation {
    super::voice_settings::Observation::Available {
        devices: vec![kumochi_shell_core::settings::MicrophoneDevice {
            id,
            name: "friendly-sentinel".into(),
        }]
        .into(),
        access: kumochi_shell_core::settings::MicrophoneAccess::Unverified,
    }
}

#[test]
fn the_frame_rate_choice_reaches_the_same_queue_and_waits_for_its_saved_answer() {
    let (mut shell, heard, panel) = with_panel(Instant::now());
    sent(&heard);
    shell.owed.clear();
    in_panel(
        &mut shell,
        panel,
        SettingsPress::Appearance {
            generation: 1,
            change: AppearanceChange::KumoRate(KumoRate::Uncapped),
        },
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetKumoRate(
            KumoRate::Uncapped
        ))]
    );
    assert!(shell.screen.appearance_saving.kumo_rate);
    assert!(
        !shell
            .owed
            .iter()
            .any(|event| matches!(event, Owed::Next(Next::Appearance(_))))
    );
    let LinkEvent::Settings {
        mut view,
        generation,
        ..
    } = settings_at(1, DockPosition::Center)
    else {
        panic!("settings fixture");
    };
    view.appearance.kumo_rate = KumoRate::Uncapped;
    shell.apply(LinkEvent::Settings {
        generation,
        view,
        answer: true,
    });
    shell.erase_screen();
    assert!(!shell.screen.appearance_saving.kumo_rate);
    assert_eq!(
        shell.owed.iter().find_map(|event| match event {
            Owed::Next(Next::Appearance(appearance)) => Some(appearance.kumo_rate),
            _ => None,
        }),
        Some(KumoRate::Uncapped),
    );
}

/// A refused microphone or frame rate reaches its row with the brain's own reason.
#[test]
fn a_refused_microphone_or_frame_rate_reaches_its_row_with_its_reason() {
    use kumochi_shell_core::settings::Save;

    let (mut shell, heard, _panel) = with_panel(Instant::now());
    sent(&heard);
    let id = kumochi_protocol::message::MicrophoneId::new("usb").unwrap();
    for save in [
        Save::Microphone(Some(id)),
        Save::Appearance(AppearanceChange::KumoRate(KumoRate::Uncapped)),
    ] {
        let session = shell.session.as_ref();
        let pair = session.map(|session| (&shell.link, session));
        assert_eq!(shell.prefs.apply_save(save, pair).result, Ok(true));
        shell.apply(LinkEvent::Error {
            generation: 1,
            error: ErrorKey::ConfigUnreadable.into(),
        });
        let mut kept = settings_at(1, DockPosition::Center);
        if let LinkEvent::Settings { answer, .. } = &mut kept {
            *answer = true;
        }
        shell.apply(kept);
    }
    shell.erase_screen();
    let microphone = shell.microphone_view().refused;
    let rate = shell.screen.general.rate_error.clone();
    assert_eq!(
        [microphone, rate].map(|error| error.as_ref().map(UserError::key)),
        [Some(ErrorKey::ConfigUnreadable); 2]
    );
}

/// The page's models checkbox goes with its Try again, so an erase that keeps the models over
/// settings that can't be read can remove them and finish.
#[test]
fn try_again_sends_the_page_s_models_choice() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(erased(
        1,
        None,
        EraseState::Incomplete {
            remaining: left(Category::Models),
        },
    ));
    shell.erase_screen();
    let offer = offer(&shell);
    press(
        &mut shell,
        Press::TryAgain {
            offer,
            models: Models::Remove,
        },
    );
    assert_eq!(sent(&heard), [erase(1, true)]);
}

/// A maintenance start holds the profile: one Try again per Incomplete, the link's own Retry
/// when it fails, and the profile opens only from an ordinary snapshot after the handover.
#[test]
fn maintenance_holds_the_profile_until_the_new_one_opens() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    connect(&mut shell, 1);
    shell.apply(erased(
        1,
        None,
        EraseState::Incomplete {
            remaining: left(Category::Connections),
        },
    ));
    shell.erase_screen();
    assert_eq!(shell.screen.page, Page::Maintenance);
    assert!(shell.inert());
    shell.apply(settings_at(1, DockPosition::Center));
    assert_eq!(
        shell.prefs.view_generation(),
        None,
        "a maintenance connection's settings place no dock"
    );
    let first = offer(&shell);
    press(&mut shell, kept_choice(first));
    press(&mut shell, kept_choice(first));
    assert_eq!(
        sent(&heard),
        [erase(1, false)],
        "one Try again per Incomplete"
    );
    assert_eq!(
        shell.screen.status,
        EraseStatus::Maintenance(Maintenance::Retrying)
    );

    shell.owed.clear();
    assert!(
        shell.apply(LinkEvent::State(LinkState::Failed)).is_none(),
        "no quit"
    );
    assert!(
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::Waiting)))
    );
    shell.erase_screen();
    let retry = shell
        .screen
        .retry
        .expect("the page offers the link's Retry");
    assert_eq!(
        shell.screen.status,
        EraseStatus::Maintenance(Maintenance::Starting)
    );
    shell.owed.clear();
    pick(&mut shell, Pick::Retry(retry));
    assert!(
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::Retry(_))))
    );

    connect(&mut shell, 2);
    shell.apply(erased(
        2,
        None,
        EraseState::Complete {
            remote_confirmed: false,
            others: 3,
        },
    ));
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.erase_screen();
    assert_eq!(
        shell.screen.status,
        EraseStatus::Maintenance(Maintenance::Opening)
    );
    assert_eq!(shell.screen.page, Page::Maintenance);
    open(&mut shell, 3);
    press(&mut shell, kept_choice(first));
    assert_eq!(sent(&heard), [], "a stale Try again erases nothing");
    assert_eq!(
        shell.screen.page,
        Page::Hidden,
        "the ordinary profile opened"
    );
    assert_eq!(shell.screen.status, EraseStatus::Available);
}

thread_local! {
    static ESCAPES: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// The app window's real content for Welcome's `step`, mounted as the shell mounts it, with the
/// window's id; every Esc it tells the shell lands in `ESCAPES`, and Finish later moves the page to
/// the Greeting step, as a brain-driven step change would.
fn mounted_welcome(step: Welcome) -> (Core<ApproxTextEngine>, Vec<MountItem>, u64) {
    use nsh_core::element::view;

    thread_local! {
        static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
    }

    struct AppPage;

    impl Component for AppPage {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let screen = SCREEN.take().expect("the pump's screen");
            let window = screen.window;
            let settings = Settings::new(|_| view().into_element());
            settings.screen.set(screen);
            crate::platform::erase::content(
                window,
                settings,
                move |press| match press {
                    Press::WelcomeEscape { window } => {
                        ESCAPES.with_borrow_mut(|escapes| escapes.push(window));
                    }
                    Press::FinishLater { .. } => {
                        let mut next = settings.screen.get_untracked();
                        next.page = Page::Welcome(Welcome::Greeting);
                        settings.screen.set(next);
                    }
                    _ => {}
                },
                |_, _, _, _| {},
                |_| {},
            )
        }
    }

    let mut shell = Shell::new(LinkHandle::detached());
    shell.show(Page::Welcome(step));
    shell.erase_screen();
    let window = shell.screen.window;
    SCREEN.set(Some(shell.screen));
    ESCAPES.take();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(620.0)));
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.mount_root(&Root::new::<AppPage>(|| ()));
    let items = core.commit().expect("the app page mounted").items;
    (core, items, window)
}

/// An Esc the way the engine hands one to the app: to every enabled view on the path from `from`
/// up to its window's root, `from` being the focused view or, with nothing focused, the root.
fn escape_along(core: &mut Core<ApproxTextEngine>, from: NodeId, edit: impl Fn(&mut KeyEvent)) {
    let mut path = Vec::new();
    core.key_path(from, &mut path);
    for node in path {
        let mut key = KeyEvent::default();
        key.key = "Escape".into();
        edit(&mut key);
        core.component_event(node, EventKind::KeyDown, &EventPayload::Key(key));
    }
}

#[test]
fn welcome_escape_reaches_the_app_window_with_nothing_focused() {
    let (mut core, items, window) = mounted_welcome(Welcome::Shortcut);
    let finish_later = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if &*text.text == "Finish later" => Some(*id),
            _ => None,
        })
        .expect("Finish later is mounted");

    escape_along(&mut core, ROOT_ID, |_| {});
    assert_eq!(
        ESCAPES.take(),
        [window],
        "an Esc with nothing focused closes Welcome once"
    );

    escape_along(&mut core, finish_later, |_| {});
    assert_eq!(
        ESCAPES.take(),
        [window],
        "an Esc from a focused control closes it once, not twice"
    );

    escape_along(&mut core, finish_later, |key| key.modifiers.shift = true);
    escape_along(&mut core, finish_later, |key| key.default_prevented = true);
    escape_along(&mut core, finish_later, |key| key.repeat = true);
    escape_along(&mut core, ROOT_ID, |key| key.default_prevented = true);
    assert_eq!(
        ESCAPES.take(),
        Vec::<u64>::new(),
        "Shift+Esc, a consumed Esc and a held key are not Welcome's"
    );
}

/// Sol's same-host case: Allow pressed in Settings' Shortcut section, then the panel switches to
/// another section before the check read lands. The section's end reaches the pump through the
/// same host, which is still shown, and the attempt ends before it asks. Mutation: admit the check
/// read by host and view alone.
#[test]
fn a_settings_section_switched_away_before_its_check_read_asks_nothing() {
    use kumochi_shell_core::grants::{Access, Effect, End, Grant, Grants, How, Offer, Seen};

    use crate::platform::GrantReport;
    use crate::platform::shell::{GrantPress, Visit};

    let (mut shell, _heard, panel) = with_panel(Instant::now());
    shell.grants = Grants::new(&[Grant::Keys]);
    shell.owed.clear();
    let grant = |shell: &mut Shell| -> Vec<Effect> {
        shell
            .owed
            .drain(..)
            .filter_map(|owed| match owed {
                Owed::Next(Next::Grant(effect)) => Some(effect),
                _ => None,
            })
            .collect()
    };
    let revision = shell.grants.row(Grant::Keys).expect("the row").revision;
    in_panel(
        &mut shell,
        panel,
        SettingsPress::Grant {
            generation: 1,
            press: GrantPress::Ask {
                grant: Grant::Keys,
                revision,
                how: How::Main,
                visit: Visit::new(3).claim(),
            },
        },
    );
    let [Effect::Read(Grant::Keys, read)] = grant(&mut shell)[..] else {
        panic!("the press from the shown panel reads");
    };
    let attempt = shell.grants.open().expect("an open attempt");
    in_panel(
        &mut shell,
        panel,
        SettingsPress::Grant {
            generation: 1,
            press: GrantPress::Left(3),
        },
    );
    let off = Seen {
        access: Access::Off,
        offer: Offer::Prompt,
    };
    shell.native(
        NativeEvent::Grant(GrantReport::Read(Grant::Keys, read, Some(off))),
        Instant::now(),
    );
    assert_eq!(grant(&mut shell), [Effect::Release(attempt, End::Invalid)]);
}

/// An erase owed or begun holds the profile, so the window the last run left open stays unread
/// and the window's close keeps nothing: the shell's storage would load the map the erase
/// sweeps and write it back, and an answer already asked for opens nothing. Mutations: read the
/// record on a maintenance connection; keep the window while an erase holds the profile; reopen
/// it while an erase holds the profile.
#[test]
fn an_erase_leaves_the_kept_window_alone() {
    use kumochi_shell_core::presence::wanted::{Tab, WindowReport};

    let storage = |shell: &mut Shell| {
        shell
            .owed
            .drain(..)
            .filter(|owed| matches!(owed, Owed::Next(Next::ReadKeptWindow | Next::KeepWindow(_))))
            .count()
    };
    let now = Instant::now();
    let mut owed = Shell::new(LinkHandle::detached());
    connect(&mut owed, 1);
    owed.apply(erased(1, None, EraseState::Erasing));
    owed.apply(settings_at(1, DockPosition::Center));
    owed.native(NativeEvent::Due, now);
    assert!(owed.inert());
    assert_eq!(storage(&mut owed), 0, "an erase owed from the last run");

    let (mut shell, _) = placed_with_a_profile(now);
    shell.native(NativeEvent::Picked(Pick::Window(Tab::Chat)), now);
    let window = shell.popout().expect("asked").generation;
    shell.window_event(super::WindowEvent::Report(window, WindowReport::Shown), now);
    shell.owed.clear();
    shell.apply(erased(1, None, EraseState::Erasing));
    shell.erase_screen();
    assert!(shell.inert());
    shell.window_event(super::WindowEvent::Close(window), now);
    shell.window_event(
        super::WindowEvent::Report(window, WindowReport::Closed),
        now,
    );
    assert_eq!(storage(&mut shell), 0, "an erase begun");

    let (mut asked, _) = placed_with_a_profile(now);
    asked.apply(erased(1, None, EraseState::Erasing));
    asked.erase_screen();
    asked.native(NativeEvent::ReopenWindow, now);
    assert_eq!(asked.popout(), None, "an answer under an erase");
}
