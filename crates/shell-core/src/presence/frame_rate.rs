//! How fast Kumochi animates: a cap or a floor fitted to the display's refresh, so every frame
//! waits the same whole number of refreshes. How it's paced: docs/development/frame-rate.md.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{KumoRate, MaxFrameRate};

/// Automatic's candidates.
const AUTOMATIC: [u16; 2] = [60, 72];

/// A frame steps at most this many effective intervals, so a stall can't fling what moves.
const MAX_STEP_FRAMES: f64 = 2.0;

/// The rate frames are drawn at: the display's refresh divided by the smallest whole number
/// that brings it to the cap or under. Automatic takes whichever of 60 and 72 comes out
/// higher, which is the one the refresh divides more evenly. With no known refresh, the cap.
pub fn effective(cap: MaxFrameRate, refresh: Option<Duration>) -> f64 {
    let Some(hz) = hertz(refresh) else {
        return f64::from(cap.fps().unwrap_or(AUTOMATIC[0]));
    };
    let fit = |cap: u16| hz / (hz / f64::from(cap)).ceil();
    match cap.fps() {
        Some(cap) => fit(cap),
        None => AUTOMATIC.into_iter().map(fit).fold(0.0, f64::max),
    }
}

/// What a paced loop keeps to: a user's cap, or the floor of Kumo's Balanced rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pace {
    /// At most this rate ([`effective`]).
    Cap(MaxFrameRate),
    /// At least this rate: the refresh divided by the largest whole number that keeps it there,
    /// so 60 is 72 at 144 Hz, not 48. A display slower than it, or one that reports no refresh,
    /// draws on every callback.
    AtLeast(u16),
}

impl From<MaxFrameRate> for Pace {
    fn from(cap: MaxFrameRate) -> Self {
        Self::Cap(cap)
    }
}

/// The rate `pace` draws at on `refresh`. With no known refresh, its own rate.
fn rate(pace: Pace, refresh: Option<Duration>) -> f64 {
    match pace {
        Pace::Cap(cap) => effective(cap, refresh),
        Pace::AtLeast(fps) => {
            let fps = f64::from(fps);
            hertz(refresh).map_or(fps, |hz| hz / (hz / fps).floor().max(1.0))
        }
    }
}

/// How soon after a drawn frame the next may draw: the paced interval less half a refresh,
/// so a late or early vsync never adds or drops a refresh. With no known refresh, the whole
/// interval for a cap, so callbacks at any rate never beat it, and none for a floor.
pub(crate) fn min_gap(pace: impl Into<Pace>, refresh: Option<Duration>) -> Duration {
    let pace = pace.into();
    let interval = 1.0 / rate(pace, refresh);
    match (hertz(refresh), pace) {
        (Some(hz), _) => Duration::from_secs_f64(interval - 0.5 / hz),
        // Callbacks that can't be placed could come at any rate, and waiting a floor's whole
        // interval between them would fall below it.
        (None, Pace::AtLeast(_)) => Duration::ZERO,
        (None, Pace::Cap(_)) => Duration::from_secs_f64(interval),
    }
}

/// The refresh in hertz, if it's a real one. Windows reports whole hertz, so rounding gives
/// back exactly the rate it reported.
fn hertz(refresh: Option<Duration>) -> Option<f64> {
    refresh
        .map(|interval| (1.0 / interval.as_secs_f64()).round())
        .filter(|hz| hz.is_finite() && *hz >= 1.0)
}

/// Whether Kumo is what the person is looking at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// The peek, onboarding and About.
    Main,
    /// Small beside other content, as in a header.
    Ambient,
}

/// The pace Kumo keeps, or `None` to draw every callback. Balanced's rates are floors: on a
/// 144 Hz screen 60 and 30 fit as 72 and 36.
pub(crate) fn kumo_pace(rate: KumoRate, focus: Focus) -> Option<Pace> {
    match (rate, focus) {
        (KumoRate::Uncapped, _) => None,
        (KumoRate::Balanced, Focus::Main) => Some(Pace::AtLeast(60)),
        (KumoRate::Balanced, Focus::Ambient) => Some(Pace::AtLeast(30)),
    }
}

