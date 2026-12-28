//! The chat agents of a hub the backend hosts, on whichever backend they are.
//!
//! This computer's own backend answers for its agents. An agent on another
//! backend, which the app reaches over SSH, is the screen's: it is listed only
//! while a screen is attached, and each request to it crosses the link. Without
//! a screen the request says so: the agent is still there.
//!
//! [`ChatsByProfile`] decides which. [`ScreenChats`] is the hub's half of the
//! link, and [`answer_request`] and [`answer_watch`] are the screen's.

use super::UntilStream;
use super::hub::{HubLink, RequestStream, Unanswered};
use super::link_stream::LinkStream;
use super::screen::read_question;
use super::wire::{self, ChatAnswer, ChatChanged, ChatRequest, ChatWatchRequest};
use crate::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use crate::host::{ChatAgents, LOCAL_PROFILE, ListedChats};
use crate::layout::{ChatAgent, LayoutState, SidebarLayout};
use crate::permission::Asks;
use dure_app::AgentInputOriginV1;
use dure_hub_protocol::frame;
use dure_hub_protocol::watch::{Change, Changes as _, WatchPace};
use serde_json::Value;
use std::io::{self, Read as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The chat agents of this computer's backend, and those the attached screen
/// reaches on others.
pub struct ChatsByProfile<L> {
    own: Arc<L>,
    screen: ScreenChats,
    /// Where the screen says which agents it shows, and on which backend.
    layout: Arc<LayoutState>,
}

impl<L> ChatsByProfile<L> {
    #[must_use]
    pub fn new(own: Arc<L>, link: Arc<HubLink>, layout: Arc<LayoutState>) -> Self {
        Self {
            own,
            screen: ScreenChats { link },
            layout,
        }
    }
}

fn is_remote(agent: &ChatAgent) -> bool {
    agent.backend_profile_id != LOCAL_PROFILE
}

impl<L: ChatAgents> ChatAgents for ChatsByProfile<L> {
    fn list(&self, layout: &SidebarLayout, within: Duration) -> ListedChats {
        let mut listed = self.own.list(layout, within);
        if self.screen.link.attached() {
            let shown = self.layout.list(layout, within).agents;
            listed.agents.extend(shown.into_iter().filter(is_remote));
        }
        listed
    }

    fn find(&self, agent_id: &str, within: Duration) -> Result<Option<ChatAgent>, String> {
        match self.layout.find(agent_id, within)?.filter(is_remote) {
            Some(agent) => Ok(Some(agent)),
            None => self.own.find(agent_id, within),
        }
    }
}

impl<L: ChatBackend> ChatsByProfile<L> {
    fn backend(&self, profile_id: &str) -> &dyn ChatBackend {
        if profile_id == LOCAL_PROFILE {
            self.own.as_ref()
        } else {
            &self.screen
        }
    }
}

impl<L: ChatBackend> ChatBackend for ChatsByProfile<L> {
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        origin: Option<AgentInputOriginV1>,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        // The in-process chat adapter serves only agent_conversation.*.
        // The screen's backend transport can also inspect the selection
        // on the local profile. Without it the counts stay off the phone.
        let backend = if operation == crate::agent_chat_context::PROJECTION {
            &self.screen
        } else {
            self.backend(profile_id)
        };
        backend.request(profile_id, operation, body, within, origin, asks)
    }

    fn subscribe(
        &self,
        profile_id: &str,
        body: Value,
        within: Duration,
    ) -> Result<ChatChanges, BackendFailure> {
        self.backend(profile_id).subscribe(profile_id, body, within)
    }
}

/// The backends the attached screen reaches.
struct ScreenChats {
    link: Arc<HubLink>,
}

pub(super) fn unanswered(why: Unanswered) -> BackendFailure {
    match why {
        Unanswered::NotAsked => BackendFailure::screen_unreachable(),
        Unanswered::Lost => BackendFailure::deadline_exceeded(),
    }
}

pub(super) fn result(answer: ChatAnswer) -> Result<Value, BackendFailure> {
    match answer {
        ChatAnswer::Result { result } => Ok(result),
        ChatAnswer::Failed { code, message } => Err(BackendFailure { code, message }),
    }
}

