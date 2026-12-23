//! What the stage side needs from the system, one set of names on every system: the wgpu backend
//! a device opens on and the options of an independent device; a compositor visual of the stage
//! thread, the surface wgpu makes on it, the alpha mode it composites with and the step that
//! configures it; whether the system removed a device, and the watch that wakes the stage thread
//! when a device finished its work or is gone; the stage thread's host: its wake, timer and wait,
//! its messages, the refresh, the heaps' give-back, and the host window; DirectWrite's or Core Text's shaping for the
//! owner side's measure; and the label raster.
//! Every unsafe block of the stage side, and the measure's, lives here.

use std::time::Duration;

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "the compositor, the Direct3D calls wgpu doesn't wrap, a device's marker fence, the \
              stage thread's event, timer, wait, message and window calls, and DirectWrite's \
              layout for the measure"
)]
mod windows;

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "the Metal calls wgpu doesn't wrap, a device's marker command buffers, the host \
              panel and its notification observers on main, Core Text's layout for the measure, \
              and Core Graphics' bitmap for the label raster"
)]
mod macos;

/// Whether this system's stage opens a host for a drawing: Windows' does.
#[cfg(windows)]
pub const HOSTS: bool = true;
/// Whether this system's stage opens a host for a drawing: the Mac's does while its `HOSTING`
/// is on.
#[cfg(target_os = "macos")]
pub const HOSTS: bool = self::macos::HOSTING;
/// Whether this system's stage opens a host for a drawing: no other system has one.
#[cfg(not(any(windows, target_os = "macos")))]
pub const HOSTS: bool = false;

/// Asks the system to take back memory the process's heaps keep after it is freed; false when the
/// system refuses, which costs nothing but the memory.
#[cfg(windows)]
pub(crate) const GIVE_BACK: Option<fn() -> bool> = Some(self::windows::give_back);
/// None: only Windows' heaps were measured keeping what a drawing freed.
#[cfg(not(windows))]
pub(crate) const GIVE_BACK: Option<fn() -> bool> = None;

/// Extra time to prove a hidden panel is gone on a system that destroys it off the stage thread.
pub(crate) const RETIRE_PROOF_GRACE: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 2 } else { 0 });

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use self::host::Window;
#[cfg(not(windows))]
pub(crate) use self::host::{dispatch, refresh};
#[cfg(target_os = "macos")]
pub use self::macos::retire_all;
#[cfg(target_os = "macos")]
pub(crate) use self::macos::{ALPHA, BACKEND, Raster, Shaper, Watch, configure, removed};
#[cfg(target_os = "macos")]
pub(crate) use self::macos::{Signal, Timer, wait};
#[cfg(target_os = "macos")]
pub(crate) use self::macos::{Visual, Window, surface};
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use self::wake::{Signal, Timer, wait};
#[cfg(windows)]
pub(crate) use self::windows::{ALPHA, BACKEND, configure, independent};
#[cfg(all(test, windows))]
pub(crate) use self::windows::{Gate, join, leave, probe, read_source, remove, swap_chain};
#[cfg(windows)]
pub(crate) use self::windows::{Raster, Shaper, Visual, Watch, removed, surface};
#[cfg(windows)]
pub(crate) use self::windows::{Signal, Timer, Window, dispatch, refresh, wait};

#[cfg(any(windows, target_os = "macos"))]
use crate::limits::{LABEL_HALO, LABEL_HEIGHT, LABEL_LINE, LABEL_WIDTH, label_cell};

#[cfg(any(windows, target_os = "macos"))]
use super::{
    Align, Color, Label, LabelHalo, Shape,
    label::{LabelPlan, ScaleCell, baseline, colour_glyphs},
    units,
};

/// What woke the stage thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Woke {
    /// The signal was raised, or on the Mac main noted the stage's host.
    Signal,
    /// The timer fired.
    Timer,
    /// The watched device reached a marker or was removed: there is something to read.
    #[cfg_attr(
        not(any(windows, target_os = "macos")),
        expect(dead_code, reason = "only Windows and the Mac have a device to watch")
    )]
    Device,
    /// The thread's queue has a message.
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "only Windows' wait wakes for messages")
    )]
    Messages,
}

/// What the thread's host window noted since the last dispatch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    /// The display's size or scale may have changed.
    pub(crate) display: bool,
    /// The window was destroyed.
    pub(crate) gone: bool,
}

/// The face a label is measured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Weight {
    Regular,
    Bold,
}

/// At quit, on the UI thread: nothing, since only the Mac's host panels are owned off the stage
/// thread.
#[cfg(not(target_os = "macos"))]
pub fn retire_all() {}

