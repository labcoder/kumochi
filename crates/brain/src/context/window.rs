//! What fits a model on this computer: its server's context size, shared between the request and
//! the answer, and the drawing tool a request that size is offered.

use super::bound::tool_bytes;
use super::{BOUND, Origin, ToolSchema};
use crate::connections::chat::request::MAX_OUTPUT_TOKENS;
use crate::engines::DRAW;

/// The size a server that reports none is taken to have: Ollama's default on a small computer.
const ASSUMED: u32 = 4_096;
/// A token's worth of a request's JSON, low so an estimate sends too little rather than too much
/// [guess].
const BYTES_PER_TOKEN: usize = 3;

/// A local server's context size, in tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window(u32);

impl Window {
    /// The size its server `reported`, if it did.
    pub(crate) fn of(reported: Option<u32>) -> Self {
        Self(reported.filter(|&size| size > 0).unwrap_or(ASSUMED))
    }

    /// The most tokens an answer may take: a quarter of the context, up to [`MAX_OUTPUT_TOKENS`].
    pub(crate) fn answer(self) -> u32 {
        (self.0 / 4).clamp(1, MAX_OUTPUT_TOKENS)
    }

    /// What a request of `origin` may hold: the rest of the context.
    pub(crate) fn limits(self, origin: Origin) -> Limits {
        let left = usize::try_from(self.0 - self.answer().min(self.0)).unwrap_or(usize::MAX);
        let bound = left.saturating_mul(BYTES_PER_TOKEN).min(BOUND);
        Limits {
            bound,
            draw: drawing(origin, bound),
        }
    }
}

/// How large a local request may be, and how it's told to draw, if it may.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The most bytes of JSON, everything included.
    pub(crate) bound: usize,
    pub(crate) draw: Option<ToolSchema>,
}

/// The one place that picks the drawing tool a local request of at most `bound` bytes is offered:
/// none once its description would take over half of it.
fn drawing(origin: Origin, bound: usize) -> Option<ToolSchema> {
    super::tools(origin)
        .into_iter()
        .find(|tool| tool.name == DRAW)
        .filter(|tool| tool_bytes(tool) <= bound / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer's share, the request's bytes and whether it may draw, at each size that matters.
    #[test]
    fn a_context_is_shared_between_the_request_and_its_answer() {
        for (reported, answer, bound, draws) in [
            (None, 1_024, 9_216, false),
            (Some(0), 1_024, 9_216, false),
            (Some(1), 1, 0, false),
            (Some(256), 64, 576, false),
            (Some(4_096), 1_024, 9_216, false),
            (Some(16_384), 4_096, 36_864, false),
            (Some(32_768), 4_096, 86_016, true),
            (Some(262_144), 4_096, BOUND, true),
            (Some(u32::MAX), 4_096, BOUND, true),
        ] {
            let window = Window::of(reported);
            let limits = window.limits(Origin::Kumo);
            assert_eq!(
                (window.answer(), limits.bound, limits.draw.is_some()),
                (answer, bound, draws),
                "{reported:?}"
            );
        }
    }
}
