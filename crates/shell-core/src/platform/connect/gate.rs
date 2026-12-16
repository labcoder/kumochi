//! The scoped gate route on Windows: launches a gate-bound brain and handshakes only with the
//! server process it started.

use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::frame::Pipe;
use kumochi_protocol::message::{AudioSession, Hello};

use super::detached::open_if;
use super::{
    Connection, Failed, LinkError, RETRY_DELAY, check_attempt, handshake_pair, not_spawned,
};
use crate::credential::{self, CredentialError};
use crate::link::DrawingText;
use crate::platform::PipeClient;

pub(super) fn connect_gate(
    brain: &Path,
    session: u32,
    word: &Arc<crate::platform::SpawnWord>,
    audio: AudioSession,
    deadline: Instant,
    quitting: impl Fn() -> bool,
    text_metrics: impl FnMut(Instant) -> DrawingText,
) -> Result<(Connection, Option<crate::platform::ChildOwner>), Failed> {
    check_attempt(Some(deadline)).map_err(not_spawned)?;
    let (owner, pid) = crate::platform::windows::launch_gate(brain, word, deadline)?;
    let result = gate_handshake(
        brain,
        session,
        (&owner, pid),
        audio,
        deadline,
        quitting,
        text_metrics,
    );
    finish_gate_attempt(owner, result)
}

pub(in crate::platform) fn finish_gate_attempt(
    owner: crate::platform::ChildOwner,
    result: Result<Connection, LinkError>,
) -> Result<(Connection, Option<crate::platform::ChildOwner>), Failed> {
    match result {
        Ok(connection) => {
            let legs = [&connection.control, &connection.data].map(Arc::downgrade);
            owner.on_end(move |settled| {
                if !settled.is_clean() {
                    for leg in legs.iter().filter_map(std::sync::Weak::upgrade) {
                        leg.abort();
                    }
                }
            });
            Ok((connection, Some(owner)))
        }
        Err(error) => Err(Failed {
            error,
            child: Some(crate::platform::Unconnected::Settled(owner.settle())),
        }),
    }
}

fn gate_handshake(
    brain: &Path,
    session: u32,
    (owner, pid): (&crate::platform::ChildOwner, u32),
    audio: AudioSession,
    deadline: Instant,
    quitting: impl Fn() -> bool,
    mut text_metrics: impl FnMut(Instant) -> DrawingText,
) -> Result<Connection, LinkError> {
    let ready = || {
        check_attempt(Some(deadline))?;
        if quitting() {
            return Err(LinkError::Quitting);
        }
        if owner.has_ended() {
            return Err(LinkError::NotOurBrain);
        }
        Ok(())
    };
    let leg = |pipe: Pipe| {
        ready()?;
        let name = crate::platform::GateRun::name(pipe.name(session))
            .map_err(|e| LinkError::Io(std::io::Error::other(e)))?;
        let client = open_if(&name, brain, Some(deadline), |client| {
            gate_server(client, pid)
        })?;
        ready()?;
        Ok(client)
    };
    let pause =
        || thread::sleep(RETRY_DELAY.min(deadline.saturating_duration_since(Instant::now())));
    let control = loop {
        match leg(Pipe::Control) {
            Err(LinkError::NoBrain) => pause(),
            result => break result?,
        }
    };
    let capability = loop {
        ready()?;
        match credential::read(session) {
            Err(CredentialError::Store(keyring::Error::NoEntry)) => pause(),
            result => break result?,
        }
    };
    ready()?;
    let connection = handshake_pair(
        control,
        Hello {
            build_id: BUILD_ID.to_owned(),
            capability,
        },
        audio,
        None,
        Some(deadline),
        text_metrics(deadline),
        || leg(Pipe::Data),
    )?;
    ready()?;
    Ok(connection)
}

pub(super) fn gate_server(client: &PipeClient, pid: u32) -> Result<(), LinkError> {
    if client.server_pid().map_err(LinkError::Io)? == pid {
        Ok(())
    } else {
        Err(LinkError::NotOurBrain)
    }
}
