//! Settings in the dock and the window at larger text: nothing is cut and nothing overlaps.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use kumochi_protocol::local_tier::{LocalTier, Memory};
use kumochi_protocol::message::{
    AccountView, Backdrop, ClaudeCodeView, ConnectionKind, ConnectionsView, DataToBrain,
    DataToShell, DeliveryProof, DockEdge, DockPosition, Effort, ErrorKey, EventId, GitHubView,
    HelpInstructions, HistoryFailure, HistoryFailureCause, KeyView, LocalModelId, LocalServer,
    LoopbackAddress, MaxFrameRate, MicrophoneId, ModelName, ModelSlug, PageEvent, PageEventKind,
    PageOf, Permille, RepeatHow, ScreenRecipient, SettingsView, SttUnload, ThreadId, UserError,
    UserName,
};
use kumochi_shell_core::connections::{Connections, Surface};
use kumochi_shell_core::custody::{Custody, SlotKey};
use kumochi_shell_core::grants::{Access, Grant, Offer, RowState, Seen, Witness};
use kumochi_shell_core::link::{LinkEvent, LinkState};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::navigation::{
    Focus, Intent, Navigation, Section, SettingsTarget,
};
use kumochi_shell_core::presence::typing::Admission;
use kumochi_shell_core::runs::{EraseStatus, NotSent};
use kumochi_shell_core::settings::{
    Field, LocalPress, LocalRow, LocalSection, LocalStatus, LocalSuggestion, MicrophoneAccess,
    MicrophoneDevice, Settings as Prefs, TaskbarChoice, Update,
};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::{Group, List, Pending};
use nsh_core::element::AnyElement;
use nsh_core::keymap::Keystroke;

use nsh_core::desktop::{DesktopCommand, WindowAttributes, WindowKind, WindowOptions};
use nsh_core::element::{Component, Environment, NoEvent, Root, Scope};
use nsh_core::tailwind::state;
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    Accessibility, AccessibilityRole, Bounds, Checked, Command, Core, EdgeInsets, EventKind,
    EventPayload, MountItem, NodeId, PayloadValue, Points, ROOT_ID, Size, ViewKind,
};

use super::tests::{activate_tab, choose_bar_position, path_from_root, ring_fault, tab_node};
use super::*;
use crate::platform::chat_view::Conversation;
use crate::platform::erase::Screen;
use crate::platform::grants_view::{GrantRow, GrantsDisplay};
use crate::platform::quit_question::QuitQuestion;
use crate::platform::settings_view::{
    AboutDisplay, Document, FrameRateDisplay, GeneralDisplay, GeneralPress, HelpInput, LoginBusy,
    LoginDisplay, NameDisplay, NameInput, Preference, PrivacyDisplay, TaskbarDisplay,
    TaskbarSaveNotice, VoiceDisplay,
};
use crate::platform::shell::SettingsPress;
use crate::platform::shell::chat::compose::{Asking, Composer};
use crate::platform::shell::chat::pick::{ChipShown, ModelRow, ModelShown, PickerShown};
use crate::platform::shell::chat::tasks::{Card, CardQuestion, Cards, Opened};
use crate::platform::shell::chat::{Chat, Input};
use crate::platform::shell::connections::{Inline, Projection};
use crate::platform::tasks_view::{self, TasksState};

use crate::platform::shell::tests::settings_at;
use crate::platform::shell::tray::{Ask, QuitAction, Ticket};
use crate::platform::shell::voice_settings::Observation;
use crate::platform::{DockGeometry, Login as _, LoginState, Os, TextEngine};
use crate::ui::control::RING_REACH;
use crate::ui::motion::ComposerFrame;
use crate::words::catalog;

const SECTIONS: [(Section, &str); 8] = [
    (Section::General, "General"),
    (Section::Appearance, "Appearance"),
    (Section::Connections, "Connections"),
    (Section::Models, "Models"),
    (Section::Voice, "Voice"),
    (Section::Shortcut, "Shortcut"),
    (Section::Privacy, "Privacy"),
    (Section::About, "About"),
];

thread_local! {
    /// The section shown, and whether it takes its other form: the key's own entry, the model
    /// picker open, no voice models, the licenses open.
    static SHOWN: Cell<(Section, bool)> = const { Cell::new((Section::General, false)) };
    /// Whether the next Settings mounted has a stored key, whose row offers Disconnect.
    static KEYED: Cell<bool> = const { Cell::new(false) };
    /// What the test changes in the next Settings mounted, as the shell would.
    static CHANGES: Cell<Option<async_channel::Receiver<Change>>> = const { Cell::new(None) };
    /// What the last panel mounted sends the shell.
    static SENT: Cell<Option<async_channel::Receiver<NativeEvent>>> = const { Cell::new(None) };
}

type Change = Box<dyn FnOnce(&mut Screen)>;

/// The panel open on one Settings section with every row that section can show.
struct FullSettings;

impl Component for FullSettings {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (section, _) = SHOWN.get();
        let bodies = opened(ViewState::new(), move |n| {
            n.settings(Some(SettingsTarget::Section(section)))
        });
        // The panel's own clip, as `Panel::content` puts it around them.
        crate::platform::typing_view::composer_layer(
            || {
                let Size { width, height } = nsh_core::element::window();
                Some(ComposerFrame {
                    glass: [0.0, 0.0, width.0, height.0, 22.0],
                    panel: [0.0, 0.0, width.0, height.0, 22.0],
                    opacity: 1.0,
                })
            },
            bodies,
        )
    }
}

/// The bodies of a panel opened on `state` where `to` goes.
fn opened(state: ViewState, to: impl FnOnce(&mut Navigation) -> Focus) -> impl IntoElement {
    opened_with(state, settings(), to)
}

fn opened_with(
    state: ViewState,
    settings: Settings,
    to: impl FnOnce(&mut Navigation) -> Focus,
) -> impl IntoElement {
    let (send, heard) = async_channel::unbounded();
    SENT.set(Some(heard));
    let panel = Panel::make(send, Owner::current(), None, None, Some(settings), state);
    panel.window_life.set(Some(1));
    let field = element_ref();
    panel.field.set(Some(field));
    let now = Instant::now();
    let (_arrival, _stopped) = panel.begin(1, now);
    let bodies = panel.bodies(1, field);
    panel.finish(1, TypingEvent::Activated(1), now);
    let header = panel.header.get().expect("the mounted header");
    header.navigate(None, panel.view, to);
    bodies
}

/// A frame rate cap as read: Automatic.
fn rate_read() -> FrameRateDisplay {
    FrameRateDisplay {
        choice: Some(0),
        ..FrameRateDisplay::default()
    }
}

/// Input Monitoring's row, read off with only System Settings left.
fn keys_off() -> GrantRow {
    GrantRow {
        grant: Grant::Keys,
        state: RowState {
            seen: Seen {
                access: Access::Off,
                offer: Offer::Settings,
            },
            failed: false,
            witness: Witness::None,
            unopened: false,
            revision: 1,
            prompt: false,
            open: None,
        },
        reopen: false,
    }
}

fn settings() -> Settings {
    const BYTES: [u64; 2] = [670_478_772, 65_051_089];
    let (_, other) = SHOWN.get();
    let on = || Preference {
        choice: Some(true),
        ..Preference::default()
    };
    let name = |value: &str| NameDisplay {
        value: value.to_owned(),
        ..NameDisplay::default()
    };
    let settings = Settings::new(crate::platform::shortcut_section);
    settings.appearance.drawable.set(Backdrop::Blurred);
    settings.connections.set(Projection {
        rows: rows(),
        inline: other.then_some(Inline {
            access: crate::platform::shell::connections::KeyAccess::Editable,
            removal: kumochi_shell_core::key_paste::Removal::None,
            failure: None,
            view: KeyView::Missing,
            revision: None,
            attempt: None,
        }),
        ..Projection::default()
    });
    settings.screen.set(Screen {
        status: EraseStatus::Available,
        link: LinkState::Connected,
        offered: true,
        opening: Some(1),
        appearance_generation: Some(1),
        models: Arc::new(ChipShown {
            picker: other.then(open_picker),
            ..ChipShown::default()
        }),
        local: Some(Arc::new(if other {
            local_server(Some(LocalStatus::Text(Text::LocalReady)))
        } else {
            LocalSection::default()
        })),
        assistant: "Kumo".to_owned(),
        general: Arc::new(GeneralDisplay {
            assistant: name("Kumo"),
            user: name("Sam"),
            assistant_saved: "Kumo".to_owned(),
            position: Some(0),
            frame_rate: rate_read(),
            quit_warning: on(),
            login: LoginDisplay {
                offered: true,
                ..LoginDisplay::default()
            },
            taskbar: Some(TaskbarDisplay {
                choice: Some(TaskbarChoice::Hidden),
                ..TaskbarDisplay::default()
            }),
            ..GeneralDisplay::default()
        }),
        voice: Some(Arc::new(if other {
            VoiceDisplay::not_installed(BYTES)
        } else {
            VoiceDisplay::installed(BYTES)
        })),
        privacy: Arc::new(PrivacyDisplay {
            show_screen: on(),
            ..PrivacyDisplay::default()
        }),
        about: AboutDisplay {
            shipped: [true; Document::ALL.len()],
            failed: false,
        },
        grants: Arc::new(GrantsDisplay {
            rows: vec![keys_off()],
            ..GrantsDisplay::default()
        }),
        ..Screen::default()
    });
    if let Some(changes) = CHANGES.take() {
        let screen = settings.screen;
        nsh_core::element::spawn(async move {
            while let Ok(change) = changes.recv().await {
                screen.update(change);
            }
        });
    }
    settings
}

/// A saved server that lists every kind of model, and more than fit.
fn local_server(status: Option<LocalStatus>) -> LocalSection {
    LocalSection {
        saved: Some(LocalServer {
            address: local_address(),
            model: LocalModelId::new("gemma4:12b").expect("an id"),
            pictures: false,
        }),
        status,
        rows: local_rows(Some(0)),
        more: true,
        pictures: true,
        ..LocalSection::default()
    }
}

fn local_address() -> LoopbackAddress {
    LoopbackAddress::new("127.0.0.1:11434").expect("an address")
}

fn local_rows(chosen: Option<usize>) -> Vec<LocalRow> {
    let kinds = [
        ("gemma4:12b", None),
        (
            "inkling-2-mini-UD-Q2_K_XL-00001-of-00002.gguf",
            Some(Text::LocalTextOnly),
        ),
        ("gpt-oss:120b-cloud", Some(Text::LocalRemote)),
    ];
    let rows = kinds.into_iter().enumerate();
    rows.map(|(place, (name, note))| LocalRow {
        address: local_address(),
        model: LocalModelId::new(name).expect("an id"),
        name: ModelName::new(name).expect("a name"),
        chosen: chosen == Some(place),
        blocked: note == Some(Text::LocalRemote),
        missing: false,
        tier: None,
        notes: note.into_iter().collect(),
    })
    .collect()
}

/// The model picker open on a model with every level.
fn open_picker() -> PickerShown {
    PickerShown {
        query: String::new(),
        groups: vec![(
            ConnectionKind::ChatGpt,
            ["GPT-6.2 Sol", "GPT-6.2 Astra"]
                .into_iter()
                .enumerate()
                .map(|(place, name)| ModelRow {
                    place,
                    name: name.to_owned(),
                    picked: place == 0,
                })
                .collect(),
        )],
        highlight: Some(0),
        levels: Effort::ALL.to_vec(),
        level: Some(Effort::XHigh),
        level_highlight: None,
        default: None,
    }
}

/// Every provider's row before anyone signs in, each with its button, and the key's in `key`.
fn rows() -> [kumochi_shell_core::connections::Row; 4] {
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(1));
    model.admit_key_paste();
    model.open(Surface::Settings, |_| false);
    for event in [
        LinkEvent::Account {
            generation: 1,
            view: AccountView::SignedOut {
                revocation_unconfirmed: false,
            },
        },
        LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic: if KEYED.take() {
                    KeyView::Ready
                } else {
                    KeyView::Missing
                },
                anthropic_revision: Some(1),
                claude_code: ClaudeCodeView::NotFound,
            },
        },
        LinkEvent::GitHub {
            generation: 1,
            view: GitHubView::SignedOut { cleanup: None },
            received_at: now,
        },
    ] {
        model.receive(&event, now, |_| false);
    }
    model.rows(now)
}

/// Settings on one section, laid out in a host of one width and text size.
struct Page {
    core: Core<TextEngine>,
    items: Vec<MountItem>,
    extent: Size<Points>,
}

