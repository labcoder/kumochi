use std::cell::Cell;
use std::num::NonZeroU64;
use std::time::Instant;

use kumochi_shell_core::escape::Panel as EscapePanel;
use kumochi_shell_core::link::{LinkState, Session};
use kumochi_shell_core::presence::dock::Shown;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{DockArea, RoundedRect, Shapes, Visibility};
use kumochi_shell_core::presence::stage::admission::{Permit, Site, SiteChanged};
use kumochi_shell_core::presence::wanted::{
    Ask, Asker, DockState, Effect, Event, Front, Generation, Landing, Live, PanelReport,
    PanelStatus, PeekEvent, Surfaces, Tab, WindowReport, WindowStatus,
};
use kumochi_shell_core::settings::Save;

use super::escape::EscapeFrom;
use super::general::FIELDS;
use super::pull::PULL_ENABLED;
use super::voice_settings::SettingsHost;
use super::{
    Next, Owed, Request, SettingsPress, Shell, TypingAsk, TypingEvent, WindowAsk, WindowEvent,
};
use crate::platform::erase::Page;
use crate::ui::kumo::pull_body;

/// The ask that shows the window at `landing`, inside the shortcut's lease when one is live.
fn window_ask(
    lease: Option<super::ShortcutLease>,
    session: Option<&Session>,
    generation: Generation,
    landing: Landing,
) -> Option<WindowAsk> {
    let Some(shortcut) = lease else {
        return Some(WindowAsk::Show {
            generation,
            landing,
        });
    };
    Some(WindowAsk::RestoreShortcut {
        generation,
        landing,
        lease: super::PairedLease(shortcut, session?.clone()),
    })
}

#[derive(Clone, Copy)]
enum Origin {
    Surface,
    Reopen,
}

fn typing_ask(
    ask: Ask,
    opening: u64,
    position: Position,
    shortcut: Option<(u64, super::ShortcutLease)>,
    session: Option<&Session>,
    origin: Origin,
) -> Option<TypingAsk> {
    if matches!(origin, Origin::Reopen) {
        return Some(TypingAsk::Reopen { opening, position });
    }
    let lease = shortcut
        .filter(|(id, _)| *id == opening)
        .map(|(_, lease)| lease);
    Some(if ask.from == Asker::BackToDock {
        TypingAsk::Back {
            opening,
            position,
            tab: ask.tab,
        }
    } else if ask.from == Asker::Seated {
        let shortcut = match lease {
            Some(shortcut) => Some(super::PairedLease(shortcut, session?.clone())),
            None => None,
        };
        TypingAsk::NewTask {
            opening,
            position,
            shortcut,
        }
    } else if let Some(shortcut) = lease {
        TypingAsk::OpenShortcut {
            opening,
            position,
            shortcut: super::PairedLease(shortcut, session?.clone()),
        }
    } else {
        TypingAsk::Open { opening, position }
    })
}

/// Whether `event` is the user asking for Kumochi on another host, or toggling the one shown.
fn moves_host(event: Event) -> bool {
    asks_for_chat(event)
        || matches!(
            event,
            Event::OpenWindow(_) | Event::OpenSettings(_) | Event::BackToDock(_)
        )
}

/// Whether `event` asks for the chat panel.
fn asks_for_chat(event: Event) -> bool {
    matches!(
        event,
        Event::PeekClicked
            | Event::DoubleTap
            | Event::SeatedDoubleTap
            | Event::TrayClicked
            | Event::TrayOpen
    )
}

/// One reducer decision: the picture to draw and the input the proxy may own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Presentation {
    pub panel: Option<u64>,
    pub peek: Option<Visibility>,
}

impl Presentation {
    /// Whether it ends the bar's drag, as every Place and hidden dock does: a dock wanted hidden
    /// draws no preview.
    pub(crate) fn ends_drag(self) -> bool {
        self.peek.is_none()
    }

    pub(crate) fn place(self, mut g: DockGeometry) -> DockGeometry {
        (g.panel, g.visibility) = if g.preview.is_some() {
            (None, Some(Visibility::Rest))
        } else {
            (self.panel, self.peek)
        };
        g
    }
}

/// Asking for Chat does not grant its pixels until the live arrival takes the dock.
#[derive(Clone, Copy, Default)]
pub(crate) struct DockPicture {
    wanted: Presentation,
    admitted: Option<u64>,
}

impl DockPicture {
    pub(crate) fn request(&mut self, wanted: Presentation) {
        self.wanted = wanted;
        self.admitted = self.admitted.filter(|id| Some(*id) == wanted.panel);
    }

    pub(crate) fn admit(&mut self, ticket: u64) {
        if self.wanted.panel == Some(ticket) {
            self.admitted = Some(ticket);
        }
    }

