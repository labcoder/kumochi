//! Kumo's own window while he is off the peek: small, moved with him, and passing every click
//! through. The peek's mount opens it for a pull and shares its picture, and the peek leaves his
//! body out once he shows here. The label for the window he would be dropped on hangs under him. How
//! it works: docs/development/kumo.md, "The pull".

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kumochi_shell_core::platform::host::{Label, PhysicalRect};
use kumochi_shell_core::presence::kumo::{Body, HELD_WIDTH, SWING};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::theme;
use nsh_core::JsonValue;
use nsh_core::Points;
use nsh_core::desktop::{WindowKind, WindowPosition};
use nsh_core::element::desktop::{WindowRef, current_window, displays, open_window, window};
use nsh_core::element::{
    Accessible, FontWeight, Interactive, IntoElement, Memo, ParentElement, Signal, Styled, View,
    cleanup, computed, effect, font_scale, layout_rtl, native, next_frame, point, px, relative,
    run_on_main_thread, signal, size, spawn, text, untracked, view, when,
};
use nsh_core::geometry::Bounds;
use nsh_core::shader::Shader;

use super::view::{LateFrame, cloud};
use super::{BODY, BOX, Place, Words, pull_body};
use crate::platform::app::dock_window_attributes;
use crate::platform::shell::DockGeometry;
use crate::platform::shell::pull::{KumoPull, Off};
use crate::platform::shell::seat::{self, Pose};
use crate::platform::{ADOPTED, KUMO_MARKER};
use crate::ui::theme::{Size, length};
use crate::words::with_catalog;

/// The widest the label gets, its height and how far its top hangs under his floor, in points of the
/// display the window it names is on, where the person has text `size` times as large; a longer name is
/// cut short. Around its line of 20 points go 12 of its ground.
fn label_room(size: f64) -> [f64; 3] {
    [320.0 * size, 12.0 + 20.0 * size, 10.0]
}

/// How far his head is above his floor, in widths.
const HEAD: f64 = 0.68;

/// The surface under him where there is none: too far below to take his shadow, in body units.
const NOWHERE: f32 = -1e3;

/// The window in physical pixels: its size, where in it the centre of his floor stands, and the
/// box his picture draws in: its left, top and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sheet {
    size: [i32; 2],
    foot: [f64; 2],
    cloud: [i32; 4],
    label: [f64; 3],
}

impl Sheet {
    /// Room for him as he rests at `home` on the dock's display, `scale` of whose pixels make a
    /// point, and for him in the hand and his label, under him or over his head, on any display up
    /// to `largest` pixels a point, with text `text` times as large.
    /// Its corner at `home` is on a whole point, the only place the Mac puts a window, so he lands
    /// on the pixels his perch draws him at.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a few hundred pixels"
    )]
    pub(crate) fn new(home: Body, scale: f32, largest: f32, text: f32) -> Self {
        let largest = f64::from(largest.max(scale));
        let [across, rise, drop] = BOX.map(f64::from);
        let widest = home.width.max(HELD_WIDTH * largest * SWING);
        let unit = widest / f64::from(BODY);
        let step = f64::from(scale).ceil();
        let whole = |part: f64| ((part / step).ceil() * step + step) as i32;
        let room = label_room(f64::from(text));
        let [label, high, gap] = room.map(|part| part * largest);
        // Beside an edge all of the label is on one side of him, who can be half over that edge.
        let half = (across * unit).max(label + widest / 2.0);
        let over = (rise * unit).max(HEAD * widest + gap + high);
        let reach = [half, over];
        let [left, top] =
            [half - across * unit, over - rise * unit].map(|side| (side / step).floor() * step);
        let below = (drop * unit).max(gap + high);
        Self {
            size: [whole(2.0 * half), whole(over + below)],
            foot: [0, 1].map(|i| reach[i] + (home.floor[i] - reach[i]).rem_euclid(step)),
            cloud: [
                left as i32,
                top as i32,
                whole(2.0 * across * unit + step),
                whole((rise + drop) * unit + step),
            ],
            label: room,
        }
    }

    /// The window around `body`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a place on the desktop fits an i32"
    )]
    pub(crate) fn frame(self, body: Body) -> [i32; 4] {
        let [x, y] = [0, 1].map(|i| (body.floor[i] - self.foot[i]).round() as i32);
        let [width, height] = self.size;
        [x, y, width, height]
    }

    /// `body` in this window, `scale` of whose pixels make a point, over a `surface` that many body
    /// units above his floor.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a few hundred points"
    )]
    fn place(self, body: Body, surface: f32, scale: f64) -> Place {
        let [left, top, width, height] = self.cloud.map(|side| (f64::from(side) / scale) as f32);
        let [x, y] = self.foot.map(|side| (side / scale) as f32);
        let unit = (body.width / scale) as f32 / BODY;
        Place {
            frame: [left, top, width, height],
            k: [x - left, y - top, unit, surface],
            reach: (y - top) / unit,
            peek_share: 1.0,
            ..Place::default()
        }
    }
}

