//! A local video named in a message. Only a press hands it to the default player.

use std::pin::pin;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Instant;

use async_channel::{Receiver, Sender};
use kumochi_shell_core::attach::Unread;
use kumochi_shell_core::clip::ClipPath;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::RowKey;
use nsh_base::theme;
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, ElementRef, ImageSrc, Interactive, IntoElement,
    ParentElement, Styled, View, computed, dynamic, effect, element_ref, image, open_path, px,
    relative, signal, spawn, stored, timer, use_context, view, watch_scroll,
};
use nsh_core::geometry::{Bounds, Points};
use nsh_core::{LiveRegion, ResizeMode};

use super::List;
use super::answer::picture::{LOOK, Screen, Spot};
use super::pictures::Place;
use super::row::caption;
use crate::platform::shell::{ANSWER, before};
use crate::ui::button::{Kind, compact};
use crate::ui::text::body;

const WIDTH: f32 = 400.0;

#[derive(Debug)]
pub(super) struct Busy;

type Ready = Result<Receiver<ImageSrc>, Busy>;
pub(super) type Preview = Rc<dyn Fn(ClipPath) -> Receiver<Ready>>;

fn worker<T: Send + 'static>(run: impl FnOnce(Sender<T>) + Send + 'static) -> Receiver<T> {
    let (tell, told) = async_channel::bounded(1);
    drop(std::thread::Builder::new().spawn(move || {
        if !tell.is_closed() {
            run(tell);
        }
    }));
    told
}

pub(super) fn on_this_device() -> Preview {
    static SLOTS: [Mutex<()>; 4] = [const { Mutex::new(()) }; 4];
    Rc::new(|clip| {
        worker(move |ready| {
            let Some(draw) = clip.prepare_preview() else {
                return;
            };
            let Some(_slot) = SLOTS.iter().find_map(|slot| slot.try_lock().ok()) else {
                drop(ready.try_send(Err(Busy)));
                return;
            };
            let (tell, answer) = async_channel::bounded(1);
            let start = Instant::now();
            if ready.try_send(Ok(answer)).is_ok()
                && let Some(([w, h], pixels)) = draw(ANSWER)
                && start.elapsed() < ANSWER
            {
                drop(tell.try_send(ImageSrc::rgba(w, h, pixels)));
            }
        })
    })
}

pub(super) fn under(
    list: List,
    key: RowKey,
    words: impl Fn() -> Option<ClipPath> + 'static,
) -> Option<impl IntoElement> {
    let preview = list.conversation.clips.get()?;
    let clip = computed(words);
    Some(dynamic(move || {
        clip.get()
            .map(|clip| card(list, key, clip, Rc::clone(&preview)))
    }))
}

fn card(list: List, key: RowKey, clip: ClipPath, preview: Preview) -> View {
    let strings = list.conversation.strings.get();
    let (frame, name) = (element_ref(), clip.name().to_owned());
    let under = element_ref();
    let at = (key, 0);
    let label = strings.picture(&name);
    let picture = thumbnail(list, at, frame, clip.clone(), preview, label);
    let refused = signal(None);
    let opening = stored(false);
    let press = move || {
        if opening.replace(true) {
            return;
        }
        list.pressed(at, key, frame);
        refused.set(None);
        let clip = clip.clone();
        drop(spawn(async move {
            refused.set(play(clip).await.err());
            opening.replace(false);
        }));
    };
    let play = compact(
        strings.get(Text::ChatVideoPlay),
        Kind::Secondary,
        move || !list.active.get(),
    )
    .on_press(press);
    view()
        .element_ref(&frame)
        .on_layout(move |_: &Bounds<Points>| list.keep_in_view(at, under))
        .role(AccessibilityRole::Group)
        .label(name)
        .w(px(WIDTH))
        .max_w(relative(1.0))
        .p(px(12.0))
        .flex_col()
        .gap(px(8.0))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(|| theme().border)
        .bg(|| theme().card)
        .child(picture)
        .child(
            view()
                .element_ref(&under)
                .flex_col()
                .gap(px(8.0))
                .child(play)
                .child(dynamic(move || {
                    let why = refused.get()?;
                    Some(
                        view()
                            .accessibility_live_region(|| LiveRegion::Polite)
                            .child(caption(strings.get(why))),
                    )
                })),
        )
}

async fn play(clip: ClipPath) -> Result<(), Text> {
    let (path, _held) = worker(move |tell| drop(tell.try_send(clip.open())))
        .recv()
        .await
        .unwrap_or(Err(Unread::Failed))
        .map_err(|why| match why {
            Unread::Missing => Text::ChatVideoMissing,
            Unread::NotHere => Text::AttachNotHere,
            Unread::NotAFile | Unread::Linked => Text::ChatVideoNotAFile,
            Unread::InUse => Text::AttachInUse,
            Unread::Denied => Text::AttachDenied,
            Unread::Changed | Unread::Failed => Text::ChatVideoCantPlay,
        })?;
    open_path(path).await.map_err(|_| Text::ChatVideoCantPlay)
}

fn thumbnail(
    list: List,
    at: Place,
    frame: ElementRef,
    clip: ClipPath,
    preview: Preview,
    label: String,
) -> impl IntoElement {
    let shown = signal(None);
    let changing = element_ref();
    let title = body(clip.name().to_owned()).truncate();
    if let Some(screen) = use_context::<Screen>() {
        let spot = Spot::new(frame, screen);
        let window = current_window();
        let active = computed(move || {
            screen.active.get()
                && window
                    .state()
                    .is_none_or(|state| state.visible && !state.minimized)
        });
        let visible = signal(false);
        effect(move || {
            if !active.get() || shown.with(Option::is_some) {
                visible.set(false);
                return;
            }
            let looking = stored(false);
            watch_scroll(
                move || screen.list.node(),
                move |_| {
                    if looking.replace(true) {
                        return;
                    }
                    drop(spawn(async move {
                        timer(LOOK).await;
                        looking.replace(false);
                        let on_screen = spot.away().await < 0.0;
                        if on_screen != visible.get_untracked() {
                            visible.set(on_screen);
                        }
                    }));
                },
            );
        });
        effect(move || {
            if !visible.get() {
                return;
            }
            let (clip, preview) = (clip.clone(), Rc::clone(&preview));
            drop(spawn(async move {
                if let Some(src) = picture_in_view(&clip, &preview).await {
                    list.replacing(at, changing);
                    shown.set(Some(src));
                }
            }));
        });
    }
    view()
        .element_ref(&changing)
        .flex_col()
        .gap(px(8.0))
        .child(title)
        .child(dynamic(move || {
            Some(
                image(shown.get()?)
                    .accessible(true)
                    .role(AccessibilityRole::Image)
                    .label(label.clone())
                    .w_full()
                    .aspect_ratio(16.0 / 9.0)
                    .object_fit(ResizeMode::Contain)
                    .rounded(px(6.0)),
            )
        }))
}

async fn picture_in_view(clip: &ClipPath, preview: &Preview) -> Option<ImageSrc> {
    for attempt in 0..3 {
        if attempt > 0 {
            timer(LOOK).await;
        }
        if let Ok(answer) = preview(clip.clone()).recv().await.ok()? {
            return before(pin!(answer.recv()), timer(ANSWER)).await?.ok();
        }
    }
    None
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
