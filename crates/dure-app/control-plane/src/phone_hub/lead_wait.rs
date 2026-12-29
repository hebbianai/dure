//! Whose a worker's open request is (#4149): its lead's for a minute, then
//! the person's. The push watch holds its alert by it, and the hub's rows say
//! that the agent waits for its lead while it is so.

use std::collections::HashSet;
use std::time::Duration;

use dure_app::AgentIdV1;
use dure_app_sqlite::SqliteDomainStore;
use dure_phone_hub::attention::{self, Reading};
use dure_phone_hub::watched_rows::WatchedRows;

use super::alerts::{AlertOwner, Runtime};
use crate::ServiceState;
use crate::agent_runtime_projection;
use crate::agent_spawn_parents::{RunParent, run_parents};
use crate::host_pass::HostAbsences;
use crate::run_links::{child_ended, observed_child};

/// An agent and what its newest reading shows.
pub(super) struct Asking<'a> {
    /// The agent's phone key.
    pub(super) key: &'a str,
    pub(super) agent_id: &'a AgentIdV1,
    pub(super) reading: &'a Reading,
}

/// Until when the request `asking` shows is its lead's to answer
/// (`leadAnswersUntil` in `src/lib/agents/needsPerson.ts`), or `None`
/// where the person is needed as soon as it begins: no agent started this
/// one, its lead is told nothing or takes no message now, or no lead can
/// resolve this wait. What can't be read calls the person: too early
/// costs less than too late.
pub(super) async fn lead_answers_until(
    store: &SqliteDomainStore,
    absences: &HostAbsences,
    rows: &WatchedRows,
    asking: Asking<'_>,
    now_ms: u64,
) -> Option<u64> {
    if !attention::lead_can_resolve(asking.reading) {
        return None;
    }
    let run = run_parents(store, [asking.agent_id.clone()]).await.ok()?;
    if !run.leads_not_told.is_empty() {
        return None;
    }
    let routes = crate::run_links::NoticeParents::read(store).await.ok()?;
    let lead = match routes
        .moved(asking.agent_id)
        .cloned()
        .map(RunParent::Agent)
        .or_else(|| run.parents.into_iter().next().map(|(_, p)| p))?
    {
        RunParent::Agent(lead) => lead,
        RunParent::Session { lead, .. } => lead?,
    };
    let runtime = agent_runtime_projection::read_from(store, &lead)
        .await
        .ok()?;
    // A message wakes one that rests, whatever it showed last.
    if runtime.resting_since_ms().is_none()
        && (rows.takes_no_message(lead.as_str())
            || runtime.is_parked()
            || child_ended(&observed_child(runtime, false), None, absences))
    {
        return None;
    }
    let began = rows.wait_began_ms(asking.key, asking.reading, now_ms);
    Some(began + attention::LEAD_ANSWERS_WITHIN_MS)
}

/// The agents, by id, whose open request is still their lead's to answer.
/// One not read `within` this time is left out, so it shows as the person's.
pub(super) async fn wait_for_leads(state: &ServiceState, within: Duration) -> HashSet<String> {
    let deadline = tokio::time::Instant::now() + within;
    let mut waiting = HashSet::new();
    let Some(alerting) = state.phone_hub.alerting() else {
        return waiting;
    };
    let rows = &alerting.rows;
    let now_ms = rows.now_ms();
    for (key, agent_id, reading) in rows.asking() {
        let Ok(id) = AgentIdV1::new(&agent_id) else {
            continue;
        };
        if was_called(&alerting.owner, &key, &agent_id, &reading) {
            continue;
        }
        let asking = Asking {
            key: &key,
            agent_id: &id,
            reading: &reading,
        };
        let until = lead_answers_until(&state.store, &state.host_absences, rows, asking, now_ms);
        let Ok(until) = tokio::time::timeout_at(deadline, until).await else {
            break;
        };
        if until.is_some_and(|until| until > now_ms) {
            waiting.insert(agent_id);
        }
    }
    waiting
}

/// Whether the watch dealt with the request `reading` shows: it hears one
/// only once the person was called for it, and it stays theirs then.
fn was_called(owner: &AlertOwner, key: &str, agent_id: &str, reading: &Reading) -> bool {
    // A Chat agent's key is its id.
    let runtime = if key == agent_id {
        Runtime::Chat
    } else {
        Runtime::Terminal
    };
    owner.heard(runtime, key).is_some_and(|heard| {
        heard.epoch == reading.terminal_epoch
            && reading
                .attention_id
                .as_ref()
                .is_some_and(|id| heard.waits.contains(id))
    })
}