impl Page {
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the test names both directions and forms"
    )]
    fn mount(shown: (Section, bool), width: f32, scale: f32, rtl: bool) -> Self {
        SHOWN.set(shown);
        let mut page = Self::of::<FullSettings>(size(px(width), px(600.0)), scale, rtl);
        if shown == (Section::About, true) {
            page.press(&catalog().get(Text::AboutLicenses));
        }
        page
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the layout's direction, as the platform gives it"
    )]
    fn of<C: Component<Props = ()>>(extent: Size<Points>, scale: f32, rtl: bool) -> Self {
        let mut core = Core::new(TextEngine::default(), extent);
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.set_font_scale(scale);
        core.set_environment(Environment {
            window: extent,
            font_scale: scale,
            rtl,
            os: nsh_core::platform::Os::Windows,
            ..Environment::default()
        });
        core.mount_root(&Root::new::<C>(|| ()));
        let items = core.commit().expect("mounted").items;
        let mut page = Self {
            core,
            items,
            extent,
        };
        page.settle();
        page
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.core.run_component_tasks();
            self.items
                .extend(self.core.commit().map_or_default(|batch| batch.items));
        }
    }

    /// Where `id` shows; none while it is gone or takes no room.
    fn bounds(&self, id: NodeId) -> Option<Bounds<Points>> {
        let node = self.core.measure(id)?;
        let shown = Bounds::new(node.page, node.frame.size);
        (shown.size.width > Points::ZERO && shown.size.height > Points::ZERO).then_some(shown)
    }

    /// The scroll views that hold the section list and the section beside it.
    fn scrolls(&self) -> [NodeId; 2] {
        let tab = path_from_root(&self.items, tab_node(&self.items, "General"));
        let shown: Vec<_> = self
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Create {
                    id,
                    kind: ViewKind::Scroll,
                } if self.bounds(*id).is_some() => Some(*id),
                _ => None,
            })
            .collect();
        let list = *tab
            .iter()
            .rev()
            .find(|id| shown.contains(id))
            .expect("the section list scrolls");
        let section = tab
            .iter()
            .rev()
            .skip_while(|id| **id != list)
            .skip(1)
            .find_map(|around| {
                shown.iter().find(|id| {
                    !tab.contains(id) && path_from_root(&self.items, **id).contains(around)
                })
            })
            .expect("the section scrolls");
        [list, *section]
    }

    /// The scroll view that holds the section.
    fn scroll(&self) -> NodeId {
        self.scrolls()[1]
    }

    /// Every text that shows words, where it is, and its words. One laid out but invisible, as the
    /// room a row keeps for its save, isn't shown.
    fn texts(&self) -> Vec<(NodeId, Bounds<Points>, String)> {
        let mut seen = BTreeSet::new();
        let hidden = self.invisible();
        self.items
            .iter()
            .rev()
            .filter_map(|item| match item {
                MountItem::Text { id, text, .. } if seen.insert(*id) && !text.text.is_empty() => {
                    let path = path_from_root(&self.items, *id);
                    if path.iter().any(|around| hidden.contains(around)) {
                        return None;
                    }
                    Some((*id, self.bounds(*id)?, text.text.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// The views and texts laid out but not shown.
    fn invisible(&self) -> BTreeSet<NodeId> {
        let mut seen = BTreeSet::new();
        self.items
            .iter()
            .rev()
            .filter_map(|item| match item {
                MountItem::ViewStyle { id, style } => {
                    (seen.insert(*id) && (style.hidden || style.opacity == 0.0)).then_some(*id)
                }
                _ => None,
            })
            .collect()
    }

    /// Whether `id` ends in an ellipsis once its lines run out, instead of wrapping.
    fn keeps_to_lines(&self, id: NodeId) -> bool {
        self.items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id: of, text, .. } if *of == id => Some(text.max_lines > 0),
                _ => None,
            })
            .is_some_and(|limited| limited)
    }

    /// Every control a person can press or type in, and where it is.
    fn controls(&self) -> Vec<(NodeId, Bounds<Points>)> {
        let mut seen = BTreeSet::new();
        self.items
            .iter()
            .rev()
            .filter_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if seen.insert(*id)
                        && (self.core.listens(*id, EventKind::Press)
                            || props.accessibility.role == AccessibilityRole::Radio) =>
                {
                    Some((*id, self.bounds(*id)?))
                }
                MountItem::Input { id, .. } if seen.insert(*id) => Some((*id, self.bounds(*id)?)),
                _ => None,
            })
            .collect()
    }

    /// Whether the keyboard can reach `id`, by Tab or by an arrow key in its group.
    fn takes_focus(&self, id: NodeId) -> bool {
        self.items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id: of, props } if *of == id => Some(
                    !props.accessibility.state.disabled
                        && matches!(
                            props.accessibility.role,
                            AccessibilityRole::Radio | AccessibilityRole::Tab
                        )
                        || props.focus_stop(self.core.listens(id, EventKind::Press)),
                ),
                MountItem::Input { id: of, .. } if *of == id => Some(true),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// Whether the panel's own edge cuts `id`, which no scroll brings back. The narrowest panel's
    /// header and a list longer than the panel do this at larger text.
    fn cut_by_the_panel(&self, id: NodeId, at: Bounds<Points>) -> bool {
        let extent = Bounds::new(nsh_core::Point::default(), self.extent);
        let scrolls = self.items.iter().any(|item| {
            matches!(item, MountItem::Create { id: scroll, kind: ViewKind::Scroll }
                if path_from_root(&self.items, id).contains(scroll))
        });
        !scrolls && !within(at, extent)
    }

    /// What is wrong with the focus ring of `id`: hidden, or past a side of the window.
    fn ring_fault(&mut self, id: NodeId) -> Option<String> {
        let at = self.bounds(id)?;
        let reach = px(RING_REACH);
        ring_fault(&mut self.core, id).or_else(|| {
            (at.left() < reach || at.right() + reach > self.extent.width)
                .then(|| "past the window's side".to_owned())
        })
    }

    /// Every control Tab or an arrow key can reach whose focus ring isn't whole and outside it.
    fn hidden_rings(&mut self) -> Vec<String> {
        let words = self.texts();
        // The picker's search keeps the focus: Tab and the arrows tint its rows instead.
        let rows = self.picker().split_off(1.min(self.picker().len()));
        self.controls()
            .into_iter()
            .filter(|&(id, at)| self.takes_focus(id) && !self.cut_by_the_panel(id, at))
            .filter(|&(id, _)| {
                !path_from_root(&self.items, id)
                    .iter()
                    .any(|around| rows.contains(around))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|(id, at)| {
                let fault = self.ring_fault(id)?;
                let label = words
                    .iter()
                    .find(|(text, ..)| path_from_root(&self.items, *text).contains(&id))
                    .map(|(.., words)| words.as_str());
                Some(format!("{label:?} at {at:?}: {fault}"))
            })
            .collect()
    }

    /// The open model picker, and its two lists, which scroll.
    fn picker(&self) -> Vec<NodeId> {
        let search = catalog().get(Text::ModelSearch);
        let Some(field) = self.items.iter().find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(&*search) =>
            {
                Some(*id)
            }
            _ => None,
        }) else {
            return Vec::new();
        };
        let path = path_from_root(&self.items, field);
        let card = path[path.len() - 2];
        let lists = self.items.iter().filter_map(|item| match item {
            MountItem::Create {
                id,
                kind: ViewKind::Scroll,
            } if path_from_root(&self.items, *id).contains(&card) => Some(*id),
            _ => None,
        });
        std::iter::once(card).chain(lists).collect()
    }

    /// The part of `at`, in `id`, that the views around it cut off for good. A scroll view brings
    /// back what is past its end.
    fn clipped(&self, id: NodeId, at: Bounds<Points>) -> Option<String> {
        for around in path_from_root(&self.items, id).into_iter().rev().skip(1) {
            let kind = self.items.iter().find_map(|item| match item {
                MountItem::Create { id, kind } if *id == around => Some(*kind),
                _ => None,
            });
            if kind == Some(ViewKind::Scroll) {
                return self.clipped(around, self.bounds(around)?);
            }
            let clips = self
                .items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::ViewStyle { id, style } if *id == around => {
                        Some(style.overflow_hidden)
                    }
                    _ => None,
                })
                .unwrap_or(false);
            if clips
                && let Some(clip) = self.bounds(around)
                && !within(at, clip)
            {
                return Some(format!("{at:?} in {clip:?}"));
            }
        }
        let window = Bounds::new(nsh_core::Point::default(), self.extent);
        (!within(at, window)).then(|| format!("{at:?} in the window"))
    }

    /// Every way the section, the list beside it or an open picker is cut or overlaps.
    fn faults(&self) -> Vec<String> {
        self.scrolls()
            .into_iter()
            .chain(self.picker())
            .flat_map(|region| self.faults_in(region))
            .collect()
    }

    /// Presses the button reading `words`.
    fn press(&mut self, words: &str) {
        let (label, ..) = self
            .texts()
            .into_iter()
            .find(|(.., text)| text == words)
            .expect("the button's label");
        let path = path_from_root(&self.items, label);
        let (button, _) = self
            .controls()
            .into_iter()
            .find(|(id, _)| path.contains(id))
            .expect("the button");
        activate_tab(&mut self.core, button);
        self.settle();
    }

    /// The card of the open question titled `title`, and its body, which scrolls.
    fn question(&self, title: &str) -> [NodeId; 2] {
        let (heading, ..) = self
            .texts()
            .into_iter()
            .find(|(.., text)| text == title)
            .expect("the question's title");
        let path = path_from_root(&self.items, heading);
        let card = path[path.len() - 2];
        let body = self
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Create {
                    id,
                    kind: ViewKind::Scroll,
                } if path_from_root(&self.items, *id).contains(&card) => Some(*id),
                _ => None,
            })
            .expect("the question's body scrolls");
        [card, body]
    }

    /// Every way what `region` holds is cut or overlaps, leaving out what scrolls on its own in it.
    fn faults_in(&self, region: NodeId) -> Vec<String> {
        let viewport = self.bounds(region).expect("the region shows");
        let scrolls: BTreeSet<_> = self
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Create {
                    id,
                    kind: ViewKind::Scroll,
                } if *id != region => Some(*id),
                _ => None,
            })
            .collect();
        let inside = |id| {
            path_from_root(&self.items, id)
                .into_iter()
                .rev()
                .take_while(|step| !scrolls.contains(step))
                .any(|step| step == region)
        };
        let mut texts = self.texts();
        texts.retain(|(id, ..)| inside(*id));
        let mut controls = self.controls();
        controls.retain(|(id, _)| inside(*id));
        assert!(
            !texts.is_empty() || !controls.is_empty(),
            "the region shows something"
        );
        let mut faults = Vec::new();
        for (place, (id, at, words)) in texts.iter().enumerate() {
            if self.keeps_to_lines(*id) {
                faults.push(format!("{words:?} is shortened where it doesn't fit"));
            }
            if !beside(*at, viewport) {
                faults.push(format!("{words:?} is cut: {at:?} in {viewport:?}"));
            }
            if let Some(cut) = self.clipped(*id, *at) {
                faults.push(format!("{words:?} is clipped: {cut}"));
            }
            let path = path_from_root(&self.items, *id);
            for (control, frame) in &controls {
                if path.contains(control) {
                    if !within(*at, *frame) {
                        faults.push(format!("{words:?} leaves its control: {at:?} in {frame:?}"));
                    }
                } else if overlap(*at, *frame) {
                    faults.push(format!("{words:?} meets a control: {at:?}, {frame:?}"));
                }
            }
            for (_, other, over) in &texts[place + 1..] {
                if overlap(*at, *other) {
                    faults.push(format!("{words:?} runs over {over:?}: {at:?}, {other:?}"));
                }
            }
        }
        for (id, at) in &controls {
            if !beside(*at, viewport) {
                faults.push(format!("a control is cut: {at:?} in {viewport:?}"));
            }
            if let Some(cut) = self.clipped(*id, *at) {
                faults.push(format!("a control is clipped: {cut}"));
            }
        }
        faults
    }
}

/// What rounding to whole pixels may move an edge by.
const SLACK: Points = Points(1.0);

/// Whether `inner` stays inside `outer`.
fn within(inner: Bounds<Points>, outer: Bounds<Points>) -> bool {
    beside(inner, outer)
        && inner.origin.y >= outer.origin.y - SLACK
        && inner.bottom() <= outer.bottom() + SLACK
}

/// Whether `inner` stays between the left and right of `outer`, which may scroll.
fn beside(inner: Bounds<Points>, outer: Bounds<Points>) -> bool {
    inner.origin.x >= outer.origin.x - SLACK && inner.right() <= outer.right() + SLACK
}

fn overlap(a: Bounds<Points>, b: Bounds<Points>) -> bool {
    a.origin.x + SLACK < b.right()
        && b.origin.x + SLACK < a.right()
        && a.origin.y + SLACK < b.bottom()
        && b.origin.y + SLACK < a.bottom()
}

/// The panel on a display 1280 pixels wide at 300%, the panel anywhere else, and the window.
const WIDTHS: [f32; 3] = [426.0, 520.0, 920.0];

