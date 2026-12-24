//! A video the person's own message names, as a card under it: its name and Play video, then the
//! picture and its controls while it plays. The file is left alone until the press. Expand has the
//! same card fill the panel or window over the dimmed chat, so its one player plays on.

use std::rc::Rc;
use std::time::Duration;

use async_channel::Receiver;
use kumochi_shell_core::attach::Unread;
use kumochi_shell_core::clip::{Clip, ClipPath, NoPlay, Player, Turn};
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::threads::chat::RowKey;
use nsh_base::{SliderValue, slider, theme};
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    AccessibilityRole, Accessible, AdaptiveColor, Element, ElementRef, Interactive, IntoElement,
    Memo, Owner, ParentElement, Signal, Stored, Styled, VideoInfo, VideoProgress, View, blocking,
    cleanup, computed, dynamic, effect, element_ref, overlay, px, relative, signal, spawn, stored,
    timer, untracked, use_context, video_file, view, watch_scroll, when,
};
use nsh_core::geometry::{Bounds, Points};
use nsh_core::{LiveRegion, VideoFile};

use super::List;
use super::answer::picture::{LOOK, Screen, Spot};
use super::lightbox::{dim, hold_escape};
use super::row::caption;
use crate::platform::shell::chat::Stretch;
use crate::ui::button::{Kind, compact};
use crate::ui::focus::hand_on_focus;
use crate::ui::text::body;

/// The card's width, and the tallest a picture shows.
const WIDTH: f32 = 400.0;
const TALLEST: f32 = 320.0;

/// Starts opening a named file for one play, and tells the receiver once.
pub(super) type Open = Rc<dyn Fn(ClipPath) -> Receiver<Result<VideoFile, NoPlay>>>;

/// Opens the file the person named, off the UI thread, once it has been checked.
pub(super) fn on_this_device() -> Open {
    Rc::new(|clip| {
        let (tell, told) = async_channel::bounded(1);
        drop(blocking(move || drop(tell.try_send(opened(&clip)))));
        told
    })
}

fn opened(clip: &ClipPath) -> Result<VideoFile, NoPlay> {
    let file = clip.open().map_err(NoPlay::Unread)?;
    VideoFile::mp4(file)
        .map_err(|_| NoPlay::Unread(Unread::Failed))?
        .ok_or(NoPlay::Unplayable)
}

/// The conversation's one player.
#[derive(Clone, Copy)]
pub(super) struct Clips(Stored<Store>);

struct Store {
    open: Open,
    player: Signal<Player<VideoFile>>,
    stretch: Stretch,
    /// An expanded video covers the host the conversation shows in.
    covered: Signal<bool>,
}

impl Clips {
    pub(super) fn new(open: Open, stretch: Stretch) -> Self {
        Self(stored(Store {
            open,
            player: signal(Player::default()),
            stretch,
            covered: signal(false),
        }))
    }

    fn player(self) -> Signal<Player<VideoFile>> {
        self.0.with(|store| store.player)
    }

    /// Ends the play of a conversation the view has left.
    pub(super) fn follow(self, stretch: Stretch) {
        if self
            .0
            .with(|store| std::mem::replace(&mut store.stretch, stretch) != stretch)
        {
            self.player().update(Player::leave);
        }
    }

    pub(super) fn covered(self) -> bool {
        self.0.with(|store| store.covered).get()
    }

    /// Covers the host while the caller's owner lives.
    pub(super) fn cover(self) {
        let covered = self.0.with(|store| store.covered);
        covered.set(true);
        cleanup(move || {
            // The conversation can be gone by the time its last card is.
            if covered.try_get().is_some() {
                covered.set(false);
            }
        });
    }

    pub(super) fn hush(self) {
        self.player().update(Player::hush);
    }

    fn play(self, row: RowKey, clip: ClipPath) -> Option<Turn> {
        let open = self.0.with(|store| Rc::clone(&store.open));
        let player = self.player();
        let mut started = None;
        player.update(|player| started = Some(player.play(row)));
        let turn = started?;
        let opening = open(clip);
        drop(spawn(async move {
            let file = opening.recv().await.unwrap_or(Err(NoPlay::Unplayable));
            player.update(|player| player.opened(turn, file));
        }));
        started
    }
}

