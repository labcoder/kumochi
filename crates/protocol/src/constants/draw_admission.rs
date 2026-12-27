//! Who serves and who asks for the offline drawing replay: one predicate of explicit inputs, so
//! each row has one owner and its table test runs every system's rows on any host.

use super::ProductIdentity;
use crate::platform::Os;

/// What a start serves: the configured engines, or the offline drawing replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartMode {
    /// The configured engines.
    Normal,
    /// The offline drawing replay, in a build that compiles it in.
    Draw,
}

/// Which process asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The brain, which serves the replay.
    Brain,
    /// The shell, which takes `--draw-timing` and draws.
    Shell,
}

/// Why a drawing replay is refused. Unit variants only, so no input is kept or shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DrawRefusal {
    /// This build has no replay.
    #[error("drawing replay is not compiled in")]
    NotCompiledIn,
    /// Only the Gate identity draws here.
    #[error("drawing replay requires Gate identity")]
    RequiresGate,
    /// Only the Dev identity draws here.
    #[error("drawing replay requires Dev identity")]
    RequiresDev,
    /// A release replay brain serves nothing but the replay.
    #[error("release drawing replay requires draw mode")]
    RequiresDrawMode,
}

/// What `side` of a build serves or shows when a start asks for `asked` (the brain's draw mode,
/// the shell's `--draw-timing`). The first matching row answers, with `draw` for `asked == Draw`:
///
/// | `os` | `side` | Build | `draw` | Answer |
/// |---|---|---|---|---|
/// | macOS | either | any | false | `Normal` |
/// | macOS | either | not `first_light ∧ debug` | true | `NotCompiledIn` |
/// | macOS | either | `first_light ∧ debug` | true | `Draw` as Dev, else `RequiresDev` |
/// | Windows, other | shell | any, a release Gate shell included | any | `Draw` as Gate, else `RequiresGate` with `draw` and `Normal` without |
/// | Windows, other | brain | not `debug ∨ gate_draw_replay` on Windows | true | `NotCompiledIn` |
/// | Windows | brain | release, `gate_draw_replay` | any | `RequiresGate` unless Gate, then `RequiresDrawMode` without `draw` |
/// | Windows, other | brain | any other | any | `asked` as Gate or without `draw`, else `RequiresGate` |
///
/// # Errors
/// The first refusing row's refusal.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the build's switches, passed in so the table can name every row"
)]
pub fn draw_admission(
    side: Side,
    os: Os,
    identity: ProductIdentity,
    debug: bool,
    gate_draw_replay: bool,
    first_light: bool,
    asked: StartMode,
) -> Result<StartMode, DrawRefusal> {
    let draw = asked == StartMode::Draw;
    let gate = identity == ProductIdentity::GATE;
    if os == Os::MacOs {
        return if !draw {
            Ok(StartMode::Normal)
        } else if !(first_light && debug) {
            Err(DrawRefusal::NotCompiledIn)
        } else if identity == ProductIdentity::DEV {
            Ok(StartMode::Draw)
        } else {
            Err(DrawRefusal::RequiresDev)
        };
    }
    let release = os == Os::Windows && gate_draw_replay && !debug;
    match side {
        Side::Shell if draw && !gate => Err(DrawRefusal::RequiresGate),
        Side::Shell if gate => Ok(StartMode::Draw),
        Side::Shell => Ok(StartMode::Normal),
        Side::Brain if draw && !(os == Os::Windows && (debug || gate_draw_replay)) => {
            Err(DrawRefusal::NotCompiledIn)
        }
        Side::Brain if (draw || release) && !gate => Err(DrawRefusal::RequiresGate),
        Side::Brain if release && !draw => Err(DrawRefusal::RequiresDrawMode),
        Side::Brain => Ok(asked),
    }
}

#[cfg(test)]
mod tests {
    use super::{DrawRefusal, Os, ProductIdentity, Side, StartMode, draw_admission};

    const DEV: ProductIdentity = ProductIdentity::DEV;
    const GATE: ProductIdentity = ProductIdentity::GATE;
    const RELEASE: ProductIdentity = ProductIdentity::RELEASE;
    const NOT_IN: Result<bool, DrawRefusal> = Err(DrawRefusal::NotCompiledIn);
    const NEEDS_GATE: Result<bool, DrawRefusal> = Err(DrawRefusal::RequiresGate);
    const NEEDS_DEV: Result<bool, DrawRefusal> = Err(DrawRefusal::RequiresDev);
    const NEEDS_DRAW: Result<bool, DrawRefusal> = Err(DrawRefusal::RequiresDrawMode);

    type Row = (
        Side,
        Os,
        ProductIdentity,
        [bool; 4],
        Result<bool, DrawRefusal>,
    );

    fn check(rows: &[Row]) {
        for &(side, os, identity, [debug, gate_draw_replay, first_light, draw], expected) in rows {
            assert_eq!(
                draw_admission(
                    side,
                    os,
                    identity,
                    debug,
                    gate_draw_replay,
                    first_light,
                    if draw {
                        StartMode::Draw
                    } else {
                        StartMode::Normal
                    }
                ),
                expected.map(|draws| if draws {
                    StartMode::Draw
                } else {
                    StartMode::Normal
                }),
                "{side:?} {os:?} {} debug={debug} gate_draw_replay={gate_draw_replay} \
                 first_light={first_light} draw={draw}",
                identity.data_dir
            );
        }
    }