/// Presence's one source of animation frames: the pacer, and whether a frame callback is armed.
/// Clients ask for frames; nothing else sets a timer.
#[derive(Debug, Default)]
pub struct FrameLoop {
    pacer: Pacer,
    armed: bool,
}

impl FrameLoop {
    /// Whether a callback must be armed now. An idle loop starts its pacer at `now`.
    pub fn want(&mut self, now: Instant) -> bool {
        if self.armed {
            return false;
        }
        self.armed = true;
        self.pacer.start(now);
        true
    }

    /// The seconds the callback at `now` steps, or `None` when it's too soon to draw.
    pub fn frame(
        &mut self,
        now: Instant,
        cap: MaxFrameRate,
        refresh: Option<Duration>,
    ) -> Option<f64> {
        self.pacer.frame(now, cap, refresh)
    }

    /// [`FrameLoop::frame`] at Kumo's `pace`.
    pub(crate) fn paced_frame(
        &mut self,
        now: Instant,
        pace: Pace,
        refresh: Option<Duration>,
    ) -> Option<f64> {
        self.pacer.frame(now, pace, refresh)
    }

    pub(crate) fn uncapped_frame(&mut self, now: Instant, refresh: Option<Duration>) {
        self.pacer.observe_refresh(refresh);
        self.pacer.drawn_at(now);
    }

    /// When the loop asks for its next callback at `cap` ([`Pacer::request_at`]).
    pub fn request_at(&self, cap: MaxFrameRate) -> Option<Instant> {
        self.pacer.request_at(cap)
    }

    /// [`FrameLoop::request_at`] at Kumo's `pace`.
    pub(crate) fn paced_request_at(&self, pace: Pace) -> Option<Instant> {
        self.pacer.request_at(pace)
    }

    /// No client wants frames: the next want arms a callback again.
    pub fn idle(&mut self) {
        self.armed = false;
    }
}

/// An animation's frame clock: which vsync callbacks draw, and how far each drawn frame steps.
#[derive(Debug, Default)]
pub(crate) struct Pacer {
    /// When the loop started, or the last frame drew.
    last: Option<Instant>,
    /// Whether a frame drew since the loop started; the first callback always draws.
    drawn: bool,
    /// The last real refresh the display reported, kept through a callback that reports none.
    refresh: Option<Duration>,
}

impl Pacer {
    fn observe_refresh(&mut self, refresh: Option<Duration>) {
        if self.refresh != refresh && hertz(refresh).is_some() {
            self.refresh = refresh;
        }
    }

    fn drawn_at(&mut self, now: Instant) {
        self.last = Some(now);
        self.drawn = true;
    }

    /// Starts the loop at `now`, so its first frame steps only the time since then.
    pub(crate) fn start(&mut self, now: Instant) {
        self.last = Some(now);
        self.drawn = false;
    }

    /// When a paced loop asks for its next callback: a refresh and a half before the one `pace`
    /// draws, so only the refresh before it, which the pace drops, also wakes the loop. The margin
    /// covers a frame stamped after its refresh and a late timer. `None` asks at once: before the
    /// first frame, with no known refresh, whose callbacks can't be placed, and when the pace draws
    /// every first or second refresh, where waiting would skip none.
    pub(crate) fn request_at(&self, pace: impl Into<Pace>) -> Option<Instant> {
        let refresh = self.refresh?;
        let last = self.last.filter(|_| self.drawn)?;
        let wait = min_gap(pace, self.refresh).saturating_sub(refresh);
        (wait > refresh).then(|| last + wait)
    }