/// What the peek's mount draws him with.
#[derive(Clone)]
pub(super) struct Picture {
    pub(super) program: Option<Shader>,
    /// Him as the peek places him, off it or not.
    pub(super) perch: Memo<Option<Place>>,
    pub(super) words: Signal<Words>,
    pub(super) drawn: Memo<bool>,
}

/// Opens his window while `lifted` has him off the peek, and says when he shows there instead.
pub(super) fn off_the_peek(
    lifted: Signal<Option<Off>>,
    geometry: Signal<Option<DockGeometry>>,
    pulls: KumoPull,
    picture: Picture,
) -> Memo<bool> {
    let shown = signal(Off::default());
    let live = signal(false);
    // The one answer to which window shows him, so a commit never has him in both or in neither.
    let away = computed(move || live.get() && lifted.with(Option::is_some));
    // A window that couldn't open isn't asked for again before he is home.
    let tried = Cell::new(false);
    let open: Rc<RefCell<Option<WindowRef>>> = Rc::default();
    let close = {
        let open = Rc::clone(&open);
        let pulls = pulls.clone();
        move || {
            if let Some(window) = open.take() {
                window.close();
                pulls.window_closed();
            }
        }
    };
    cleanup(close.clone());
    effect(move || {
        let Some(at) = lifted.get() else {
            tried.set(false);
            if open.borrow().is_some() {
                let close = close.clone();
                // He is on the peek again, and this one goes once that has shown. Another pull
                // before then runs this effect again, which drops the task.
                spawn(async move {
                    next_frame().await;
                    next_frame().await;
                    close();
                });
            }
            return;
        };
        shown.set(at);
        if tried.get() || open.borrow().is_some() {
            return;
        }
        let Some(g) = geometry.get_untracked() else {
            return;
        };
        // Only a pull off the open peek opens it.
        let Some(home) = pull_body(g) else {
            return;
        };
        live.set(false);
        tried.set(true);
        // shortcut: a display of a larger scale plugged in, or larger text chosen, while he is away can
        // cut him or his label off until he has been home; size it again then if anybody meets that.
        let scales = untracked(displays);
        let largest = scales.iter().map(|display| display.scale_factor);
        let largest = largest.fold(g.scale, f32::max);
        let sheet = Sheet::new(home, g.scale, largest, untracked(font_scale));
        let opened = untracked(|| open_at(sheet, g.scale, shown, (live, away), picture.clone()));
        if opened.is_some() {
            pulls.window_opened();
        }
        open.replace(opened);
    });
    away
}

/// The window around him as `off` has him, which shows him while he is `away`; `live` once it can.
/// None if it can't open: the peek goes on drawing him.
#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "a place on the desktop fits points"
)]
fn open_at(
    sheet: Sheet,
    scale: f32,
    off: Signal<Off>,
    (live, away): (Signal<bool>, Memo<bool>),
    picture: Picture,
) -> Option<WindowRef> {
    let [x, y, width, height] = sheet
        .frame(off.get_untracked().body)
        .map(|side| px(side as f32 / scale));
    open_window(
        window()
            .id("kumo")
            .kind(WindowKind::Panel)
            .attributes(dock_window_attributes())
            .default_size(size(width, height))
            .default_position(WindowPosition::At(point(x, y)))
            .content(move || content(sheet, scale, off, (live, away), &picture)),
    )
}

