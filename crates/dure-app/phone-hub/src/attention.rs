//! Which agent states alert the person, of which kind and under which id
//! (#1246 S3): the episode rule a hub's own watch runs, the same rule the
//! desktop runs (`src/lib/agents/agentAttentionWatch.ts`), over one table of
//! vectors (`testdata/host-readings-v1.json`) that also pins what a row shows
//! (`row_state`).
//!
//! The rule reads one agent's state as its Host reports it, with what was
//! already heard of that agent. It keys on the Host's ids, not on a change it
//! saw: a watch that reads every few seconds would miss an approval whose
//! "working" moment fell between two readings.

use hmux_session_protocol::{
    AgentInputReason, AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentStartupGate,
};
use serde::{Deserialize, Deserializer};

/// How many waits of one epoch are remembered as heard, the newest.
pub const HEARD_WAITS: usize = 8;

/// What the rule reads of one agent's state, in the Host's own shape
/// (`AgentRuntimeStateProjection`): a probe receipt's runtime state or a
/// projection reads into it as it is. A chat agent's conversation is read in
/// the same shape, with `<interaction session>:<timeline epoch>` as its epoch.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Reading {
    /// The Host's terminal epoch: a new Host is a new epoch, whose ids and
    /// counts start again.
    pub terminal_epoch: String,
    pub lifecycle: AgentRuntimeLifecycle,
    pub activity: AgentRuntimeActivity,
    pub attention: AgentRuntimeAttention,
    /// The Host's id of the request the agent waits on. A new request is a
    /// new id.
    #[serde(default)]
    pub attention_id: Option<String>,
    /// The prompt the provider is stopped at, such as its sign-in.
    #[serde(default)]
    pub startup_gate: Option<AgentStartupGate>,
    /// How many turns the agent finished in this epoch.
    #[serde(default, with = "hmux_session_protocol::json_u64")]
    pub turn_completed_count: u64,
    /// Beside `working`: the provider's turn ended, and only background work
    /// it started runs or is scheduled.
    #[serde(default)]
    pub background_work: bool,
    /// Why the Host itself waits on the person, beside `input_required`.
    #[serde(default)]
    pub input_reason: Option<AgentInputReason>,
    /// The messages the person's unsent text holds back, while it holds any.
    /// One the rule cannot read is absent, as the desktop reads it
    /// (`parseHeldPrompts`), so it never costs the reading.
    #[serde(default, deserialize_with = "readable")]
    pub held_prompts: Option<HeldPrompts>,
}

/// `held_prompts` when it reads, otherwise absent.
fn readable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<HeldPrompts>, D::Error> {
    Ok(Option::<serde_json::Value>::deserialize(deserializer)?
        .and_then(|value| serde_json::from_value(value).ok()))
}

/// How many messages the person's unsent text holds back: what a row reads
/// of the Host's `HeldAgentPromptsProjection`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HeldPrompts {
    #[serde(with = "hmux_session_protocol::json_u64")]
    pub count: u64,
}

/// What was already heard of one agent in one epoch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    pub epoch: String,
    /// The turn count heard.
    pub turns: u64,
    /// The waits heard, by attention id, the newest last.
    pub waits: Vec<String>,
}

/// What an episode tells the person.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EpisodeKind {
    /// An approval, or a failed turn.
    Approval,
    Question,
    SignIn,
    TurnFinished,
}

/// One thing to tell the person about an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Episode {
    pub kind: EpisodeKind,
    /// `attention:<attention id>` or `turn:<count>`: with the agent and the
    /// epoch, the episode's id.
    pub id: String,
}

impl Episode {
    /// The event id the alert goes out under, as the desktop names it:
    /// `<agent>:<epoch>:<id>`, where `agent` is `hmux:<session id>` for a
    /// terminal agent and a chat agent alike.
    #[must_use]
    pub fn event_id(&self, agent: &str, epoch: &str) -> String {
        format!("{agent}:{epoch}:{}", self.id)
    }
}

/// The episode `reading` is due to tell, if any, and what is heard once it
/// was told.
///
/// - A wait is due when the agent runs, waits on a person, and its attention
///   id was not heard in this epoch.
/// - A finished turn is due when the turn count is above the count heard in
///   this epoch.
/// - One episode a reading: when a wait is due, the finished turn is heard
///   with it and not told.
/// - A new epoch starts with nothing heard.
///
/// The caller keeps the returned [`Heard`] only once the episode was dealt
/// with, so one that did not reach the person is due again.
#[must_use]
pub fn due(reading: &Reading, heard: Option<&Heard>) -> (Option<Episode>, Heard) {
    let mut heard = match heard {
        Some(heard) if heard.epoch == reading.terminal_epoch => heard.clone(),
        _ => Heard {
            epoch: reading.terminal_epoch.clone(),
            ..Heard::default()
        },
    };
    if reading.lifecycle != AgentRuntimeLifecycle::Running {
        return (None, heard);
    }
    let wait = reading
        .attention_id
        .as_ref()
        .filter(|id| !heard.waits.contains(id))
        .and_then(|id| {
            let kind = match reading.attention {
                AgentRuntimeAttention::None => return None,
                AgentRuntimeAttention::ApprovalRequired | AgentRuntimeAttention::Error => {
                    EpisodeKind::Approval
                }
                AgentRuntimeAttention::InputRequired
                    if reading.startup_gate == Some(AgentStartupGate::Login) =>
                {
                    EpisodeKind::SignIn
                }
                AgentRuntimeAttention::InputRequired => EpisodeKind::Question,
            };
            Some((kind, id.clone()))
        });
    let finished = reading.turn_completed_count > heard.turns;
    heard.turns = heard.turns.max(reading.turn_completed_count);
    if let Some((kind, id)) = wait {
        heard.waits.push(id.clone());
        if heard.waits.len() > HEARD_WAITS {
            heard.waits.remove(0);
        }
        let episode = Episode {
            kind,
            id: format!("attention:{id}"),
        };
        return (Some(episode), heard);
    }
    let episode = finished.then(|| Episode {
        kind: EpisodeKind::TurnFinished,
        id: format!("turn:{}", reading.turn_completed_count),
    });
    (episode, heard)
}

#[cfg(test)]
#[path = "attention_tests.rs"]
mod tests;
