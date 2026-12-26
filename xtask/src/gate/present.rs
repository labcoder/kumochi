//! Strict `PresentMon` 2.6 v1/raw-QPC rows and the first dock present after visible pill style.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};

const HEADER: &str = "Application,ProcessID,SwapChainAddress,Runtime,SyncInterval,PresentFlags,Dropped,TimeInSeconds,msInPresentAPI,msBetweenPresents,AllowsTearing,PresentMode,msUntilRenderComplete,msUntilDisplayed,msBetweenDisplayChange,msFlipDelay,msUntilRenderStart,msGPUActive,QPCTime";

#[derive(Debug)]
pub(super) struct PresentRows {
    rows: Vec<Present>,
    first_rows: Vec<SeedSource>,
    /// Chains that presented at a sync interval above 0: windows that wait for the display.
    waiting: HashSet<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Present {
    qpc: i64,
    swapchain: u64,
    dropped: bool,
    display_after_ms: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SeedSource {
    csv_row: usize,
    present: Present,
    between_presents_ms: Option<f64>,
    between_display_change_ms: Option<f64>,
}

/// A chain's first present, which `PresentMon` leaves out of its rows, worked back from the first
/// row it does write.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Seed {
    pub(super) qpc: i64,
    pub(super) displayed_qpc: Option<i64>,
    source: SeedSource,
}

/// The windows one launch showed while it was traced.
#[derive(Debug, Default)]
pub(super) struct Shown {
    /// The dock's hit proxy, which shows only with its dock and never presents.
    proxy: bool,
    others: BTreeSet<usize>,
    /// When each look began and ended, in QPC ticks.
    looks: Vec<(i64, i64)>,
}

impl Shown {
    /// Adds what one look saw: each visible window, and whether it is the proxy.
    pub(super) fn note(&mut self, look: (i64, i64), windows: &[(usize, bool)]) {
        self.looks.push(look);
        for &(window, proxy) in windows {
            if proxy {
                self.proxy = true;
            } else {
                self.others.insert(window);
            }
        }
    }

    /// The longest a window could have shown unseen from `created` until `until`. `None` when no
    /// look began after that.
    fn longest_gap(&self, created: i64, until: i64) -> Option<i64> {
        let mut since = created;
        let mut longest = 0;
        for &(began, ended) in &self.looks {
            longest = longest.max(ended - since);
            if began >= until {
                return Some(longest);
            }
            since = began;
        }
        None
    }
}

/// The clock and display one launch is judged by.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pace {
    /// The process's creation, in QPC ticks.
    pub(super) created: i64,
    pub(super) pill_style: i64,
    pub(super) frequency: i64,
    pub(super) refresh_hz: u32,
}

/// The dock's chain, and the longest the launch's windows went unseen before it showed a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Dock {
    pub(super) chain: u64,
    pub(super) seed: Seed,
    pub(super) present: i64,
    pub(super) displayed: i64,
    pub(super) longest_gap_ms: f64,
}

/// Why a chain has no [`Seed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unmeasured {
    Missing,
    Unavailable,
    InvalidClock,
}

pub(super) fn read(path: &Path, expected_pid: u32) -> Result<PresentRows> {
    parse(
        &fs::read_to_string(path).context("reading stopped PresentMon CSV")?,
        expected_pid,
    )
}

