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
    AgentStartupGate,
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

/// A row's state word, as the catalog spells it. Only words every phone
/// knows: a sign-out travels as `input` with [`Shows::signed_out`].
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
    /// Beside `connecting`: recovery is moving the expired sign-in to
    /// another account, so nobody is called.
    pub switching_account: bool,
    /// The Host waits on a dialog in the agent's terminal.
    pub terminal_dialog: bool,
    /// How many messages the person's unsent text holds back.
    pub held_prompts: Option<u64>,
}

/// What a row shows of `reading`. `sign_out` is recovery's move with how
/// long this sign-out has been seen, in milliseconds (0 when just seen).
#[must_use]
pub fn shows(reading: &Reading, sign_out: Option<(&SignOutMove, u64)>) -> Shows {
    let moving = recovery_moves(reading, sign_out);
    let state = match reading.lifecycle {
        AgentRuntimeLifecycle::Exited => State::Exited,
        AgentRuntimeLifecycle::Starting => State::Connecting,
        AgentRuntimeLifecycle::Running if moving => State::Connecting,
        AgentRuntimeLifecycle::Running => activity_state(reading),
    };
    let held = host_wait(reading);
    Shows {
        display_state: match state {
            State::Working => RowState::Working,
            State::Waiting => RowState::Waiting,
            State::Connecting => RowState::Connecting,
            State::Exited => RowState::Exited,
            State::Error => RowState::Error,
            State::Input | State::SignedOut => RowState::Input,
            State::Blocked => RowState::Blocked,
        },
        signed_out: state == State::SignedOut,
        switching_account: moving,
        terminal_dialog: held == Some(HostWait::TerminalDialog),
        held_prompts: match held {
            Some(HostWait::HeldPrompts(count)) => Some(count),
            _ => None,
        },
    }
}

/// Whether a turn started or ended between `before` and `now`: the time a
/// row is dated by. A first reading, or one of a new Host generation, is no
/// turn: it began before anyone read it (`hostTurnMoved`). The caller passes
/// readings in the Host's order, as the desktop keeps only a newer revision
/// before it asks.
#[must_use]
pub fn turn_moved(before: Option<&Reading>, now: &Reading) -> bool {
    let Some(before) = before.filter(|before| before.terminal_epoch == now.terminal_epoch) else {
        return false;
    };
    (now.activity == AgentRuntimeActivity::Working
        && before.activity != AgentRuntimeActivity::Working)
        || now.turn_completed_count > before.turn_completed_count
}

/// The desktop's display state, before the catalog spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Working,
    Waiting,
    Connecting,
    Exited,
    Error,
    Input,
    SignedOut,
    Blocked,
}

/// What a running Host's activity and attention stand for
/// (`hostActivityDisplayState`). A wait for a person outranks activity.
fn activity_state(reading: &Reading) -> State {
    match reading.attention {
        AgentRuntimeAttention::Error => State::Error,
        AgentRuntimeAttention::InputRequired
            if reading.startup_gate == Some(AgentStartupGate::Login) =>
        {
            State::SignedOut
        }
        AgentRuntimeAttention::InputRequired => State::Input,
        AgentRuntimeAttention::ApprovalRequired => State::Blocked,
        AgentRuntimeAttention::None => match reading.activity {
            AgentRuntimeActivity::Working => State::Working,
            AgentRuntimeActivity::Waiting => State::Waiting,
        },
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

/// The sign-out episode `reading` shows, by its attention id: a running
/// Host waiting at the provider's sign-in (`signOutSighting`). With the
/// reading's terminal epoch it names the episode a grace is counted from.
#[must_use]
pub fn signs_out(reading: &Reading) -> Option<&str> {
    (reading.lifecycle == AgentRuntimeLifecycle::Running
        && activity_state(reading) == State::SignedOut)
        .then_some(reading.attention_id.as_deref())
        .flatten()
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
        Some(AgentInputReason::TerminalDialog) => Some(HostWait::TerminalDialog),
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