/// The play one card started. The panel and the window each have a card for the same message, and the
/// one that is left keeps its card and hides late, so a card shows and ends no play but its own.
#[derive(Clone, Copy)]
struct Own {
    clips: Clips,
    row: RowKey,
    turn: Signal<Option<Turn>>,
}

impl Own {
    fn new(clips: Clips, row: RowKey) -> Self {
        let turn = signal(None);
        Self { clips, row, turn }
    }

    fn play(self, clip: ClipPath) {
        self.turn.set(self.clips.play(self.row, clip));
    }

    /// The play while it lasts, and whether it is paused.
    fn state(self) -> Option<(Turn, bool)> {
        let own = self.turn.get()?;
        let state =
            |player: &Player<_>| player.at(self.row).map(|(turn, paused, _)| (turn, paused));
        self.clips
            .player()
            .with(state)
            .filter(|(turn, _)| *turn == own)
    }

    /// The play and its file, once that is open.
    fn open(self) -> Option<(Turn, VideoFile)> {
        let own = self.turn.get()?;
        self.clips
            .player()
            .with(|player| match player.at(self.row)? {
                (turn, _, Clip::Open(file)) if turn == own => Some((turn, file.clone())),
                _ => None,
            })
    }

    fn stop(self) {
        // The conversation can be gone by the time its last card is.
        let Some(player) = self.clips.0.try_with(|store| store.player) else {
            return;
        };
        let plays = |turn| {
            let player = untracked(|| player.try_get());
            player.is_some_and(|player| player.at(self.row).is_some_and(|(now, ..)| now == turn))
        };
        if let Some(turn) = self.turn.get_untracked().filter(|&turn| plays(turn)) {
            player.update(|player| player.stop(turn));
        }
    }
}

/// What the controls show of one play.
#[derive(Clone, Copy, PartialEq)]
struct Controls {
    turn: Turn,
    video: ElementRef,
    /// Seconds played, and in all once known.
    time: Signal<f64>,
    length: Signal<f64>,
}

/// The card of the video `words` names, if it names one.
pub(super) fn under(
    list: List,
    key: RowKey,
    words: impl Fn() -> Option<ClipPath> + 'static,
) -> Option<impl IntoElement> {
    let clips = list.conversation.clips.get()?;
    let clip = computed(words);
    Some(dynamic(move || {
        clip.get().map(|clip| card(list, clips, key, clip))
    }))
}

fn card(list: List, clips: Clips, key: RowKey, clip: ClipPath) -> View {
    let strings = list.conversation.strings.get();
    let (frame, name) = (element_ref(), clip.name().to_owned());
    // Below the picture: the button, the seek bar and why nothing plays.
    let (under, button) = (element_ref(), element_ref());
    let at = (key, 0);
    let pressed = move || list.pressed(at, key, frame);
    let reshaped = move || list.pressed_still(at);
    let own = Own::new(clips, key);
    let state = move || own.state();
    let playing = computed(move || own.open());
    let refused = computed(move || {
        clips.player().with(|player| match player.at(key)? {
            (.., Clip::Refused(why)) => Some(*why),
            _ => None,
        })
    });
    let turn = computed(move || playing.with(|playing| playing.as_ref().map(|(turn, _)| *turn)));
    let expansion = Expansion::new(list, turn, button);
    let runs = computed(move || refused.get().is_none() && matches!(state(), Some((_, false))));
    let controls = signal(None::<Controls>);
    stop_out_of_sight(frame, own, expansion);

    let (play, pause) = (
        strings.get(Text::ChatVideoPlay),
        strings.get(Text::ChatVideoPause),
    );
    let label = move || {
        if runs.get() {
            pause.clone()
        } else {
            play.clone()
        }
    };
    // One button through every state, so a press never takes the focus from under the keyboard.
    let press = move || match untracked(state).filter(|_| refused.get_untracked().is_none()) {
        Some((turn, false)) => clips.player().update(|player| player.pause(turn)),
        Some((turn, true)) => clips.player().update(|player| player.resume(turn)),
        None => {
            pressed();
            own.play(clip.clone());
        }
    };
    let play_or_pause = compact(label, Kind::Secondary, move || !list.active.get())
        .element_ref(&button)
        .on_press(press);
    let words = Words::new(&strings);
    let row = move |controls: Controls| controls.row(&words, expansion);
    let card = view()
        .element_ref(&frame)
        .app_class(move || {
            expansion
                .over()
                .then(|| "fixed inset-4 w-auto max-w-none".into())
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            if expansion.resized(bounds.size.height) {
                list.keep_in_view(at, under);
            }
        })
        .role(move || expansion.role())
        .label(name.clone())
        .w(px(WIDTH))
        .max_w(relative(1.0))
        .p(px(12.0))
        .flex_col()
        .gap(px(8.0))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(|| theme().border)
        .bg(move || expansion.ground())
        .child(body(name).truncate())
        .child(dynamic(move || {
            playing.get().map(|(turn, file)| {
                let made = Controls::new(turn);
                controls.set(Some(made));
                cleanup(move || {
                    if controls.try_get().is_some() {
                        controls.set(None);
                    }
                });
                picture(clips, made, file, move || !runs.get(), reshaped, expansion)
            })
        }))
        .child(
            view()
                .element_ref(&under)
                .flex_col()
                .gap(px(8.0))
                .child(buttons(play_or_pause, controls, expansion, row))
                .child(why_not(refused, strings)),
        );
    expansion.around(clips, card)
}

