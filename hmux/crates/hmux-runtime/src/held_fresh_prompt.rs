//! A fresh agent's first prompt that its sender left with the Host
//! (`hold_until_admitted`).
//!
//! A sender waits a bounded time for the agent's start to converge. When the
//! start is still converging at the end of that wait (the provider has not
//! reported itself ready, a dialog the program reports open or a startup gate
//! holds the keys), the Host keeps the prompt instead of refusing it, answers
//! the sender that it is held, and writes it itself once the start converges.
//! The write goes through the same admission and serialized PTY input as the
//! sender's own (`apply_pty_input`), so it is written at most once, never into
//! a dialog, and never over the person's own input: the first final refusal,
//! such as the person's input, a failed start or the provider's exit, drops it
//! unwritten.
//!
//! One prompt is held at a time. The same prompt sent again while it is held
//! is answered as held too; another prompt is refused, as the fresh prompt's
//! one-shot authority is the held one's.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hmux_host::terminal_replay::{AgentPromptAdmission, AgentPromptKey};

use crate::controller_input_effect::ControllerInputEffect;
use crate::pty_input::{InputAdmission, PtyInput, apply_pty_input};

use super::{ServerState, lock};

/// How long one pass of the held prompt's wait lasts before it reads the
/// Host again. Every admission change wakes it sooner; this only bounds the
/// deadline arithmetic of a wait that may last as long as the session.
const HELD_PROMPT_PASS: Duration = Duration::from_secs(10 * 60);

/// The prompt the Host holds for the agent's start, by its text.
#[derive(Default)]
pub(crate) struct HeldFreshPrompt {
    held: Mutex<Option<AgentPromptKey>>,
}

/// What asking to hold a prompt found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HoldClaim {
    /// Nothing was held: this prompt is now, and its writer must start.
    Started,
    /// This same prompt is already held, and its writer runs.
    AlreadyHeld,
    /// Another prompt is held.
    Taken,
}

impl HeldFreshPrompt {
    pub(crate) fn claim(&self, key: AgentPromptKey) -> HoldClaim {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match *held {
            None => {
                *held = Some(key);
                HoldClaim::Started
            }
            Some(current) if current == key => HoldClaim::AlreadyHeld,
            Some(_) => HoldClaim::Taken,
        }
    }

    fn release(&self) {
        *self
            .held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

/// Starts the writer of a prompt `HeldFreshPrompt::claim` just started to
/// hold. It waits for the agent's start and writes the prompt through the
/// sender's own admission, without the sender's deadline, then lets the hold
/// go. When the writer cannot start, the hold is let go at once and the error
/// is returned, so the sender is told the prompt was not written.
pub(crate) fn start_writer(
    state: &Arc<ServerState>,
    intent: terminal_state_protocol::InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
) -> std::io::Result<()> {
    let writer_state = Arc::clone(state);
    let admission = admission.for_held_write(HELD_PROMPT_PASS);
    let spawned = std::thread::Builder::new()
        .name("hmux-held-fresh-prompt".into())
        .spawn(move || {
            write_once_admitted(&writer_state, &intent, input_effect, &admission);
            writer_state.held_fresh_prompt.release();
        });
    if spawned.is_err() {
        state.held_fresh_prompt.release();
    }
    spawned.map(drop)
}

/// Writes the held prompt once the Host admits it, or stops at the first
/// final refusal or a failed write. A pass that ran out while the start is
/// still converging waits again.
fn write_once_admitted(
    state: &ServerState,
    intent: &terminal_state_protocol::InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
) {
    loop {
        let Ok(application) = apply_pty_input(
            state,
            PtyInput::Structured(intent),
            input_effect,
            admission.clone(),
            None,
            None,
        ) else {
            return;
        };
        if application.outcome.is_written() || !start_still_converging(state, admission) {
            return;
        }
    }
}

fn start_still_converging(state: &ServerState, admission: &InputAdmission) -> bool {
    if super::pty_input::host_exiting(state) {
        return false;
    }
    lock(&state.host).is_ok_and(|host| {
        matches!(
            admission.host_readiness(&host, &state.fence),
            Ok(AgentPromptAdmission::Pending)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_prompt_is_held_at_a_time_and_its_repeat_finds_it_held() {
        let held = HeldFreshPrompt::default();
        let brief = AgentPromptKey::of(b"the brief");
        assert_eq!(held.claim(brief), HoldClaim::Started);
        assert_eq!(held.claim(brief), HoldClaim::AlreadyHeld);
        assert_eq!(
            held.claim(AgentPromptKey::of(b"another brief")),
            HoldClaim::Taken
        );
        held.release();
        assert_eq!(
            held.claim(AgentPromptKey::of(b"another brief")),
            HoldClaim::Started
        );
    }
}