    /// The seconds the callback at `now` steps, or `None` when it's too soon to draw.
    pub(crate) fn frame(
        &mut self,
        now: Instant,
        pace: impl Into<Pace>,
        refresh: Option<Duration>,
    ) -> Option<f64> {
        let pace = pace.into();
        self.observe_refresh(refresh);
        let since = self
            .last
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        if self.drawn && since < min_gap(pace, self.refresh) {
            return None;
        }
        self.drawn_at(now);
        Some(
            since
                .as_secs_f64()
                .min(MAX_STEP_FRAMES / rate(pace, self.refresh)),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use kumochi_protocol::message::MaxFrameRate;

    use super::{Focus, KumoRate, Pace, Pacer, effective, kumo_pace, min_gap, rate};

    fn hz(hz: f64) -> Duration {
        Duration::from_secs_f64(1.0 / hz)
    }

    fn cap(fps: u16) -> MaxFrameRate {
        MaxFrameRate::cap(fps).expect("a cap")
    }

    fn ms(ms: f64) -> Duration {
        Duration::from_secs_f64(ms / 1000.0)
    }

    /// Frames drawn in two seconds of callbacks at 144 Hz, each reporting `refresh`.
    fn drawn_in_two_seconds(pace: impl Into<Pace> + Copy, refresh: Option<Duration>) -> usize {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.start(start);
        (1..=288)
            .filter(|&n| {
                let at = start + Duration::from_nanos(6_944_444 * n);
                pacer.frame(at, pace, refresh).is_some()
            })
            .count()
    }

    /// Callbacks a loop that asks at `request_at` gets in two seconds at 144 Hz, and how many of
    /// them draw. Each frame reaches the loop `late` after its refresh. An ask already due then
    /// goes at once; a later one wakes `late` after it's due, so the first refresh at least that
    /// far on answers it.
    fn paced_in_two_seconds(cap: MaxFrameRate, late: Duration) -> (usize, usize) {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.start(start);
        let (mut called, mut drawn) = (0, 0);
        let mut arrived = start;
        for n in 1..=288 {
            let vsync = start + Duration::from_nanos(6_944_444 * n);
            let waits = |ask: Instant| ask > arrived && vsync < ask + late;
            if pacer.request_at(cap).is_some_and(waits) {
                continue;
            }
            called += 1;
            arrived = vsync + late;
            if pacer.frame(vsync + late, cap, Some(hz(144.0))).is_some() {
                drawn += 1;
            }
        }
        (called, drawn)
    }

    #[test]
    fn a_paced_loop_keeps_its_cap_when_late_and_skips_the_refreshes_it_would_drop() {
        // On time, the refresh before each drawn one also calls back: 2 a frame, not 5 or 3, past
        // the first frame's lone callback (and at 48, the last frame's ask at the 288th).
        assert_eq!(paced_in_two_seconds(cap(30), ms(0.0)), (115, 58));
        assert_eq!(paced_in_two_seconds(cap(60), ms(0.0)), (192, 96));
        assert_eq!(paced_in_two_seconds(cap(144), ms(0.0)), (288, 288));
        // Frames and asks running late still land on every refresh the cap draws.
        for late in [ms(2.0), ms(4.0)] {
            assert_eq!(paced_in_two_seconds(cap(30), late), (58, 58));
            assert_eq!(paced_in_two_seconds(cap(60), late), (96, 96));
            assert_eq!(paced_in_two_seconds(cap(144), late), (288, 288));
        }
    }

    #[test]
    fn a_loop_asks_at_once_unless_waiting_skips_a_refresh() {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.start(start);
        assert_eq!(pacer.request_at(cap(30)), None, "nothing drawn yet");
        assert_eq!(pacer.frame(start, cap(30), None), Some(0.0));
        assert_eq!(pacer.request_at(cap(30)), None, "no refresh to place it");
        assert!(
            pacer
                .frame(start + ms(40.0), cap(30), Some(Duration::ZERO))
                .is_some()
        );
        assert_eq!(
            pacer.request_at(cap(30)),
            None,
            "a zero refresh places nothing"
        );
        let drawn = start + ms(80.0);
        assert!(pacer.frame(drawn, cap(30), Some(hz(144.0))).is_some());
        let ask = pacer
            .request_at(cap(30))
            .expect("a drawn frame and a refresh");
        assert_eq!((ask - drawn).as_micros(), 24_305);
        // Where the cap draws every first or second refresh, waiting would skip none.
        for (after, fps, rate) in [(1, 60, 120.0), (2, 30, 60.0), (3, 144, 144.0)] {
            let at = drawn + Duration::from_secs(after);
            assert!(pacer.frame(at, cap(fps), Some(hz(rate))).is_some());
            assert_eq!(pacer.request_at(cap(fps)), None, "{fps} at {rate} Hz");
        }
        pacer.start(drawn + ms(500.0));
        assert_eq!(pacer.request_at(cap(30)), None, "a restart asks at once");
    }

    #[test]
    fn the_effective_rate_divides_the_refresh_evenly() {
        let auto = MaxFrameRate::AUTOMATIC;
        assert_eq!(effective(auto, Some(hz(144.0))), 72.0);
        assert_eq!(effective(auto, Some(hz(120.0))), 60.0);
        assert_eq!(effective(auto, Some(hz(60.0))), 60.0);
        assert_eq!(effective(auto, Some(hz(59.0))), 59.0);
        assert_eq!(effective(auto, Some(hz(59.94))), 60.0);
        assert_eq!(effective(auto, Some(hz(165.0))), 55.0);
        assert_eq!(effective(auto, Some(hz(240.0))), 60.0);
        assert_eq!(effective(cap(144), Some(hz(144.0))), 144.0);
        assert_eq!(effective(cap(120), Some(hz(144.0))), 72.0);
        assert_eq!(effective(cap(72), Some(hz(144.0))), 72.0);
        assert_eq!(effective(cap(60), Some(hz(144.0))), 48.0);
        assert_eq!(effective(cap(30), Some(hz(144.0))), 28.8);
        assert_eq!(effective(cap(144), Some(hz(60.0))), 60.0);
        assert_eq!(effective(cap(30), Some(hz(60.0))), 30.0);
    }

    #[test]
    fn with_no_refresh_the_cap_is_the_rate_and_the_whole_interval_the_gap() {
        assert_eq!(effective(MaxFrameRate::AUTOMATIC, None), 60.0);
        assert_eq!(effective(cap(144), None), 144.0);
        assert_eq!(effective(cap(72), Some(Duration::ZERO)), 72.0);
        assert_eq!(min_gap(cap(72), None).as_micros(), 13_888);
        assert_eq!(min_gap(cap(72), Some(Duration::ZERO)).as_micros(), 13_888);
    }

    #[test]
    fn the_gap_sits_half_a_refresh_before_the_frame_that_draws() {
        let micros = |fps: u16| min_gap(cap(fps), Some(hz(144.0))).as_micros();
        assert_eq!(micros(144), 3_472);
        assert_eq!(micros(72), 10_416);
        assert_eq!(micros(60), 17_361);
        // 0.8 of 28.8 fps lands exactly on the fourth refresh; half a refresh doesn't.
        assert_eq!(micros(30), 31_250);
        assert_eq!(min_gap(cap(144), Some(hz(60.0))).as_micros(), 8_333);
    }

    #[test]
    fn the_first_frame_and_a_restart_step_only_the_time_since_the_start() {
        for fps in [30, 144] {
            let start = Instant::now();
            let mut pacer = Pacer::default();
            pacer.start(start);
            let first = pacer.frame(start + ms(3.0), cap(fps), Some(hz(144.0)));
            assert_eq!(
                first.map(|step| (step * 1e6).round()),
                Some(3_000.0),
                "{fps}"
            );
            let restart = start + Duration::from_secs(5);
            pacer.start(restart);
            let first = pacer.frame(restart + ms(5.0), cap(fps), Some(hz(144.0)));
            assert_eq!(
                first.map(|step| (step * 1e6).round()),
                Some(5_000.0),
                "{fps}"
            );
        }
    }

    #[test]
    fn with_no_refresh_callbacks_at_144_hz_never_beat_the_cap() {
        assert_eq!(drawn_in_two_seconds(cap(30), None), 58);
        assert_eq!(drawn_in_two_seconds(cap(60), None), 96);
        assert_eq!(drawn_in_two_seconds(cap(120), None), 144);
        assert_eq!(drawn_in_two_seconds(cap(30), Some(hz(144.0))), 58);
    }

    #[test]
    fn kumo_keeps_at_least_sixty_in_focus_thirty_ambient_and_every_refresh_uncapped() {
        let refresh = Some(hz(144.0));
        let drawn = |rate: KumoRate, focus| {
            kumo_pace(rate, focus).map_or(288, |pace| drawn_in_two_seconds(pace, refresh))
        };
        assert_eq!(KumoRate::default(), KumoRate::Balanced);
        assert_eq!(
            kumo_pace(KumoRate::Balanced, Focus::Main),
            Some(Pace::AtLeast(60))
        );
        assert_eq!(
            kumo_pace(KumoRate::Balanced, Focus::Ambient),
            Some(Pace::AtLeast(30))
        );
        // The floors land on 72 and 36 a second at 144 Hz.
        assert_eq!(drawn(KumoRate::Balanced, Focus::Main), 144);
        assert_eq!(drawn(KumoRate::Balanced, Focus::Ambient), 72);
        assert_eq!(kumo_pace(KumoRate::Uncapped, Focus::Main), None);
        assert_eq!(kumo_pace(KumoRate::Uncapped, Focus::Ambient), None);
    }

    #[test]
    fn a_floor_takes_the_fewest_refreshes_that_still_reach_it() {
        let at_least = |fps, refresh| rate(Pace::AtLeast(fps), Some(hz(refresh)));
        for (refresh, main, ambient) in [
            (50.0, 50.0, 50.0),
            (60.0, 60.0, 30.0),
            (75.0, 75.0, 37.5),
            (120.0, 60.0, 30.0),
            (144.0, 72.0, 36.0),
            (165.0, 82.5, 33.0),
            (240.0, 60.0, 30.0),
        ] {
            assert_eq!(at_least(60, refresh), main, "60 at {refresh} Hz");
            assert_eq!(at_least(30, refresh), ambient, "30 at {refresh} Hz");
        }
        assert_eq!(rate(Pace::AtLeast(60), None), 60.0);
        assert_eq!(rate(Pace::AtLeast(60), Some(Duration::ZERO)), 60.0);
        assert_eq!(min_gap(Pace::AtLeast(60), None), Duration::ZERO);
        assert_eq!(
            min_gap(Pace::AtLeast(30), Some(Duration::ZERO)),
            Duration::ZERO
        );
        assert_eq!(
            min_gap(Pace::AtLeast(60), Some(hz(144.0))).as_micros(),
            10_416
        );
        assert_eq!(
            min_gap(Pace::AtLeast(30), Some(hz(144.0))).as_micros(),
            24_305
        );
    }

    #[test]
    fn a_callback_with_no_refresh_keeps_the_last_known_one() {
        let start = Instant::now();
        let early = start + ms(13.0);
        let mut unknown = Pacer::default();
        unknown.start(start);
        assert_eq!(unknown.frame(start, cap(72), None), Some(0.0));
        assert_eq!(
            unknown.frame(early, cap(72), None),
            None,
            "the whole interval"
        );
        let mut known = Pacer::default();
        known.start(start);
        assert_eq!(known.frame(start, cap(72), Some(hz(144.0))), Some(0.0));
        assert_eq!(
            known.frame(early, cap(72), None),
            Some(0.013),
            "144 Hz's slack"
        );
        assert_eq!(known.frame(early + ms(6.0), cap(72), None), None);
        assert_eq!(
            known.frame(early + ms(13.0), cap(72), Some(hz(144.0))),
            Some(0.013)
        );
    }

    #[test]
    fn a_frame_steps_its_whole_interval_and_a_stall_at_most_two() {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        pacer.start(start);
        let refresh = Some(hz(61.0));
        assert_eq!(pacer.frame(start, cap(30), refresh), Some(0.0));
        let interval = 3.0 / 61.0;
        let next = start + Duration::from_secs_f64(interval);
        let step = pacer.frame(next, cap(30), refresh).expect("draws");
        assert_eq!((step * 1e6).round(), 49_180.0, "no slow motion at 61 Hz");
        let stalled = pacer
            .frame(next + Duration::from_secs(5), cap(30), refresh)
            .expect("draws");
        assert_eq!((stalled * 1e6).round(), 98_361.0);
    }
}