impl ChatBackend for ScreenChats {
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        origin: Option<AgentInputOriginV1>,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let question = |within_ms| {
            let request = ChatRequest {
                profile_id: profile_id.to_string(),
                operation: operation.to_string(),
                body,
                within_ms,
                input_origin: origin,
            };
            frame::encode(&request, wire::MAX_REQUEST_BYTES)
        };
        let until = Instant::now() + within;
        let (answer, _) = self
            .link
            .ask(
                wire::CHAT_REQUEST,
                until,
                asks,
                question,
                wire::MAX_CHAT_ANSWER_BYTES,
            )
            .map_err(unanswered)?;
        result(answer)
    }

    fn subscribe(
        &self,
        profile_id: &str,
        body: Value,
        within: Duration,
    ) -> Result<ChatChanges, BackendFailure> {
        let question = |within_ms| {
            let request = ChatWatchRequest {
                profile_id: profile_id.to_string(),
                body,
                within_ms,
            };
            frame::encode(&request, wire::MAX_REQUEST_BYTES)
        };
        let until = Instant::now() + within;
        let (answer, stream) = self
            .link
            .ask(
                wire::CHAT_WATCH,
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

/// The changes the screen tells on `stream`, once it said that it will.
pub(super) fn followed(stream: RequestStream) -> Result<ChatChanges, BackendFailure> {
    let (mut changes, open) = stream
        .stay_open()
        .map_err(|_| BackendFailure::deadline_exceeded())?;
    Ok(ChatChanges::told(|tell| {
        // Ends with the watch: dropping `open` closes the stream. Without a
        // thread the watch ends at once. Every frame is a change; a later
        // screen's costs the phone one read.
        let _ = std::thread::Builder::new().spawn(move || {
            while frame::read_bytes(&mut changes, wire::MAX_REQUEST_BYTES).is_ok() && tell.changed()
            {
            }
        });
        open
    }))
}

/// Answer one request to a backend the screen reaches.
pub fn answer_request(stream: LinkStream, backend: &dyn ChatBackend) {
    let Some((request, mut stream)) = read_question::<ChatRequest>(stream) else {
        return;
    };
    // What it asks may be a write: the hub keeps the question open while it may.
    let permission = stream.permission();
    let answered = backend.request(
        &request.profile_id,
        &request.operation,
        request.body,
        Duration::from_millis(request.within_ms),
        request.input_origin,
        Asks::Writes(&permission),
    );
    let _ = tell(&mut stream, answered);
}

/// Subscribe to one conversation for the hub, and tell it of each change until
/// either side ends.
pub fn answer_watch(stream: LinkStream, backend: &dyn ChatBackend) {
    let Some((request, stream)) = read_question::<ChatWatchRequest>(stream) else {
        return;
    };
    let subscribed = backend.subscribe(
        &request.profile_id,
        request.body,
        Duration::from_millis(request.within_ms),
    );
    tell_changes(stream, subscribed);
}

/// Say whether the hub is told of changes, and tell it of each until either
/// side ends.
pub(super) fn tell_changes(
    mut stream: UntilStream,
    subscribed: Result<ChatChanges, BackendFailure>,
) {
    let changes = match subscribed {
        Ok(changes) => changes,
        Err(failure) => {
            let _ = tell(&mut stream, Err(failure));
            return;
        }
    };
    if tell(&mut stream, Ok(Value::Null)).is_err() {
        return;
    }
    let Ok(mut stream) = stream.into_unbounded() else {
        return;
    };
    let Ok(changed) = frame::encode(&ChatChanged {}, wire::MAX_REQUEST_BYTES) else {
        return;
    };
    // A quiet conversation is let go as soon as the hub itself notices that the
    // phone of a quiet watch left.
    follow(&changes, WatchPace::QUIET, &mut stream, &changed);
}

/// Write `changed` for each change until the conversation or the hub ends it.
/// A hub that left a quiet one is noticed after `quiet`.
pub(super) fn follow(
    changes: &ChatChanges,
    quiet: Duration,
    stream: &mut LinkStream,
    changed: &[u8],
) {
    loop {
        let goes_on = match changes.next(quiet) {
            Change::Changed => stream.write_all(changed).is_ok(),
            Change::Silent => !has_ended(stream),
            Change::Ended => false,
        };
        if !goes_on {
            return;
        }
    }
}

pub(super) fn tell(
    stream: &mut impl io::Write,
    answered: Result<Value, BackendFailure>,
) -> io::Result<()> {
    let answer = match answered {
        Ok(result) => ChatAnswer::Result { result },
        Err(BackendFailure { code, message }) => ChatAnswer::Failed { code, message },
    };
    dure_hub_protocol::watch::tell(stream, frame::encode(&answer, wire::MAX_CHAT_ANSWER_BYTES))
}

/// Whether the hub closed the stream. It says nothing on a watch after its
/// question, so there is nothing else to read.
fn has_ended(stream: &mut LinkStream) -> bool {
    let read = stream
        .set_nonblocking(true)
        .and_then(|()| stream.read(&mut [0_u8; 1]));
    let open = matches!(&read, Err(error) if error.kind() == io::ErrorKind::WouldBlock);
    !open || stream.set_nonblocking(false).is_err()
}
