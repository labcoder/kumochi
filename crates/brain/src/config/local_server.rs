//! `[local_server]`: the model server on this computer the user saved
//! (docs/development/settings.md, "Config keys").

use kumochi_protocol::message::{LocalModelId, LocalServer, LoopbackAddress};
use toml::{Table, Value};

use super::{Config, invalid};

const LOCAL_SERVER: &str = "local_server";
const ENDPOINT: &str = "endpoint";
const MODEL: &str = "model";
const PICTURES: &str = "pictures";

impl Config {
    /// The server `[local_server]` names; none when its endpoint or model is missing or bad.
    pub(crate) fn local_server(&self) -> Option<LocalServer> {
        let section = self.table.as_ref().ok()?.get(LOCAL_SERVER)?;
        read(section).or_else(|| invalid(LOCAL_SERVER))
    }
}

fn read(section: &Value) -> Option<LocalServer> {
    // The yes names the endpoint and model it was given for, so it counts only while both match.
    let pictures = section.get(PICTURES).is_some_and(|yes| {
        [ENDPOINT, MODEL]
            .iter()
            .all(|part| yes.get(part) == section.get(part))
    });
    Some(LocalServer {
        address: LoopbackAddress::new(section.get(ENDPOINT)?.as_str()?).ok()?,
        model: LocalModelId::new(section.get(MODEL)?.as_str()?).ok()?,
        pictures,
    })
}

/// Saves `server` in `table`, or removes it.
pub(super) fn set(table: &mut Table, server: Option<LocalServer>) {
    let Some(server) = server else {
        table.remove(LOCAL_SERVER);
        return;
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
    table.insert(LOCAL_SERVER.to_owned(), Value::Table(section));
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::ThreadId;

    use super::*;

    fn entry(text: &str) -> Option<(String, String, bool)> {
        Config::parse(text, ThreadId(1))
            .expect("parses")
            .local_server()
            .map(|saved| {
                (
                    saved.address.to_string(),
                    saved.model.as_str().to_owned(),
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
                     {line}\n"
                )),
                Some((
                    "127.0.0.1:8080".to_owned(),
                    "local-model".to_owned(),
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
        for fields in [
            String::new(),
            endpoint.to_owned(),
            model.to_owned(),
            format!("endpoint = 8080\n{model}"),
            format!("endpoint = \"localhost:8080\"\n{model}"),
            format!("{endpoint}model = \"\"\n"),
            format!("{endpoint}model = 1\n"),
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

    /// Every save replaces the whole table, so no earlier address, model or yes is left in it.
    #[test]
    fn a_saved_server_reads_back_and_a_removed_one_is_gone() {
        let server = |address, model, pictures| LocalServer {
            address: LoopbackAddress::new(address).expect("an address"),
            model: LocalModelId::new(model).expect("an id"),
            pictures,
        };
        let mut table = Table::new();
        for saved in [
            Some(server("127.0.0.1:8080", "a", true)),
            Some(server("127.0.0.1:8080", "a", false)),
            Some(server("[::1]:8081", "b", true)),
            None,
        ] {
            set(&mut table, saved.clone());
            assert_eq!(table.get(LOCAL_SERVER).and_then(read), saved);
        }
        assert!(table.is_empty());
    }
}
