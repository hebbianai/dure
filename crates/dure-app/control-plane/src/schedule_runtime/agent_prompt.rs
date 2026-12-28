//! A schedule's prompt for an agent that exists (#3508). Each occurrence
//! hands the prompt to the agent's inbox ([`crate::agent_inbox`]), which owns
//! how a Message reaches a conversation or a terminal: a hibernated
//! conversation wakes for it, and nothing answers an open question. An agent
//! that hibernated in a terminal has no inbox until it runs, so the prompt
//! wakes it first, unless its login is at a usage limit that no account
//! recovery moves it from: then it sleeps on until the limit resets (#4000).
//! The prompt takes a turn of its own
//! ([`Hearing::NextTurn`]) and is never sent on top of a running one. While
//! the agent works, waits on its person or is stopped at its account, a
//! usage limit or a sign-in, the occurrence keeps the prompt and stays
//! pending, and a later one of its schedule is merged into it ([`MERGED`])
//! rather than left to wait beside it. It waits only while its schedule asks
//! for it ([`OUTDATED`]). An agent that was ended or removed takes no prompt
//! again, and a schedule never starts one (#3249): the schedule is turned
//! off, and the occurrence says why.
use dure_app::{
    AgentStartCauseV1, ScheduleAgentPromptV1, ScheduleOccurrenceRecordV2, ScheduleRecordV1,
    ScheduleTargetV1, ScheduleTriggerV1,
};
use sha2::{Digest, Sha256};

use super::target::{AGENT_ENDED, AGENT_NOT_FOUND, takes_prompts};
use super::{Execution, asks_the_same, turn_off};
use crate::agent_inbox::{self, AgentInbox, Away, Handed, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_runtime_transition_apply::deferred::wake_for_kept_message;
use crate::child_result_delivery::ChildParent;
use crate::{ServiceState, now_ms};

/// Why an occurrence sent nothing: an earlier prompt of its schedule still
/// waited for the agent's turn, and stands for this one too.
pub(crate) const MERGED: &str = "schedule_prompt_merged";

/// The prompt was withdrawn from the agent's queue before a turn took it.
const WITHDRAWN: &str = "schedule_prompt_withdrawn";

/// Nothing asks for the prompt any more: while it waited, its schedule was
/// turned off or deleted, or came to send another prompt or to another
/// agent.
const OUTDATED: &str = "schedule_prompt_outdated";

/// Where one occurrence's prompt stands.
enum Prompt {
    /// The agent can't take it yet, or its runtime has to start for it.
    Waits,
    /// A turn took it, or the agent's terminal has it. What became of that
    /// turn is the conversation's to show.
    Taken,
    /// Delivery was refused, withdrawn or could not be confirmed.
    Failed(&'static str),
}

impl From<Handed> for Prompt {
    fn from(handed: Handed) -> Self {
        match handed {
            Handed::Waits => Self::Waits,
            Handed::Taken => Self::Taken,
            Handed::Withdrawn => Self::Failed(WITHDRAWN),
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
        Prompt::Failed(why) => (None, Some(why)),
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
    let asked = ScheduleTargetV1::AgentPrompt(prompt.clone());
    // Deleted, or it sends elsewhere now: no schedule of this agent's to
    // turn off.
    let sends_here = |schedule: &ScheduleRecordV1| asks_the_same(&schedule.target, &asked);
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
        if turn_off(state, schedule, &request, None).await.is_err() {
            return Prompt::Waits;
        }
        return give_up(state, prompt, &ids, why).await;
    }
    if !still_asks(&schedule, occurrence, &asked) {
        return give_up(state, prompt, &ids, OUTDATED).await;
    }
    let recipient = ChildParent::Agent {
        agent_id: prompt.agent_id.clone(),
        session: None,
    };
    let inbox = match AgentInbox::of(state, &recipient).await {
        Ok(Some(inbox)) => inbox,
        // No runtime of its own takes a Message now. Asleep in its terminal,
        // it is woken for this prompt; one that sleeps on is asked again.
        // A start that fails for a reason someone must fix is kept in the
        // agent's journal, where the occurrence reads why it waits
        // ([`super::observation`]); any other is runtime recovery's to
        // finish. So the answer is not kept here as well.
        Err(away) if Away::of(&away) == Some(Away::Unavailable) => {
            let cause = AgentStartCauseV1::Schedule;
            let _ = wake_for_kept_message(state, &prompt.agent_id, cause).await;
            return Prompt::Waits;
        }
        // Its Host is silent, or its state can't be read: the next tick asks
        // again, and says so if it ended meanwhile.
        _ => return Prompt::Waits,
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
        Err(error) => delivery_error(error),
    }
}

fn delivery_error(error: crate::BackendDispatchError) -> Prompt {
    match error.code.as_str() {
        dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE => {
            Prompt::Failed(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        }
        _ => Prompt::Waits,
    }
}

/// Whether the schedule asks for the occurrence's prompt still: it sends
/// this prompt, and is on unless the occurrence was asked for by hand.
fn still_asks(
    schedule: &ScheduleRecordV1,
    occurrence: &ScheduleOccurrenceRecordV2,
    asked: &ScheduleTargetV1,
) -> bool {
    schedule.target == *asked
        && (schedule.enabled || occurrence.trigger == ScheduleTriggerV1::Manual)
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
        Ok(None | Some(Handed::Withdrawn)) => Prompt::Failed(why),
        Ok(Some(handed)) => handed.into(),
        // The client needs the reason the schedule turned itself off,
        // even when the withdrawn prompt may have reached the agent.
        Err(error)
            if error.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
                && matches!(why, AGENT_ENDED | AGENT_NOT_FOUND) =>
        {
            Prompt::Failed(why)
        }
        Err(error) => delivery_error(error),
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
