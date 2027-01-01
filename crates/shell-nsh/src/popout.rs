//! Native window lifetime, separate from the view and from the surface reducer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_channel::Sender;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::Focus;
use kumochi_shell_core::presence::wanted::{Generation, Landing, Tab, WindowReport};
use nsh_base::theme;
use nsh_core::JsonValue;
use nsh_core::desktop::{WindowAttributes, WindowKind, WindowPosition, WindowState};
use nsh_core::element::desktop::{
    Window, WindowRef, current_window, displays, open_window, window,
};
use nsh_core::element::{
    Element, ElementRef, Interactive, IntoElement, Owner, ParentElement, Signal, Spawned, Stored,
    Styled, effect, element_ref, native, provide_context, px, reduce_motion, run_on_main_thread,
    signal, size, spawn, stored, timer_until, untracked, view,
};
use nsh_core::time;

use crate::platform::app::{APP_SHOWN_BY, app_window_attributes, ask};
use crate::platform::settings_view::Settings;
use crate::platform::shell::connections::Host;
use crate::platform::shell::{ANSWER, NativeEvent, WindowAsk, WindowEvent, chat};
use crate::platform::shortcut::PairedLease;
use crate::platform::surface_view::{FieldLanding, Header, Mount, ViewPress, ViewState};
use crate::platform::{ADOPTED, Dock as _, Host as _, Os, Panels as _, WINDOW_MARKER};
use crate::ui::attention::watch_window;
use crate::ui::kumo::view::{HeaderKumo, Showing};

#[path = "popout/visibility.rs"]
pub(super) mod visibility;
use visibility::{SAMPLE, SHOWING, Sight};

const RECHECK: Duration = Duration::from_millis(50);

/// The pop-out activates the app only while it is the host, from its admission until it hides:
/// keys typed as it arrives stay with the box that still writes the draft, and its admitting focus
/// takes the keyboard on every backend.
fn hosting() -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    attributes.activate = Some(true);
    attributes
}

/// Shown, it leaves the keyboard where it is (`hosting`).
fn arriving() -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    attributes.activate = Some(false);
    attributes
}

