//! The remote boxes of a hub the backend hosts: the screen reaches them, with
//! the credentials they were added with in the app, for their rows, an Attach
//! and a pasted picture.
//!
//! The hub's half is [`ScreenBoxes`]. It names a box by its id in the screen's
//! layout and is given rows, or a stream that carries the box's gateway. The
//! screen's half of an Attach is [`answer_attach`]; its rows are
//! [`Answers::remote_rows`](super::screen::Answers::remote_rows).

use super::hub::{HubLink, Unanswered};
use super::link_stream::LinkStream;
use super::screen::read_question;
use super::wire::{self, RemoteAttachAnswer, RemoteAttachRequest, RemotePasteRequest};
use crate::attach::{copy_gateway, other_host_not_opened};
use crate::host::{GatewayError, ListedBox, RemoteBoxes, RemoteGateway};
use crate::layout::RemoteHost;
use crate::own_boxes::{KnownBoxes, OwnBoxes, OwnReach, PersonsSsh};
use crate::permission::{Asks, PhonePermission};
use crate::remote_rows::RemoteRows;
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use crate::session_file::PasteTarget;
use dure_hub_protocol::attach::Failure;
use dure_hub_protocol::frame;
use dure_hub_protocol::prompt_image::{self, MAX_PROMPT_IMAGE_BYTES, PromptImageHeader};
use dure_hub_protocol::session_file::{self, SessionFileResult};
use hmux_client::transport::{FrameWriter, TransportError, TransportInterrupt};
use std::io::{self, Write as _};
use std::net::Shutdown;
use std::sync::Arc;
use std::time::{Duration, Instant};

const NO_SCREEN: &str = "This computer's hub reaches remote servers only while Dure is open";
/// The longest picture frame a paste carries to the screen.
const MAX_PICTURE_FRAME: usize = MAX_PROMPT_IMAGE_BYTES as usize;
const NO_ANSWER: &str = "Dure did not answer for this server";

fn unanswered(why: Unanswered) -> String {
    match why {
        Unanswered::NotAsked | Unanswered::Unsupported | Unanswered::MissingCapability => NO_SCREEN,
        Unanswered::Lost => NO_ANSWER,
    }
    .to_string()
}

/// The remote boxes the attached screen reaches. Without one, none.
pub struct ScreenBoxes {
    link: Arc<HubLink>,
    /// This computer as the phone names it, for what the person does on it.
    computer: String,
}

impl ScreenBoxes {
    #[must_use]
    pub fn new(link: Arc<HubLink>) -> Self {
        Self {
            link,
            computer: "this computer".to_string(),
        }
    }

    /// The same, for the computer the phone knows as `computer`.
    #[must_use]
    pub fn on(mut self, computer: impl Into<String>) -> Self {
        self.computer = computer.into();
        self
    }

    /// Have the screen open `host`'s gateway.
    fn open(
        &self,
        host: &RemoteHost,
        writable: bool,
        permission: &PhonePermission,
    ) -> Result<RemoteGateway, GatewayError> {
        let (answer, stream) = self
            .link
            .ask(
                wire::REMOTE_ATTACH,
                Instant::now() + ROUND_TRIP_DEADLINE,
                Asks::Writes(permission),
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
            RemoteAttachAnswer::Refused { detail, code } => Err(GatewayError {
                detail,
                failure: code,
            }),
            RemoteAttachAnswer::Opened => stream
                .stay_open()
                .and_then(|(socket, open)| RemoteGateway::over(socket, open))
                .map_err(|error| error.to_string().into()),
        }
    }
}

impl RemoteBoxes for ScreenBoxes {
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<ListedBox, String> {
        self.link
            .remote_rows(&host.id, Instant::now() + within)
            .unwrap_or_else(|why| Err(unanswered(why)))
    }

    /// A screen whose Dure predates pastes on a server takes none, and its
    /// rows then offer none.
    fn takes_pastes(&self) -> bool {
        self.link.serves(wire::REMOTE_PASTE)
    }

