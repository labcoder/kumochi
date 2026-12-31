//! The helper over System Settings during a handoff: an arrow up at the pane's list, one line on
//! what to do there, **Not now**, and for a pane that takes a dragged app, Kumochi's own row to
//! drag. A panel that never takes the keyboard or brings Kumochi forward, floating on System
//! Settings' Space, placed inside its window's bottom right corner by `grants::place`, and shown
//! only while the follow says where that window is. How it fits: docs/development/permissions.md.

use std::cell::RefCell;
use std::rc::Rc;

use async_channel::Sender;
use kumochi_protocol::constants::ProductIdentity;
use kumochi_shell_core::grants::place::{Area, place};
use kumochi_shell_core::grants::{AttemptId, Grant, Guide};
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::color::Rgba;
use nsh_core::desktop::{
    WindowAttributes, WindowFrame, WindowFrameStyle, WindowKind, WindowLevel, WindowPosition,
    Workspaces,
};
use nsh_core::element::desktop::{WindowRef, displays, open_window, window};
use nsh_core::element::{
    Accessible, IntoElement, NativeEvent as TileEvent, Owner, ParentElement, Signal, SignalEquals,
    Styled, canvas, color, effect, native, point, px, signal, signal_with, size, untracked, view,
};
use nsh_core::{AccessibilityRole, Cursor, JsonValue};

use crate::platform::grants_view;
use crate::platform::shell::NativeEvent;
use crate::platform::{GRANT_TILE, GRANT_TILE_ENDED, GRANT_TILE_INK, GrantReport};
use crate::ui::button::{Kind, compact};
use crate::ui::glyph;
use crate::ui::text::body;
use crate::ui::theme::{Size, length};
use crate::words::catalog;

/// The helper's width in points, which lines its row up with the rows of System Settings' list.
const WIDTH: f32 = 484.0;
/// Around the helper's parts, and between them.
const PAD: f32 = 12.0;
const GAP: f32 = 8.0;
/// Two lines of body text.
const LINES: f32 = 40.0;
/// The row's height, as a row of System Settings' list.
const ROW: f32 = 40.0;

/// The handoff's helper, as the machine and the follow last said.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wanted {
    attempt: AttemptId,
    /// The row that was pressed, whose name titles the window.
    grant: Grant,
    guide: Guide,
    /// Where System Settings' window is, still and in front; none while it isn't.
    anchor: Option<Area>,
}

impl Wanted {
    /// The helper's size in points: two lines' room for what to do, and the row. The Mac's
    /// `NativeShell` draws text at one size, so the room is fixed.
    fn size(self) -> [f32; 2] {
        let row = if self.guide == Guide::Tile {
            GAP + ROW
        } else {
            0.0
        };
        [WIDTH, 2.0 * PAD + LINES + row]
    }
}

/// Where the helper's window should be.
#[derive(Debug, PartialEq)]
enum Target {
    /// No handoff: closed.
    Closed,
    /// A handoff, but nowhere to show: hidden, or not opened yet.
    Hidden,
    /// Shown, its top left here.
    At([f32; 2]),
}

/// The target for what's wanted, on the displays' visible areas.
fn target(wanted: Option<Wanted>, displays: &[Area]) -> Target {
    match wanted {
        None => Target::Closed,
        Some(wanted) => wanted
            .anchor
            .and_then(|anchor| place(anchor, wanted.size(), displays))
            .map_or(Target::Hidden, Target::At),
    }
}

/// The panel's frame for a handoff of `grant`'s row, titled with that row's name: never focused
/// or activating, above System Settings on its Space only.
pub(crate) fn attributes(grant: Grant) -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    attributes.title = Some(catalog().get(grants_view::name(grant)));
    attributes.frame = Some(WindowFrameStyle::None);
    for off in [
        &mut attributes.focusable,
        &mut attributes.activate,
        &mut attributes.resizable,
        &mut attributes.movable,
        &mut attributes.minimizable,
        &mut attributes.maximizable,
        &mut attributes.taskbar,
        &mut attributes.close_on_press,
        &mut attributes.close_on_escape,
    ] {
        *off = Some(false);
    }
    // Clear outside the card's round corners, which the shadow then follows.
    attributes.transparent = Some(true);
    attributes.shadow = Some(true);
    attributes.level = Some(WindowLevel::Floating);
    attributes.workspaces = Some(Workspaces::Current);
    attributes
}

