//! The shell's launch flags: `--quit-after-ms=<1..=120000>`, in a Gate build
//! `--open-typing-after-ms=<1..=120000>` and `--kumo-preset=<state>[:<option>]...`, and where
//! [`draw_admission`] admits it `--draw-timing`. An owned Dev start can take `--live-budget=<count>`
//! in a debug build. Each flag comes at most once. The brain gives `--update-now` and Setup
//! `--after-update`.

use std::ffi::OsString;
use std::time::Duration;

use kumochi_protocol::constants::{
    self, DrawRefusal, GATE_IDENTITY, LIVE_BUDGET_ARG, ProductIdentity, Side, StartMode,
    live_budget_count,
};
use kumochi_protocol::update::Install;
use kumochi_shell_core::platform::admits_owned;
use kumochi_shell_core::startup::quit_after_ms;

use crate::ui::kumo::Preset;

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Launch {
    /// When the shell quits on its own, if it is given a deadline.
    pub(crate) quit_after: Option<Duration>,
    /// When the shell opens its typing panel, the way a later explicit request will; Gate only.
    pub(crate) open_typing_after: Option<Duration>,
    /// The Kumo the peek shows, held open, in place of the live one; Gate only.
    pub(crate) kumo: Option<Preset>,
    /// Whether the shell asks the brain's offline drawing replay once, as soon as its pair admits
    /// turns; only where [`draw_admission`] admits it.
    pub(crate) draw_timing: bool,
    pub(crate) live_budget: Option<u32>,
    /// Who asks this start to install a newer version the profile holds: the start itself,
    /// the person with Restart to update (`--update-now`), or no one, right after an install
    /// (`--after-update`).
    pub(crate) install: Option<Install>,
}

/// Why the flags were refused. Unit variants only, so no argument value is kept or shown.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LaunchError {
    #[error("--quit-after-ms must be between 1 and 120000")]
    QuitDelay,
    #[error("--quit-after-ms comes at most once")]
    Repeated,
    #[error("--open-typing-after-ms must be between 1 and 120000")]
    OpenDelay,
    #[error("--open-typing-after-ms comes at most once")]
    OpenRepeated,
    #[error("--kumo-preset names a state and its options")]
    Kumo,
    #[error("--kumo-preset comes at most once")]
    KumoRepeated,
    #[error("--draw-timing comes at most once")]
    DrawTimingRepeated,
    #[error("--live-budget needs a positive u32 count")]
    LiveBudget,
    #[error("--live-budget comes at most once")]
    LiveBudgetRepeated,
    #[error("--live-budget needs an owned Dev debug start")]
    LiveBudgetUnavailable,
    #[error("unknown launch flag")]
    Unknown,
}

impl Launch {
    /// The flags in `args`, the program name left out.
    pub(crate) fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, LaunchError> {
        let launch = if constants::SCOPED_GATE {
            Self::scoped_gate(args)
        } else {
            Self::parse_in::<GATE_IDENTITY>(draw_admission(StartMode::Draw), args)
        }?;
        if launch.live_budget.is_some()
            && !(cfg!(debug_assertions) && admits_owned(ProductIdentity::ACTIVE))
        {
            return Err(LaunchError::LiveBudgetUnavailable);
        }
        Ok(launch)
    }

    fn scoped_gate(args: impl Iterator<Item = OsString>) -> Result<Self, LaunchError> {
        let launch = Self::parse_in::<false>(Ok(StartMode::Normal), args)?;
        launch.quit_after.ok_or(LaunchError::QuitDelay)?;
        Ok(launch)
    }

