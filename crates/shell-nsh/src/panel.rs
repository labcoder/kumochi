//! The typing panel: a `Panel` window the root opens at the shell's request, against the placed
//! dock, and reuses for every opening, and on the UI thread, never inside a dock turn, its frame,
//! its one activation per opening and the foreground's return.

use std::cell::{Cell, RefCell};
use std::pin::pin;
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_channel::Sender;
use kumochi_shell_core::presence::geometry::peek::RoundedRect;
use kumochi_shell_core::presence::kumo::Mood;
#[cfg(test)]
use kumochi_shell_core::presence::navigation::Navigation;
use kumochi_shell_core::presence::wanted::{Front, Landing, Tab};
use nsh_core::JsonValue;
use nsh_core::desktop::{
    WindowAttributes, WindowFrame, WindowKind, WindowPointerEvents, WindowPosition,
};
use nsh_core::element::desktop::{WindowRef, current_window, open_window, window};
use nsh_core::element::{
    ElementRef, Interactive, IntoElement, Owner, ParentElement, Signal, Styled, blocking, effect,
    element_ref, native, point, px, run_on_main_thread, signal, size, spawn, stored, timer,
    timer_until, view,
};

use crate::platform::app;
use crate::platform::box_editor::BoxEditor;
use crate::platform::settings_view::Settings;
use crate::platform::shell::{ANSWER, DockGeometry, NativeEvent, TypingAsk, TypingEvent, before};
use crate::platform::shortcut::PairedLease;
use crate::platform::surface_view::{Header, ViewState};
use crate::platform::{
    ADOPTED, ComposerFocus, Os, PANEL_MARKER, Panels as _, Watch as _, typing_view,
};
use crate::ui::motion::Reveal;

#[path = "panel/dismiss.rs"]
mod dismiss;
#[path = "panel/fit.rs"]
mod fit;
#[path = "panel/header.rs"]
mod header;
#[path = "panel/serving.rs"]
pub(crate) mod serving;

use fit::{Fit, Fitted};

/// The panel's frame against the dock: its rounded rectangle in physical pixels, and the scale.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    pub(super) shape: RoundedRect,
    scale: f32,
}

impl From<DockGeometry> for Placement {
    fn from(g: DockGeometry) -> Self {
        Self {
            shape: g.shapes.panel(),
            scale: g.scale,
        }
    }
}

impl Placement {
    /// The placement the dock confirms for `opening` now, on the UI thread.
    pub(super) fn confirmed(opening: u64) -> Option<Self> {
        Os::dock_geometry(opening).map(Self::from)
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "NSH takes f32 desktop points; the adapter checks the exact physical result"
    )]
    pub(super) fn points(self) -> [f32; 4] {
        self.shape.rect.map(|v| v as f32 / self.scale)
    }

    fn place(self, window: &WindowRef) {
        let [x, y, width, height] = self.points();
        window.set_bounds(WindowFrame {
            x: Some(px(x)),
            y: Some(px(y)),
            width: Some(px(width)),
            height: Some(px(height)),
            ..Default::default()
        });
    }
}

/// Takes no pointer input, keeping whatever else the window has.
fn passive() -> WindowAttributes {
    let mut attrs = WindowAttributes::default();
    attrs.pointer_events = Some(WindowPointerEvents::None);
    attrs
}

/// The panel's input attributes where Kumochi takes the foreground for it: focusable only while it
/// takes the pointer.
pub(crate) fn input_attributes(pointer: WindowPointerEvents) -> WindowAttributes {
    let mut attrs = WindowAttributes::default();
    attrs.focusable = Some(matches!(pointer, WindowPointerEvents::Auto));
    attrs.pointer_events = Some(pointer);
    attrs
}