    pub(crate) fn current(&self) -> Presentation {
        Presentation {
            panel: self.admitted,
            peek: self.wanted.peek,
        }
    }
}

thread_local! {
    /// The UI thread's last peek opening.
    static LAST_PEEK_OPENING: Cell<u64> = const { Cell::new(0) };
    /// What the UI thread sizes the dock for: the text, the shortcut hint and the widths. Its desktop
    /// is never read.
    static SIZES: Cell<DockArea> = Cell::new(DockArea::default());
}

/// Changes what the dock is sized for, and says whether that is new. On the UI thread.
pub(crate) fn sizes_changed(change: impl FnOnce(&mut DockArea)) -> bool {
    let mut sizes = SIZES.get();
    change(&mut sizes);
    SIZES.replace(sizes) != sizes
}

/// The desktop `area`, with what the UI thread sizes the dock for.
pub(crate) fn sized(area: impl Into<DockArea>) -> DockArea {
    let DockArea { work, top, .. } = area.into();
    DockArea {
        work,
        top,
        ..SIZES.get()
    }
}

/// Physical geometry and input ownership accepted together by the UI thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DockGeometry {
    /// Replay and the tray use the saved place, even when the shapes are a drag preview.
    pub position: Position,
    pub preview: Option<Position>,
    pub area: DockArea,
    pub scale: f32,
    pub shapes: Shapes,
    pub envelope: [i32; 4],
    pub proxy: [i32; 4],
    /// The opening whose glass this confirmed overlay can draw.
    pub panel: Option<u64>,
    pub visibility: Option<Visibility>,
    /// A native-confirmed peek opening, held across refreshes but not a close.
    pub peek_opening: Option<NonZeroU64>,
}

impl DockGeometry {
    pub(crate) fn panel_position(
        ticket: u64,
        position: Position,
        permit: Option<Permit>,
        placed: fn() -> Option<Self>,
    ) -> Result<Option<Position>, SiteChanged> {
        let Some(permit) = permit else {
            return Ok(Some(position));
        };
        let Some(dock) = placed() else {
            return Ok(None);
        };
        if !permit.allows(ticket, dock.panel_site(), Instant::now()) {
            return Err(SiteChanged);
        }
        Ok(Some(dock.position))
    }

    pub(crate) fn panel_site(self) -> Site {
        Site {
            position: self.position,
            work: self.area.work,
            panel: self.shapes.panel().rect,
            scale: self.scale.to_bits(),
        }
    }

    pub(crate) fn new(
        position: Position,
        area: impl Into<DockArea>,
        scale: f32,
        visibility: Option<Visibility>,
    ) -> Option<Self> {
        let area = area.into();
        let shapes = position.peek_shapes(area, scale)?;
        let bounds = area.envelope_bounds(position);
        let proxy = shapes.envelope(bounds, scale);
        Some(Self {
            position,
            preview: None,
            area,
            scale,
            shapes,
            envelope: shapes.panel_envelope(bounds, scale),
            proxy,
            panel: None,
            visibility,
            peek_opening: None,
        })
    }

    /// The dock placed at `position`, shown at the bar's `preview` if there is one while keeping its
    /// place.
    pub(crate) fn shown(
        position: Position,
        preview: Option<Position>,
        area: impl Into<DockArea>,
        scale: f32,
        visibility: Option<Visibility>,
    ) -> Option<Self> {
        let mut shown = Self::new(preview.unwrap_or(position), area, scale, visibility)?;
        shown.position = position;
        shown.preview = preview;
        Some(shown)
    }

    /// The shapes that take input. Kumo is one only where he can be pulled.
    pub(crate) fn input_shapes(self) -> Shapes {
        if PULL_ENABLED {
            self.shapes.with_kumo_body(pull_body(self))
        } else {
            self.shapes
        }
    }

    /// Whether Kumo, pulled off this open peek, is still off it once `new` is confirmed: the same
    /// opening in the same place.
    pub(crate) fn keeps_pull(self, new: Self) -> bool {
        let site = |g: Self| (g.peek_opening, g.position, g.area, g.scale.to_bits());
        new.peek_open() && site(self) == site(new)
    }

    /// The peek's card is what shows: open, with no panel grown from it and no drag preview.
    pub(crate) fn peek_open(&self) -> bool {
        self.visibility == Some(Visibility::Open) && self.panel.is_none() && self.preview.is_none()
    }

