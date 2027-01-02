//! What agents on a server say to the person, for a phone of this computer
//! (#2824).
//!
//! That server's backend keeps the messages and this computer keeps no copy, so
//! a phone's question goes there as it comes, through the open app: the app
//! signs in to the server, and checks what goes there and what comes back as it
//! does for its own windows. Without the app nothing is asked.
//!
//! [`ScreenMessages`] is the hub's half, over the one [`ServerLink`] all of
//! this hub's phones share, and [`answer_request`] and [`answer_watch`] are the
//! app's.

use super::chats::{followed, result, tell, tell_changes, unanswered};
use super::hub::{HubLink, Unanswered};
use super::link_stream::LinkStream;
use super::screen::read_question;
use super::wire::{self, ServerMessagesRequest, ServerMessagesWatchRequest};
use crate::agent_chat::{BackendFailure, ChangeTeller, ChatChanges};
use crate::permission::Asks;
use crate::personal::{PersonalBackend, not_served};
use dure_hub_protocol::frame;
use dure_hub_protocol::watch::{Change, Changes};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// What a phone may ask of a server. Files are not among it yet.
const ASKED: [&str; 3] = [
    "team.personal_query",
    "team.personal_command",
    "team.personal_open",
];

/// How many servers this hub's phones may follow at once. Each holds one of the
/// link's request streams, which their chats and terminals need too.
const MOST_FOLLOWED: usize = 8;
/// How soon a server's watch is let go after the last phone that followed it.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// The attached app's way to what servers keep, for every phone of this hub. A
/// server is followed once, however many phones watch it.
pub struct ServerLink {
    link: Arc<HubLink>,
    following: Mutex<Following>,
}

#[derive(Default)]
struct Following {
    servers: HashMap<String, Weak<Followed>>,
    /// Watches still being opened, which count as followed.
    opening: usize,
}

