// Added for Kumochi: a video plays one open file (docs/development/shell-nsh.md).
//! The system's player gets the number of an open file. The number means that file only in this
//! process, so a system that read it in another would play nothing here. The player answers on the
//! main thread's run loop, so this test runs without libtest's harness. It opens no window.

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        fs::File,
        sync::Mutex,
        time::{Duration, Instant},
    };

    use nsh_core::{VideoFile, element::{Root, video_file}, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::MainThreadMarker,
        objc2_app_kit::NSApplication,
        objc2_foundation::{NSDate, NSRunLoop},
    };

    /// A second of ffmpeg's test pattern, 64 by 64, H.264.
    const CLIP: &[u8] = include_bytes!("../../nsh-platform-windows/src/native/video/clip.mp4");

    static FILE: Mutex<Option<VideoFile>> = Mutex::new(None);
    static SEEN: Mutex<Seen> = Mutex::new(Seen {
        loaded: None,
        furthest: 0.0,
        ended: false,
        error: None,
    });

    #[derive(Clone, Debug)]
    struct Seen {
        /// Its length in seconds, its width and its height.
        loaded: Option<(f32, i32, i32)>,
        furthest: f32,
        ended: bool,
        error: Option<String>,
    }

    fn seen() -> std::sync::MutexGuard<'static, Seen> {
        SEEN.lock().unwrap()
    }

    #[component]
    fn Page() -> impl IntoElement {
        let file = FILE.lock().unwrap().take().unwrap();
        video_file(file)
            .size(px(64.0))
            .muted(true)
            .progress_interval(50.0)
            .on_load(|info: &VideoInfo| {
                seen().loaded = Some((info.duration, info.size.width.0, info.size.height.0));
            })
            .on_progress(|at: &VideoProgress| {
                let mut seen = seen();
                seen.furthest = seen.furthest.max(at.current_time);
            })
            .on_end(|| seen().ended = true)
            .on_error(|message: &str| seen().error = Some(message.to_owned()))
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let path = std::env::temp_dir().join(format!("nsh-video-file-{}.mp4", std::process::id()));
        std::fs::write(&path, CLIP).unwrap();
        let file = VideoFile::mp4(File::open(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).unwrap();
        *FILE.lock().unwrap() = Some(file.expect("an MP4"));

        let app = AppView::new(mtm, AppOptions::default());
        app.load(Root::of::<Page>().into());
        let deadline = Instant::now() + Duration::from_secs(30);
        while !seen().ended && seen().error.is_none() && Instant::now() < deadline {
            NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
        }
        app.stop();

        let seen = seen().clone();
        assert_eq!(seen.loaded, Some((1.0, 64, 64)), "{seen:?}");
        assert!(seen.ended && seen.furthest > 0.5, "{seen:?}");
        println!("video_file: ok");
    }
}