    /// This geometry as the UI thread confirms it after `old`: an open peek keeps the opening it
    /// had, or takes the next one; a closed peek has none.
    pub(crate) fn confirmed_after(mut self, old: Option<Self>) -> Self {
        self.peek_opening = if self.peek_open() {
            old.and_then(|old| old.peek_opening).or_else(|| {
                let next = LAST_PEEK_OPENING.get().checked_add(1)?;
                LAST_PEEK_OPENING.set(next);
                NonZeroU64::new(next)
            })
        } else {
            None
        };
        self
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "window-local device pixels and their bounded radius fit in layout points"
    )]
    pub(crate) fn local_shape(self, shape: RoundedRect) -> [f32; 5] {
        let [x, y, width, height] = shape.rect;
        let [left, top, ..] = self.envelope;
        [
            (x - left) as f32,
            (y - top) as f32,
            width as f32,
            height as f32,
            shape.radius,
        ]
        .map(|value| value / self.scale)
    }
}

/// Native geometry confirms input ownership; only `Surfaces` decides intent.
#[derive(Debug)]
pub(super) struct Peek {
    surfaces: Surfaces,
    mask: Option<Mask>,
    hiding: Option<u64>,
    window_hiding: Option<Generation>,
    window_binding_expected: bool,
    shortcut: Option<(u64, super::ShortcutLease)>,
    /// The window the last run left open, across this start.
    pub(super) reopen: Reopen,
    /// Whether the window was open at the last step, as last kept for the next start.
    kept: bool,
    /// The window whose close the user pressed, kept as closed before its hide is proved.
    closing: Option<Generation>,
}

/// The window the last run left open, as this start learns of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reopen {
    /// Not read yet: nothing of the window is kept before the read.
    Unread,
    /// Not read yet, and a window or panel the user chose since takes its place.
    Passed,
    /// The root was asked to read it.
    Asked,
    /// It was open and the system brings windows back: owed until it can open.
    Owed,
    /// Opened, or a newer window action took its place.
    Done,
    /// The system never brings an app's windows back, so nothing is kept or read.
    Never,
}

#[derive(Debug)]
struct Mask {
    confirmed: Option<Visibility>,
    requested: Presentation,
}

impl Peek {
    fn settings_host(&self) -> Option<Live> {
        let live = self.surfaces.wanted().live;
        (live == Live::Window || self.surfaces.panel().is_some_and(|p| p.activated)).then_some(live)
    }

    /// A peek that learns of the last run's window from `reopen`: `Unread` where the system can
    /// bring windows back, `Never` where it can't.
    pub(super) fn new(reopen: Reopen) -> Self {
        Self {
            surfaces: Surfaces::unplaced(),
            mask: None,
            hiding: None,
            window_hiding: None,
            window_binding_expected: false,
            shortcut: None,
            reopen,
            kept: false,
            closing: None,
        }
    }

    /// Whether a panel or the window shows in the peek's place, and whether something holds it open.
    pub(super) fn shows(&self) -> (bool, bool) {
        (self.surfaces.hosted(), self.surfaces.peek_held())
    }

    pub(super) fn asks_open(&self) -> bool {
        self.surfaces.wanted().peek == Some(Visibility::Open)
    }

    fn owns_input(&self, event: Event) -> bool {
        let pixels = self.mask.as_ref().and_then(|mask| mask.confirmed);
        match event {
            Event::PeekClicked => pixels == Some(Visibility::Open),
            Event::Peek(PeekEvent::HoverEntered | PeekEvent::BarTapped) => pixels.is_some(),
            _ => true,
        }
    }

    fn request_picture(&mut self, page: Page) -> Option<Presentation> {
        let mask = self.mask.as_mut()?;
        let peek = self.surfaces.wanted().peek;
        let want = Presentation {
            panel: self.surfaces.panel().map(|p| p.opening.id()),
            peek: if matches!(page, Page::Welcome(_)) {
                peek.map(|_| Visibility::Rest)
            } else {
                peek
            },
        };
        if mask.requested == want {
            return None;
        }
        mask.requested = want;
        Some(want)
    }

    /// Keep whether the window is open after the last step, when that changed; one whose close
    /// the user pressed is closed already. A quit takes the surfaces without a step, so its close
    /// leaves the window kept for the next start.
    fn keep(&mut self) -> Option<Next> {
        if matches!(self.reopen, Reopen::Unread | Reopen::Passed | Reopen::Never) {
            return None;
        }
        let open = self
            .surfaces
            .window()
            .is_some_and(|window| window.shown && Some(window.generation) != self.closing);
        (open != std::mem::replace(&mut self.kept, open)).then_some(Next::KeepWindow(open))
    }