#[derive(Clone)]
struct Arrival {
    opening: u64,
    due: Instant,
    stop: Sender<()>,
    shortcut: Option<PairedLease>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Admission {
    #[default]
    Placing,
    Shaping,
    Acquiring,
    Focusing,
    Confirming,
    Refused,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Close {
    Restoring(u64),
    Fading(u64),
    Hiding(u64),
}

impl Arrival {
    fn live(&self, now: Instant) -> bool {
        !self.stop.is_closed()
            && now < self.due
            && self.shortcut.as_ref().is_none_or(PairedLease::current)
    }
}

/// What the foreground step came to.
enum Acquired {
    /// What the UI thread reports for the opening.
    Told(TypingEvent, ComposerFocus),
    /// The dock confirmed a newer placement than the one the step was asked for.
    Replaced,
}

/// What installing the current placement's region came to.
pub(crate) enum Shaped {
    /// The region of this placement is installed.
    Installed(Placement),
    /// The placement or the opening is gone, or the deadline passed.
    Gone,
}

/// Where the foreground is while an opening is lost: an external window, by an identity the
/// backend chooses, only once it stays in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    Panel,
    Transient,
    Unknown,
    Elsewhere(usize),
}

/// The panel as the root holds it, on the engine thread.
pub(super) struct Panel {
    /// The pump, told what the panel reports.
    natives: Sender<NativeEvent>,
    /// The root, which owns the panel's tasks.
    root: Owner,
    /// Its window, kept across failed reopens that don't own its lifetime.
    window: RefCell<Option<WindowRef>>,
    /// The opening it serves, until it is asked to hide.
    opening: Cell<Option<u64>>,
    connections: Cell<Option<crate::platform::shell::connections::Visit>>,
    arriving: RefCell<Option<Arrival>>,
    reopening: Cell<bool>,
    window_life: Cell<Option<u64>>,
    /// Its field, once its content rendered.
    field: Cell<Option<ElementRef>>,
    editor: Cell<Option<BoxEditor>>,
    presentation: Option<(Reveal, Signal<Option<u64>>)>,
    mood: Option<Signal<Mood>>,
    settings: Option<Settings>,
    header: Cell<Option<Header>>,
    view: ViewState,
    draft_writer: Cell<u64>,
    /// Where this opening lands, when that isn't Chat.
    landing: Cell<Option<Landing>>,
    fit: Cell<Fit<Placement>>,
    admission: Cell<Admission>,
    closing: Cell<Option<Close>>,
    checking: Cell<Option<u64>>,
    ended: Cell<bool>,
    pub(super) dismiss_available: Signal<bool>,
    dismissal: Signal<Option<dismiss::Picker>>,
    dismiss_button: Cell<Option<ElementRef>>,
}

impl Panel {
    /// A panel with no window yet, reporting to `natives` from tasks `root` owns.
    #[cfg(test)]
    fn new(natives: Sender<NativeEvent>, root: Owner) -> Rc<Self> {
        Self::make(natives, root, None, None, None, ViewState::new())
    }

    pub(super) fn new_with_reveal(
        natives: Sender<NativeEvent>,
        root: Owner,
        reveal: Reveal,
        mood: Signal<Mood>,
        settings: Settings,
        view: ViewState,
    ) -> Rc<Self> {
        let panel = Self::make(
            natives,
            root,
            Some(reveal),
            Some(mood),
            Some(settings),
            view,
        );
        let watched = Rc::clone(&panel);
        effect(move || {
            if !reveal.panel_requested() && reveal.panel_content() <= 0.0 {
                watched.hide_if_due();
            }
        });
        panel
    }

    fn make(
        natives: Sender<NativeEvent>,
        root: Owner,
        reveal: Option<Reveal>,
        mood: Option<Signal<Mood>>,
        settings: Option<Settings>,
        view: ViewState,
    ) -> Rc<Self> {
        let (window, opening, field) = Default::default();
        Rc::new(Self {
            natives,
            root,
            window,
            opening,
            connections: Cell::default(),
            arriving: RefCell::default(),
            reopening: Cell::default(),
            window_life: Cell::default(),
            field,
            editor: Cell::default(),
            presentation: reveal.map(|r| (r, signal(None))),
            mood,
            settings,
            header: Cell::default(),
            view,
            draft_writer: Cell::default(),
            landing: Cell::default(),
            fit: Cell::default(),
            admission: Cell::default(),
            closing: Cell::default(),
            checking: Cell::default(),
            ended: Cell::default(),
            dismiss_available: signal(false),
            dismissal: signal(None),
            dismiss_button: Cell::default(),
        })
    }

    /// Carries out `ask`. A hide forgets the opening at once, so an open or show still on its way
    /// for it does nothing, and the window hides only if no later open took it meanwhile.
    pub(super) fn ask(self: &Rc<Self>, ask: TypingAsk) {
        self.ask_placed(ask, None);
    }

