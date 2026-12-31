//! A local video named in a message. Only a press hands it to the default player.

use std::pin::pin;
use std::rc::Rc;
use std::time::Instant;

use async_channel::Receiver;
use kumochi_shell_core::attach::Unread;
use kumochi_shell_core::clip::ClipPath;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::RowKey;
use nsh_base::theme;
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, ElementRef, ImageSrc, Interactive, IntoElement,
    ParentElement, Styled, View, computed, dynamic, effect, element_ref, image, open_path, px,
    relative, signal, spawn, timer, use_context, view, watch_scroll,
};
use nsh_core::geometry::{Bounds, Points};
use nsh_core::{LiveRegion, ResizeMode};

use super::List;
use super::answer::picture::{LOOK, Screen, Spot};
use super::row::caption;
use crate::platform::shell::{ANSWER, before};
use crate::ui::button::{Kind, compact};
use crate::ui::text::body;

const WIDTH: f32 = 400.0;

pub(super) type Preview = Rc<dyn Fn(ClipPath) -> Receiver<ImageSrc>>;

fn worker<T: Send + 'static>(run: impl FnOnce() -> Option<T> + Send + 'static) -> Receiver<T> {
    let (tell, told) = async_channel::bounded(1);
    drop(std::thread::Builder::new().spawn(move || {
        if !tell.is_closed()
            && let Some(value) = run()
        {
            drop(tell.try_send(value));
        }
    }));
    told
}

pub(super) fn on_this_device() -> Preview {
    Rc::new(|clip| {
        let due = Instant::now() + ANSWER;
        worker(move || {
            let ([w, h], pixels) = clip.preview(due)?;
            Some(ImageSrc::rgba(w, h, pixels))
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
    let picture = thumbnail(frame, clip.clone(), preview, strings.picture(&name));
    let refused = signal(None);
    let opening = signal(false);
    let press = move || {
        list.pressed(at, key, frame);
        opening.set(true);
        let clip = clip.clone();
        drop(spawn(async move {
            refused.set(play(clip).await.err());
            opening.set(false);
        }));
    };
    let play = compact(
        strings.get(Text::ChatVideoPlay),
        Kind::Secondary,
        move || !list.active.get() || opening.get(),
    )
    .on_press(press);
    view()
        .element_ref(&frame)
        .on_layout(move |_: &Bounds<Points>| list.keep_in_view(at, under))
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
    let (path, _held) = worker(move || Some(clip.open()))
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
    frame: ElementRef,
    clip: ClipPath,
    preview: Preview,
    label: String,
) -> impl IntoElement {
    let shown = signal(None);
    if let Some(screen) = use_context::<Screen>() {
        let spot = Spot::new(frame, screen);
        let moved = signal(0_u64);
        watch_scroll(
            move || screen.list.node(),
            move |_| moved.update(|n| *n += 1),
        );
        let window = current_window();
        effect(move || {
            if shown.with(Option::is_some)
                || !screen.active.get()
                || window
                    .state()
                    .is_some_and(|state| !state.visible || state.minimized)
            {
                return;
            }
            moved.get();
            let (clip, preview) = (clip.clone(), Rc::clone(&preview));
            drop(spawn(async move {
                timer(LOOK).await;
                if spot.away().await < 0.0 {
                    let answer = preview(clip);
                    if let Some(Ok(src)) = before(pin!(answer.recv()), timer(ANSWER)).await {
                        shown.set(Some(src));
                    }
                }
            }));
        });
    }
    dynamic(move || {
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
    })
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