    /// Steps the surfaces with `event`, and says what to keep of the window, unless an erase holds
    /// the profile. A window action, a reopen's own included, or a panel the user opens ends a
    /// reopen still pending.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether an erase holds the profile"
    )]
    fn step(
        &mut self,
        now: Instant,
        event: Event,
        inert: bool,
    ) -> ([Option<Effect>; 3], Option<Next>) {
        let effects = self.surfaces.step(now, event);
        let panel = effects
            .iter()
            .flatten()
            .any(|effect| matches!(effect, Effect::AskPanel { .. }));
        if panel
            || matches!(
                event,
                Event::OpenWindow(_)
                    | Event::OpenSettings(_)
                    | Event::BackToDock(_)
                    | Event::Window(..)
            )
        {
            self.reopen = match self.reopen {
                Reopen::Unread => Reopen::Passed,
                Reopen::Asked | Reopen::Owed => Reopen::Done,
                settled => settled,
            };
        }
        (effects, if inert { None } else { self.keep() })
    }

    pub(super) fn placed(&mut self, geometry: Option<DockGeometry>) -> Event {
        let Some(g) = geometry else {
            self.mask = None;
            return Event::Dock(DockState::Gone);
        };
        self.mask
            .get_or_insert(Mask {
                confirmed: g.visibility,
                requested: Presentation {
                    panel: g.panel,
                    peek: g.visibility,
                },
            })
            .confirmed = g.visibility;
        Event::Dock(if g.preview.is_some() {
            DockState::Dragging
        } else {
            DockState::Placed
        })
    }
}

impl Shell {
    pub(super) fn panel(&self) -> Option<PanelStatus> {
        self.peek.as_ref()?.surfaces.panel()
    }

    pub(super) fn popout(&self) -> Option<WindowStatus> {
        self.peek.as_ref()?.surfaces.window()
    }

    pub(super) fn window_admitted(&self, generation: Generation) -> bool {
        !self.quit
            && !self.inert()
            && self.peek.as_ref().is_some_and(|peek| {
                peek.surfaces
                    .window()
                    .is_some_and(|window| window.generation == generation)
                    && peek.surfaces.wanted().live == Live::Window
            })
    }

    pub(super) fn withdraw_profile_surfaces(&mut self, now: Instant) {
        if let Some(panel) = self.panel() {
            self.surface(Event::Panel(panel.opening, PanelReport::Refused), now);
        }
        if let Some(window) = self.popout() {
            self.capture.revoke();
            self.owed
                .push(Owed::Next(Next::Window(WindowAsk::Hide(window.generation))));
        }
        self.surface(Event::Peek(PeekEvent::HoverLeft), now);
    }

    pub(super) fn window_event(&mut self, event: WindowEvent, now: Instant) -> Option<Request> {
        let event = match event {
            WindowEvent::Open(id, tab)
                if !self.quit
                    && !self.inert()
                    && self
                        .panel()
                        .is_some_and(|p| p.activated && p.opening.id() == id)
                    && self
                        .peek
                        .as_ref()
                        .is_some_and(|p| p.surfaces.wanted().live == Live::Dock) =>
            {
                Event::OpenWindow(tab)
            }
            WindowEvent::Back(generation, tab) if self.window_admitted(generation) => {
                self.grant_host_dismissed(SettingsHost::Window(generation));
                Event::BackToDock(tab)
            }
            WindowEvent::Settings(generation, press) if self.window_admitted(generation) => {
                return self.surface_settings(SettingsHost::Window(generation), press, now);
            }
            WindowEvent::Escape(generation) if self.window_admitted(generation) => {
                self.escape(EscapePanel::Closed, now);
                return None;
            }
            WindowEvent::Close(generation) => {
                // A quit right behind the press can take the surfaces before the hide is proved.
                if self.window_admitted(generation)
                    && let Some(peek) = &mut self.peek
                {
                    peek.closing = Some(generation);
                    self.owed.extend(peek.keep().map(Owed::Next));
                }
                return None;
            }
            WindowEvent::HideUnconfirmed(generation) => {
                if let Some(peek) = &mut self.peek
                    && peek
                        .surfaces
                        .window()
                        .is_some_and(|window| window.generation == generation)
                {
                    peek.window_hiding = Some(generation);
                }
                self.grant_host_dismissed(SettingsHost::Window(generation));
                self.surface(Event::Window(generation, WindowReport::Closed), now);
                return None;
            }
            WindowEvent::Report(generation, report) => {
                if report == WindowReport::Closed {
                    self.grant_host_dismissed(SettingsHost::Window(generation));
                }
                if report == WindowReport::Closed
                    && let Some(peek) = &mut self.peek
                    && peek.window_hiding == Some(generation)
                {
                    peek.window_hiding = None;
                }
                let shown = report == WindowReport::Shown;
                self.surface(Event::Window(generation, report), now);
                if shown && self.window_admitted(generation) {
                    self.host_visited();
                }
                return None;
            }
            _ => return None,
        };
        self.surface(event, now);
        None
    }

    /// Whether `event` waits: a published capture holds what it would move, and no window opens
    /// before the profile, whoever asks, since an opening window loads the profile's placement
    /// from `NativeShell`'s storage and its record would read as the last run's.
    fn held(&self, event: Event, now: Instant) -> bool {
        let window = matches!(event, Event::OpenWindow(_) | Event::OpenSettings(_));
        (self.capture.has_published_capture(now)
            && (asks_for_chat(event) || window || matches!(event, Event::BackToDock(_))))
            || (window && !self.profile_open())
    }

