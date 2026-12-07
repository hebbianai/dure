//! The chat agents of a hub the backend hosts, on whichever backend they are.
//!
//! This computer's own backend answers for its agents. An agent on another
//! backend, which the app reaches over SSH, is the screen's: it is listed only
//! while a screen is attached, and each request to it crosses the link.
//!
//! [`ChatsByProfile`] decides which. [`ScreenChats`] is the hub's half of the
//! link, and [`answer_request`] and [`answer_watch`] are the screen's.

use super::hub::{HubLink, Unanswered};
use super::screen::read_question;
use super::wire::{self, ChatAnswer, ChatChanged, ChatRequest, ChatWatchRequest};
use crate::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use crate::host::{ChatAgents, LOCAL_PROFILE, ListedChats};
use crate::layout::{ChatAgent, LayoutState, SidebarLayout};
use crate::watch::{Change, Changes as _, WatchPace};
use dure_hub_protocol::frame;
use serde_json::Value;
use std::io::{self, Read as _, Write as _};
use std::os::unix::net::UnixStream;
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

    /// What the screen's layout says of its agents, while a screen is there to
    /// reach them.
    fn of_screen<T: Default>(&self, agents: impl FnOnce() -> T) -> T {
        if self.screen.link.attached() {
            agents()
        } else {
            T::default()
        }
    }
}

fn is_remote(agent: &ChatAgent) -> bool {
    agent.backend_profile_id != LOCAL_PROFILE
}

impl<L: ChatAgents> ChatAgents for ChatsByProfile<L> {
    fn list(&self, layout: &SidebarLayout, within: Duration) -> ListedChats {
        let mut listed = self.own.list(layout, within);
        let remote = self.of_screen(|| self.layout.list(layout, within).agents);
        listed.agents.extend(remote.into_iter().filter(is_remote));
        listed
    }

    fn find(&self, agent_id: &str, within: Duration) -> Result<Option<ChatAgent>, String> {
        let remote = self.of_screen(|| self.layout.find(agent_id, within).unwrap_or_default());
        match remote.filter(is_remote) {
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
    ) -> Result<Value, BackendFailure> {
        self.backend(profile_id)
            .request(profile_id, operation, body, within)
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

fn unanswered(why: Unanswered) -> BackendFailure {
    match why {
        Unanswered::NotAsked => BackendFailure::screen_unreachable(),
        Unanswered::Lost => BackendFailure::deadline_exceeded(),
    }
}

fn result(answer: ChatAnswer) -> Result<Value, BackendFailure> {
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
    ) -> Result<Value, BackendFailure> {
        let question = |within_ms| {
            let request = ChatRequest {
                profile_id: profile_id.to_string(),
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
                wire::CHAT_REQUEST,
                until,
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
                question,
                wire::MAX_CHAT_ANSWER_BYTES,
            )
            .map_err(unanswered)?;
        result(answer)?;
        let (mut changes, open) = stream
            .stay_open()
            .map_err(|_| BackendFailure::deadline_exceeded())?;
        Ok(ChatChanges::told(|tell| {
            // Ends with the watch: dropping `open` closes the stream. Without a
            // thread the watch ends at once. Every frame is a change; a later
            // screen's costs the phone one read.
            let _ = std::thread::Builder::new().spawn(move || {
                while frame::read_bytes(&mut changes, wire::MAX_REQUEST_BYTES).is_ok()
                    && tell.changed()
                {}
            });
            open
        }))
    }
}

/// Answer one request to a backend the screen reaches.
pub fn answer_request(stream: UnixStream, backend: &dyn ChatBackend) {
    let Some((request, mut stream)) = read_question::<ChatRequest>(stream) else {
        return;
    };
    let answered = backend.request(
        &request.profile_id,
        &request.operation,
        request.body,
        Duration::from_millis(request.within_ms),
    );
    let _ = tell(&mut stream, answered);
}

/// Subscribe to one conversation for the hub, and tell it of each change until
/// either side ends.
pub fn answer_watch(stream: UnixStream, backend: &dyn ChatBackend) {
    let Some((request, mut stream)) = read_question::<ChatWatchRequest>(stream) else {
        return;
    };
    let subscribed = backend.subscribe(
        &request.profile_id,
        request.body,
        Duration::from_millis(request.within_ms),
    );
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
    stream: &mut UnixStream,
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

fn tell(stream: &mut impl io::Write, answered: Result<Value, BackendFailure>) -> io::Result<()> {
    let answer = match answered {
        Ok(result) => ChatAnswer::Result { result },
        Err(BackendFailure { code, message }) => ChatAnswer::Failed { code, message },
    };
    crate::watch::tell(stream, frame::encode(&answer, wire::MAX_CHAT_ANSWER_BYTES))
}

/// Whether the hub closed the stream. It says nothing on a watch after its
/// question, so there is nothing else to read.
fn has_ended(stream: &mut UnixStream) -> bool {
    let read = stream
        .set_nonblocking(true)
        .and_then(|()| stream.read(&mut [0_u8; 1]));
    let open = matches!(&read, Err(error) if error.kind() == io::ErrorKind::WouldBlock);
    !open || stream.set_nonblocking(false).is_err()
}