#[cfg(not(target_os = "macos"))]
impl Window {
    /// The stage owns the window here, so its destruction can be proved on this turn.
    pub(crate) fn retire(
        &mut self,
        _: std::time::Instant,
    ) -> std::ops::ControlFlow<bool, std::time::Instant> {
        std::ops::ControlFlow::Break(self.destroy())
    }
}

/// Direct3D 12, which no build here enables, so the open answers `NoAdapter`.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) const BACKEND: wgpu::Backends = wgpu::Backends::DX12;

/// Premultiplied, as on Windows; never reached, since no surface is made here.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) const ALPHA: wgpu::CompositeAlphaMode = wgpu::CompositeAlphaMode::PreMultiplied;

/// Runs `configure` once, on this thread, so the caller's error scope sees its errors; never
/// reached, since no surface is made here.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn configure(_: &wgpu::Surface<'_>, configure: impl FnOnce()) {
    configure();
}

/// How one label fits the page: the one policy both systems' shapers follow, so the measure and
/// the label raster agree on every system. A line past [`LABEL_LINE`] is refused, text wider than
/// [`LABEL_WIDTH`] wraps at it, and text taller than [`LABEL_HEIGHT`] keeps the whole lines that
/// fit, at least one.
#[cfg(any(windows, target_os = "macos"))]
#[derive(Clone, Copy)]
pub(crate) struct Fit {
    /// One line's height.
    line: f32,
    /// The widest line unwrapped, trailing spaces included.
    width: f32,
    /// Where the label wraps: as asked, or at [`LABEL_WIDTH`] when it is wider unwrapped.
    pub(crate) wrap: Option<f32>,
    /// Whether the page's width, not the ask, set the wrap.
    capped: bool,
}

/// What a label keeps of its laid lines, and the size the measure answers.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct Kept {
    /// The whole lines kept.
    pub(crate) lines: f32,
    /// Whether lines past them are cut, so the last kept one ends in an ellipsis.
    pub(crate) cut: bool,
    /// Whether the page's width set the wrap, narrower than the text or the ask.
    pub(crate) capped: bool,
    /// Whether the kept lines are taller than the page, so the last is clipped by it: a single
    /// line taller than the page has no cut, as it has no line past it to mark.
    pub(crate) clipped: bool,
    /// As wide as the text, but no wider than the wrap, and as tall as the kept lines.
    pub(crate) size: [f32; 2],
}

#[cfg(any(windows, target_os = "macos"))]
impl Fit {
    /// Whether a label of `line`-tall lines may be laid out at all.
    pub(crate) fn admits(line: f32) -> bool {
        line.is_finite() && line > 0.0 && line <= LABEL_LINE
    }

    /// A label of `line`-tall lines, `width` wide unwrapped, asked to wrap at `wrap`.
    pub(crate) fn new(line: f32, width: f32, wrap: Option<f32>) -> Self {
        let capped = width > LABEL_WIDTH && wrap.is_none_or(|wrap| wrap >= LABEL_WIDTH);
        let wrap = if width > LABEL_WIDTH {
            Some(wrap.map_or(LABEL_WIDTH, |wrap| wrap.min(LABEL_WIDTH)))
        } else {
            wrap
        };
        Self {
            line,
            width,
            wrap,
            capped,
        }
    }