    pub(super) fn surface(&mut self, event: Event, now: Instant) {
        self.surface_from_shortcut(event, now, None);
    }

    /// Shows the stopped link's line again for a press; a press that comes once a quit is accepted
    /// shows nothing.
    pub(super) fn show_stopped(&mut self, now: Instant) {
        if !self.quitting_or_restarting() {
            self.surface(Event::Peek(PeekEvent::Failed(now)), now);
        }
    }

    /// This start's profile is open: its link is up, so it owns the instance, an ordinary settings
    /// view came, and no erase is owed or asked.
    pub(super) fn profile_open(&self) -> bool {
        !self.inert()
            && self.session.as_ref().is_some_and(Session::open)
            && self.prefs.view().is_some()
    }

    /// The one owner of the window the last run left open. It's read once this start's profile is
    /// open, since the storage it lives in would load the pre-erase map, and nothing of the window
    /// is kept before that read, so this run's state never reads as the last run's. It opens on
    /// Chat, once, as a tray pick of Open as window would, when the dock is placed and Welcome is
    /// done. Every native event and every settings view asks again, so whichever comes last opens
    /// it; a quit, a window action, its own open included, or a panel the user opens ends it.
    pub(super) fn reopen_window(&mut self, now: Instant) {
        if self.reopen_app {
            self.open_again(now);
        }
        let profile = !self.quitting_or_restarting() && self.profile_open();
        let ready = profile
            && self.prefs.view().is_some_and(|view| view.onboarded)
            && matches!(self.placing.shown(), Shown::At(_));
        let Some(peek) = &mut self.peek else { return };
        match peek.reopen {
            Reopen::Unread | Reopen::Passed if profile => {
                peek.reopen = if peek.reopen == Reopen::Unread {
                    Reopen::Asked
                } else {
                    Reopen::Done
                };
                self.owed.push(Owed::Next(Next::ReadKeptWindow));
            }
            Reopen::Owed if ready => self.surface(Event::OpenWindow(Tab::Chat), now),
            _ => {}
        }
    }

    fn open_again(&mut self, now: Instant) {
        if self.quitting_or_restarting()
            || self.inert()
            || self.page != Page::Hidden
            || self.linked == LinkState::Reconnecting
            || self.tray.quit_action() != super::tray::QuitAction::Quit
        {
            self.reopen_app = false;
            return;
        }
        if self.link_stopped() {
            self.show_stopped(now);
        } else if !self.profile_open() {
            return;
        } else if self.prefs.view().is_some_and(|view| !view.onboarded) {
            self.onboarding_run = kumochi_shell_core::onboarding::ThisRun::Owed;
            self.sync_welcome(now);
        } else if matches!(self.placing.shown(), Shown::At(_)) {
            self.dispatch_surface(Event::TrayOpen, now, None, Origin::Reopen);
        } else {
            return;
        }
        self.reopen_app = false;
    }

    /// A double tap while Kumo sits where he was dropped asks for a new task from there.
    fn seated_or_not(&self, event: Event) -> Event {
        match event {
            Event::DoubleTap if self.pulls.dropped() => Event::SeatedDoubleTap,
            event => event,
        }
    }

    pub(super) fn surface_from_shortcut(
        &mut self,
        event: Event,
        now: Instant,
        lease: Option<super::ShortcutLease>,
    ) {
        if moves_host(event)
            || matches!(
                event,
                Event::Window(_, WindowReport::Closed)
                    | Event::Panel(_, PanelReport::Dismissed | PanelReport::Left(Front::Other))
            )
        {
            self.reopen_app = false;
        }
        self.dispatch_surface(event, now, lease, Origin::Surface);
    }