    pub(super) fn ask_placed(
        self: &Rc<Self>,
        ask: TypingAsk,
        permit: Option<kumochi_shell_core::presence::stage::admission::Permit>,
    ) {
        let panel = Rc::clone(self);
        match ask {
            TypingAsk::Open { opening, position }
            | TypingAsk::Reopen { opening, position }
            | TypingAsk::Back {
                opening, position, ..
            }
            | TypingAsk::OpenShortcut {
                opening, position, ..
            }
            | TypingAsk::NewTask {
                opening, position, ..
            } => {
                if self.ended.get() {
                    return;
                }
                let reopening = matches!(ask, TypingAsk::Reopen { .. });
                let (shortcut, landing) = match ask {
                    TypingAsk::OpenShortcut { shortcut, .. } => (Some(shortcut), None),
                    TypingAsk::Back { tab, .. } => (None, Some(Landing::Tab(tab))),
                    TypingAsk::NewTask { shortcut, .. } => (shortcut, Some(Landing::NewTask)),
                    _ => (None, None),
                };
                if shortcut.as_ref().is_some_and(|lease| !lease.current()) {
                    self.tell(TypingEvent::Unstarted(opening));
                    return;
                }
                let (arrival, stopped) =
                    self.begin_with_lease(opening, Instant::now(), shortcut, landing);
                self.reopening.set(reopening);
                let due = arrival.due;
                let waiting = Rc::clone(self);
                self.root.run(|| {
                    spawn(async move {
                        waiting
                            .await_arrival(opening, stopped, timer_until(due))
                            .await;
                    });
                });
                let task = move || {
                    if arrival.live(Instant::now()) {
                        Os::frame(opening, position, permit)
                    } else {
                        Some(Ok(None))
                    }
                };
                app::ask(task, Some(due), self.root, move |frame| {
                    match frame.flatten() {
                        Some(Err(_)) => {
                            if panel.opening.get() == Some(opening) {
                                panel.opening.set(None);
                                panel.stop_arrival();
                                panel.tell(TypingEvent::PlacementChanged(opening));
                            }
                        }
                        frame => panel.open(opening, frame.and_then(Result::ok).flatten()),
                    }
                });
            }
            TypingAsk::Hide { opening, .. } => {
                let Some(ask) = self.end_opening(&ask) else {
                    return;
                };
                self.closing.set(Some(Close::Restoring(opening)));
                let window = self.window.borrow().clone();
                if let Some(window) = window {
                    window.set(passive());
                }
                let task = move || Os::hide(&ask);
                app::ask(task, None, self.root, move |_| {
                    if panel.closing.get() == Some(Close::Restoring(opening)) {
                        if let Some(field) = panel.field.get() {
                            field.blur();
                        }
                        if panel.admission.get() == Admission::Refused {
                            panel.discard_unfinished(opening);
                        }
                        panel.closing.set(Some(Close::Fading(opening)));
                        panel.hide_if_due();
                    }
                });
            }
        }
    }

    fn end_opening(&self, ask: &TypingAsk) -> Option<TypingAsk> {
        let TypingAsk::Hide { opening, restore } = *ask else {
            return None;
        };
        if self.opening.get() != Some(opening) {
            return None;
        }
        self.close_dismissal();
        self.retire_connections();
        self.opening.set(None);
        if let Some(header) = self.header.get() {
            header.admitted.set(false);
        }
        if self.stop_arrival() {
            self.refuse_arrival(opening);
        }
        let restore = restore || self.admission.get() == Admission::Refused;
        Some(TypingAsk::Hide { opening, restore })
    }

    #[cfg(test)]
    fn begin(&self, opening: u64, now: Instant) -> (Arrival, async_channel::Receiver<()>) {
        self.begin_with_lease(opening, now, None, None)
    }

    fn begin_with_lease(
        &self,
        opening: u64,
        now: Instant,
        shortcut: Option<PairedLease>,
        landing: Option<Landing>,
    ) -> (Arrival, async_channel::Receiver<()>) {
        self.close_dismissal();
        self.retire_connections();
        self.stop_arrival();
        self.landing.set(landing);
        self.closing.set(None);
        self.fit.take();
        self.admission.set(Admission::Placing);
        if let Some((reveal, shown)) = self.presentation {
            if let Some(pending) = reveal.preparing {
                pending.set(Some(opening));
            }
            shown.set(None);
        }
        self.reset_composer();
        let (stop, stopped) = async_channel::bounded(1);
        let arrival = Arrival {
            opening,
            due: now + ANSWER,
            stop,
            shortcut,
        };
        self.arriving.replace(Some(arrival.clone()));
        self.opening.set(Some(opening));
        (arrival, stopped)
    }

