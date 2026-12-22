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
//!   Every phone up to 0.1.12 sends it, and a newer one wherever the entry
//!   does not carry `paste_images`. The hub takes it as it takes V2's picture
//!   ([`receive_file`], `paste::receive_file`): the session is the row of
//!   this hub's catalog with that id, the table the phone pasted from (this
//!   box's own where a server lists it too), at that row's current terminal,
//!   since V1 cannot name the attached one. Its answer carries no refusal
//!   code (`SessionFileResult::for_v1`). Where this computer routes no file
//!   (Windows), a picture for one of its own sessions is saved unrouted, at a
//!   path a session here reads as it is.
//!
//! # How much a phone pastes
//!
//! A paired phone writes these files with no window open, so each pastes
//! within its own budget on this hub ([`PasteBudget`], at [`PASTE_PACE`]).
//! A picture is counted before it is read; an older phone's file, which
//! comes whole in its frame, before this hub's catalog is read for its
//! session. One past it is refused, `rate_limited` where the phone reads the
//! code.
//!
//! # How long a paste takes
//!
//! The answer is due [`ROUND_TRIP_DEADLINE`] after the picture is read, as
//! the phone waits for it; a server's paste is given what is left of that.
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
use super::permission::PhonePermission;
use super::roundtrip::ROUND_TRIP_DEADLINE;
use super::server::ServedHub;
use super::session_route::{ROUTES_FILES, route};
use dure_hub_conversation::paste;
/// For the hosts that route a paste on a remote box themselves.
pub use dure_hub_conversation::paste::route_refusal;
use dure_hub_protocol::prompt_image::{PromptImageHeader, PromptImageType};
use dure_hub_protocol::session_file::{SessionFileRefusal, SessionFileResult};
use hmux_client::{SessionFence, SessionLifecycle};
use serde::Serialize;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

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

    /// Give back what `device` was counted at `at`: none of it was kept.
    pub(crate) fn refund(&self, device: &str, at: Instant) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .refund(device, at);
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
    /// by, or why not. A refusal leaves nothing behind. `asked` is asked right before
    /// each of the two.
    fn paste(
        &self,
        target: &PasteTarget,
        kind: PromptImageType,
        bytes: &[u8],
        asked: &PhonePermission,
    ) -> SessionFileResult;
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
        asked: &PhonePermission,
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
        if let Err(gone) = still_pastes(asked) {
            return route_refusal(&gone);
        }
        paste::save_and_route(kind, bytes, |paths| {
            route(
                &catalog,
                &target.workspace_id,
                &target.session_id,
                &target.expected_terminal_epoch,
                paths,
                asked,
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
        |destination, kind, bytes| {
            let until = Instant::now() + ROUND_TRIP_DEADLINE;
            save(hub, destination, target, kind, bytes, until)
        },
    )
    .unwrap_or_else(|refusal| refusal)
}

/// Read the file an older phone sends after a `StageSessionFileV1` greeting
/// and save it for the session named `session_id`, within the device's
/// budget, as [`receive_picture`] saves a picture (the module's "Two ways
/// in"). The answer is one that phone reads.
pub(super) fn receive_file(
    stream: &mut impl Read,
    hub: &ServedHub<'_>,
    device: &str,
    session_id: &str,
) -> SessionFileResult {
    paste::receive_file(
        stream,
        || {
            // Before the servers are asked for their sessions, too.
            still_pastes(&hub.permission).map_err(|gone| route_refusal(&gone))?;
            // The file is read whole by now; reading the catalog spends
            // some of the phone's wait.
            let until = Instant::now() + ROUND_TRIP_DEADLINE;
            admit_listed(hub, device, session_id).map(|admitted| (admitted, until))
        },
        |((target, destination), until), kind, bytes| {
            save(hub, destination, &target, kind, bytes, until)
        },
    )
    .unwrap_or_else(|refusal| refusal)
    .for_v1()
}

/// Refuses the paste of a phone that was removed meanwhile, with a route's error. The
/// answer goes nowhere, and what was saved goes with it.
fn still_pastes(asked: &PhonePermission) -> Result<(), String> {
    if asked.holds() {
        Ok(())
    } else {
        Err(super::session_route::NOT_PAIRED.into())
    }
}

/// Save an admitted picture for the session `target` names, answered by
/// `until`.
fn save(
    hub: &ServedHub<'_>,
    destination: Destination<'_>,
    target: &PasteTarget,
    kind: PromptImageType,
    bytes: &[u8],
    until: Instant,
) -> SessionFileResult {
    let asked = hub.permission.clone();
    if let Err(gone) = still_pastes(&asked) {
        return route_refusal(&gone);
    }
    match destination {
        Destination::Here(pastes) => pastes.paste(target, kind, bytes, &asked),
        // A session here reads this computer's path as it is.
        Destination::HereUnrouted => {
            paste::save_and_route(kind, bytes, |paths| still_pastes(&asked).map(|()| paths))
        }
        // The box checks and saves it itself (`RemoteBoxes::paste`).
        Destination::Remote(host) => {
            let image = PromptImageHeader {
                media_type: kind.media_type().to_string(),
                bytes: bytes.len() as u64,
            };
            hub.source
                .remote_paste(&host, target, &image, bytes, until, &asked)
        }
    }
}

/// Where an admitted paste is saved.
enum Destination<'a> {
    /// This box's own session, by the hub, routed to its program.
    Here(&'a dyn SessionPastes),
    /// This box's own session, where this computer routes no file: an older
    /// phone's paste, saved as the desktop's own paste is there.
    HereUnrouted,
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

/// Human-readable wait before the next paced request.
pub(crate) fn retry_after(wait: Duration) -> String {
    let seconds = wait.as_secs_f64().ceil().max(1.0) as u64;
    if seconds < 90 {
        format!("{seconds} seconds")
    } else {
        format!("{} minutes", seconds.div_ceil(60))
    }
}

/// The refusal of a paste past the phone's budget, `wait` before the next.
fn rate_limited(wait: Duration) -> SessionFileResult {
    let when = retry_after(wait);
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
    let pasting = hub.pastes.ok_or_else(cannot_receive)?;
    // A paste named at an exact terminal is routed there, or not taken.
    let destination = match destination(hub, pasting, box_id)? {
        Destination::HereUnrouted => return Err(cannot_receive()),
        destination => destination,
    };
    Ok((pasting, destination))
}

fn cannot_receive() -> SessionFileResult {
    SessionFileResult::refused("This computer cannot receive pasted pictures")
}

/// Where a paste for a session on `box_id` is saved: this box's own, routed
/// where this computer routes files, or a remote box this hub reaches.
fn destination<'a>(
    hub: &ServedHub<'a>,
    pasting: &'a Pasting,
    box_id: &str,
) -> Result<Destination<'a>, SessionFileResult> {
    let unknown = || SessionFileResult::refused("This computer serves no such session");
    Ok(match hub.box_route(box_id) {
        BoxRoute::Local if ROUTES_FILES => Destination::Here(pasting.pastes.as_ref()),
        BoxRoute::Local => Destination::HereUnrouted,
        BoxRoute::Remote => Destination::Remote(Box::new(
            hub.source.remote_host(box_id).ok_or_else(unknown)?,
        )),
        BoxRoute::Unknown => return Err(unknown()),
    })
}