    /// The flags in `args`, taking the typing opener and Kumo's preset only in a `GATE` build, and
    /// `--draw-timing` only when its `timing` admission answers `Draw`: any other build refuses
    /// them as unknown.
    fn parse_in<const GATE: bool>(
        timing: Result<StartMode, DrawRefusal>,
        args: impl Iterator<Item = OsString>,
    ) -> Result<Self, LaunchError> {
        let (mut quit_after, mut open_typing_after, mut kumo) = (None, None, None);
        let mut draw_timing = false;
        let mut live_budget = None;
        let mut install = Some(Install::Start);
        for arg in args {
            let arg = arg.to_str().ok_or(LaunchError::Unknown)?;
            let asked = match arg {
                constants::SHELL_UPDATE_NOW => Some(Some(Install::Pressed)),
                constants::SHELL_AFTER_UPDATE => Some(None),
                _ => None,
            };
            if let Some(asked) = asked {
                if std::mem::replace(&mut install, asked) != Some(Install::Start) {
                    return Err(LaunchError::Unknown);
                }
                continue;
            }
            if let Some(value) = arg.strip_prefix(LIVE_BUDGET_ARG) {
                let count = live_budget_count(value).ok_or(LaunchError::LiveBudget)?;
                if live_budget.replace(count).is_some() {
                    return Err(LaunchError::LiveBudgetRepeated);
                }
                continue;
            }
            if timing == Ok(StartMode::Draw) && arg == "--draw-timing" {
                if std::mem::replace(&mut draw_timing, true) {
                    return Err(LaunchError::DrawTimingRepeated);
                }
                continue;
            }
            if GATE && let Some(value) = arg.strip_prefix("--open-typing-after-ms=") {
                let delay = quit_after_ms(value).ok_or(LaunchError::OpenDelay)?;
                if open_typing_after.replace(delay).is_some() {
                    return Err(LaunchError::OpenRepeated);
                }
                continue;
            }
            if GATE && let Some(value) = arg.strip_prefix("--kumo-preset=") {
                let preset = Preset::parse(value).ok_or(LaunchError::Kumo)?;
                if kumo.replace(preset).is_some() {
                    return Err(LaunchError::KumoRepeated);
                }
                continue;
            }
            let value = arg
                .strip_prefix("--quit-after-ms=")
                .ok_or(LaunchError::Unknown)?;
            let delay = quit_after_ms(value).ok_or(LaunchError::QuitDelay)?;
            if quit_after.replace(delay).is_some() {
                return Err(LaunchError::Repeated);
            }
        }
        Ok(Self {
            quit_after,
            open_typing_after,
            kumo,
            draw_timing,
            live_budget,
            install,
        })
    }
}

