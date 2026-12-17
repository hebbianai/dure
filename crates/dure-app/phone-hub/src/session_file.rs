//! A file a phone pastes into a session's terminal, and who saves it. The
//! answer is the path the session's program reads it by, which the phone
//! types into the terminal as a paste, in order with the person's keys. No
//! path or SSH destination comes from the phone.
//!
//! # Two ways in
//!
//! - **`StageSessionFileV2`** (#1779), where the catalog entry carries
//!   `paste_images`: one picture for one of this box's sessions, at the
//!   terminal the phone is attached to. The hub saves it itself, with or
//!   without a screen ([`LocalPastes`]), by the sequence `hmux mobile-gateway`
//!   saves one by on a server (`dure_hub_conversation::paste`): checked as a
//!   prompt's pictures are, saved privately in a new folder of the system's
//!   temporary folder while the disk keeps room, and routed by the session's
//!   Host (`session_route`), so an SSH hop in its terminal gets its own copy.
//!   For a session on a remote box this hub reaches, the box itself saves
//!   and routes it (`RemoteBoxes::paste`), named by the exact fence of the
//!   row the phone pasted from ([`listed_fence`], kept by `RemoteRows`).
//! - **`StageSessionFileV1`**: one file for a session named by its id alone.
//!   An older phone sends it, and so does a newer one wherever the entry does
//!   not carry `paste_images`: an older computer, or one that routes no
//!   file. The screen saves it with its location table and private-file
//!   transfer ([`SessionFileSink`]).
//!
//! # How much a phone pastes
//!
//! A paired phone writes these files with no window open, so each pastes
//! within its own budget on this hub ([`PasteBudget`], at [`PASTE_PACE`]),
//! counted before its picture is read. One past it is refused `rate_limited`.
//!
//! # How long a paste stays
//!
//! One that was not given to the session goes at once. One that was stays in
//! the temporary folder, which the system clears; nothing shows it again.

use super::catalog::HubCatalogEntry;
use super::conversation::{BoxRoute, bounded_identifier};
use super::host::LocalBox;
use super::layout::RemoteHost;
use super::notice::{Pace, SenderBudgets};
use super::roundtrip::{Deliver, deliver_or};
use super::server::ServedHub;
use super::session_route::{ROUTES_FILES, route};
use dure_hub_conversation::paste;
/// For the hosts that route a paste on a remote box themselves.
pub use dure_hub_conversation::paste::route_refusal;
use dure_hub_protocol::prompt_image::{PromptImageHeader, PromptImageType};
use dure_hub_protocol::session_file::{self, SessionFile, SessionFileRefusal, SessionFileResult};
use hmux_client::{SessionFence, SessionLifecycle};
use serde::Serialize;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Clone, Serialize)]
pub struct SessionFileRequest {
    pub session_id: String,
    pub file: SessionFile,
}

pub type SessionFileSink = dyn Deliver<SessionFileRequest, SessionFileResult>;

impl super::roundtrip::RoundTrip for SessionFileResult {
    const PREFIX: &'static str = "session-file";
    const EVENT: &'static str = "hub://session-file";
    fn undeliverable() -> Self {
        Self::refused("The desktop could not receive the file")
    }
    fn timed_out() -> Self {
        Self::refused("The desktop did not return a file path")
    }
}

/// The answer as it crosses the screen link, in the codec the phone reads.
/// The question holds the file.
impl super::screen_link::ScreenKind for SessionFileResult {
    const MAX_REQUEST_BYTES: usize = super::screen_link::wire::MAX_FILE_REQUEST_BYTES;

    fn encode_answer(&self) -> Result<Vec<u8>, dure_hub_protocol::frame::FrameError> {
        dure_hub_protocol::frame::encode(self, session_file::MAX_RESULT_BYTES)
    }

    fn read_answer(reader: &mut impl std::io::Read) -> Option<Self> {
        dure_hub_protocol::frame::read(reader, session_file::MAX_RESULT_BYTES).ok()
    }
}

