//! The puffs behind a pulled Kumo, on a clear sheet of their own over the display he is on, just
//! under his window and passing every click through. The peek's mount opens it once his window shows
//! him and keeps it while he is held or a puff still shows. How it works: docs/development/kumo.md, "The
//! puff trail".

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};
use kumochi_protocol::message::Look;
use kumochi_shell_core::presence::kumo::trail::{Cloud, Puff, Trail};
use kumochi_shell_core::presence::kumo::{Body, Motion, Rect, Vec2, v2};
use nsh_core::JsonValue;
use nsh_core::desktop::{WindowKind, WindowPosition};
use nsh_core::element::desktop::{WindowRef, current_window, open_window, window};
use nsh_core::element::{
    Accessible, Answer, IntoElement, Memo, ParentElement, Signal, Styled, View, cleanup, computed,
    dark, effect, native, next_frame, point, px, reduce_motion, run_on_main_thread, signal, size,
    spawn, untracked, view, when,
};
use nsh_core::shader::Shader;
use nsh_core::time::now;

use super::away::Picture;
use super::view::{LateFrame, cloud, hertz};
use super::{BODY, NOBODY, Place, Words};
use crate::platform::app::dock_window_attributes;
use crate::platform::shell::pull::{KumoPull, Off};
use crate::platform::{ADOPTED, Dock as _, Os, PUFF_MARKER};

/// The box one puff is drawn in, in points: room for the widest and its glow.
const BOX_POINTS: [f32; 2] = [32.0, 24.0];
/// How far a cloud's floor is below the middle of what is drawn, as a share of its width.
const FLOOR_BELOW: f32 = 0.295;
/// The fewest times a second a puff that shows changes.
const CHANGES: f32 = 48.0;

type Puffs = [Option<Puff>; 3];

/// A display, and the pixels in one of its points.
type Display = (PhysicalRect, f32);

/// The display `point` is on, as his places on the desktop have it.
#[cfg(not(test))]
pub(crate) fn display_at(point: PhysicalPoint) -> Option<Display> {
    use crate::platform::Watch as _;
    // shortcut: the Mac names only its primary display, so a pull onto another has no trail.
    Os::display_at(point)
}

#[cfg(test)]
pub(crate) use tests::display_at;

/// What the sheet's content draws from.
#[derive(Clone, Copy)]
struct Shown {
    display: Signal<Option<Display>>,
    /// The frame the latest move took the sheet to, where the system took it.
    placed: Signal<Option<[i32; 4]>>,
    puffs: Signal<Puffs>,
    /// The boxes hidden while the last puff's picture can still be in them.
    covered: Signal<[bool; 3]>,
    /// The light each puff was last drawn in.
    words: [Signal<Words>; 3],
    /// The refresh rate of the display the sheet is on, if it tells.
    hertz: Signal<Option<f32>>,
}

/// Whose turn it is to change. Shading all three in one frame is a fifth of its work.
#[derive(Debug, Default)]
struct Turns {
    /// When this frame's first step was, whose turn that made it, and who may change in it.
    began: Option<Instant>,
    turn: usize,
    due: [bool; 3],
    changed: [Option<Instant>; 3],
}

impl Turns {
    /// Takes the turn of the frame at `now`. Those may change whose turn it is, one frame in `turns`,
    /// and any that by half a frame more would fall short of `CHANGES`. That is best effort: with
    /// frames a little slower than the display says, one can wait a few milliseconds longer.
    fn advance(&mut self, now: Instant, turns: usize) {
        let since = |then: Instant| now.saturating_duration_since(then).as_secs_f32();
        let frame = self.began.replace(now).map_or(0.0, since);
        self.turn = (self.turn + 1) % turns;
        self.due = std::array::from_fn(|i| {
            let waited = self.changed[i].map_or(0.0, since);
            i % turns == self.turn || waited + frame / 2.0 > CHANGES.recip()
        });
    }
}

/// One mount's trail and the sheet it shows on.
struct Behind {
    pulls: KumoPull,
    picture: Picture,
    under: Memo<bool>,
    /// His own window has shown him for a frame, so the sheet may open and puffs be earned. Opening
    /// either is a long frame's work, and the two together were a dropped one.
    clear: Signal<bool>,
    shown: Shown,
    trail: Trail,
    turns: Turns,
    /// The next frame, asked for once in each while a puff is out. A pose can step this between two.
    next: Option<Answer<Instant>>,
    /// The frame asked for has begun since the last step.
    came: bool,
    /// For how many frames each box can still hold the picture of a puff that went, since a box moves
    /// a frame or two before it is shaded. A new puff's box is hidden meanwhile, and its own picture
    /// takes as long. shortcut: a renderer that falls further behind can still show the old one;
    /// upgrade to a word from it if one is seen.
    stale: [u8; 3],
    /// The cloud he was last shown as, in the sheet's points, which covers a puff.
    body: Cloud,
    window: Option<WindowRef>,
    /// A sheet that couldn't open isn't asked for again before he is home.
    refused: bool,
}

