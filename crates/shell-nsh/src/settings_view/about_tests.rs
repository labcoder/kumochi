//! About's Kumo in the Settings content, on a clock that moves a display frame at a time.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::constants::{DISPLAY_NAME, SUPPORT_ADDRESS};
use kumochi_shell_core::presence::geometry::peek::KUMO_UNITS;
use kumochi_shell_core::presence::navigation::Section;
use nsh_core::clipboard::{ClipboardBackend, MemoryClipboard};
use nsh_core::desktop::{WindowPlacement, WindowState};
use nsh_core::element::{Component, Environment, IntoElement, NoEvent, Root, Scope, signal, spawn};
use nsh_core::geometry::{point, px, size};
use nsh_core::platform::{Lifecycle, Os};
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    ApproxTextEngine, Bounds, Command, Core, EventKind, EventPayload, MountItem, NodeId, Points,
    PressEvent, Size,
};

use crate::platform::erase::Screen;
use crate::ui::theme;

use super::{Document, PreferencePress, PrivacyPress, Settings, about, content, section_refs};

const FRAME: Duration = Duration::from_nanos(16_666_667);

/// What the page is told after it mounts.
#[derive(Clone, Copy)]
enum Change {
    Shown(bool),
    /// Something else on the screen changed.
    Screen,
}

thread_local! {
    static CHANGES: Cell<Option<async_channel::Receiver<Change>>> = const { Cell::new(None) };
}

struct About;

/// The label of the line that opens the licenses.
const LICENSES: &str = "Licenses and notices";

impl Component for About {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let settings = Settings::new(crate::platform::shortcut_section);
        settings.screen.update(|s: &mut Screen| {
            s.about.shipped = [true; Document::ALL.len()];
        });
        let shown = signal(true);
        let changes = CHANGES.take().expect("the test's changes");
        spawn(async move {
            while let Ok(change) = changes.recv().await {
                match change {
                    Change::Shown(is) => shown.set(is),
                    Change::Screen => settings.screen.update(|s: &mut Screen| s.window += 1),
                }
            }
        });
        content(
            settings,
            || Section::About,
            signal(None),
            (px(160.0), section_refs()),
            |_| {},
            |_, _| {},
            |_, _| {},
            (move || shown.get(), |_| {}),
        )
    }
}

struct Page {
    core: Core<ApproxTextEngine>,
    changes: async_channel::Sender<Change>,
    clock: Clock,
    _time: ClockGuard,
    at: Instant,
}

/// The system as a page in a window that is `visible`, or `minimized`, reads it.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "as the platform reports them"
)]
fn system(visible: bool, minimized: bool, reduce_motion: bool) -> Environment {
    let window = size(px(520.0), px(600.0));
    let mut state = WindowState::new(
        Bounds::new(point(px(0.0), px(0.0)), window),
        WindowPlacement::default(),
    );
    (state.visible, state.minimized) = (visible, minimized);
    Environment {
        os: Os::Windows,
        window,
        window_state: Some(state),
        reduce_motion,
        ..Environment::default()
    }
}

impl Page {
    fn open(environment: &Environment) -> (Self, Vec<MountItem>) {
        Self::mount(environment, &Root::of::<About>())
    }

