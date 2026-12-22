//! The only destination a local connection may reach: a port on this machine's loopback
//! address, and none while the switch is off.

use std::fmt;

use kumochi_protocol::constants::LOCAL_CHAT;
use kumochi_protocol::message::LoopbackAddress;
use tokio::net::TcpStream;

use super::Failure;

/// A saved address a local connection may open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopbackEndpoint(LoopbackAddress);

impl fmt::Display for LoopbackEndpoint {
    /// `127.0.0.1:<port>` or `[::1]:<port>`, as settings write it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl LoopbackEndpoint {
    /// The endpoint at the address the user's settings name.
    ///
    /// # Errors
    /// [`Failure::Dormant`] while [`LOCAL_CHAT`] is off.
    pub fn configured(address: LoopbackAddress) -> Result<Self, Failure> {
        if LOCAL_CHAT {
            Ok(Self(address))
        } else {
            Err(Failure::Dormant)
        }
    }

    /// The endpoint at `address`, bypassing the switch.
    #[cfg(test)]
    #[expect(clippy::unnecessary_wraps, reason = "it stands in for `configured`")]
    pub(crate) fn switched_on(address: LoopbackAddress) -> Result<Self, Failure> {
        Ok(Self(address))
    }

    /// The endpoint `text` names, bypassing the switch.
    #[cfg(test)]
    pub(crate) fn for_tests(text: &str) -> Self {
        Self(LoopbackAddress::new(text).expect("a loopback address"))
    }

    /// The request's `Host`: `127.0.0.1:<port>` or `[::1]:<port>`.
    pub(super) fn authority(self) -> String {
        self.0.to_string()
    }

    /// A TCP connection to exactly this address, with no name lookup or proxy, checked to be
    /// connected there before any byte is written.
    pub(super) async fn connect(self) -> Result<TcpStream, Failure> {
        let stream = TcpStream::connect(self.0.socket())
            .await
            .map_err(|_| Failure::Unreachable)?;
        self.checked(stream)
    }

    /// `stream`, once its peer is this endpoint; otherwise it's closed unwritten.
    fn checked(self, stream: TcpStream) -> Result<TcpStream, Failure> {
        if stream.peer_addr().ok() != Some(self.0.socket()) {
            return Err(Failure::Transport);
        }
        Ok(stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_refuses_every_address_while_switched_off() {
        for text in ["127.0.0.1:8080", "[::1]:8080"] {
            let address = LoopbackAddress::new(text).expect("an address");
            assert_eq!(LoopbackEndpoint::configured(address), Err(Failure::Dormant));
        }
    }

    #[tokio::test]
    async fn a_socket_connected_elsewhere_is_closed_before_anything_is_written() {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        let here = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
        let other = port.checked_add(1).unwrap_or(1);
        let elsewhere = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{other}"));
        let stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        assert!(here.checked(stream).is_ok());
        let stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        assert_eq!(elsewhere.checked(stream).err(), Some(Failure::Transport));
        let (_, _) = listener.accept().await.expect("first");
        let (mut refused, _) = listener.accept().await.expect("second");
        let mut byte = [0];
        assert_eq!(refused.read(&mut byte).await.expect("read"), 0);
    }
}
