//! A schedule's prompt for an agent that exists (#3508). Each occurrence
//! hands the prompt to the agent's inbox ([`crate::agent_inbox`]), which owns
//! how a Message reaches a conversation or a terminal: a hibernated
//! conversation wakes for it, and nothing answers an open question. The
//! prompt takes a turn of its own ([`Hearing::NextTurn`]) and is never sent
//! on top of a running one. While the agent works, waits on its person or is
//! stopped at its account, a usage limit or a sign-in, the occurrence keeps
//! the prompt and stays pending, and a later one of its schedule is merged
//! into it ([`MERGED`]) rather than left to wait beside it. An agent that
//! was ended or removed takes no prompt again, and a schedule never starts
//! one (#3249): the schedule is turned off, and the occurrence says why.
use dure_app::{ScheduleAgentPromptV1, ScheduleOccurrenceRecordV2};
use sha2::{Digest, Sha256};

use super::target::{AGENT_ENDED, AGENT_NOT_FOUND, takes_prompts};
use super::{Execution, turn_off};
use crate::agent_inbox::{AgentInbox, Handed, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::{ServiceState, now_ms};

/// Why an occurrence sent nothing: an earlier prompt of its schedule still
/// waited for the agent's turn, and stands for this one too.
pub(crate) const MERGED: &str = "schedule_prompt_merged";

/// The prompt was withdrawn from the agent's queue before a turn took it: by
/// the person, or by the agent's move into its terminal.
const WITHDRAWN: &str = "schedule_prompt_withdrawn";

/// Where one occurrence's prompt stands.
enum Prompt {
    /// The agent can't take it yet, or its runtime has to start for it.
    Waits,
    /// A turn took it, or the agent's terminal has it.
    Taken,
    /// Its agent takes no prompt again.
    Ended(&'static str),
    Withdrawn,
}

/// Sends one occurrence's prompt, or finds where it stands since it was
/// handed on: each call hands it on under the same IDs, which the inbox
/// takes once.
pub(super) async fn send(
    state: &ServiceState,
    occurrence: ScheduleOccurrenceRecordV2,
    prompt: ScheduleAgentPromptV1,
    observed_at_ms: i64,
) -> Execution {
    let ids = message_ids(&occurrence.idempotency_key);
    let sent_as = ids.input_id.clone();
    let (sent, why_not) = match hand(state, &occurrence, &prompt, ids).await {
        Prompt::Waits => return Execution::Waits,
        Prompt::Taken => (Some(sent_as.as_str()), None),
        Prompt::Withdrawn => (None, Some(WITHDRAWN)),
        Prompt::Ended(why) => {
            // Before the occurrence is over, so that it stays pending where
            // its schedule can't be turned off now. Its later time is how a
            // client tells why the schedule is off.
            if stop_sending(state, &occurrence, &prompt, &sent_as)
                .await
                .is_err()
            {
                return Execution::Waits;
            }
            (None, Some(why))
        }
    };
    let at_ms = now_ms().unwrap_or(observed_at_ms);
    let key = &occurrence.idempotency_key;
    let _ = state
        .store
        .finish_schedule_launch(key, sent, why_not, at_ms)
        .await;
    Execution::Finished
}

async fn hand(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
    prompt: &ScheduleAgentPromptV1,
    ids: InboxMessageIds,
) -> Prompt {
    if let Err(refusal) = takes_prompts(state, &prompt.agent_id).await {
        return match refusal.code.as_str() {
            AGENT_NOT_FOUND => Prompt::Ended(AGENT_NOT_FOUND),
            AGENT_ENDED => Prompt::Ended(AGENT_ENDED),
            // Its state can't be read now.
            _ => Prompt::Waits,
        };
    }
    let recipient = ChildParent::Agent {
        agent_id: prompt.agent_id.clone(),
        session: None,
    };
    // Changing runtime, or its Host is silent: the next tick asks again, and
    // says so if it ended meanwhile.
    let Ok(Some(inbox)) = AgentInbox::of(state, &recipient).await else {
        return Prompt::Waits;
    };
    let schedule = state.store.schedule(&occurrence.schedule_id).await;
    let title = match schedule {
        Ok(Some(schedule)) => format!("Scheduled: {}", schedule.name),
        _ => "Scheduled prompt".to_owned(),
    };
    let message = InboxMessage {
        ids,
        title,
        markdown: prompt.prompt.clone(),
        from: None,
        hearing: Hearing::NextTurn,
        chat_notice: None,
    };
    match inbox.hand(state, message).await {
        Ok(Handed::Taken) => Prompt::Taken,
        Ok(Handed::Withdrawn) => Prompt::Withdrawn,
        // Its runtime has to start, or it can't start a turn of its own now.
        Ok(Handed::Waits) | Err(_) => Prompt::Waits,
    }
}

/// Turns off the schedule whose agent takes no prompt again, unless an edit
/// since this occurrence sends its prompt elsewhere.
async fn stop_sending(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
    prompt: &ScheduleAgentPromptV1,
    sent_as: &str,
) -> Result<(), String> {
    let schedule = state.store.schedule(&occurrence.schedule_id).await;
    let schedule = schedule.map_err(|_| "schedule_store_unavailable".to_string())?;
    let sends_here = |schedule: &dure_app::ScheduleRecordV1| {
        let now = schedule.target.agent_prompt();
        now.is_some_and(|now| now.agent_id == prompt.agent_id)
    };
    match schedule.filter(sends_here) {
        Some(schedule) => turn_off(state, schedule, &format!("agent-ended:{sent_as}")).await,
        None => Ok(()),
    }
}

/// The IDs one occurrence's prompt takes in each kind of inbox. The same
/// occurrence always maps to the same IDs, which are its idempotency keys;
/// the conversation's is also what the occurrence records as sent.
fn message_ids(occurrence_key: &str) -> InboxMessageIds {
    let digest = Sha256::digest(occurrence_key.as_bytes());
    let digest: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    InboxMessageIds {
        interaction_id: format!("message.schedule-prompt.{digest}"),
        input_id: format!("schedule-prompt-{digest}"),
    }
}