/// The line saying why nothing plays, while something is `refused`.
fn why_not(refused: Memo<Option<NoPlay>>, strings: Rc<Strings>) -> impl IntoElement {
    when(
        move || refused.get().is_some(),
        move || {
            let says = refused.get().map(|why| strings.get(why.text()));
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(caption(says.unwrap_or_default()))
        },
    )
}

/// Whether a card's video is over the chat.
#[derive(Clone, Copy)]
struct Expansion {
    list: Stored<List>,
    turn: Memo<Option<Turn>>,
    /// The play that was expanded, its visit, and the height its card had in the message.
    opened: Signal<Option<(Turn, u64, Points)>>,
    /// The visit and the height, while both last.
    now: Memo<Option<(u64, Points)>>,
    /// The height the card has in the message.
    height: Stored<Points>,
    /// Expand, which is Close while the card is over the chat.
    button: ElementRef,
    /// Play or Pause.
    play: ElementRef,
    /// The focus is on its way back from over the chat.
    returning: Stored<bool>,
}

impl Expansion {
    fn new(list: List, turn: Memo<Option<Turn>>, play: ElementRef) -> Self {
        let visit = list.visit;
        let opened = signal(None);
        let now = computed(move || {
            let (of, during, height) = opened.get()?;
            (turn.get() == Some(of) && visit.get() == Some(during)).then_some((during, height))
        });
        let expansion = Self {
            list: stored(list),
            turn,
            opened,
            now,
            height: stored(px(0.0)),
            button: element_ref(),
            play,
            returning: stored(false),
        };
        // A play that ends by itself takes the card back, and the focus was in it.
        effect(move || {
            if now.with(Option::is_none) && opened.with_untracked(Option::is_some) {
                expansion.go_back(play);
            }
        });
        // The history can drop the message as newer ones come, and the card goes with it.
        cleanup(move || {
            if let Some((_, during, _)) = opened.get_untracked()
                && untracked(|| visit.try_get()) == Some(Some(during))
            {
                list.field.focus();
            }
        });
        expansion
    }

    fn over(self) -> bool {
        self.now.with(Option::is_some)
    }

    fn role(self) -> AccessibilityRole {
        if self.over() {
            AccessibilityRole::Dialog
        } else {
            AccessibilityRole::Group
        }
    }

    /// The card's own fill is see-through, and the header and the box would show through it.
    fn ground(self) -> AdaptiveColor {
        if self.over() {
            theme().popover
        } else {
            theme().card
        }
    }

    /// Takes the card's new height, and whether that is another one in its message.
    fn resized(self, height: Points) -> bool {
        self.now.with_untracked(Option::is_none) && self.height.replace(height) != height
    }