    fn mount(environment: &Environment, root: &Root) -> (Self, Vec<MountItem>) {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        let (changes, told) = async_channel::unbounded();
        CHANGES.set(Some(told));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(520.0), Points(600.0)));
        core.set_tokens(theme::tokens().expect("the theme reads"));
        core.set_environment(*environment);
        core.mount_root(root);
        let mut page = Self {
            core,
            changes,
            at: clock.now(),
            clock,
            _time: time,
        };
        let items = page.settle();
        (page, items)
    }

    /// What is due commits, with the renderer's first frame for each new shader.
    fn settle(&mut self) -> Vec<MountItem> {
        let mut all = Vec::new();
        loop {
            self.core.run_component_tasks();
            let items = self.core.commit().map_or_default(|batch| batch.items);
            if items.is_empty() {
                return all;
            }
            for item in &items {
                if let MountItem::Shader {
                    id,
                    layer: Some(layer),
                } = item
                    && let Some(payload) = self.core.shader_first_frame(*id, layer.source_revision)
                {
                    self.core.component_event(*id, EventKind::Ready, &payload);
                }
            }
            all.extend(items);
        }
    }

    fn tell(&mut self, change: Change) -> Vec<MountItem> {
        self.changes.try_send(change).expect("the page listens");
        self.settle()
    }

    fn press(&mut self, id: NodeId) -> Vec<MountItem> {
        let press = EventPayload::Press(PressEvent::default());
        assert!(self.core.component_event(id, EventKind::Press, &press));
        self.settle()
    }

    fn assert_polite(&self, mounted: &[MountItem], changed: &[MountItem], failure: &str) {
        let id = changed
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == failure => Some(*id),
                _ => None,
            })
            .expect(failure);
        let mut path = Vec::new();
        self.core.key_path(id, &mut path);
        assert!(
            mounted.iter().chain(changed).any(|item| matches!(item,
                MountItem::ViewProps { id, props } if path.contains(id)
                    && props.accessibility.live_region == nsh_core::LiveRegion::Polite
            )),
            "{failure}"
        );
    }

    /// Whether each display frame over `time` was asked for, and how far off the floor the Kumo it
    /// drew is, if it drew one unlike the last.
    fn watch(&mut self, time: Duration) -> Vec<(bool, Option<f32>)> {
        let end = self.at + time;
        let mut frames = Vec::new();
        while self.at < end {
            self.at += FRAME;
            self.clock.advance_to(self.at);
            let asked = self.core.wants_frame();
            if asked {
                self.core.run_frame(self.at);
            }
            frames.push((asked, lift(&self.settle())));
        }
        frames
    }

    /// Whether About asks for neither a frame nor a timer.
    fn sleeps(&self) -> bool {
        !self.core.wants_frame() && self.core.next_task_timer().is_none()
    }
}

struct Reporting;

impl Component for Reporting {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let screen = signal(Screen::default());
        let shown = signal(true);
        let changes = CHANGES.take().expect("the test's changes");
        spawn(async move {
            while let Ok(Change::Shown(is)) = changes.recv().await {
                shown.set(is);
            }
        });
        about::content(
            screen,
            Some(nsh_core::element::element_ref()),
            move || shown.get(),
            nsh_core::element::view(),
            move |press| {
                assert!(matches!(
                    press,
                    PreferencePress::Privacy(PrivacyPress::OpenFolder)
                ));
                screen.update(|s| Arc::make_mut(&mut s.privacy).folder_failed = true);
            },
        )
    }
}

thread_local! {
    static UPDATES: Cell<Option<async_channel::Receiver<kumochi_protocol::message::UpdateView>>> =
        const { Cell::new(None) };
    static UPDATE_PRESSES: std::cell::RefCell<Vec<super::GeneralPress>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// About alone, shown each update view the test sends, with its update presses kept.
struct Updating;

impl Component for Updating {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let screen = signal(Screen::default());
        let updates = UPDATES.take().expect("the test's updates");
        spawn(async move {
            while let Ok(view) = updates.recv().await {
                screen.update(|screen| screen.update = Some(view.into()));
            }
        });
        about::content(
            screen,
            None,
            || true,
            nsh_core::element::view(),
            |press| {
                if let PreferencePress::General(press) = press {
                    UPDATE_PRESSES.with_borrow_mut(|presses| presses.push(press));
                }
            },
        )
    }
}

/// The button that reads `words`.
fn button(page: &Page, items: &[MountItem], words: &str) -> NodeId {
    let text = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == words => Some(*id),
            _ => None,
        })
        .expect(words);
    let mut path = Vec::new();
    page.core.key_path(text, &mut path);
    path.into_iter()
        .rev()
        .find(|id| page.core.listens(*id, EventKind::Press))
        .expect("a button")
}