fn content(
    sheet: Sheet,
    scale: f32,
    off: Signal<Off>,
    (live, away): (Signal<bool>, Memo<bool>),
    picture: &Picture,
) -> impl IntoElement + use<> {
    let own = current_window();
    let adopted = {
        let own = own.clone();
        computed(move || own.state().is_some())
    };
    // The system reports the window before it shows it.
    let on_screen = computed(move || {
        own.state()
            .is_some_and(|state| state.visible && !state.minimized)
    });
    let ready = signal(false);
    let placed = follow(sheet, scale, off, adopted);
    // Seated, he hides with the window he sits on, and the peek doesn't take him for that.
    let seated = computed(move || off.with(|off| off.seat.is_some()));
    effect(move || live.set((on_screen.get() || seated.get()) && ready.get() && placed.get()));
    let (perch, drawn) = (picture.perch, picture.drawn);
    // How many pixels make a point in this window, from its own width: its state says so only once a
    // move settles, and he may be carried across displays without a pause.
    let points = signal(0.0);
    let here = computed(move || {
        let points = points.get();
        if points > 0.0 {
            f64::from(sheet.size[0]) / points
        } else {
            f64::from(scale)
        }
    });
    let place = computed(move || {
        let Off { body, seat, .. } = off.get();
        let surface = match seat {
            Some(seat) => -fall(body, seat.body),
            None => perch.with(|perch| {
                perch
                    .filter(|perch| perch.drawn())
                    .map_or(NOWHERE, |perch| perch.k[3])
            }),
        };
        let place = sheet.place(body, surface, here.get());
        Some(if away.get() { place } else { place.vacated() })
    });
    let refused = signal(false);
    let cloud = cloud(
        picture.program.clone(),
        place,
        picture.words,
        (computed(move || drawn.get() && !refused.get()), refused),
        LateFrame::Elsewhere,
        move || {
            if !ready.get_untracked() {
                ready.set(true);
            }
        },
    );
    let cloud = view().absolute().child(cloud).style_with(move |style| {
        let [left, top, width, height] = place.with(|place| place.unwrap_or_default().frame);
        style.left(px(left)).top(px(top)).w(px(width)).h(px(height))
    });
    // The label is as big as on the display of the window it names, whichever one this window counts
    // as being on.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a ratio of display scales"
    )]
    let zoom = computed(move || {
        let offer = off.with(|off| off.offer);
        offer.map_or(1.0, |offer| (offer.scale() / here.get()) as f32)
    });
    view()
        .size_full()
        .on_layout(move |bounds: &Bounds<Points>| points.set(f64::from(bounds.size.width.0)))
        .pointer_events(nsh_core::PointerEvents::None)
        .accessibility_elements_hidden(true)
        .child(
            native(KUMO_MARKER)
                .prop(ADOPTED, move || JsonValue::Bool(adopted.get()))
                .absolute()
                .w(px(0.0))
                .h(px(0.0)),
        )
        .child(cloud)
        .child(label(off, (away, zoom), move || {
            let Off { body, offer, .. } = off.get();
            offer.map_or([0.0; 5], |offer| {
                hung(sheet, body, offer.area, [offer.scale(), here.get()])
            })
        }))
}

/// Takes the window to each pose `off` has him in, once it is `adopted`. It opens where he was, so
/// nothing shows until one of those moves has worked, which is what this answers.
fn follow(sheet: Sheet, scale: f32, off: Signal<Off>, adopted: Memo<bool>) -> Signal<bool> {
    let placed = signal(false);
    // This opening's own answers: one for a window since closed is told to nobody.
    let (told, answers) = async_channel::unbounded();
    spawn(async move {
        while let Ok(there) = answers.recv().await {
            if there {
                placed.set(true);
                return;
            }
        }
    });
    let last = Cell::new(None);
    effect(move || {
        let Off { body, seat, .. } = off.get();
        // At rest his body can still differ from the last pose's in the same whole pixels.
        let still = seat.is_some_and(|seat| seat.body == body);
        let seat = seat.map(|seat| seat.revision);
        let next = Some((sheet.frame(body), seat, still));
        // Moved after this commit's views are mounted, the marker's pin among them.
        if adopted.get() && last.replace(next) != next {
            let pose = Pose {
                sheet,
                scale,
                body,
                seat,
                still,
                told: told.clone(),
            };
            drop(run_on_main_thread(move || {
                #[cfg(test)]
                pose.told.try_send(tests::placed(&pose)).ok();
                seat::pose(pose);
            }));
        }
    });
    placed
}

