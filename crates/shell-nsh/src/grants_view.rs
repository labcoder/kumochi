//! Permission rows, as Settings › Privacy shows them: each usable grant's name, what it's for, what
//! the system said last and the buttons that state allows, drawn from the pump's machine. Also the
//! visit every section that draws a row holds, which fences its presses. How it fits:
//! docs/development/permissions.md.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_shell_core::grants::{Access, ControlPane, Grant, How, Open, RowState, Witness};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    Accessible, IntoElement, ParentElement, Signal, Stored, Styled, announce_for_accessibility,
    cleanup, computed, dynamic, effect, font_scale, px, untracked, view,
};

use crate::platform::erase::Screen;
use crate::platform::shell::{GrantPress, Visit};
use crate::ui::button::{Kind, action};
use crate::ui::setting;
use crate::ui::text::caption;
use crate::ui::theme::{Size, length};
use crate::words::catalog;
use nsh_base::theme;

/// What the pump shows of its permission rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GrantsDisplay {
    pub(crate) rows: Vec<GrantRow>,
    /// How many attempts ended allowed, and the last one's grant: a row shown then says so.
    pub(crate) allowed: (u64, Option<Grant>),
    /// What this system calls the other apps' pane, for that row's path.
    pub(crate) pane: ControlPane,
}

/// The rows Settings › Privacy draws, in their order.
pub(crate) const SETTINGS: &[Grant] = &[
    Grant::Microphone,
    Grant::Keys,
    Grant::Screen,
    Grant::Control,
];

/// The rows Welcome draws: never the other apps', which nothing uses yet.
pub(crate) const WELCOME: &[Grant] = &[Grant::Microphone, Grant::Keys, Grant::Screen];

/// One row, with the feature's own fact its words need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GrantRow {
    pub(crate) grant: Grant,
    pub(crate) state: RowState,
    /// The feature lost its hold for want of the grant and gets it back only when Kumochi
    /// reopens: a read that says on needs the reopen line, and one that says off may be out of
    /// date.
    pub(crate) reopen: bool,
}

/// A row's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Allow,
    OpenSettings,
    CheckAgain,
    ShowSettings,
    AskMacos,
    NotNow,
}

/// What a row draws for its state: a status line, whether the path in words follows it, whether
/// the row waits on System Settings, and its buttons, each with whether it's disabled.
#[derive(Debug, PartialEq, Eq)]
struct Face {
    line: Option<Text>,
    path: bool,
    waiting: bool,
    buttons: Vec<(Button, bool)>,
}

fn face(row: &GrantRow) -> Face {
    let state = row.state;
    let face = |line, path, buttons: &[(Button, bool)]| Face {
        line,
        path,
        waiting: false,
        buttons: buttons.to_vec(),
    };
    match state.open {
        Some((_, Open::Checking | Open::Launching)) => face(
            None,
            false,
            &[(Button::Allow, true), (Button::NotNow, false)],
        ),
        Some((_, Open::Question)) => {
            face(Some(Text::GrantQuestion), false, &[(Button::NotNow, false)])
        }
        Some((_, Open::Settings(_))) => {
            let mut buttons = vec![(Button::ShowSettings, false)];
            if state.prompt {
                buttons.push((Button::AskMacos, false));
            }
            buttons.push((Button::NotNow, false));
            Face {
                line: Some(Text::GrantFinish),
                path: true,
                waiting: true,
                buttons,
            }
        }
        None if state.failed => face(
            Some(Text::GrantUnchecked),
            true,
            &[(Button::OpenSettings, false), (Button::CheckAgain, false)],
        ),
        None => match state.seen.access {
            Access::Unknown => face(None, false, &[]),
            Access::Off => {
                let line = match state.witness {
                    Witness::Lost => Text::GrantLost,
                    Witness::Asked if !row.reopen => Text::GrantAsked,
                    Witness::Asked | Witness::None | Witness::Refused => Text::GrantOff,
                };
                if state.unopened && state.prompt {
                    let buttons = [(Button::OpenSettings, false), (Button::AskMacos, false)];
                    face(Some(line), true, &buttons)
                } else if line == Text::GrantOff && state.prompt {
                    face(Some(line), false, &[(Button::Allow, false)])
                } else {
                    face(Some(line), true, &[(Button::OpenSettings, false)])
                }
            }
            Access::Limited => face(
                Some(Text::GrantLimited),
                true,
                &[(Button::OpenSettings, false)],
            ),
            Access::On if state.witness == Witness::Refused => face(
                Some(Text::GrantScreenRefused),
                true,
                &[(Button::OpenSettings, false)],
            ),
            Access::On if row.reopen => face(Some(Text::GrantReopen), false, &[]),
            Access::On => face(Some(Text::GrantAllowed), false, &[]),
        },
    }
}

