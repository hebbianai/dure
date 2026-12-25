//! A schedule's prompt for an agent that exists (#3508). Each occurrence
//! hands the prompt to the agent's inbox ([`crate::agent_inbox`]), which owns
//! how a Message reaches a conversation or a terminal: a hibernated
//! conversation wakes for it, and nothing answers an open question. The
//! prompt takes a turn of its own ([`Hearing::NextTurn`]) and is never sent
//! on top of a running one. While the agent works, waits on its person or is
//! stopped at its account, a usage limit or a sign-in, the occurrence keeps
//! the prompt and stays pending, and a later one of its schedule is merged
//! into it ([`MERGED`]) rather than left to wait beside it. It waits only
//! while its schedule asks for it ([`OUTDATED`]). An agent that was ended or
//! removed takes no prompt again, and a schedule never starts one (#3249):
//! the schedule is turned off, and the occurrence says why.
use dure_app::{
    ScheduleAgentPromptV1, ScheduleOccurrenceRecordV2, ScheduleRecordV1, ScheduleTriggerV1,
};
use sha2::{Digest, Sha256};

use super::target::{AGENT_ENDED, AGENT_NOT_FOUND, takes_prompts};
use super::{Execution, turn_off};
use crate::agent_inbox::{self, AgentInbox, Handed, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::{ServiceState, now_ms};

/// Why an occurrence sent nothing: an earlier prompt of its schedule still
/// waited for the agent's turn, and stands for this one too.
pub(crate) const MERGED: &str = "schedule_prompt_merged";

/// The person withdrew the prompt from the agent's queue before a turn took
/// it.
const WITHDRAWN: &str = "schedule_prompt_withdrawn";

/// The schedule was turned off, changed or deleted while the prompt waited:
/// nothing asks for it any more.
const OUTDATED: &str = "schedule_prompt_outdated";

/// The agent's provider refused the turn the prompt started. The agent's
/// conversation shows the prompt and why.
const REFUSED: &str = "schedule_prompt_refused";

/// Where one occurrence's prompt stands.
enum Prompt {
    /// The agent can't take it yet, or its runtime has to start for it.
    Waits,
    /// A turn took it, or the agent's terminal has it.
    Taken,
    /// It is not sent, and why.
    NotSent(&'static str),
}

impl From<Handed> for Prompt {
    fn from(handed: Handed) -> Self {
        match handed {
            Handed::Waits => Self::Waits,
            Handed::Taken => Self::Taken,
            Handed::Withdrawn => Self::NotSent(WITHDRAWN),
            Handed::Refused => Self::NotSent(REFUSED),
        }
    }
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
        Prompt::NotSent(why) => (None, Some(why)),
    };
    let at_ms = now_ms().unwrap_or(observed_at_ms);
    let key = &occurrence.idempotency_key;
    let finished = state
        .store
        .finish_schedule_launch(key, sent, why_not, at_ms);
    match finished.await {
        Ok(_) => Execution::Finished,
        // It is pending still: the next tick finds again where it stands.
        Err(_) => Execution::Waits,
    }
}

async fn hand(
    state: &ServiceState,
    occurrence: &ScheduleOccurrenceRecordV2,
    prompt: &ScheduleAgentPromptV1,
    ids: InboxMessageIds,
) -> Prompt {
    let Ok(schedule) = state.store.schedule(&occurrence.schedule_id).await else {
        return Prompt::Waits;
    };
    let sends_here = |schedule: &ScheduleRecordV1| {
        let now = schedule.target.agent_prompt();
        schedule.deleted_at_ms.is_none() && now.is_some_and(|now| now.agent_id == prompt.agent_id)
    };
    let Some(schedule) = schedule.filter(sends_here) else {
        return give_up(state, prompt, &ids, OUTDATED).await;
    };
    if let Err(refusal) = takes_prompts(state, &prompt.agent_id).await {
        let why = match refusal.code.as_str() {
            AGENT_NOT_FOUND => AGENT_NOT_FOUND,
            AGENT_ENDED => AGENT_ENDED,
            // Its state can't be read now.
            _ => return Prompt::Waits,
        };
        // Before the occurrence is over, so that it stays pending where its
        // schedule can't be turned off now. Its later time is how a client
        // tells why the schedule is off.
        let request = format!("agent-ended:{}", ids.input_id);
        if turn_off(state, schedule, &request).await.is_err() {
            return Prompt::Waits;
        }
        return give_up(state, prompt, &ids, why).await;
    }
    if !still_asks(&schedule, occurrence, prompt) {
        return give_up(state, prompt, &ids, OUTDATED).await;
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
    let message = InboxMessage {
        ids,
        title: format!("Scheduled: {}", schedule.name),
        markdown: prompt.prompt.clone(),
        from: None,
        hearing: Hearing::NextTurn,
        chat_notice: None,
    };
    match inbox.hand(state, message).await {
        Ok(handed) => handed.into(),
        // It can't start a turn of its own now.
        Err(_) => Prompt::Waits,
    }
}

/// Whether the schedule asks for the occurrence's prompt still: it is on,
/// unless the occurrence was asked for by hand, and sends this prompt.
fn still_asks(
    schedule: &ScheduleRecordV1,
    occurrence: &ScheduleOccurrenceRecordV2,
    prompt: &ScheduleAgentPromptV1,
) -> bool {
    (schedule.enabled || occurrence.trigger == ScheduleTriggerV1::Manual)
        && schedule.target.agent_prompt() == Some(prompt)
}

/// Ends an occurrence whose prompt is not sent. What waits of it in the
/// agent's queue is taken back first, so that no later turn starts with it;
/// a prompt a turn took meanwhile was sent after all.
async fn give_up(
    state: &ServiceState,
    prompt: &ScheduleAgentPromptV1,
    ids: &InboxMessageIds,
    why: &'static str,
) -> Prompt {
    match agent_inbox::withdraw(state, &prompt.agent_id, ids).await {
        Ok(None) => Prompt::NotSent(why),
        Ok(Some(handed)) => handed.into(),
        Err(_) => Prompt::Waits,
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
