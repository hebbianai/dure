//! Questions that pass (#2843): an agent's question that says what it goes
//! on with, and by when, passes once that time comes with no answer. The
//! agent is told in its inbox first, then the question passes as the agent
//! would pass it. The person may still answer it on its card after.

use dure_app::AgentIdV1;
use dure_team::host::{AskTo, Command};
use dure_team::id::HomeId;

use crate::ServiceState;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::team::{Due, Opened, PersonalError, Who};

/// What one look at the questions with a time came to.
pub(crate) struct Passing {
    /// Some passed, or more may be due than one look takes.
    pub(crate) moved: bool,
    /// When the next one has its time.
    pub(crate) next_ms: Option<i64>,
}

/// Passes the questions whose time has come, at most `limit`. One whose
/// agent can't be told now waits for the next look; one whose agent is gone
/// for good passes untold. Only the store failing is an error.
pub(crate) async fn pass_due(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    limit: usize,
) -> Result<Passing, PersonalError> {
    let (due, next_ms) = opened.due_questions(home, limit).await?;
    let mut moved = due.len() == limit;
    for question in due {
        if !told(state, opened, &question).await {
            continue;
        }
        let command = Command::SetAsk {
            conversation: question.conversation.clone(),
            seq: question.seq,
            to: AskTo::Passed,
        };
        opened
            .run(home, Who::Agent(question.agent), command)
            .await?;
        moved = true;
    }
    Ok(Passing { moved, next_ms })
}

/// Whether the agent was told its question passed, or never can be.
async fn told(state: &ServiceState, opened: &Opened, question: &Due) -> bool {
    let Ok(agent_id) = AgentIdV1::new(question.agent.as_str()) else {
        return true;
    };
    let recipient = ChildParent::Agent {
        agent_id,
        session: None,
    };
    let inbox = match AgentInbox::of(state, &recipient).await {
        Ok(Some(inbox)) => inbox,
        Ok(None) => return true,
        Err(error) => {
            eprintln!(
                "[team-personal] Could not reach the agent of a question that passed: {}",
                error.code
            );
            return false;
        }
    };
    match inbox.deliver(state, message(opened, question)).await {
        Ok(()) => true,
        Err(error) => {
            eprintln!(
                "[team-personal] Could not tell an agent its question passed: {}",
                error.code
            );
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