/// A grant's own words: its name, what it's for, where System Settings keeps it, and what a screen
/// reader hears once it's allowed.
#[derive(Clone, Copy)]
struct Words {
    name: Text,
    purpose: Text,
    path: Text,
    allowed: Text,
}

fn words(grant: Grant, pane: ControlPane) -> Words {
    match grant {
        Grant::Microphone => Words {
            name: Text::VoiceMicrophone,
            purpose: Text::GrantMicrophonePurpose,
            path: Text::GrantMicrophonePath,
            allowed: Text::GrantMicrophoneAllowed,
        },
        Grant::Keys => Words {
            name: Text::GrantKeys,
            purpose: Text::GrantKeysPurpose,
            path: Text::GrantKeysPath,
            allowed: Text::GrantKeysAllowed,
        },
        Grant::Control => Words {
            name: Text::GrantControl,
            purpose: Text::GrantControlPurpose,
            path: match pane {
                ControlPane::Accessibility => Text::GrantControlPathAccessibility,
                ControlPane::DeviceControl => Text::GrantControlPathDevice,
                ControlPane::Override => Text::GrantControlPathOverride,
            },
            allowed: Text::GrantControlAllowed,
        },
        Grant::Screen => Words {
            name: Text::GrantScreen,
            purpose: Text::GrantScreenPurpose,
            path: Text::GrantScreenPath,
            allowed: Text::GrantScreenAllowed,
        },
    }
}

/// What a screen reader hears when `grant`'s attempt ends allowed: the row's limited line when
/// that is what it now reads.
fn said(display: &GrantsDisplay, grant: Grant) -> Text {
    if display
        .rows
        .iter()
        .any(|row| row.grant == grant && row.state.seen.access == Access::Limited)
    {
        Text::GrantLimited
    } else {
        words(grant, display.pane).allowed
    }
}

/// The name `grant`'s row shows, which also titles its helper's window.
pub(crate) fn name(grant: Grant) -> Text {
    words(grant, ControlPane::default()).name
}

impl Button {
    fn label(self) -> Text {
        match self {
            Self::Allow => Text::GrantAllow,
            Self::OpenSettings => Text::GrantOpenSettings,
            Self::CheckAgain => Text::GrantCheckAgain,
            Self::ShowSettings => Text::ShortcutShowSettings,
            Self::AskMacos => Text::GrantAskMacos,
            Self::NotNow => Text::ShortcutNotNow,
        }
    }

    fn press(self, row: &GrantRow, visit: &Visit, drawn: &'static [Grant]) -> Option<GrantPress> {
        let ask = |how| GrantPress::Ask {
            grant: row.grant,
            revision: row.state.revision,
            how,
            visit: visit.claim(),
        };
        Some(match self {
            Self::Allow => ask(How::Main),
            Self::OpenSettings | Self::ShowSettings => ask(How::Settings),
            Self::AskMacos => ask(How::Request),
            Self::CheckAgain => GrantPress::Check(drawn),
            Self::NotNow => GrantPress::NotNow(row.state.open?.0),
        })
    }
}

static NEXT_OPENING: AtomicU64 = AtomicU64::new(0);

/// A fresh opening, one per mounted section that draws a permission row, a revisit included.
pub(crate) fn opening() -> u64 {
    NEXT_OPENING.fetch_add(1, Ordering::Relaxed) + 1
}

/// The visit of a section mounted now under `opening`, and the route of its rows' presses, which
/// reach `ask` only from a focused window. The section's unmount or its window's lost focus
/// revokes the visit here, whatever the host does with the `Left` that follows; its showing, and
/// its window's focus coming back, read the rows it draws, `drawn`, again.
pub(crate) fn visit(
    opening: u64,
    ask: Rc<dyn Fn(GrantPress)>,
    drawn: &'static [Grant],
) -> (Visit, Rc<dyn Fn(GrantPress)>) {
    let visit = Visit::new(opening);
    let window = current_window();
    let (left, ended) = (Rc::clone(&ask), visit.clone());
    cleanup(move || {
        ended.revoke();
        left(GrantPress::Left(opening));
    });
    let (told, ended) = (Rc::clone(&ask), visit.clone());
    window.on_focus_change(move |now| {
        if now {
            told(GrantPress::Check(drawn));
        } else {
            ended.revoke();
            told(GrantPress::Left(opening));
        }
    });
    let focused: Rc<dyn Fn(GrantPress)> = Rc::new(move |press| {
        if window.state().is_some_and(|state| state.focused) {
            ask(press);
        }
    });
    untracked(|| focused(GrantPress::Check(drawn)));
    (visit, focused)
}

