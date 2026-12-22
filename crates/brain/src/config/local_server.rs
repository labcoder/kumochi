//! `[local_server]`: the model server on this computer the user saved, with the tag its saver keeps
//! for it (docs/development/settings.md, "Config keys").

use std::num::NonZeroU64;

use kumochi_protocol::message::LocalModelId;
use toml::Value;

use super::{Config, invalid};

const LOCAL_SERVER: &str = "local_server";

/// The saved server as the file spells it. No `Debug`: nothing has checked the endpoint's text yet.
pub(crate) struct LocalServerEntry {
    pub(crate) endpoint: String,
    pub(crate) model: LocalModelId,
    pub(crate) tag: NonZeroU64,
    /// Whether the user said yes to sending pictures to exactly this endpoint and model.
    pub(crate) pictures: bool,
}

impl Config {
    /// The server `[local_server]` names; none when its endpoint, model or tag is missing or bad.
    pub(crate) fn local_server(&self) -> Option<LocalServerEntry> {
        let section = self.table.as_ref().ok()?.get(LOCAL_SERVER)?;
        read(section).or_else(|| invalid(LOCAL_SERVER))
    }
}

fn read(section: &Value) -> Option<LocalServerEntry> {
    let tag = section.get("tag")?.as_str()?;
    if !tag.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // The yes names the endpoint and model it was given for, so it ends when either is edited.
    let pictures = section.get("pictures").is_some_and(|yes| {
        ["endpoint", "model"]
            .iter()
            .all(|part| yes.get(part) == section.get(part))
    });
    Some(LocalServerEntry {
        endpoint: section.get("endpoint")?.as_str()?.to_owned(),
        model: LocalModelId::new(section.get("model")?.as_str()?).ok()?,
        tag: tag.parse().ok()?,
        pictures,
    })
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::ThreadId;

    use super::*;

    fn entry(text: &str) -> Option<(String, String, u64, bool)> {
        Config::parse(text, ThreadId(1))
            .expect("parses")
            .local_server()
            .map(|saved| {
                (
                    saved.endpoint,
                    saved.model.as_str().to_owned(),
                    saved.tag.get(),
                    saved.pictures,
                )
            })
    }

    #[test]
    fn a_saved_server_gets_pictures_only_on_a_yes_for_its_own_endpoint_and_model() {
        for (line, pictures) in [
            ("", false),
            (
                "pictures = { endpoint = \"127.0.0.1:8080\", model = \"local-model\" }",
                true,
            ),
            (
                "pictures = { endpoint = \"127.0.0.1:8081\", model = \"local-model\" }",
                false,
            ),
            (
                "pictures = { endpoint = \"127.0.0.1:8080\", model = \"other-model\" }",
                false,
            ),
            ("pictures = { endpoint = \"127.0.0.1:8080\" }", false),
            ("pictures = { model = \"local-model\" }", false),
            ("pictures = {}", false),
            ("pictures = true", false),
        ] {
            assert_eq!(
                entry(&format!(
                    "[local_server]\nendpoint = \"127.0.0.1:8080\"\nmodel = \"local-model\"\n\
                     tag = \"18446744073709551615\"\n{line}\n"
                )),
                Some((
                    "127.0.0.1:8080".to_owned(),
                    "local-model".to_owned(),
                    18_446_744_073_709_551_615,
                    pictures
                )),
                "{line:?}"
            );
        }
    }

    #[test]
    fn a_server_with_a_missing_or_bad_part_is_none() {
        let endpoint = "endpoint = \"127.0.0.1:8080\"\n";
        let model = "model = \"local-model\"\n";
        let tag = "tag = \"7\"\n";
        for fields in [
            String::new(),
            format!("{model}{tag}"),
            format!("{endpoint}{tag}"),
            format!("{endpoint}{model}"),
            format!("endpoint = 8080\n{model}{tag}"),
            format!("{endpoint}model = \"\"\n{tag}"),
            format!("{endpoint}model = 1\n{tag}"),
            format!("{endpoint}{model}tag = 7\n"),
            format!("{endpoint}{model}tag = \"\"\n"),
            format!("{endpoint}{model}tag = \"0\"\n"),
            format!("{endpoint}{model}tag = \"+7\"\n"),
            format!("{endpoint}{model}tag = \"18446744073709551616\"\n"),
        ] {
            assert_eq!(
                entry(&format!("[local_server]\n{fields}")),
                None,
                "{fields:?}"
            );
        }
        assert_eq!(entry("local_server = \"127.0.0.1:8080\""), None);
        assert_eq!(entry(""), None);
    }
}