    async fn await_arrival(
        &self,
        opening: u64,
        stopped: async_channel::Receiver<()>,
        deadline: impl Future<Output = ()>,
    ) {
        if before(pin!(stopped.recv()), deadline).await.is_none() {
            self.finish(opening, TypingEvent::Refused(opening), Instant::now());
        }
    }

    fn stop_arrival(&self) -> bool {
        let Some(arrival) = self.arriving.take() else {
            return false;
        };
        arrival.stop.close();
        true
    }

    fn discard_unfinished(&self, opening: u64) {
        if self.window_life.get() == Some(opening) {
            self.discard();
        }
    }

    fn discard(&self) {
        self.retire_connections();
        self.window_life.set(None);
        self.field.set(None);
        self.editor.set(None);
        if let Some(header) = self.header.take() {
            header.admitted.set(false);
        }
        self.window.take().iter().for_each(WindowRef::close);
    }

    fn retire_connections(&self) {
        if let Some(visit) = self.connections.take() {
            visit.retire();
        }
    }

    fn hide_if_due(self: &Rc<Self>) {
        let Some(Close::Fading(opening)) = self.closing.get() else {
            return;
        };
        let window = self.window.borrow().clone();
        if let Some(window) = window {
            if !self.ended.get()
                && self.admission.get() != Admission::Refused
                && self
                    .presentation
                    .is_some_and(|(r, _)| r.panel_requested() || r.panel_content() > 0.0)
            {
                return;
            }
            window.hide();
        }
        self.closing.set(Some(Close::Hiding(opening)));
        self.confirm_hidden(opening);
    }

    fn confirm_hidden(self: &Rc<Self>, opening: u64) {
        let panel = Rc::clone(self);
        app::ask(
            || Some(Os::panel_shown()),
            None,
            self.root,
            move |reply| {
                if panel.closing.get() != Some(Close::Hiding(opening)) {
                    return;
                }
                if reply == Some(Some(Some(false)))
                    || (reply == Some(Some(None)) && panel.window.borrow().is_none())
                {
                    panel.closing.set(None);
                    panel.tell(TypingEvent::Hidden(opening));
                } else if panel.window.borrow().is_some() {
                    panel.discard();
                    panel.confirm_hidden(opening);
                }
            },
        );
    }

    /// Quit skips any decorative withdrawal, including a withdrawal already underway.
    pub(super) fn end(self: &Rc<Self>) {
        self.ended.set(true);
        if let Some(opening) = self.opening.get() {
            self.ask(TypingAsk::Hide {
                opening,
                restore: false,
            });
        } else {
            self.hide_if_due();
        }
    }

    fn finish(&self, opening: u64, event: TypingEvent, now: Instant) {
        self.finish_with_focus(opening, event, now, ComposerFocus::Request);
    }

    fn finish_with_focus(
        &self,
        opening: u64,
        event: TypingEvent,
        now: Instant,
        focus: ComposerFocus,
    ) {
        let Some(arrival) = self.arriving.borrow_mut().take_if(|a| a.opening == opening) else {
            return;
        };
        let activated = event == TypingEvent::Activated(opening) && arrival.live(now);
        arrival.stop.close();
        if activated {
            self.draft_writer.set(self.view.claim());
            self.tell(event);
            if let Some(header) = self.header.get() {
                let asked = self.landing.take();
                let landing = asked.unwrap_or(Landing::Tab(Tab::Chat));
                header.navigation.set(self.view.selected(landing));
                header.admitted.set(true);
                if asked.is_some() || focus == ComposerFocus::Deferred {
                    let field = focus.early().is_none().then(|| self.field.get()).flatten();
                    header.navigate(field, self.view, |n| n.land(landing));
                }
            }
            if let Some((reveal, _)) = self.presentation
                && let Some(pending) = reveal.preparing
            {
                drop(nsh_core::element::request_animation_frame(move |_| {
                    if pending.get_untracked() == Some(opening) {
                        pending.set(None);
                    }
                }));
            }
        } else {
            self.refuse_arrival(opening);
            self.tell(TypingEvent::Refused(opening));
        }
    }

