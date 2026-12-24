//! What fits a model on this computer: its server's context size, shared between the request and
//! the answer, and the drawing tool a request that size is offered.

use super::bound::tool_bytes;
use super::{BOUND, ToolSchema};
use crate::connections::chat::request::MAX_OUTPUT_TOKENS;
use crate::engines::DRAW;

/// The size a server that reports none is taken to have: Ollama's default on a small computer.
const ASSUMED: u32 = 4_096;
/// A token's worth of a request's JSON, low so an estimate sends too little rather than too much:
/// `qwen2.5` on `llama-server` measured 3.5 with the compact drawing tool and 3.05 with the full one.
const BYTES_PER_TOKEN: usize = 3;
const SMALL_DRAW: &str = include_str!("../../prompts/draw-local.md");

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

    /// What a request may hold, the rest of the context, and offer a model that may draw or not.
    pub(crate) fn limits(self, draws: bool) -> Limits {
        let left = usize::try_from(self.0 - self.answer().min(self.0)).unwrap_or(usize::MAX);
        let bound = left.saturating_mul(BYTES_PER_TOKEN).min(BOUND);
        Limits {
            bound,
            draw: draws.then(|| drawing(bound)).flatten(),
            refused_draws: 0,
        }
    }
}

/// How large a local request may be, and how it's told to draw, if it may.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The most bytes of JSON, everything included.
    pub(crate) bound: usize,
    pub(crate) draw: Option<ToolSchema>,
    /// The run's rounds so far that held a refused compact drawing.
    pub(crate) refused_draws: u32,
}

/// The one place that picks the drawing tool a local request of at most `bound` bytes is offered, when
/// its model may draw: the compact one whatever the context, since a computer with no GPU can take
/// minutes to read the full one, and none once its description would take over half of the request.
fn drawing(bound: usize) -> Option<ToolSchema> {
    let small = ToolSchema {
        name: DRAW,
        description: SMALL_DRAW,
        parameters: serde_json::from_str(include_str!("../../prompts/draw-local.json"))
            .expect("the compact draw schema is JSON"),
    };
    (tool_bytes(&small) <= bound / 2).then_some(small)
}

pub(crate) fn is_small_draw(tool: &ToolSchema) -> bool {
    tool.name == DRAW && tool.description == SMALL_DRAW
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer's share, the request's bytes and whether it may draw, at each size that matters.
    #[test]
    fn a_context_is_shared_between_the_request_and_its_answer() {
        for (reported, answer, bound, draws) in [
            (None, 1_024, 9_216, true),
            (Some(0), 1_024, 9_216, true),
            (Some(1), 1, 0, false),
            (Some(256), 64, 576, false),
            (Some(4_096), 1_024, 9_216, true),
            (Some(16_384), 4_096, 36_864, true),
            (Some(32_768), 4_096, 86_016, true),
            (Some(262_144), 4_096, BOUND, true),
            (Some(u32::MAX), 4_096, BOUND, true),
        ] {
            let window = Window::of(reported);
            let limits = window.limits(true);
            assert_eq!(
                (window.answer(), limits.bound, limits.draw.is_some()),
                (answer, bound, draws),
                "{reported:?}"
            );
        }
    }

    #[test]
    fn a_local_request_is_offered_compact_drawing_at_any_size_that_holds_it() {
        let small = Window::of(None).limits(true).draw.expect("compact draw");
        assert!(is_small_draw(&small));
        let arguments = small.parameters["properties"]
            .as_object()
            .expect("properties");
        assert_eq!(
            arguments.keys().map(String::as_str).collect::<Vec<_>>(),
            ["alt", "links", "shapes"]
        );
        let least = tool_bytes(&small) * 2;
        assert_eq!(drawing(least - 1), None);
        assert_eq!(drawing(least), Some(small.clone()));
        for size in [16_384, 32_768, 262_144, u32::MAX] {
            assert_eq!(Window::of(Some(size)).limits(false).draw, None, "{size}");
            assert_eq!(
                Window::of(Some(size)).limits(true).draw.as_ref(),
                Some(&small),
                "{size}"
            );
        }
    }
}
