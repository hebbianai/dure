//! Keeps what started each Agent last, and when, for `dure runs show` (#3249).
//! Whoever starts an Agent passes the cause; a start without one is not kept.

use dure_app::{AgentIdV1, AgentLastStartV1, AgentRuntimeBindingAuthorityV1, AgentStartCauseV1};
use dure_app_sqlite::SqliteDomainStore;
use serde::Serialize;

/// The last start as a client reads it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LastStartProjectionV1 {
    cause: AgentStartCauseV1,
    at_ms: i64,
}

/// Keeps a start that happened. It is written on a task of its own, so that a
/// busy store never holds the start's answer back, and a write that fails only
/// leaves the Agent without this line.
pub(crate) fn note(store: &SqliteDomainStore, start: AgentLastStartV1) {
    let store = store.clone();
    tokio::spawn(async move {
        let _ = store.record_agent_start(&start).await;
    });
}

/// [`note`] for a Chat whose provider may have been started again in place:
/// it was when its runtime is another one than `before`.
pub(crate) fn note_relaunch(
    store: &SqliteDomainStore,
    before: &dure_app::AgentInteractionBindingV1,
    now: &dure_app::AgentInteractionBindingV1,
    cause: AgentStartCauseV1,
) {
    let named = |binding: &dure_app::AgentInteractionBindingV1| {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: binding.clone(),
        }
        .runtime_ref()
    };
    let runtime_ref = named(now);
    let Ok(started_at_ms) = crate::now_ms() else {
        return;
    };
    if runtime_ref != named(before) {
        note(
            store,
            AgentLastStartV1 {
                agent_id: now.agent_id.clone(),
                runtime_ref,
                cause,
                started_at_ms,
            },
        );
    }
}

/// What started the runtime that the Agent is on. None when nobody said.
pub(crate) async fn read(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Option<LastStartProjectionV1> {
    let start = store
        .agent_last_start(agent_id, &authority.runtime_ref())
        .await
        .ok()??;
    Some(LastStartProjectionV1 {
        cause: start.cause,
        at_ms: start.started_at_ms,
    })
}
