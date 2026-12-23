//! Kumo's own window while he is off the peek: small, moved with him, and passing every click
//! through. The peek's mount opens it for a pull and shares its picture, and the peek leaves his
//! body out once he shows here. How it works: docs/development/kumo.md, "The pull".

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kumochi_shell_core::presence::kumo::{Body, HELD_WIDTH};
use nsh_core::JsonValue;
use nsh_core::desktop::{WindowKind, WindowPosition};
use nsh_core::element::desktop::{WindowRef, current_window, open_window, window};
use nsh_core::element::{
    Accessible, IntoElement, Memo, ParentElement, Signal, Styled, cleanup, computed, effect,
    native, next_frame, point, px, run_on_main_thread, signal, size, spawn, untracked, view,
};
use nsh_core::shader::Shader;

use super::view::{LateFrame, cloud};
use super::{BODY, BOX, Place, Words, pull_body};
use crate::platform::app::dock_window_attributes;
use crate::platform::shell::DockGeometry;
use crate::platform::shell::pull::KumoPull;
use crate::platform::{ADOPTED, Dock as _, KUMO_MARKER, Os};

/// The window in physical pixels: its size, and where in it the centre of his floor stands.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sheet {
    size: [i32; 2],
    foot: [f64; 2],
}

impl Sheet {
    /// Room for him as he rests at `home` and in the hand. Its corner there is on a whole point,
    /// the only place the Mac puts a window, so he lands on the pixels his perch draws him at.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a few hundred pixels"
    )]
    fn new(home: Body, scale: f32) -> Self {
        let [across, rise, drop] = BOX.map(f64::from);
        let unit = home.width.max(HELD_WIDTH * f64::from(scale)) / f64::from(BODY);
        let step = f64::from(scale).ceil();
        let reach = [across, rise].map(|part| part * unit);
        Self {
            size: [2.0 * across, rise + drop]
                .map(|part| ((part * unit / step).ceil() * step + step) as i32),
            foot: [0, 1].map(|i| reach[i] + (home.floor[i] - reach[i]).rem_euclid(step)),
        }
    }

    /// The window around `body`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a place on the desktop fits an i32"
    )]
    fn frame(self, body: Body) -> [i32; 4] {
        let [x, y] = [0, 1].map(|i| (body.floor[i] - self.foot[i]).round() as i32);
        let [width, height] = self.size;
        [x, y, width, height]
    }

    /// `body` in this window, `scale` of whose pixels make a point, lit and shaded by the `perch`
    /// as the peek has it.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a few hundred points"
    )]
    fn place(self, body: Body, perch: Place, scale: f64) -> Place {
        let [width, height] = self.size.map(|side| (f64::from(side) / scale) as f32);
        let [x, y] = self.foot.map(|side| (side / scale) as f32);
        let unit = (body.width / scale) as f32 / BODY;
        Place {
            frame: [0.0, 0.0, width, height],
            k: [x, y, unit, perch.k[3]],
            reach: y / unit,
            peek_share: perch.peek_share,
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
    lifted: Signal<Option<Body>>,
    geometry: Signal<Option<DockGeometry>>,
    pulls: KumoPull,
    picture: Picture,
) -> Memo<bool> {
    let body = signal(Body::default());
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
        body.set(at);
        if tried.get() || open.borrow().is_some() {
            return;
        }
        let Some(g) = geometry.get_untracked() else {
            return;
        };
        let Some(home) = pull_body(g) else {
            return;
        };
        live.set(false);
        tried.set(true);
        let sheet = Sheet::new(home, g.scale);
        let opened = untracked(|| open_at(sheet, g.scale, body, (live, away), picture.clone()));
        if opened.is_some() {
            pulls.window_opened();
        }
        open.replace(opened);
    });
    away
}

/// The window around `body`, which shows him while he is `away`; `live` once it can. None if it can't
/// open: the peek goes on drawing him.
#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "a place on the desktop fits points"
)]
fn open_at(
    sheet: Sheet,
    scale: f32,
    body: Signal<Body>,
    (live, away): (Signal<bool>, Memo<bool>),
    picture: Picture,
) -> Option<WindowRef> {
    let [x, y, width, height] = sheet
        .frame(body.get_untracked())
        .map(|side| px(side as f32 / scale));
    open_window(
        window()
            .id("kumo")
            .kind(WindowKind::Panel)
            .attributes(dock_window_attributes())
            .default_size(size(width, height))
            .default_position(WindowPosition::At(point(x, y)))
            .content(move || content(sheet, scale, body, (live, away), &picture)),
    )
}

fn content(
    sheet: Sheet,
    scale: f32,
    body: Signal<Body>,
    (live, away): (Signal<bool>, Memo<bool>),
    picture: &Picture,
) -> impl IntoElement + use<> {
    let own = current_window();
    let adopted = {
        let own = own.clone();
        computed(move || own.state().is_some())
    };
    // The system reports the window before it shows it.
    let on_screen = {
        let own = own.clone();
        computed(move || {
            own.state()
                .is_some_and(|state| state.visible && !state.minimized)
        })
    };
    let ready = signal(false);
    // It opens where he was, so nothing shows until a move has taken it to where he is.
    let placed = signal(false);
    effect(move || live.set(on_screen.get() && ready.get() && placed.get()));
    // This opening's own answers: one for a window since closed is told to nobody.
    let (tell, answers) = async_channel::unbounded();
    spawn(async move {
        while let Ok(there) = answers.recv().await {
            if there {
                placed.set(true);
                return;
            }
        }
    });
    let sent = Cell::new(None);
    effect(move || {
        let frame = sheet.frame(body.get());
        // Moved after this commit's views are mounted, the marker's pin among them.
        if adopted.get() && sent.replace(Some(frame)) != Some(frame) {
            let tell = tell.clone();
            drop(run_on_main_thread(move || {
                let there = Os::place_kumo(frame, scale);
                #[cfg(test)]
                let there = tests::placed(frame) || there;
                tell.try_send(there).ok();
            }));
        }
    });
    let (perch, drawn) = (picture.perch, picture.drawn);
    let place = computed(move || {
        // shortcut: a window on a display of another scale reports it once the move settles, so
        // Kumo is the wrong size until then; read the scale as he crosses if a desk shows it.
        let points = own
            .state()
            .map(|state| f64::from(state.content_bounds.size.width.0));
        let scale = points
            .filter(|points| *points > 0.0)
            .map_or(f64::from(scale), |points| f64::from(sheet.size[0]) / points);
        let place = sheet.place(body.get(), perch.get()?, scale);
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
    view()
        .size_full()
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
}

#[cfg(test)]
#[path = "away_tests.rs"]
mod tests;