fn parse(text: &str, expected_pid: u32) -> Result<PresentRows> {
    ensure!(expected_pid > 0, "invalid expected PresentMon PID");
    ensure!(text.ends_with('\n'), "empty or truncated PresentMon CSV");
    let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines();
    let header = csv_fields(lines.next().context("missing PresentMon header")?)?;
    ensure!(
        header.iter().map(String::as_str).eq(HEADER.split(',')),
        "expected PresentMon 2.6 --v1_metrics --qpc_time header"
    );
    let mut rows = Vec::new();
    let mut first_rows = Vec::new();
    let mut latest = HashMap::new();
    let mut waiting = HashSet::new();
    for (index, line) in lines.enumerate() {
        let (source, interval) = parse_row(line, expected_pid, index + 2)
            .with_context(|| format!("invalid PresentMon row {}", index + 2))?;
        if interval > 0 {
            waiting.insert(source.present.swapchain);
        }
        let row = source.present;
        match latest.insert(row.swapchain, row.qpc) {
            None => first_rows.push(source),
            Some(before) => ensure!(
                before < row.qpc,
                "a chain's PresentMon rows are repeated or out of time order"
            ),
        }
        rows.push(row);
    }
    ensure!(!rows.is_empty(), "PresentMon CSV contains no presents");
    Ok(PresentRows {
        rows,
        first_rows,
        waiting,
    })
}

/// A row and its sync interval.
fn parse_row(line: &str, expected_pid: u32, csv_row: usize) -> Result<(SeedSource, u64)> {
    let fields = csv_fields(line)?;
    ensure!(fields.len() == 19, "wrong PresentMon column count");
    ensure!(
        !fields[0].is_empty() && !fields[3].is_empty() && !fields[11].is_empty(),
        "empty PresentMon text field"
    );
    let pid = unsigned(&fields[1])?;
    ensure!(pid == u64::from(expected_pid), "unexpected PresentMon PID");
    let address = fields[2]
        .strip_prefix("0x")
        .context("invalid swapchain address")?;
    ensure!(
        !address.is_empty() && address.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid swapchain address"
    );
    let swapchain = u64::from_str_radix(address, 16)?;
    ensure!(swapchain > 0, "null PresentMon swapchain");
    let interval = unsigned(&fields[4])?;
    unsigned(&fields[5])?;
    let dropped = bit(&fields[6])?;
    bit(&fields[10])?;
    for index in [7, 8, 12, 15, 17] {
        decimal(&fields[index])?;
    }
    signed_decimal(&fields[16])?;
    let display_after_ms = optional_interval(&fields[13])?.filter(|value| *value > 0.0);
    let qpc = i64::try_from(unsigned(&fields[18])?)?;
    ensure!(qpc > 0, "invalid raw PresentMon QPC");
    let source = SeedSource {
        csv_row,
        present: Present {
            qpc,
            swapchain,
            dropped,
            display_after_ms,
        },
        between_presents_ms: optional_interval(&fields[9])?,
        between_display_change_ms: optional_interval(&fields[14])?,
    };
    Ok((source, interval))
}

fn optional_interval(value: &str) -> Result<Option<f64>> {
    match value {
        "" | "NA" => Ok(None),
        value => Ok(Some(decimal(value)?)),
    }
}

fn unsigned(value: &str) -> Result<u64> {
    ensure!(
        !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
        "invalid unsigned PresentMon integer"
    );
    Ok(value.parse()?)
}

fn bit(value: &str) -> Result<bool> {
    match value {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => bail!("invalid PresentMon boolean"),
    }
}

fn decimal(value: &str) -> Result<f64> {
    let mut dots = 0;
    ensure!(
        !value.is_empty()
            && value.bytes().all(|byte| {
                if byte == b'.' {
                    dots += 1;
                    true
                } else {
                    byte.is_ascii_digit()
                }
            })
            && dots <= 1
            && value.bytes().any(|byte| byte.is_ascii_digit()),
        "invalid PresentMon decimal"
    );
    let number: f64 = value.parse()?;
    ensure!(
        number.is_finite() && number >= 0.0,
        "invalid PresentMon timing"
    );
    Ok(number)
}

fn signed_decimal(value: &str) -> Result<f64> {
    let magnitude = decimal(value.strip_prefix('-').unwrap_or(value))?;
    Ok(if value.starts_with('-') {
        -magnitude
    } else {
        magnitude
    })
}