impl Behind {
    /// Takes him as `off` shows him now. Whether a puff still has to fade.
    fn step(&mut self, off: Option<Off>) -> bool {
        let now = now();
        if self
            .framed(&mut Context::from_waker(Waker::noop()))
            .is_ready()
        {
            self.turns
                .advance(now, turns(self.shown.hertz.get_untracked()));
        }
        let motion = self.picture.drawn.get() && !reduce_motion();
        self.trail.set_motion(if motion {
            Motion::Full
        } else {
            Motion::Reduced
        });
        let held = motion && off.is_some() && self.pulls.held().is_some();
        // On another app's window his own drops to that app's level, so a sheet left up would be
        // over it. At another scale the sheet's points are the wrong ones.
        let seated = !held && off.is_some_and(|off| off.seat.is_some());
        let cut = seated || self.pulls.rescaled();
        let held = held && !cut;
        // While he waits for his window what is out fades and nothing is earned.
        let earns = self.clear.get() && held;
        if off.is_none() || seated {
            self.refused = false;
        }
        if cut {
            self.trail = Trail::default();
        }
        if let Some(body) = off.map(|off| off.body).filter(|_| motion && !cut) {
            // Only a hand takes the sheet to another display: on the way home it stays with them.
            if held {
                self.cross(body);
            }
            if let Some(bounds) = self.follow(body)
                && earns
            {
                self.open();
                if self.window.is_some() {
                    self.trail.accept(now, self.body.centre, bounds);
                }
            }
        }
        if !earns {
            self.trail.end();
        }
        let look = if dark() { Look::Dusk } else { Look::Day };
        // Sampled with no sheet too, which is what ages them out.
        let puffs = self.trail.sample(now, self.body, look);
        self.show(now, puffs);
        // With none asked for, a step says nothing about a frame.
        if std::mem::take(&mut self.came) {
            self.stale = self.stale.map(|frames| frames.saturating_sub(1));
        }
        let shows = self.shown.puffs.get_untracked();
        let covered = [0, 1, 2].map(|i| self.stale[i] > 0 && shows[i].is_some());
        if self.shown.covered.get_untracked() != covered {
            self.shown.covered.set(covered);
        }
        if !held && !self.trail.has_puffs() {
            self.close();
        }
        let out = self.trail.has_puffs();
        if out {
            self.next.get_or_insert_with(|| {
                #[cfg(test)]
                tests::ASKED.set(tests::ASKED.get() + 1);
                next_frame()
            });
        } else {
            self.next = None;
        }
        out
    }

    /// Ready once the frame asked for has begun, or with none asked for.
    fn framed(&mut self, waiting: &mut Context<'_>) -> Poll<()> {
        if let Some(next) = &mut self.next {
            if Pin::new(next).poll(waiting).is_pending() {
                return Poll::Pending;
            }
            self.next = None;
            self.came = true;
        }
        Poll::Ready(())
    }

