//! A phone reads and answers what this box's agents say to the person (#2824).
//!
//! # Who decides what
//!
//! - **The backend** keeps the messages, what was read and where each answer
//!   stands (#2651). The desktop asks it the same operations.
//! - **The wire** (`dure_hub_protocol::personal`) names everything a phone may
//!   ask and do. What it doesn't name never becomes an operation here, and no
//!   request of a phone says who it speaks as: it is the person's.
//! - **This module** gives each question and command its operation, and
//!   carries the answer back as the backend wrote it.
//!
//! A file is the one thing it puts together ([`joined`]) and takes apart
//! ([`in_pieces`]): the backend gives and takes files in small pieces, and each
//! question of a phone is a connection of its own, which through the relay
//! costs several round trips.
//!
//! An agent on a server has its messages on that server's backend, and this
//! computer keeps no copy: the phone's question goes there, through the open app
//! ([`ScreenMessages`](crate::screen_link::server_messages::ScreenMessages)).
//! [`ServedHub::messages_of`](crate::server::ServedHub::messages_of) says which
//! backend keeps a box's.

use crate::agent_chat::{BackendFailure, ChatChanges};
use crate::permission::{Asks, PhonePermission};
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use crate::server::{self, ConnectionRegistration};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::personal::{
    HubPersonalAnswer, HubPersonalWatchEvent, MAX_FILE_PART_BYTES, PersonalCommand,
    PersonalFailure, PersonalQuery, encode_watch_event,
};
use dure_hub_protocol::watch::{self, WatchPace};
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

/// The backend that keeps the messages of one box's agents to the person. Each
/// call waits no longer than `within` ([`BackendFailure::deadline_exceeded`]).
pub trait PersonalBackend: Send + Sync {
    /// Whether the workspace exists. Looking must never create it.
    fn has_any(&self) -> bool;

    /// Whether this computer offers the core's search read to its phones.
    fn supports_search(&self) -> bool {
        false
    }