#[test]
fn no_settings_section_is_cut_or_overlaps_at_any_text_size() {
    let mut found = Vec::new();
    for width in WIDTHS {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
            for rtl in [false, true] {
                for (section, name) in SECTIONS {
                    for other in [false, true] {
                        let page = Page::mount((section, other), width, scale, rtl);
                        found.extend(page.faults().into_iter().map(|fault| {
                            format!("{name} in {width} at {scale}×, rtl={rtl}: {fault}")
                        }));
                    }
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "{} faults:\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn no_settings_section_is_cut_or_overlaps_at_any_text_size_in_spanish() {
    crate::words::in_spanish(no_settings_section_is_cut_or_overlaps_at_any_text_size);
}

#[test]
fn no_question_settings_asks_is_cut_at_any_text_size() {
    let mut found = Vec::new();
    for width in WIDTHS {
        for scale in [1.25, 1.75, 2.25] {
            for (open, title) in [
                ("Clear…", "Clear Kumo’s chat?"),
                ("Delete…", "Delete everything in this profile?"),
            ] {
                let mut page = Page::mount((Section::Privacy, false), width, scale, false);
                page.press(open);
                for region in page.question(title) {
                    found.extend(
                        page.faults_in(region)
                            .into_iter()
                            .map(|fault| format!("{title} in {width} at {scale}×: {fault}")),
                    );
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "{} faults:\n{}",
        found.len(),
        found.join("\n")
    );
}

type Made = Box<dyn FnOnce() -> AnyElement>;

thread_local! {
    static SCENE: Cell<Option<Made>> = const { Cell::new(None) };
}

/// What [`SCENE`] makes.
struct Scene;

impl Component for Scene {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        SCENE.take().expect("a scene")()
    }
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the layout's direction, as the platform gives it"
)]
fn scene(
    panel: Size<Points>,
    scale: f32,
    rtl: bool,
    made: impl FnOnce() -> AnyElement + 'static,
) -> Page {
    SCENE.set(Some(Box::new(made)));
    let mut page = Page::of::<Scene>(panel, scale, rtl);
    page.settle();
    page
}

/// The panel open on `tab` of `state`.
fn on(tab: Tab, state: ViewState) -> AnyElement {
    opened(state, move |n| n.choose(tab, Intent::Activated)).into_element()
}

fn after_panic(scale: f32) -> Page {
    scene(size(px(426.0), px(580.0)), scale, false, || {
        let state = chat(PageEventKind::User);
        state.composer(Composer {
            online: true,
            ..Composer::default()
        });
        let mut settings = settings();
        settings.reports = Some(|show| show.set(true));
        opened_with(state, settings, |n| n.choose(Tab::Chat, Intent::Activated)).into_element()
    })
}

#[test]
fn the_crash_offer_waits_for_recovery_and_drops_a_late_result_on_disconnect() {
    use crate::platform::erase::Page as Recovery;
    use kumochi_shell_core::onboarding::Welcome;

    thread_local! {
        static WAIT: Cell<Option<async_channel::Receiver<()>>> = const { Cell::new(None) };
        static CHECKS: Cell<usize> = const { Cell::new(0) };
    }
    let (send, changes) = async_channel::unbounded::<Change>();
    CHANGES.set(Some(changes));
    let (finish, pending) = async_channel::bounded(1);
    WAIT.set(Some(pending));
    let mut page = scene(size(px(426.0), px(580.0)), 1.0, false, || {
        let state = chat(PageEventKind::User);
        state.composer(Composer {
            online: true,
            ..Composer::default()
        });
        let mut settings = settings();
        settings
            .screen
            .update(|s| s.page = Recovery::Welcome(Welcome::Greeting));
        settings.reports = Some(|shown| {
            CHECKS.set(CHECKS.get() + 1);
            let wait = WAIT.take();
            drop(spawn(async move {
                if let Some(wait) = wait {
                    wait.recv().await.unwrap();
                }
                shown.set(true);
            }));
        });
        opened_with(state, settings, |n| n.choose(Tab::Chat, Intent::Activated)).into_element()
    });
    let change = |page: &mut Page, f: fn(&mut Screen)| {
        send.try_send(Box::new(f)).unwrap();
        page.settle();
    };
    let offered = |page: &Page| {
        page.texts()
            .iter()
            .any(|(_, _, text)| text == "Report a problem")
    };
    change(&mut page, |s| s.page = Recovery::Maintenance);
    change(&mut page, |s| {
        s.page = Recovery::Hidden;
        s.retry = Some(1);
    });
    assert_eq!(CHECKS.get(), 0);
    change(&mut page, |s| s.retry = None);
    assert_eq!(CHECKS.get(), 1);
    change(&mut page, |s| s.link = LinkState::Reconnecting);
    assert!(finish.try_send(()).is_err(), "retired the waiting view");
    page.settle();
    assert!(!offered(&page));
    change(&mut page, |s| {
        s.link = LinkState::Connected;
        s.appearance_generation = Some(2);
    });
    assert!(offered(&page));
    change(&mut page, |s| s.link = LinkState::Reconnecting);
    assert!(!offered(&page));
}

#[test]
fn the_crash_offer_wraps_and_opens_about_at_the_mail_button_without_pressing_it() {
    for scale in [1.0, 2.0] {
        let mut page = after_panic(scale);
        for word in ["stopped unexpectedly.", "Report a problem", "Dismiss"] {
            let (id, at, _) = page
                .texts()
                .into_iter()
                .find(|(_, _, text)| text.ends_with(word))
                .unwrap_or_else(|| panic!("missing {word}"));
            assert_eq!(page.clipped(id, at), None, "{word} at {scale}");
        }
        let before = page.items.len();
        page.press("Report a problem");
        let (label, ..) = page
            .texts()
            .into_iter()
            .find(|(_, _, text)| text == "Report a problem")
            .expect("About action");
        let path = path_from_root(&page.items, label);
        assert!(
            page.items[before..].iter().any(|item| matches!(item,
                MountItem::Command { id, command: Command::Focus } if path.contains(id)
            )),
            "the About action gets focus"
        );
        let mut opens = Vec::new();
        page.core.take_url_opens(&mut opens);
        assert_eq!(opens.len(), 0);
    }
}

#[test]
fn ignoring_or_dismissing_the_offer_ends_it_even_on_returning_to_chat() {
    for dismiss in [false, true] {
        let mut page = after_panic(1.0);
        let offered = |page: &Page| {
            page.texts()
                .iter()
                .any(|(_, _, text)| text.ends_with("stopped unexpectedly."))
        };
        assert!(offered(&page));
        if dismiss {
            let field = super::tests::labelled(&page.items, "Message Kumo");
            let before = page.items.len();
            page.press("Dismiss");
            assert!(!offered(&page));
            assert!(page.items[before..].iter().any(|item| matches!(item,
                MountItem::Command { id, command: Command::Focus } if *id == field
            )));
        }
        for tab in ["Settings", "Chat"] {
            activate_tab(&mut page.core, tab_node(&page.items, tab));
            page.settle();
            assert!(!offered(&page));
        }
    }
}

/// A panel on a chat whose one message is of `kind`.
fn chat(kind: PageEventKind) -> ViewState {
    let chat = history(&[(kind, "What changed?")]);
    ViewState::with_chat(Conversation::new(chat), None)
}

/// A chat whose page holds these events, oldest first.
fn history(events: &[(PageEventKind, &str)]) -> Chat {
    const MAIN: ThreadId = ThreadId(2);
    let chat = Chat::default();
    chat.fixture_update(|threads, runs| {
        runs.settings(MAIN);
        threads.connected();
        threads.show_for(Some(MAIN));
    });
    chat.fixture_input(&Input::Enter);
    chat.fixture_update(|threads, _| {
        let request = threads
            .requests()
            .into_iter()
            .find_map(|message| match message {
                DataToBrain::PageRequest {
                    request,
                    page: PageOf::Events { thread: MAIN, .. },
                } => Some(request),
                _ => None,
            })
            .expect("the first Chat page was requested");
        let mut events: Vec<_> = (1..)
            .zip(events)
            .map(|(id, (kind, text))| PageEvent {
                id: EventId(id),
                created_ms: 0,
                run: None,
                kind: kind.clone(),
                text: (*text).into(),
                cut: false,
                written: false,
            })
            .collect();
        events.reverse();
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events,
                next: None,
            },
            1,
        );
    });
    chat
}

/// A button is never shorter than its words, and at 100% text it is the height it was drawn at. An
/// icon button never grows. Mutations: keep a compact button at 28 points; grow it at 100%; let the
/// icon grow.
#[test]
fn a_button_holds_its_words_at_every_text_size() {
    use crate::ui::button::{Kind, action_button, compact, compact_icon, compact_link, floating};
    let mut found = Vec::new();
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
        let page = scene(size(px(520.0), px(600.0)), scale, false, || {
            view()
                .flex_col()
                .items_start()
                .child(compact_icon(
                    "Icon".into(),
                    "M2 2 L18 18",
                    Kind::Quiet,
                    || false,
                ))
                .child(compact("Expand", Kind::Secondary, || false))
                .child(compact_link("Copy", || false))
                .child(floating("Latest", Kind::Secondary))
                .child(action_button("Apply", Kind::Primary, || false))
                .into_element()
        });
        let controls = page.controls();
        let texts = page.texts();
        for (words, usual) in [
            ("Expand", 28.0),
            ("Copy", 28.0),
            ("Latest", 28.0),
            ("Apply", 36.0),
        ] {
            let (id, text, _) = (texts.iter().find(|(.., text)| text == words)).expect("its words");
            let path = path_from_root(&page.items, *id);
            let (_, button) = (controls.iter().find(|(id, _)| path.contains(id))).expect(words);
            let clear = (text.origin.y - button.origin.y).min(button.bottom() - text.bottom());
            let height = button.size.height;
            if clear < px(-0.5) || height < px(usual) || (scale <= 1.0 && height != px(usual)) {
                found.push(format!("{words} at {scale}×: {text:?} in {button:?}"));
            }
        }
        let icon = controls
            .iter()
            .filter(|(_, at)| at.size == size(px(28.0), px(28.0)));
        assert_eq!(icon.count(), 1, "the icon keeps its size at {scale}×");
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// In a window with the height for it, a compact button has room above and below its words from 150%
/// text; a shorter window gives that room to the words between its buttons. Mutations: no room; the
/// same room in every window.
#[test]
fn a_compact_button_has_room_around_its_words_where_the_window_does() {
    use crate::ui::button::{Kind, compact};
    let tall = |height: f32, scale: f32| {
        let page = scene(size(px(520.0), px(height)), scale, false, || {
            view()
                .items_start()
                .child(compact("Expand", Kind::Secondary, || false))
                .into_element()
        });
        page.controls()[0].1.size.height.0
    };
    for (scale, short, roomy, from) in [
        (1.0, 28.0, 28.0, 280.0),
        (1.25, 28.0, 28.0, 350.0),
        (1.5, 28.0, 32.0, 420.0),
        (1.75, 33.0, 37.0, 490.0),
        (2.0, 38.0, 42.0, 560.0),
        (2.25, 42.0, 46.0, 630.0),
    ] {
        assert_eq!(
            [tall(from - 1.0, scale), tall(from, scale)],
            [short, roomy],
            "{scale}×"
        );
    }
}

/// Every number of a list is whole on its one line inside the panel, up to three digits. Mutations:
/// leave the number's place at its usual width; leave the list's indent.
#[test]
fn a_list_s_numbers_are_whole_at_every_text_size() {
    let mut cut = Vec::new();
    for scale in [1.0, 1.5, 2.25] {
        for first in [1, 9, 99] {
            let words = format!("{first}. Rain lands\n{}. Rivers gather it", first + 1);
            let page = scene(size(px(520.0), px(600.0)), scale, false, move || {
                let chat = history(&[(PageEventKind::AssistantText, &words)]);
                on(
                    Tab::Chat,
                    ViewState::with_chat(Conversation::new(chat), None),
                )
            });
            for number in [first, first + 1].map(|number| format!("{number}.")) {
                let (id, at, _) = (page.texts().into_iter())
                    .find(|(.., text)| *text == number)
                    .expect("its number");
                let font = page.items.iter().rev().find_map(|item| match item {
                    MountItem::Text { id: of, text, .. } if *of == id => {
                        Some(text.spans[0].style.font_size.0 / scale)
                    }
                    _ => None,
                });
                let (font, said) = (font.expect("its size"), number.clone());
                let alone = scene(size(px(520.0), px(600.0)), scale, false, move || {
                    let line = nsh_core::element::text(said).text_size(px(font));
                    view().items_start().child(line).into_element()
                });
                let natural = alone.texts()[0].1.size;
                // Six points of padding stand between the number and the words.
                let left = at.right() - px(6.0) - natural.width;
                if at.size.width < natural.width + px(6.0) || left < px(0.0) {
                    cut.push(format!("{number} at {scale}×: {natural:?} in {at:?}"));
                }
            }
        }
    }
    assert!(cut.is_empty(), "{}", cut.join("\n"));
}

/// Mutations: leave the host's own controls to Tab; leave them to a screen reader.
#[test]
fn nothing_behind_an_expanded_picture_is_reached_by_tab_or_a_screen_reader() {
    for covered in [false, true] {
        let page = scene(size(px(520.0), px(600.0)), 1.0, false, move || {
            let state = chat(PageEventKind::User);
            if covered {
                state.chat.expect("its chat").fixture_covered();
            }
            on(Tab::Chat, state)
        });
        let props = |of| {
            page.items.iter().rev().find_map(move |item| match item {
                MountItem::ViewProps { id, props } if *id == of => Some(&props.accessibility),
                _ => None,
            })
        };
        let around = |id, off: fn(&nsh_core::Accessibility) -> bool| {
            path_from_root(&page.items, id)
                .into_iter()
                .any(|id| props(id).is_some_and(off))
        };
        let controls = page.controls();
        let (read, tabbed) = controls.iter().fold((0, 0), |(read, tabbed), &(id, _)| {
            let (hidden, off) = (around(id, |a| a.hidden), around(id, |a| a.state.disabled));
            (read + u32::from(!hidden), tabbed + u32::from(!off))
        });
        if covered {
            assert_eq!((read, tabbed), (0, 0), "of {}", controls.len());
        } else {
            assert!(read > 5 && tabbed > 5, "the header, the chat and the box");
        }
    }
}

#[test]
fn a_failed_messages_reason_and_its_button_stay_in_the_panel_at_any_text_size() {
    let failed = |cause| PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause,
            delivery: DeliveryProof::NotAccepted,
        },
        screen: None,
    };
    let mut found = Vec::new();
    for (kind, sentence, button) in [
        (
            failed(HistoryFailureCause::AnthropicRetention),
            "Anthropic runs this model only when 30-day data retention is on, and it's off for this key. Pick another model.",
            "Pick another model",
        ),
        (
            failed(HistoryFailureCause::ClaudeCodeSignedOut),
            "I’ve been signed out of Claude Code.",
            "Sign in again",
        ),
        (
            PageEventKind::FailedUser,
            "Something went wrong. Kumo may already have started on this.",
            "Ask again",
        ),
    ] {
        for width in [520.0, 720.0] {
            for scale in [1.0, 1.5, 2.25] {
                for rtl in [false, true] {
                    let kind = kind.clone();
                    let panel = size(px(width), px(600.0));
                    let page = scene(panel, scale, rtl, move || on(Tab::Chat, chat(kind)));
                    let texts = page.texts();
                    let at = |words| texts.iter().find(|(.., text)| text == words);
                    let (_, sentence, _) = at(sentence).expect("the reason shows");
                    let (_, button, _) = at(button).expect("the button shows");
                    let window = Bounds::new(nsh_core::Point::default(), panel);
                    if !beside(*sentence, window)
                        || !beside(*button, window)
                        || overlap(*sentence, *button)
                    {
                        found.push(format!(
                            "in {width} at {scale}×, rtl={rtl}: {sentence:?}, its button {button:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

const ANSWER: &str = "Made-up answer.";

/// A chat of one message of `kind` and its answer. The message's repeat was refused, or for Ask
/// again would go to a cloud model, and says so.
fn answered(kind: PageEventKind, repeat: Option<RepeatHow>) -> Chat {
    let chat = history(&[
        (kind, "What changed?"),
        (PageEventKind::AssistantText, ANSWER),
    ]);
    match repeat {
        Some(RepeatHow::AskAgain) => {
            let to = ScreenRecipient {
                connection: ConnectionKind::ChatGpt,
                slug: ModelSlug::new("luna").expect("a slug"),
            };
            chat.fixture_repeat_line(EventId(1), to, "Luna");
        }
        Some(how) => chat.fixture_update(|_, runs| {
            assert!(runs.ask_repeat(EventId(1), how));
            runs.decide_repeat(Admission::Proceed, |_| None, None, |_| panic!("refused"));
        }),
        None => {}
    }
    chat
}

/// A message's row is as tall as every line under it, so the answer after it starts below them all.
/// Mutation: give the person's column a largest width and no width.
#[test]
fn no_line_under_a_message_runs_over_the_answer_at_any_text_size() {
    use kumochi_protocol::message::{FallbackReason, HeldScreen, ScreenClass};

    const UNREADABLE: &str = "Screen not included: something is drawn over the window under your pointer, so I couldn't tell which one you meant";
    let screen = HeldScreen::NotIncluded(ScreenClass::Unreadable);
    let failed = |cause, screen| PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause,
            delivery: DeliveryProof::NotSent,
        },
        screen,
    };
    let mut found = Vec::new();
    for (kind, repeat, says) in [
        (PageEventKind::HeldTurn { screen }, None, UNREADABLE),
        (PageEventKind::FailedHeldTurn { screen }, None, UNREADABLE),
        (
            failed(HistoryFailureCause::AnthropicRetention, Some(screen)),
            Some(RepeatHow::TryAgain),
            "This one can't be sent again.",
        ),
        (
            failed(HistoryFailureCause::LocalMoved, None),
            None,
            "This message was for a model on this computer that isn't available right now. Start that model, or choose another.",
        ),
        (
            PageEventKind::FailedLocal { failure: None },
            Some(RepeatHow::AskAgain),
            "You wrote this for the model on this computer. Press Ask again to send it to Luna.",
        ),
        (
            PageEventKind::Repeated {
                how: RepeatHow::AskAgain,
                failure: None,
                screen: Some(screen),
            },
            None,
            UNREADABLE,
        ),
        (
            PageEventKind::FellBack {
                why: FallbackReason::PlanUsedUp,
                from: ConnectionKind::ChatGpt,
                model: ModelName::new("Qwen3 8B").expect("a name"),
                without_screen: true,
            },
            None,
            "I moved this one to Qwen3 8B",
        ),
    ] {
        for width in WIDTHS {
            for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
                for rtl in [false, true] {
                    let chat = answered(kind.clone(), repeat);
                    // Tall enough to show both rows whole.
                    let page = scene(size(px(width), px(1600.0)), scale, rtl, move || {
                        let chat = Conversation::new(chat);
                        on(Tab::Chat, ViewState::with_chat(chat, None))
                    });
                    let texts = page.texts();
                    let shows = |words: &str| texts.iter().any(|(.., text)| text.contains(words));
                    assert!(
                        shows(says) && shows(ANSWER),
                        "{says:?} in {width} at {scale}×"
                    );
                    for (place, (_, at, words)) in texts.iter().enumerate() {
                        for (_, other, over) in &texts[place + 1..] {
                            if overlap(*at, *other) {
                                found.push(format!(
                                    "in {width} at {scale}×, rtl={rtl}: {words:?} runs over {over:?}: {at:?}, {other:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "{} faults:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// The dock's height on a display 1280 by 720 pixels at 200%, whose work area is 640 by 312 points.
const SHORT_DOCK: f32 = 264.0;

#[test]
fn the_disconnect_question_keeps_its_title_and_buttons_in_a_short_dock() {
    let title = "Disconnect this connection?";
    let mut found = Vec::new();
    for scale in [1.0, 1.5, 2.25] {
        for rtl in [false, true] {
            SHOWN.set((Section::Connections, false));
            KEYED.set(true);
            let dock = size(px(520.0), px(SHORT_DOCK));
            let mut page = Page::of::<FullSettings>(dock, scale, rtl);
            page.press("Disconnect");
            for region in page.question(title) {
                found.extend(
                    page.faults_in(region)
                        .into_iter()
                        .map(|fault| format!("at {scale}×, rtl={rtl}: {fault}")),
                );
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// A root that asks before quitting, with every line the question can show.
struct AsksToQuit;

impl Component for AsksToQuit {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, _) = async_channel::unbounded();
        let question = QuitQuestion::new(Owner::current(), natives);
        question.ask(Ask::Question(Ticket::new(3)));
        question.ask(Ask::SaveFailed(Ticket::new(3)));
        view()
    }
}

/// A root that asks before restarting to update, while a task works or while none does.
struct AsksToRestart<const WORKING: bool>;

impl<const WORKING: bool> Component for AsksToRestart<WORKING> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, _) = async_channel::unbounded();
        let question = QuitQuestion::new(Owner::current(), natives);
        question.ask(Ask::UpdateQuestion(Ticket::new(3), WORKING));
        view()
    }
}

/// Restart to update's question says every time that an unsent message won't be kept, after the
/// task's sentence while one works, and has no "Don't show this again": that belongs to Quit.
/// Without the line a restart would lose a half-written message unannounced.
#[test]
fn the_update_question_always_says_an_unsent_message_goes() {
    let said = |page: Page| -> Vec<String> {
        let lines = [Text::UpdateWorking, Text::UpdateUnsent, Text::QuitSuppress];
        let lines = lines.map(|line| catalog().get(line));
        let mut said = page.texts();
        said.retain(|(.., words)| lines.contains(words));
        said.sort_by(|(_, one, _), (_, next, _)| one.origin.y.0.total_cmp(&next.origin.y.0));
        said.into_iter().map(|(.., words)| words).collect()
    };
    let room = size(px(2560.0), px(1360.0));
    let [task, unsent] = [Text::UpdateWorking, Text::UpdateUnsent].map(|line| catalog().get(line));
    assert_eq!(
        said(Page::of::<AsksToRestart<true>>(room, 1.0, false)),
        [task, unsent.clone()]
    );
    assert_eq!(
        said(Page::of::<AsksToRestart<false>>(room, 1.0, false)),
        [unsent]
    );
}

/// The window `page` asked for.
fn asked(page: &Page) -> (NodeId, WindowOptions) {
    let opened = page.items.iter().find_map(|item| match item {
        MountItem::Command {
            id,
            command: Command::Desktop(command),
        } => match &**command {
            DesktopCommand::OpenWindow(open) => Some((*id, open.options.clone())),
            _ => None,
        },
        _ => None,
    });
    opened.expect("the question's window")
}

#[test]
fn the_open_dock_does_not_cover_the_quit_question() {
    let dock = WindowAttributes::resolve(
        WindowKind::Normal,
        &crate::platform::app::dock_window_attributes(),
    );
    for [width, height] in [[1920_i16, 1080_i16], [2560, 1440]] {
        let room = [0, 0, i32::from(width), i32::from(height) - 48];
        let panel = DockGeometry::new(Position::TopCenter, room, 1.0, None)
            .expect("the dock fits")
            .shapes
            .panel()
            .rect;
        for scale in [1.0, 2.25] {
            let extent = size(px(f32::from(width)), px(f32::from(height)));
            let page = Page::of::<AsksToQuit>(extent, scale, false);
            let (_, question) = asked(&page);
            let tall = question.default_size.expect("a size").height.0;
            let top = (f64::from(room[3]) - f64::from(tall)) / 2.0;
            assert!(
                top < f64::from(panel[1] + panel[3]),
                "the two overlap at {scale}×"
            );
            assert_eq!(
                WindowAttributes::resolve(question.kind, &question.attributes).level,
                dock.level,
                "on {width}×{height} at {scale}× the question opens under the dock"
            );
        }
    }
}

#[test]
fn the_quit_question_grows_with_its_text_and_keeps_its_buttons_on_a_short_display() {
    let mut found = Vec::new();
    for scale in [1.0, 1.5, 2.25] {
        // The work area less a title bar, which grows with the text too.
        for (room, whole) in [([2560.0, 1392.0], true), ([640.0, 312.0], false)] {
            for rtl in [false, true] {
                let room = size(px(room[0]), px(room[1] - 32.0 * scale));
                let mut page = Page::of::<AsksToQuit>(room, scale, rtl);
                let (window, options) = asked(&page);
                let asked = options.default_size.expect("a size");
                // The system keeps an opening window inside its display.
                page.extent = size(asked.width.min(room.width), asked.height.min(room.height));
                page.core
                    .set_root_size(window, page.extent, EdgeInsets::default());
                page.settle();
                let [card, body] = page.question(&catalog().with_app(Text::QuitQuestion));
                let mut faults = page.faults_in(card);
                faults.extend(page.faults_in(body));
                let viewport = page.bounds(body).expect("the body shows");
                assert!(
                    viewport.size.height >= px(20.0 * scale),
                    "a line of it shows"
                );
                if whole {
                    faults.extend(page.texts().into_iter().filter_map(|(id, at, words)| {
                        (path_from_root(&page.items, id).contains(&body) && !within(at, viewport))
                            .then(|| format!("{words:?} needs a scroll"))
                    }));
                }
                found.extend(
                    faults
                        .into_iter()
                        .map(|fault| format!("in {room:?} at {scale}×, rtl={rtl}: {fault}")),
                );
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// In the narrowest panel the longest titles still break.
#[test]
fn a_section_title_keeps_to_one_line_beside_the_list() {
    for width in [520.0, 920.0] {
        for scale in [1.0, 1.5, 2.25] {
            for (section, name) in SECTIONS.into_iter().filter(|(_, name)| *name != "About") {
                let page = Page::mount((section, false), width, scale, false);
                let scroll = page.scroll();
                let (_, at, _) = page
                    .texts()
                    .into_iter()
                    .find(|(id, _, words)| {
                        words == name && path_from_root(&page.items, *id).contains(&scroll)
                    })
                    .expect("the section's title");
                assert!(
                    at.size.height <= Points(26.0 * scale) + SLACK,
                    "{name} breaks in {width} at {scale}×: {at:?}"
                );
            }
        }
    }
}

#[test]
fn the_section_list_keeps_each_name_on_one_line() {
    for width in WIDTHS {
        for scale in [1.0, 1.5, 2.25] {
            let page = Page::mount((Section::General, false), width, scale, false);
            let texts = page.texts();
            for (_, name) in SECTIONS {
                let tab = tab_node(&page.items, name);
                let (_, at, _) = texts
                    .iter()
                    .find(|(id, ..)| path_from_root(&page.items, *id).contains(&tab))
                    .expect("the tab's name");
                assert!(
                    at.size.height <= Points(20.0 * scale) + SLACK,
                    "{name} breaks in {width} at {scale}×: {at:?}"
                );
            }
        }
    }
}

#[test]
fn every_settings_control_shows_its_focus_ring_outside_it() {
    let mut found = Vec::new();
    for width in WIDTHS {
        for scale in [1.0, 2.25] {
            for (section, name) in SECTIONS {
                for other in [false, true] {
                    let mut page = Page::mount((section, other), width, scale, false);
                    found.extend(
                        page.hidden_rings()
                            .into_iter()
                            .map(|fault| format!("{name} in {width} at {scale}×: {fault}")),
                    );
                }
            }
            for (open, title) in [
                ("Clear…", "Clear Kumo’s chat?"),
                ("Delete…", "Delete everything in this profile?"),
            ] {
                let mut page = Page::mount((Section::Privacy, false), width, scale, false);
                page.press(open);
                let [_, body] = page.question(title);
                if page.takes_focus(body)
                    && let Some(fault) = page.ring_fault(body)
                {
                    found.push(format!("{title} in {width} at {scale}×: its text: {fault}"));
                }
                found.extend(
                    page.hidden_rings()
                        .into_iter()
                        .map(|fault| format!("{open} in {width} at {scale}×: {fault}")),
                );
            }
        }
    }
    assert!(
        found.is_empty(),
        "{} faults:\n{}",
        found.len(),
        found.join("\n")
    );
}

const LONG_NAME: &str = "Plan the spring trip to Lisbon with Grandma and the cousins";
const LONG_MODEL: &str = "Claude Opus 5.6 with extended thinking";

fn online(slot: SlotKey) -> Composer {
    Composer {
        online: true,
        chip: ChipShown {
            model: ModelShown::Model {
                name: LONG_MODEL.into(),
                effort: Some(Text::EffortXHigh),
            },
            ..ChipShown::default()
        },
        slot: Some((slot, Custody::default().pane())),
        ..Composer::default()
    }
}

/// A task that needs you, one whose delete `pending` says, and `open`.
fn tasks(pending: Pending, open: Opened) -> Cards {
    let card = |id, title: &str, pending| Card {
        id: ThreadId(id),
        title: title.into(),
        line: None,
        moved_ms: 0,
        pending,
    };
    Cards {
        groups: vec![
            (Group::NeedsYou, vec![card(3, LONG_NAME, Pending::None)]),
            (Group::Done, vec![card(4, "Clouds deck", pending)]),
        ],
        list: List::Ready,
        open,
        ..Cards::default()
    }
}

/// Every way `page` loses part of `sentence` or `buttons`, or squeezes the sentence.
fn lost(page: &Page, sentence: &str, buttons: &[&str], scale: f32) -> Vec<String> {
    let texts = page.texts();
    let of = |words: &str| {
        texts
            .iter()
            .find(|(.., text)| text == words)
            .map(|(_, at, _)| *at)
    };
    let Some(said) = of(sentence) else {
        return vec![format!("{sentence:?} takes no room")];
    };
    let window = Bounds::new(nsh_core::Point::default(), page.extent);
    let mut found = Vec::new();
    // "Sending", the longest word of these, takes seven letters.
    if !beside(said, window) || said.size.width < px(7.0 * 9.0 * scale) {
        found.push(format!("{sentence:?} at {said:?}"));
    }
    for words in buttons {
        let at = of(words).expect("the button shows");
        if !beside(at, window) || overlap(at, said) {
            found.push(format!("{words:?} at {at:?}, the sentence at {said:?}"));
        }
    }
    found
}

#[test]
fn a_sentence_and_its_buttons_stay_whole_at_any_text_size() {
    type Case = (
        &'static str,
        &'static [&'static str],
        f32,
        fn() -> AnyElement,
    );
    const REFUSED: &str = "Couldn't delete the task. It's still here; try again.";
    const ANSWERS: [&str; 2] = ["Not now", "Send and stop it"];
    let from_a_card = || {
        let state = ViewState::new();
        state.show_tasks(Cards {
            asking: Some(CardQuestion {
                thread: ThreadId(3),
                working: Some("Pricing notes".into()),
            }),
            ..tasks(Pending::None, Opened::Overview)
        });
        spawn(async move { state.tasks().answering.set(Some(ThreadId(3))) });
        on(Tab::Tasks, state)
    };
    let from_the_box = || {
        let state = chat(PageEventKind::User);
        state.composer(Composer {
            asking: Some(Asking {
                task: Some("Pricing notes".into()),
                offer: None,
            }),
            ..online(SlotKey::Kumo)
        });
        on(Tab::Chat, state)
    };
    let refused_on_the_board = || {
        let state = TasksState::fixture();
        state.show(tasks(Pending::DeleteFailed, Opened::Overview));
        tasks_view::content(state, || true, |_| ()).into_element()
    };
    let asks = "Pricing notes is working. Sending this stops it.";
    let cases: [Case; 3] = [
        (asks, &ANSWERS, 520.0, from_the_box),
        (asks, &ANSWERS, 520.0, from_a_card),
        (REFUSED, &["Try again"], 720.0, refused_on_the_board),
    ];
    let mut found = Vec::new();
    for (case, (sentence, buttons, width, made)) in cases.into_iter().enumerate() {
        for scale in [1.0, 1.5, 2.25] {
            for rtl in [false, true] {
                let page = scene(size(px(width), px(600.0)), scale, rtl, made);
                let lost = lost(&page, sentence, buttons, scale);
                found.extend(
                    lost.iter()
                        .map(|what| format!("{case} at {scale}×, rtl={rtl}: {what}")),
                );
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_long_name_is_cut_beside_its_buttons_at_any_text_size() {
    let chip = format!("{LONG_MODEL} · Extra high");
    let next = format!("Next: {LONG_NAME} ›");
    let mut found = Vec::new();
    for scale in [1.0, 1.5, 2.25] {
        for rtl in [false, true] {
            let panel = size(px(520.0), px(600.0));
            let page = scene(panel, scale, rtl, || {
                let state = chat(PageEventKind::User);
                state.composer(Composer {
                    working: true,
                    ..online(SlotKey::Task(ThreadId(4)))
                });
                let open = Opened::Task {
                    id: ThreadId(4),
                    title: LONG_NAME.into(),
                    group: Some(Group::Done),
                    stopped: None,
                    app: None,
                };
                state.show_tasks(tasks(Pending::None, open));
                on(Tab::Tasks, state)
            });
            let texts = page.texts();
            let of = |words: &str| {
                let shown = texts.iter().find(|(.., text)| text == words);
                shown.map(|(_, at, _)| *at).expect("it shows")
            };
            let window = Bounds::new(nsh_core::Point::default(), panel);
            for (name, button) in [
                (chip.as_str(), "Stop"),
                (next.as_str(), "All tasks"),
                (LONG_NAME, "Rename"),
            ] {
                let (at, beside_it) = (of(name), of(button));
                if !beside(at, window) || overlap(at, beside_it) {
                    found.push(format!(
                        "at {scale}×, rtl={rtl}: {name:?} at {at:?}, {button} at {beside_it:?}"
                    ));
                }
            }
            for name in [&chip, &next] {
                let heard = page.items.iter().any(|item| {
                    matches!(item, MountItem::ViewProps { props, .. }
                        if props.accessibility.label.as_deref() == Some(name.as_str()))
                });
                if !heard {
                    found.push(format!("a screen reader isn't told all of {name:?}"));
                }
            }
            let name = of(LONG_NAME);
            if name.size.height > px(2.0 * 26.0 * scale) {
                found.push(format!(
                    "at {scale}×, rtl={rtl}: {name:?} is over two lines"
                ));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The empty chat, as the pump's settings and voice state leave it, offers holding the keys only
/// while that would talk. They still open Chat, so they stay named for that. Mutations: ask only
/// whether the keys are heard in the greeting, or in the box.
#[test]
fn the_empty_chat_offers_hold_to_talk_only_while_it_would_talk() {
    use crate::platform::shell::tests::keys_when;
    use crate::platform::shortcut::{Section as Keys, heard_chord};
    use kumochi_protocol::message::{DockPosition, PartState};
    use nsh_core::element::global;

    let strings = catalog();
    let caps = strings.with_keys(
        Text::MessageTalkKeys,
        kumochi_shell_core::input::shortcut::DEFAULT,
    );
    let hold = strings.with_keys(
        Text::ChatGreetingHowto,
        kumochi_shell_core::input::shortcut::DEFAULT,
    );
    let typing = strings.get(Text::ChatGreetingTyping);
    for (hold_to_talk, speech_input, talks) in [
        (true, PartState::Ready, true),
        (false, PartState::Ready, false),
        (true, PartState::NotInstalled, false),
    ] {
        let keys: Keys = keys_when(hold_to_talk, speech_input);
        let page = scene(size(px(520.0), px(600.0)), 1.0, false, move || {
            global::<Keys>().set(keys);
            assert!(heard_chord().is_some(), "the keys still open Chat");
            let chat = history(&[]);
            let LinkEvent::Settings { mut view, .. } = settings_at(1, DockPosition::default())
            else {
                unreachable!()
            };
            view.main_thread = ThreadId(2);
            chat.fixture_update(|threads, _| threads.set_settings(view));
            let state = ViewState::with_chat(Conversation::new(chat), None);
            state.composer(online(SlotKey::Kumo));
            on(Tab::Chat, state)
        });
        let greeting = if talks { &hold } else { &typing };
        assert!(
            page.texts().iter().any(|(.., text)| text == greeting),
            "on {hold_to_talk}, {speech_input:?}: the greeting"
        );
        assert_eq!(
            page.items
                .iter()
                .any(|item| matches!(item, MountItem::ViewProps { props, .. }
                if props.accessibility.label.as_deref() == Some(caps.as_str()))),
            talks,
            "on {hold_to_talk}, {speech_input:?}: the keycaps"
        );
    }
}

/// The dock on a small display, where an empty box shows its talk keys beside the model chip: the
/// default chord, then a long one.
#[test]
fn the_talk_keys_stay_clear_of_the_model_chip_at_any_text_size() {
    use crate::platform::shortcut::{lose_keys_later, save_chord_now};
    use kumochi_protocol::message::ShortcutChord;
    use kumochi_shell_core::input::shortcut::DEFAULT;

    let long = ShortcutChord::new(0b1011_0100, None).expect("an allowed chord");
    let strings = catalog();
    let mut found = Vec::new();
    for chord in [DEFAULT, long] {
        let (caps, said) = (
            strings.keycaps(chord),
            strings.with_keys(Text::MessageTalkKeys, chord),
        );
        for scale in [1.0, 1.5, 2.25] {
            for rtl in [false, true] {
                let mut page = scene(size(px(403.0), px(184.0)), scale, rtl, || {
                    lose_keys_later();
                    let state = chat(PageEventKind::User);
                    state.composer(Composer {
                        chip: ChipShown::default(),
                        ..online(SlotKey::Kumo)
                    });
                    on(Tab::Chat, state)
                });
                save_chord_now(chord);
                page.settle();
                let at = format!("{caps:?} at {scale}×, rtl={rtl}");
                let texts = page.texts();
                let window = Bounds::new(nsh_core::Point::default(), page.extent);
                let chip = texts
                    .iter()
                    .find(|(.., text)| *text == strings.get(Text::ModelChoose))
                    .map(|(_, at, _)| *at);
                let keys: Vec<_> = texts
                    .iter()
                    .filter(|(.., text)| caps.contains(text))
                    .map(|(_, at, _)| *at)
                    .collect();
                if chip.is_none_or(|chip| chip.size.width < px(36.0 * scale)) {
                    found.push(format!("{at}: the chip's words at {chip:?}"));
                }
                if keys.len() != caps.len()
                    || keys.iter().any(|key| {
                        !beside(*key, window) || chip.is_some_and(|chip| overlap(*key, chip))
                    })
                {
                    found.push(format!(
                        "{at}: keys at {keys:?}, the chip's words at {chip:?}"
                    ));
                }
                let heard = page.items.iter().any(|item| {
                    matches!(item, MountItem::ViewProps { props, .. }
                        if props.accessibility.label.as_deref() == Some(said.as_str()))
                        || matches!(item, MountItem::AccessibilityLabel { label, .. }
                            if label.as_deref() == Some(said.as_str()))
                });
                if !heard {
                    found.push(format!("{at}: a screen reader isn't told {said:?}"));
                }
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Settings on one section at the text size `scale`, with what the shell shows changed under it.
struct Saving {
    page: Page,
    send: async_channel::Sender<Change>,
    prefs: Prefs,
    kept: SettingsView,
    /// Where each text and control was when the section opened.
    rest: BTreeMap<NodeId, (Points, String)>,
    faults: Vec<String>,
    at: String,
    clock: Clock,
    _time: ClockGuard,
}

impl Saving {
    fn open(section: Section, width: f32, scale: f32) -> Self {
        let custom = DockPosition::Along {
            edge: DockEdge::Top,
            permille: Permille::new(175).expect("within the span"),
        };
        let LinkEvent::Settings { view: kept, .. } = settings_at(1, custom) else {
            unreachable!("settings_at makes a settings event")
        };
        let mut prefs = Prefs::default();
        prefs.set_view(kept.clone(), Update::Unsolicited);
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        let (send, changes) = async_channel::unbounded();
        CHANGES.set(Some(changes));
        let mut saving = Self {
            page: Page::mount((section, false), width, scale, false),
            send,
            prefs,
            kept,
            rest: BTreeMap::new(),
            faults: Vec::new(),
            at: format!("{section:?} in {width} at {scale}×"),
            clock,
            _time: time,
        };
        saving.show_prefs();
        saving.rest = saving.places();
        saving
    }

    /// Every text and control on the page by where its top is, and the words of a text.
    fn places(&self) -> BTreeMap<NodeId, (Points, String)> {
        let controls = self.page.controls().into_iter();
        controls
            .map(|(id, at)| (id, (at.origin.y, "a control".to_owned())))
            .chain(
                self.page
                    .texts()
                    .into_iter()
                    .map(|(id, at, words)| (id, (at.origin.y, words))),
            )
            .collect()
    }

    fn show(&mut self, change: impl FnOnce(&mut Screen) + 'static) {
        self.send
            .try_send(Box::new(change))
            .expect("the page listens");
        self.page.settle();
    }

    fn show_prefs(&mut self) {
        let shown = GeneralDisplay::new(&self.prefs, &catalog(), QuitAction::Quit);
        self.show(move |screen| {
            let general = Arc::make_mut(&mut screen.general);
            *general = GeneralDisplay {
                login: general.login,
                taskbar: general.taskbar.take(),
                quit_warning: std::mem::take(&mut general.quit_warning),
                ..shown
            };
        });
    }

    /// Notes what is somewhere else than when the section opened. Words that changed, as a
    /// dropdown's pick does, may sit elsewhere in their control, which is checked itself.
    fn check(&mut self, when: &str) {
        let now = self.places();
        for (id, (was, words)) in &self.rest {
            if let Some((is, said)) = now.get(id)
                && said == words
                && (is.0 - was.0).abs() > SLACK.0
            {
                self.faults.push(format!(
                    "{}, {when}: {words:?} went from {} to {}",
                    self.at, was.0, is.0
                ));
            }
        }
    }

    fn wait(&mut self, ms: u64) {
        self.clock
            .advance_to(self.clock.now() + Duration::from_millis(ms));
        self.page.settle();
    }

    /// What the page says.
    fn words(&self) -> Vec<String> {
        let texts = self.page.texts().into_iter();
        texts.map(|(.., text)| text).collect()
    }

    /// The newest control that now has this role and name, and what screen readers hear of it.
    fn named(&self, role: AccessibilityRole, name: &str) -> (NodeId, &Accessibility) {
        let mut heard = HashSet::new();
        let mut props = self.page.items.iter().rev().filter_map(|item| match item {
            MountItem::ViewProps { id, props } if heard.insert(*id) => {
                Some((*id, &props.accessibility))
            }
            _ => None,
        });
        let found = props.find(|(_, a)| a.role == role && a.label.as_deref() == Some(name));
        found.unwrap_or_else(|| panic!("no {name:?}"))
    }

    /// Presses the control `id`, and gives what that asks of the model server.
    fn press_local(&mut self, id: NodeId) -> Vec<LocalPress> {
        let sent = SENT.take().expect("a mounted panel");
        while sent.try_recv().is_ok() {}
        self.page
            .core
            .component_event(id, EventKind::Press, &EventPayload::None);
        self.page.settle();
        let presses = std::iter::from_fn(|| sent.try_recv().ok())
            .filter_map(|event| match event {
                NativeEvent::Typing(TypingEvent::Settings(
                    _,
                    SettingsPress::Local { press, .. },
                )) => Some(press),
                _ => None,
            })
            .collect();
        SENT.set(Some(sent));
        presses
    }

    /// The keyboard focus comes to the control `id`.
    fn focus(&mut self, id: NodeId) {
        self.focus_event(id, state::FOCUSED, EventKind::Focus);
    }

    /// It leaves `id` for nothing else on the page.
    fn blur(&mut self, id: NodeId) {
        self.focus_event(id, 0, EventKind::Blur);
    }

    fn focus_event(&mut self, id: NodeId, states: u16, event: EventKind) {
        self.page.core.set_states(id, states);
        self.page
            .core
            .component_event(id, event, &EventPayload::None);
        self.page.core.run_frame(nsh_core::time::now());
        self.page.settle();
    }

    /// What screen readers hear of the control named `label` after its name.
    fn description(&self, label: &str) -> Option<String> {
        let mut props = self.page.items.iter().rev().filter_map(|item| match item {
            MountItem::ViewProps { props, .. } => Some(&props.accessibility),
            _ => None,
        });
        let control = props.find(|a| a.label.as_deref() == Some(label) && a.described_by.is_some());
        let control = control.unwrap_or_else(|| panic!("no {label:?}"));
        control.description.as_deref().map(str::to_owned)
    }

    /// Notes a page that doesn't say `words`, which for a save it does only once 200 ms are over.
    fn says(&mut self, words: &str) {
        if words == catalog().get(Text::SettingsSaving) {
            self.wait(199);
            if self.words().iter().any(|text| text == words) {
                self.faults.push(format!("{} says it early", self.at));
            }
            self.wait(1);
        }
        if !self.words().iter().any(|text| text == words) {
            self.faults
                .push(format!("{} doesn't say {words:?}", self.at));
        }
        self.check(words);
    }

    /// Makes `change`, which has the page say `words`.
    fn check_said(&mut self, words: &str, change: impl FnOnce(&mut Screen) + 'static) {
        self.show(change);
        self.says(words);
    }
}

const REFUSED: &str = "Not saved. Try again.";
const SAVING: &str = "Saving…";
const LONG_DEVICE: &str = "Microphone (2- Logitech StreamCam Pro Studio)";

/// Types, saves and refuses each text field of General.
fn fields_save(page: &mut Saving) {
    let inputs: Vec<_> = page
        .page
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::Input { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    let unsaved = |page: &Saving| {
        page.words()
            .iter()
            .filter(|text| *text == "Unsaved")
            .count()
    };
    page.says("Saved");
    assert_eq!(unsaved(page), 0);
    for field in [Field::Assistant, Field::User] {
        page.prefs.change(field, "Momo");
        page.show_prefs();
        assert_eq!(unsaved(page), 1);
        page.check("a name typed");
        for input in &inputs {
            page.page
                .core
                .component_event(*input, EventKind::Blur, &EventPayload::None);
        }
        page.page.settle();
        page.check("the focus gone");
        assert!(page.prefs.save(field, |_| true));
        page.show_prefs();
        page.says(SAVING);
        page.check("a name saving");
        page.prefs.error(ErrorKey::SettingsRefused.into());
        page.prefs.set_view(page.kept.clone(), Update::Answer);
        page.show_prefs();
        page.says(REFUSED);
        assert_ne!(page.prefs.value(field), "Momo", "the saved name is back");
        page.check("a name refused");
        page.prefs
            .change(field, "A name of more than 24 characters");
        page.prefs.save(field, |_| true);
        page.show_prefs();
        page.says("Use 24 characters or fewer.");
        page.check("a name too long");
        page.prefs.cancel(field);
    }
    page.prefs.change_help("Be brief.");
    assert!(page.prefs.save_help(|_| true));
    page.show_prefs();
    page.check("the help text saving");
    page.prefs.error(ErrorKey::SettingsRefused.into());
    page.prefs.set_view(page.kept.clone(), Update::Answer);
    page.show_prefs();
    page.check("the help text refused");
    page.prefs.cancel_help();
}

/// Puts the bar at a custom place with the longest hint, at a preset, and back.
fn bar_moves(page: &mut Saving) {
    for (place, hint) in [(None, Some(Text::BottomCenter)), (Some(0), None)] {
        page.show(move |s| {
            let general = Arc::make_mut(&mut s.general);
            (general.position, general.nearest_position) = (place, hint);
        });
        page.check("the bar at another place");
    }
    page.show_prefs();
}

/// Picks each microphone there is: a short name, one too long for the row, and the system's own.
fn microphone_moves(page: &mut Saving) {
    for (place, words) in [
        (Some(0), "USB"),
        (Some(1), LONG_DEVICE),
        (None, "System default"),
    ] {
        page.show(move |s| {
            let mic = &mut Arc::make_mut(s.voice.as_mut().expect("offered")).microphone;
            let name = |id: &str, name: &str| MicrophoneDevice {
                id: MicrophoneId::new(id).expect("a valid id"),
                name: name.to_owned(),
            };
            let devices = [name("usb", "USB"), name("long", LONG_DEVICE)];
            mic.selected = place.map(|place: usize| devices[place].id.clone());
            mic.observed = Observation::Available {
                devices: Arc::new(devices),
                access: MicrophoneAccess::Allowed,
            };
        });
        page.says(words);
    }
}

/// Saves and refuses every setting of Voice, on the page with the other languages' rows if given.
fn voice_saves(page: &mut Saving, with_languages: Option<VoiceDisplay>) {
    let languages = with_languages.is_some();
    if let Some(voice) = with_languages {
        page.show(|s| s.voice = Some(Arc::new(voice)));
        page.rest = page.places();
    }
    for (words, pending, error, idle) in [
        (SAVING, true, None, SttUnload::Kept),
        (
            REFUSED,
            false,
            Some(ErrorKey::SettingsRefused.into()),
            SttUnload::Kept,
        ),
        ("After 15 minutes", false, None, SttUnload::After15Min),
    ] {
        page.check_said(words, move |s| {
            let voice = Arc::make_mut(s.voice.as_mut().expect("offered"));
            voice.saves(Preference {
                choice: Some(idle),
                pending,
                error,
                ..Preference::default()
            });
        });
        let saving = page.words().iter().filter(|text| *text == SAVING).count();
        let rows = 4 + usize::from(languages);
        assert_eq!(saving, if pending { rows } else { 0 }, "every row of Voice");
    }
    microphone_moves(page);
    if languages {
        page.check_said(&catalog().get(Text::VoiceLanguageHelp), |s| {
            let voice = Arc::make_mut(s.voice.as_mut().expect("offered"));
            voice.languages.as_mut().expect("offered").voice_missing = false;
        });
    }
}

/// A save answered within 200 ms never shows, neither over the help nor over an earlier refusal,
/// which goes only with the answer. A refusal shows at once.
#[test]
fn a_quick_save_changes_no_words() {
    let warning = |pending, refused: bool| {
        move |s: &mut Screen| {
            let warning = &mut Arc::make_mut(&mut s.general).quit_warning;
            warning.pending = pending;
            warning.error = refused.then(|| ErrorKey::SettingsRefused.into());
        }
    };
    let mut page = Saving::open(Section::General, 520.0, 1.0);
    let rest = page.words();
    page.show(warning(true, false));
    page.wait(199);
    assert_eq!(page.words(), rest, "a save's first moments");
    page.show(warning(false, false));
    page.wait(1000);
    assert_eq!(page.words(), rest, "its answer drops the wait");
    page.show(warning(false, true));
    let refused = page.words();
    assert!(refused.iter().any(|text| text == REFUSED));
    let help = catalog().get(Text::SettingsWorkingQuitWarningHelp);
    assert!(
        !refused.contains(&help),
        "the refusal takes the help's place"
    );
    page.show(warning(true, false));
    page.wait(199);
    assert_eq!(page.words(), refused, "the next save's first moments");
    page.show(warning(false, false));
    assert_eq!(page.words(), rest, "the help is back");
}

/// What screen readers hear of a control after its name is what its row shows, without the help the
/// status stands in for, and a refusal is the setting's own reason, whole.
#[test]
fn a_control_is_described_by_its_status_alone() {
    let error = || Some(UserError::from(ErrorKey::ConfigUnreadable));
    let whole = catalog().error(&error().expect("a reason"));
    let mut page = Saving::open(Section::General, 520.0, 1.0);
    let warning = catalog().get(Text::SettingsWorkingQuitWarning);
    let help = catalog().get(Text::SettingsWorkingQuitWarningHelp);
    assert_eq!(page.description(&warning), Some(help.clone()));
    page.show(|s| Arc::make_mut(&mut s.general).quit_warning.pending = true);
    page.says(SAVING);
    assert_eq!(page.description(&warning).as_deref(), Some(SAVING));
    page.show(move |s| {
        let general = Arc::make_mut(&mut s.general);
        (general.quit_warning.pending, general.quit_warning.error) = (false, error());
        general.rate_error = error();
    });
    assert_eq!(page.description(&warning), Some(whole.clone()));
    let rate = catalog().get(Text::AppearanceKumoRate);
    assert_eq!(page.description(&rate), Some(whole.clone()));
    page.show(|s| Arc::make_mut(&mut s.general).quit_warning.error = None);
    assert_eq!(page.description(&warning), Some(help));

    let mut page = Saving::open(Section::Voice, 520.0, 1.0);
    page.show(move |s| {
        let voice = Arc::make_mut(s.voice.as_mut().expect("offered"));
        voice.microphone.refused = error();
    });
    let microphone = catalog().get(Text::VoiceMicrophone);
    assert_eq!(page.description(&microphone), Some(whole));
}

#[test]
fn the_kumo_rate_picker_takes_a_keyboard_choice_and_keeps_its_place_if_refused() {
    check_rate_picker(["Kumo’s frame rate", "Balanced", SAVING, REFUSED]);
}

#[test]
fn the_spanish_rate_picker_does_the_same() {
    crate::words::in_spanish(|| {
        check_rate_picker([
            "Fotogramas de Kumo",
            "Equilibrado",
            "Guardando…",
            "No se guardó. Reintenta.",
        ]);
    });
}

fn check_rate_picker([label, current, saving, refused]: [&str; 4]) {
    use kumochi_protocol::message::KumoRate;
    use kumochi_shell_core::settings::AppearanceChange;

    let mut page = Saving::open(Section::General, 426.0, 2.25);
    let (trigger, heard) = page.named(AccessibilityRole::Combobox, label);
    assert_eq!(
        heard.value.as_ref().and_then(|v| v.text.as_deref()),
        Some(current)
    );
    assert!(page.page.takes_focus(trigger));
    let sent = SENT.take().expect("the mounted panel");
    choose_bar_position(
        &mut page.page.core,
        &mut page.page.items,
        trigger,
        nsh_core::platform::Os::Windows,
        &["down", "down", "enter"],
    );
    page.page.settle();
    let picks: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter_map(|event| match event {
            NativeEvent::Typing(TypingEvent::Settings(
                _,
                SettingsPress::Appearance { change, .. },
            )) => Some(change),
            _ => None,
        })
        .collect();
    assert_eq!(picks, [AppearanceChange::KumoRate(KumoRate::Uncapped)]);
    page.check_said(saving, |s| s.appearance_saving.kumo_rate = true);
    assert!(
        page.named(AccessibilityRole::Combobox, label)
            .1
            .state
            .disabled
    );
    page.check_said(refused, |s| {
        s.appearance_saving.kumo_rate = false;
        s.appearance_error.kumo_rate = true;
    });
    let (same, heard) = page.named(AccessibilityRole::Combobox, label);
    assert_eq!(trigger, same);
    assert_eq!(
        heard.value.as_ref().and_then(|v| v.text.as_deref()),
        Some(current)
    );
    assert!(!heard.state.disabled);
    assert_eq!(page.faults, [""; 0]);
}

/// Max frame rate says what it limits and what that comes to, apart from Kumo's own rate, and a
/// pick by keyboard asks for that cap.
#[test]
fn max_frame_rate_says_it_limits_drawings_and_takes_a_pick_by_keyboard() {
    const HELP: &str = "Limits how fast drawings on your screen animate. Kumo has his own setting.";
    let mut page = Saving::open(Section::General, 920.0, 1.0);
    let label = catalog().get(Text::MaxFrameRate);
    for words in [
        label.as_str(),
        HELP,
        "Drawing at 60 frames a second on this display.",
        &catalog().get(Text::AppearanceKumoRate),
    ] {
        page.says(words);
    }
    assert_eq!(page.faults, [""; 0]);
    let said = page.description(&label).expect("described");
    assert!(said.contains(HELP), "{said}");

    let sent = SENT.take().expect("a mounted panel");
    while sent.try_recv().is_ok() {}
    let (trigger, _) = page.named(AccessibilityRole::Combobox, &label);
    assert!(page.page.takes_focus(trigger));
    let mut items = std::mem::take(&mut page.page.items);
    choose_bar_position(
        &mut page.page.core,
        &mut items,
        trigger,
        nsh_core::platform::Os::Windows,
        &["down", "down", "enter"],
    );
    page.page.items = items;
    page.page.settle();
    let presses: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter_map(|event| match event {
            NativeEvent::Typing(TypingEvent::Settings(_, SettingsPress::General { press, .. })) => {
                Some(press)
            }
            _ => None,
        })
        .collect();
    let thirty = MaxFrameRate::cap(30).expect("a cap");
    assert_eq!(presses, [GeneralPress::FrameRate(thirty)]);
}

/// A dock that didn't move is said under Bar position, whole at any size.
#[test]
fn bar_position_says_the_dock_didn_t_move() {
    let words = catalog().get(Text::SettingsPositionUnavailable);
    for (width, scale) in [(426.0, 2.25), (520.0, 2.25), (520.0, 1.0)] {
        let mut page = Saving::open(Section::General, width, scale);
        page.show(|s| Arc::make_mut(&mut s.general).position_failed = true);
        page.says(&words);
        let bar = catalog().get(Text::SettingsBarPosition);
        assert_eq!(page.description(&bar).as_deref(), Some(words.as_str()));
        assert_eq!(page.faults, [""; 0]);
    }
}

/// Presses `keys` as the window's keymap takes them, `editing` a text field or not, and says whether
/// a section took the focus.
#[expect(clippy::fn_params_excessive_bools, reason = "as the keymap asks")]
fn chord(page: &mut Page, keys: &str, editing: bool) -> bool {
    let map = page.items.iter().rev().find_map(|item| match item {
        MountItem::Keymap(map) => Some(Arc::clone(map)),
        _ => None,
    });
    let stroke = Keystroke::parse(keys, nsh_core::platform::Os::Windows).expect("a key");
    let binding = map
        .and_then(|map| {
            map.find_at(ROOT_ID, stroke, editing, !editing, false)
                .fired()
        })
        .unwrap_or_else(|| panic!("{keys} is bound"));
    let before = page.items.len();
    assert!(page.core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(f64::from(binding)))
    ));
    page.settle();
    page.items[before..].iter().any(|item| {
        matches!(
            item,
            MountItem::Command {
                command: Command::Focus,
                ..
            }
        )
    })
}

/// Behind a question, Settings' own or the working task's in its own window, Ctrl+Tab leaves
/// Settings where it is.
#[test]
fn ctrl_tab_changes_nothing_behind_a_question() {
    let mut page = Page::mount((Section::Privacy, false), 520.0, 1.0, false);
    page.press("Clear…");
    page.question("Clear Kumo’s chat?");
    let privacy = tab_node(&page.items, "Privacy");
    for editing in [false, true] {
        assert!(!chord(&mut page, "ctrl+tab", editing), "{editing}");
    }
    assert_eq!(tab_node(&page.items, "Privacy"), privacy);
    page.question("Clear Kumo’s chat?");

    let mut page = Saving::open(Section::General, 920.0, 1.0);
    page.show(|s| Arc::make_mut(&mut s.general).quit_action = QuitAction::Pending);
    assert!(!chord(&mut page.page, "ctrl+tab", false));
    page.show(|s| Arc::make_mut(&mut s.general).quit_action = QuitAction::Quit);
    assert!(chord(&mut page.page, "ctrl+tab", false), "answered");
}

/// General's text box named `label`.
fn draft_box(page: &Saving, label: Text) -> NodeId {
    let label = catalog().with_names(label, "Kumo");
    let items = &page.page.items;
    let named = |of: NodeId| {
        items.iter().any(|item| {
            matches!(item, MountItem::ViewProps { id, props }
                if *id == of && props.accessibility.label.as_deref() == Some(label.as_str()))
        })
    };
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, .. } if named(*id) => Some(*id),
            _ => None,
        })
        .expect("the box")
}

/// Takes the focus to `field` and types `text` there.
fn type_in(page: &mut Page, field: NodeId, text: &str) {
    let core = &mut page.core;
    core.set_states(field, state::FOCUSED);
    assert!(core.component_event(field, EventKind::Focus, &EventPayload::None));
    core.input_changed(field, text, 1);
    let stamp = core.input_stamp(field);
    assert!(core.component_event(
        field,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: text.into(),
            count: 1,
            stamp,
            splice: None,
        }
    ));
    page.settle();
}

/// The drafts the shell was asked to save, of what it was asked.
fn saves(asked: impl Iterator<Item = NativeEvent>) -> Vec<GeneralPress> {
    asked
        .filter_map(|event| match event {
            NativeEvent::Typing(TypingEvent::Settings(
                _,
                SettingsPress::General {
                    press:
                        press @ (GeneralPress::Name(_, NameInput::Save)
                        | GeneralPress::Help(HelpInput::Save)),
                    ..
                },
            )) => Some(press),
            _ => None,
        })
        .collect()
}

/// Ctrl+Tab from a text field leaves General and saves that field's draft, as a click away does.
#[test]
fn ctrl_tab_leaves_a_text_field_and_saves_its_draft() {
    for (keys, label, save) in [
        (
            "ctrl+tab",
            Text::UserName,
            GeneralPress::Name(Field::User, NameInput::Save),
        ),
        (
            "ctrl+shift+tab",
            Text::SettingsHelpInstructions,
            GeneralPress::Help(HelpInput::Save),
        ),
    ] {
        let mut page = Saving::open(Section::General, 920.0, 1.0);
        let field = draft_box(&page, label);
        type_in(&mut page.page, field, "Sam");
        let sent = SENT.take().expect("a mounted panel");
        while sent.try_recv().is_ok() {}
        assert!(chord(&mut page.page, keys, true), "{keys}");
        let asked = std::iter::from_fn(|| sent.try_recv().ok());
        assert_eq!(saves(asked), [save], "{keys}");
    }
}

/// A draft left behind, such as one the save refused, isn't sent again by leaving from elsewhere.
#[test]
fn ctrl_tab_from_another_control_saves_no_draft() {
    let mut page = Saving::open(Section::General, 920.0, 1.0);
    let field = draft_box(&page, Text::SettingsHelpInstructions);
    type_in(&mut page.page, field, "Be brief.");
    let none = EventPayload::None;
    page.page.core.set_states(field, 0);
    assert!(
        page.page
            .core
            .component_event(field, EventKind::Blur, &none)
    );
    let bar = catalog().get(Text::SettingsBarPosition);
    let (dropdown, _) = page.named(AccessibilityRole::Combobox, &bar);
    assert!(
        page.page
            .core
            .component_event(dropdown, EventKind::Focus, &none)
    );
    page.page.settle();
    let sent = SENT.take().expect("a mounted panel");
    while sent.try_recv().is_ok() {}
    assert!(chord(&mut page.page, "ctrl+tab", false));
    assert_eq!(saves(std::iter::from_fn(|| sent.try_recv().ok())), []);
}

/// What the taskbar last did stays said until the next save shows, so its row doesn't change
/// height for a save's first moments.
#[test]
fn a_taskbar_notice_stays_until_a_save_shows() {
    const NOTICE: &str = "Couldn't confirm the taskbar change.";
    for (width, scale) in [(426.0, 2.25), (520.0, 2.25), (520.0, 1.0)] {
        let taskbar = |change: fn(&mut TaskbarDisplay)| {
            move |s: &mut Screen| {
                let general = Arc::make_mut(&mut s.general);
                change(general.taskbar.as_mut().expect("offered"));
            }
        };
        let mut page = Saving::open(Section::General, width, scale);
        page.show(taskbar(|t| t.notice = Some(Text::TaskbarUnconfirmed)));
        page.says(NOTICE);
        page.faults.clear();
        page.rest = page.places();
        page.show(taskbar(|t| t.saving = true));
        page.says(NOTICE);
        page.says(SAVING);
        page.show(taskbar(|t| t.saving = false));
        page.says(NOTICE);
        assert_eq!(page.faults, [""; 0]);
    }
}

/// A refusal shows in a few words, with the reason whole for screen readers.
#[test]
fn a_refusal_shows_short_and_reads_whole() {
    for error in [ErrorKey::SettingsRefused, ErrorKey::ConfigUnreadable] {
        let error = error.into();
        let whole = catalog().error(&error);
        let mut page = Saving::open(Section::General, 426.0, 2.25);
        page.show(move |s| Arc::make_mut(&mut s.general).quit_warning.error = Some(error));
        page.says(REFUSED);
        assert_eq!(page.faults, [""; 0]);
        assert!(!page.words().contains(&whole));
        assert!(page.page.items.iter().any(|item| matches!(
            item,
            MountItem::Text { text, .. } if text.text == whole
        )));
    }
}

/// At the usual text size the room a row keeps for its save is no taller than what it says at
/// rest, so nothing on the page shows an empty line. The tests' letters are wider than the app's,
/// so 560 stands for the panel's usual 520.
#[test]
fn no_row_keeps_an_empty_line_at_rest() {
    let mut found = Vec::new();
    for width in [560.0, 920.0] {
        for section in [Section::General, Section::Privacy, Section::Voice] {
            let page = Saving::open(section, width, 1.0).page;
            let (hidden, texts) = (page.invisible(), page.texts());
            let mut rows = BTreeSet::new();
            for item in &page.items {
                let MountItem::Text { id, text, .. } = item else {
                    continue;
                };
                if !hidden.contains(id) || text.text != REFUSED {
                    continue;
                }
                let path = path_from_root(&page.items, *id);
                let row = path[path.len() - 2];
                rows.insert(row);
                let bottom = |at: Bounds<Points>| at.origin.y.0 + at.size.height.0;
                let said = texts
                    .iter()
                    .filter(|(id, ..)| path_from_root(&page.items, *id).contains(&row));
                let words = said.clone().map(|(_, at, _)| bottom(*at));
                let empty = bottom(page.bounds(row).expect("laid out")) - words.fold(0.0, f32::max);
                if empty > SLACK.0 {
                    let said: Vec<_> = said.map(|(.., words)| words).collect();
                    found.push(format!("{section:?} in {width}: {empty} under {said:?}"));
                }
            }
            let expected = match section {
                Section::General => 9,
                Section::Voice => 4,
                _ => 1,
            };
            assert_eq!(rows.len(), expected, "{section:?} rows that save");
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The sign-in and taskbar rows say what they do, or in the same line what the system says of
/// them, whole: only a save's own refusal is shortened.
#[test]
fn the_system_s_own_state_takes_the_description_s_line() {
    let help = catalog().with_app(Text::SettingsOpenAtLoginHelp);
    let taskbar = catalog().get(Text::SettingsTaskbarHelp);
    let mut page = Saving::open(Section::General, 920.0, 1.0);
    page.says(&help);
    page.says(&taskbar);
    page.show(|s| {
        let general = Arc::make_mut(&mut s.general);
        general.login.state = Some(LoginState::OffInStartupApps);
        general.taskbar.as_mut().expect("offered").notice = Some(Text::TaskbarAddFailed);
    });
    page.says(&catalog().get(Os::WORDS.held));
    page.says("Couldn't add to the taskbar.");
    let words = page.words();
    for gone in [help.as_str(), &taskbar, REFUSED] {
        assert!(!words.iter().any(|text| text == gone), "{gone}");
    }
    assert_eq!(page.faults, [""; 0]);
}

/// Whatever a save is doing, no row of Settings moves: not while it waits, not once it is kept or
/// refused, and not when a field loses the focus.
#[test]
fn no_row_moves_while_a_setting_saves_or_is_refused() {
    let refused = || Some(ErrorKey::SettingsRefused.into());
    let mut found = Vec::new();
    for (width, scale) in [
        (426.0, 1.0),
        (426.0, 2.25),
        (520.0, 1.0),
        (520.0, 2.25),
        (920.0, 1.0),
    ] {
        let mut page = Saving::open(Section::General, width, scale);
        bar_moves(&mut page);
        fields_save(&mut page);
        assert!(
            page.prefs
                .send_dock_position(DockPosition::TopLeft, |_| true)
        );
        page.show_prefs();
        page.check("a bar position saving");
        page.says(SAVING);
        page.prefs.error(ErrorKey::SettingsRefused.into());
        page.prefs.set_view(page.kept.clone(), Update::Answer);
        page.show_prefs();
        page.says("Custom position");
        page.says(REFUSED);
        page.check("a bar position refused");
        page.prefs.clear_notice();
        page.show_prefs();
        page.check_said(SAVING, |s| s.appearance_saving.kumo_rate = true);
        page.check_said(REFUSED, |s| {
            s.appearance_saving.kumo_rate = false;
            s.appearance_error.kumo_rate = true;
        });
        page.show(|s| s.appearance_error.kumo_rate = false);
        page.check_said(SAVING, |s| {
            Arc::make_mut(&mut s.general).quit_warning.pending = true;
        });
        page.check_said(REFUSED, move |s| {
            let general = Arc::make_mut(&mut s.general);
            general.quit_warning.pending = false;
            general.quit_warning.error = refused();
        });
        page.show(|s| Arc::make_mut(&mut s.general).quit_warning.error = None);
        page.check_said(REFUSED, move |s| {
            let taskbar = Arc::make_mut(&mut s.general)
                .taskbar
                .as_mut()
                .expect("offered");
            taskbar.save_notice = refused().map(TaskbarSaveNotice::Refused);
        });
        page.show(|s| {
            let general = Arc::make_mut(&mut s.general);
            general.taskbar.as_mut().expect("offered").save_notice = None;
            general.login.busy = Some(LoginBusy::Changing);
        });
        page.says(SAVING);
        page.check("the sign-in entry changing");
        page.check_said(&catalog().get(Os::WORDS.refused), |s| {
            let login = &mut Arc::make_mut(&mut s.general).login;
            (login.busy, login.refused) = (None, true);
        });
        found.append(&mut page.faults);

        let mut page = Saving::open(Section::Privacy, width, scale);
        page.check_said(SAVING, |s| {
            Arc::make_mut(&mut s.privacy).show_screen.pending = true;
        });
        page.check_said(REFUSED, move |s| {
            let screen = &mut Arc::make_mut(&mut s.privacy).show_screen;
            screen.pending = false;
            screen.error = refused();
        });
        found.append(&mut page.faults);

        for shown in [
            None,
            Some(VoiceDisplay::with_languages()),
            Some(VoiceDisplay::with_every_voice()),
        ] {
            let mut page = Saving::open(Section::Voice, width, scale);
            voice_saves(&mut page, shown);
            found.append(&mut page.faults);
        }
    }
    assert!(
        found.is_empty(),
        "{} faults:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// Each model says what is written under it, which for one that can't be picked is why.
#[test]
fn a_screen_reader_hears_the_notes_under_a_local_model() {
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    page.show(|s| s.local = Some(Arc::new(local_server(None))));
    for (row, notes) in
        local_rows(None)
            .iter()
            .zip([None, Some(Text::LocalTextOnly), Some(Text::LocalRemote)])
    {
        let (_, radio) = page.named(AccessibilityRole::Radio, row.name.as_str());
        assert_eq!(
            radio.description.as_deref().unwrap_or_default(),
            notes.map_or_else(String::new, |text| catalog().get(text))
        );
        assert_eq!(radio.state.disabled, row.blocked);
    }
}

/// A model keeps its radio, and so the focus, when it's picked, when the list changes order and when
/// a saved model that was no longer listed goes.
#[test]
fn a_local_model_keeps_its_radio_while_it_is_listed() {
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    let gone = LocalModelId::new("gone:1b").expect("an id");
    let mut before = local_server(None);
    let mut missing = before.rows[0].clone();
    (missing.model, missing.name) = (gone.clone(), gone.shown());
    before.rows[0].chosen = false;
    before.rows.insert(0, missing);
    before.saved.as_mut().expect("saved").model = gone;
    page.show(move |s| s.local = Some(Arc::new(before)));
    let (radio, _) = page.named(AccessibilityRole::Radio, "gemma4:12b");
    let model = LocalModelId::new("gemma4:12b").expect("an id");
    let pick = LocalPress::Pick(local_address(), model);
    assert_eq!(page.press_local(radio), [pick]);
    let mut after = local_server(None);
    after.rows.reverse();
    page.show(move |s| s.local = Some(Arc::new(after)));
    let (same, now) = page.named(AccessibilityRole::Radio, "gemma4:12b");
    assert_eq!((same, now.state.checked), (radio, Some(Checked::True)));
}

/// Someone on a model's radio stays there when its notes change, when the server's list first arrives
/// and moves it to the suggested models, and when it can no longer be picked. A press on it then asks
/// nothing, its name says so, and it's disabled once the focus leaves, since the system takes the focus
/// from a disabled control. Mutations: know a row by its notes; give each list its own rows; disable it
/// at once; name it the same throughout.
#[test]
fn a_focused_local_model_keeps_its_radio() {
    let show = |page: &mut Saving, chosen, notes: &[Text]| {
        let mut row = local_rows(chosen).remove(0);
        (row.notes, row.blocked) = (notes.to_vec(), notes.contains(&Text::LocalRemote));
        page.show(move |s| {
            s.local = Some(Arc::new(LocalSection {
                rows: vec![row],
                ..local_server(None)
            }));
        });
    };
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    show(&mut page, None, &[]);
    let radio = page.named(AccessibilityRole::Radio, "gemma4:12b").0;
    page.focus(radio);
    for notes in [&[Text::LocalTextOnly][..], &[Text::LocalRemote], &[]] {
        show(&mut page, None, notes);
        let name = if notes.contains(&Text::LocalRemote) {
            "gemma4:12b, unavailable"
        } else {
            "gemma4:12b"
        };
        let (same, now) = page.named(AccessibilityRole::Radio, name);
        assert_eq!((same, now.state.disabled), (radio, false), "{notes:?}");
        let said = now.description.as_deref().unwrap_or_default();
        assert_eq!(
            said,
            notes
                .first()
                .map_or(String::new(), |text| catalog().get(*text))
        );
        let words = page.words();
        assert!(
            notes
                .iter()
                .all(|text| words.contains(&catalog().get(*text)))
        );
        let asks = usize::from(!notes.contains(&Text::LocalRemote));
        assert_eq!(page.press_local(radio).len(), asks, "{notes:?}");
    }
    show(&mut page, None, &[Text::LocalRemote]);
    page.blur(radio);
    let (same, now) = page.named(AccessibilityRole::Radio, "gemma4:12b");
    assert_eq!((same, now.state.disabled), (radio, true));

    show(&mut page, Some(0), &[]);
    page.focus(radio);
    let best = "Gemma 4 12B · Recommended";
    for suggested in [true, false] {
        page.show(move |s| {
            let mut local = local_server(None);
            if suggested {
                local.suggested = vec![LocalSuggestion {
                    tier: LocalTier::Balanced,
                    best: true,
                    memory: Memory::Graphics(11 << 30),
                    row: Some(local.rows.remove(0)),
                }];
            }
            s.local = Some(Arc::new(local));
        });
        let name = if suggested { best } else { "gemma4:12b" };
        let (same, now) = page.named(AccessibilityRole::Radio, name);
        assert_eq!((same, now.state.checked), (radio, Some(Checked::True)));
    }
}

/// A saved model that has the focus is scrolled to when the server's list arrives and puts it last, and
/// one without the focus moves nothing. Mutations: don't scroll; scroll without the focus.
#[test]
fn a_focused_local_model_stays_in_view_as_the_list_arrives() {
    for focused in [true, false] {
        let mut page = Saving::open(Section::Models, 520.0, 1.0);
        let saved = local_rows(Some(0)).remove(0);
        let mut rows: Vec<_> = (0..24)
            .map(|place| {
                let id = LocalModelId::new(&format!("other:{place}b")).expect("an id");
                LocalRow {
                    name: id.shown(),
                    model: id,
                    chosen: false,
                    ..saved.clone()
                }
            })
            .collect();
        rows.push(saved.clone());
        let show = |page: &mut Saving, rows| {
            page.show(move |s| {
                s.local = Some(Arc::new(LocalSection {
                    rows,
                    ..local_server(None)
                }));
            });
        };
        show(&mut page, vec![saved]);
        let radio = page.named(AccessibilityRole::Radio, "gemma4:12b").0;
        if focused {
            page.focus(radio);
        }
        let before = page.page.items.len();
        show(&mut page, rows);
        let section = page.page.scrolls()[1];
        let scrolled: Vec<_> = page.page.items[before..]
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::ScrollTo { y, .. },
                } if *id == section => Some(*y),
                _ => None,
            })
            .collect();
        if !focused {
            assert_eq!(scrolled, []);
            continue;
        }
        let [to] = scrolled[..] else {
            panic!("one scroll: {scrolled:?}")
        };
        let view = page.page.bounds(section).expect("the section");
        let shown = page.page.bounds(radio).expect("the radio");
        assert!(shown.bottom() > view.bottom(), "it left the view");
        assert!(
            shown.origin.y - to >= view.origin.y && shown.bottom() - to <= view.bottom(),
            "{shown:?} less {to:?} in {view:?}"
        );
    }
}

#[test]
fn privacy_names_the_saved_screenshot_recipient_only_while_allowed() {
    let mut page = Saving::open(Section::Privacy, 520.0, 1.0);
    for allowed in [false, true, false] {
        page.show(move |s| {
            let mut local = local_server(None);
            let saved = local.saved.as_mut().expect("saved");
            saved.pictures = allowed;
            saved.model = LocalModelId::new("C:\\private\\mine.gguf").expect("id");
            s.local = Some(Arc::new(local));
        });
        let shown = page.words().join("\n");
        assert_eq!(shown.contains("mine.gguf"), allowed);
        assert_eq!(shown.contains("127.0.0.1:11434"), allowed);
        assert_eq!(shown.contains("keep them or pass them on"), allowed);
        assert!(!shown.contains("private") && !shown.contains("nowhere else"));
    }
}

/// The buttons of Privacy stay mounted, and so keep the focus, while the words of their rows change
/// and while anything else in the shell does. Mutation: read the screen where a button is made.
#[test]
fn privacys_buttons_stay_while_their_rows_say_something_else() {
    type Shown = fn(&mut Screen);

    let mut page = Saving::open(Section::Privacy, 520.0, 1.0);
    page.show(|s| (s.status, s.assistant) = (EraseStatus::Available, "Kumo".to_owned()));
    let buttons = |page: &Saving| {
        let title = |text| catalog().with_names(text, "Kumo");
        [
            (title(Text::ClearChatTitle), Text::ClearChatOpen),
            (title(Text::EraseTitle), Text::EraseOpen),
            (title(Text::PrivacyFiles), Text::PrivacyOpenFolder),
        ]
        .map(|(row, button)| {
            let name = format!("{row}, {}", catalog().get(button));
            page.named(AccessibilityRole::Button, &name).0
        })
    };
    let mounted = buttons(&page);
    let changes: [(Shown, Option<Text>); 4] = [
        (|s| s.appearance_error.kumo_rate = true, None),
        (
            |s| Arc::make_mut(&mut s.privacy).folder_failed = true,
            Some(Text::PrivacyFolderFailed),
        ),
        (
            |s| Arc::make_mut(&mut s.privacy).clear_said = Some(Text::ClearChatRemnantsStay),
            Some(Text::ClearChatRemnantsStay),
        ),
        (
            |s| s.status = EraseStatus::NotSent(NotSent::Unsent),
            Some(Text::EraseUnsent),
        ),
    ];
    for (change, says) in changes {
        page.show(change);
        assert_eq!(buttons(&page), mounted, "{says:?}");
        if let Some(says) = says {
            let says = catalog().with_names(says, "Kumo");
            assert!(page.words().contains(&says), "{says}");
        }
    }
}

#[test]
fn a_model_focus_ring_clears_the_other_models_heading() {
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
        let mut page = Saving::open(Section::Models, 520.0, scale);
        page.show(|s| {
            let mut local = local_server(None);
            local.suggested.push(LocalSuggestion {
                tier: LocalTier::Light,
                best: false,
                memory: Memory::Unknown,
                row: Some(local.rows.remove(1)),
            });
            s.local = Some(Arc::new(local));
        });
        page.page
            .core
            .set_input_modality(nsh_core::platform::InputModality::Keyboard);
        let unknown = catalog().with_app(Text::LocalMemoryUnknown);
        for (name, above) in [
            ("LFM3-VL 2B · Lighter", unknown.as_str()),
            ("gemma4:12b", "Other models"),
        ] {
            let (radio, _) = page.named(AccessibilityRole::Radio, name);
            page.focus(radio);
            let (_, heading, _) = page
                .page
                .texts()
                .into_iter()
                .find(|(_, _, text)| text == above)
                .unwrap();
            let ring = page.page.bounds(radio).unwrap().top() - px(RING_REACH);
            assert!(
                ring >= heading.bottom(),
                "{scale}×: {ring:?} over {heading:?}"
            );
        }
    }
}

#[test]
fn an_older_ollama_needs_an_update_only_for_downloads() {
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    page.show(|s| {
        let mut local = local_server(Some(LocalStatus::Text(Text::LocalReady)));
        local.ollama = Some(kumochi_protocol::message::OllamaCatalog::Old);
        s.local = Some(Arc::new(local));
    });
    let words = page.words();
    assert!(words.contains(&catalog().get(Text::LocalReady)));
    assert!(!words.contains(&catalog().get(Text::OllamaUpdate)));
    assert!(
        words
            .iter()
            .any(|s| s == "Update Ollama to download models here.")
    );
}

impl Saving {
    fn show_local(&mut self) {
        let local = self.prefs.local_section();
        self.show(move |s| s.local = Some(Arc::new(local)));
    }

    fn send_local(&mut self, press: LocalPress) {
        use kumochi_protocol::message::Incarnation;
        use kumochi_shell_core::link::{LinkHandle, Session};
        use kumochi_shell_core::settings::Save;

        let mut link = LinkHandle::detached();
        let _heard = link.record_controls();
        let session = Session::detached(1, Incarnation(1));
        let save = self
            .prefs
            .apply_save(Save::Local(press), Some((&link, &session)));
        assert_eq!(save.result, Ok(true));
        self.show_local();
    }

    fn list_ollama(&mut self, state: kumochi_protocol::message::OllamaFile) {
        use kumochi_protocol::message::{
            LocalModelList, LocalModelRow, OllamaCatalog, OllamaFile, OllamaModel, OllamaReply,
        };

        self.kept.default_model = None;
        self.prefs.set_view(self.kept.clone(), Update::Answer);
        let file = OllamaModel::Light;
        let model = LocalModelId::new(file.tag()).unwrap();
        let row = LocalModelRow {
            name: model.shown(),
            model,
            text_only: false,
            remote: false,
            tier: Some(file.tier()),
        };
        let installed = state != OllamaFile::Missing;
        let list = LocalModelList {
            rows: installed.then_some(row).into_iter().collect(),
            more: false,
            memory: Memory::Unknown,
        };
        let files = OllamaCatalog::Ready([state, OllamaFile::Missing]);
        self.prefs
            .ollama_reply(OllamaReply::List(list, files), |_| unreachable!());
        self.show_local();
    }

    fn progress(&mut self, state: kumochi_protocol::message::PullState) {
        let job = self.prefs.local_section().download.unwrap().job;
        self.prefs.ollama_reply(
            kumochi_protocol::message::OllamaReply::Progress(job, state),
            |_| true,
        );
        self.show_local();
    }

    fn live(&self, words: &str) -> bool {
        let (id, ..) = self
            .page
            .texts()
            .into_iter()
            .find(|(.., text)| text == words)
            .unwrap();
        let path = path_from_root(&self.page.items, id);
        self.page.items.iter().any(|item| {
            matches!(item,
            MountItem::ViewProps { id, props } if path.contains(id)
                && props.accessibility.live_region == nsh_core::LiveRegion::Polite)
        })
    }

    fn check_model_focus(&mut self, button: NodeId, step: &str) {
        if !self.page.takes_focus(button) {
            self.blur(button);
        }
        let ring = self.page.items.iter().rev().find_map(|item| match item {
            MountItem::ViewStyle { id, style } if *id == button => Some(style.outline),
            _ => None,
        });
        if !ring.is_some_and(|ring| ring.is_visible()) {
            self.faults.push(format!("lost keyboard focus at {step}"));
        }
    }

    fn check_inert_model_button(&mut self, button: NodeId, step: &str) {
        self.check_model_focus(button, step);
        if !self.press_local(button).is_empty() {
            self.faults.push(format!("repeat press accepted at {step}"));
        }
    }
}

#[test]
fn a_finished_ollama_download_passes_focus_to_its_radio_only_from_its_button() {
    use kumochi_protocol::message::{ModelInfo, OllamaFile, OllamaModel, PullState};

    for focused in [true, false] {
        let mut page = Saving::open(Section::Models, 520.0, 2.0);
        page.prefs.set_models(
            ConnectionKind::ChatGpt,
            vec![ModelInfo {
                slug: ModelSlug::new("other").unwrap(),
                display_name: ModelName::new("Other").unwrap(),
                supported_efforts: None,
            }],
        );
        page.send_local(LocalPress::Discover);
        page.list_ollama(OllamaFile::Missing);
        let name = "LFM3-VL 2B · Recommended";
        let button = page
            .named(AccessibilityRole::Button, &format!("{name}, Download"))
            .0;
        if focused {
            page.focus(button);
        }
        page.send_local(LocalPress::Download(OllamaModel::Light));
        page.progress(PullState::Finished);
        assert_eq!(page.page.takes_focus(button), focused);
        assert_eq!(page.press_local(button), []);
        page.list_ollama(OllamaFile::Known);
        page.page.core.run_frame(nsh_core::time::now());
        page.page.settle();
        let radio = page.named(AccessibilityRole::Radio, name).0;
        assert_eq!(
            page.page.items.iter().any(|item| matches!(item,
            MountItem::Command {id, command: Command::Focus} if *id == radio)),
            focused
        );
        assert!(page.live("Downloaded"));
        assert_eq!(
            page.words().iter().filter(|s| *s == "Downloaded").count(),
            1
        );
    }
}

#[test]
fn checking_an_ollama_download_keeps_the_bar_full() {
    use kumochi_protocol::message::{OllamaFile, OllamaModel, PullState};

    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    page.send_local(LocalPress::Discover);
    page.list_ollama(OllamaFile::Missing);
    page.send_local(LocalPress::Download(OllamaModel::Light));
    for (state, expected) in [
        (PullState::Downloading(OllamaModel::Light.bytes() - 1), 99.0),
        (PullState::Checking, 100.0),
    ] {
        page.progress(state);
        let (_, bar) = page.named(AccessibilityRole::Progressbar, "LFM3-VL 2B · Recommended");
        assert_eq!(bar.value.as_ref().unwrap().now, Some(expected), "{state:?}");
    }
    assert!(!page.words().iter().any(|line| line.contains("100%")));
}

#[test]
fn the_ollama_download_keeps_its_keyboard_control_through_progress_and_retry() {
    use kumochi_protocol::message::{OllamaFile, OllamaModel, PullState};

    let model = OllamaModel::Light;
    for scale in [1.0, 2.0] {
        let mut page = Saving::open(Section::Models, 520.0, scale);
        page.send_local(LocalPress::Discover);
        page.list_ollama(OllamaFile::Missing);
        let name = |verb: &str| format!("LFM3-VL 2B · Recommended, {verb}");
        let button = page.named(AccessibilityRole::Button, &name("Download")).0;
        let check = |page: &Saving, verb: &str| {
            let said = page.page.items.iter().rev().find_map(|item| match item {
                MountItem::AccessibilityLabel { id, label } if *id == button => {
                    Some(label.as_deref())
                }
                MountItem::ViewProps { id, props } if *id == button => {
                    Some(props.accessibility.label.as_deref())
                }
                _ => None,
            });
            assert_eq!(said.flatten(), Some(name(verb).as_str()));
        };
        assert!(
            page.words()
                .iter()
                .any(|line| line.contains("About 1.5 GB"))
        );
        page.page
            .core
            .set_input_modality(nsh_core::platform::InputModality::Keyboard);
        page.focus(button);
        assert_eq!(page.press_local(button), [LocalPress::Download(model)]);
        page.send_local(LocalPress::Download(model));
        assert!(page.live(&catalog().get(Text::OllamaStarting)));
        page.progress(PullState::Downloading(750_000_000));
        check(&page, "Cancel");
        let words = page.words();
        assert!(words.iter().any(|line| line.contains("50%")), "{words:?}");
        assert!(words.contains(&catalog().with_app(Text::OllamaKeepOpen)));
        assert!(!page.live(words.iter().find(|s| s.contains("50%")).unwrap()));
        let faults = page.page.faults();
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(page.press_local(button), [LocalPress::Cancel(1)]);
        page.send_local(LocalPress::Cancel(1));
        page.check_inert_model_button(button, "cancelling");
        page.progress(PullState::Cancelled);
        page.check_model_focus(button, "cancelled");
        check(&page, "Retry");
        assert_eq!(page.press_local(button), [LocalPress::Download(model)]);
        let faults = page.page.faults();
        assert!(faults.is_empty(), "{faults:?}");
        page.send_local(LocalPress::Download(model));
        page.progress(PullState::Finished);
        check(&page, "Cancel");
        page.list_ollama(OllamaFile::Known);
        check(&page, "Use for Chat");
        let faults = page.page.faults();
        assert!(faults.is_empty(), "{faults:?}");
        assert!(page.live("Downloaded"));
        page.focus(button);
        assert_eq!(page.press_local(button), [LocalPress::UseForChat(model)]);
        check_chat_retry(&mut page, button);
        assert!(page.faults.is_empty(), "{:?}", page.faults);
    }
}

fn check_chat_retry(page: &mut Saving, button: NodeId) {
    use kumochi_protocol::message::{
        LocalServerState, LocalServerView, ModelChoice, ModelInfo, OllamaModel,
    };

    let model = OllamaModel::Light;
    let press = LocalPress::UseForChat(model);
    let waiting = |page: &mut Saving| {
        assert!(page.page.bounds(button).is_some(), "wait for Ready");
        page.check_inert_model_button(button, "waiting for Chat");
    };
    page.send_local(press.clone());
    waiting(page);
    page.prefs.error(ErrorKey::SettingsRefused.into());
    page.prefs.set_view(page.kept.clone(), Update::Answer);
    page.show_local();
    page.check_model_focus(button, "refused save");
    assert_eq!(page.press_local(button), std::slice::from_ref(&press));
    page.send_local(press.clone());
    waiting(page);
    let server = LocalServer {
        address: local_address(),
        model: LocalModelId::new(model.tag()).unwrap(),
        pictures: false,
    };
    let tell = |page: &mut Saving, state| {
        page.prefs.set_local_server(Some(LocalServerView {
            server: server.clone(),
            state,
        }));
        page.show_local();
    };
    page.prefs.set_view(page.kept.clone(), Update::Answer);
    tell(page, LocalServerState::Checking);
    waiting(page);
    tell(
        page,
        LocalServerState::Unavailable(ErrorKey::LocalNotAnswering.into()),
    );
    assert!(page.words().contains(&catalog().get(Text::Retry)));
    page.check_model_focus(button, "failed check");
    assert_eq!(page.press_local(button), std::slice::from_ref(&press));
    page.send_local(press);
    waiting(page);
    let slug = ModelSlug::new("local").unwrap();
    page.kept.default_model = Some(ModelChoice {
        connection: ConnectionKind::LocalChat,
        model: slug.clone(),
        effort: Effort::Low,
    });
    page.prefs.set_view(page.kept.clone(), Update::Answer);
    tell(page, LocalServerState::Checking);
    page.prefs.set_models(
        ConnectionKind::LocalChat,
        vec![ModelInfo {
            slug,
            display_name: server.model.shown(),
            supported_efforts: None,
        }],
    );
    page.show_local();
    waiting(page);
    let before = page.page.items.len();
    tell(page, LocalServerState::Ready { pictures: false });
    page.page.core.run_frame(nsh_core::time::now());
    page.page.settle();
    assert!(page.page.bounds(button).is_none(), "left Settings");
    let radio = page
        .named(AccessibilityRole::Radio, "LFM3-VL 2B · Recommended")
        .0;
    assert!(!page.page.items[before..].iter().any(|item| matches!(item,
        MountItem::Command { id, command: Command::Focus } if *id == radio)));
    let chat = tab_node(&page.page.items, "Chat");
    assert!(page.page.items.iter().rev().any(|item| matches!(item,
        MountItem::ViewProps { id, props } if *id == chat && props.accessibility.state.selected)));
    let field = super::tests::labelled(&page.page.items, "Message Kumo");
    let focus = page.page.items[before..]
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        });
    assert_eq!(
        focus,
        Some(field),
        "Use for Chat should be ready for typing"
    );
}

/// The suggested models come first by their own names, the best one marked, and each says what is
/// written under it. One the server doesn't list can't be picked, and a pick keeps every radio.
#[test]
fn the_suggested_models_are_picked_by_name() {
    let row = |chosen| {
        let mut rows = local_rows(chosen);
        rows.truncate(1);
        rows.pop()
    };
    let section = move |chosen| {
        let suggestion = |tier, best, row| LocalSuggestion {
            tier,
            best,
            memory: Memory::Graphics(11 << 30),
            row,
        };
        LocalSection {
            suggested: vec![
                suggestion(LocalTier::Balanced, true, row(chosen)),
                suggestion(LocalTier::Light, false, None),
            ],
            rows: local_rows(None).split_off(1),
            ..local_server(None)
        }
    };
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    page.show(move |s| s.local = Some(Arc::new(section(None))));
    let best = "Gemma 4 12B · Recommended";
    let (radio, now) = page.named(AccessibilityRole::Radio, best);
    let notes = "Used about 8.3 GB of graphics memory in our test. It fits on paper, but \
                 Kumochi hasn’t tried it on a graphics card this size.";
    assert_eq!(now.description.as_deref(), Some(notes));
    assert!(!now.state.disabled);
    let (_, lighter) = page.named(AccessibilityRole::Radio, "LFM3-VL 2B · Lighter");
    let notes = "Used about 2.7 GB of memory in our test. Not on your model server. Add it there to \
                 use it here.";
    assert_eq!(lighter.description.as_deref(), Some(notes));
    assert!(lighter.state.disabled);
    let words = page.words();
    for text in [Text::LocalFits, Text::LocalAlso, Text::LocalSwitching] {
        assert!(words.contains(&catalog().get(text)), "{text:?}");
    }
    assert!(words.contains(&catalog().with_app(Text::LocalUse)));
    let model = LocalModelId::new("gemma4:12b").expect("an id");
    let pick = LocalPress::Pick(local_address(), model);
    assert_eq!(page.press_local(radio), [pick]);
    page.show(move |s| s.local = Some(Arc::new(section(Some(0)))));
    let (same, now) = page.named(AccessibilityRole::Radio, best);
    assert_eq!((same, now.state.checked), (radio, Some(Checked::True)));

    page.show(move |s| {
        let mut local = section(None);
        local.suggested.remove(0);
        local.suggested[0].memory = Memory::Unknown;
        s.local = Some(Arc::new(local));
    });
    let unknown = catalog().with_app(Text::LocalMemoryUnknown);
    let words = page.words();
    assert!(words.contains(&unknown) && !words.contains(&catalog().get(Text::LocalFits)));
}

#[test]
fn turning_screenshots_off_keeps_the_focused_switch_through_rechecks() {
    use kumochi_protocol::message::{LocalServerState, LocalServerView};

    if !kumochi_shell_core::platform::CAPTURES_DISPLAYS {
        return;
    }
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    let name = catalog().get(Text::LocalPictures);
    let server = |pictures| LocalServer {
        address: local_address(),
        model: LocalModelId::new("eyes").expect("id"),
        pictures,
    };
    let show = |page: &mut Saving, pictures, state| {
        page.prefs.set_local_server(Some(LocalServerView {
            server: server(pictures),
            state,
        }));
        let local = page.prefs.local_section();
        page.show(move |s| s.local = Some(Arc::new(local)));
    };
    let ready = LocalServerState::Ready { pictures: true };
    show(&mut page, true, ready.clone());
    let switch = page.named(AccessibilityRole::Switch, &name).0;
    let at = page.page.bounds(switch).expect("mounted");
    page.page
        .core
        .set_input_modality(nsh_core::platform::InputModality::Keyboard);
    page.focus(switch);
    assert_eq!(
        page.press_local(switch),
        [LocalPress::Pictures(server(false))]
    );
    for _ in 0..2 {
        show(&mut page, false, LocalServerState::Checking);
        let words = page.words();
        assert!(words.contains(&name));
        assert!(!words.contains(&catalog().get(Text::LocalPicturesUnknown)));
        let (same, now) = page.named(AccessibilityRole::Switch, &name);
        assert_eq!((same, now.state.disabled), (switch, false));
        assert_eq!(now.state.checked, Some(Checked::False));
        assert_eq!(page.page.bounds(switch), Some(at));
        let ring = page.page.items.iter().rev().find_map(|item| match item {
            MountItem::ViewStyle { id, style } if *id == switch => Some(style.outline),
            _ => None,
        });
        assert!(ring.is_some_and(|ring| ring.is_visible()));
        assert_eq!(page.press_local(switch), []);
        show(&mut page, false, ready.clone());
        assert_eq!(page.named(AccessibilityRole::Switch, &name).0, switch);
        assert_eq!(
            page.press_local(switch),
            [LocalPress::Pictures(server(true))]
        );
    }
    show(
        &mut page,
        false,
        LocalServerState::Ready { pictures: false },
    );
    assert!(!page.words().contains(&name));
}

/// The screenshots switch asks of the server and model it was shown for. Another gets a switch of
/// its own, and a press on the old one asks nothing. A yes can be taken back whatever the model reads.
/// A build that sends the server no pictures has no switch and doesn't speak of screenshots.
#[test]
fn a_screenshots_switch_answers_only_for_its_own_model() {
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    let name = catalog().get(Text::LocalPictures);
    let elsewhere = LoopbackAddress::new("127.0.0.1:8080").expect("an address");
    let other = LocalModelId::new("other:1b").expect("an id");
    let mut old = None;
    for (address, model) in [
        (local_address(), "gemma4:12b"),
        (local_address(), other.as_str()),
        (elsewhere, other.as_str()),
    ] {
        let model = LocalModelId::new(model).expect("an id");
        let mut mine = None;
        for (pictures, text_only, disabled) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (false, true, true),
        ] {
            let saved = LocalServer {
                address,
                model: model.clone(),
                pictures,
            };
            let shown = saved.clone();
            page.show(move |s| {
                s.local = Some(Arc::new(LocalSection {
                    saved: Some(shown),
                    picture_note: text_only.then_some(Text::LocalPicturesTextOnly),
                    ..local_server(None)
                }));
            });
            let (switch, now) = page.named(AccessibilityRole::Switch, &name);
            assert_eq!(now.state.checked == Some(Checked::True), pictures);
            assert_eq!(now.state.disabled, disabled);
            assert_eq!(*mine.get_or_insert(switch), switch, "its own answer");
            if let Some(old) = old.take() {
                assert_eq!(page.press_local(old), [], "asked of the model before");
            }
            // An event sent straight to it passes over its disabled state, which the page keeps.
            if !disabled {
                let asks = LocalPress::Pictures(LocalServer {
                    pictures: !pictures,
                    ..saved
                });
                assert_eq!(page.press_local(switch), [asks]);
            }
        }
        old = mine;
    }
    page.show(|s| {
        s.local = Some(Arc::new(LocalSection {
            pictures: false,
            ..local_server(None)
        }));
    });
    let words = page.words();
    assert!(words.contains(&catalog().get(Text::LocalSwitching)));
    assert!(!words.iter().any(|said| said.contains("creenshots")));
    for note in [Text::LocalPicturesTextOnly, Text::LocalPicturesUnknown] {
        page.show(move |s| {
            s.local = Some(Arc::new(LocalSection {
                pictures: false,
                picture_note: Some(note),
                ..local_server(None)
            }));
        });
        let words = page.words();
        assert!(words.contains(&catalog().get(note)) && !words.contains(&name));
    }
}

/// Someone who looks for a server stays where they pressed: Enter keeps the focus in the address, and
/// Find models isn't disabled while the list is read, since the system takes the focus from a disabled
/// control. Mutations: let Enter end the edit; disable the button while it's busy.
#[test]
fn looking_for_a_server_keeps_the_focus() {
    let mut page = Saving::open(Section::Models, 520.0, 1.0);
    for busy in [false, true] {
        page.show(move |s| {
            s.local = Some(Arc::new(LocalSection {
                typed: "127.0.0.1:11434".to_owned(),
                busy,
                ..LocalSection::default()
            }));
        });
        let find = catalog().get(Text::LocalFind);
        let texts = page.page.texts();
        let (words, ..) = texts
            .iter()
            .find(|(.., text)| *text == find)
            .expect("Find models");
        let path = path_from_root(&page.page.items, *words);
        let now = page.page.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if path.contains(id) && props.accessibility.role == AccessibilityRole::Button =>
            {
                Some(props.accessibility.state.disabled)
            }
            _ => None,
        });
        assert_eq!(now, Some(false), "busy: {busy}");
    }
    let items = &page.page.items;
    let address = items.iter().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref()
                == Some(&*catalog().get(Text::LocalAddress)) =>
        {
            Some(*id)
        }
        _ => None,
    });
    let submit = items.iter().rev().find_map(|item| match item {
        MountItem::Input { id, config } if Some(*id) == address => Some(config.submit()),
        _ => None,
    });
    assert_eq!(submit, Some(nsh_core::SubmitBehavior::Submit));
}

/// Whatever the server on this computer answers, its address and buttons stay where they were, and
/// so does everything under them until a list of models opens.
#[test]
fn a_local_server_s_status_moves_nothing() {
    use ErrorKey::{
        LocalNotAnswering, LocalOff, LocalOllamaOld, LocalRefused, LocalUnfinished, LocalUnreadable,
    };
    let finding = [
        Text::LocalFinding,
        Text::LocalAddressWrong,
        Text::LocalNoModels,
        Text::LocalPick,
    ];
    let kept = [
        Text::LocalChecking,
        Text::LocalReady,
        Text::LocalGone,
        Text::LocalRemote,
    ];
    let reasons = [
        LocalOff,
        LocalNotAnswering,
        LocalUnfinished,
        LocalRefused,
        LocalUnreadable,
    ];
    let mut found = Vec::new();
    for (width, scale) in [
        (426.0, 1.0),
        (426.0, 2.25),
        (520.0, 1.0),
        (520.0, 2.25),
        (920.0, 1.0),
    ] {
        for saved in [false, true] {
            let mut page = Saving::open(Section::Models, width, scale);
            let show = move |status| {
                Some(Arc::new(if saved {
                    local_server(status)
                } else {
                    LocalSection {
                        typed: "127.0.0.1:11434".to_owned(),
                        status,
                        ..LocalSection::default()
                    }
                }))
            };
            page.show(move |s| s.local = show(None));
            page.rest = page.places();
            let texts = if saved { &kept[..] } else { &finding };
            let old = saved.then_some(LocalOllamaOld);
            let reasons = reasons.into_iter().chain(old);
            let statuses = texts.iter().map(|text| LocalStatus::Text(*text));
            for status in statuses.chain(reasons.map(|key| LocalStatus::Error(key.into()))) {
                let words = match &status {
                    LocalStatus::Text(text) => catalog().get(*text),
                    LocalStatus::Error(error) => catalog().error(error),
                };
                page.check_said(&words, move |s| s.local = show(Some(status)));
                assert!(
                    !page.words().iter().any(|text| text == REFUSED),
                    "{words:?} isn't a save"
                );
            }
            page.check_said(SAVING, move |s| {
                s.local = show(Some(LocalStatus::Text(Text::SettingsSaving)));
            });
            page.check_said(REFUSED, move |s| {
                s.local = show(Some(LocalStatus::Error(ErrorKey::SettingsRefused.into())));
            });
            if !saved {
                page.rest.retain(|_, (_, what)| what == "a control");
                assert!(page.rest.len() > 2, "the address and its button");
                page.check_said("gemma4:12b", |s| {
                    s.local = Some(Arc::new(LocalSection {
                        rows: local_rows(None),
                        status: Some(LocalStatus::Text(Text::LocalPick)),
                        ..LocalSection::default()
                    }));
                });
            }
            found.append(&mut page.faults);
        }
    }
    assert!(
        found.is_empty(),
        "{} faults:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// The brain can keep a text and still refuse to save it. No field is checked then, not even under
/// the refusal that shows in its place. Mutation: count a refused save.
#[test]
fn a_refused_save_is_never_checked() {
    let mut page = Saving::open(Section::General, 520.0, 1.0);
    page.prefs.change(Field::User, "Marlow");
    page.prefs.change_help("Be brief.");
    page.show_prefs();
    assert!(page.prefs.save(Field::User, |_| true));
    assert!(page.prefs.save_help(|_| true));
    page.kept.user_name = Some(UserName::new("Marlow").expect("valid"));
    page.prefs.error(ErrorKey::SettingsRefused.into());
    page.prefs.set_view(page.kept.clone(), Update::Answer);
    page.show_prefs();
    page.kept.help_instructions = Some(HelpInstructions::new("Be brief.").expect("valid"));
    page.prefs.error(ErrorKey::SettingsRefused.into());
    page.prefs.set_view(page.kept.clone(), Update::Answer);
    page.show_prefs();
    assert!(!page.prefs.editing(Field::User) && !page.prefs.help_editing());
    let mut read = BTreeSet::new();
    let checked = page.page.items.iter().rev().any(|item| match item {
        MountItem::Text { id, text, .. } => {
            read.insert(*id) && text.text == "✓" && page.page.bounds(*id).is_some()
        }
        _ => false,
    });
    assert!(!checked);
}

/// A saved name or help text is confirmed in the line it had, so no row moves, and a field nobody
/// edited stays quiet. Mutation: confirm in a line of its own.
#[test]
fn a_saved_field_is_checked_without_moving_a_row() {
    for (width, scale) in [(426.0, 2.25), (520.0, 1.0), (920.0, 1.0)] {
        let mut page = Saving::open(Section::General, width, scale);
        let checks = |page: &Saving| page.words().iter().filter(|text| *text == "✓").count();
        assert_eq!(checks(&page), 0);

        page.prefs.change(Field::User, "Marlow");
        page.show_prefs();
        assert!(page.prefs.save(Field::User, |_| true));
        page.kept.user_name = Some(UserName::new("Marlow").expect("valid"));
        page.prefs.set_view(page.kept.clone(), Update::Answer);
        page.show_prefs();
        assert_eq!(checks(&page), 1);
        page.check("a saved name");

        page.prefs.change_help("Be brief.");
        page.show_prefs();
        assert!(page.prefs.save_help(|_| true));
        page.kept.help_instructions = Some(HelpInstructions::new("Be brief.").expect("valid"));
        page.prefs.set_view(page.kept.clone(), Update::Answer);
        page.show_prefs();
        assert_eq!(checks(&page), 2);
        page.check("saved help text");
        assert_eq!(page.faults, [""; 0]);
    }
}