    /// Asked of the screen, which re-checks that the box is one of its own
    /// Hosts and the session one of its rows, and reaches the box with the
    /// credentials it was added with.
    fn paste(
        &self,
        host: &RemoteHost,
        target: &PasteTarget,
        image: &PromptImageHeader,
        picture: &[u8],
        until: Instant,
        permission: &PhonePermission,
    ) -> SessionFileResult {
        let asked = self.link.ask::<SessionFileResult>(
            wire::REMOTE_PASTE,
            until,
            Asks::Writes(permission),
            |within_ms| {
                let mut framed = frame::encode(
                    &RemotePasteRequest {
                        host_id: host.id.clone(),
                        target: target.clone(),
                        image: image.clone(),
                        within_ms,
                    },
                    wire::MAX_REQUEST_BYTES,
                )?;
                framed.extend(frame::encode_bytes(picture, MAX_PICTURE_FRAME)?);
                Ok(framed)
            },
            session_file::MAX_RESULT_BYTES,
        );
        match asked {
            Ok((answer, _)) => answer,
            // No screen, one whose Dure predates pastes on a server, or one
            // that could not be asked in time.
            Err(Unanswered::NotAsked) if !self.link.attached() => {
                SessionFileResult::refused(format!(
                    "Open Dure on {} to paste into this server's terminal, then paste again",
                    self.computer
                ))
            }
            Err(Unanswered::Unsupported | Unanswered::MissingCapability) => {
                SessionFileResult::refused(format!(
                    "Update Dure on {} to paste into this server's terminal, then paste again",
                    self.computer
                ))
            }
            Err(Unanswered::NotAsked) => SessionFileResult::refused(NO_ANSWER),
            Err(Unanswered::Lost) => SessionFileResult::refused(NO_ANSWER),
        }
    }

    fn gateway(
        &self,
        host: &RemoteHost,
        writable: bool,
        permission: &PhonePermission,
    ) -> Result<RemoteGateway, GatewayError> {
        self.open(host, writable, permission).inspect_err(|why| {
            other_host_not_opened(permission, why.failure.map(Failure::code), &why.detail);
        })
    }
}

/// The remote boxes of a hub the backend hosts. The screen is asked for them while
/// one is attached, and the hub reaches them itself while none is (#1246). What the
/// hub opened before a screen came goes on until it ends.
pub struct HubBoxes {
    screen: ScreenBoxes,
    known: Arc<dyn KnownBoxes>,
    /// The hub's own way to them, with what each last answered.
    own: Arc<RemoteRows>,
    reach: Arc<OwnReach>,
}

const STOPPING: &str = "The computer's phone connection is stopping";

impl HubBoxes {
    /// The hub goes by what `known` says of a box at the moment it is asked, and
    /// by the person's own SSH files.
    #[must_use]
    pub fn new(
        screen: ScreenBoxes,
        known: Arc<dyn KnownBoxes>,
        ssh: PersonsSsh,
        reach: Arc<OwnReach>,
    ) -> Self {
        let own = OwnBoxes::new(Arc::clone(&known), ssh, Arc::clone(&reach));
        Self::reaching(screen, known, Arc::new(own), reach)
    }

    pub(crate) fn reaching(
        screen: ScreenBoxes,
        known: Arc<dyn KnownBoxes>,
        own: Arc<dyn RemoteBoxes>,
        reach: Arc<OwnReach>,
    ) -> Self {
        Self {
            screen,
            known,
            own: Arc::new(RemoteRows::new(own)),
            reach,
        }
    }

    /// `host` with the way to it, so that a box that moved is a new one.
    fn told(&self, host: &RemoteHost) -> RemoteHost {
        RemoteHost {
            ssh: self.known.access(&host.id).and_then(|box_| box_.as_ssh()),
            ..host.clone()
        }
    }
}

impl RemoteBoxes for HubBoxes {
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<ListedBox, String> {
        if self.screen.link.attached() {
            self.own.forget();
            return self.screen.catalog(host, within);
        }
        let (own, host) = (Arc::clone(&self.own), self.told(host));
        self.reach
            .wait_for(move || own.catalog(&host, within))
            .unwrap_or_else(|| Err(STOPPING.to_string()))
    }

