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
//! A file is the one answer it puts together ([`joined`]): the backend gives a
//! file in small pieces, and each question of a phone is a connection of its
//! own, which through the relay costs several round trips.
//!
//! An agent on a server has its messages on that server's backend. They are not
//! served here yet, and the phone is told so.

use crate::agent_chat::{BackendFailure, ChatChanges};
use crate::conversation::BoxRoute;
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

/// The backend that keeps this box's agents' messages to the person. Each
/// call waits no longer than `within` ([`BackendFailure::deadline_exceeded`]).
pub trait PersonalBackend: Send + Sync {
    /// Whether there is anything to read yet. Every catalog asks it, so it only
    /// looks: the place the messages are kept in is made by the first of them,
    /// not by a phone that has come to see.
    fn has_any(&self) -> bool;

    /// One of the backend's own operations, as the person. One that writes asks
    /// right before it does whether the phone still may.
    fn request(
        &self,
        operation: &str,
        body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure>;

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

/// One request to the backend: its operation and the body it takes.
type Operation = (&'static str, Value);

fn asked(query: &PersonalQuery) -> Operation {
    match query {
        PersonalQuery::Recent { .. } | PersonalQuery::Timeline { .. } => (
            "team.personal_query",
            json!({ "schemaVersion": 1, "query": query }),
        ),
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
    }
}

/// Answer the question that followed a phone's greeting.
pub fn answer_query(
    backend: &dyn PersonalBackend,
    route: BoxRoute,
    query: Result<PersonalQuery, FrameError>,
) -> HubPersonalAnswer {
    let until = Instant::now() + ROUND_TRIP_DEADLINE;
    answer(route, query, |query| {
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
            PersonalQuery::Recent { .. } | PersonalQuery::Timeline { .. } => ask(body),
        }
    })
}

/// Carry out the command that followed a phone's greeting.
pub fn answer_command(
    backend: &dyn PersonalBackend,
    route: BoxRoute,
    command: Result<PersonalCommand, FrameError>,
    permission: &PhonePermission,
) -> HubPersonalAnswer {
    answer(route, command, |command| {
        let (operation, body) = done(command);
        let asks = Asks::Writes(permission);
        backend.request(operation, body, ROUND_TRIP_DEADLINE, asks)
    })
}

fn answer<T>(
    route: BoxRoute,
    asked: Result<T, FrameError>,
    ask: impl FnOnce(&T) -> Result<Value, BackendFailure>,
) -> HubPersonalAnswer {
    let answered = own_box(route).and_then(|()| {
        let asked = asked.map_err(|_| PersonalFailure::InvalidRequest)?;
        ask(&asked).map_err(|failure| why(&failure))
    });
    match answered {
        Ok(result) => HubPersonalAnswer::result(result),
        Err(why) => HubPersonalAnswer::failed(why),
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

/// The bytes a piece of a file brings. None for a refusal.
fn bytes_of(piece: &Value) -> Option<Vec<u8>> {
    STANDARD.decode(piece.get("data")?.as_str()?).ok()
}

/// Serve one watch until the messages can't be followed any more or the phone
/// goes away.
pub(crate) fn serve_watch(
    out: &mut impl Write,
    connection: Option<&ConnectionRegistration>,
    backend: &dyn PersonalBackend,
    route: BoxRoute,
    pace: WatchPace,
) {
    let changes = own_box(route).and_then(|()| {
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

/// Only this box's own backend is asked.
fn own_box(route: BoxRoute) -> Result<(), PersonalFailure> {
    match route {
        BoxRoute::Local => Ok(()),
        BoxRoute::Remote => Err(PersonalFailure::RemoteUnsupported),
        BoxRoute::Unknown => Err(PersonalFailure::InvalidRequest),
    }
}

/// What a phone is told of a request the backend gave no result for.
fn why(failure: &BackendFailure) -> PersonalFailure {
    match failure.code.as_str() {
        "team_request_invalid" => PersonalFailure::InvalidRequest,
        "team_agent_unknown" => PersonalFailure::AgentUnknown,
        _ => PersonalFailure::Unavailable,
    }
}

#[cfg(test)]
#[path = "personal_tests.rs"]
mod tests;