    /// What a label laid out in `lines` lines at the wrap keeps; none past `u16::MAX` lines.
    pub(crate) fn kept(&self, lines: u32) -> Option<Kept> {
        let lines = f32::from(u16::try_from(lines).ok()?);
        let kept = lines.min((LABEL_HEIGHT / self.line).floor()).max(1.0);
        Some(Kept {
            lines: kept,
            cut: kept < lines,
            capped: self.capped,
            clipped: self.line * kept > LABEL_HEIGHT,
            size: [
                self.wrap.map_or(self.width, |wrap| wrap.min(self.width)),
                (self.line * kept).min(LABEL_HEIGHT),
            ],
        })
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct NativeLayout<T> {
    pub(crate) data: T,
    pub(crate) left: f32,
    pub(crate) ascent: f32,
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct Shaped<T> {
    pub(crate) layout: NativeLayout<T>,
    pub(crate) size: [f32; 2],
    pub(crate) limited: bool,
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn shape_label<T>(
    text: &str,
    shape: Shape,
    page_halo: Option<Color>,
    text16: &mut Vec<u16>,
    native: impl FnOnce(&[u16], f32, Weight, Option<f32>, Align) -> Option<Shaped<T>>,
) -> Option<LabelPlan<NativeLayout<T>>> {
    let Shape::Text {
        origin,
        size,
        bold,
        color,
        max_width,
        align,
        halo,
        ..
    } = shape
    else {
        return None;
    };
    let weight = if bold { Weight::Bold } else { Weight::Regular };
    let halo = page_halo.map_or(LabelHalo::Off, |_| halo);
    let ring = halo.rings();
    units(text, text16);
    let shaped = native(text16, size, weight, max_width, align);
    text16.fill(0);
    let Shaped {
        layout,
        size,
        limited,
    } = shaped?;
    let cell = label_cell(size, if ring { LABEL_HALO } else { 0 })?;
    let [left, top] = cell.inset;
    let label = Label {
        baseline: baseline(layout.ascent, top)?,
        left,
        anchor: [origin[0] + layout.left, origin[1] + layout.ascent],
        color,
        recolour: !colour_glyphs(text),
        halo,
        scale: 256,
    };
    Some(LabelPlan {
        size: cell.size,
        scaled: (!ring && !limited).then_some(ScaleCell {
            size,
            ascent: layout.ascent,
        }),
        label,
        layout,
    })
}

/// Without DirectWrite or Core Text there is no shaper: no value of this type is ever made, so
/// every measure is refused.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) enum Shaper {}

#[cfg(not(any(windows, target_os = "macos")))]
impl Shaper {
    /// None: this system has no shaper.
    pub(crate) fn new(_: &str) -> Option<Self> {
        None
    }

    /// None: this system has no shaper to name a family for.
    pub(crate) fn system_family() -> Option<String> {
        None
    }

    /// Never reached: no shaper exists.
    pub(crate) fn line(&self, _: Weight, _: f32) -> f32 {
        match *self {}
    }

    /// Never reached: no shaper exists.
    pub(crate) fn covers(&self, _: &[u16], _: Weight) -> bool {
        match *self {}
    }

    /// Never reached: no shaper exists.
    pub(crate) fn measure(
        &mut self,
        _: &[u16],
        _: f32,
        _: Weight,
        _: Option<f32>,
    ) -> Option<[f32; 2]> {
        match *self {}
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RasterInitError {
    #[error("label raster unavailable")]
    Unavailable,
    #[cfg(windows)]
    #[error("initial label page clear refused")]
    InitialClear,
}

impl RasterInitError {
    pub(crate) fn retryable(&self) -> bool {
        match self {
            Self::Unavailable => false,
            #[cfg(windows)]
            Self::InitialClear => true,
        }
    }
}

/// Without Direct2D or Core Graphics only a test can lend a page to the stage.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) enum Raster {
    #[cfg(test)]
    Test(Box<dyn super::LabelPage<Layout = u16>>),
}

#[cfg(any(windows, target_os = "macos"))]
impl Raster {
    pub(crate) fn extend(
        &mut self,
        sheet: &mut super::Sheet,
        input: &super::BuildInput,
        part: super::Part<'_>,
        scale: f32,
    ) -> Result<(), super::Failure> {
        super::draw_labels(self, sheet, input, part, scale)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
impl Raster {
    /// This system has no raster.
    pub(crate) fn new(_: &str) -> Result<Self, RasterInitError> {
        Err(RasterInitError::Unavailable)
    }

    #[cfg_attr(
        not(test),
        expect(unused_variables, reason = "only a test can supply a page")
    )]
    pub(crate) fn extend(
        &mut self,
        sheet: &mut super::Sheet,
        input: &super::BuildInput,
        part: super::Part<'_>,
        scale: f32,
    ) -> Result<(), super::Failure> {
        match *self {
            #[cfg(test)]
            Self::Test(ref mut page) => super::draw_labels(&mut **page, sheet, input, part, scale),
        }
    }

    pub(crate) fn wipe(&mut self) -> bool {
        match *self {
            #[cfg(test)]
            Self::Test(ref mut page) => page.wipe(),
        }
    }

    pub(crate) fn page<T>(&mut self, _: u16, _: impl FnOnce(&mut [u8], u32) -> T) -> Option<T> {
        match *self {
            #[cfg(test)]
            Self::Test(_) => panic!("no device to read the page"),
        }
    }
}

/// Without a compositor in this build there is no visual: no value of this type is ever made.
#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Debug)]
pub(crate) enum Visual {}

#[cfg(not(any(windows, target_os = "macos")))]
impl Visual {
    /// Never reached: no visual exists.
    pub(crate) fn attach(&self) -> bool {
        match *self {}
    }

    /// Never reached: no visual exists.
    pub(crate) fn blank(&self) -> bool {
        match *self {}
    }
}

/// None: no visual exists on this system to make a surface on.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn surface(_: &wgpu::Instance, _: &Visual) -> Option<wgpu::Surface<'static>> {
    None
}

/// False: this system gives no independent device, so `options` stay as they are.
#[cfg(not(windows))]
pub(crate) fn independent(_: &mut wgpu::BackendOptions) -> bool {
    false
}

/// True: with no back end on this system, nothing can show the device is still there.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn removed(_: &wgpu::Device) -> bool {
    true
}

/// Without a back end there is no device to watch: no value of this type is ever made, so no
/// device opens.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) enum Watch {}

#[cfg(not(any(windows, target_os = "macos")))]
impl Watch {
    /// None: this system has no watch.
    pub(crate) fn new(_: &wgpu::Device, _: &wgpu::Queue) -> Option<Self> {
        None
    }

    /// Never reached: no watch exists.
    pub(crate) fn mark(&mut self) -> bool {
        match *self {}
    }

    /// Never reached: no watch exists.
    pub(crate) fn reached(&self) -> Option<bool> {
        match *self {}
    }

    /// Never reached: no watch exists.
    pub(crate) fn retain(self) {
        match self {}
    }
}

/// Without Windows' or the Mac's wake the signal, the timer and the wait are std's, so the stage
/// thread's loop is the same code.
#[cfg(not(any(windows, target_os = "macos")))]
mod wake {
    use std::{
        sync::{Condvar, Mutex, PoisonError},
        time::Instant,
    };

    use super::{Watch, Woke};

    /// The stage thread's wake: a raised flag and the condition it is waited on with.
    pub(crate) struct Signal {
        raised: Mutex<bool>,
        ready: Condvar,
    }

    impl Signal {
        #[expect(
            clippy::unnecessary_wraps,
            reason = "Windows' signature, where the system can refuse"
        )]
        /// A new flag, lowered.
        pub(crate) fn new() -> Option<Self> {
            Some(Self {
                raised: Mutex::new(false),
                ready: Condvar::new(),
            })
        }

        /// Raises the flag and wakes the wait.
        pub(crate) fn raise(&self) {
            *self.raised.lock().unwrap_or_else(PoisonError::into_inner) = true;
            self.ready.notify_one();
        }
    }

    /// The one due the wait sleeps until.
    pub(crate) struct Timer {
        due: Option<Instant>,
    }

    impl Timer {
        #[expect(
            clippy::unnecessary_wraps,
            reason = "Windows' signature, where the system can refuse"
        )]
        /// A timer with nothing due.
        pub(crate) fn new() -> Option<Self> {
            Some(Self { due: None })
        }