    /// Takes the sheet to the display `body` is on. What is already out was left in the other's
    /// points, so another display starts a fresh trail.
    fn cross(&mut self, body: Body) {
        let was = self.shown.display.get_untracked();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "a place on the desktop fits an i32"
        )]
        let at = PhysicalPoint(middle(body).map(|side| side.round() as i32));
        if let Some(found) = display_at(at)
            && was != Some(found)
        {
            if was.is_some() {
                self.trail = Trail::default();
            }
            self.shown.display.set(Some(found));
        }
    }

    /// Notes where `body` is in the sheet's points. The area of the sheet, once there is a
    /// display for one.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a place on the desktop in points fits an f32"
    )]
    fn follow(&mut self, body: Body) -> Option<Rect> {
        let (rect, scale) = self.shown.display.get_untracked()?;
        let scale = f64::from(scale);
        let centre = middle(body);
        let [across, down] =
            [0, 1].map(|i| ((centre[i] - f64::from(rect.origin[i])) / scale) as f32);
        self.body = Cloud {
            centre: v2(across, down),
            width: (body.width / scale) as f32,
        };
        let [width, height] = rect.size.map(|side| (f64::from(side) / scale) as f32);
        Some(Rect {
            origin: Vec2::default(),
            size: v2(width, height),
        })
    }

    fn open(&mut self) {
        let Some(display) = self.shown.display.get_untracked() else {
            return;
        };
        if self.refused || self.window.is_some() {
            return;
        }
        self.shown.placed.set(None);
        let (shown, under) = (self.shown, self.under);
        let (program, drawn) = (self.picture.program.clone(), self.picture.drawn);
        self.window = untracked(|| open_sheet(display, shown, under, program, drawn));
        self.refused = self.window.is_none();
        if !self.refused {
            self.pulls.sheet_opened();
        }
    }

    fn close(&mut self) {
        if let Some(window) = self.window.take() {
            window.close();
            self.pulls.sheet_closed();
        }
    }

    /// Draws `puffs`, once the sheet is where they were left.
    fn show(&mut self, now: Instant, puffs: Puffs) {
        let there = self
            .shown
            .display
            .get_untracked()
            .map(|display| frame(display.0));
        let live = there.is_some() && self.shown.placed.get_untracked() == there;
        let next = if live { puffs } else { Puffs::default() };
        let was = self.shown.puffs.get_untracked();
        let light = self.picture.words.get_untracked();
        let mut puffs = was;
        for (i, words) in self.shown.words.into_iter().enumerate() {
            // Its first and last pictures wait for no turn: one would show late, the other stay.
            if !self.turns.due[i] && next[i].is_some() == was[i].is_some() {
                continue;
            }
            if next[i].is_none() && was[i].is_some() {
                self.stale[i] = 3;
            }
            self.turns.changed[i] = Some(now);
            puffs[i] = next[i];
            // His light changes with every pose, and nothing here redraws for it once it is gone.
            if next[i].is_some() && words.get_untracked() != light {
                words.set(light);
            }
        }
        if was != puffs {
            self.shown.puffs.set(puffs);
        }
    }
}

/// The middle of the cloud `body` is drawn as, in physical pixels.
fn middle(body: Body) -> [f64; 2] {
    let [x, y] = body.floor;
    [x, y - f64::from(FLOOR_BELOW) * body.width]
}

/// Gives the pull `lifted` shows its puffs. `under` says his own window shows, which the sheet
/// goes behind.
pub(super) fn behind(
    lifted: Signal<Option<Off>>,
    pulls: KumoPull,
    picture: Picture,
    under: Memo<bool>,
) {
    let shown = Shown {
        display: signal(None),
        placed: signal(None),
        puffs: signal(Puffs::default()),
        covered: signal([false; 3]),
        words: [(); 3].map(|()| signal(picture.words.get_untracked())),
        hertz: signal(None),
    };
    let clear = signal(false);
    effect(move || {
        if under.get() {
            // Ends at the effect's next run, so a window gone within the frame leaves nothing set.
            spawn(async move {
                next_frame().await;
                clear.set(true);
            });
        } else {
            clear.set(false);
        }
    });
    let behind = Rc::new(RefCell::new(Behind {
        pulls,
        picture,
        under,
        clear,
        shown,
        trail: Trail::default(),
        turns: Turns::default(),
        next: None,
        came: false,
        stale: [0; 3],
        body: Cloud {
            centre: Vec2::default(),
            width: 0.0,
        },
        window: None,
        refused: false,
    }));
    let closing = Rc::clone(&behind);
    cleanup(move || closing.borrow_mut().close());
    effect(move || {
        if !behind.borrow_mut().step(lifted.get()) {
            return;
        }
        let behind = Rc::clone(&behind);
        // Ends at the effect's next run, which takes the fade on from there.
        spawn(async move {
            loop {
                poll_fn(|waiting| behind.borrow_mut().framed(waiting)).await;
                if !behind.borrow_mut().step(lifted.get_untracked()) {
                    return;
                }
            }
        });
    });
}

/// How many frames the three puffs share their changes over on a display of `hertz`, or 1 if it
/// doesn't tell: as many as leave each its `CHANGES`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "clamped to 1 to 3"
)]
fn turns(hertz: Option<f32>) -> usize {
    hertz.map_or(1.0, |hertz| (hertz / CHANGES).clamp(1.0, 3.0)) as usize
}

/// `rect` as a window's frame.
fn frame(rect: PhysicalRect) -> [i32; 4] {
    let [x, y] = rect.origin;
    let [width, height] = rect
        .size
        .map(|side| i32::try_from(side).unwrap_or(i32::MAX));
    [x, y, width, height]
}

/// The sheet over `display`. None if it can't open: he is pulled with no trail.
#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "a display's place fits points"
)]
fn open_sheet(
    display: Display,
    shown: Shown,
    under: Memo<bool>,
    program: Option<Shader>,
    drawn: Memo<bool>,
) -> Option<WindowRef> {
    let (rect, scale) = display;
    let [x, y, width, height] = frame(rect).map(|side| px(side as f32 / scale));
    open_window(
        window()
            .id("kumo-puffs")
            .kind(WindowKind::Panel)
            .attributes(dock_window_attributes())
            .default_size(size(width, height))
            .default_position(WindowPosition::At(point(x, y)))
            .content(move || content(shown, under, program.as_ref(), drawn)),
    )
}