/// How far `body` is from `seat`, in his own body units.
#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "a distance on the desktop fits an f32"
)]
fn fall(body: Body, seat: Body) -> f32 {
    let [across, down] = [0, 1].map(|i| body.floor[i] - seat.floor[i]);
    (across.hypot(down) / body.width) as f32 * BODY
}

/// Where the label is in his window around `body`: its left, top and size in points of that window,
/// `here` pixels each. `scale` pixels make a point where the window it names is. It hangs under him,
/// or over his head where `area` ends too soon below, and moves in from the sides of `area`, cut only
/// if it is wider, so it can always be read there. Last comes how much more of it is on his left than
/// on his right.
#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "small whole sizes"
)]
fn hung(sheet: Sheet, body: Body, area: PhysicalRect, [scale, here]: [f64; 2]) -> [f32; 5] {
    let [width, height, gap] = sheet.label.map(|part| part * scale);
    let [x, y, ..] = sheet.frame(body);
    let [left, right, bottom] = [area.left - x, area.right - x, area.bottom - y].map(f64::from);
    let [foot, floor] = sheet.foot;
    let under = floor + gap;
    let top = if under + height <= bottom {
        under
    } else {
        (floor - HEAD * body.width - gap - height).max(0.0)
    };
    let width = width.min(right - left).max(0.0);
    let left = (foot - width / 2.0).min(right - width).max(left);
    let lean = 2.0 * (foot - left) - width;
    [left, top, width, height, lean].map(|side| (side / here) as f32)
}

/// The label for the window he would be dropped on, at `frame` in his own. Once it has shown,
/// that window can take him.
fn label(
    off: Signal<Off>,
    (away, zoom): (Memo<bool>, Memo<f32>),
    frame: impl Fn() -> [f32; 5] + Copy + 'static,
) -> impl IntoElement {
    let offer = computed(move || off.with(|off| off.offer).filter(|_| away.get()));
    effect(move || {
        let Some(offer) = offer.get() else {
            return;
        };
        // Another offer before then runs this again, which drops the task.
        spawn(async move {
            next_frame().await;
            next_frame().await;
            #[cfg(test)]
            tests::LABELLED.with_borrow_mut(|shown| shown.push(offer.watch));
            drop(run_on_main_thread(move || seat::shown(offer.watch)));
        });
    });
    when(
        move || offer.with(Option::is_some),
        move || {
            let name = text(move || {
                offer.with(|offer| {
                    offer.map_or_else(String::new, |offer| {
                        with_catalog(|words| drop_on(words, &offer.label))
                    })
                })
            })
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(move || px(length(Size::TextBody, 14.0) * zoom.get()))
            .line_height(move || px(length(Size::LeadingBody, 20.0) * zoom.get()))
            .text_color(|| theme().foreground);
            // A row starts on the right where the person reads from right to left.
            let lean = computed(move || frame()[4] * if layout_rtl() { -1.0 } else { 1.0 });
            row(name, zoom, lean).style_with(move |style| {
                let [left, top, width, height, _] = frame();
                style.left(px(left)).top(px(top)).w(px(width)).h(px(height))
            })
        },
    )
}

/// `name` on its own ground, in the middle of its row without the `lean` before it, or after it if
/// that is below nothing. A longer name takes that room too.
fn row(name: nsh_core::element::Text, zoom: Memo<f32>, lean: Memo<f32>) -> View {
    let room = move |way: f32| px((lean.get() * way).max(0.0));
    let beside = |way| view().flex_shrink(1.0).w(move || room(way));
    let ground = view()
        .max_w(relative(1.0))
        .style_with(move |style| {
            let [across, down, corner] = [12.0, 4.0, 8.0].map(|part| px(part * zoom.get()));
            style.px(across).py(down).rounded(corner)
        })
        .bg(|| theme().background)
        .border_1()
        .border_color(|| theme().border)
        .child(name);
    view()
        .absolute()
        .flex_row()
        .items_center()
        .justify_center()
        .child(beside(1.0))
        .child(ground)
        .child(beside(-1.0))
}

fn drop_on(words: &Strings, label: &Label) -> String {
    if label.units().is_empty() {
        words.get(Text::PerchUntitled)
    } else {
        words.perch_on(&String::from_utf16_lossy(label.units()))
    }
}

#[cfg(test)]
#[path = "away_tests.rs"]
pub(super) mod tests;
