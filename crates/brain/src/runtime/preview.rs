//! Loaded link previews: the fetches one connection started, answered on that connection only.

use kumochi_protocol::message::ControlToShell;
use kumochi_protocol::preview::{PreviewFailure, PreviewText, PreviewUrl};

use super::{Ended, Full, Link};
use crate::link_preview::Fetcher;

/// The most previews one connection loads at once.
const MAX_PREVIEWS: usize = 2;

/// One loaded preview on its way back to the connection that asked.
pub(super) struct PreviewDone {
    pub(super) request: u32,
    pub(super) result: Result<PreviewText, PreviewFailure>,
}

impl Link<'_, '_> {
    /// Starts loading a preview of `url`, or answers that it didn't start because this
    /// connection already loads the most it does. The fetch is aborted with the connection.
    pub(super) fn preview_started(&mut self, request: u32, url: &PreviewUrl) -> Result<(), Ended> {
        while let Some(finished) = self.previews.try_join_next() {
            if finished.is_err() {
                tracing::warn!("a link preview task ended without an answer");
            }
        }
        let Some(out) = self.preview.clone() else {
            return Ok(());
        };
        if self.previews.len() >= MAX_PREVIEWS {
            self.control(&ControlToShell::LinkPreview {
                request,
                result: Err(PreviewFailure::Failed),
            })
            .map_err(|Full| Ended::Lost)?;
            return Ok(());
        }
        let url = url.as_str().to_owned();
        self.previews.spawn(async move {
            let result = Fetcher::new().load(&url).await;
            let _ = out.send(PreviewDone { request, result }).await;
        });
        Ok(())
    }
}