fn content(
    shown: Shown,
    under: Memo<bool>,
    program: Option<&Shader>,
    drawn: Memo<bool>,
) -> impl IntoElement + use<> {
    let own = current_window();
    let adopted = {
        let own = own.clone();
        computed(move || own.state().is_some())
    };
    // The system reports the window before it shows it, which can put it above his.
    let on_screen = computed(move || {
        own.state()
            .is_some_and(|state| state.visible && !state.minimized)
    });
    // This opening's own answers: one for a window since closed is told to nobody.
    let (tell, answers) = async_channel::unbounded();
    // The number of the latest move asked for: an earlier one's answer says nothing by now.
    let asked = Rc::new(Cell::new(0_u64));
    let latest = Rc::clone(&asked);
    spawn(async move {
        while let Ok((request, there)) = answers.recv().await {
            if request == latest.get() {
                shown.placed.set(there);
            }
        }
    });
    let sent = Cell::new(None);
    effect(move || {
        let (on_screen, under) = (on_screen.get(), under.get());
        let Some((rect, scale)) = shown.display.get() else {
            return;
        };
        let at = frame(rect);
        // Again once his window shows, to go behind it.
        if on_screen && sent.replace(Some((at, under))) != Some((at, under)) {
            let request = asked.get() + 1;
            asked.set(request);
            shown.placed.set(None);
            let tell = tell.clone();
            drop(run_on_main_thread(move || {
                let there = Os::place_puffs(at, scale);
                #[cfg(test)]
                let there = tests::placed(at) || there;
                tell.try_send((request, there.then_some(at))).ok();
            }));
        }
    });
    // A puff's first draw takes up to a third of a frame, as opening the sheet and moving it do.
    let mounted = signal(0);
    effect(move || {
        if shown.placed.with(Option::is_some) {
            spawn(async move {
                while mounted.get_untracked() < 3 {
                    next_frame().await;
                    mounted.set(mounted.get_untracked() + 1);
                }
            });
        }
    });
    effect(move || shown.hertz.set(hertz()));
    let puffs = [0, 1, 2].map(|i| {
        let program = program.cloned();
        when(
            move || mounted.get() > i,
            move || puff(i, shown, program.clone(), drawn),
        )
    });
    view()
        .size_full()
        .pointer_events(nsh_core::PointerEvents::None)
        .accessibility_elements_hidden(true)
        .child(
            native(PUFF_MARKER)
                .prop(ADOPTED, move || JsonValue::Bool(adopted.get()))
                .absolute()
                .w(px(0.0))
                .h(px(0.0)),
        )
        .children(puffs)
}

/// The puff `i`, mounted before there is one to show so that its shader is ready for the first.
fn puff(i: usize, shown: Shown, program: Option<Shader>, drawn: Memo<bool>) -> View {
    let puff = computed(move || shown.puffs.with(|puffs| puffs[i]));
    let place = computed(move || {
        let [width, height] = BOX_POINTS;
        let mut place = Place {
            frame: [0.0, 0.0, width, height],
            // His body far out of sight, and a puff's unit one point to a body unit.
            k: [NOBODY, 0.0, 1.0, 0.0],
            ..Place::default()
        };
        if let Some(Puff { cloud, alpha }) = puff.get() {
            place.puffs[0] = [
                width / 2.0,
                height / 2.0 + FLOOR_BELOW * cloud.width,
                cloud.width / BODY,
                // The shader lays a puff's body on at 0.94.
                alpha / 0.94,
            ];
        }
        Some(place)
    });
    let refused = signal(false);
    let last = Cell::new(Vec2::default());
    view()
        .absolute()
        .opacity(move || f32::from(u8::from(!shown.covered.with(|all| all[i]))))
        .style_with(move |style| {
            let [width, height] = BOX_POINTS;
            // The box moves a frame or two before it is shaded, so one that ends stays put.
            let centre = puff.get().map_or(last.get(), |puff| puff.cloud.centre);
            last.set(centre);
            style
                .left(px(centre.x - width / 2.0))
                .top(px(centre.y - height / 2.0))
                .w(px(width))
                .h(px(height))
        })
        .child(cloud(
            program,
            place,
            shown.words[i],
            (computed(move || drawn.get() && !refused.get()), refused),
            LateFrame::Elsewhere,
            || {},
        ))
}

#[cfg(test)]
#[path = "puffs_tests.rs"]
pub(super) mod tests;