fn csv_fields(line: &str) -> Result<Vec<String>> {
    let mut chars = line.chars().peekable();
    let mut fields = Vec::new();
    loop {
        let mut field = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                match chars.next() {
                    Some('"') if chars.peek() == Some(&'"') => {
                        chars.next();
                        field.push('"');
                    }
                    Some('"') => break,
                    Some('\r' | '\n') | None => bail!("truncated quoted PresentMon field"),
                    Some(ch) => field.push(ch),
                }
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch == ',' {
                    break;
                }
                ensure!(
                    !matches!(ch, '"' | '\r' | '\n'),
                    "invalid PresentMon CSV quoting"
                );
                field.push(ch);
                chars.next();
            }
        }
        fields.push(field);
        match chars.next() {
            Some(',') => {}
            None => return Ok(fields),
            _ => bail!("invalid text after quoted PresentMon field"),
        }
    }
}

impl PresentRows {
    /// The dock's chain: the one that waited for the display and showed a present, in a launch
    /// that `shown` no window but the dock. The windows are what tie it to the dock: `PresentMon`
    /// omits a chain that presents once, so a dock that did would leave another window's chain
    /// alone here, and only a visible window's present is shown. So the looks may leave no gap that
    /// could hold two frames of the display, the fewest that give a chain a row. A hosted fill
    /// shader's own visual never waits, so it is not taken for the dock even when it is alone.
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "a gap within one trace is converted to milliseconds, never an absolute QPC"
    )]
    pub(super) fn dock(&self, shown: &Shown, pace: Pace) -> Result<Dock> {
        ensure!(
            shown.proxy && shown.others.len() == 1,
            "the dock wasn't the only window the launch showed: {shown:?}"
        );
        let mut waiting = self.waiting.iter().copied();
        let chain = waiting
            .next()
            .context("no chain in the trace waited for the display")?;
        ensure!(
            waiting.next().is_none(),
            "several chains in the trace waited for the display"
        );
        let seed = self
            .seed(chain, pace.frequency)
            .map_err(|why| anyhow::anyhow!("first dock seed not measured: {why:?}"))?;
        ensure!(
            pace.pill_style > pace.created && seed.qpc >= pace.created,
            "dock evidence predates launch"
        );
        // shortcut: style proves eligibility, not pixels; use a draw witness when it can identify a successful on-window frame.
        let row = self
            .rows
            .iter()
            .find(|row| row.swapchain == chain && row.qpc >= pace.pill_style)
            .context("no dock present after the first visible pill style")?;
        let shown_at = row
            .display_after_ms
            .filter(|_| !row.dropped)
            .and_then(|ms| display_qpc(row.qpc, ms, pace.frequency))
            .context("no display proof for the first eligible dock row")?;
        let (present, displayed) = if seed.qpc >= pace.pill_style {
            (
                seed.qpc,
                seed.displayed_qpc.context("no dock seed display proof")?,
            )
        } else {
            (row.qpc, shown_at)
        };
        ensure!(
            present > pace.pill_style,
            "dock present tied the pill style"
        );
        let gap = shown
            .longest_gap(pace.created, shown_at)
            .context("no look at the windows came after the counted dock row showed")?;
        let longest_gap_ms = gap as f64 * 1000.0 / pace.frequency as f64;
        ensure!(
            gap * i64::from(pace.refresh_hz) < 2 * pace.frequency,
            "the launch's windows went unseen for {longest_gap_ms:.3} ms, which could hold two frames of another window at {} Hz",
            pace.refresh_hz
        );
        Ok(Dock {
            chain,
            seed,
            present,
            displayed,
            longest_gap_ms,
        })
    }

    pub(super) fn seed(
        &self,
        swapchain: u64,
        frequency: i64,
    ) -> std::result::Result<Seed, Unmeasured> {
        if swapchain == 0 || frequency <= 0 {
            return Err(Unmeasured::InvalidClock);
        }
        let source = *self
            .first_rows
            .iter()
            .find(|source| source.present.swapchain == swapchain)
            .ok_or(Unmeasured::Missing)?;
        let interval = source
            .between_presents_ms
            .filter(|ms| *ms > 0.0)
            .ok_or(Unmeasured::Unavailable)?;
        let delta = qpc_delta(interval, frequency).ok_or(Unmeasured::InvalidClock)?;
        let qpc = source
            .present
            .qpc
            .checked_sub(delta)
            .filter(|qpc| *qpc > 0)
            .ok_or(Unmeasured::InvalidClock)?;
        // The present stands on its own interval; without display proof its display is unmeasured.
        let displayed_qpc = source
            .present
            .display_after_ms
            .filter(|_| !source.present.dropped)
            .and_then(|ms| display_qpc(source.present.qpc, ms, frequency))
            .zip(source.between_display_change_ms)
            .and_then(|(displayed, ms)| displayed.checked_sub(qpc_delta(ms, frequency)?))
            .filter(|displayed| *displayed >= qpc);
        Ok(Seed {
            qpc,
            displayed_qpc,
            source,
        })
    }
}