    fn refuse_arrival(&self, opening: u64) {
        // The UI thread may already hold the foreground before the engine receives its reply.
        let stage = self.admission.replace(Admission::Refused);
        if !matches!(
            stage,
            Admission::Acquiring | Admission::Focusing | Admission::Confirming
        ) {
            self.discard_unfinished(opening);
        }
    }

    /// Shows the panel at `frame`, in points, for `opening` unless a hide came first: its window
    /// opens the first time, already there and not activated, and moves and shows after. Escape,
    /// losing the focus and the quit close it, so it has no close of its own. No frame refuses the
    /// opening.
    fn open(self: &Rc<Self>, opening: u64, frame: Option<Placement>) {
        if !self
            .arriving
            .borrow()
            .as_ref()
            .is_some_and(|a| a.opening == opening && a.live(Instant::now()))
        {
            self.finish(opening, TypingEvent::Refused(opening), Instant::now());
            return;
        }
        let Some(frame) = frame else {
            self.finish(opening, TypingEvent::Refused(opening), Instant::now());
            return;
        };
        let frame = self.fit(|f| f.open(frame));
        let [x, y, width, height] = frame.points();
        let reused = self.window.borrow().clone();
        if let Some(window) = reused {
            window.set(Os::panel_input(WindowPointerEvents::None));
            frame.place(&window);
            window.show();
            if window.state().is_some_and(|state| state.visible) {
                self.activate(opening);
            }
            return;
        }
        let mut attributes = typing_view::panel_window_attributes();
        attributes.merge(&Os::panel_input(WindowPointerEvents::None));
        let panel = Rc::clone(self);
        self.window_life.set(Some(opening));
        let opened = open_window(
            window()
                .id("typing")
                .parent("main")
                .kind(WindowKind::Panel)
                .attributes(attributes)
                .default_size(size(px(width), px(height)))
                .default_position(WindowPosition::At(point(px(x), px(y))))
                .content(move || panel.content(opening)),
        );
        match opened {
            Some(window) if self.window_life.get() == Some(opening) => {
                self.window.replace(Some(window));
            }
            Some(stale) => stale.close(),
            None => self.finish(opening, TypingEvent::Refused(opening), Instant::now()),
        }
    }

    /// The panel's content: its marker and its field. Each time Windows shows it, the UI thread
    /// activates it for the opening it serves, and each loss of the focus is told.
    fn content(self: &Rc<Self>, life: u64) -> impl IntoElement + use<> {
        let window = current_window();
        let seen = stored(false);
        let (panel, watched) = (Rc::clone(self), window.clone());
        effect(move || {
            let visible = watched.state().is_some_and(|state| state.visible);
            let was_visible = seen.replace(visible);
            if !was_visible
                && visible
                && panel.window_life.get() == Some(life)
                && let Some(opening) = panel.opening.get()
            {
                panel.activate(opening);
            }
        });
        let panel = Rc::clone(self);
        window.on_focus_change(move |focused| {
            if !focused
                && panel.window_life.get() == Some(life)
                && let Some(opening) = panel.opening.get()
            {
                panel.close_dismissal();
                panel.check_departure(opening);
            }
        });
        let field = element_ref();
        if self.window_life.get() == Some(life) {
            self.field.set(Some(field));
        }
        // The pin makes the marker under the dock and moves it under the panel on the panel's first
        // frame, which it paints before it reports the first state.
        let adopted = move || JsonValue::Bool(window.state().is_some());
        let admitted = Rc::clone(self);
        let escape = Rc::clone(self);
        let presentation = self.presentation;
        let root = match (self.settings, presentation) {
            (Some(_), Some((reveal, _))) => {
                crate::ui::attention::watch(view(), reveal.panel_pointer)
            }
            _ => view(),
        };
        root.size_full()
            .on_mouse_enter(move |_: &nsh_core::MouseEvent| {
                if let Some((reveal, shown)) = presentation {
                    reveal.panel_hover.set(shown.get_untracked());
                }
            })
            .on_mouse_leave(move |_: &nsh_core::MouseEvent| {
                if let Some((reveal, _)) = presentation {
                    reveal.panel_hover.set(None);
                }
            })
            .on_key_down(move |key: &nsh_core::KeyEvent| escape.control_escape(life, key))
            .child(
                native(PANEL_MARKER)
                    .prop(ADOPTED, adopted)
                    .absolute()
                    .w(px(0.0))
                    .h(px(0.0)),
            )
            .child(
                view()
                    .size_full()
                    .style_with(move |s| {
                        if presentation.is_some_and(|(_, shown)| {
                            shown.get().is_some_and(|id| {
                                admitted.window_life.get() == Some(life)
                                    && (admitted.opening.get() == Some(id)
                                        || admitted.closing.get().is_some())
                            })
                        }) {
                            s.transition_opacity()
                                .duration(crate::ui::motion::LIGHT_MS)
                                .ease_out()
                                .opacity(1.0)
                        } else {
                            s.opacity(0.0)
                        }
                    })
                    .child(typing_view::composer_layer(
                        move || presentation.and_then(|(r, _)| r.composer_frame()),
                        self.with_dismissal(self.bodies(life, field), Os::cursor),
                    )),
            )
    }