/// About says nothing of updates in a copy that doesn't update itself. In one that does, the
/// switch on offers a check and no link, a pressed check that failed says so and offers to try
/// again, and the switch off offers the link and no check: the approved sentence allows only a
/// check the person can switch off.
#[test]
fn about_shows_updates_only_where_the_copy_updates_itself() {
    use kumochi_protocol::message::{UpdateCheck, UpdateView};

    use super::GeneralPress;

    let (views, updates) = async_channel::unbounded();
    UPDATES.set(Some(updates));
    let (mut page, items) = Page::mount(&LIVE(), &Root::of::<Updating>());
    let switch = "Update automatically";
    let texts = [
        switch,
        "Check for updates",
        "Try again",
        "Get the latest version ↗",
    ];
    for text in texts {
        assert!(!shows(&items, text), "{text}");
    }
    let told = |page: &mut Page, automatic, check| {
        let view = UpdateView {
            automatic,
            checked: None,
            newer: None,
            check,
            download: kumochi_protocol::message::UpdateDownload::None,
            page: "https://example.test/get".to_owned(),
            tried: 0,
        };
        views.try_send(view).expect("the page listens");
        page.settle()
    };

    let on = told(&mut page, true, UpdateCheck::Idle);
    let help = format!(
        "{DISPLAY_NAME} checks once a day for a newer version and downloads it. Nothing about you is sent."
    );
    for (text, shown) in [
        (switch, true),
        (help.as_str(), true),
        (texts[1], true),
        (texts[3], false),
    ] {
        assert_eq!(shows(&on, text), shown, "{text}");
    }
    page.press(button(&page, &on, "Check for updates"));
    let failed = told(&mut page, true, UpdateCheck::Failed);
    for text in [
        "Couldn't check for updates",
        "You're offline, or the update check got no answer.",
        "Try again",
    ] {
        assert!(shows(&failed, text), "{text}");
    }
    page.assert_polite(&on, &failed, "Couldn't check for updates");
    page.press(button(&page, &failed, "Try again"));
    page.press(named(&on, switch).expect("the switch"));

    let off = told(&mut page, false, UpdateCheck::Idle);
    let said = format!("Updates are off. {DISPLAY_NAME} doesn't check or download.");
    assert!(shows(&off, &said) && shows(&off, "Get the latest version ↗"));
    let mut opens = Vec::new();
    page.press(button(&page, &off, "Get the latest version ↗"));
    page.core.take_url_opens(&mut opens);
    assert_eq!(
        opens
            .iter()
            .map(|(_, url)| url.as_str())
            .collect::<Vec<_>>(),
        ["https://example.test/get"]
    );
    page.press(named(&on, switch).expect("the switch"));
    assert_eq!(
        UPDATE_PRESSES.take(),
        [
            GeneralPress::CheckForUpdates,
            GeneralPress::CheckForUpdates,
            GeneralPress::AutoUpdate(false),
            GeneralPress::AutoUpdate(true),
        ]
    );
}

/// A newer version that is here offers Restart to update in Check for updates' place, with the
/// switch on or off, until its installer was started as often as it may be. Without `installs`
/// a version that waits for the next one would still offer a restart that installs nothing.
#[test]
fn about_offers_restart_to_update_while_a_newer_version_can_be_installed() {
    use kumochi_protocol::message::{UpdateCheck, UpdateDownload, UpdateView};

    let (views, updates) = async_channel::unbounded();
    UPDATES.set(Some(updates));
    let (mut page, _) = Page::mount(&LIVE(), &Root::of::<Updating>());
    let (restart, check) = ("Restart to update", "Check for updates");
    let mut told = |automatic, download, tried| {
        let view = UpdateView {
            automatic,
            checked: None,
            newer: Some("9.0.0".to_owned()),
            check: UpdateCheck::Idle,
            download,
            page: String::new(),
            tried,
        };
        views.try_send(view).expect("the page listens");
        // What this view mounted.
        let items = page.settle();
        if shows(&items, restart) {
            page.press(button(&page, &items, restart));
        }
        (shows(&items, restart), shows(&items, check))
    };
    let ready = UpdateDownload::Ready;
    assert_eq!(told(true, UpdateDownload::Fetching(9), 0), (false, true));
    assert_eq!(told(true, ready, 0), (true, false));
    assert_eq!(told(true, ready, 2), (false, true), "it waits");
    assert_eq!(told(false, ready, 1), (true, false), "the switch is off");
    assert_eq!(
        UPDATE_PRESSES.take(),
        [
            super::GeneralPress::RestartToUpdate,
            super::GeneralPress::RestartToUpdate
        ]
    );
}

