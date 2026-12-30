// Modified for Kumochi: graphics readiness and test hooks (docs/development/shell-nsh.md).
//! Windows backend for nsh: a Win32 window per surface, the views drawn
//! with Direct2D, text laid out with DirectWrite.
//!
//! - Each node is an [`view::NshView`], a retained view the core placed at
//!   its frame. A surface's window draws the whole tree with Direct2D into
//!   a flip-model swap chain ([`render`]): shadows and background, the
//!   content (text, image, canvas), the children, the border, then the
//!   items the view hosts (text editors, headers). nsh content needs no
//!   child windows. A window with web views composes them with
//!   DirectComposition between layers of what nsh draws before and after
//!   each one ([`compose`]), so nsh content drawn over a page covers it.
//! - The engine runs on its own thread ([`nsh_engine::Engine`]); each
//!   commit is one message posted to the window ([`surface`]).
//! - Text is shaped and broken into lines by DirectWrite on the engine
//!   thread; the main thread draws the layout it produced ([`text`]).
//! - Native animations and JS frame requests run on a frame ticker paced
//!   by the compositor (`DwmFlush`, [`window`]).
//!
//! [`AppView`] is one surface as a window (top-level or a child of the
//! embedding app's window); [`run_app`] opens one and runs the message
//! loop. Off Windows this crate is empty.

#![cfg(windows)]

// A build that selects test targets turns `test-support` on for its binaries too, and with it
// nsh-engine's device hooks, so no optimized build may carry it.
#[cfg(all(feature = "test-support", not(debug_assertions)))]
compile_error!(
    "nsh-platform-windows's test-support is for debug test builds: build release binaries without test targets, as in `cargo build --release`"
);

mod access;
#[cfg(feature = "dev")]
mod agent;
mod animation;
mod app;
mod app_window;
#[cfg_attr(not(feature = "media"), path = "audio_off.rs")]
mod audio;
mod backdrop;
mod box_none;
mod canvas;
mod chrome;
mod compose;
mod cursor;
mod cxx_guard;
mod decor;
#[cfg(feature = "dev")]
pub mod dev;
mod file_drop;
mod file_requests;
mod fps;
mod geom;
mod gfx;
mod global_shortcut;
mod gpu_view;
mod headless;
mod image;
mod input;
mod keyboard;
mod keymap;
mod linking;
mod login_item;
mod media_session;
mod mount;
mod native;
mod navigation;
mod network;
mod notifications;
mod picker;
mod popup;
mod presence;
mod presenting;
mod quit_request;
mod render;
mod richedit;
mod scroll;
mod selectable_view;
mod session;
mod shader;
mod shell;
mod surface;
#[cfg(feature = "dev")]
mod synth;
mod system;
mod text;
mod text_input;
mod transition;
mod tray;
mod view;
mod window;
mod window_close;
mod window_state;
mod words;

pub use nsh_core::{
    Cursor, FocusDirection, file_type,
    platform::{Appearance, Locale},
};
#[cfg(feature = "shader")]
pub use nsh_engine::shader::platform as fxc;
pub use nsh_engine::{
    App, Bundle, ByteSize, CacheLocation, CacheOptions, CachePolicy, Limits, Root,
};
pub use windows;

#[cfg(feature = "test-support")]
pub use input::SelectionTest;

#[cfg(feature = "js")]
pub use crate::app::host_profile;
#[cfg(feature = "dev")]
pub use crate::app::set_root;
pub use crate::{
    app::{
        AppOptions, AppSource, AppView, WindowDisplay, debug_output, fatal_error, run_app,
        set_components, set_ui_sets,
    },
    compose::Placement,
    gfx::graphics_ready,
    image::AssetBase,
    native::{
        ComponentContext, ComponentFactory, Components, NativeComponent, Pointer, PointerKind,
        Wheel, WindowPlacement,
    },
    presenting::{ElementBounds, element_bounds, presenting_window},
    text::DWriteTextEngine,
    text_input::sensitive::bind_sensitive,
};
