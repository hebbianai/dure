//! What a terminal agent's row shows from its Host's reading (#1246 S4): the
//! state word, the flags beside it, and whether a turn moved since the
//! reading before. It is what the desktop's screen publishes for an agent it
//! observes (`src/lib/hub/sessionPresentation.ts`), so a hub that reads the
//! Host itself shows the row alike. One table of vectors
//! (`testdata/host-readings-v1.json`) pins this rule and the desktop's
//! (`src/lib/agents/hostReadings.test.ts`).
//!
//! It reads only what a Host reports and what the backend's recovery records.
//! What only a screen knows (a pane it cannot observe, the provider's own
//! time, the last prompt) is not here, and a hub without a reading shows no
//! state at all.

use crate::attention::Reading;
use hmux_session_protocol::{
    AgentInputReason, AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentStartupGate, AgentTurnFailure,
};
use serde::Deserialize;

/// How long a sign-out recovery lists but has not taken still reads as
/// moving, as the desktop counts it (`SIGN_OUT_RECOVERY_GRACE_MS`). Past it,
/// nothing moves the agent and the sign-out waits for a person.
pub const SIGN_OUT_RECOVERY_GRACE_MS: u64 = 45_000;

/// Where the backend's recovery moves an expired sign-in to another account,
/// as its record names it: the terminal it watches, the sign-out its attempt
/// took, and the one its last attempt stopped on.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SignOutMove {
    pub terminal_epoch: String,
    #[serde(default)]
    pub moving_attention_id: Option<String>,
    #[serde(default)]
    pub stopped_attention_id: Option<String>,
}

/// The usage limit the backend lists a terminal agent at (`limitsReached`,
/// `AgentLimitReachedV1`): the episode of its Host the limit began, and when
/// it resets, in Unix milliseconds.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LimitReached {
    pub terminal_epoch: String,
    pub attention_id: String,
    pub resets_at_ms: u64,
}

/// The error recovery was last done with, by its terminal and attention id.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FaultOver {
    pub terminal_epoch: String,
    pub attention_id: String,
    /// The agent was just told to go on, and its turn has yet to start.
    /// Otherwise nothing goes on after the error by itself: also when the
    /// person left the agent stopped there, which stays an error as on the
    /// desktop, though it alerts nobody.
    pub went_on: bool,
}

/// What recovery says of a failed turn, where it goes on by itself after a
/// fault that passes (#4529).
#[derive(Clone, Copy, Debug)]
pub enum Fault<'a> {
    /// It waits to go on after one.
    Waits,
    /// It does not, or not yet.
    Recorded {
        over: Option<&'a FaultOver>,
        /// How long the error has been seen, in milliseconds.
        age_ms: u64,
    },
}

/// A row's state word, as the catalog spells it. Only words every phone
/// knows: a sign-out travels as `input` with [`Shows::signed_out`], and a
/// usage-limit stop travels as `error` with [`Shows::at_limit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Working,
    Waiting,
    Connecting,
    Exited,
    Error,
    Input,
    Blocked,
}

impl RowState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Connecting => "connecting",
            Self::Exited => "exited",
            Self::Error => "error",
            Self::Input => "input",
            Self::Blocked => "blocked",
        }
    }
}

/// What a row shows of one reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shows {
    pub display_state: RowState,
    /// Beside `input`: the wait is the provider's sign-in.
    pub signed_out: bool,
    /// Beside `error`: a usage or rate limit stopped the last turn (#4724).
    pub at_limit: bool,
    /// Beside `connecting`: recovery is moving the expired sign-in to
    /// another account, so nobody is called.
    pub switching_account: bool,
    /// The Host waits on a dialog in the agent's terminal.
    pub terminal_dialog: bool,
    /// How many messages the person's unsent text holds back.
    pub held_prompts: Option<u64>,
    /// Beside `error`: when the usage limit it stands at resets.
    pub limit_resets_at_ms: Option<u64>,
}