fn shows(items: &[MountItem], words: &str) -> bool {
    items
        .iter()
        .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == words))
}

#[test]
fn about_offers_every_part_of_reporting() {
    let (_, items) = Page::open(&LIVE());
    for text in [
        "Report a problem",
        SUPPORT_ADDRESS,
        "Copy address",
        "Copy details",
        "Open folder",
    ] {
        assert!(shows(&items, text), "{text}");
    }
}

#[test]
fn the_draft_has_no_attachment_and_both_copies_work_even_if_mail_opens() {
    let (mut page, items) = Page::mount(&LIVE(), &Root::of::<Reporting>());
    page.core
        .set_input_modality(nsh_core::platform::InputModality::Keyboard);
    let [report, address, details, folder] = [
        "Report a problem",
        "Copy address",
        "Copy details",
        "Open folder",
    ]
    .map(|label| {
        let id = named(&items, label).expect(label);
        assert!(
            items.iter().any(
                |item| matches!(item, MountItem::ViewProps { id: node, props }
                if *node == id && props.focus_stop(page.core.listens(id, EventKind::Press)))
            ),
            "{label}"
        );
        id
    });
    let help = format!(
        "Opens an email draft with your {DISPLAY_NAME} version and system details. You choose whether to send it."
    );
    assert!(items.iter().any(|item| matches!(item,
        MountItem::ViewProps { id, props } if *id == report
            && props.accessibility.description.as_deref() == Some(help.as_str())
    )));
    let clipboard = Arc::new(MemoryClipboard::new(None));
    page.core
        .set_clipboard(Some(Arc::<MemoryClipboard>::clone(&clipboard)));
    let mut opens = Vec::new();
    page.core.take_url_opens(&mut opens);
    assert_eq!(opens.len(), 0);
    let failure = "Couldn't open your mail app. Copy the address and details instead.";
    for opened in [false, true] {
        page.press(report);
        page.core.take_url_opens(&mut opens);
        assert_eq!(opens.len(), 1);
        let (request, url) = opens.pop().unwrap();
        page.core.answer_open_url(request, opened);
        let changed = page.settle();
        assert_eq!(shows(&changed, failure), !opened);
        if !opened {
            page.assert_polite(&items, &changed, failure);
        }
        for button in [address, details] {
            let mut changed = page.press(button);
            changed.extend(page.settle());
            assert_eq!(named(&changed, "Copied"), Some(button));
            if button == address {
                assert_eq!(clipboard.text().as_deref(), Some(SUPPORT_ADDRESS));
            }
        }
        let body = clipboard.text().unwrap();
        let system = match std::env::consts::OS {
            "macos" => "macOS",
            "windows" => "Windows",
            other => other,
        };
        let version = body
            .lines()
            .last()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap();
        assert!(version == "unknown" || version.bytes().all(|b| b.is_ascii_digit() || b == b'.'));
        let arch = std::env::consts::ARCH;
        assert_eq!(
            body,
            format!(
                "What happened?\r\n\r\nWhat did you expect?\r\n\r\n{DISPLAY_NAME} {BUILD_ID}\r\n{system} {version} ({arch})"
            )
        );
        let build = BUILD_ID.replace('+', "%2B");
        assert_eq!(
            url,
            format!(
                "mailto:{SUPPORT_ADDRESS}?subject={DISPLAY_NAME}%20problem%20report&body=What%20happened%3F%0D%0A%0D%0AWhat%20did%20you%20expect%3F%0D%0A%0D%0A{DISPLAY_NAME}%20{build}%0D%0A{system}%20{version}%20%28{arch}%29"
            )
        );
        page.watch(Duration::from_secs(3));
    }
    let changed = page.press(folder);
    page.assert_polite(&items, &changed, "Couldn't open the folder. Try again.");
    page.core.take_url_opens(&mut opens);
    assert_eq!(opens.len(), 0);
}

