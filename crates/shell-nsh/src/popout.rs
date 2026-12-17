//! Native window lifetime, separate from the view and from the surface reducer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use async_channel::Sender;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::{Intent, SettingsTarget};
use kumochi_shell_core::presence::wanted::{Generation, Tab, WindowReport};
use nsh_base::theme;
use nsh_core::JsonValue;
use nsh_core::desktop::{WindowKind, WindowPosition, WindowState};
use nsh_core::element::desktop::{
    Window, WindowRef, current_window, displays, open_window, window,
};
use nsh_core::element::{
    ElementRef, Interactive, IntoElement, Owner, ParentElement, Signal, Styled, effect,
    element_ref, native, px, reduce_motion, signal, size, spawn, timer, view,
};

use crate::platform::app::{APP_SHOWN_BY, app_window_attributes, ask};
use crate::platform::settings_view::Settings;
use crate::platform::shell::connections::Host;
use crate::platform::shell::{ANSWER, NativeEvent, WindowAsk, WindowEvent, chat};
use crate::platform::shortcut::PairedLease;
use crate::platform::surface_view::{Header, Mount, ViewPress, ViewState};
use crate::platform::{ADOPTED, Os, Panels as _, WINDOW_MARKER};
use crate::ui::kumo::view::HeaderKumo;

fn declaration() -> Window {
    let declared = window()
        .id("popout")
        .kind(WindowKind::Normal)
        .attributes(app_window_attributes())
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
    Shown,
    Minimized,
    Hiding,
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
    tab: Tab,
    target: Option<SettingsTarget>,
}

impl ShortcutRestore {
    fn current(&self) -> bool {
        !self.retired.load(Ordering::Acquire) && self.lease.current()
    }
}

struct Mounted {
    header: Header,
    field: ElementRef,
    writer: Cell<Option<u64>>,
}