    /// Only the screen takes them.
    fn takes_pastes(&self) -> bool {
        self.screen.takes_pastes()
    }

    fn paste(
        &self,
        host: &RemoteHost,
        target: &PasteTarget,
        image: &PromptImageHeader,
        picture: &[u8],
        until: Instant,
        permission: &PhonePermission,
    ) -> SessionFileResult {
        self.screen
            .paste(host, target, image, picture, until, permission)
    }

    fn gateway(
        &self,
        host: &RemoteHost,
        writable: bool,
        asked: &PhonePermission,
    ) -> Result<RemoteGateway, GatewayError> {
        if self.screen.link.attached() {
            return self.screen.gateway(host, writable, asked);
        }
        let (own, host, asked) = (Arc::clone(&self.own), self.told(host), asked.clone());
        self.reach
            .wait_for(move || own.gateway(&host, writable, &asked))
            .unwrap_or_else(|| Err(STOPPING.to_string().into()))
            .and_then(|gateway| {
                let opened = self.reach.opened(gateway);
                opened.ok_or_else(|| STOPPING.to_string().into())
            })
    }
}

/// Answer one remote paste: read the question and the picture after it, check
/// the picture again, and `paste` it on the box within the time the hub
/// gives. `paste` is given the host's id and the session as the hub sent
/// them, to re-check against the screen's own Hosts and rows.
pub fn answer_paste(
    stream: LinkStream,
    paste: impl FnOnce(
        &str,
        &PasteTarget,
        &PromptImageHeader,
        &[u8],
        Duration,
        &PhonePermission,
    ) -> SessionFileResult,
) {
    let Some((request, mut stream)) = read_question::<RemotePasteRequest>(stream) else {
        return;
    };
    let permission = stream.permission();
    let headers = std::slice::from_ref(&request.image);
    let read = prompt_image::check_headers(headers)
        .and_then(|kinds| prompt_image::read_image(&mut stream, &request.image, kinds[0]));
    let answer = match read {
        Ok(picture) => paste(
            &request.host_id,
            &request.target,
            &request.image,
            &picture,
            Duration::from_millis(request.within_ms),
            &permission,
        ),
        Err(error) => SessionFileResult::refused(error.to_string()),
    };
    if let Ok(framed) = frame::encode(&answer, session_file::MAX_RESULT_BYTES) {
        let _ = stream.write_all(&framed);
    }
}

/// Answer one remote Attach: `open` the gateway of the box in the time the hub
/// gives, then copy its frames until either side ends.
pub fn answer_attach(
    stream: LinkStream,
    open: impl FnOnce(&str, bool, Duration, &PhonePermission) -> Result<RemoteGateway, GatewayError>,
) {
    let Some((request, mut stream)) = read_question::<RemoteAttachRequest>(stream) else {
        return;
    };
    let within = Duration::from_millis(request.within_ms);
    let permission = stream.permission();
    let (answer, gateway) = match open(&request.host_id, request.writable, within, &permission) {
        Ok(gateway) => (RemoteAttachAnswer::Opened, Some(gateway)),
        Err(error) => (
            RemoteAttachAnswer::Refused {
                detail: String::new(),
                code: error.failure,
            },
            None,
        ),
    };
    let told = frame::encode(&answer, wire::MAX_REQUEST_BYTES)
        .is_ok_and(|framed| permission.holds() && stream.write_all(&framed).is_ok());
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
    pub(crate) fn over(socket: LinkStream, held: impl Send + Sync + 'static) -> io::Result<Self> {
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

struct SocketWriter(LinkStream);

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
    /// its own. A pipe has none, so on Windows this ends what comes back too:
    /// nobody is left to read it.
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
    socket: LinkStream,
    _held: T,
}

impl<T: Send + Sync> TransportInterrupt for SocketEnd<T> {
    fn interrupt(&self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}
