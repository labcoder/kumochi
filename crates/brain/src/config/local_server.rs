//! `[local_server]`: the model server on this computer the user saved, with the tag that names it
//! (docs/development/settings.md, "Config keys").

use std::num::NonZeroU64;

use kumochi_protocol::message::{LocalModelId, LocalServer, LoopbackAddress};
use toml::{Table, Value};

use super::{Config, ConfigError, invalid};

const LOCAL_SERVER: &str = "local_server";
const ENDPOINT: &str = "endpoint";
const MODEL: &str = "model";
const TAG: &str = "tag";
const PICTURES: &str = "pictures";

/// The saved server, and the tag its address and model keep until either changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalServerEntry {
    pub(crate) server: LocalServer,
    pub(crate) tag: NonZeroU64,
}

impl Config {
    /// The server `[local_server]` names; none when its endpoint, model or tag is missing or bad.
    pub(crate) fn local_server(&self) -> Option<LocalServerEntry> {
        read(self.table.as_ref().ok()?)
    }
}

fn read(table: &Table) -> Option<LocalServerEntry> {
    let section = table.get(LOCAL_SERVER)?;
    saved(section).or_else(|| invalid(LOCAL_SERVER))
}

fn saved(section: &Value) -> Option<LocalServerEntry> {
    let tag = section.get(TAG)?.as_str()?;
    if !tag.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // The yes names the endpoint and model it was given for, so it counts only while both match.
    let pictures = section.get(PICTURES).is_some_and(|yes| {
        [ENDPOINT, MODEL]
            .iter()
            .all(|part| yes.get(part) == section.get(part))
    });
    Some(LocalServerEntry {
        server: LocalServer {
            address: LoopbackAddress::new(section.get(ENDPOINT)?.as_str()?).ok()?,
            model: LocalModelId::new(section.get(MODEL)?.as_str()?).ok()?,
            pictures,
        },
        tag: tag.parse().ok()?,
    })
}

/// Saves `server` in `table`, or removes it. An unchanged address and model keep their tag; any
/// other server, one removed and added again included, gets a fresh one, so a chat that began on
/// one server never finds another under its tag.
pub(super) fn set(table: &mut Table, server: Option<LocalServer>) -> Result<(), ConfigError> {
    let Some(server) = server else {
        table.remove(LOCAL_SERVER);
        return Ok(());
    };
    let tag = match read(table) {
        Some(saved)
            if (saved.server.address, &saved.server.model) == (server.address, &server.model) =>
        {
            saved.tag
        }
        _ => fresh_tag()?,
    };
    let mut section = Table::new();
    section.insert(
        ENDPOINT.to_owned(),
        Value::String(server.address.to_string()),
    );
    section.insert(MODEL.to_owned(), Value::String(server.model.into()));
    if server.pictures {
        let yes = section.clone();
        section.insert(PICTURES.to_owned(), Value::Table(yes));
    }
    section.insert(TAG.to_owned(), Value::String(tag.to_string()));
    table.insert(LOCAL_SERVER.to_owned(), Value::Table(section));
    Ok(())
}

fn fresh_tag() -> Result<NonZeroU64, ConfigError> {
    loop {
        if let Some(tag) = NonZeroU64::new(getrandom::u64()?) {
            return Ok(tag);
        }
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::ThreadId;

    use super::*;

    fn entry(text: &str) -> Option<(String, String, u64, bool)> {
        Config::parse(text, ThreadId(1))
            .expect("parses")
            .local_server()
            .map(|LocalServerEntry { server, tag }| {
                (
                    server.address.to_string(),
                    server.model.as_str().to_owned(),
                    tag.get(),
                    server.pictures,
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
            format!("endpoint = \"localhost:8080\"\n{model}{tag}"),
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

    /// A tag stands for one address and model: only a save of the same two keeps it, whatever the
    /// picture answer, and a server removed and added again gets another.
    #[test]
    fn only_an_unchanged_address_and_model_keep_their_tag() {
        let server = |address, model, pictures| LocalServer {
            address: LoopbackAddress::new(address).expect("an address"),
            model: LocalModelId::new(model).expect("an id"),
            pictures,
        };
        let first = server("127.0.0.1:8080", "a", true);
        let mut table = Table::new();
        let mut save = |saved: Option<LocalServer>| {
            set(&mut table, saved.clone()).expect("saved");
            let read = read(&table);
            assert_eq!(read.as_ref().map(|read| &read.server), saved.as_ref());
            read.map(|read| read.tag)
        };
        let tag = save(Some(first.clone())).expect("a tag");
        assert_eq!(save(Some(server("127.0.0.1:8080", "a", false))), Some(tag));
        let mut seen = vec![tag];
        for next in [
            server("127.0.0.1:8080", "b", true),
            server("127.0.0.1:8081", "b", true),
            first.clone(),
        ] {
            seen.push(save(Some(next)).expect("a tag"));
        }
        assert_eq!(save(None), None);
        seen.push(save(Some(first)).expect("a tag"));
        let tags = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), tags);
    }
}