/// Read the file the phone sends after a `StageSessionFileV1` greeting and
/// stage it through the screen.
pub(super) fn receive(
    stream: &mut impl Read,
    session_id: String,
    sink: Option<&SessionFileSink>,
) -> SessionFileResult {
    match session_file::read_file(stream) {
        Ok(file) => deliver_or(sink, SessionFileRequest { session_id, file }, |_| {
            SessionFileResult::refused("This desktop cannot receive pasted files")
        }),
        Err(error) => SessionFileResult::refused(error.to_string()),
    }
}

/// Whether the catalog offers to save a picture pasted into a local
/// session's terminal here (`StageSessionFileV2`): a session whose manifest
/// still says it runs, on a computer that routes a saved file to where the
/// session's program reads it. Any program: the terminal takes the path.
#[must_use]
pub fn offers_paste_images(lifecycle: &SessionLifecycle) -> bool {
    ROUTES_FILES && *lifecycle == SessionLifecycle::Ready
}

/// The session a `StageSessionFileV2` names, at the terminal the phone is
/// attached to. It crosses to the screen as it came (`RemotePasteRequest`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct PasteTarget {
    pub workspace_id: String,
    pub session_id: String,
    pub expected_terminal_epoch: String,
}

/// How fast one phone may paste on this hub: 6 at once, then one every 10
/// seconds, at most 60 in any hour.
pub const PASTE_PACE: Pace = Pace {
    burst: 6,
    refill: Duration::from_secs(10),
    hourly: 60,
};

/// Each phone's paste budget on one hub, by its device: the notices'
/// per-sender pacing (`notice::SenderBudgets`) at [`PASTE_PACE`]. The host
/// keeps one for the hub, and its links share it, as they share its devices.
pub struct PasteBudget(Mutex<SenderBudgets>);

impl Default for PasteBudget {
    fn default() -> Self {
        Self(Mutex::new(SenderBudgets::new(PASTE_PACE)))
    }
}

impl PasteBudget {
    /// Count one paste from `device` at `now`, or say how long until one is
    /// allowed and count nothing.
    pub(crate) fn take(&self, device: &str, now: Instant) -> Result<(), Duration> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .spend(device, now)
    }
}

/// Who saves this hub's pastes, and each phone's budget for them.
#[derive(Clone)]
pub(crate) struct Pasting {
    pub(crate) pastes: Arc<dyn SessionPastes>,
    pub(crate) budget: Arc<PasteBudget>,
}

/// The side that saves a picture pasted on the phone for one of this box's
/// sessions and gives it to that session.
pub trait SessionPastes: Send + Sync {
    /// Save `bytes`, a picture of type `kind` already checked, and give it to
    /// the session `target` names: the path the session's program reads it
    /// by, or why not. A refusal leaves nothing behind.
    fn paste(&self, target: &PasteTarget, kind: PromptImageType, bytes: &[u8])
    -> SessionFileResult;
}

/// This box's sessions, found by their Host.
pub struct LocalPastes {
    local: Arc<dyn LocalBox>,
}

impl LocalPastes {
    #[must_use]
    pub fn new(local: Arc<dyn LocalBox>) -> Self {
        Self { local }
    }
}

impl SessionPastes for LocalPastes {
    fn paste(
        &self,
        target: &PasteTarget,
        kind: PromptImageType,
        bytes: &[u8],
    ) -> SessionFileResult {
        let catalog = match self.local.catalog() {
            Ok(catalog) => catalog,
            Err(error) => {
                return SessionFileResult::refused(format!(
                    "Could not open the session list ({})",
                    error.code()
                ));
            }
        };
        paste::save_and_route(kind, bytes, |paths| {
            route(
                &catalog,
                &target.workspace_id,
                &target.session_id,
                &target.expected_terminal_epoch,
                paths,
            )
        })
    }
}