    /// One of the backend's own operations, as the person. One that writes asks
    /// right before it does whether the phone still may.
    fn request(
        &self,
        operation: &str,
        body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure>;

    /// Like [`Self::request`], naming the paired phone `device_id` that sent
    /// the command so the backend can exclude it from background wakes (#5689).
    fn request_for(
        &self,
        _device_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        self.request(operation, body, within, asks)
    }

    /// Be told when the list or a conversation reads differently: something was
    /// said, read, or an answer reached its agent.
    fn changes(&self, within: Duration) -> Result<ChatChanges, BackendFailure>;
}

/// The pace a phone is told at. Agents write whole messages, so one a second is
/// soon enough, and a burst costs the phone few reads.
pub const WATCH_PACE: WatchPace = WatchPace {
    coalesce: Duration::from_secs(1),
    quiet: WatchPace::QUIET,
};

/// The most bytes of a file the backend takes at a time.
const PIECE_BYTES: usize = 128 * 1024;

/// The backend's code for a request it can't read.
const INVALID: &str = "team_request_invalid";

/// One request to the backend: its operation and the body it takes.
type Operation = (&'static str, Value);

fn asked(query: &PersonalQuery) -> Operation {
    match query {
        PersonalQuery::Recent { .. } | PersonalQuery::Search { .. } => (
            "team.personal_query",
            json!({ "schemaVersion": 1, "query": query }),
        ),
        PersonalQuery::Timeline { .. } => {
            let mut body = json!({ "schemaVersion": 1, "query": query });
            // The backend takes it beside the question.
            let reads = body["query"]
                .as_object_mut()
                .and_then(|query| query.remove("reads"));
            if let Some(reads) = reads {
                body["reads"] = reads;
            }
            ("team.personal_query", body)
        }
        PersonalQuery::File {
            conversation,
            seq,
            attachment,
            offset,
            limit,
        } => (
            "team.personal_file",
            json!({
                "schemaVersion": 1,
                "conversation": conversation,
                "seq": seq,
                "attachment": attachment,
                "offset": offset,
                "limit": limit,
            }),
        ),
    }
}

fn done(command: &PersonalCommand) -> Operation {
    match command {
        PersonalCommand::Open { agent_id } => (
            "team.personal_open",
            json!({ "schemaVersion": 1, "agentId": agent_id }),
        ),
        PersonalCommand::Post { .. } | PersonalCommand::MarkRead { .. } => (
            "team.personal_command",
            json!({ "schemaVersion": 1, "command": command }),
        ),
        PersonalCommand::UploadBegin {
            conversation,
            name,
            client_id,
            bytes,
            sha256,
        } => upload(json!({
            "do": "begin",
            "conversation": conversation,
            "name": name,
            "clientId": client_id,
            "bytes": bytes,
            "sha256": sha256,
        })),
        PersonalCommand::UploadPart {
            upload: id,
            offset,
            data,
        } => upload(json!({ "do": "part", "upload": id, "offset": offset, "data": data })),
        PersonalCommand::UploadEnd { upload: id } => upload(json!({ "do": "end", "upload": id })),
        PersonalCommand::UploadCancel { upload: id } => {
            upload(json!({ "do": "cancel", "upload": id }))
        }
    }
}

fn upload(mut step: Value) -> Operation {
    step["schemaVersion"] = 1.into();
    ("team.personal_upload", step)
}

/// Answer the question that followed a phone's greeting.
pub fn answer_query(
    backend: Result<&dyn PersonalBackend, PersonalFailure>,
    query: Result<PersonalQuery, FrameError>,
) -> HubPersonalAnswer {
    let until = Instant::now() + ROUND_TRIP_DEADLINE;
    answer(backend, query, |backend, query| {
        let (operation, body) = asked(query);
        let ask = |body| {
            let within = until.saturating_duration_since(Instant::now());
            backend.request(operation, body, within, Asks::Reads)
        };
        match query {
            PersonalQuery::File { offset, limit, .. } => {
                let limit = (*limit).min(MAX_FILE_PART_BYTES);
                joined(*offset, limit, |offset, limit| {
                    let mut piece = body.clone();
                    piece["offset"] = offset.into();
                    piece["limit"] = limit.into();
                    ask(piece)
                })
            }
            PersonalQuery::Recent { .. }
            | PersonalQuery::Search { .. }
            | PersonalQuery::Timeline { .. } => ask(body),
        }
    })
}

/// Carry out the command that followed a phone's greeting.
pub fn answer_command(
    backend: Result<&dyn PersonalBackend, PersonalFailure>,
    command: Result<PersonalCommand, FrameError>,
    permission: &PhonePermission,
) -> HubPersonalAnswer {
    answer_command_for(backend, "", command, permission)
}

pub(crate) fn answer_command_for(
    backend: Result<&dyn PersonalBackend, PersonalFailure>,
    device_id: &str,
    command: Result<PersonalCommand, FrameError>,
    permission: &PhonePermission,
) -> HubPersonalAnswer {
    let until = Instant::now() + ROUND_TRIP_DEADLINE;
    answer(backend, command, |backend, command| {
        let (operation, body) = done(command);
        let ask = |body| {
            let within = until.saturating_duration_since(Instant::now());
            backend.request_for(device_id, operation, body, within, Asks::Writes(permission))
        };
        match command {
            PersonalCommand::UploadPart { offset, data, .. } => {
                in_pieces(*offset, data, |offset, data| {
                    let mut piece = body.clone();
                    piece["offset"] = offset.into();
                    piece["data"] = data.into();
                    ask(piece)
                })
            }
            _ => ask(body),
        }
    })
}

fn answer<T>(
    backend: Result<&dyn PersonalBackend, PersonalFailure>,
    asked: Result<T, FrameError>,
    ask: impl FnOnce(&dyn PersonalBackend, &T) -> Result<Value, BackendFailure>,
) -> HubPersonalAnswer {
    let mut kinds = None;
    let answered = backend.and_then(|backend| {
        let asked = asked.map_err(|_| PersonalFailure::InvalidRequest)?;
        ask(backend, &asked).map_err(|failure| {
            let reason = why(&failure);
            kinds = failure.private_kinds;
            reason
        })
    });
    match answered {
        Ok(result) => HubPersonalAnswer::result(result),
        Err(why) => {
            let mut answer = HubPersonalAnswer::failed(why);
            answer.private_kinds = kinds;
            answer
        }
    }
}

/// Read a file on from `offset` until `limit` bytes of it are there, and answer
/// with them in the form of one piece.
///
/// What `piece` gives first is the answer, and a refusal stays as it is. Bytes
/// are added only while they follow on those of the same file. Where one is
/// missing the answer ends, and says that more follow: the phone asks again
/// from there, and checks the whole file itself.
fn joined(
    offset: u64,
    limit: u32,
    mut piece: impl FnMut(u64, usize) -> Result<Value, BackendFailure>,
) -> Result<Value, BackendFailure> {
    let limit = limit as usize;
    let mut answer = piece(offset, limit)?;
    let Some(mut bytes) = bytes_of(&answer) else {
        return Ok(answer);
    };
    while answer["more"] == true && bytes.len() < limit {
        let left = limit - bytes.len();
        let Ok(next) = piece(offset.saturating_add(bytes.len() as u64), left) else {
            break;
        };
        let follows = bytes_of(&next)
            .filter(|added| next["file"] == answer["file"] && (1..=left).contains(&added.len()));
        let Some(added) = follows else { break };
        bytes.extend(added);
        answer["more"] = next["more"].clone();
    }
    answer["data"] = STANDARD.encode(bytes).into();
    Ok(answer)
}

/// Give the bytes `data` holds from `offset` on to the backend, as many at a
/// time as it takes. The last answer is the phone's, and the first that says
/// anything but how many came ends it.
fn in_pieces(
    offset: u64,
    data: &str,
    mut take: impl FnMut(u64, String) -> Result<Value, BackendFailure>,
) -> Result<Value, BackendFailure> {
    let bytes = STANDARD.decode(data).map_err(|_| BackendFailure {
        private_kinds: None,
        code: INVALID.to_string(),
        message: "The part is not base64".to_string(),
    })?;
    let (first, rest) = bytes.split_at(bytes.len().min(PIECE_BYTES));
    let mut answer = take(offset, STANDARD.encode(first))?;
    let mut next = offset.saturating_add(first.len() as u64);
    for piece in rest.chunks(PIECE_BYTES) {
        if answer.get("received").is_none() {
            break;
        }
        answer = take(next, STANDARD.encode(piece))?;
        next = next.saturating_add(piece.len() as u64);
    }
    Ok(answer)
}

/// The bytes a piece of a file brings. None for a refusal.
fn bytes_of(piece: &Value) -> Option<Vec<u8>> {
    STANDARD.decode(piece.get("data")?.as_str()?).ok()
}

/// Serve one watch until the messages can't be followed any more or the phone
/// goes away.
pub(crate) fn serve_watch(
    out: &mut impl Write,
    connection: Option<&ConnectionRegistration>,
    backend: Result<&dyn PersonalBackend, PersonalFailure>,
    pace: WatchPace,
) {
    let changes = backend.and_then(|backend| {
        backend
            .changes(ROUND_TRIP_DEADLINE)
            .map_err(|failure| why(&failure))
    });
    match changes {
        Ok(changes) => server::serve_watch(connection, &changes, pace, |signal| {
            let event = HubPersonalWatchEvent::signal(signal);
            watch::tell(out, encode_watch_event(&event))
        }),
        Err(why) => {
            let event = HubPersonalWatchEvent::refused(why);
            let _ = watch::tell(out, encode_watch_event(&event));
        }
    }
}

/// Why a box's messages are not served: none are kept there, or whoever
/// reaches it can't ask for them. The phone has nothing to show of it, and
/// nothing is wrong.
const NOT_SERVED: &str = "remote_unsupported";

#[must_use]
pub fn not_served() -> BackendFailure {
    BackendFailure {
        private_kinds: None,
        code: NOT_SERVED.to_string(),
        message: "The messages of this box's agents are not served".to_string(),
    }
}

/// What a phone is told of a request the backend gave no result for.
fn why(failure: &BackendFailure) -> PersonalFailure {
    match failure.code.as_str() {
        INVALID | "cloud_task_private" => PersonalFailure::InvalidRequest,
        NOT_SERVED => PersonalFailure::RemoteUnsupported,
        "team_upload_lost" => PersonalFailure::UploadLost,
        "team_agent_unknown" => PersonalFailure::AgentUnknown,
        _ => PersonalFailure::Unavailable,
    }
}

#[cfg(test)]
#[path = "personal_tests.rs"]
mod tests;
