//! A link preview's text: the Open Graph title and description the brain loaded for one link
//! the user asked to preview, and why one didn't load.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// The longest URL a preview request carries, in bytes.
pub const MAX_URL_BYTES: usize = 2048;
/// The most characters a preview's title keeps.
pub const MAX_TITLE_CHARS: usize = 200;
/// The most characters a preview's description keeps.
pub const MAX_DESCRIPTION_CHARS: usize = 500;
/// The most characters the host a preview came from keeps.
pub const MAX_HOST_CHARS: usize = 255;

/// A link's address, carried to the brain for a preview the user asked to load.
///
/// Its Debug shows only its length: a URL is the user's content, and default Debug output of
/// the control messages that carry it would print it.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct PreviewUrl(String);

impl PreviewUrl {
    /// `url` as a preview request carries it.
    ///
    /// # Errors
    /// Refuses an empty URL or one over [`MAX_URL_BYTES`].
    pub fn new(url: impl Into<String>) -> Result<Self, PreviewFailure> {
        let url = url.into();
        if url.is_empty() || url.len() > MAX_URL_BYTES {
            return Err(PreviewFailure::Refused);
        }
        Ok(Self(url))
    }

    /// The address.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for PreviewUrl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let url = String::deserialize(deserializer)?;
        Self::new(url)
            .map_err(|_| <D::Error as serde::de::Error>::custom("a preview URL outside its bounds"))
    }
}

impl fmt::Debug for PreviewUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PreviewUrl").field(&self.0.len()).finish()
    }
}

/// One loaded link's Open Graph text, cleaned, bounded and with neither present when absent.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
pub struct PreviewText {
    /// The page's `og:title`.
    pub title: Option<String>,
    /// The page's `og:description`.
    pub description: Option<String>,
    /// The host, with a non-default port, the text was read from after any redirects.
    pub host: Option<String>,
}

impl PreviewText {
    /// Whether the page gave neither.
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.description.is_none()
    }
}

impl<'de> Deserialize<'de> for PreviewText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct AsSent {
            title: Option<String>,
            description: Option<String>,
            host: Option<String>,
        }

        let AsSent {
            title,
            description,
            host,
        } = AsSent::deserialize(deserializer)?;
        let over = |text: &Option<String>, limit| {
            text.as_ref()
                .is_some_and(|text| text.chars().count() > limit)
        };
        if over(&title, MAX_TITLE_CHARS)
            || over(&description, MAX_DESCRIPTION_CHARS)
            || over(&host, MAX_HOST_CHARS)
        {
            return Err(<D::Error as serde::de::Error>::custom(
                "preview text over its limit",
            ));
        }
        Ok(Self {
            title,
            description,
            host,
        })
    }
}

impl fmt::Debug for PreviewText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreviewText")
            .field(
                "title_chars",
                &self.title.as_ref().map(|s| s.chars().count()),
            )
            .field(
                "description_chars",
                &self.description.as_ref().map(|s| s.chars().count()),
            )
            .field("host_chars", &self.host.as_ref().map(|s| s.chars().count()))
            .finish()
    }
}

/// Why a link preview didn't load. Closed and content-free: never a parser diagnostic or page
/// text, so it can be logged and shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewFailure {
    /// The link, an address it named, or a redirect it took was refused.
    Refused,
    /// The request or response failed, or ran out of time.
    Failed,
    /// The page carried no Open Graph title or description.
    Empty,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{ControlToBrain, ControlToShell};

    const MARKER: &str = "SECRET-MARKER-7f3a";

    fn assert_absent(debug: &str) {
        assert!(!debug.contains(MARKER), "{debug}");
        assert!(
            !debug
                .as_bytes()
                .windows(MARKER.len())
                .any(|window| window == MARKER.as_bytes()),
            "{debug}"
        );
        // Neither as a formatted byte list.
        let numeric = MARKER
            .bytes()
            .map(|byte| byte.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        assert!(!debug.contains(&numeric), "{debug}");
    }

    #[test]
    fn a_preview_url_and_its_text_never_print_their_content() {
        let url = PreviewUrl::new(format!("https://example.com/{MARKER}")).unwrap();
        let text = PreviewText {
            title: Some(format!("Title {MARKER}")),
            description: Some(format!("Description {MARKER}")),
            host: Some(format!("{MARKER}.example")),
        };
        assert_absent(&format!("{url:?}"));
        assert_absent(&format!("{text:?}"));
        assert_absent(&format!(
            "{:?}",
            ControlToBrain::LinkPreview { request: 1, url }
        ));
        assert_absent(&format!(
            "{:?}",
            ControlToShell::LinkPreview {
                request: 1,
                result: Ok(text),
            }
        ));
    }

    #[test]
    fn a_preview_outside_its_bounds_does_not_decode() {
        let string = |bytes: usize| postcard::to_stdvec(&"a".repeat(bytes)).unwrap();
        assert!(postcard::from_bytes::<PreviewUrl>(&string(MAX_URL_BYTES)).is_ok());
        assert!(postcard::from_bytes::<PreviewUrl>(&string(MAX_URL_BYTES + 1)).is_err());
        assert!(postcard::from_bytes::<PreviewUrl>(&string(0)).is_err());
        let text = |title: Option<String>, description: Option<String>, host: Option<String>| {
            PreviewText {
                title,
                description,
                host,
            }
        };
        let cases = [
            (text(Some("é".repeat(MAX_TITLE_CHARS)), None, None), true),
            (
                text(Some("é".repeat(MAX_TITLE_CHARS + 1)), None, None),
                false,
            ),
            (
                text(None, Some("d".repeat(MAX_DESCRIPTION_CHARS)), None),
                true,
            ),
            (
                text(None, Some("d".repeat(MAX_DESCRIPTION_CHARS + 1)), None),
                false,
            ),
            (text(None, None, Some("h".repeat(MAX_HOST_CHARS))), true),
            (
                text(None, None, Some("h".repeat(MAX_HOST_CHARS + 1))),
                false,
            ),
        ];
        for (text, decodes) in cases {
            let bytes = postcard::to_stdvec(&text).unwrap();
            assert_eq!(
                postcard::from_bytes::<PreviewText>(&bytes).is_ok(),
                decodes,
                "{:?}",
                text.title.as_ref().map(String::len)
            );
        }
    }

    #[test]
    fn a_preview_url_is_bounded() {
        assert!(PreviewUrl::new("").is_err());
        assert!(PreviewUrl::new("https://example.com").is_ok());
        assert!(PreviewUrl::new("a".repeat(MAX_URL_BYTES)).is_ok());
        assert_eq!(
            PreviewUrl::new("a".repeat(MAX_URL_BYTES + 1)),
            Err(PreviewFailure::Refused)
        );
    }
}