    /// The system takes the card out and puts it back at each turn, and the focus in it with it.
    fn turn(self) {
        if self.now.with_untracked(Option::is_some) {
            self.close();
        } else if let Some((turn, visit)) = self
            .turn
            .get_untracked()
            .zip(self.list.get().visit.get_untracked())
        {
            self.opened.set(Some((turn, visit, self.height.get())));
            self.button.focus();
        }
    }

    fn close(self) {
        self.go_back(self.button);
    }

    /// Puts the card back in its message, and the focus on `to` there. The system scrolls the chat to
    /// what takes the focus, so where `to` is out of sight the message box takes it.
    fn go_back(self, to: ElementRef) {
        let Some((_, during, _)) = self.opened.get_untracked() else {
            return;
        };
        self.opened.set(None);
        self.returning.replace(true);
        let List {
            field,
            element,
            visit,
            ..
        } = self.list.get();
        let (button, list) = (to.measure(), element.measure());
        // The list can take the row away as the card goes back, and what the row owns with it.
        Owner::detached().run(|| {
            drop(spawn(async move {
                let (button, list) = (button.await, list.await);
                self.returning.try_with(|returning| *returning = false);
                if untracked(|| visit.try_get()) != Some(Some(during)) {
                    return;
                }
                let shows = button.zip(list).is_some_and(|(button, list)| {
                    let (top, bottom) = (list.page.y, list.page.y + list.frame.size.height);
                    button.page.y >= top && button.page.y + button.frame.size.height <= bottom
                });
                if shows { to.focus() } else { field.focus() }
            }));
        });
    }

    /// The message keeps the card's room while it is over the chat, so nothing there moves.
    fn around(self, clips: Clips, card: View) -> View {
        view()
            .style_with(move |s| match self.now.get() {
                Some((_, height)) => s.h(height),
                None => s,
            })
            .child(dynamic(move || {
                let (visit, _) = self.now.get()?;
                hold_escape(self.list.get().conversation, visit, move || self.close());
                Some(behind(clips, move || self.close()))
            }))
            .child(card)
    }
}

/// The dimmed chat behind an expanded card. A press on it and Esc close the card.
fn behind(clips: Clips, close: impl Fn() + Copy + 'static) -> impl IntoElement {
    clips.cover();
    overlay()
        .absolute()
        .inset_0()
        .bg(dim)
        .focusable(false)
        .accessibility_elements_hidden(true)
        .on_press(close)
        .on_cancel(close)
}

struct Words {
    position: String,
    expand: String,
    collapse: String,
}

impl Words {
    fn new(strings: &Strings) -> Self {
        Self {
            position: strings.get(Text::ChatVideoPosition),
            expand: strings.get(Text::ChatExpand),
            collapse: strings.get(Text::ChatCollapse),
        }
    }
}

/// Play or Pause, then the `row` of a video that is open. When that goes, the focus in it goes to
/// Play, unless it is on its way back from over the chat.
fn buttons(
    play_or_pause: impl IntoElement,
    controls: Signal<Option<Controls>>,
    expansion: Expansion,
    row: impl Fn(Controls) -> View + 'static,
) -> View {
    let bar = element_ref();
    let to_play = move || {
        if !expansion.returning.get() {
            expansion.play.focus();
        }
    };
    hand_on_focus(bar, move || controls.with(|_| ()), to_play);
    view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(play_or_pause)
        .child(dynamic(move || {
            controls
                .get()
                .map(|controls| row(controls).element_ref(&bar))
        }))
}

fn picture(
    clips: Clips,
    controls: Controls,
    file: VideoFile,
    paused: impl Fn() -> bool + 'static,
    resizes: impl Fn() + 'static,
    expansion: Expansion,
) -> impl IntoElement {
    let turn = controls.turn;
    let shape = signal(16.0 / 9.0);
    video_file(file)
        .element_ref(&controls.video)
        .accessibility_elements_hidden(true)
        .w_full()
        .max_h(px(TALLEST))
        .aspect_ratio(move || shape.get())
        // As large as the room it is given, in its own shape.
        .app_class(move || {
            expansion
                .over()
                .then(|| "flex-1 min-h-0 max-h-none aspect-auto".into())
        })
        .rounded(px(6.0))
        .paused(paused)
        .on_load(move |info: &VideoInfo| {
            let [width, height] = [info.size.width.0, info.size.height.0].map(f64::from);
            // A codec this system lacks can leave the sound with no picture.
            if width < 1.0 || height < 1.0 {
                clips.player().update(|player| player.refused(turn));
                return;
            }
            controls.length.set(f64::from(info.duration));
            let own = ratio(width, height);
            if (own - shape.get_untracked()).abs() > f32::EPSILON {
                resizes();
                shape.set(own);
            }
        })
        .on_progress(move |at: &VideoProgress| {
            controls.time.set(f64::from(at.current_time));
        })
        .on_end(move || clips.player().update(|player| player.ended(turn)))
        .on_error(move |_: &str| clips.player().update(|player| player.refused(turn)))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a picture's shape needs no more than f32 holds"
)]
fn ratio(width: f64, height: f64) -> f32 {
    (width / height) as f32
}