#[test]
fn the_report_actions_wrap_in_a_narrow_column_at_large_text() {
    use kumochi_shell_core::strings::Text;

    let (mut page, mut items) = Page::mount(&LIVE(), &Root::of::<Reporting>());
    let width = px(220.0);
    page.core.set_viewport(size(width, px(1800.0)));
    page.core.set_font_scale(2.25);
    items.extend(page.settle());
    let mut bottom = px(0.0);
    for name in [
        Text::ReportProblem,
        Text::ReportCopyAddress,
        Text::ReportCopyDetails,
        Text::PrivacyOpenFolder,
    ]
    .map(|name| crate::words::catalog().get(name))
    {
        let node = page.core.measure(named(&items, &name).unwrap()).unwrap();
        let at = Bounds::new(node.page, node.frame.size);
        assert!(
            at.left() >= px(0.0) && at.right() <= width,
            "{name}: {at:?}"
        );
        assert!(at.top() >= bottom, "{name}: {at:?}");
        bottom = at.bottom();
    }
}

#[test]
fn the_report_actions_wrap_in_a_narrow_column_at_large_text_in_spanish() {
    crate::words::in_spanish(the_report_actions_wrap_in_a_narrow_column_at_large_text);
}

#[test]
fn copy_failure_is_local_to_the_pressed_button_and_clears_on_leaving() {
    let environment = Environment {
        clipboard_write_result: true,
        ..LIVE()
    };
    let (mut page, items) = Page::mount(&environment, &Root::of::<Reporting>());
    let button = named(&items, "Copy details").unwrap();
    page.press(button);
    assert!(page.core.component_event(
        nsh_core::ROOT_ID,
        EventKind::ClipboardWrite,
        &EventPayload::None
    ));
    assert_eq!(named(&page.settle(), "Couldn't copy"), Some(button));
    page.tell(Change::Shown(false));
    let returned = page.tell(Change::Shown(true));
    assert!(named(&returned, "Copy details").is_some());
    assert!(!shows(&returned, "Couldn't copy"));
}

/// How often `items` give a shader something to draw.
fn drawn(items: &[MountItem]) -> usize {
    let draws = |item: &&MountItem| matches!(item, MountItem::Shader { layer: Some(_), .. });
    items.iter().filter(draws).count()
}

/// How far off the floor the Kumo last drawn in `items` is, in body units.
fn lift(items: &[MountItem]) -> Option<f32> {
    items.iter().rev().find_map(|item| match item {
        MountItem::Shader {
            layer: Some(layer), ..
        } => Some(f32::from_bits(layer.uniforms[2])),
        _ => None,
    })
}

const LIVE: fn() -> Environment = || system(true, false, false);

