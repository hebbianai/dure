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
//!   without a screen ([`LocalPastes`]). The shared private writer puts it in
//!   a new folder of its own in the system's temporary folder, as a paste into
//!   the desktop's terminal is (`PrivateFiles::for_a_paste`), while that disk
//!   keeps room (`prompt_images::leaves_the_floor`). The session's Host then
//!   routes it to the session's process (`session_route`), so an SSH hop in
//!   its terminal gets its own copy. The picture is checked as a prompt's
//!   pictures are (`prompt_image`): its length, its type by its bytes, its
//!   pixels, and it is named by that type.
//! - **`StageSessionFileV1`**: one file for a session named by its id alone.
//!   An older phone sends it, and so does a newer one wherever the entry does
//!   not carry `paste_images`: a session on a remote box, or a computer that
//!   routes no file. The screen saves it with its location table and
//!   private-file transfer ([`SessionFileSink`]).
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

use super::conversation::{BoxRoute, bounded_identifier};
use super::host::LocalBox;
use super::notice::{Pace, SenderBudgets};
use super::prompt_images::{free_space, leaves_the_floor};
use super::roundtrip::{Deliver, deliver_or};
use super::session_route::{NotRouted, ROUTES_FILES, route_files};
use dure_hub_protocol::prompt_image::{self, PromptImageHeader, PromptImageType};
use dure_hub_protocol::session_file::{self, SessionFile, SessionFileRefusal, SessionFileResult};
use dure_private_files::PrivateFiles;
use hmux_client::SessionLifecycle;
use serde::Serialize;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What a pasted picture is called before the type its bytes show, as a
/// paste into the desktop's terminal calls its file.
const PASTED_NAME: &str = "pasted-image";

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
/// attached to.
#[derive(Clone, Debug, PartialEq, Eq)]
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
        if !leaves_the_floor(
            bytes.len() as u64,
            free_space(&dure_private_files::paste_root()),
        ) {
            return SessionFileResult::refused(
                "This computer is short of disk space for the picture",
            );
        }
        // Dropped unkept on any refusal below, which removes it.
        let mut saved = match PrivateFiles::for_a_paste() {
            Ok(saved) => saved,
            Err(detail) => return SessionFileResult::refused(detail),
        };
        let path = match saved.add(&format!("{PASTED_NAME}.{}", kind.extension()), bytes) {
            Ok(path) => path.to_string_lossy().into_owned(),
            Err(detail) => return SessionFileResult::refused(detail),
        };
        let routed = route_files(
            &catalog,
            &target.workspace_id,
            &target.session_id,
            &target.expected_terminal_epoch,
            vec![path],
        );
        match routed.map(<[String; 1]>::try_from) {
            Ok(Ok([path])) => {
                let _ = saved.keep();
                SessionFileResult::Saved { path }
            }
            Ok(Err(_)) => SessionFileResult::refused(
                "The session's Host did not give one path for the picture",
            ),
            Err(NotRouted::Changed) => SessionFileResult::refused(
                "The session's process changed since this terminal was opened. Open it again",
            ),
            Err(NotRouted::Failed(code)) => SessionFileResult::refused(format!(
                "The picture could not be given to the session ({code})"
            )),
        }
    }
}

/// Read the picture `device` sends after a `StageSessionFileV2` greeting
/// and save it for the session with `pasting`, within the device's budget.
///
/// Everything decided without the picture comes first: whose session it is,
/// its names, its header's bounds and type, and the budget. A header past
/// its bounds is refused at once, and nothing after it is read; any other
/// refusal reads the picture off first, without keeping it, so the phone
/// hears why.
pub(super) fn receive_picture(
    stream: &mut impl Read,
    route: BoxRoute,
    pasting: Option<&Pasting>,
    device: &str,
    target: &PasteTarget,
    image: &PromptImageHeader,
) -> SessionFileResult {
    let headers = std::slice::from_ref(image);
    if let Err(error) = prompt_image::check_bounds(headers) {
        return SessionFileResult::refused(error.to_string());
    }
    let ready = admit(route, pasting, target).and_then(|pasting| {
        let kinds = prompt_image::check_types(headers)
            .map_err(|error| SessionFileResult::refused(error.to_string()))?;
        pasting
            .budget
            .take(device, Instant::now())
            .map_err(rate_limited)?;
        Ok((pasting.pastes.as_ref(), kinds[0]))
    });
    let (pastes, kind) = match ready {
        Ok(ready) => ready,
        Err(refusal) => {
            let _ = prompt_image::skip_image(stream, image);
            return refusal;
        }
    };
    match prompt_image::read_image(stream, image, kind) {
        Ok(bytes) => pastes.paste(target, kind, &bytes),
        Err(error) => SessionFileResult::refused(error.to_string()),
    }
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

/// Who saves the paste, once the request names a session of this box this
/// hub could hold.
fn admit<'a>(
    route: BoxRoute,
    pasting: Option<&'a Pasting>,
    target: &PasteTarget,
) -> Result<&'a Pasting, SessionFileResult> {
    match route {
        BoxRoute::Local => {}
        BoxRoute::Remote => {
            return Err(SessionFileResult::refused(
                "This computer saves a pasted picture itself only for its own sessions",
            ));
        }
        BoxRoute::Unknown => {
            return Err(SessionFileResult::refused(
                "This computer serves no such session",
            ));
        }
    }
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
    pasting
        .filter(|_| ROUTES_FILES)
        .ok_or_else(|| SessionFileResult::refused("This computer cannot receive pasted pictures"))
}

#[cfg(test)]
#[path = "session_file_tests.rs"]
mod tests;