/// Quantizes the delay to nanoseconds, below `PresentMon`'s 0.0001 ms timing precision.
fn display_qpc(present_qpc: i64, ms: f64, frequency: i64) -> Option<i64> {
    if present_qpc <= 0 {
        return None;
    }
    present_qpc.checked_add(qpc_delta(ms, frequency)?)
}

fn qpc_delta(ms: f64, frequency: i64) -> Option<i64> {
    if frequency <= 0 || !ms.is_finite() || ms <= 0.0 {
        return None;
    }
    let nanos = Duration::try_from_secs_f64(ms / 1000.0).ok()?.as_nanos();
    let ticks = nanos
        .checked_mul(u128::try_from(frequency).ok()?)?
        .checked_add(500_000_000)?
        / 1_000_000_000;
    let ticks = i64::try_from(ticks).ok()?;
    if ticks == 0 {
        return None;
    }
    Some(ticks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy)]
    enum Disposition {
        Presented,
        Dropped,
    }

    use Disposition::{Dropped, Presented};

    fn row(qpc: i64, swapchain: u64, disposition: Disposition, display_ms: &str) -> String {
        format!(
            "app.exe,35620,0x{swapchain:X},DXGI,0,0,{},0.30478100000000,0.3374,60.3792,0,Composed: Flip,0.7355,{display_ms},62.6153,0,0.3765,0.352,{qpc}\r\n",
            u8::from(matches!(disposition, Dropped))
        )
    }

    fn csv(rows: &str) -> String {
        format!("\u{feff}{HEADER}\r\n{rows}")
    }

    fn seed_row(qpc: i64, chain: u64, present_ms: &str, display_ms: &str) -> String {
        row(qpc, chain, Presented, "13")
            .replace(",60.3792,", &format!(",{present_ms},"))
            .replace(",62.6153,", &format!(",{display_ms},"))
    }

    /// A row of a chain that waits for the display (sync interval 1).
    fn waiting(row: &str) -> String {
        row.replace(",DXGI,0,", ",DXGI,1,")
    }

    #[test]
    fn a_seed_comes_from_its_own_chains_first_row() {
        let parsed = parse(
            &csv(&[
                seed_row(122, 10, "20", "20"),
                seed_row(222, 20, "20", "20"),
                seed_row(242, 20, "1", "1"),
            ]
            .concat()),
            35620,
        )
        .unwrap();
        let seed = parsed.seed(20, 1000).unwrap();
        assert_eq!((seed.qpc, seed.displayed_qpc), (202, Some(215)));
        assert_eq!((seed.source.csv_row, seed.source.present.qpc), (3, 222));
        assert_eq!(parsed.seed(30, 1000), Err(Unmeasured::Missing));
        assert_eq!(parsed.seed(20, 0), Err(Unmeasured::InvalidClock));
    }

    #[test]
    fn a_seed_without_its_present_interval_is_unmeasured() {
        let seed = |present_ms: &str| {
            parse(&csv(&seed_row(122, 10, present_ms, "20")), 35620).map(|rows| rows.seed(10, 1000))
        };
        for interval in ["", "NA", "0"] {
            assert_eq!(
                seed(interval).unwrap(),
                Err(Unmeasured::Unavailable),
                "{interval:?}"
            );
        }
        for (interval, why) in [
            ("200", "a seed can't precede the clock's origin"),
            ("0.0001", "less than a tick isn't a delay of 0"),
        ] {
            assert_eq!(
                seed(interval).unwrap(),
                Err(Unmeasured::InvalidClock),
                "{why}"
            );
        }
        for interval in ["NaN", "-1", "inf"] {
            assert!(seed(interval).is_err(), "{interval:?}");
        }
    }

    #[test]
    fn a_seed_without_display_proof_keeps_its_present() {
        let shown = |row: String| {
            let seed = parse(&csv(&row), 35620).unwrap().seed(10, 1000).unwrap();
            assert_eq!(seed.qpc, 102);
            seed.displayed_qpc
        };
        assert_eq!(shown(seed_row(122, 10, "20", "33")), Some(102));
        for change in ["", "NA", "0", "34", "200"] {
            assert_eq!(shown(seed_row(122, 10, "20", change)), None, "{change:?}");
        }
        for display in ["0", "NA"] {
            let row = seed_row(122, 10, "20", "20").replace(",13,", &format!(",{display},"));
            assert_eq!(shown(row), None, "{display:?}");
        }
        let dropped = seed_row(122, 10, "20", "20").replace("DXGI,0,0,0,", "DXGI,0,0,1,");
        assert_eq!(shown(dropped), None, "a dropped row proves no display");
    }

    /// A millisecond clock that starts with the process, on a 144 Hz display.
    const PACE: Pace = Pace {
        created: 0,
        pill_style: 80,
        frequency: 1000,
        refresh_hz: 144,
    };

    /// Looks every 4 ms, except from `gap.0` to `gap.1`, that all saw `windows`.
    fn looked(windows: &[(usize, bool)], gap: (i64, i64)) -> Shown {
        let mut shown = Shown::default();
        for at in (4..500)
            .step_by(4)
            .filter(|at| *at <= gap.0 || *at >= gap.1)
        {
            shown.note((at, at), windows);
        }
        shown
    }

    fn shown(windows: &[(usize, bool)]) -> Shown {
        looked(windows, (0, 0))
    }

    #[test]
    fn a_present_before_the_pill_has_visible_style_does_not_count() {
        let rows = parse(&csv(&waiting(&seed_row(386, 20, "7", "7"))), 35620).unwrap();
        let windows = shown(&[(1, false), (9, true)]);
        let first = rows
            .dock(
                &windows,
                Pace {
                    pill_style: 385,
                    ..PACE
                },
            )
            .unwrap();
        assert_eq!(first.seed.qpc, 379);
        assert_eq!((first.present, first.displayed), (386, 399));
        let earlier = rows.dock(&windows, PACE).unwrap();
        assert_eq!((earlier.present, earlier.displayed), (379, 392));
        for pill_style in [0, 379, 386, 387] {
            assert!(rows.dock(&windows, Pace { pill_style, ..PACE }).is_err());
        }
    }

    #[test]
    fn the_omitted_dock_present_cannot_borrow_the_first_rows_display_proof() {
        let rows = parse(&csv(&waiting(&seed_row(386, 20, "7", "0"))), 35620).unwrap();
        let windows = shown(&[(1, false), (9, true)]);
        assert!(rows.dock(&windows, PACE).is_err());
        let after_seed = Pace {
            pill_style: 380,
            ..PACE
        };
        let first = rows.dock(&windows, after_seed).unwrap();
        assert_eq!((first.present, first.displayed), (386, 399));
    }

    #[test]
    fn a_later_pill_needs_its_own_display_proof_and_window_watch() {
        let docks = [(1, false), (9, true)];
        let pace = Pace {
            pill_style: 380,
            ..PACE
        };
        let rows = |candidate: String| {
            parse(
                &csv(&[
                    waiting(&seed_row(350, 20, "7", "7")),
                    row(383, 30, Presented, "4"),
                    waiting(&candidate),
                    waiting(&row(408, 20, Presented, "7")),
                ]
                .concat()),
                35620,
            )
            .unwrap()
        };
        let trace = rows(row(389, 20, Presented, "10"));
        assert_eq!(trace.dock(&shown(&docks), pace).unwrap().present, 389);
        assert!(trace.dock(&looked(&docks, (376, 400)), pace).is_err());
        for candidate in [row(389, 20, Dropped, "10"), row(389, 20, Presented, "NA")] {
            assert!(rows(candidate).dock(&shown(&docks), pace).is_err());
        }
    }

    /// `PresentMon` writes no row for a chain that presented once. So when the dock did, and
    /// another window presented twice, the other window's chain is the only one in the trace.
    #[test]
    fn a_lone_chain_is_the_docks_only_when_no_other_window_showed() {
        let rows = parse(&csv(&waiting(&row(101, 20, Presented, "1"))), 35620).unwrap();
        let dock = rows.dock(&shown(&[(1, false), (9, true)]), PACE).unwrap();
        assert_eq!(dock.chain, 20);
        for (windows, why) in [
            (
                shown(&[(1, false), (2, false), (9, true)]),
                "a second window showed",
            ),
            (shown(&[(2, false)]), "a window that isn't the dock"),
            (shown(&[(9, true)]), "no dock was seen"),
        ] {
            assert!(rows.dock(&windows, PACE).is_err(), "{why}");
        }
    }

    /// Another window presents at 350 and 357 and closes before the next look; the dock presents
    /// once at 470, so it has no row. Both launches saw only the dock and its proxy.
    #[test]
    fn a_window_that_came_and_went_between_looks_leaves_the_launch_unmeasured() {
        let rows = parse(&csv(&waiting(&seed_row(357, 20, "7", "7"))), 35620).unwrap();
        let docks = [(1, false), (9, true)];
        let missed = rows.dock(&looked(&docks, (340, 372)), PACE);
        assert!(missed.unwrap_err().to_string().contains("32.000 ms"));
        assert!(
            rows.dock(&looked(&docks, (4, 20)), PACE).is_err(),
            "an earlier gap"
        );
        assert!(
            rows.dock(&looked(&docks, (0, 16)), PACE).is_err(),
            "a late first look"
        );
        assert!(
            rows.dock(&looked(&docks, (368, 500)), PACE).is_err(),
            "no look after it showed"
        );
        let after = rows.dock(&looked(&docks, (380, 440)), PACE).unwrap();
        assert_eq!((after.chain, after.longest_gap_ms), (20, 4.0));
        let slower = Pace {
            refresh_hz: 60,
            ..PACE
        };
        assert!(
            rows.dock(&looked(&docks, (340, 372)), slower).is_ok(),
            "32 ms is under two 60 Hz frames"
        );
    }

    #[test]
    fn a_chains_rows_must_be_in_time_order() {
        let rows = |first, second| {
            parse(
                &csv(&[
                    seed_row(first, 10, "20", "20"),
                    seed_row(150, 20, "20", "20"),
                    seed_row(second, 10, "20", "20"),
                ]
                .concat()),
                35620,
            )
        };
        assert!(rows(122, 222).is_ok(), "chains may interleave");
        assert!(rows(222, 122).is_err(), "a later present came first");
        assert!(rows(122, 122).is_err(), "one present twice");
    }

    #[test]
    fn the_dock_is_the_one_chain_that_waited_and_showed_a_present() {
        let dock = |rows: &[String]| {
            parse(&csv(&rows.concat()), 35620)
                .unwrap()
                .dock(&shown(&[(1, false), (9, true)]), PACE)
        };
        let hosted = row(100, 30, Presented, "1");
        assert_eq!(
            dock(&[hosted.clone(), waiting(&row(101, 10, Presented, "1"))])
                .unwrap()
                .chain,
            10,
            "the dock, not the hosted fill that presented first"
        );
        for (rows, why) in [
            (vec![hosted.clone()], "a lone chain that never waited"),
            (
                vec![hosted, waiting(&row(101, 10, Dropped, "0"))],
                "only the hosted fill was shown",
            ),
            (
                vec![
                    waiting(&row(100, 10, Presented, "1")),
                    waiting(&row(101, 20, Presented, "1")),
                ],
                "two windows waited",
            ),
        ] {
            assert!(dock(&rows).is_err(), "{why}");
        }
    }

    #[test]
    fn a_first_row_with_zero_display_change_keeps_the_seed_present_at_its_own_interval() {
        // The 27 Nov cold launch 7 row: a positive msBetweenPresents and msBetweenDisplayChange=0.
        let row = seed_row(8_451_993_332_586, 10, "128.9735", "0").replace(",13,", ",13.187,");
        let parsed = parse(&csv(&row), 35620).unwrap();
        let seed = parsed.seed(10, 10_000_000).unwrap();
        assert_eq!(seed.qpc, 8_451_992_042_851);
        assert_eq!(
            seed.displayed_qpc, None,
            "zero display change proves no display"
        );
    }

    #[test]
    fn accepts_negative_render_start_without_changing_present_or_display_endpoints() {
        let text = csv(
            "app.exe,35620,0x00000219B0B418E0,DXGI,0,0,0,0.33896090000000,0.09260000000000,9.50300000000000,0,Composed: Flip,0.46690000000000,11.69600000000000,6.94230000000000,0.00000000000000,-8.81940000000000,0.36800000000000,491958575952\r\n",
        );
        let parsed = parse(&text, 35620).unwrap();
        assert_eq!(parsed.rows.len(), 1);
        assert_eq!(
            parsed.rows[0],
            Present {
                qpc: 491_958_575_952,
                swapchain: 0x0219_B0B4_18E0,
                dropped: false,
                display_after_ms: Some(11.696),
            }
        );
        assert_eq!(
            display_qpc(491_958_575_952, 11.696, 10_000_000),
            Some(491_958_692_912)
        );
    }

    #[test]
    fn signed_render_start_keeps_other_timings_and_decimal_syntax_strict() {
        let valid = row(1000, 10, Presented, "1");
        let fields: Vec<_> = valid.trim_end().split(',').collect();
        for index in [7, 8, 9, 12, 13, 14, 15, 17] {
            let mut fields = fields.clone();
            fields[index] = "-1.0";
            assert!(
                parse(&csv(&format!("{}\r\n", fields.join(","))), 35620).is_err(),
                "column {index} remains nonnegative"
            );
        }
        for value in [
            "", "-", "--1", "+1", "-+1", "-NaN", "-inf", "-1e3", "-.", "-1.2.3", " -1", "-1 ",
        ] {
            let mut fields = fields.clone();
            fields[16] = value;
            assert!(
                parse(&csv(&format!("{}\r\n", fields.join(","))), 35620).is_err(),
                "invalid render start {value:?}"
            );
        }
        let mut fields = fields.clone();
        let overflow = format!("-{}", "9".repeat(400));
        fields[16] = &overflow;
        assert!(
            parse(&csv(&format!("{}\r\n", fields.join(","))), 35620).is_err(),
            "render start must remain finite"
        );
    }

    #[test]
    fn actual_bom_header_uses_raw_qpc_and_retains_dropped() {
        let text = csv(&[
            row(2_215_640_628_595, 0x277_660D_D170, Presented, "13.2356"),
            row(2_215_668_221_740, 0x277_660D_D170, Dropped, "0"),
        ]
        .concat());
        let parsed = parse(&text, 35620).unwrap();
        assert_eq!(parsed.rows.len(), 2, "dropped row must remain");
        assert_eq!(parsed.rows[0].qpc, 2_215_640_628_595, "raw integer QPC");
        assert!(parsed.rows[1].dropped, "dropped flag must remain");
        assert!(parse(&text, 1).is_err(), "every PID must match");
        let mixed_pid = csv(&[
            row(100, 10, Presented, "1"),
            row(200, 10, Presented, "1").replace(",35620,", ",1,"),
        ]
        .concat());
        assert!(
            parse(&mixed_pid, 35620).is_err(),
            "later PID must match too"
        );
    }

    #[test]
    fn render_start_may_precede_the_present_but_stays_a_number() {
        let valid = csv(&row(1000, 10, Presented, "1"));
        assert!(parse(&valid.replace(",0.3765,", ",-13.5436,"), 35620).is_ok());
        for bad in [",--1,", ",-,", ",-NaN,", ",1-,"] {
            assert!(
                parse(&valid.replace(",0.3765,", bad), 35620).is_err(),
                "must reject {bad}"
            );
        }
        assert!(parse(&valid.replace(",0.7355,", ",-0.7355,"), 35620).is_err());
    }

    #[test]
    fn rejects_empty_malformed_truncated_and_unknown_clock_csv() {
        let valid = csv(&row(1000, 10, Presented, "1"));
        for text in [
            String::new(),
            csv(""),
            valid.trim_end().to_owned(),
            valid.replace(",1000\r", ",1.5\r"),
            valid.replace(",1000\r", ",0\r"),
            valid.replace(",1000\r", ",9223372036854775808\r"),
            valid.replace("QPCTime", "CPUStartQPC"),
            valid.replace("ProcessID", "QPCTime"),
            valid.replace(",1,62", ",NaN,62"),
            format!("{valid}{}", row(1000, 10, Presented, "1")),
            valid.replace(",0.352,", ","),
            valid.replace("app.exe", "\"unterminated"),
        ] {
            assert!(parse(&text, 35620).is_err(), "must reject {text:?}");
        }
        let quoted = valid.replace("app.exe", "\"app, \"\"dev\"\".exe\"");
        assert_eq!(
            parse(&quoted, 35620).unwrap().rows.len(),
            1,
            "CSV escaped quotes and commas"
        );
        assert!(
            parse(&valid.replace("app.exe", "\"app\"junk"), 35620).is_err(),
            "quoted field must end at delimiter"
        );
    }

    #[test]
    fn display_conversion_rounds_delta_without_rounding_absolute_qpc() {
        assert_eq!(
            display_qpc(9_007_199_254_740_993, 13.2356, 10_000_000),
            Some(9_007_199_254_873_349),
            "absolute QPC beyond f64 integer precision remains exact"
        );
        assert_eq!(
            display_qpc(100, 1.25, 10_000),
            Some(113),
            "half tick rounds up"
        );
        assert_eq!(
            display_qpc(i64::MAX - 1, 1.0, 1000),
            Some(i64::MAX),
            "last valid tick"
        );
        assert_eq!(display_qpc(i64::MAX, 1.0, 1000), None, "addition overflow");
        assert_eq!(
            display_qpc(1, f64::INFINITY, 1000),
            None,
            "nonfinite latency"
        );
        assert_eq!(display_qpc(1, f64::MAX, 1000), None, "conversion overflow");
        assert_eq!(display_qpc(1, 1.0, -1), None, "invalid frequency");
    }
}