fn declaration() -> Window {
    let mut attributes = app_window_attributes();
    attributes.merge(&arriving());
    let declared = window()
        .id("popout")
        .kind(WindowKind::Normal)
        .attributes(attributes)
        .default_size(size(px(920.0), px(720.0)))
        .default_position(WindowPosition::Center)
        .restore_bounds(true);
    if let Some(primary) = displays().into_iter().find(|d| d.primary) {
        declared.display(primary.id)
    } else {
        declared
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Opening,
    Reusing(Instant),
    Shown,
    Minimized,
    Hiding,
    Parked,
    Retiring,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Life {
    generation: Generation,
    stage: Stage,
}

#[derive(Clone)]
struct ShortcutRestore {
    lease: PairedLease,
    retired: Arc<AtomicBool>,
    landing: Landing,
}

impl ShortcutRestore {
    fn current(&self) -> bool {
        !self.retired.load(Ordering::Acquire) && self.lease.current()
    }
}

struct Mounted {
    header: Header,
    field: ElementRef,
    marker: ElementRef,
    reused: Cell<bool>,
    writer: Cell<Option<u64>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrivalProbe {
    Admission,
    Recheck,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Show {
    Fresh,
    Repeat,
}

pub(super) struct Popout {
    root: Owner,
    pub(super) quitting: Rc<Cell<bool>>,
    natives: Sender<NativeEvent>,
    window: RefCell<Option<WindowRef>>,
    life: Signal<Option<Life>>,
    focus_landing: Stored<Option<FieldLanding>>,
    shortcut: RefCell<Option<ShortcutRestore>>,
    mounted: RefCell<Option<Rc<Mounted>>>,
    serial: Cell<u64>,
    arrival_probe: Cell<Option<ArrivalProbe>>,
    probe_timer: RefCell<Option<Spawned<()>>>,
    view: ViewState,
    mood: Signal<Mood>,
    settings: Settings,
    kumo: HeaderKumo,
}

impl Popout {
    pub(super) fn new(
        root: Owner,
        natives: Sender<NativeEvent>,
        view: ViewState,
        mood: Signal<Mood>,
        settings: Settings,
        kumo: HeaderKumo,
        quitting: Rc<Cell<bool>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            root,
            quitting,
            natives,
            window: RefCell::default(),
            life: signal(None),
            focus_landing: stored(None),
            shortcut: RefCell::default(),
            mounted: RefCell::default(),
            serial: Cell::default(),
            arrival_probe: Cell::default(),
            probe_timer: RefCell::default(),
            view,
            mood,
            settings,
            kumo,
        })
    }

    pub(super) fn switchable(&self) -> Option<(WindowState, WindowRef)> {
        match self.life.get()?.stage {
            Stage::Shown | Stage::Minimized => {
                let window = self.window.borrow().clone()?;
                Some((window.state()?, window))
            }
            Stage::Opening
            | Stage::Reusing(_)
            | Stage::Hiding
            | Stage::Parked
            | Stage::Retiring => None,
        }
    }

    pub(super) fn ask(self: &Rc<Self>, ask: WindowAsk) {
        match ask {
            WindowAsk::Show {
                generation,
                landing,
            }
            | WindowAsk::ShowFromMenu {
                generation,
                landing,
            } => {
                if !self.show(generation, landing) && matches!(ask, WindowAsk::ShowFromMenu { .. })
                {
                    drop(run_on_main_thread(Os::tray_give_back));
                }
            }
            WindowAsk::RestoreShortcut {
                generation,
                landing,
                lease,
            } => {
                self.restore_shortcut(generation, landing, lease);
            }
            WindowAsk::Hide(generation) => self.hide(generation),
        }
    }

    fn show(self: &Rc<Self>, generation: Generation, landing: Landing) -> bool {
        let current = self.life.get_untracked();
        if self.quitting.get()
            && current.is_some_and(|life| matches!(life.stage, Stage::Parked | Stage::Reusing(_)))
        {
            return false;
        }
        if let Some(life) = current {
            match life.stage {
                Stage::Hiding | Stage::Retiring => {
                    if life.generation != generation {
                        self.report(generation, WindowReport::Closed);
                    }
                    return false;
                }
                Stage::Parked if life.generation == generation => return false,
                Stage::Reusing(due) if life.generation == generation && time::now() >= due => {
                    self.hide(generation);
                    return false;
                }
                _ => {}
            }
        }
        let existing = self.window.borrow().clone();
        self.cancel_shortcut();
        self.focus_landing
            .replace(Some(FieldLanding::OnFocus(landing)));
        let show = if current.is_some_and(|life| life.generation == generation) {
            Show::Repeat
        } else {
            Show::Fresh
        };
        let due = time::now() + APP_SHOWN_BY;
        let stage = match current {
            Some(life) if show == Show::Repeat => life.stage,
            Some(life) if matches!(life.stage, Stage::Parked | Stage::Reusing(_)) => {
                Stage::Reusing(due)
            }
            _ => Stage::Opening,
        };
        if show == Show::Fresh {
            self.arrival_probe.set(None);
            self.life.set(Some(Life { generation, stage }));
        }
        if let Some(window) = existing {
            self.focus_existing(&window, stage, show, landing, due);
        } else if matches!(stage, Stage::Reusing(_)) {
            self.hide(generation);
            return false;
        } else {
            let body = Rc::clone(self);
            let close = Rc::clone(self);
            let declared = declaration()
                .on_close_press(move |_| {
                    if let Some(life) = close.life.get_untracked()
                        && !matches!(life.stage, Stage::Parked | Stage::Retiring)
                    {
                        close.send(WindowEvent::Close(life.generation));
                        close.hide(life.generation);
                    }
                })
                .content(move || body.content());
            if let Some(window) = open_window(declared) {
                Os::opened();
                self.window.replace(Some(window));
            } else {
                self.life.set(None);
                self.report(generation, WindowReport::Closed);
                return false;
            }
        }
        if show == Show::Fresh {
            let this = Rc::clone(self);
            self.root.run(|| {
                spawn(async move {
                    timer_until(due).await;
                    // shortcut: a tray pick never admitted hides here without giving the menu's
                    // foreground back; its owner lets go at its own five seconds. Give it back
                    // here if that wait bites.
                    if this.life.get_untracked() == Some(Life { generation, stage })
                        && !(matches!(stage, Stage::Reusing(_)) && this.quitting.get())
                    {
                        this.hide(generation);
                    }
                })
            });
        }
        true
    }

    fn focus_existing(
        self: &Rc<Self>,
        window: &WindowRef,
        stage: Stage,
        show: Show,
        landing: Landing,
        due: Instant,
    ) {
        if show == Show::Fresh
            && let Some(state) = window.state()
        {
            window.set_placement(state.placement);
        }
        // The tab shows at once; a refused focus delays its field until the first real focus.
        let mounted = self.mounted.borrow().clone();
        if let Some(mounted) = &mounted {
            if show == Show::Fresh {
                mounted.header.admitted.set(false);
            }
            mounted.header.navigation.set(self.view.selected(landing));
        }
        // A parked window comes back without the keyboard and takes it once admitted. Any other
        // existing window is still the host, shown or minimized (a repeat, or a tray or peek
        // reopen under a new generation): its box still writes, so it takes the keyboard at once.
        if matches!(stage, Stage::Reusing(_)) {
            window.show();
        } else {
            window.focus();
        }
        match (stage, mounted) {
            (Stage::Reusing(_), Some(mounted)) => {
                mounted.reused.set(true);
                self.sample_arrival(&mounted, ArrivalProbe::Admission);
            }
            (Stage::Reusing(_), None) => {}
            (stage, Some(mounted)) if mounted.reused.get() => {
                if stage == Stage::Shown {
                    let waiting = self.request_sample(&mounted).map(|serial| {
                        self.expire_landing(serial, due);
                        FieldLanding::AwaitingSample {
                            landing,
                            serial,
                            due,
                        }
                    });
                    self.focus_landing.replace(waiting);
                }
            }
            _ if show == Show::Repeat => self.report_state(window.state()),
            _ => {}
        }
    }

    fn sample_arrival(&self, mounted: &Mounted, probe: ArrivalProbe) {
        self.arrival_probe
            .set(self.request_sample(mounted).map(|_| probe));
    }

    fn request_sample(&self, mounted: &Mounted) -> Option<u64> {
        self.arrival_probe.set(None);
        self.cancel_probe_timer();
        let serial = self.serial.get().checked_add(1)?;
        self.serial.set(serial);
        if self.quitting.get() || mounted.marker.node().is_none() {
            return None;
        }
        mounted.marker.command(SAMPLE, serial.into());
        Some(serial)
    }

    fn sampled(self: &Rc<Self>, mounted: &Rc<Mounted>, event: &nsh_core::element::NativeEvent) {
        if event.name.as_ref() != SAMPLE
            || self.quitting.get()
            || !self.root.is_live()
            || !self.current_mount(mounted)
            || mounted.marker.node().is_none()
        {
            return;
        }
        let Some((serial, sight)) = Sight::read(&event.data) else {
            return;
        };
        if serial != self.serial.get() {
            return;
        }
        let Some(life) = self.life.get_untracked() else {
            return;
        };
        let Stage::Reusing(due) = life.stage else {
            if let Some(FieldLanding::AwaitingSample {
                landing,
                serial: waiting,
                due,
            }) = self.focus_landing.get()
                && serial == waiting
            {
                self.cancel_probe_timer();
                let ready = time::now() < due
                    && matches!(life.stage, Stage::Shown | Stage::Minimized)
                    && matches!(sight, Sight::Visible | Sight::Focused);
                self.focus_landing
                    .replace(ready.then_some(FieldLanding::OnFocus(landing)));
                if ready && sight == Sight::Focused && life.stage == Stage::Shown {
                    self.land(mounted);
                }
            }
            return;
        };
        let Some(probe) = self.arrival_probe.take() else {
            return;
        };
        if time::now() >= due || sight == Sight::Minimized {
            self.hide(life.generation);
        } else if sight == Sight::Hidden {
            if probe == ArrivalProbe::Admission {
                self.recheck(mounted, life, serial, due);
            }
        } else {
            self.admit(life, mounted);
            if sight == Sight::Focused {
                self.land(mounted);
            }
        }
    }

    fn expire_landing(self: &Rc<Self>, serial: u64, due: Instant) {
        let this = Rc::clone(self);
        let task = self.root.run(|| {
            spawn(async move {
                timer_until(due).await;
                drop(this.probe_timer.take());
                this.focus_landing.with(|pending| {
                    pending.take_if(|landing| {
                        matches!(landing, FieldLanding::AwaitingSample { serial: waiting, .. }
                            if *waiting == serial)
                    });
                });
            })
        });
        self.probe_timer.replace(Some(task));
    }

    fn recheck(self: &Rc<Self>, mounted: &Rc<Mounted>, life: Life, serial: u64, due: Instant) {
        let at = time::now() + RECHECK;
        if at >= due {
            return;
        }
        let this = Rc::clone(self);
        let mounted = Rc::clone(mounted);
        let task = self.root.run(|| {
            spawn(async move {
                timer_until(at).await;
                drop(this.probe_timer.take());
                if time::now() < due
                    && this.life.get_untracked() == Some(life)
                    && this.serial.get() == serial
                    && this.current_mount(&mounted)
                {
                    this.sample_arrival(&mounted, ArrivalProbe::Recheck);
                }
            })
        });
        self.probe_timer.replace(Some(task));
    }

    fn cancel_probe_timer(&self) {
        if let Some(task) = self.probe_timer.take() {
            task.cancel();
        }
    }

    fn restore_shortcut(
        self: &Rc<Self>,
        generation: Generation,
        landing: Landing,
        lease: PairedLease,
    ) {
        if !lease.current()
            || !self.life.get_untracked().is_some_and(|life| {
                life.generation == generation
                    && matches!(life.stage, Stage::Shown | Stage::Minimized)
            })
        {
            return;
        }
        self.cancel_shortcut();
        self.arrival_probe.set(None);
        self.cancel_probe_timer();
        self.focus_landing.replace(None);
        let request = ShortcutRestore {
            lease,
            retired: Arc::default(),
            landing,
        };
        self.shortcut.replace(Some(request.clone()));
        let native = request.clone();
        let asked = Arc::new(AtomicBool::new(false));
        let due = time::now() + ANSWER;
        let this = Rc::clone(self);
        ask(
            move || {
                let asked = asked.swap(true, Ordering::Relaxed);
                let current = || time::now() < due && native.current();
                #[cfg(test)]
                if let Some(answer) = tests::RESTORE.get().filter(|_| current()) {
                    return answer(asked);
                }
                Os::popout_restore(asked, current)
            },
            Some(due),
            self.root,
            // An answer that is there as time runs out is heard before the timer is.
            move |receipt| {
                let receipt = receipt.flatten().filter(|_| time::now() < due);
                this.finish_shortcut(&request, receipt);
            },
        );
    }

    fn finish_shortcut(&self, request: &ShortcutRestore, receipt: Option<bool>) {
        let Some(request) = self
            .shortcut
            .borrow_mut()
            .take_if(|pending| Arc::ptr_eq(&pending.retired, &request.retired))
        else {
            return;
        };
        let restored = receipt == Some(true) && request.current();
        request.retired.store(true, Ordering::Release);
        if !restored {
            return;
        }
        let mounted = self.mounted.borrow().clone();
        if let (Some(life), Some(mounted)) = (self.life.get_untracked(), mounted) {
            if life.stage == Stage::Minimized {
                mounted
                    .header
                    .navigation
                    .set(self.view.selected(request.landing));
                self.admit(life, &mounted);
            }
            mounted
                .header
                .navigate(Some(mounted.field), self.view, |n| n.land(request.landing));
        }
    }

    fn cancel_shortcut(&self) {
        if let Some(request) = self.shortcut.take() {
            request.retired.store(true, Ordering::Release);
        }
    }

    fn hide(self: &Rc<Self>, generation: Generation) {
        if !self.life.get_untracked().is_some_and(|life| {
            life.generation == generation
                && matches!(
                    life.stage,
                    Stage::Opening | Stage::Reusing(_) | Stage::Shown | Stage::Minimized
                )
        }) {
            return;
        }
        self.arrival_probe.set(None);
        self.cancel_probe_timer();
        self.life.set(Some(Life {
            generation,
            stage: Stage::Hiding,
        }));
        self.focus_landing.replace(None);
        self.cancel_shortcut();
        if let Some(mounted) = self.mounted.borrow().as_ref() {
            mounted.header.admitted.set(false);
        }
        let window = self.window.borrow().clone();
        if let Some(window) = window {
            window.set(arriving());
            window.hide();
            let this = Rc::clone(self);
            ask(
                || Os::popout_hidden().then_some(()),
                Some(time::now() + ANSWER),
                self.root,
                move |receipt| this.finish_hide(generation, receipt == Some(Some(()))),
            );
        } else {
            self.finish_hide(generation, false);
        }
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native visibility readback"
    )]
    fn finish_hide(&self, generation: Generation, hidden: bool) {
        if self.life.get_untracked()
            != Some(Life {
                generation,
                stage: Stage::Hiding,
            })
        {
            return;
        }
        self.life.set(Some(Life {
            generation,
            stage: if hidden {
                Stage::Parked
            } else {
                Stage::Retiring
            },
        }));
        if hidden {
            self.report(generation, WindowReport::Closed);
        } else {
            let window = self.window.take();
            self.mounted.take();
            if let Some(window) = window {
                window.close();
            }
            self.send(WindowEvent::HideUnconfirmed(generation));
        }
    }

    fn report(&self, generation: Generation, report: WindowReport) {
        self.send(WindowEvent::Report(generation, report));
    }

    fn send(&self, event: WindowEvent) {
        drop(self.natives.try_send(NativeEvent::Window(event)));
    }

    fn admit(&self, life: Life, mounted: &Mounted) {
        if matches!(life.stage, Stage::Opening | Stage::Reusing(_)) {
            mounted.writer.set(Some(self.view.claim()));
            if let Some(window) = self.window.borrow().as_ref() {
                window.set(hosting());
                window.focus();
                // The box takes the text focus in the batch that gives its window the keyboard:
                // a key between the two reaches a window with no field to hear it. Its field
                // is the draft's by now, since a box not yet admitted is made again at once.
                let mut at = mounted.header.navigation.get_untracked();
                let landing = self.focus_landing.get().map(FieldLanding::target);
                if landing.is_some_and(|landing| at.land(landing) == Focus::Composer) {
                    mounted.field.focus();
                }
            }
        }
        self.life.set(Some(Life {
            stage: Stage::Shown,
            ..life
        }));
        self.report(life.generation, WindowReport::Shown);
        mounted.header.admitted.set(true);
    }

    fn report_state(self: &Rc<Self>, state: Option<WindowState>) {
        let Some(life) = self.life.get_untracked() else {
            return;
        };
        if !matches!(life.stage, Stage::Opening | Stage::Shown | Stage::Minimized) {
            return;
        }
        let Some(state) = state else { return };
        if state.minimized && life.stage == Stage::Opening {
            self.hide(life.generation);
            return;
        }
        let Some(mounted) = self.mounted.borrow().clone() else {
            return;
        };
        let header = mounted.header;
        if state.minimized && life.stage != Stage::Minimized {
            self.take_ready_landing();
            header.admitted.set(false);
            self.life.set(Some(Life {
                stage: Stage::Minimized,
                ..life
            }));
            self.report(life.generation, WindowReport::Minimized);
        } else if state.visible {
            // A refused focus (Windows' foreground lock) never hides the contents.
            if matches!(life.stage, Stage::Minimized | Stage::Opening) {
                self.admit(life, &mounted);
            }
            if state.focused {
                self.land(&mounted);
            }
        }
    }

    fn take_ready_landing(&self) -> Option<Landing> {
        self.focus_landing
            .with(|pending| pending.take_if(|landing| matches!(landing, FieldLanding::OnFocus(_))))
            .map(FieldLanding::target)
    }

    fn land(&self, mounted: &Mounted) {
        if let Some(landing) = self.take_ready_landing() {
            mounted
                .header
                .navigate(Some(mounted.field), self.view, |n| n.land(landing));
        }
    }

    fn current_mount(&self, identity: &Rc<Mounted>) -> bool {
        self.mounted
            .borrow()
            .as_ref()
            .is_some_and(|mount| Rc::ptr_eq(mount, identity))
    }

    fn chat_host(&self, mounted: &Rc<Mounted>) -> Option<chat::Host> {
        let Life {
            generation,
            stage: Stage::Shown,
        } = self.life.get()?
        else {
            return None;
        };
        (self.current_mount(mounted) && mounted.writer.get().is_some_and(|s| self.view.owns(s)))
            .then_some(chat::Host::Window(generation))
    }

    fn content(self: &Rc<Self>) -> impl IntoElement + use<> {
        let window = current_window();
        // Not told yet: Kumo moves until the Mac's marker says how much of the window shows.
        let showing = signal(false);
        provide_context(Showing(showing));
        let root = watch_window(view());
        let field = element_ref();
        let marker = element_ref();
        let landing = self
            .focus_landing
            .get()
            .map_or(Landing::Tab(Tab::Chat), FieldLanding::target);
        let header = Header::mounted(self.view.selected(landing), Some(self.focus_landing));
        let mounted = Rc::new(Mounted {
            header,
            field,
            marker,
            reused: Cell::default(),
            writer: Cell::default(),
        });
        self.mounted.replace(Some(Rc::clone(&mounted)));
        let watched = window.clone();
        let this = Rc::clone(self);
        let identity = Rc::clone(&mounted);
        effect(move || {
            let state = watched.state();
            untracked(|| {
                if this.current_mount(&identity) {
                    this.report_state(state);
                }
            });
        });
        let probe = Rc::clone(self);
        let identity = Rc::clone(&mounted);
        let adopted = window.clone();
        let state = self.view;
        let chat = state.chat.map(|conversation| {
            let this = Rc::clone(self);
            let identity = Rc::clone(&mounted);
            header.chat_mount(
                conversation,
                state.tasks(),
                move || this.chat_host(&identity),
                self.natives.clone(),
                state.presses(),
            )
        });
        let contents = Mount {
            header,
            field,
            editor: crate::platform::box_editor::BoxEditor::new(state.editors()),
            state,
            mood: Some(self.mood),
            settings: Some(self.settings),
            window: Some(window),
            dismiss_one: None,
            kumo: Some(self.kumo.clone()),
            chat,
        }
        .bodies(self.press(), || {}, {
            let field = Rc::clone(self);
            move || field.escape()
        });
        let keys = Rc::clone(self);
        root.size_full()
            .bg(|| theme().background)
            .on_key_down(move |event: &nsh_core::KeyEvent| keys.escape_sample(event))
            .child(
                native(WINDOW_MARKER)
                    .element_ref(&marker)
                    .on_native_event(move |event: &nsh_core::element::NativeEvent| {
                        if event.name.as_ref() == SHOWING {
                            showing.set(event.data == JsonValue::Bool(true));
                        }
                        probe.sampled(&identity, event);
                    })
                    .prop(ADOPTED, move || JsonValue::Bool(adopted.state().is_some()))
                    .absolute()
                    .w(px(0.0))
                    .h(px(0.0)),
            )
            .child(
                view()
                    .size_full()
                    .style_with(move |style| {
                        if reduce_motion() {
                            style
                        } else {
                            let shown = header.admitted.get();
                            let scale = if shown { 1.0 } else { 0.96 };
                            style
                                .transition_all()
                                .duration(crate::ui::motion::LIGHT_MS)
                                .ease_out()
                                .scale_x(scale)
                                .scale_y(scale)
                                .opacity(if shown { 1.0 } else { 0.0 })
                        }
                    })
                    .child(contents),
            )
    }

    /// What the shown window's view presses ask of the pump.
    fn press(self: &Rc<Self>) -> impl Fn(ViewPress) + Clone + 'static {
        let this = Rc::clone(self);
        move |press| {
            let Some(Life {
                generation,
                stage: Stage::Shown,
            }) = this.life.get_untracked()
            else {
                return;
            };
            match press {
                ViewPress::Move(tab) => this.send(WindowEvent::Back(generation, tab)),
                ViewPress::Settings(press) => this.send(WindowEvent::Settings(generation, press)),
                ViewPress::Connections(input) => drop(
                    this.natives
                        .try_send(NativeEvent::Connections(Host::Window(generation), input)),
                ),
            }
        }
    }

    fn escape_sample(&self, event: &nsh_core::KeyEvent) {
        if event.key == "Escape"
            && !event.repeat
            && !event.default_prevented
            && event.modifiers == nsh_core::keymap::Modifiers::default()
        {
            self.escape();
        }
    }

    /// Esc from the root or from the message field, whose keys the root never sees.
    fn escape(&self) {
        if let Some(Life {
            generation,
            stage: Stage::Shown,
        }) = self.life.get_untracked()
        {
            self.send(WindowEvent::Escape(generation));
        }
    }
}

#[cfg(test)]
#[path = "popout/tests.rs"]
mod tests;