/// The root's helper window, opened for a handoff and closed when it ends.
pub(crate) struct Helper {
    natives: Sender<NativeEvent>,
    wanted: Signal<Option<Wanted>>,
    window: RefCell<Option<WindowRef>>,
    /// The attempt whose helper was last placed to show, written at every placing; none while
    /// it's hidden or closed.
    placed: Signal<Option<AttemptId>>,
    /// Told whether the attempt's helper shows, which is what lets the grant be read while it
    /// does: shown once placed and the system reports its window on screen, and not shown at once
    /// when it's hidden, has no room or its open was refused.
    shown: Box<dyn Fn(AttemptId, bool)>,
}

impl Helper {
    /// Under `root`, which also places the helper again when the displays change.
    pub(crate) fn new(
        root: Owner,
        natives: Sender<NativeEvent>,
        shown: impl Fn(AttemptId, bool) + 'static,
    ) -> Rc<Self> {
        let helper = Rc::new(Self {
            natives,
            wanted: root.run(|| signal(None)),
            window: RefCell::default(),
            placed: root.run(|| signal_with(None, SignalEquals::Never)),
            shown: Box::new(shown),
        });
        let (placing, seeing) = (Rc::clone(&helper), Rc::clone(&helper));
        root.run(|| {
            effect(move || {
                let areas = areas();
                untracked(|| placing.place(&areas));
            });
            // Each placing waits for the system's word that the window is on screen; a window
            // the system hides or minimizes later stops the reads.
            effect(move || {
                let Some(attempt) = seeing.placed.get() else {
                    return;
                };
                let window = seeing.window.borrow().clone();
                let on_screen = window
                    .and_then(|window| window.state())
                    .is_some_and(|state| state.visible && !state.minimized);
                untracked(|| (seeing.shown)(attempt, on_screen));
            });
        });
        helper
    }

    /// The machine's helper for an attempt, or none once the handoff ends.
    pub(crate) fn set(&self, helper: Option<(AttemptId, Grant, Guide)>) {
        let next = helper.map(|(attempt, grant, guide)| Wanted {
            attempt,
            grant,
            guide,
            anchor: None,
        });
        self.wanted.set(next);
        self.place(&untracked(areas));
    }

    /// Where System Settings' window is for `attempt`, or nowhere to show.
    pub(crate) fn anchor(&self, attempt: AttemptId, anchor: Option<Area>) {
        let Some(wanted) = self
            .wanted
            .get_untracked()
            .filter(|wanted| wanted.attempt == attempt)
        else {
            return;
        };
        self.wanted.set(Some(Wanted { anchor, ..wanted }));
        self.place(&untracked(areas));
    }

    fn place(&self, displays: &[Area]) {
        let wanted = self.wanted.get_untracked();
        let target = target(wanted, displays);
        let window = self.window.borrow().clone();
        let placed = match (target, window) {
            (Target::At([x, y]), None) => {
                self.open(x, y, wanted.expect("only a wanted helper is placed"));
                self.window.borrow().is_some()
            }
            (Target::At([x, y]), Some(window)) => {
                window.set_bounds(WindowFrame {
                    x: Some(px(x)),
                    y: Some(px(y)),
                    ..WindowFrame::default()
                });
                window.show();
                true
            }
            (Target::Hidden, Some(window)) => {
                window.hide();
                false
            }
            (Target::Closed, Some(window)) => {
                self.window.take();
                window.close();
                false
            }
            (Target::Hidden | Target::Closed, None) => false,
        };
        let placed = wanted.filter(|_| placed).map(|wanted| wanted.attempt);
        if let (None, Some(wanted)) = (placed, wanted) {
            (self.shown)(wanted.attempt, false);
        }
        self.placed.set(placed);
    }

