//! `agent_spawn.children`: the Runs reporting to one parent, each with where
//! it stands now. A parent that waits for its children (`dure wait
//! --children`) reads this instead of observing each child itself, so a
//! child settles by the same rule as the Messages its parent is sent.
use dure_app::{
    AgentSpawnJournalStateV1, AgentSpawnParentAgentV1, AgentSpawnParentV1, OperationIdV1,
};
use dure_app_sqlite::AgentSpawnListing;
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_spawn_api::{run_entry, run_page};
use crate::agent_spawn_parents::session_agent;
use crate::first_prompt::FirstPrompt;
use crate::{
    BackendDispatchError, ServiceState, child_result_delivery, pull_requests, valid_token,
};

pub(crate) const OPERATION: &str = "agent_spawn.children";

/// Names the parent as it knows itself: the Session it runs in now, or its
/// Agent.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    schema_version: u16,
    #[serde(default)]
    after: Option<OperationIdV1>,
    #[serde(default)]
    parent: Option<AgentSpawnParentV1>,
    #[serde(default)]
    parent_agent: Option<AgentSpawnParentAgentV1>,
}

/// One page of the parent's Runs, as `agent_spawn.list` shows them, each with
/// the parent as it was asked for: an account switch or a rehost gives a lead
/// another Session, and its Runs recorded the one they were started from. A
/// launched Run also carries its child's `settlement` and, while that is an
/// outcome, its `outcomeId`. That sits beside `settlement` because older
/// readers refuse a settlement with fields they don't know.
pub(crate) async fn list(
    state: &ServiceState,
    body: &Value,
    observe_prompt: bool,
) -> Result<Value, BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("agent_spawn_children_request_invalid");
    let body: Body = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if body.schema_version != 1 {
        return Err(invalid());
    }
    let lead;
    let (listing, asked) = match (&body.parent, &body.parent_agent) {
        (Some(parent), None)
            if valid_token(&parent.session_id) && valid_token(&parent.workspace_id) =>
        {
            lead = session_agent(&state.store, parent).await?;
            (
                match &lead {
                    Some(agent_id) => AgentSpawnListing::ChildrenOfAgent(agent_id),
                    None => AgentSpawnListing::ChildrenOfSession(parent),
                },
                ("parent", json!(parent)),
            )
        }
        (None, Some(parent)) => (
            AgentSpawnListing::ChildrenOfAgent(&parent.agent_id),
            ("parentAgent", json!(parent)),
        ),
        _ => return Err(invalid()),
    };
    let (field, parent) = &asked;
    let (receipts, next_cursor, routes) = {
        let _serial = state.agent_manager_lock.read().await;
        let (receipts, cursor) = run_page(&state.store, body.after.as_ref(), listing).await?;
        let routes = crate::run_links::NoticeParents::read(&state.store).await?;
        (receipts, cursor, routes)
    };
    let routes = &routes;
    // The children are read together, so a page takes as long as its slowest.
    let mut runs = join_all(receipts.iter().map(|receipt| async move {
        let mut run = run_entry(receipt);
        // Do not leak the former parent beside the current one.
        if routes.moved(&receipt.plan.agent_id).is_some()
            && let Some(fields) = run.as_object_mut()
        {
            fields.remove("parent");
            fields.remove("parentAgent");
        }
        run[*field] = parent.clone();
        attach(state, receipt, &mut run, observe_prompt, true).await;
        run
    }))
    .await;
    pull_requests::attach_to_runs(&state.store, &receipts, &mut runs).await;
    crate::agent_name::attach_to_runs(&state.store, &mut runs).await;
    crate::agent_lifecycle::attach_to_runs(&state.store, &mut runs).await;
    Ok(json!({ "schemaVersion": 1, "runs": runs, "nextCursor": next_cursor }))
}

/// A Run and its parent read the same Host once, under the same deadline.
pub(crate) async fn attach(
    state: &ServiceState,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
    run: &mut Value,
    observe_prompt: bool,
    child: bool,
) {
    let mut prompt = FirstPrompt::NotSaid;
    let session = observe_prompt
        .then(|| crate::agent_spawn_apply::session_holding_prompt(receipt))
        .flatten();
    if let Some(session) = &session {
        prompt = state.first_prompts.standing(&session.terminal_epoch, None);
    }
    let succeeded = child && receipt.state == AgentSpawnJournalStateV1::Succeeded;
    if succeeded || session.is_some() {
        let settlement = child_result_delivery::settlement_with_prompt(
            state,
            &receipt.plan.agent_id,
            session.map(|_| (receipt, &mut prompt)),
        )
        .await;
        if let Some(answer) = prompt.wire() {
            run["firstPrompt"] = answer;
        } else if !succeeded && settlement.reading["state"] != "unavailable" {
            return;
        }
        if child {
            run["settlement"] = settlement.reading;
            if let Some(outcome_id) = settlement.outcome_id {
                run["outcomeId"] = json!(outcome_id);
            }
        } else {
            // Released status readers strip only firstPrompt before checking the receipt.
            run["firstPrompt"]["settlement"] = settlement.reading;
        }
    }
}
