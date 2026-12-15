//! The words of a phone alert, shared by every producer and by the one owner
//! that sends (#1246 S3): what an alert is about, why the person is told, and
//! what became of it.
//!
//! An alert carries identifiers only. What the agent asked or said stays on
//! this computer, where a paired phone reads it.

use crate::push::PushEvent;
use dure_hub_protocol::push::{PushApproval, PushId, PushKind, PushReply};
use serde::{Deserialize, Serialize};

/// The longest event id an alert may have, as the push service takes it.
pub const MAX_EVENT_ID_BYTES: usize = 512;

/// One thing a person may be alerted about. It has no text field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    /// The same episode always has the same id.
    pub event_id: String,
    /// The agent a tap on the alert opens.
    pub about: Option<Subject>,
    pub occasion: Occasion,
}

/// The agent an alert is about, by the key the phone lists it under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub key: PushId,
    /// The agent's provider: a reply is offered only where this hub serves
    /// its prompts.
    pub provider: Option<String>,
}

/// Why the person is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Occasion {
    /// The agent waits for an approval, or its turn failed. `answer` is the
    /// request Allow once and Deny on the alert answer, when the phone can.
    Approval { answer: Option<PushApproval> },
    /// A question, a dialog or held prompts.
    Question,
    /// The provider's sign-in.
    SignIn,
    /// The turn finished. `reply` is where a text reply on the alert goes.
    TurnFinished { reply: Option<PushReply> },
    /// The agent sent a notice (`dure notify`), by its id. Only the hub's own
    /// notices raise one, apart from every other alert.
    Notice(PushId),
}

impl Occasion {
    /// The kind of push it rides.
    #[must_use]
    pub fn kind(&self) -> PushKind {
        match self {
            Self::Approval { .. } => PushKind::Approval,
            Self::Question | Self::SignIn => PushKind::Input,
            Self::TurnFinished { .. } => PushKind::Done,
            Self::Notice(_) => PushKind::Message,
        }
    }
}

/// Who raised an alert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Producer {
    /// The hub's own watch, for the agents it reads itself.
    Watch,
    /// The desktop app, through `phone_hub.alert`. It applied the person's
    /// rules before it asked.
    Screen,
}

/// Why an alert was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Muted,
    /// Another agent manages it, and the person hears from that one.
    ManagedAgent,
    /// A dispatched worker: its lead follows its turns and questions.
    DispatchedWorker,
    /// The person turned messages from agents off.
    MessagesOff,
}

/// What became of an alert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Raised {
    /// It went to this many phones now.
    Sent {
        phones: usize,
    },
    /// It went out before, or is going out now.
    AlreadySent,
    Held(Held),
    /// No paired phone takes its kind.
    NoPhone,
    /// No hub is serving here: no home, a copied one, or the host lock is
    /// another process's.
    NotHosted,
    /// It did not reach every phone, for this reason. A phone the service
    /// refused for good is not tried again. Raising it again later sends it
    /// to the others alone.
    Failed(String),
}

/// What the hub knows of an agent when its own watch raises an alert.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentFacts {
    pub muted: bool,
    pub dispatched_worker: bool,
    /// Another agent manages it.
    pub managed: bool,
}

/// The person's choices the hub holds, as the screen last told them
/// (`FromScreen::AlertRules`). A rule a screen or a record does not name is
/// off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertRules {
    /// Tell of the finished turns of agents another agent manages.
    pub managed_agent_done: bool,
    /// Tell of agents' notices (`dure notify`): the desktop's "Messages from
    /// agents". Off until a screen says it is on, so a screen that predates
    /// it sends no notice to a phone, as before.
    pub agent_messages: bool,
}

/// Whether the person's rules hold back an alert of the hub's own watch.
/// The same rules the desktop applies before it asks the hub to send
/// (`NOTIFICATION_POLICY` in `src/lib/agents/agentAttentionNotifier.ts`).
#[must_use]
pub fn held_by_rules(occasion: &Occasion, facts: AgentFacts, rules: AlertRules) -> Option<Held> {
    if facts.muted {
        return Some(Held::Muted);
    }
    // A sender's name is its own claim, so only this switch holds them all.
    if matches!(occasion, Occasion::Notice(_)) && !rules.agent_messages {
        return Some(Held::MessagesOff);
    }
    let finished = matches!(occasion, Occasion::TurnFinished { .. });
    if facts.dispatched_worker && (finished || *occasion == Occasion::Question) {
        return Some(Held::DispatchedWorker);
    }
    if facts.managed && finished && !rules.managed_agent_done {
        return Some(Held::ManagedAgent);
    }
    None
}

impl Alert {
    /// The alert the desktop asked the hub to send. None for a `message`,
    /// which only the hub's own notices send, and which an event read from
    /// the desktop never is.
    #[must_use]
    pub fn from_screen(event: &PushEvent, provider: Option<String>) -> Option<Self> {
        let occasion = match event.kind() {
            PushKind::Approval => Occasion::Approval {
                answer: event.approval().cloned(),
            },
            PushKind::Input => Occasion::Question,
            PushKind::Done => Occasion::TurnFinished {
                reply: event.reply().cloned(),
            },
            PushKind::Message => return None,
        };
        Some(Self {
            event_id: event.event_id().to_string(),
            about: event.session_id().map(|key| Subject {
                key: key.clone(),
                provider,
            }),
            occasion,
        })
    }

    /// The push event it is sent as.
    #[must_use]
    pub fn push_event(&self) -> PushEvent {
        let (approval, reply, notice) = match &self.occasion {
            Occasion::Approval { answer } => (answer.clone(), None, None),
            Occasion::TurnFinished { reply } => (None, reply.clone(), None),
            // Only an agent's notice is kept for its phones to read: a
            // command's has nothing to look up.
            Occasion::Notice(notice) => (None, None, self.about.as_ref().map(|_| notice.clone())),
            Occasion::Question | Occasion::SignIn => (None, None, None),
        };
        PushEvent::new(
            self.occasion.kind(),
            self.event_id.clone(),
            self.about.as_ref().map(|subject| subject.key.clone()),
            approval,
            reply,
            notice,
        )
    }

    /// The agent's provider, if it has one.
    #[must_use]
    pub fn provider(&self) -> Option<&str> {
        self.about.as_ref()?.provider.as_deref()
    }
}

#[cfg(test)]
#[path = "alerts_tests.rs"]
mod tests;