/// Read the picture `device` sends after a `StageSessionFileV2` greeting
/// and save it for the session on `box_id`, within the device's budget, in
/// the order `paste::receive` keeps: nothing is read past a header out of its
/// bounds, and the picture is read off before any other refusal.
pub(super) fn receive_picture(
    stream: &mut impl Read,
    hub: &ServedHub<'_>,
    box_id: &str,
    device: &str,
    target: &PasteTarget,
    image: &PromptImageHeader,
) -> SessionFileResult {
    paste::receive(
        stream,
        image,
        || {
            let (pasting, destination) = admit(hub, box_id, target)?;
            pasting
                .budget
                .take(device, Instant::now())
                .map_err(rate_limited)?;
            Ok(destination)
        },
        |destination, kind, bytes| match destination {
            Destination::Here(pastes) => pastes.paste(target, kind, bytes),
            // The box checks and saves it itself (`RemoteBoxes::paste`).
            Destination::Remote(host) => hub.source.remote_paste(&host, target, image, bytes),
        },
    )
    .unwrap_or_else(|refusal| refusal)
}

/// Where an admitted paste is saved.
enum Destination<'a> {
    /// This box's own session, by the hub.
    Here(&'a dyn SessionPastes),
    /// A session on a remote box this hub reaches, by that box.
    Remote(Box<RemoteHost>),
}

/// The exact session `target` names among a remote box's `rows`, at the
/// terminal the phone is attached to: the fence that box's gateway takes.
pub(crate) fn listed_fence(rows: &[HubCatalogEntry], target: &PasteTarget) -> Option<SessionFence> {
    let row = rows.iter().find(|row| {
        row.session_id == target.session_id && row.workspace_id == target.workspace_id
    })?;
    Some(SessionFence {
        workspace_id: row.workspace_id.clone(),
        session_id: row.session_id.clone(),
        runner_principal: row.runner_principal.clone(),
        runner_instance: row.runner_instance.clone(),
        channel_epoch: row.channel_epoch.parse().ok()?,
        host_instance_id: row.host_instance_id.clone(),
        terminal_epoch: target.expected_terminal_epoch.clone(),
    })
}

/// The refusal of a paste past the phone's budget, `wait` before the next.
fn rate_limited(wait: Duration) -> SessionFileResult {
    let seconds = wait.as_secs_f64().ceil().max(1.0) as u64;
    let when = if seconds < 90 {
        format!("{seconds} seconds")
    } else {
        format!("{} minutes", seconds.div_ceil(60))
    };
    SessionFileResult::refused_with(
        SessionFileRefusal::RateLimited,
        format!(
            "This phone has pasted as many pictures as this computer takes for now. Try again in {when}"
        ),
    )
}

/// Who saves the paste and the budget it is counted in, once the request
/// names a session this hub could hold: this box's own, where this computer
/// routes a file to the session's program, or one on a remote box it reaches.
fn admit<'a>(
    hub: &ServedHub<'a>,
    box_id: &str,
    target: &PasteTarget,
) -> Result<(&'a Pasting, Destination<'a>), SessionFileResult> {
    if ![
        &target.workspace_id,
        &target.session_id,
        &target.expected_terminal_epoch,
    ]
    .into_iter()
    .all(|id| bounded_identifier(id))
    {
        return Err(SessionFileResult::refused(
            "The paste does not name a valid session or process",
        ));
    }
    let cannot = || SessionFileResult::refused("This computer cannot receive pasted pictures");
    let pasting = hub.pastes.ok_or_else(cannot)?;
    let destination = match hub.box_route(box_id) {
        BoxRoute::Local if ROUTES_FILES => Destination::Here(pasting.pastes.as_ref()),
        BoxRoute::Local => return Err(cannot()),
        BoxRoute::Remote => {
            Destination::Remote(Box::new(hub.source.remote_host(box_id).ok_or_else(
                || SessionFileResult::refused("This computer serves no such session"),
            )?))
        }
        BoxRoute::Unknown => {
            return Err(SessionFileResult::refused(
                "This computer serves no such session",
            ));
        }
    };
    Ok((pasting, destination))
}

#[cfg(test)]
#[path = "session_file_tests.rs"]
mod tests;