/// This shell's drawing admission when a launch asks for `asked` (`Draw` with `--draw-timing`):
/// the shared predicate's shell rows, given this build's switches. On Windows only a Gate build
/// takes the flag; on the Mac only a `first-light` Dev debug build.
pub(crate) fn draw_admission(asked: StartMode) -> Result<StartMode, DrawRefusal> {
    constants::draw_admission(
        Side::Shell,
        kumochi_protocol::platform::Os::CURRENT,
        ProductIdentity::ACTIVE,
        cfg!(debug_assertions),
        false,
        cfg!(feature = "first-light"),
        asked,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Launch, LaunchError> {
        Launch::parse(args.iter().map(OsString::from))
    }

    fn after(millis: u64) -> Launch {
        Launch {
            quit_after: Some(Duration::from_millis(millis)),
            open_typing_after: None,
            kumo: None,
            draw_timing: false,
            live_budget: None,
            install: Some(Install::Start),
        }
    }

    #[test]
    fn a_dev_mac_takes_an_explicit_live_budget() {
        let takes_budget = cfg!(debug_assertions) && admits_owned(ProductIdentity::ACTIVE);
        for (flag, count) in [
            ("--live-budget=1", 1),
            ("--live-budget=4294967295", u32::MAX),
        ] {
            let expected = if takes_budget {
                Ok(Launch {
                    live_budget: Some(count),
                    ..after(500)
                })
            } else {
                Err(LaunchError::LiveBudgetUnavailable)
            };
            assert_eq!(parse(&["--quit-after-ms=500", flag]), expected);
        }
        for flag in [
            "--live-budget=",
            "--live-budget=0",
            "--live-budget=-1",
            "--live-budget=4294967296",
        ] {
            assert_eq!(parse(&[flag]), Err(LaunchError::LiveBudget));
        }
        assert_eq!(
            parse(&["--live-budget=1", "--live-budget=2"]),
            Err(LaunchError::LiveBudgetRepeated)
        );
    }

    #[test]
    fn scoped_gate_requires_a_deadline_and_rejects_other_gate_modes() {
        let parse = |args: &[&str]| Launch::scoped_gate(args.iter().map(Into::into));
        let timed = "--quit-after-ms=120000";
        assert_eq!(parse(&[timed]), Ok(after(120_000)));
        assert_eq!(parse(&[]), Err(LaunchError::QuitDelay));
        assert_eq!(parse(&[timed, timed]), Err(LaunchError::Repeated));
        assert_eq!(
            parse(&["--quit-after-ms=120001"]),
            Err(LaunchError::QuitDelay)
        );
        for extra in [
            "--draw-timing",
            "--open-typing-after-ms=1",
            "--kumo-preset=ready",
        ] {
            assert_eq!(parse(&[timed, extra]), Err(LaunchError::Unknown));
        }
    }

    #[test]
    fn launch_parses_only_its_flag() {
        for (args, expected) in [
            (&["--quit-after-ms=2000"][..], Ok(after(2000))),
            (
                &["--quit-after-ms=2000", "--quit-after-ms=3000"],
                Err(LaunchError::Repeated),
            ),
            (
                &["--quit-after-ms=2000", "--other"],
                Err(LaunchError::Unknown),
            ),
            (&["--other"], Err(LaunchError::Unknown)),
            (&["--quit-after-ms"], Err(LaunchError::Unknown)),
            // The brain relaunches a shell with no flags.
            (
                &[],
                Ok(Launch {
                    quit_after: None,
                    open_typing_after: None,
                    kumo: None,
                    draw_timing: false,
                    live_budget: None,
                    install: Some(Install::Start),
                }),
            ),
            (
                &["--update-now"],
                Ok(Launch {
                    quit_after: None,
                    install: Some(Install::Pressed),
                    ..after(1)
                }),
            ),
            (
                &["--after-update"],
                Ok(Launch {
                    quit_after: None,
                    install: None,
                    ..after(1)
                }),
            ),
            (
                &["--update-now", "--after-update"],
                Err(LaunchError::Unknown),
            ),
        ] {
            assert_eq!(parse(args), expected, "{args:?}");
        }
    }

    #[test]
    fn only_a_gate_build_takes_the_typing_opener() {
        let gate = |args: &[&str]| {
            Launch::parse_in::<true>(Ok(StartMode::Draw), args.iter().map(OsString::from))
        };
        let opens = |millis| Launch {
            open_typing_after: Some(Duration::from_millis(millis)),
            ..after(500)
        };
        for (args, expected) in [
            (
                &["--quit-after-ms=500", "--open-typing-after-ms=1"][..],
                Ok(opens(1)),
            ),
            (
                &["--open-typing-after-ms=120000", "--quit-after-ms=500"],
                Ok(opens(120_000)),
            ),
            (&["--open-typing-after-ms=0"], Err(LaunchError::OpenDelay)),
            (
                &["--open-typing-after-ms=120001"],
                Err(LaunchError::OpenDelay),
            ),
            (
                &["--open-typing-after-ms=1", "--open-typing-after-ms=2"],
                Err(LaunchError::OpenRepeated),
            ),
            (&["--open-typing-after-ms"], Err(LaunchError::Unknown)),
        ] {
            assert_eq!(gate(args), expected, "{args:?}");
        }
        const { assert!(!GATE_IDENTITY, "the tests build without the Gate identity") };
        for args in [
            &["--open-typing-after-ms=1"][..],
            &["--quit-after-ms=500", "--open-typing-after-ms=1"],
        ] {
            assert_eq!(parse(args), Err(LaunchError::Unknown), "{args:?}");
        }
    }

    #[test]
    fn only_a_gate_build_takes_kumos_preset() {
        let gate = |args: &[&str]| {
            Launch::parse_in::<true>(Ok(StartMode::Draw), args.iter().map(OsString::from))
        };
        let preset = Preset::parse("working:48:day").expect("a state and two options");
        for (args, expected) in [
            (
                &["--kumo-preset=working:48:day", "--quit-after-ms=500"][..],
                Ok(Launch {
                    kumo: Some(preset),
                    ..after(500)
                }),
            ),
            (&["--kumo-preset=sleepy"], Err(LaunchError::Kumo)),
            (&["--kumo-preset="], Err(LaunchError::Kumo)),
            (
                &["--kumo-preset=ready", "--kumo-preset=done"],
                Err(LaunchError::KumoRepeated),
            ),
            (&["--kumo-preset"], Err(LaunchError::Unknown)),
        ] {
            assert_eq!(gate(args), expected, "{args:?}");
        }
        assert_eq!(
            parse(&["--kumo-preset=ready"]),
            Err(LaunchError::Unknown),
            "the tests build without the Gate identity"
        );
    }

    #[test]
    fn only_a_gate_build_takes_the_draw_timing_fixture() {
        let gate = |args: &[&str]| {
            Launch::parse_in::<true>(Ok(StartMode::Draw), args.iter().map(OsString::from))
        };
        assert_eq!(
            gate(&["--quit-after-ms=500", "--draw-timing"]),
            Ok(Launch {
                draw_timing: true,
                ..after(500)
            })
        );
        assert_eq!(
            gate(&["--draw-timing", "--draw-timing"]),
            Err(LaunchError::DrawTimingRepeated)
        );
        assert_eq!(gate(&["--draw-timing=1"]), Err(LaunchError::Unknown));
        assert_eq!(
            Launch::parse_in::<true>(
                Err(DrawRefusal::RequiresGate),
                std::iter::once("--draw-timing".into())
            ),
            Err(LaunchError::Unknown),
            "the flag follows the admission, not the Gate identity"
        );
    }

    /// The tests build without the Gate identity, so only first light's Mac debug build takes it.
    #[test]
    fn this_build_takes_the_draw_timing_flag_only_on_mac_first_light() {
        let expected = if cfg!(all(
            target_os = "macos",
            feature = "first-light",
            debug_assertions
        )) {
            Ok(Launch {
                draw_timing: true,
                ..after(500)
            })
        } else {
            Err(LaunchError::Unknown)
        };
        assert_eq!(parse(&["--quit-after-ms=500", "--draw-timing"]), expected);
        assert_eq!(parse(&["--quit-after-ms=500"]), Ok(after(500)));
    }

    #[test]
    fn the_quit_delay_takes_one_to_120000() {
        for (value, expected) in [
            ("1", Ok(after(1))),
            ("120000", Ok(after(120_000))),
            ("0", Err(LaunchError::QuitDelay)),
            ("120001", Err(LaunchError::QuitDelay)),
            ("", Err(LaunchError::QuitDelay)),
        ] {
            assert_eq!(
                parse(&[&format!("--quit-after-ms={value}")]),
                expected,
                "--quit-after-ms={value}"
            );
        }
    }

    #[test]
    fn launch_errors_show_only_fixed_text() {
        const MARKER: &str = "private-fixture-value";
        for (args, debug, display) in [
            (
                vec![format!("--quit-after-ms={MARKER}")],
                "QuitDelay",
                "--quit-after-ms must be between 1 and 120000",
            ),
            (
                vec![format!("--{MARKER}")],
                "Unknown",
                "unknown launch flag",
            ),
            (
                vec![
                    "--quit-after-ms=1".to_owned(),
                    "--quit-after-ms=2".to_owned(),
                ],
                "Repeated",
                "--quit-after-ms comes at most once",
            ),
        ] {
            let error =
                Launch::parse(args.iter().map(OsString::from)).expect_err("the flags are refused");
            assert_eq!(format!("{error:?}"), debug, "{args:?}");
            assert_eq!(error.to_string(), display, "{args:?}");
        }
    }
}