    /// Escape in the mounted panel is reported for the current opening only once it was shown
    /// and while it is not refused. The shell begins a reopen without a UI round trip, so an Escape
    /// the UI sent before it served the reopen can be handled after `begin`; the engine dispatches it
    /// no later than the turn after the frame answer, before it can poll the shape answer that shows
    /// the panel.
    fn escape(self: &Rc<Self>, life: u64) {
        if self.window_life.get() == Some(life)
            && let Some(serial) = self
                .dismissal
                .with_untracked(|pick| pick.as_ref().map(|p| p.serial))
        {
            self.dismiss_escape(serial);
            return;
        }
        if self.window_life.get() == Some(life)
            && matches!(
                self.admission.get(),
                Admission::Acquiring | Admission::Focusing | Admission::Confirming
            )
            && let Some(opening) = self.opening.get()
        {
            self.tell(TypingEvent::Escape(opening));
        }
    }

    fn field_focused(self: &Rc<Self>, life: u64) {
        if self.window_life.get() != Some(life) || self.admission.get() != Admission::Focusing {
            return;
        }
        self.confirm_focus(ComposerFocus::Request);
    }

    fn confirm_focus(self: &Rc<Self>, focus: ComposerFocus) {
        let Some(arrival) = self.arriving.borrow().clone() else {
            return;
        };
        self.admission.set(Admission::Confirming);
        let opening = arrival.opening;
        let due = arrival.due;
        let panel = Rc::clone(self);
        app::ask(
            move || Some(arrival.live(Instant::now()) && Os::confirm_field(opening, focus.early())),
            Some(due),
            self.root,
            move |answer| {
                let event = if answer == Some(Some(true)) {
                    TypingEvent::Activated(opening)
                } else {
                    TypingEvent::Refused(opening)
                };
                panel.finish_with_focus(opening, event, Instant::now(), focus);
            },
        );
    }

    fn fit<R>(&self, change: impl FnOnce(&mut Fit<Placement>) -> R) -> R {
        let mut fit = self.fit.get();
        let result = change(&mut fit);
        self.fit.set(fit);
        result
    }

    /// The field holds the foreground once its activation was read back, until the opening ends.
    fn holds_foreground(&self) -> bool {
        matches!(
            self.admission.get(),
            Admission::Focusing | Admission::Confirming
        )
    }

    /// A display change moves the field within the same opening. Before the frame answer it is
    /// recorded, so the panel opens where the dock is now; during an arrival the step in flight
    /// follows it; a field that holds the foreground goes passive and is reshaped, never activated
    /// again. Only a lost placement ends the opening.
    pub(super) fn placed(self: &Rc<Self>, geometry: Option<DockGeometry>) {
        let Some(opening) = self.opening.get() else {
            return;
        };
        if self.admission.get() == Admission::Refused {
            return;
        }
        let placement = geometry
            .filter(|g| g.panel == Some(opening) && g.preview.is_none())
            .map(Placement::from);
        let Some(place) = placement else {
            if self.fit(|f| f.wanted()).is_some() {
                self.lost_placement(opening);
            }
            return;
        };
        if !self.fit(|f| f.want(place)) {
            return;
        }
        let Some(window) = self.window.borrow().clone() else {
            return;
        };
        place.place(&window);
        if self.holds_foreground() {
            window.set(passive());
            self.shape(opening);
        }
    }