/// About's Kumo is the shaded one, larger than on the peek, who rests between happy moves and
/// keeps making them.
#[test]
fn about_s_kumo_keeps_making_happy_moves() {
    let (mut page, items) = Page::open(&LIVE());
    let (kumo, [x, floor, unit]) = items
        .iter()
        .find_map(|item| match item {
            MountItem::Shader {
                id,
                layer: Some(layer),
            } => {
                let word = |at: usize| f32::from_bits(layer.uniforms[at]);
                Some((*id, [32, 33, 34].map(word)))
            }
            _ => None,
        })
        .expect("About draws the shaded Kumo");
    assert!(unit > 64.0 / KUMO_UNITS, "larger than on the peek");
    let frame = page.core.measure(kumo).expect("laid out").frame;
    let below = frame.size.height.0 - floor;
    // A hop and the rain reach 1.38 units to a side, 1.79 up and 0.78 down.
    let room = [x, frame.size.width.0 - x, floor, below].map(|side| side / unit);
    for (room, reach) in room.into_iter().zip([1.38, 1.38, 1.79, 0.78]) {
        assert!(room > reach - 0.001, "he has {room} of {reach}");
    }
    let frames = page.watch(Duration::from_secs(30));
    // The third round's first hops are under way at 27 seconds: two, one, two, one, two.
    let lifts: Vec<_> = frames.iter().filter_map(|(_, lift)| *lift).collect();
    let tops = lifts.windows(3).filter(|w| w[0] < w[1] && w[1] >= w[2]);
    // At rest he hangs 0.05 off the floor.
    let hops: Vec<_> = tops.map(|w| w[1]).filter(|top| *top > 0.07).collect();
    assert_eq!(hops.len(), 8, "{hops:?}");
    let rests = frames.iter().filter(|(asked, _)| !asked).count();
    assert!(rests * 3 > frames.len(), "he rests between moves: {rests}");
    assert_eq!(page.core.measure(kumo).expect("mounted").frame, frame);
}

/// Something else on the screen changing leaves Kumo mounted, mid-move or not.
#[test]
fn a_screen_update_leaves_about_s_kumo_mounted() {
    let (mut page, items) = Page::open(&LIVE());
    assert_eq!(drawn(&items), 1);
    assert_eq!(drawn(&page.tell(Change::Screen)), 0);
}

/// Under reduced motion he smiles and holds still: no frame, and no timer to wake for.
#[test]
fn about_s_kumo_is_still_under_reduced_motion() {
    let (mut page, items) = Page::open(&system(true, false, true));
    assert_eq!(drawn(&items), 1, "he is drawn once");
    page.watch(Duration::from_secs(1));
    assert!(page.sleeps());
    let frames = page.watch(Duration::from_secs(20));
    assert!(frames.iter().all(|frame| *frame == (false, None)));
}

/// Another app in front leaves him mounted and moving.
#[test]
fn about_s_kumo_keeps_moving_beside_the_app_in_use() {
    let (mut page, _) = Page::open(&LIVE());
    page.core.set_environment(Environment {
        lifecycle: Lifecycle::Inactive,
        ..LIVE()
    });
    assert_eq!(drawn(&page.settle()), 0);
    let frames = page.watch(Duration::from_secs(10));
    assert!(frames.iter().any(|(asked, _)| *asked));
}

/// Without a shader he is the plain face, with no timer left to wake for.
#[test]
fn about_s_kumo_waits_for_nothing_without_a_shader() {
    let (mut page, _) = Page::open(&LIVE());
    page.core.set_environment(Environment {
        shaders: false,
        ..LIVE()
    });
    page.settle();
    page.watch(Duration::from_secs(1));
    assert!(page.sleeps());
}

/// While About isn't shown, its window is hidden or minimized, or the display is off, there are no
/// frames and no timers, mid-move too; he is back when it shows again.
#[test]
fn about_s_kumo_takes_no_frames_out_of_sight() {
    type Set = fn(&mut Page, bool) -> Vec<MountItem>;
    let cases: [(&str, Set); 4] = [
        ("another tab", |page, shown| page.tell(Change::Shown(shown))),
        ("a hidden window", |page, shown| {
            page.core.set_environment(system(shown, false, false));
            page.settle()
        }),
        ("a minimized window", |page, shown| {
            page.core.set_environment(system(true, !shown, false));
            page.settle()
        }),
        // Windows still calls the window visible then.
        ("a display that is off", |page, shown| {
            page.core.set_environment(Environment {
                lifecycle: if shown {
                    Lifecycle::Active
                } else {
                    Lifecycle::Background
                },
                ..LIVE()
            });
            page.settle()
        }),
    ];
    for (name, set) in cases {
        let (mut page, _) = Page::open(&LIVE());
        let start = page.at;
        while !page.core.wants_frame() && page.at < start + Duration::from_secs(20) {
            page.watch(FRAME);
        }
        set(&mut page, false);
        assert!(page.sleeps(), "{name}");
        let frames = page.watch(Duration::from_secs(20));
        assert!(frames.iter().all(|f| *f == (false, None)), "{name}");
        assert_eq!(drawn(&set(&mut page, true)), 1, "{name} shows him again");
        let frames = page.watch(Duration::from_secs(10));
        assert!(frames.iter().any(|(asked, _)| *asked), "{name} moves again");
    }
}