impl ServerLink {
    #[must_use]
    pub fn new(link: Arc<HubLink>) -> Self {
        Self {
            link,
            following: Mutex::default(),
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

    fn following(&self) -> MutexGuard<'_, Following> {
        let mut following = self
            .following
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let servers = &mut following.servers;
        servers.retain(|_, server| server.upgrade().is_some_and(|server| server.follows()));
        following
    }

    /// A phone's watch of `host_id`: the one this hub follows it by, or a new one.
    fn follow(&self, host_id: &str, within: Duration) -> Result<ChatChanges, BackendFailure> {
        self.served(wire::SERVER_MESSAGES_WATCH)?;
        {
            let mut following = self.following();
            let server = following.servers.get(host_id).and_then(Weak::upgrade);
            if let Some(server) = server {
                drop(following);
                return Ok(server.listener());
            }
            if following.servers.len() + following.opening >= MOST_FOLLOWED {
                return Err(BackendFailure::screen_unreachable());
            }
            following.opening += 1;
        }
        // Not under the lock: the app may take a while to reach the server.
        let opened = self.watch(host_id, within).and_then(Followed::start);
        let mut following = self.following();
        following.opening -= 1;
        let opened = opened?;
        // Another phone's may have come first: then this one is let go, unheard.
        let theirs = following.servers.get(host_id).and_then(Weak::upgrade);
        if theirs.is_none() {
            let held = Arc::downgrade(&opened);
            following.servers.insert(host_id.to_string(), held);
        }
        drop(following);
        Ok(theirs.unwrap_or(opened).listener())
    }

    fn watch(&self, host_id: &str, within: Duration) -> Result<ChatChanges, BackendFailure> {
        let question = |within_ms| {
            let request = ServerMessagesWatchRequest {
                host_id: host_id.to_string(),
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

/// One server's watch, told to each phone that follows it. It is let go once
/// the last of them went, and when it ends, theirs end.
struct Followed {
    /// None once the server's watch ended.
    listeners: Mutex<Option<Vec<ChangeTeller>>>,
}

impl Followed {
    fn start(server: ChatChanges) -> Result<Arc<Self>, BackendFailure> {
        let followed = Arc::new(Self {
            listeners: Mutex::new(Some(Vec::new())),
        });
        let held = Arc::downgrade(&followed);
        std::thread::Builder::new()
            .name("server-messages".to_string())
            .spawn(move || Self::tell_on(&server, &held))
            .map_err(|_| BackendFailure::screen_unreachable())?;
        Ok(followed)
    }

    fn tell_on(server: &ChatChanges, held: &Weak<Self>) {
        loop {
            let change = server.next(LOOK_AGAIN);
            let Some(followed) = held.upgrade() else {
                return;
            };
            match change {
                Change::Changed => followed.changed(),
                Change::Silent => {}
                Change::Ended => return followed.end(),
            }
        }
    }

    fn listeners(&self) -> MutexGuard<'_, Option<Vec<ChangeTeller>>> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn follows(&self) -> bool {
        self.listeners().is_some()
    }

    fn changed(&self) {
        if let Some(listeners) = self.listeners().as_mut() {
            listeners.retain(ChangeTeller::changed);
        }
    }

    fn end(&self) {
        self.listeners().take();
    }

    /// A phone's watch of it, which holds it while it lasts.
    fn listener(self: Arc<Self>) -> ChatChanges {
        ChatChanges::told(|teller| {
            if let Some(listeners) = self.listeners().as_mut() {
                listeners.push(teller);
            }
            self
        })
    }
}

/// The messages of the agents on one server, as the attached app reaches them.
pub struct ScreenMessages {
    servers: Arc<ServerLink>,
    host_id: String,
}

impl ScreenMessages {
    #[must_use]
    pub fn new(servers: Arc<ServerLink>, host_id: &str) -> Self {
        Self {
            servers,
            host_id: host_id.to_string(),
        }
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
        // The app sends a server only what its own core knows every word of, and
        // no core knows this one yet: this computer's leaves it unread too.
        if let Some(command) = body.get_mut("command").and_then(Value::as_object_mut) {
            command.remove("readThrough");
        }
        if !self.servers.link.serves(wire::SERVER_MESSAGES_READS)
            && let Some(body) = body.as_object_mut()
        {
            body.remove("reads");
        }
        // Require `SERVER_MESSAGES_ANSWERS` on the exact screen opening the
        // stream so an older app reconnecting cannot forward `answers` to an
        // older server that silently drops it (#4837).
        let required: &[&str] =
            if operation == "team.personal_command" && body.pointer("/command/answers").is_some() {
                &[wire::SERVER_MESSAGES_ANSWERS]
            } else {
                &[]
            };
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
            .servers
            .link
            .ask_requiring(
                wire::SERVER_MESSAGES,
                required,
                until,
                asks,
                question,
                wire::MAX_CHAT_ANSWER_BYTES,
            )
            .map_err(|why| match why {
                Unanswered::Unsupported => not_served(),
                Unanswered::MissingCapability => BackendFailure {
                    private_kinds: None,
                    code: "team_request_invalid".to_string(),
                    message: "The app does not check answers on servers".to_string(),
                },
                other => unanswered(other),
            })?;
        result(answer)
    }

    fn changes(&self, within: Duration) -> Result<ChatChanges, BackendFailure> {
        self.servers.follow(&self.host_id, within)
    }
}

/// The app's way to the messages servers keep. `host_id` is a server's id in
/// the layout the app published.
pub trait ServerMessages: Send + Sync {
    /// One of the server's operations, as the person. Before the first
    /// conversation only open can succeed. Older apps may refuse it too.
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
pub fn answer_request(stream: LinkStream, servers: &dyn ServerMessages) {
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
pub fn answer_watch(stream: LinkStream, servers: &dyn ServerMessages) {
    let Some((request, stream)) = read_question::<ServerMessagesWatchRequest>(stream) else {
        return;
    };
    let within = Duration::from_millis(request.within_ms);
    tell_changes(stream, servers.changes(&request.host_id, within));
}
