//! The model server on this computer: what the user saves of it, and where its check stands.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};

use super::{LocalModelId, ModelName, UserError};
use crate::local_tier::{LocalTier, Memory};

/// Text that isn't a loopback address and port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a local server's address is 127.0.0.1:<port> or [::1]:<port>")]
pub struct LoopbackError;

/// A nonzero port on `127.0.0.1` or `::1`. The type holds nothing else, so no host name, LAN
/// address or URL can become one, on decode either.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LoopbackAddress {
    v6: bool,
    port: NonZeroU16,
}

impl LoopbackAddress {
    /// Ollama's default address. Downloads never take a user-supplied destination.
    pub const OLLAMA: Self = Self {
        v6: false,
        port: NonZeroU16::new(11434).expect("nonzero port"),
    };

    /// The address `text` names: `127.0.0.1:<port>` or `[::1]:<port>`, the port in plain decimal
    /// from 1 to 65535.
    ///
    /// # Errors
    /// [`LoopbackError`] for any other text.
    pub fn new(text: &str) -> Result<Self, LoopbackError> {
        let (v6, port) = if let Some(port) = text.strip_prefix("127.0.0.1:") {
            (false, port)
        } else {
            (true, text.strip_prefix("[::1]:").ok_or(LoopbackError)?)
        };
        if port.starts_with('0') || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(LoopbackError);
        }
        let port = port.parse().map_err(|_| LoopbackError)?;
        Ok(Self { v6, port })
    }

    /// The socket address to connect to.
    #[must_use]
    pub fn socket(self) -> SocketAddr {
        let ip = if self.v6 {
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        };
        SocketAddr::new(ip, self.port.get())
    }
}

/// No port: it's what the user typed, and every message that carries an address prints this.
impl fmt::Debug for LoopbackAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoopbackAddress")
    }
}

impl fmt::Display for LoopbackAddress {
    /// `127.0.0.1:<port>` or `[::1]:<port>`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.socket().fmt(f)
    }
}

impl TryFrom<String> for LoopbackAddress {
    type Error = LoopbackError;

    fn try_from(text: String) -> Result<Self, LoopbackError> {
        Self::new(&text)
    }
}

impl From<LoopbackAddress> for String {
    fn from(address: LoopbackAddress) -> Self {
        address.to_string()
    }
}

/// The server the user saved, as they answered it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalServer {
    /// Where it listens.
    pub address: LoopbackAddress,
    /// The model to ask it for.
    pub model: LocalModelId,
    /// The user's separate yes to sending this model pictures of the screen.
    pub pictures: bool,
}

/// Where the saved server stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalServerState {
    /// A check hasn't answered yet.
    Checking,
    /// It listed the model, so it can answer.
    Ready {
        /// The server confirmed image input for this model, independently of the user's yes.
        pictures: bool,
    },
    /// It can't answer, and why.
    Unavailable(UserError),
}

/// The saved server and where it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalServerView {
    /// What the user saved.
    pub server: LocalServer,
    /// Where it stands.
    pub state: LocalServerState,
}

/// What a server on this computer lists, for the user to pick a model from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelList {
    /// In the server's order, or, when some are left out, the saved one first, then the suggested ones
    /// from the strongest down.
    pub rows: Vec<LocalModelRow>,
    /// The server lists models that `rows` leaves out.
    pub more: bool,
    /// This computer's memory, for [`crate::local_tier::fitting`].
    pub memory: Memory,
}