pub(super) struct Popout {
    root: Owner,
    natives: Sender<NativeEvent>,
    window: RefCell<Option<WindowRef>>,
    life: Signal<Option<Life>>,
    focus_tab: Cell<Option<Tab>>,
    /// Where in Settings the next focus lands, set with the window ask.
    focus_target: Cell<Option<SettingsTarget>>,
    shortcut: RefCell<Option<ShortcutRestore>>,
    mounted: RefCell<Option<Rc<Mounted>>>,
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
    ) -> Rc<Self> {
        Rc::new(Self {
            root,
            natives,
            window: RefCell::default(),
            life: signal(None),
            focus_tab: Cell::default(),
            focus_target: Cell::default(),
            shortcut: RefCell::default(),
            mounted: RefCell::default(),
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
            Stage::Opening | Stage::Hiding => None,
        }
    }

    pub(super) fn ask(self: &Rc<Self>, ask: WindowAsk) {
        match ask {
            WindowAsk::Show {
                generation,
                tab,
                target,
            } => self.show(generation, tab, target),
            WindowAsk::RestoreShortcut {
                generation,
                tab,
                target,
                lease,
            } => {
                self.restore_shortcut(generation, tab, target, lease);
            }
            WindowAsk::Hide(generation) => self.hide(generation),
        }
    }

    fn show(self: &Rc<Self>, generation: Generation, tab: Tab, target: Option<SettingsTarget>) {
        self.cancel_shortcut();
        let current = self.life.get_untracked();
        if current.is_some_and(|life| life.stage == Stage::Hiding) {
            self.report(generation, WindowReport::Closed);
            return;
        }
        self.focus_tab.set(Some(tab));
        self.focus_target.set(target);
        let fresh = current.is_none_or(|life| life.generation != generation);
        if fresh {
            self.life.set(Some(Life {
                generation,
                stage: Stage::Opening,
            }));
        }
        let existing = self.window.borrow().clone();
        if let Some(window) = existing {
            if fresh && let Some(state) = window.state() {
                window.set_placement(state.placement);
            }
            // The tab shows at once, though a refused focus (Windows' foreground lock) delays
            // its field until the first real focus.
            if let Some(mounted) = self.mounted.borrow().as_ref() {
                if fresh {
                    mounted.header.admitted.set(false);
                }
                mounted
                    .header
                    .navigation
                    .set(self.view.selected(tab, target));
            }
            window.focus();
            if !fresh {
                self.report_state(window.state());
            }
        } else {
            let body = Rc::clone(self);
            let close = Rc::clone(self);
            let declared = declaration()
                .on_close_press(move |_| {
                    if let Some(life) = close.life.get_untracked() {
                        close.hide(life.generation);
                    }
                })
                .content(move || body.content());
            if let Some(window) = open_window(declared) {
                self.window.replace(Some(window));
            } else {
                self.closed(generation);
                return;
            }
        }
        if fresh {
            let this = Rc::clone(self);
            self.root.run(|| {
                spawn(async move {
                    timer(APP_SHOWN_BY).await;
                    if this.life.get_untracked()
                        == Some(Life {
                            generation,
                            stage: Stage::Opening,
                        })
                    {
                        this.hide(generation);
                    }
                })
            });
        }
    }

    fn restore_shortcut(
        self: &Rc<Self>,
        generation: Generation,
        tab: Tab,
        target: Option<SettingsTarget>,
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
        self.focus_tab.set(None);
        let request = ShortcutRestore {
            lease,
            retired: Arc::default(),
            tab,
            target,
        };
        self.shortcut.replace(Some(request.clone()));
        let native = request.clone();
        let this = Rc::clone(self);
        ask(
            move || Some(Os::popout_restore(|| native.current())),
            Some(Instant::now() + ANSWER),
            self.root,
            move |receipt| this.finish_shortcut(&request, receipt.flatten()),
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
                    .set(self.view.selected(request.tab, request.target));
                self.admit(life, &mounted);
            }
            mounted
                .header
                .navigate(Some(mounted.field), self.view, |n| match request.target {
                    Some(target) => n.settings(Some(target)),
                    None => n.choose(request.tab, Intent::Activated),
                });
        }
    }

    fn cancel_shortcut(&self) {
        if let Some(request) = self.shortcut.take() {
            request.retired.store(true, Ordering::Release);
        }
    }

    fn hide(self: &Rc<Self>, generation: Generation) {
        if self
            .life
            .get_untracked()
            .is_none_or(|life| life.generation != generation || life.stage == Stage::Hiding)
        {
            return;
        }
        self.life.set(Some(Life {
            generation,
            stage: Stage::Hiding,
        }));
        self.focus_tab.set(None);
        self.cancel_shortcut();
        if let Some(mounted) = self.mounted.borrow().as_ref() {
            mounted.header.admitted.set(false);
        }
        let window = self.window.borrow().clone();
        if let Some(window) = window {
            window.hide();
            let this = Rc::clone(self);
            ask(
                || Os::popout_hidden().then_some(()),
                Some(Instant::now() + ANSWER),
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
        if !hidden && let Some(window) = self.window.take() {
            self.mounted.take();
            window.close();
        }
        self.closed(generation);
    }

    fn closed(&self, generation: Generation) {
        self.life.set(None);
        self.report(generation, WindowReport::Closed);
    }

    fn report(&self, generation: Generation, report: WindowReport) {
        self.send(WindowEvent::Report(generation, report));
    }

    fn send(&self, event: WindowEvent) {
        drop(self.natives.try_send(NativeEvent::Window(event)));
    }

    fn admit(&self, life: Life, mounted: &Mounted) {
        if life.stage == Stage::Opening {
            mounted.writer.set(Some(self.view.claim()));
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
        if life.stage == Stage::Hiding {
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
        let Mounted { header, field, .. } = *mounted;
        if state.minimized && life.stage != Stage::Minimized {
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
                let target = self.focus_target.take();
                let tab = self.focus_tab.take();
                if let Some(target) = target {
                    header.navigate(Some(field), self.view, |n| n.settings(Some(target)));
                } else if let Some(tab) = tab {
                    header.navigate(Some(field), self.view, |n| n.choose(tab, Intent::Activated));
                }
            }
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
        let field = element_ref();
        let tab = self.focus_tab.get().unwrap_or(Tab::Chat);
        let header = Header::mounted(self.view.selected(tab, self.focus_target.get()));
        let mounted = Rc::new(Mounted {
            header,
            field,
            writer: Cell::default(),
        });
        self.mounted.replace(Some(Rc::clone(&mounted)));
        let watched = window.clone();
        let this = Rc::clone(self);
        let identity = Rc::clone(&mounted);
        effect(move || {
            let state = watched.state();
            this.life.get();
            if this.current_mount(&identity) {
                this.report_state(state);
            }
        });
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
                state.fence(),
            )
        });
        let contents = Mount {
            header,
            field,
            state,
            mood: Some(self.mood),
            settings: Some(self.settings),
            window: Some(window),
            kumo: Some(self.kumo.clone()),
            chat,
        }
        .bodies(self.press(), || {}, {
            let field = Rc::clone(self);
            move || field.escape()
        });
        let keys = Rc::clone(self);
        view()
            .size_full()
            .bg(|| theme().background)
            .on_key_down(move |event: &nsh_core::KeyEvent| keys.escape_sample(event))
            .child(
                native(WINDOW_MARKER)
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