    /// Installs the region of the placement the dock confirms for `opening` once its window fits it,
    /// then carries the opening on from its stage. One step is out at a time and follows the newest
    /// placement. An arrival's own steps keep its deadline; a field that holds the foreground is
    /// reshaped within its own.
    fn shape(self: &Rc<Self>, opening: u64) {
        if !self.fit(Fit::start) {
            return;
        }
        let due = self
            .arriving
            .borrow()
            .as_ref()
            .filter(|a| a.opening == opening && !self.holds_foreground())
            .map_or_else(|| Instant::now() + ANSWER, |a| a.due);
        // Until the arrival is shown, its field must also be laid out inside the identified panel.
        let field = (self.admission.get() == Admission::Shaping)
            .then(|| self.field.get().and_then(|f| f.node()));
        let panel = Rc::clone(self);
        app::ask(
            move || {
                if let Some(node) = field
                    && !node.is_some_and(Os::lays_out_in_panel)
                {
                    return None;
                }
                Os::ensure_shape(opening, due)
            },
            Some(due),
            self.root,
            move |answer| {
                if panel.opening.get() != Some(opening)
                    || panel.admission.get() == Admission::Refused
                {
                    return;
                }
                let installed = match answer.flatten() {
                    Some(Shaped::Installed(place)) => Some(place),
                    Some(Shaped::Gone) | None => None,
                };
                match panel.fit(|f| f.answer(installed)) {
                    Fitted::Current(place) => panel.shaped(opening, place),
                    Fitted::Again => panel.shape(opening),
                    Fitted::Lost => panel.lost_placement(opening),
                }
            },
        );
    }

    /// The current placement's region is installed: an arrival goes on to the foreground it has not
    /// taken yet, and a field that holds it takes the pointer again.
    fn shaped(self: &Rc<Self>, opening: u64, place: Placement) {
        let arrival = self
            .arriving
            .borrow()
            .clone()
            .filter(|a| a.opening == opening);
        match (arrival, self.admission.get()) {
            (Some(arrival), Admission::Shaping) => {
                if !arrival.live(Instant::now()) || self.window.borrow().is_none() {
                    self.finish(opening, TypingEvent::Refused(opening), Instant::now());
                    return;
                }
                if let Some((_, shown)) = self.presentation {
                    shown.set(Some(opening));
                }
                self.tell(TypingEvent::Shown(opening));
                self.admission.set(Admission::Acquiring);
                self.take_foreground(arrival, place);
            }
            (Some(arrival), Admission::Acquiring) => self.take_foreground(arrival, place),
            (_, Admission::Focusing | Admission::Confirming) => {
                if let Some(window) = self.window.borrow().clone() {
                    self.admit_input(&window);
                }
            }
            _ => {}
        }
    }

    /// The field holds the foreground: its window takes keys, and the pointer only once the newest
    /// placement's region is installed.
    fn admit_input(&self, window: &WindowRef) {
        let mut attributes = Os::panel_input(WindowPointerEvents::Auto);
        if !self.fit.get().current() {
            attributes.pointer_events = Some(WindowPointerEvents::None);
        }
        window.set(attributes);
    }

    fn lost_placement(self: &Rc<Self>, opening: u64) {
        if self.arriving.borrow().is_some() {
            self.finish(opening, TypingEvent::Refused(opening), Instant::now());
        } else {
            let panel = Rc::clone(self);
            app::after_file_window(self.root, move || {
                // A hide that came first ends the opening its own way.
                if panel.opening.get() == Some(opening) {
                    panel.discard();
                    panel.tell(TypingEvent::Deactivated(opening, Front::Other));
                }
            });
        }
    }

    /// Reports the visible window state and asks the UI thread to activate it for `opening`.
    /// The field takes the focus only once the panel is confirmed in
    /// front. A refusal closes the opening, keeping any window mounted by an earlier one.
    fn activate(self: &Rc<Self>, opening: u64) {
        let Some(arrival) = self
            .arriving
            .borrow()
            .as_ref()
            .filter(|a| a.opening == opening)
            .cloned()
        else {
            return;
        };
        if !arrival.live(Instant::now()) {
            self.finish(opening, TypingEvent::Refused(opening), Instant::now());
            return;
        }
        if self.admission.get() != Admission::Placing {
            return;
        }
        self.admission.set(Admission::Shaping);
        if self.fit(|f| f.wanted()).is_none() {
            self.finish(opening, TypingEvent::Refused(opening), Instant::now());
            return;
        }
        self.shape(opening);
    }

