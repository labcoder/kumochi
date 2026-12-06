//! Native window lifetime, separate from the view and from the surface reducer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_channel::Sender;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::Intent;
use kumochi_shell_core::presence::wanted::{Generation, Tab, WindowReport};
use nsh_base::theme;
use nsh_core::JsonValue;
use nsh_core::desktop::{WindowKind, WindowPosition, WindowState};
use nsh_core::element::desktop::{
    Window, WindowRef, current_window, displays, open_window, window,
};
use nsh_core::element::{
    ElementRef, IntoElement, Owner, ParentElement, Signal, Styled, effect, element_ref, native, px,
    reduce_motion, signal, size, spawn, timer, view,
};

use super::surface_view::{Header, Mount, ViewPress, ViewState};
use super::{APP_SHOWN_BY, app_window_attributes, binding};
use crate::platform::settings_view::Settings;
use crate::platform::shell::connections::Host;
use crate::platform::shell::{NativeEvent, WindowAsk, WindowEvent};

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

pub(super) struct Popout {
    root: Owner,
    natives: Sender<NativeEvent>,
    window: RefCell<Option<WindowRef>>,
    life: Signal<Option<Life>>,
    focus_tab: Cell<Option<Tab>>,
    mounted: Cell<Option<(Header, ElementRef)>>,
    view: ViewState,
    mood: Signal<Mood>,
    settings: Settings,
}

impl Popout {
    pub(super) fn new(
        root: Owner,
        natives: Sender<NativeEvent>,
        view: ViewState,
        mood: Signal<Mood>,
        settings: Settings,
    ) -> Rc<Self> {
        Rc::new(Self {
            root,
            natives,
            window: RefCell::default(),
            life: signal(None),
            focus_tab: Cell::default(),
            mounted: Cell::default(),
            view,
            mood,
            settings,
        })
    }

    pub(super) fn ask(self: &Rc<Self>, ask: WindowAsk) {
        match ask {
            WindowAsk::Show { generation, tab } => self.show(generation, tab),
            WindowAsk::Hide(generation) => self.hide(generation),
        }
    }

    fn show(self: &Rc<Self>, generation: Generation, tab: Tab) {
        let current = self.life.get_untracked();
        if current.is_some_and(|life| life.stage == Stage::Hiding) {
            self.report(generation, WindowReport::Closed);
            return;
        }
        self.focus_tab.set(Some(tab));
        let fresh = current.is_none_or(|life| life.generation != generation);
        if fresh {
            self.life.set(Some(Life {
                generation,
                stage: Stage::Opening,
            }));
        }
        let existing = self.window.borrow().clone();
        if let Some(window) = existing {
            if fresh {
                if let Some(state) = window.state() {
                    window.set_placement(state.placement);
                }
                if let Some((header, _)) = self.mounted.get() {
                    header.admitted.set(false);
                    header.navigation.set(self.view.selected(tab));
                }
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

    fn hide(&self, generation: Generation) {
        if self
            .life
            .get_untracked()
            .is_none_or(|life| life.generation != generation)
        {
            return;
        }
        self.life.set(Some(Life {
            generation,
            stage: Stage::Hiding,
        }));
        self.focus_tab.set(None);
        if let Some((header, _)) = self.mounted.get() {
            header.admitted.set(false);
        }
        let window = self.window.borrow().clone();
        if let Some(window) = window {
            if window.state().is_none() {
                self.window.take();
                self.mounted.set(None);
                window.close();
                self.closed(generation);
                return;
            }
            window.hide();
            self.report_state(window.state());
        }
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

    fn report_state(&self, state: Option<WindowState>) {
        let Some(life) = self.life.get_untracked() else {
            return;
        };
        if life.stage == Stage::Hiding {
            if state.is_none_or(|s| !s.visible) {
                self.closed(life.generation);
            }
            return;
        }
        let Some(state) = state else { return };
        let Some((header, field)) = self.mounted.get() else {
            return;
        };
        if state.minimized && life.stage != Stage::Minimized {
            header.admitted.set(false);
            self.life.set(Some(Life {
                stage: Stage::Minimized,
                ..life
            }));
            self.report(life.generation, WindowReport::Minimized);
        } else if state.visible && state.focused {
            if life.stage != Stage::Shown {
                self.life.set(Some(Life {
                    stage: Stage::Shown,
                    ..life
                }));
                header.admitted.set(true);
                self.report(life.generation, WindowReport::Shown);
                let tab = self
                    .focus_tab
                    .take()
                    .unwrap_or_else(|| header.navigation.get_untracked().tab());
                header.navigate(Some(field), self.view, |n| n.choose(tab, Intent::Activated));
            } else if let Some(tab) = self.focus_tab.take() {
                header.navigate(Some(field), self.view, |n| n.choose(tab, Intent::Activated));
            }
        }
    }

    fn content(self: &Rc<Self>) -> impl IntoElement + use<> {
        let window = current_window();
        let field = element_ref();
        let tab = self.focus_tab.get().unwrap_or(Tab::Chat);
        let header = Header::mounted(self.view.selected(tab));
        self.mounted.set(Some((header, field)));
        let watched = window.clone();
        let this = Rc::clone(self);
        effect(move || {
            let state = watched.state();
            this.life.get();
            this.report_state(state);
        });
        let adopted = window.clone();
        let this = Rc::clone(self);
        let press = move |press| {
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
        };
        let state = self.view;
        let contents = Mount {
            header,
            field,
            state,
            mood: Some(self.mood),
            settings: Some(self.settings),
            window: Some(window),
        }
        .bodies(
            press,
            move |text| {
                if header.admitted.get_untracked() {
                    state.edit(text);
                }
            },
            || {},
            || {},
        );
        view()
            .size_full()
            .bg(|| theme().background)
            .child(
                native(binding::WINDOW_MARKER)
                    .prop(binding::ADOPTED, move || {
                        JsonValue::Bool(adopted.state().is_some())
                    })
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
}

#[cfg(test)]
mod tests;