/// Every row the screen shows among `drawn`, read again when they show. Their buttons send
/// through `ask`, and are disabled while there's none. An attempt that ends allowed while they
/// show is announced once, by whichever view sharing `announced` sees it first from a window
/// that's shown.
pub(crate) fn rows(
    screen: Signal<Screen>,
    ask: Option<Rc<dyn Fn(GrantPress)>>,
    announced: Stored<u64>,
    drawn: &'static [Grant],
) -> impl IntoElement {
    let strings = catalog();
    let shown = computed(move || screen.with(|screen| Arc::clone(&screen.grants)));
    let live = ask.is_some();
    let (visit, ask) = visit(opening(), ask.unwrap_or_else(|| Rc::new(|_| {})), drawn);
    let window = current_window();
    let heard = Rc::new(Cell::new(untracked(|| shown.get().allowed.0)));
    let spoken = Rc::clone(&strings);
    effect(move || {
        let display = shown.get();
        let (count, grant) = display.allowed;
        // A count seen while hidden is spent here too, so showing the window again replays nothing.
        if count == heard.replace(count)
            || !untracked(|| window.state()).is_some_and(|state| state.visible && !state.minimized)
        {
            return;
        }
        let first = announced.with(|last| {
            let first = count > *last;
            *last = (*last).max(count);
            first
        });
        if first && let Some(grant) = grant {
            announce_for_accessibility(spoken.get(said(&display, grant)));
        }
    });
    dynamic(move || {
        let display = shown.get();
        view().children(
            display
                .rows
                .iter()
                .filter(|row| drawn.contains(&row.grant))
                .map(|row| {
                    row_view(
                        &strings,
                        *row,
                        words(row.grant, display.pane),
                        (&visit, &ask, live),
                        drawn,
                    )
                })
                .collect::<Vec<_>>(),
        )
    })
}

fn row_view(
    strings: &Strings,
    row: GrantRow,
    words: Words,
    (visit, ask, live): (&Visit, &Rc<dyn Fn(GrantPress)>, bool),
    drawn: &'static [Grant],
) -> nsh_core::element::AnyElement {
    let face = face(&row);
    let name = strings.get(words.name);
    let notes = view()
        .gap(px(2.0))
        .child(caption(strings.with_app(words.purpose)))
        .children(face.line.map(|line| {
            view()
                .flex_row()
                .items_start()
                .gap(px(4.0))
                .children(
                    matches!(line, Text::GrantAllowed | Text::GrantReopen).then(|| {
                        caption("✓")
                            .flex_shrink_0()
                            .text_color(|| theme().primary)
                            .accessibility_elements_hidden(true)
                    }),
                )
                .child(caption(strings.with_app(line)).min_w(px(0.0)))
        }))
        .children(face.path.then(|| caption(strings.with_app(words.path))));
    let buttons: Vec<_> = face
        .buttons
        .iter()
        .map(|&(button, disabled)| {
            let (ask, visit) = (Rc::clone(ask), visit.clone());
            let label = strings.get(button.label());
            let kind = if button == Button::NotNow {
                Kind::Secondary
            } else {
                Kind::Primary
            };
            action(
                label.clone(),
                kind,
                move || disabled || !live,
                move || {
                    if let Some(press) = button.press(&row, &visit, drawn) {
                        ask(press);
                    }
                },
            )
            .accessibility_label(strings.row_action(&name, &label))
        })
        .collect();
    let multiple = buttons.len() > 1;
    let drawn = setting::row(name, notes, move |_| {
        setting::action_strip().children(buttons)
    })
    .style_when(
        move || multiple || font_scale() > 1.0,
        |s| s.flex_col().items_stretch().gap(px(8.0)),
    );
    if face.waiting {
        view()
            .px(|| px(length(Size::GapGroupHeader, 8.0)))
            .border_1()
            .border_dashed()
            .border_color(|| theme().border)
            .rounded(px(8.0))
            .child(drawn)
            .into_element()
    } else {
        drawn.into_element()
    }
}

#[cfg(test)]
#[path = "grants_view_tests.rs"]
mod tests;
