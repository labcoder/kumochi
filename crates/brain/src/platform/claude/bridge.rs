use std::io;

use kumochi_protocol::constants::{BRIDGE_PIPE, OBJECT_PREFIX};

use super::Membership;
use crate::platform::{self, Instance};

pub(crate) use crate::platform::PipeServer as Server;

pub(crate) fn name(launch: &str) -> io::Result<String> {
    let session = platform::session_id()?;
    Ok(format!(
        r"\\.\pipe\{OBJECT_PREFIX}-{session}-{BRIDGE_PIPE}-{launch}"
    ))
}

pub(crate) fn bind(name: &str) -> io::Result<Server> {
    platform::create_owner_only(name, Instance::Only)
}

pub(crate) async fn accept<'a>(
    server: &'a mut Server,
    _: &Membership,
) -> io::Result<&'a mut Server> {
    server.connect().await?;
    Ok(server)
}

pub(crate) fn disconnect(server: &mut Server) {
    // The runtime can hold the handle for a pending read even after drop.
    server.disconnect().unwrap_or_default();
}
