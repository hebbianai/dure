//! One request document over one exec channel: the round trip every gateway
//! request and runtime-broker call makes.
//!
//! Dial, write the request whole, close the write side so the far end sees
//! where it ends, and bound every read of the answer by the exchange's
//! deadline. What each failure means belongs to the caller: a close that fails
//! after the whole request was written is a plain request failure to a gateway
//! request, and an operation of unknown outcome to a journaled broker.

use super::CatalogError;
use super::response::{finish_answer, read_answer};
use crate::dialer::SharedConnection;
use crate::{SshExecConfig, SshExecDialer, SshTransportError, SshTransportHalves};
use hmux_session_protocol::transport::FrameWriter;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How one caller's error names each way an exchange can fail. Reading the
/// answer reports through `From<CatalogError>`.
pub(crate) trait ExchangeError: From<CatalogError> {
    fn ssh(error: SshTransportError) -> Self;
    /// Nothing the far side could act on was sent.
    fn request(detail: String) -> Self;
    /// The far side may have acted on the request without this side learning
    /// how it ended.
    fn unknown_outcome(detail: String) -> Self;
}

impl ExchangeError for CatalogError {
    fn ssh(error: SshTransportError) -> Self {
        Self::Ssh(error)
    }

    fn request(detail: String) -> Self {
        Self::Request(detail)
    }

    /// A gateway request reports this as a failed request; the catalog has no
    /// unknown-outcome kind.
    fn unknown_outcome(detail: String) -> Self {
        Self::Request(detail)
    }
}

/// When an exchange's time limit starts.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Limit {
    /// One deadline for the dial, the request and the answer, shared by every
    /// attempt that holds it.
    Until(Instant),
    /// The timeout starts once the channel is open; the dial keeps the
    /// configuration's own connect timeout.
    OnceOpen(Duration),
}

impl Limit {
    /// One budget, starting now, for the dial, the request and the answer.
    pub(crate) fn total<E: ExchangeError>(timeout: Duration) -> Result<Self, E> {
        deadline_after(timeout).map(Self::Until)
    }
}

fn deadline_after<E: ExchangeError>(timeout: Duration) -> Result<Instant, E> {
    Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| E::request("the timeout overflowed".into()))
}

/// Opens one exec channel and returns it alongside the exact shared SSH
/// connection that owns it and the exchange's deadline.
pub(crate) fn open_with_connection<E: ExchangeError>(
    ssh: SshExecConfig,
    limit: Limit,
) -> Result<(SshTransportHalves, Arc<SharedConnection>, Instant), E> {
    match limit {
        Limit::Until(deadline) => {
            let (transport, connection) =
                SshExecDialer::open_halves_with_connection_before(ssh, deadline).map_err(E::ssh)?;
            Ok((transport, connection, deadline))
        }
        Limit::OnceOpen(timeout) => {
            let connect_deadline = Instant::now()
                .checked_add(ssh.connect_timeout)
                .ok_or_else(|| E::request("the connect timeout overflowed".into()))?;
            let (transport, connection) =
                SshExecDialer::open_halves_with_connection_before(ssh, connect_deadline)
                    .map_err(E::ssh)?;
            Ok((transport, connection, deadline_after(timeout)?))
        }
    }
}

/// Writes `request` whole to an already-open exec channel, closes the write
/// side, and bounds subsequent reads by `deadline`.
pub(crate) fn write_request<E: ExchangeError>(
    transport: &mut SshTransportHalves,
    request: &[u8],
    deadline: Instant,
) -> Result<(), E> {
    transport
        .writer
        .write_frame_before(request, Some(deadline))
        .map_err(|error| E::request(error.to_string()))?;
    transport
        .writer
        .close_write()
        .map_err(|error| E::unknown_outcome(error.to_string()))?;
    transport.reader.set_absolute_deadline(Some(deadline));
    Ok(())
}

/// Dials, writes `request` whole and closes the write side. The returned
/// reader is bounded by the exchange's deadline.
pub(crate) fn send<E: ExchangeError>(
    ssh: SshExecConfig,
    request: &[u8],
    limit: Limit,
) -> Result<SshTransportHalves, E> {
    let (mut transport, _connection, deadline) = open_with_connection::<E>(ssh, limit)?;
    write_request::<E>(&mut transport, request, deadline)?;
    Ok(transport)
}

/// The exchange after its one answer was read.
pub(crate) struct Answered {
    transport: SshTransportHalves,
    maximum: usize,
}

impl Answered {
    /// Requires the command to end cleanly with nothing more to say. A failure
    /// here cannot prove that the answered operation never ran.
    pub(crate) fn finish<E: ExchangeError>(mut self) -> Result<(), E> {
        Ok(finish_answer(&mut self.transport.reader, self.maximum)?)
    }
}

/// Sends `request` and reads its one answer of at most `maximum` bytes; `None`
/// when the command ended cleanly without one.
pub(crate) fn ask<E: ExchangeError>(
    ssh: SshExecConfig,
    request: &[u8],
    limit: Limit,
    maximum: usize,
) -> Result<(Option<Vec<u8>>, Answered), E> {
    let mut transport = send::<E>(ssh, request, limit)?;
    let payload = read_answer(&mut transport.reader, maximum)?;
    Ok((payload, Answered { transport, maximum }))
}