/// Who saves an older phone's paste, for which session: the row of this
/// hub's catalog with its id, this box's own where a server lists the same
/// session too (one of its Hosts reaching back here), else the first. The
/// phone's budget is spent before that catalog is read, since reading it
/// counts this box's sessions and asks each server's.
fn admit_listed<'a>(
    hub: &ServedHub<'a>,
    device: &str,
    session_id: &str,
) -> Result<(PasteTarget, Destination<'a>), SessionFileResult> {
    if !bounded_identifier(session_id) {
        return Err(SessionFileResult::refused(
            "The paste does not name a valid session or process",
        ));
    }
    let pasting = hub.pastes.ok_or_else(cannot_receive)?;
    pasting
        .budget
        .take(device, Instant::now())
        .map_err(rate_limited)?;
    let rows: Vec<HubCatalogEntry> = hub
        .source
        .catalog()
        .sessions
        .into_iter()
        .filter(|row| row.session_id == session_id)
        .collect();
    let row = rows
        .iter()
        .find(|row| matches!(hub.box_route(&row.box_id), BoxRoute::Local))
        .or_else(|| rows.first())
        .ok_or_else(|| SessionFileResult::refused("This computer serves no such session"))?;
    let destination = destination(hub, pasting, &row.box_id)?;
    let target = PasteTarget {
        workspace_id: row.workspace_id.clone(),
        session_id: row.session_id.clone(),
        expected_terminal_epoch: row.terminal_epoch.clone(),
    };
    Ok((target, destination))
}

#[cfg(test)]
#[path = "session_file_tests.rs"]
pub(crate) mod tests;
#[cfg(test)]
pub(crate) use tests::{OneSession, older_paste};
