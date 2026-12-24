//! A video the person's own message names, as a card under it: its name and Play video, then the
//! picture and its controls while it plays. The file is left alone until the press.

use std::rc::Rc;
use std::time::Duration;

use async_channel::Receiver;
use kumochi_shell_core::attach::Unread;
use kumochi_shell_core::clip::{Clip, ClipPath, NoPlay, Player, Turn};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::RowKey;
use nsh_base::{SliderValue, slider, theme};
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, ElementRef, Interactive, IntoElement, Owner,
    ParentElement, Signal, Stored, Styled, VideoInfo, VideoProgress, View, blocking, cleanup,
    computed, dynamic, effect, element_ref, px, relative, signal, spawn, stored, timer, untracked,
    use_context, video_file, view, watch_scroll, when,
};
use nsh_core::geometry::{Bounds, Points};
use nsh_core::{LiveRegion, VideoFile};

use super::List;
use super::answer::picture::{LOOK, Screen, Spot};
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
}

impl Clips {
    pub(super) fn new(open: Open, stretch: Stretch) -> Self {
        Self(stored(Store {
            open,
            player: signal(Player::default()),
            stretch,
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

    pub(super) fn hush(self) {
        self.player().update(Player::hush);
    }

    fn play(self, row: RowKey, clip: ClipPath) {
        let open = self.0.with(|store| Rc::clone(&store.open));
        let player = self.player();
        let mut turn = None;
        player.update(|player| turn = Some(player.play(row)));
        let Some(turn) = turn else {
            return;
        };
        let opening = open(clip);
        drop(spawn(async move {
            let file = opening.recv().await.unwrap_or(Err(NoPlay::Unplayable));
            player.update(|player| player.opened(turn, file));
        }));
    }

    fn stop(self, row: RowKey) {
        // The conversation can be gone by the time its last card is.
        let Some(player) = self.0.try_with(|store| store.player) else {
            return;
        };
        let plays = untracked(|| player.try_get()).is_some_and(|player| player.at(row).is_some());
        if plays {
            player.update(|player| player.stop(row));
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
    let (at, height) = ((key, 0), stored(px(0.0)));
    let pressed = move || list.pressed(at, key, frame);
    let state = move || {
        clips
            .player()
            .with(|p| p.at(key).map(|(turn, paused, _)| (turn, paused)))
    };
    let playing = computed(move || {
        clips.player().with(|player| match player.at(key)? {
            (turn, _, Clip::Open(file)) => Some((turn, file.clone())),
            _ => None,
        })
    });
    let refused = computed(move || {
        clips.player().with(|player| match player.at(key)? {
            (.., Clip::Refused(why)) => Some(*why),
            _ => None,
        })
    });
    let runs = computed(move || refused.get().is_none() && matches!(state(), Some((_, false))));
    let controls = signal(None::<Controls>);
    stop_out_of_sight(frame, clips, key);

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
            clips.play(key, clip.clone());
        }
    };
    let play_or_pause = compact(label, Kind::Secondary, move || !list.active.get())
        .element_ref(&button)
        .on_press(press);
    let position = strings.get(Text::ChatVideoPosition);
    view()
        .element_ref(&frame)
        .on_layout(move |bounds: &Bounds<Points>| {
            if height.replace(bounds.size.height) != bounds.size.height {
                list.keep_in_view(at, under);
            }
        })
        .role(AccessibilityRole::Group)
        .label(name.clone())
        .w(px(WIDTH))
        .max_w(relative(1.0))
        .p(px(12.0))
        .flex_col()
        .gap(px(8.0))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(|| theme().border)
        .bg(|| theme().card)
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
                picture(
                    clips,
                    made,
                    file,
                    move || !runs.get(),
                    move || {
                        list.pressed_still(at);
                    },
                )
            })
        }))
        .child(
            view()
                .element_ref(&under)
                .flex_col()
                .gap(px(8.0))
                .child(buttons(play_or_pause, button, controls, position))
                .child(when(
                    move || refused.get().is_some(),
                    move || {
                        let says = refused.get().map(|why| strings.get(why.text()));
                        view()
                            .accessibility_live_region(|| LiveRegion::Polite)
                            .child(caption(says.unwrap_or_default()))
                    },
                )),
        )
}

/// Play or Pause, then the seek bar and the time while a video is open. When those go, the focus in
/// them goes to `play`.
fn buttons(
    play_or_pause: impl IntoElement,
    play: ElementRef,
    controls: Signal<Option<Controls>>,
    position: String,
) -> View {
    let bar = element_ref();
    hand_on_focus(bar, move || controls.with(|_| ()), play);
    view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(play_or_pause)
        .child(dynamic(move || {
            controls
                .get()
                .map(|controls| controls.row(position.clone()).element_ref(&bar))
        }))
}

fn picture(
    clips: Clips,
    controls: Controls,
    file: VideoFile,
    paused: impl Fn() -> bool + 'static,
    resizes: impl Fn() + 'static,
) -> impl IntoElement {
    let turn = controls.turn;
    let shape = signal(16.0 / 9.0);
    video_file(file)
        .element_ref(&controls.video)
        .accessibility_elements_hidden(true)
        .w_full()
        .max_h(px(TALLEST))
        .aspect_ratio(move || shape.get())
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

    /// The seek bar and the time.
    fn row(self, position: String) -> View {
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                slider()
                    .value(move || Some(SliderValue::Single(self.time.get())))
                    .max(self.length)
                    // Anywhere by pointer, and a hundredth of the video by key.
                    .step(0.0)
                    .disabled(move || self.length.get() <= 0.0)
                    .accessibility_label(Some(position.into()))
                    .app_class("flex-1 min-w-0")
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
fn stop_out_of_sight(frame: ElementRef, clips: Clips, row: RowKey) {
    cleanup(move || clips.stop(row));
    let window = current_window();
    effect(move || {
        if window.state().is_some_and(|state| !state.visible) {
            clips.stop(row);
        }
    });
    let Some(screen) = use_context::<Screen>() else {
        return;
    };
    let spot = Spot::new(frame, screen);
    let (owner, looking) = (Owner::current(), stored(false));
    watch_scroll(
        move || screen.list.node(),
        move |_| {
            let plays = clips
                .player()
                .with_untracked(|player| player.at(row).is_some());
            if !plays || looking.replace(true) {
                return;
            }
            owner.run(|| {
                drop(spawn(async move {
                    timer(LOOK).await;
                    // A scroll from here on is looked at anew.
                    looking.replace(false);
                    if spot.away().await >= 0.0 {
                        clips.stop(row);
                    }
                }));
            });
        },
    );
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