impl Controls {
    fn new(turn: Turn) -> Self {
        Self {
            turn,
            video: element_ref(),
            time: signal(0.0),
            length: signal(0.0),
        }
    }

    fn seek(self, to: f64) {
        self.video.seek(to);
        // A paused video reports no progress.
        self.time.set(to);
    }

    /// The seek bar, the time, and Expand once the video has its shape, which then is Close.
    fn row(self, words: &Words, expansion: Expansion) -> View {
        let (expand, collapse) = (words.expand.clone(), words.collapse.clone());
        let label = move || {
            if expansion.over() {
                collapse.clone()
            } else {
                expand.clone()
            }
        };
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            // At large text the time and the button go under the bar.
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                slider()
                    .value(move || Some(SliderValue::Single(self.time.get())))
                    .max(self.length)
                    // Anywhere by pointer, and a hundredth of the video by key.
                    .step(0.0)
                    .disabled(move || self.length.get() <= 0.0)
                    .accessibility_label(Some(words.position.clone().into()))
                    .app_class("flex-1 min-w-24")
                    .track_class(Some("h-6 justify-center".into()))
                    .indicator_class(Some("h-1 rounded-full bg-muted".into()))
                    .range_class(Some("h-1 rounded-full bg-primary".into()))
                    .thumb_class(Some(
                        "size-3 rounded-full bg-primary focus-visible:ring-2 focus-visible:ring-ring"
                            .into(),
                    ))
                    .on_change_end(move |to: &SliderValue| self.seek(to.end())),
            )
            .child(caption(move || {
                format!("{} / {}", clock(self.time.get()), clock(self.length.get()))
            }))
            .child(
                compact(label, Kind::Secondary, move || self.length.get() <= 0.0)
                    .element_ref(&expansion.button)
                    .on_press(move || expansion.turn()),
            )
    }
}

/// `seconds` as a player shows it: `0:07`, `12:30` or `1:02:03`.
fn clock(seconds: f64) -> String {
    let whole = Duration::try_from_secs_f64(seconds).map_or(0, |time| time.as_secs());
    let (hours, minutes, seconds) = (whole / 3600, whole / 60 % 60, whole % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Ends the play in `frame` once its card is out of sight: scrolled fully off its list, unmounted, as
/// every row is when its host hides, or in a window that hides while its host stays, as the Mac's do
/// with the app. A window under others, or without the focus, still shows.
fn stop_out_of_sight(frame: ElementRef, own: Own, expansion: Expansion) {
    cleanup(move || own.stop());
    let window = current_window();
    effect(move || {
        if window.state().is_some_and(|state| !state.visible) {
            own.stop();
        }
    });
    let Some(screen) = use_context::<Screen>() else {
        return;
    };
    let spot = Spot::new(frame, screen);
    let (owner, looking) = (Owner::current(), stored(false));
    let look = move || {
        if untracked(|| own.state()).is_none() || looking.replace(true) {
            return;
        }
        owner.run(|| {
            drop(spawn(async move {
                timer(LOOK).await;
                // A scroll from here on is looked at anew.
                looking.replace(false);
                if spot.away().await >= 0.0 {
                    own.stop();
                }
            }));
        });
    };
    watch_scroll(move || screen.list.node(), move |_| look());
    // The chat can have moved on under an expanded card, which goes back to its message.
    effect(move || {
        if !expansion.over() {
            look();
        }
    });
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