/// One model a server lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelRow {
    /// The server's exact id, to save.
    pub model: LocalModelId,
    /// What to show for it: never a folder's name.
    pub name: ModelName,
    /// The list says it reads text alone.
    pub text_only: bool,
    /// It runs on Ollama's servers, not on this computer, so it can't be picked.
    pub remote: bool,
    /// The suggested model it is, by its name.
    pub tier: Option<LocalTier>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{ControlToShell, ErrorKey, SettingsOp};

    #[test]
    fn only_the_two_loopback_literals_and_a_nonzero_port_are_addresses() {
        for text in [
            "127.0.0.1:1",
            "127.0.0.1:8080",
            "127.0.0.1:65535",
            "[::1]:1",
            "[::1]:11434",
            "[::1]:65535",
        ] {
            assert_eq!(
                LoopbackAddress::new(text)
                    .map(|address| address.to_string())
                    .as_deref(),
                Ok(text)
            );
        }
        for text in [
            "",
            "127.0.0.1",
            "127.0.0.1:",
            "127.0.0.1:0",
            "127.0.0.1:65536",
            "127.0.0.1:99999",
            "127.0.0.1:08080",
            "127.0.0.1:+80",
            "127.0.0.1:80 ",
            " 127.0.0.1:80",
            "127.0.0.1:80\r\nX: y",
            "127.0.0.1:8080/v1",
            "127.0.0.1:8080?a=b",
            "http://127.0.0.1:8080",
            "user@127.0.0.1:8080",
            "localhost:8080",
            "127.1:8080",
            "0177.0.0.1:8080",
            "0x7f.0.0.1:8080",
            "127.0.0.2:8080",
            "0.0.0.0:8080",
            "192.168.1.2:8080",
            "[::]:8080",
            "[::1]",
            "::1:8080",
            "[0:0:0:0:0:0:0:1]:8080",
            "[::ffff:127.0.0.1]:8080",
            "[::1%1]:8080",
            "[::1]:0",
        ] {
            assert_eq!(LoopbackAddress::new(text), Err(LoopbackError), "{text:?}");
            let bytes = postcard::to_allocvec(&text).expect("encodes");
            assert!(postcard::from_bytes::<LoopbackAddress>(&bytes).is_err());
        }
    }

    /// The picker shows a model's id, but only the file's name of one that is a path, so no folder shows;
    /// an Ollama name keeps its registry and namespace.
    #[test]
    fn a_model_shows_as_its_id_or_its_files_name() {
        let long = "é".repeat(200);
        for (model, shown) in [
            ("local-model", "local-model"),
            ("openbmb/minicpm5-2b:q4_K_M", "openbmb/minicpm5-2b:q4_K_M"),
            (r"C:\Users\Zoë\models\Qwen3.5-4B.gguf", "Qwen3.5-4B.gguf"),
            ("D:/models/Qwen3.5-4B.gguf", "Qwen3.5-4B.gguf"),
            ("/home/zoe/models/a b.gguf", "a b.gguf"),
            ("~/models/a.gguf", "a.gguf"),
            ("/models/dir/", "dir"),
            ("./models/zoe/m.gguf", "m.gguf"),
            ("../zoe/m", "m"),
            (r".\zoe\m.gguf", "m.gguf"),
            (r"C:zoe\m.gguf", "m.gguf"),
            ("C:zoe/m", "m"),
            (r"zoe\m", "m"),
            ("models/zoe/m.GGUF", "m.GGUF"),
            ("hf.co/zoe/m-GGUF:Q4_K_M", "hf.co/zoe/m-GGUF:Q4_K_M"),
            ("zoe/m", "zoe/m"),
            ("q:4b", "q:4b"),
            ("///", "///"),
            (" spaced ", "spaced"),
            (&long, &long[..160]),
        ] {
            assert_eq!(
                LocalModelId::new(model).expect("an id").shown().as_str(),
                shown,
                "{model:?}"
            );
        }
    }

    #[test]
    fn the_local_server_messages_are_appended_and_print_no_model() {
        let server = LocalServer {
            address: LoopbackAddress::new("[::1]:9").expect("an address"),
            model: LocalModelId::new("/Zebra-7731").expect("an id"),
            pictures: true,
        };
        let saved = [&[7][..], b"[::1]:9", &[11], b"/Zebra-7731", &[1]].concat();
        let set = SettingsOp::SetLocalServer(Some(server.clone()));
        assert_eq!(
            postcard::to_allocvec(&set).expect("encodes"),
            [&[24, 1][..], &saved].concat()
        );
        for (op, bytes) in [
            (SettingsOp::SetLocalServer(None), &[24, 0][..]),
            (SettingsOp::CheckLocalServer, &[25]),
        ] {
            assert_eq!(postcard::to_allocvec(&op).expect("encodes"), bytes);
        }
        for (state, tail) in [
            (LocalServerState::Checking, &[0][..]),
            (LocalServerState::Ready { pictures: false }, &[1, 0]),
            (
                LocalServerState::Unavailable(ErrorKey::LocalNotAnswering.into()),
                &[2, 68, 0, 0],
            ),
        ] {
            let view = ControlToShell::LocalServer(Some(LocalServerView {
                server: server.clone(),
                state,
            }));
            assert_eq!(
                postcard::to_allocvec(&view).expect("encodes"),
                [&[50, 1][..], &saved, tail].concat()
            );
            assert!(!format!("{view:?}").contains("Zebra"), "{view:?}");
        }
        assert!(!format!("{set:?}").contains("Zebra"), "{set:?}");
    }

    #[test]
    fn the_model_list_is_appended_and_prints_no_model() {
        let address = LoopbackAddress::new("[::1]:9").expect("an address");
        assert_eq!(format!("{address:?}"), "LoopbackAddress");
        assert_eq!(
            postcard::to_allocvec(&SettingsOp::ListLocalModels(address)).expect("encodes"),
            [&[26, 7][..], b"[::1]:9"].concat()
        );
        let row = LocalModelRow {
            model: LocalModelId::new("/Zebra-7731").expect("an id"),
            name: ModelName::new("Zebra-7731").expect("a name"),
            text_only: false,
            remote: true,
            tier: Some(LocalTier::Strong),
        };
        let list = LocalModelList {
            rows: vec![row],
            more: true,
            memory: Memory::Graphics(5),
        };
        for (result, tail) in [
            (
                Ok(list),
                [
                    &[0, 1, 11][..],
                    b"/Zebra-7731",
                    &[10],
                    b"Zebra-7731",
                    &[0, 1, 1, 2, 1, 0, 5],
                ]
                .concat(),
            ),
            (Err(ErrorKey::LocalNotAnswering.into()), vec![1, 68, 0, 0]),
        ] {
            let message = ControlToShell::LocalModels { address, result };
            assert_eq!(
                postcard::to_allocvec(&message).expect("encodes"),
                [&[52, 7][..], b"[::1]:9", &tail].concat()
            );
            assert!(!format!("{message:?}").contains("Zebra"), "{message:?}");
        }
    }
}