    fn dispatch_surface(
        &mut self,
        event: Event,
        now: Instant,
        lease: Option<super::ShortcutLease>,
        origin: Origin,
    ) {
        let event = self.seated_or_not(event);
        let asks_for_chat = asks_for_chat(event);
        // A stopped link arms only Retry and Quit: any open shows the failure's line again.
        if self.link_stopped() && (asks_for_chat || matches!(event, Event::OpenWindow(_))) {
            self.show_stopped(now);
            return;
        }
        // The file window belongs to the host it opened over, so that host stays until it closes.
        if self.picking_image() && moves_host(event) || self.held(event, now) {
            return;
        }
        let inert = self.inert();
        let waiting_panel = self.waiting_panel();
        let Some(peek) = &mut self.peek else { return };
        let position = self.placing.shown();
        if !peek.owns_input(event) {
            return;
        }
        let showing = !self.quit && !self.dock.settled();
        if asks_for_chat && (!showing || !matches!(position, Shown::At(_))) {
            return;
        }
        let before = peek.surfaces.panel().map(|p| p.opening.id());
        let host = peek.settings_host();
        let ([native, waited, wake], kept) = peek.step(now, event, inert);
        self.owed.extend(kept.map(Owed::Next));
        let after = peek.surfaces.panel().map(|p| p.opening.id());
        if before != after {
            peek.shortcut = after.zip(lease);
        }
        if showing && let Some(want) = peek.request_picture(self.page) {
            self.owed.push(Owed::Next(Next::Present(want)));
        }
        let starts_task = event == Event::SeatedDoubleTap && native.is_some();
        let mut panel_open = None;
        let mut cancel_wait = false;
        for effect in [native, waited].into_iter().flatten() {
            self.capture.revoke();
            let next = match effect {
                Effect::AskPanel { opening, ask } => {
                    let Shown::At(position) = position else {
                        unreachable!("open requires a placed dock")
                    };
                    peek.hiding = None;
                    let opening = opening.id();
                    let typing = typing_ask(
                        ask,
                        opening,
                        position,
                        peek.shortcut,
                        self.session.as_ref(),
                        origin,
                    );
                    panel_open = typing.map(|ask| (ask, self.owed.len()));
                    continue;
                }
                Effect::HidePanel { opening, restore } => {
                    if waiting_panel == Some(opening.id()) {
                        cancel_wait = true;
                        continue;
                    }
                    peek.hiding = Some(opening.id());
                    Next::Typing(TypingAsk::Hide {
                        opening: opening.id(),
                        restore,
                    })
                }
                Effect::ShowWindow {
                    generation,
                    landing,
                } => {
                    peek.window_binding_expected = true;
                    let ask = window_ask(lease, self.session.as_ref(), generation, landing);
                    let Some(ask) = ask else { continue };
                    Next::Window(ask)
                }
                Effect::HideWindow(generation) => {
                    peek.window_hiding = Some(generation);
                    Next::Window(WindowAsk::Hide(generation))
                }
                Effect::Wake(_) => unreachable!("wakes are returned separately"),
            };
            self.owed.push(Owed::Next(next));
        }
        if showing
            && peek.mask.is_some()
            && let Some(Effect::Wake(at)) = wake
        {
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
        if host.is_some() && host != peek.settings_host() {
            self.save_edited_fields(FIELDS);
        }
        if cancel_wait {
            self.cancel_panel_placement();
        }
        if let Some((ask, at)) = panel_open {
            self.place_panel_before_open(ask, at, now);
        }
        if starts_task {
            self.start_linked();
        }
    }

    pub(super) fn typed(&mut self, event: TypingEvent, now: Instant) -> Option<Request> {
        let (id, report) = match event {
            TypingEvent::PlacementChanged(id) => {
                self.panel_placement_rejected(id, now);
                return None;
            }
            TypingEvent::Unstarted(id) => {
                self.typed(TypingEvent::Refused(id), now);
                return self.typed(TypingEvent::Hidden(id), now);
            }
            TypingEvent::Hidden(id) => {
                if let Some(peek) = &mut self.peek
                    && peek.hiding == Some(id)
                {
                    peek.hiding = None;
                }
                return None;
            }
            TypingEvent::Shown(id) => (id, PanelReport::Shown),
            TypingEvent::Activated(id) => (id, PanelReport::Activated),
            TypingEvent::Refused(id) => (id, PanelReport::Refused),
            TypingEvent::Deactivated(id, front) => (id, PanelReport::Left(front)),
            TypingEvent::Escape(id) => {
                self.panel_escape(id, EscapeFrom::Host, now);
                return None;
            }
            TypingEvent::Settings(id, press) => {
                if !self.quit
                    && self
                        .panel()
                        .is_some_and(|p| p.activated && p.opening.id() == id)
                {
                    return self.surface_settings(SettingsHost::Panel(id), press, now);
                }
                return None;
            }
        };
        let activated = matches!(report, PanelReport::Activated);
        if let Some(panel) = self.panel().filter(|p| p.opening.id() == id) {
            if panel.activated && report == PanelReport::Left(Front::Other) {
                self.connections.panel_blurred(id);
            }
            self.surface(Event::Panel(panel.opening, report), now);
            if report == PanelReport::Shown {
                self.forget_panel_placement(id);
            }
            if activated
                && self
                    .panel()
                    .is_some_and(|p| p.activated && p.opening.id() == id)
            {
                self.host_visited();
            }
        }
        None
    }

    /// Esc in the typing panel's opening `id`, which hides once the press reaches it.
    pub(super) fn panel_escape(&mut self, id: u64, from: EscapeFrom, now: Instant) {
        let panel = self.panel().filter(|panel| panel.opening.id() == id);
        if panel.is_some() && !self.escape_from(EscapePanel::Open, from, now) {
            return;
        }
        self.grant_host_dismissed(SettingsHost::Panel(id));
        if let Some(panel) = self.panel().filter(|panel| panel.opening.id() == id) {
            self.surface(Event::Panel(panel.opening, PanelReport::Dismissed), now);
        }
    }

    /// A press in a Settings host; choosing the bar's position may move the dock.
    fn surface_settings(
        &mut self,
        host: SettingsHost,
        press: SettingsPress,
        now: Instant,
    ) -> Option<Request> {
        match press {
            SettingsPress::Appearance { generation, change } => {
                self.appearance_pressed(generation, change);
            }
            SettingsPress::Voice { generation, press } => {
                self.voice_settings_pressed(host, generation, press);
            }
            SettingsPress::General { generation, press } => {
                return self.general_pressed(host, generation, press, now);
            }
            SettingsPress::Escape(field) => match host {
                SettingsHost::Panel(id) => self.panel_escape(id, EscapeFrom::Field(field), now),
                SettingsHost::Window(_) => {
                    self.escape_from(EscapePanel::Closed, EscapeFrom::Field(field), now);
                }
                SettingsHost::Welcome(_) => {}
            },
            SettingsPress::Privacy { generation, press } => {
                self.privacy_pressed(host, generation, press);
            }
            SettingsPress::Grant { generation, press } => {
                let admission = super::voice_settings::Admission { host, generation };
                self.grant_pressed(super::grants::GrantPage::Settings(admission), press);
            }
            SettingsPress::Pick { generation, input } => {
                let admission = super::voice_settings::Admission { host, generation };
                if self.settings_admitted(admission) {
                    self.pick(super::chat::pick::PickAt::Settings(admission), input);
                }
            }
            SettingsPress::Local { generation, press } => {
                let admission = super::voice_settings::Admission { host, generation };
                if self.local_chat && self.settings_admitted(admission) {
                    let pair = self
                        .session
                        .as_ref()
                        .filter(|session| session.open() && session.generation() == generation)
                        .map(|session| (&self.link, session));
                    self.prefs.apply_save(Save::Local(press), pair);
                }
            }
            SettingsPress::OpenDocument {
                generation,
                document,
            } => self.open_document(host, generation, document),
            SettingsPress::ConfirmErase { opening, models } => self.confirm_erase(opening, models),
        }
        None
    }

    pub(super) fn panel_hiding(&self) -> bool {
        self.peek.as_ref().is_some_and(|p| p.hiding.is_some())
    }

    pub(super) fn window_hiding(&self) -> bool {
        self.peek
            .as_ref()
            .is_some_and(|p| p.window_hiding.is_some())
    }

    pub(super) fn expects_window_binding(&self) -> bool {
        self.peek
            .as_ref()
            .is_some_and(|p| p.window_binding_expected)
    }

    /// Ends the host once; late receipts and requests cannot revive it.
    pub(super) fn close_surfaces(&mut self) -> [Option<Next>; 2] {
        let Some(peek) = self.peek.take() else {
            return [None, None];
        };
        [
            peek.surfaces.panel().map(|panel| {
                Next::Typing(TypingAsk::Hide {
                    opening: panel.opening.id(),
                    restore: false,
                })
            }),
            peek.surfaces
                .window()
                .map(|w| Next::Window(WindowAsk::Hide(w.generation))),
        ]
    }
}

#[cfg(test)]
mod tests {
    use kumochi_shell_core::presence::wanted::Tab;