impl Shows {
    /// What the row shows once the backend lists the agent at `limit`: while
    /// `reading` stands at that very episode and the reset is ahead of
    /// `now_ms`, the limit stopped it. A failed turn then says its reset.
    /// Claude's own limit dialog says the same, as an error, which a phone
    /// already out reads too, and not as a dialog (#4708). Any other wait
    /// stays as it is (`matchedLimitResetMs`).
    #[must_use]
    pub fn at_limit(self, reading: &Reading, limit: Option<&LimitReached>, now_ms: u64) -> Self {
        let dialog = reading.attention == AgentRuntimeAttention::InputRequired
            && reading.input_reason == Some(AgentInputReason::TerminalDialog);
        // One that recovery moves or continues says that instead.
        let stands = matches!(self.display_state, RowState::Error | RowState::Input);
        let reached = limit.filter(|limit| {
            stands
                && reading.lifecycle == AgentRuntimeLifecycle::Running
                && (reading.attention == AgentRuntimeAttention::Error || dialog)
                && reading.terminal_epoch == limit.terminal_epoch
                && reading.attention_id.as_ref() == Some(&limit.attention_id)
                && limit.resets_at_ms > now_ms
        });
        match reached {
            Some(limit) => Self {
                display_state: RowState::Error,
                at_limit: true,
                terminal_dialog: false,
                limit_resets_at_ms: Some(limit.resets_at_ms),
                ..self
            },
            None => self,
        }
    }
}

/// What a row shows of `reading`. `sign_out` is recovery's move with how
/// long this sign-out has been seen, in milliseconds (0 when just seen).
/// `fault` is what recovery says of a failed turn; none where it repairs no
/// faults, or could not be read.
#[must_use]
pub fn shows(
    reading: &Reading,
    sign_out: Option<(&SignOutMove, u64)>,
    fault: Option<Fault<'_>>,
) -> Shows {
    let moving = recovery_moves(reading, sign_out);
    let state = match reading.lifecycle {
        AgentRuntimeLifecycle::Exited => State::Exited,
        AgentRuntimeLifecycle::Starting => State::Connecting,
        AgentRuntimeLifecycle::Running if moving => State::Connecting,
        AgentRuntimeLifecycle::Running if fault_held(reading, fault) => State::Waiting,
        AgentRuntimeLifecycle::Running => activity_state(reading),
    };
    let held = host_wait(reading);
    Shows {
        display_state: match state {
            State::Working => RowState::Working,
            State::Waiting => RowState::Waiting,
            State::Connecting => RowState::Connecting,
            State::Exited => RowState::Exited,
            State::Error | State::Limit => RowState::Error,
            State::Input | State::SignedOut => RowState::Input,
            State::Blocked => RowState::Blocked,
        },
        signed_out: state == State::SignedOut,
        at_limit: state == State::Limit,
        switching_account: moving,
        terminal_dialog: held == Some(HostWait::TerminalDialog),
        held_prompts: match held {
            Some(HostWait::HeldPrompts(count)) => Some(count),
            _ => None,
        },
        limit_resets_at_ms: None,
    }
}

/// Whether a turn started or ended between `before` and `now`: the time a
/// row is dated by; a turn that leaves work raises no count, but only its end
/// grants `background_work`. A first reading, or one of a new Host generation,
/// is no turn: it began before anyone read it (`hostTurnMoved`). The caller
/// passes readings in the Host's order, as the desktop keeps only a newer
/// revision before it asks.
#[must_use]
pub fn turn_moved(before: Option<&Reading>, now: &Reading) -> bool {
    let Some(before) = before.filter(|before| before.terminal_epoch == now.terminal_epoch) else {
        return false;
    };
    (turn_runs(now) && !turn_runs(before))
        || (now.background_work && !before.background_work)
        || now.turn_completed_count > before.turn_completed_count
}

/// Whether the provider's turn runs, not only work a finished turn left (`hostTurnRuns`).
#[must_use]
pub fn turn_runs(reading: &Reading) -> bool {
    reading.activity == AgentRuntimeActivity::Working && !reading.background_work
}

/// What the backend's feed says one chat agent is doing, as it sends it
/// (`AgentActivityV1` in the control plane, `DureAgentActivityV1` on the
/// desktop). A chat agent has no Host: this is its reading.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatActivity {
    pub interaction_session_id: String,
    pub timeline_epoch: String,
    pub lifecycle: AgentRuntimeLifecycle,
    /// `working`, or anything else for waiting.
    pub activity: String,
    /// `approval_required`, `input_required`, `error`, or anything else for
    /// none.
    pub attention: String,
    #[serde(default)]
    pub attention_id: Option<String>,
    /// When the request it waits on began, in Unix milliseconds, where the
    /// reader knows it.
    #[serde(default)]
    pub attention_since_ms: Option<u64>,
    #[serde(default)]
    pub compacting_since_ms: Option<u64>,
    /// The row of the newest finished turn, as a decimal.
    pub turn_completed_sequence: String,
    /// Whether the backend doesn't know how the agent's last turn in a cloud
    /// ended (#4607), where the reader reads it.
    #[serde(default)]
    pub cloud_turn_unconfirmed: bool,
    /// The same cause as the desktop's activity feed, without provider text.
    #[serde(default)]
    pub turn_failure: Option<dure_hub_protocol::catalog::SessionTurnFailure>,
    /// Beside `attention: "error"`: a usage or rate limit stopped the last
    /// turn (#4724).
    #[serde(default)]
    pub at_limit: bool,
}

