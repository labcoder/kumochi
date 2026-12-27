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
/// The tokens kept for each picture beside a request's JSON: what Ollama itself takes one to use
/// [guess, since real use varies by model].
const PICTURE_TOKENS: usize = 768;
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

    /// What a request may hold: the rest of the context.
    pub(crate) fn limits(self) -> Limits {
        let left = usize::try_from(self.0 - self.answer().min(self.0)).unwrap_or(usize::MAX);
        let bound = left.saturating_mul(BYTES_PER_TOKEN).min(BOUND);
        Limits {
            bound,
            draw: drawing(bound),
            refused_draws: 0,
            pictures: 0,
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
    /// How many pictures the run carries, which `bound` doesn't count.
    pub(crate) pictures: usize,
}

impl Limits {
    /// What's left beside the pictures. Several take the drawing tool once it's over half of that;
    /// one takes room from older turns alone.
    pub(crate) fn beside_pictures(self) -> Self {
        let kept = self.pictures * PICTURE_TOKENS * BYTES_PER_TOKEN;
        let bound = self.bound.saturating_sub(kept);
        let draw = (self.draw).filter(|draw| self.pictures < 2 || tool_bytes(draw) <= bound / 2);
        Self {
            bound,
            draw,
            ..self
        }
    }
}

/// The one place that picks the drawing tool a local request of at most `bound` bytes is offered: the
/// compact one whatever the context, since a computer with no GPU can take minutes to read the full
/// one, and none once its description would take over half of the request.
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
            let limits = window.limits();
            assert_eq!(
                (window.answer(), limits.bound, limits.draw.is_some()),
                (answer, bound, draws),
                "{reported:?}"
            );
        }
    }

    /// Mutations: count one picture whatever the number; let the room wrap below nothing; let one
    /// picture take the drawing tool.
    #[test]
    fn each_picture_takes_its_tokens_from_the_words() {
        for (reported, pictures, bound, draws) in [
            (4_096, 0, 9_216, true),
            (2_048, 1, 2_304, true),
            (2_048, 2, 0, false),
            (4_096, 1, 6_912, true),
            (4_096, 5, 0, false),
            (16_384, 5, 25_344, true),
        ] {
            let limits = Limits {
                pictures,
                ..Window::of(Some(reported)).limits()
            }
            .beside_pictures();
            assert_eq!(
                (limits.bound, limits.draw.is_some()),
                (bound, draws),
                "{reported} {pictures}"
            );
        }
        let draw = Window::of(None).limits().draw.expect("compact draw");
        let least = tool_bytes(&draw) * 2 + 2 * 768 * 3;
        for (bound, draws) in [(least - 1, false), (least, true)] {
            let limits = Limits {
                bound,
                pictures: 2,
                ..Window::of(None).limits()
            };
            assert_eq!(limits.beside_pictures().draw.is_some(), draws, "{bound}");
        }
    }

    #[test]
    fn a_local_request_is_offered_compact_drawing_at_any_size_that_holds_it() {
        let small = Window::of(None).limits().draw.expect("compact draw");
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
            assert_eq!(
                Window::of(Some(size)).limits().draw.as_ref(),
                Some(&small),
                "{size}"
            );
        }
    }
}
