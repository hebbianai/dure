//! The remote boxes of a hub the backend hosts: the screen reaches them, with
//! the credentials they were added with in the app.
//!
//! The hub's half is [`ScreenBoxes`]. It names a box by its id in the screen's
//! layout and is given rows, or a stream that carries the box's gateway. The
//! screen's half of an Attach is [`answer_attach`]; its rows are
//! [`Answers::remote_rows`](super::screen::Answers::remote_rows).

use super::hub::{HubLink, Unanswered};
use super::screen::read_question;
use super::wire::{self, RemoteAttachAnswer, RemoteAttachRequest, RemoteRows};
use crate::attach::copy_gateway;
use crate::host::{RemoteBoxes, RemoteGateway};
use crate::layout::RemoteHost;
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_hub_protocol::frame;
use hmux_client::transport::{FrameWriter, TransportError, TransportInterrupt};
use std::io::{self, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

const NO_SCREEN: &str = "This computer's hub reaches remote servers only while Dure is open";
const NO_ANSWER: &str = "Dure did not answer for this server in time";

fn unanswered(why: Unanswered) -> String {
    match why {
        Unanswered::NotAsked => NO_SCREEN,
        Unanswered::Lost => NO_ANSWER,
    }
    .to_string()
}

/// The remote boxes the attached screen reaches. Without one, none.
pub struct ScreenBoxes {
    link: Arc<HubLink>,
}

impl ScreenBoxes {
    #[must_use]
    pub fn new(link: Arc<HubLink>) -> Self {
        Self { link }
    }
}

impl RemoteBoxes for ScreenBoxes {
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<Vec<HubCatalogEntry>, String> {
        match self.link.remote_rows(&host.id, Instant::now() + within) {
            Ok(RemoteRows::Rows(rows)) => Ok(rows),
            Ok(RemoteRows::Detail(detail)) => Err(detail),
            Err(why) => Err(unanswered(why)),
        }
    }

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<RemoteGateway, String> {
        let (answer, stream) = self
            .link
            .ask(
                wire::REMOTE_ATTACH,
                Instant::now() + ROUND_TRIP_DEADLINE,
                |within_ms| {
                    let request = RemoteAttachRequest {
                        host_id: host.id.clone(),
                        writable,
                        within_ms,
                    };
                    frame::encode(&request, wire::MAX_REQUEST_BYTES)
                },
                wire::MAX_REQUEST_BYTES,
            )
            .map_err(unanswered)?;
        match answer {
            RemoteAttachAnswer::Refused { detail } => Err(detail),
            RemoteAttachAnswer::Opened => stream
                .stay_open()
                .and_then(|(socket, open)| RemoteGateway::over(socket, open))
                .map_err(|error| error.to_string()),
        }
    }
}

/// Answer one remote Attach: `open` the gateway of the box in the time the hub
/// gives, then copy its frames until either side ends.
pub fn answer_attach(
    stream: UnixStream,
    open: impl FnOnce(&str, bool, Duration) -> Result<RemoteGateway, String>,
) {
    let Some((request, mut stream)) = read_question::<RemoteAttachRequest>(stream) else {
        return;
    };
    let within = Duration::from_millis(request.within_ms);
    let (answer, gateway) = match open(&request.host_id, request.writable, within) {
        Ok(gateway) => (RemoteAttachAnswer::Opened, Some(gateway)),
        Err(detail) => (RemoteAttachAnswer::Refused { detail }, None),
    };
    let told = frame::encode(&answer, wire::MAX_REQUEST_BYTES)
        .is_ok_and(|framed| stream.write_all(&framed).is_ok());
    let (true, Some(gateway)) = (told, gateway) else {
        return;
    };
    let Ok(writer) = stream.into_unbounded() else {
        return;
    };
    let (Ok(reader), Ok(end)) = (writer.try_clone(), writer.try_clone()) else {
        return;
    };
    let end = || {
        let _ = end.shutdown(Shutdown::Both);
    };
    // The hub observes the widths: it knows which phone this is.
    copy_gateway(reader, writer, end, gateway, None);
}

impl RemoteGateway {
    /// A gateway whose frames `socket` carries. `held` is dropped with it.
    pub(crate) fn over(socket: UnixStream, held: impl Send + Sync + 'static) -> io::Result<Self> {
        Ok(Self {
            reader: Box::new(socket.try_clone()?),
            writer: Box::new(SocketWriter(socket.try_clone()?)),
            interrupt: Arc::new(SocketEnd {
                socket,
                _held: held,
            }),
        })
    }
}

struct SocketWriter(UnixStream);

impl FrameWriter for SocketWriter {
    fn write_frame(&mut self, encoded: &[u8]) -> Result<(), TransportError> {
        self.0.write_all(encoded).map_err(|source| {
            // Part of the frame may be out, so nothing may follow it.
            let _ = self.0.shutdown(Shutdown::Both);
            TransportError::Io {
                operation: "write an Hmux frame over the screen link",
                source,
            }
        })
    }

    /// The other side reads to the end and closes: a socket has a write half of
    /// its own.
    fn close_write(&mut self) -> Result<(), TransportError> {
        self.0
            .shutdown(Shutdown::Write)
            .map_err(|source| TransportError::Io {
                operation: "end the input over the screen link",
                source,
            })
    }
}

struct SocketEnd<T> {
    socket: UnixStream,
    _held: T,
}

impl<T: Send + Sync> TransportInterrupt for SocketEnd<T> {
    fn interrupt(&self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}