/// The name of a chat agent's turn count, as the desktop gives it
/// (`structuredAgentHmuxState`): its conversation and that conversation's
/// timeline.
#[must_use]
pub fn chat_count(interaction_session_id: &str, timeline_epoch: &str) -> String {
    format!("{interaction_session_id}:{timeline_epoch}")
}

/// The Host reading a chat agent's activity stands for, as the desktop maps
/// it (`structuredAgentHmuxState`): its generation is its conversation's
/// timeline, and its finished turns count by the row of the newest one. A
/// chat agent has no sign-in gate, Host reason or held messages.
#[must_use]
pub fn chat_reading(activity: &ChatActivity) -> Reading {
    let attention = match activity.attention.as_str() {
        "approval_required" => AgentRuntimeAttention::ApprovalRequired,
        "input_required" => AgentRuntimeAttention::InputRequired,
        "error" => AgentRuntimeAttention::Error,
        _ => AgentRuntimeAttention::None,
    };
    Reading {
        terminal_epoch: chat_count(&activity.interaction_session_id, &activity.timeline_epoch),
        lifecycle: activity.lifecycle,
        attention,
        attention_id: activity.attention_id.clone(),
        attention_since_unix_ms: activity.attention_since_ms,
        compacting_since_unix_ms: activity.compacting_since_ms,
        startup_gate: None,
        turn_completed_count: activity.turn_completed_sequence.parse().unwrap_or(0),
        last_turn_by_person: false,
        activity: match activity.activity.as_str() {
            "working" => AgentRuntimeActivity::Working,
            _ => AgentRuntimeActivity::Waiting,
        },
        background_work: false,
        input_reason: None,
        held_prompts: None,
        turn_failure: (activity.at_limit && attention == AgentRuntimeAttention::Error)
            .then_some(AgentTurnFailure::UsageLimit),
    }
}

/// One committed row of a chat agent's timeline, as far as its activity
/// time reads it: what kind of row it is, a lifecycle row's state, and when
/// it was written.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TimelineMark {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub state: Option<String>,
    pub created_at_ms: i64,
}

/// When a chat agent's row was last active, from its timeline's committed
/// rows (`observedConversationActivity` on the desktop): the newest row
/// that marks activity, which is every row but a provider's evidence, a
/// history boundary, and a lifecycle row other than a turn's. The desktop
/// also counts text still streaming and requests still open, and reads its
/// page whenever it changes; the hub reads only what was committed, when an
/// agent's activity changes. So its time can trail the desktop's while a
/// turn runs, or after a row that changes no state, but it is never later
/// than the desktop's.
#[must_use]
pub fn chat_activity_at(rows: &[TimelineMark]) -> Option<u64> {
    rows.iter()
        .filter(|row| match row.kind.as_str() {
            "provider_evidence" | "history_boundary" => false,
            "lifecycle" => row
                .state
                .as_deref()
                .is_some_and(|state| state.starts_with("turn_")),
            _ => true,
        })
        .map(|row| u64::try_from(row.created_at_ms).unwrap_or(0))
        .max()
}

/// The desktop's display state, before the catalog spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Working,
    Waiting,
    Connecting,
    Exited,
    Error,
    Limit,
    Input,
    SignedOut,
    Blocked,
}

/// What a running Host's activity and attention stand for
/// (`hostActivityDisplayState`). A wait for a person outranks activity.
fn activity_state(reading: &Reading) -> State {
    match reading.attention {
        AgentRuntimeAttention::Error
            if reading
                .turn_failure
                .is_some_and(AgentTurnFailure::is_provider_limit) =>
        {
            State::Limit
        }
        AgentRuntimeAttention::Error => State::Error,
        AgentRuntimeAttention::InputRequired
            if reading.startup_gate == Some(AgentStartupGate::Login) =>
        {
            State::SignedOut
        }
        AgentRuntimeAttention::InputRequired => State::Input,
        AgentRuntimeAttention::ApprovalRequired => State::Blocked,
        AgentRuntimeAttention::None if turn_runs(reading) => State::Working,
        AgentRuntimeAttention::None => State::Waiting,
    }
}

