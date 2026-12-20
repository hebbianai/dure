//! What agents on a server say to the person, for a phone of this computer
//! (#2824).
//!
//! That server's backend keeps the messages and this computer keeps no copy, so
//! a phone's question goes there as it comes, through the open app: the app
//! signs in to the server, and checks what goes there and what comes back as it
//! does for its own windows. Without the app nothing is asked.
//!
//! [`ScreenMessages`] is the hub's half, and [`answer_request`] and
//! [`answer_watch`] are the app's.

use super::chats::{followed, result, tell, tell_changes, unanswered};
use super::hub::HubLink;
use super::screen::read_question;
use super::wire::{self, ServerMessagesRequest, ServerMessagesWatchRequest};
use crate::agent_chat::{BackendFailure, ChatChanges};
use crate::permission::Asks;
use crate::personal::{PersonalBackend, not_served};
use dure_hub_protocol::frame;
use serde_json::Value;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a phone may ask of a server. Files are not among it yet.
const ASKED: [&str; 3] = [
    "team.personal_query",
    "team.personal_command",
    "team.personal_open",
];

/// The messages of the agents on one server, as the attached app reaches them.
pub struct ScreenMessages {
    link: Arc<HubLink>,
    host_id: String,
}

impl ScreenMessages {
    #[must_use]
    pub fn new(link: Arc<HubLink>, host_id: &str) -> Self {
        Self {
            link,
            host_id: host_id.to_string(),
        }
    }

    /// An app from before this is there and will never answer, which is not the
    /// same as no app.
    fn served(&self, serves: &str) -> Result<(), BackendFailure> {
        if self.link.attached() && !self.link.serves(serves) {
            return Err(not_served());
        }
        Ok(())
    }
}

impl PersonalBackend for ScreenMessages {
    /// Only the server knows, and it says so once it is asked.
    fn has_any(&self) -> bool {
        true
    }

    fn request(
        &self,
        operation: &str,
        mut body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        if !ASKED.contains(&operation) {
            return Err(not_served());
        }
        self.served(wire::SERVER_MESSAGES)?;
        // The app sends a server only what its own core knows every word of, and
        // no core knows this one yet: this computer's leaves it unread too.
        if let Some(command) = body.get_mut("command").and_then(Value::as_object_mut) {
            command.remove("readThrough");
        }
        let question = |within_ms| {
            let request = ServerMessagesRequest {
                host_id: self.host_id.clone(),
                operation: operation.to_string(),
                body,
                within_ms,
            };
            frame::encode(&request, wire::MAX_REQUEST_BYTES)
        };
        let until = Instant::now() + within;
        let (answer, _) = self
            .link
            .ask(
                wire::SERVER_MESSAGES,
                until,
                asks,
                question,
                wire::MAX_CHAT_ANSWER_BYTES,
            )
            .map_err(unanswered)?;
        result(answer)
    }

    fn changes(&self, within: Duration) -> Result<ChatChanges, BackendFailure> {
        self.served(wire::SERVER_MESSAGES_WATCH)?;
        let question = |within_ms| {
            let request = ServerMessagesWatchRequest {
                host_id: self.host_id.clone(),
                within_ms,
            };
            frame::encode(&request, wire::MAX_REQUEST_BYTES)
        };
        let until = Instant::now() + within;
        let (answer, stream) = self
            .link
            .ask(
                wire::SERVER_MESSAGES_WATCH,
                until,
                Asks::Reads,
                question,
                wire::MAX_CHAT_ANSWER_BYTES,
            )
            .map_err(unanswered)?;
        result(answer)?;
        followed(stream)
    }
}

/// The app's way to the messages servers keep. `host_id` is a server's id in
/// the layout the app published.
pub trait ServerMessages: Send + Sync {
    /// One of that server's backend's own operations, as the person. It fails
    /// as [`not_served`] where that backend keeps no messages.
    fn request(
        &self,
        host_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure>;

    /// Be told when something was said or read there.
    fn changes(&self, host_id: &str, within: Duration) -> Result<ChatChanges, BackendFailure>;
}

/// Answer one question about the messages a server keeps.
pub fn answer_request(stream: UnixStream, servers: &dyn ServerMessages) {
    let Some((request, mut stream)) = read_question::<ServerMessagesRequest>(stream) else {
        return;
    };
    // What it asks may be a write: the hub keeps the question open while it may.
    let permission = stream.permission();
    let answered = servers.request(
        &request.host_id,
        &request.operation,
        request.body,
        Duration::from_millis(request.within_ms),
        Asks::Writes(&permission),
    );
    let _ = tell(&mut stream, answered);
}

/// Tell the hub of each change on a server until either side ends.
pub fn answer_watch(stream: UnixStream, servers: &dyn ServerMessages) {
    let Some((request, stream)) = read_question::<ServerMessagesWatchRequest>(stream) else {
        return;
    };
    let within = Duration::from_millis(request.within_ms);
    tell_changes(stream, servers.changes(&request.host_id, within));
}
