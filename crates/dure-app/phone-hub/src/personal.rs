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
//! An agent on a server has its messages on that server's backend. They are not
//! served here yet, and the phone is told so.

use crate::agent_chat::{BackendFailure, ChatChanges};
use crate::conversation::BoxRoute;
use crate::permission::{Asks, PhonePermission};
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use crate::server::{self, ConnectionRegistration};
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::personal::{
    HubPersonalAnswer, HubPersonalWatchEvent, PersonalCommand, PersonalFailure, PersonalQuery,
    encode_watch_event,
};
use dure_hub_protocol::watch::{self, WatchPace};
use serde_json::{Value, json};
use std::io::Write;
use std::time::Duration;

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
    answer(
        backend,
        route,
        query.map(|query| asked(&query)),
        Asks::Reads,
    )
}

/// Carry out the command that followed a phone's greeting.
pub fn answer_command(
    backend: &dyn PersonalBackend,
    route: BoxRoute,
    command: Result<PersonalCommand, FrameError>,
    permission: &PhonePermission,
) -> HubPersonalAnswer {
    answer(
        backend,
        route,
        command.map(|command| done(&command)),
        Asks::Writes(permission),
    )
}

fn answer(
    backend: &dyn PersonalBackend,
    route: BoxRoute,
    operation: Result<Operation, FrameError>,
    asks: Asks<'_>,
) -> HubPersonalAnswer {
    let answered = own_box(route).and_then(|()| {
        let (operation, body) = operation.map_err(|_| PersonalFailure::InvalidRequest)?;
        backend
            .request(operation, body, ROUND_TRIP_DEADLINE, asks)
            .map_err(|failure| why(&failure))
    });
    match answered {
        Ok(result) => HubPersonalAnswer::result(result),
        Err(why) => HubPersonalAnswer::failed(why),
    }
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