/// The control screen readers hear as `name`, as last drawn in `items`.
fn named(items: &[MountItem], name: &str) -> Option<NodeId> {
    items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(name) =>
        {
            Some(*id)
        }
        // A label that changes later arrives on its own.
        MountItem::AccessibilityLabel { id, label } if label.as_deref() == Some(name) => Some(*id),
        _ => None,
    })
}

/// About shows the build id both halves share, and its button copies all of it.
#[test]
fn the_build_is_shown_and_copied_whole() {
    let (mut page, items) = Page::open(&LIVE());
    let clipboard = Arc::new(MemoryClipboard::new(None));
    page.core
        .set_clipboard(Some(Arc::<MemoryClipboard>::clone(&clipboard)));
    assert!(
        items.iter().any(|item| matches!(
            item,
            MountItem::Text { text, .. } if text.text.replace('\u{200B}', "") == BUILD_ID
        )),
        "shown"
    );
    assert!(named(&items, BUILD_ID).is_some(), "read without its breaks");
    let button = named(&items, "Copy version and build").expect("named for screen readers");
    let mut items = page.press(button);
    // The clipboard answers after the press's own commit.
    items.extend(page.settle());
    assert_eq!(clipboard.text().as_deref(), Some(BUILD_ID));
    assert_eq!(named(&items, "Copied"), Some(button), "and says so");
}

/// The line that opens the licenses, as last drawn in `items`, and whether it says they're open.
fn licenses(items: &[MountItem]) -> Option<(NodeId, bool)> {
    items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(LICENSES) =>
        {
            Some((*id, props.accessibility.state.expanded == Some(true)))
        }
        _ => None,
    })
}

/// Licenses left open are closed on the next visit to Settings, and opening them leaves Kumo as he
/// was.
#[test]
fn the_licenses_are_closed_on_each_visit() {
    let (mut page, items) = Page::open(&LIVE());
    let (line, open) = licenses(&items).expect("the line shows");
    assert!(!open);
    let items = page.press(line);
    assert_eq!(licenses(&items), Some((line, true)));
    assert_eq!(drawn(&items), 0);

    page.tell(Change::Shown(false));
    let (_, open) = licenses(&page.tell(Change::Shown(true))).expect("the line is back");
    assert!(!open);
}

/// Opened licenses that would be below what shows of the page scroll into view. Where they fit,
/// and as they close, the page stays where it is.
#[test]
fn opening_the_licenses_scrolls_only_where_they_do_not_fit() {
    for (scale, height, scrolls) in [(1.0, 1800.0, false), (2.25, 600.0, true)] {
        let (mut page, mut items) = Page::open(&LIVE());
        page.core.set_viewport(size(px(520.0), px(height)));
        page.core.set_font_scale(scale);
        items.extend(page.settle());
        let (line, _) = licenses(&items).expect("the line shows");
        for moves in [scrolls, false] {
            let moved = page.press(line).iter().any(|item| {
                matches!(
                    item,
                    MountItem::Command {
                        command: Command::ScrollTo { .. },
                        ..
                    }
                )
            });
            assert_eq!(moved, moves, "{scale}×");
        }
    }
}