    /// `[debug, gate_draw_replay, first_light, draw]` per row; `Ok(true)` answers `Draw`.
    #[test]
    fn the_brain_answers_each_row_of_its_table() {
        use {Os::*, Side::Brain};
        check(&[
            (Brain, Windows, DEV, [true, false, false, true], NEEDS_GATE),
            (Brain, Windows, GATE, [true, false, false, true], Ok(true)),
            (Brain, Windows, DEV, [true, false, false, false], Ok(false)),
            (Brain, Windows, GATE, [true, true, false, false], Ok(false)),
            (Brain, Windows, GATE, [false, true, false, true], Ok(true)),
            (
                Brain,
                Windows,
                GATE,
                [false, true, false, false],
                NEEDS_DRAW,
            ),
            (Brain, Windows, DEV, [false, true, false, false], NEEDS_GATE),
            (
                Brain,
                Windows,
                RELEASE,
                [false, true, false, true],
                NEEDS_GATE,
            ),
            (Brain, Windows, GATE, [false, false, true, true], NOT_IN),
            (
                Brain,
                Windows,
                RELEASE,
                [false, false, false, false],
                Ok(false),
            ),
            (Brain, MacOs, DEV, [true, false, true, true], Ok(true)),
            (Brain, MacOs, DEV, [true, false, true, false], Ok(false)),
            (Brain, MacOs, GATE, [true, false, true, true], NEEDS_DEV),
            (Brain, MacOs, RELEASE, [true, false, true, true], NEEDS_DEV),
            (Brain, MacOs, RELEASE, [false, false, true, true], NOT_IN),
            (
                Brain,
                MacOs,
                RELEASE,
                [false, false, false, false],
                Ok(false),
            ),
            (Brain, MacOs, DEV, [true, true, false, true], NOT_IN),
            (Brain, MacOs, DEV, [false, true, true, true], NOT_IN),
            (Brain, MacOs, GATE, [false, true, true, false], Ok(false)),
            (Brain, Other, GATE, [true, true, true, true], NOT_IN),
            (Brain, Other, GATE, [false, true, false, false], Ok(false)),
        ]);
    }

    #[test]
    fn the_shell_answers_each_row_of_its_table() {
        use {Os::*, Side::Shell};
        check(&[
            (Shell, Windows, GATE, [true, false, false, false], Ok(true)),
            (Shell, Windows, DEV, [true, false, false, true], NEEDS_GATE),
            (Shell, Windows, DEV, [true, true, true, true], NEEDS_GATE),
            (Shell, Windows, DEV, [true, false, false, false], Ok(false)),
            (
                Shell,
                Windows,
                RELEASE,
                [false, false, false, true],
                NEEDS_GATE,
            ),
            (Shell, MacOs, DEV, [true, false, true, true], Ok(true)),
            (Shell, MacOs, DEV, [true, false, true, false], Ok(false)),
            (Shell, MacOs, GATE, [true, false, true, true], NEEDS_DEV),
            (Shell, MacOs, RELEASE, [true, false, true, true], NEEDS_DEV),
            (Shell, MacOs, RELEASE, [false, false, true, true], NOT_IN),
            (
                Shell,
                MacOs,
                RELEASE,
                [false, false, false, false],
                Ok(false),
            ),
            (Shell, MacOs, DEV, [true, false, false, true], NOT_IN),
            (Shell, MacOs, DEV, [false, false, true, true], NOT_IN),
            (Shell, MacOs, GATE, [false, false, false, false], Ok(false)),
            (Shell, Other, GATE, [false, false, false, false], Ok(true)),
            (Shell, Other, DEV, [true, false, false, true], NEEDS_GATE),
        ]);
    }

    /// `xtask draw-timing --prebuilt` runs a release Gate shell, which has no
    /// `gate-draw-replay` feature: it takes `--draw-timing` and draws, flag or not.
    #[test]
    fn a_release_gate_shell_on_windows_keeps_drawing() {
        use {Os::Windows, Side::Shell};
        check(&[
            (Shell, Windows, GATE, [false, false, false, true], Ok(true)),
            (Shell, Windows, GATE, [false, false, false, false], Ok(true)),
        ]);
    }

    #[test]
    fn refusals_show_fixed_text() {
        for (refusal, text) in [
            (
                DrawRefusal::NotCompiledIn,
                "drawing replay is not compiled in",
            ),
            (
                DrawRefusal::RequiresGate,
                "drawing replay requires Gate identity",
            ),
            (
                DrawRefusal::RequiresDev,
                "drawing replay requires Dev identity",
            ),
            (
                DrawRefusal::RequiresDrawMode,
                "release drawing replay requires draw mode",
            ),
        ] {
            assert_eq!(refusal.to_string(), text);
        }
    }
}