    use super::*;

    /// The record's owner keeps nothing of the window before the last run's record is read, so
    /// this run's state can't read as the last run's. Mutation: keep before the read.
    #[test]
    fn nothing_of_the_window_is_kept_before_the_record_is_read() {
        let now = Instant::now();
        let mut peek = Peek::new(Reopen::Unread);
        assert!(
            peek.step(now, Event::OpenWindow(Tab::Chat), false)
                .1
                .is_none()
        );
        let generation = peek.surfaces.window().expect("asked").generation;
        let shown = Event::Window(generation, WindowReport::Shown);
        assert!(peek.step(now, shown, false).1.is_none(), "unread");
        assert!(peek.surfaces.window().is_some_and(|window| window.shown));
        peek.reopen = Reopen::Done;
        assert!(matches!(peek.keep(), Some(Next::KeepWindow(true))), "read");
    }

    #[test]
    fn a_dock_shows_at_its_bar_preview_and_keeps_its_place() {
        let area = [0, 0, 1440, 900];
        let left_half = Position::Along {
            edge: kumochi_protocol::message::DockEdge::Left,
            permille: kumochi_protocol::message::Permille::MID,
        };
        let there =
            DockGeometry::new(left_half, area, 1.0, Some(Visibility::Rest)).expect("a geometry");
        assert_eq!(
            DockGeometry::shown(
                Position::TopCenter,
                Some(left_half),
                area,
                1.0,
                Some(Visibility::Rest)
            ),
            Some(DockGeometry {
                position: Position::TopCenter,
                preview: Some(left_half),
                ..there
            })
        );
        assert_eq!(
            DockGeometry::shown(Position::TopCenter, None, area, 1.0, None),
            DockGeometry::new(Position::TopCenter, area, 1.0, None)
        );
    }