        /// Keeps `due` for the wait, or none.
        pub(crate) fn arm(&mut self, due: Option<Instant>, _: Instant) {
            self.due = due;
        }
    }

    /// Sleeps until the signal is raised or the due passes; a timer wake forgets the due. No
    /// watch exists to wake it.
    pub(crate) fn wait(signal: &Signal, timer: &mut Timer, _: Option<&Watch>) -> Option<Woke> {
        let mut raised = signal.raised.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if std::mem::take(&mut *raised) {
                return Some(Woke::Signal);
            }
            let Some(due) = timer.due else {
                raised = signal
                    .ready
                    .wait(raised)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let left = due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                timer.due = None;
                return Some(Woke::Timer);
            }
            raised = signal
                .ready
                .wait_timeout(raised, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// Off Windows no window notes anything and no compositor is read, and off the Mac too every
/// open answers `Window` with nothing left.
#[cfg(not(windows))]
mod host {
    use std::time::{Duration, Instant};

    #[cfg(not(target_os = "macos"))]
    use kumochi_protocol::geometry::WindowRef;

    use super::Seen;
    #[cfg(not(target_os = "macos"))]
    use super::Visual;
    #[cfg(not(target_os = "macos"))]
    use crate::stage::{HostFailure, OpenFailure, Opened, Stack};

    /// Nothing: no window exists to note anything.
    pub(crate) fn dispatch() -> Seen {
        Seen::default()
    }

    /// None: there is no compositor to read.
    pub(crate) fn refresh(_: Instant) -> Option<(Instant, Duration)> {
        None
    }

    /// No value of this type is ever made.
    #[cfg(not(target_os = "macos"))]
    pub(crate) enum Window {}

    #[cfg(not(target_os = "macos"))]
    impl Window {
        /// Always `Window`, with nothing left.
        pub(crate) fn open() -> Result<Self, OpenFailure> {
            Err(OpenFailure {
                kind: HostFailure::Window,
                gone: true,
            })
        }

        /// Never reached: no window exists.
        pub(crate) fn visual(&self) -> &Visual {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn opened(&self) -> Opened {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn moved(&self) -> bool {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn place(&self, _: Option<WindowRef>) -> Stack {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn stack(&self, _: Option<WindowRef>) -> Stack {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn show(&self) -> bool {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn hide(&self) -> bool {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn visible(&self) -> bool {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn exclude(&self) -> Result<u32, Option<u32>> {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn restore(&self, _: u32) -> bool {
            match *self {}
        }

        /// Never reached: no window exists.
        pub(crate) fn destroy(&mut self) -> bool {
            match *self {}
        }
    }
}
