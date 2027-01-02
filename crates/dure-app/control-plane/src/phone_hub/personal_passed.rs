//! Questions that pass (#2843): an agent's question that says what it goes
//! on with, and by when, passes once that time comes with no answer. The
//! agent is told in its inbox first, then the question passes as the agent
//! would pass it. The person may still answer it on its card after.

use std::collections::BTreeSet;

use dure_app::AgentIdV1;
use dure_team::host::{AskTo, Command};
use dure_team::id::{HomeId, ResourceId};

use crate::agent_inbox::{AgentInbox, Away, Hearing, InboxMessage, InboxMessageIds};
use crate::backend_log;
use crate::backend_log::event::{AgentId, Reason, WorkStep, work_step_failed};
use crate::child_result_delivery::ChildParent;
use crate::team::{Decided, Due, Opened, PersonalError, Who, record_work_failed};
use crate::{BackendDispatchError, ServiceState};

/// The longest the route goes without looking while a question waits for
/// its time or for its agent to hear it: a sleeping computer's monotonic
/// clock stands still, the wall clock does not.
pub(super) const LOOK_AGAIN_MS: i64 = 60_000;

/// What one look at the questions with a time came to.
pub(crate) struct Passing {
    /// Some passed, or more may be due than one look takes.
    pub(crate) moved: bool,
    /// When to look again: the next one's time, or sooner while one whose
    /// agent could not be told waits.
    pub(crate) next_ms: Option<i64>,
}

/// Passes the questions whose time has come, at most `limit`. One whose
/// agent can't be told now, as while it is stopped, is tried again a minute
/// later; one whose agent is gone for good passes untold. One the rules
/// refuse to pass is said once and left as it is, in `refused`, while this
/// backend runs. Only the store failing is an error. Only this backend's
/// agents ask in its personal workspace, so a question of an agent homed
/// elsewhere is never due here.
pub(crate) async fn pass_due(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    limit: usize,
    refused: &mut BTreeSet<(ResourceId, u64)>,
) -> Result<Passing, PersonalError> {
    let (due, mut next_ms) = opened.due_questions(home, limit).await?;
    let mut moved = due.len() == limit;
    for question in due {
        let agent_id = AgentIdV1::new(question.agent.as_str()).ok();
        let key = (question.conversation.clone(), question.seq);
        if refused.contains(&key) {
            continue;
        }
        let _delivery = opened.begin_work()?;
        if !told(state, opened, &question).await {
            let again = crate::team::system_clock()() + LOOK_AGAIN_MS;
            next_ms = Some(next_ms.map_or(again, |next| next.min(again)));
            continue;
        }
        let command = Command::SetAsk {
            conversation: question.conversation.clone(),
            seq: question.seq,
            to: AskTo::Passed,
        };
        match opened
            .run(home, Who::Agent(question.agent), command)
            .await?
        {
            Decided::Done(_) => {
                moved = true;
                super::personal_ops::settle_personal_wakes(
                    state,
                    opened,
                    home,
                    Some(&question.conversation),
                    None,
                )
                .await;
            }
            // The rules' own words name the conversation.
            Decided::Refused(_) | Decided::RefusedAtHome(_) => {
                backend_log::record(work_step_failed(
                    WorkStep::PassQuestion,
                    agent_id.as_ref().and_then(AgentId::of),
                    Reason::of("refused"),
                    None,
                ));
                refused.insert(key);
            }
        }
    }
    Ok(Passing { moved, next_ms })
}

/// Whether the agent was told its question passed, or never can be.
async fn told(state: &ServiceState, opened: &Opened, question: &Due) -> bool {
    let Ok(agent_id) = AgentIdV1::new(question.agent.as_str()) else {
        return true;
    };
    let recipient = ChildParent::Agent {
        agent_id: agent_id.clone(),
        session: None,
    };
    // One that is only stopped is told later.
    let not_told = |error: &BackendDispatchError| {
        if Away::of(error).is_none() {
            record_work_failed(WorkStep::TellPassed, Some(&agent_id), error);
        }
    };
    let inbox = match AgentInbox::waking(state, &recipient).await {
        Ok(Some(inbox)) => inbox,
        Ok(None) => return true,
        Err(error) => {
            not_told(&error);
            return false;
        }
    };
    match inbox.deliver(state, message(opened, question)).await {
        Ok(()) => true,
        Err(error) => {
            not_told(&error);
            false
        }
    }
}

/// What the agent is told: which question passed, and what it said it
/// goes on with, in its own words. Its IDs are the question's: should a
/// look tell the agent and then fail to pass it, the next look's line is
/// the same Message, and the agent hears it once.
fn message(opened: &Opened, question: &Due) -> InboxMessage {
    let key = super::personal_route::digest(&[
        opened.organization.as_str(),
        question.conversation.as_str(),
        &question.seq.to_string(),
    ]);
    let mut markdown = format!(
        "The user did not answer your question (message {seq}) in your direct conversation \
         with them by the time you gave. Go on with what you said you would do:\n\n",
        seq = question.seq,
    );
    crate::client_link::quote(&mut markdown, &question.otherwise);
    markdown.push_str(
        "\nThe user may still answer it later on its card: that answer comes to you as their \
         message.",
    );
    InboxMessage {
        ids: InboxMessageIds {
            interaction_id: format!("message.team-passed.{key}"),
            input_id: format!("team-passed-{key}"),
        },
        title: "No answer came in time".to_owned(),
        markdown,
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: None,
    }
}