    #[test]
    fn an_open_peek_keeps_its_opening_and_a_reopen_takes_the_next() {
        let rest = DockGeometry::new(Position::TopCenter, [0, 0, 2560, 1392], 1.0, None)
            .expect("a geometry");
        let open = DockGeometry {
            visibility: Some(Visibility::Open),
            ..rest
        };
        let opening = |g: DockGeometry| g.peek_opening.map(NonZeroU64::get);
        let first = open.confirmed_after(Some(rest));
        assert_eq!(opening(first), Some(1));
        assert_eq!(opening(open.confirmed_after(Some(first))), Some(1));
        let closed = rest.confirmed_after(Some(first));
        assert_eq!(opening(closed), None);
        assert_eq!(opening(open.confirmed_after(Some(closed))), Some(2));
        LAST_PEEK_OPENING.set(u64::MAX);
        assert_eq!(opening(open.confirmed_after(None)), None);
    }

    /// Mutations: compare the place alone; the opening alone.
    #[test]
    fn a_pull_goes_on_only_in_the_same_opening_at_the_same_place() {
        let open = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 2560, 1392],
            1.0,
            Some(Visibility::Open),
        )
        .expect("a geometry");
        let pulled = open.confirmed_after(None);
        assert!(pulled.keeps_pull(open.confirmed_after(Some(pulled))));
        assert!(!pulled.keeps_pull(open.confirmed_after(None)), "reopened");
        let area = DockArea::from([0, 0, 2560, 1352]);
        assert!(!pulled.keeps_pull(DockGeometry { area, ..pulled }));
        let panel = Some(7);
        assert!(!pulled.keeps_pull(DockGeometry { panel, ..pulled }));
    }

    #[test]
    fn opening_a_window_does_not_hide_the_panel_until_native_arrival() {
        let now = Instant::now();
        let mut shell = Shell::new(super::super::LinkHandle::detached());
        let mut peek = Peek::new(Reopen::Unread);
        peek.surfaces.step(now, Event::Dock(DockState::Placed));
        let [Some(Effect::AskPanel { opening, .. }), ..] = peek.surfaces.step(now, Event::TrayOpen)
        else {
            panic!("a placed dock opens the panel");
        };
        for report in [PanelReport::Shown, PanelReport::Activated] {
            peek.surfaces.step(now, Event::Panel(opening, report));
        }
        shell.peek = Some(peek);
        shell.surface(Event::OpenWindow(Tab::Settings), now);
        assert_eq!(shell.panel().map(|panel| panel.opening), Some(opening));
    }

    #[test]
    fn opening_chat_preserves_the_last_presented_peek_in_screen_space() {
        let peek = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 1440, 900],
            1.0,
            Some(Visibility::Open),
        )
        .expect("valid monitor");
        let presented = peek.local_shape(peek.shapes.card());
        let panel = Presentation {
            panel: Some(1),
            peek: None,
        }
        .place(peek);
        assert_eq!(
            presented.map(f32::to_bits),
            panel.local_shape(panel.shapes.card()).map(f32::to_bits)
        );
        assert_eq!(peek.envelope, panel.envelope);
    }

    #[test]
    fn the_picture_outgrows_the_proxy_without_expanding_its_input() {
        let dock = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 1440, 900],
            1.0,
            Some(Visibility::Open),
        )
        .expect("valid monitor");
        assert_eq!(dock.proxy, [518, 0, 404, 188]);
        assert_eq!(dock.envelope, [428, 0, 584, 656]);
    }

    #[test]
    fn a_cancelled_arrival_cannot_draw_over_fullscreen_or_a_later_opening() {
        let mut picture = DockPicture::default();
        let panel = |id| Presentation {
            panel: Some(id),
            peek: Some(Visibility::Rest),
        };
        picture.request(panel(1));
        assert_eq!(
            picture.current(),
            Presentation {
                panel: None,
                peek: Some(Visibility::Rest)
            }
        );
        picture.request(Presentation::default());
        picture.admit(1);
        assert_eq!(picture.current(), Presentation::default());
        picture.request(panel(2));
        picture.admit(2);
        picture.admit(1);
        assert_eq!(picture.current(), panel(2));
    }
}