    /// Opens the panel at `x`, `y`; a refused open means no helper, and the row has everything.
    fn open(&self, x: f32, y: f32, wanted: Wanted) {
        let natives = self.natives.clone();
        let [width, height] = wanted.size();
        let opened = open_window(
            window()
                .id("grant-helper")
                .kind(WindowKind::Panel)
                .attributes(attributes(wanted.grant))
                .default_size(size(px(width), px(height)))
                .default_position(WindowPosition::At(point(px(x), px(y))))
                .content(move || content(wanted, natives.clone())),
        );
        self.window.replace(opened);
    }
}

/// The displays' visible areas, in desktop points; reading them subscribes to their changes.
fn areas() -> Vec<Area> {
    displays()
        .into_iter()
        .map(|display| {
            let bounds = display.visible_bounds;
            Area {
                x: bounds.origin.x.0,
                y: bounds.origin.y.0,
                width: bounds.size.width.0,
                height: bounds.size.height.0,
            }
        })
        .collect()
}

/// What to do in the pane, for `wanted`'s guide and row.
fn line(wanted: Wanted) -> String {
    let strings = catalog();
    strings.with_app(match (wanted.guide, wanted.grant) {
        (Guide::None, _) => return String::new(),
        (Guide::List, _) => Text::GrantHelperList,
        (Guide::Switch, _) => Text::GrantHelperSwitch,
        (Guide::Choose, _) => Text::GrantHelperChoose,
        (Guide::Tile, Grant::Screen) => Text::GrantHelperDragScreen,
        (Guide::Tile, Grant::Control) => Text::GrantHelperDragControl,
        // The microphone's pane takes no dragged app, so the machine never guides it to one.
        (Guide::Tile, Grant::Keys | Grant::Microphone) => Text::GrantHelperDragKeys,
    })
}

/// Kumochi's row, as a row of the list over it, under the name the list will show for this
/// edition: the slot stays, and the native view over it draws the icon and the name, which leave
/// with a drag and come back when it ends.
fn row(wanted: Wanted, natives: Sender<NativeEvent>) -> impl IntoElement {
    view()
        .relative()
        .h(px(ROW))
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .border_1()
        .border_color(|| theme().border)
        .bg(|| theme().secondary)
        .cursor(Cursor::Grab)
        .accessible(true)
        .role(AccessibilityRole::Image)
        .label(ProductIdentity::ACTIVE.display_name)
        .child(
            native(GRANT_TILE)
                .absolute()
                .inset_0()
                .accessibility_elements_hidden(true)
                .prop(GRANT_TILE_INK, || {
                    let Rgba { r, g, b, a } = color(theme().foreground).into();
                    JsonValue::from(vec![r, g, b, a])
                })
                .on_native_event(move |event: &TileEvent| {
                    if event.name.as_ref() == GRANT_TILE_ENDED {
                        drop(
                            natives
                                .try_send(NativeEvent::Grant(GrantReport::Dropped(wanted.attempt))),
                        );
                    }
                }),
        )
}

/// The helper for `wanted`, and Not now for the attempt it shows for when pressed.
fn content(wanted: Wanted, natives: Sender<NativeEvent>) -> impl IntoElement {
    let row = (wanted.guide == Guide::Tile).then(|| row(wanted, natives.clone()));
    let not_now =
        compact(catalog().get(Text::ShortcutNotNow), Kind::Quiet, || false).on_press(move || {
            drop(natives.try_send(NativeEvent::GrantNotNow(wanted.attempt)));
        });
    let arrow = canvas(|| glyph::path(glyph::UP, 20.0, theme().primary))
        .size(px(20.0))
        .accessibility_elements_hidden(true);
    view()
        .size_full()
        .p(px(PAD))
        .flex_col()
        .gap(px(GAP))
        .bg(|| theme().background)
        .border_1()
        .border_color(|| theme().border)
        .rounded(|| px(length(Size::RadiusCard, 12.0)))
        .child(
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .child(arrow)
                .child(body(line(wanted)).flex_1())
                .child(not_now),
        )
        .child(row)
}

#[cfg(test)]
#[path = "grant_helper_tests.rs"]
mod tests;