/// Whether recovery is moving this reading's sign-out (`signOutRecovery`):
/// a running sign-out in the terminal recovery watches, not the one its last
/// attempt stopped on, and either the one its attempt took or, within the
/// grace, one it lists but has not taken yet. `sign_out` is as for
/// [`shows`]. Nobody is called for a sign-out it moves.
#[must_use]
pub fn recovery_moves(reading: &Reading, sign_out: Option<(&SignOutMove, u64)>) -> bool {
    let (Some((move_, age_ms)), Some(id)) = (sign_out, signs_out(reading)) else {
        return false;
    };
    reading.terminal_epoch == move_.terminal_epoch
        && move_.stopped_attention_id.as_deref() != Some(id)
        && (move_.moving_attention_id.as_deref() == Some(id) || age_ms < SIGN_OUT_RECOVERY_GRACE_MS)
}

/// Whether a running agent's error calls nobody yet (`faultHeld`): recovery
/// waits to go on after it, just told the agent to, or has not said yet, for
/// the grace a sign-out gets too, whether it does.
fn fault_held(reading: &Reading, fault: Option<Fault<'_>>) -> bool {
    if reading.attention != AgentRuntimeAttention::Error {
        return false;
    }
    match fault {
        None => false,
        Some(Fault::Waits) => true,
        Some(Fault::Recorded { over, age_ms }) => {
            let over = over.filter(|over| {
                over.terminal_epoch == reading.terminal_epoch
                    && Some(over.attention_id.as_str()) == reading.attention_id.as_deref()
            });
            // Without an attention id nothing counts how long it is shown.
            reading.attention_id.is_some()
                && reading.turn_failure == Some(AgentTurnFailure::ProviderError)
                && over.map_or(age_ms < SIGN_OUT_RECOVERY_GRACE_MS, |over| over.went_on)
        }
    }
}

/// The sign-out episode `reading` shows, by its attention id: a running
/// Host waiting at the provider's sign-in (`signOutSighting`). With the
/// reading's terminal epoch it names the episode a grace is counted from.
#[must_use]
pub fn signs_out(reading: &Reading) -> Option<&str> {
    waits_on(reading).filter(|_| activity_state(reading) == State::SignedOut)
}

/// The wait a running Host shows, by its attention id. With the reading's
/// terminal epoch it names one wait.
#[must_use]
pub fn waits_on(reading: &Reading) -> Option<&str> {
    (reading.lifecycle == AgentRuntimeLifecycle::Running
        && reading.attention != AgentRuntimeAttention::None)
        .then_some(reading.attention_id.as_deref())
        .flatten()
}

/// Whether the agent takes no message now, unless it rests: it exited, or
/// stands at an error or its sign-in (`LEAD_CANNOT_ANSWER` in
/// `src/lib/agents/needsPerson.ts`).
#[must_use]
pub fn takes_no_message(reading: &Reading) -> bool {
    match reading.lifecycle {
        AgentRuntimeLifecycle::Exited => true,
        AgentRuntimeLifecycle::Starting => false,
        AgentRuntimeLifecycle::Running => {
            matches!(
                activity_state(reading),
                State::Error | State::Limit | State::SignedOut
            )
        }
    }
}

/// The wait a running Host raised itself (`hostWaitOf`): a reason only
/// beside `input_required` (`parseInputReason`), and the held messages' only
/// beside the messages it counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostWait {
    TerminalDialog,
    HeldPrompts(u64),
}

fn host_wait(reading: &Reading) -> Option<HostWait> {
    if reading.lifecycle != AgentRuntimeLifecycle::Running
        || reading.attention != AgentRuntimeAttention::InputRequired
    {
        return None;
    }
    match reading.input_reason {
        // `terminalDialog` stands for all three: Claude's one-time question
        // and whatever holds up a silent start are in that terminal as well,
        // answered there and not with a reply.
        Some(
            AgentInputReason::TerminalDialog
            | AgentInputReason::FirstRunPrompt
            | AgentInputReason::StartHeld,
        ) => Some(HostWait::TerminalDialog),
        Some(AgentInputReason::HeldPrompts) => reading
            .held_prompts
            .as_ref()
            .map(|held| HostWait::HeldPrompts(held.count)),
        _ => None,
    }
}

#[cfg(test)]
#[path = "row_state_tests.rs"]
pub(crate) mod tests;