    /// Takes the foreground for the arrival's shaped `place`, unless the dock has replaced it since,
    /// which reshapes first; the UI thread activates an opening only once.
    fn take_foreground(self: &Rc<Self>, arrival: Arrival, place: Placement) {
        let opening = arrival.opening;
        let due = arrival.due;
        let panel = Rc::clone(self);
        let gate = arrival.clone();
        let field = self.early_composer();
        let show = if self.reopening.get() {
            Os::show_reopened
        } else {
            Os::show
        };
        let task = move || {
            if Os::dock_busy() {
                return None;
            }
            if !gate.live(Instant::now()) {
                return Some(Acquired::Told(
                    TypingEvent::Refused(opening),
                    ComposerFocus::Deferred,
                ));
            }
            match Placement::confirmed(opening) {
                Some(current) if current == place => {
                    show(opening, field).map(|(event, focused)| Acquired::Told(event, focused))
                }
                Some(_) => Some(Acquired::Replaced),
                None => Some(Acquired::Told(
                    TypingEvent::Refused(opening),
                    ComposerFocus::Deferred,
                )),
            }
        };
        app::ask(task, Some(due), self.root, move |answer| {
            let (event, early) = match answer.flatten() {
                Some(Acquired::Replaced) => {
                    if panel.admission.get() == Admission::Acquiring
                        && panel
                            .arriving
                            .borrow()
                            .as_ref()
                            .is_some_and(|a| a.opening == opening)
                    {
                        panel.shape(opening);
                    }
                    return;
                }
                Some(Acquired::Told(event, focused)) => (event, focused),
                None => (TypingEvent::Refused(opening), ComposerFocus::Deferred),
            };
            if event == TypingEvent::Activated(opening)
                && arrival.live(Instant::now())
                && panel.opening.get() == Some(opening)
                && let Some(window) = panel.window.borrow().clone()
                && panel.field.get().is_some_and(|f| f.node().is_some())
            {
                panel.admission.set(Admission::Focusing);
                panel.admit_input(&window);
                if early == ComposerFocus::Request {
                    if let Some(field) = panel.field.get() {
                        field.blur();
                        field.focus();
                    }
                } else {
                    panel.confirm_focus(early);
                }
                // The dock may have moved on while the foreground was taken.
                if !panel.fit.get().current() {
                    panel.shape(opening);
                }
            } else if event != TypingEvent::Shown(opening) {
                panel.finish(opening, TypingEvent::Refused(opening), Instant::now());
            }
        });
    }

    /// Watch only a lost opening, until it returns or the same external window stays in front.
    fn check_departure(self: &Rc<Self>, opening: u64) {
        if self.checking.replace(Some(opening)) == Some(opening) {
            return;
        }
        let panel = Rc::clone(self);
        self.root.run(|| {
            spawn(async move {
                let mut previous = None;
                loop {
                    timer(Duration::from_millis(80)).await;
                    if panel.opening.get() != Some(opening) || panel.window_life.get().is_none() {
                        break;
                    }
                    let found = run_on_main_thread(move || Os::depart(opening)).await;
                    match found {
                        Ok(Some(Location::Elsewhere(front))) if previous == Some(front) => {
                            if panel.opening.get() == Some(opening) {
                                drop(blocking(move || {
                                    tracing::debug!(
                                        opening,
                                        "the typing panel lost the keyboard to another app"
                                    );
                                }));
                                panel.tell(TypingEvent::Deactivated(opening, Front::Other));
                            }
                            break;
                        }
                        Ok(Some(Location::Elsewhere(front))) => previous = Some(front),
                        Ok(Some(Location::Transient | Location::Unknown)) => previous = None,
                        _ => break,
                    }
                }
                if panel.checking.get() == Some(opening) {
                    panel.checking.set(None);
                }
            });
        });
    }

    /// Tells the pump `event`; a pump that has ended needs nothing.
    fn tell(&self, event: TypingEvent) {
        self.natives.try_send(NativeEvent::Typing(event)).ok();
    }
}

#[cfg(test)]
#[path = "panel/tests.rs"]
mod tests;
#[cfg(test)]
pub(super) use tests::{assert_panel_growth, ring_fault};

#[cfg(test)]
#[path = "panel/large_text_tests.rs"]
mod large_text_tests;
