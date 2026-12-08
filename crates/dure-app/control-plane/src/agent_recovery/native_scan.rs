//! Wakes the recovery owner for native terminal Agents.
//!
//! A Chat Agent's failure arrives as a conversation notification. A native
//! terminal's failure lives only in its Hmux Host, so this scanner probes the
//! Hosts of open native Agents whose provider switches accounts or continues
//! after a reset, in bounded batches, and sends the owner each Agent that shows
//! a settled failure another account can continue: a limit, or a sign-in that
//! expired. It decides nothing: the owner inspects the exact Host again under
//! its per-Agent order before any attempt exists. The same probe also watches
//! the runtimes a switch started that the owner waits on, such as at a
//! question only a person can answer, and wakes the owner when one changes.

use std::collections::BTreeSet;
use std::sync::Arc;

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1, DomainStore};
use dure_app_sqlite::NativeRecoveryCandidateV1;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::time::{Duration, MissedTickBehavior};

use crate::hmux_session_inspection::AgentRuntimeState;
use crate::{ServiceState, query_hmux_sessions};

const SCAN_INTERVAL: Duration = Duration::from_secs(15);
/// One probe batch, the most targets `hmux session probe-batch` takes.
const SCAN_PAGE: u32 = hmux_client::MAX_EXACT_SESSION_PROBE_TARGETS as u32;
/// Shared by discovery and the batch's probes, inside the query timeout.
const PROBE_BUDGET_MS: &str = "2000";

/// One Host failure episode already sent to the owner by this process.
type Episode = (AgentIdV1, String, String);

pub(crate) async fn scan_native_failures(
    state: Arc<ServiceState>,
    wake: mpsc::UnboundedSender<AgentIdV1>,
) {
    let mut sent = BTreeSet::new();
    let mut timer = tokio::time::interval(SCAN_INTERVAL);
    timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
    while !wake.is_closed() {
        timer.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        if let Err(code) = scan(&state, &wake, &mut sent).await {
            eprintln!("Dure native account recovery scan failed: {code}");
        }
    }
}

pub(crate) async fn scan(
    state: &ServiceState,
    wake: &mpsc::UnboundedSender<AgentIdV1>,
    sent: &mut BTreeSet<Episode>,
) -> Result<(), &'static str> {
    let mut failing = BTreeSet::new();
    let mut after = None;
    loop {
        let page = state
            .store
            .agent_native_recovery_candidates(after.as_ref(), SCAN_PAGE)
            .await
            .map_err(|_| "agent_recovery_store_failed")?;
        let complete = page.len() < SCAN_PAGE as usize;
        after = page.last().map(|candidate| candidate.agent_id.clone());
        let mut targets = Vec::new();
        let mut watched = BTreeSet::new();
        for NativeRecoveryCandidateV1 {
            agent_id,
            unfinished_attempt,
        } in page
        {
            let authority = state
                .store
                .agent_checkpoint_binding_authority(&agent_id)
                .await
                .map_err(|_| "agent_recovery_store_failed")?;
            // An unfinished attempt is the owner's until it settles, and is
            // only probed while the owner waits for its Host to change.
            if unfinished_attempt {
                if !authority.as_ref().is_some_and(|authority| {
                    state
                        .native_recovery_watches
                        .watches(&agent_id, &authority.terminal_epoch)
                }) {
                    let _ = wake.send(agent_id);
                    continue;
                }
                watched.insert(agent_id.clone());
            }
            targets.extend(authority.map(|authority| (agent_id, authority)));
        }
        for (agent_id, terminal_epoch, runtime) in probe(state, &targets).await? {
            if watched.contains(&agent_id) {
                if !state
                    .native_recovery_watches
                    .saw(&agent_id, runtime.revision())
                {
                    let _ = wake.send(agent_id);
                }
                continue;
            }
            let Some(attention_id) = recoverable_failure(&runtime) else {
                continue;
            };
            let episode = (agent_id, terminal_epoch, attention_id);
            if !sent.contains(&episode) {
                let _ = wake.send(episode.0.clone());
            }
            failing.insert(episode);
        }
        if complete {
            break;
        }
    }
    // Each episode is sent at most once per process; one that ended is
    // forgotten, so the set only holds failures that are still open.
    *sent = failing;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeBatchReceipt {
    results: Vec<ProbeReceipt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeReceipt {
    session_id: String,
    workspace_id: String,
    status: String,
    runner_principal: Option<String>,
    runner_instance: Option<String>,
    channel_epoch: Option<String>,
    host_instance_id: Option<String>,
    terminal_epoch: Option<String>,
    /// Read on its own, so one Host's unreadable state hides only its own
    /// failure instead of the whole batch.
    agent_runtime_state: Option<serde_json::Value>,
}

impl ProbeReceipt {
    /// The healthy probe of exactly this checkpoint's Host generation.
    fn observes(&self, authority: &AgentCheckpointBindingAuthorityV1) -> bool {
        self.status == "healthy"
            && self.session_id == authority.binding.session_id
            && self.workspace_id == authority.runtime_workspace_id
            && self.runner_principal.as_deref() == Some(authority.runner_principal.as_str())
            && self.runner_instance.as_deref() == Some(authority.runner_instance.as_str())
            && self.channel_epoch.as_deref() == Some(authority.channel_epoch.as_str())
            && self.host_instance_id.as_deref() == Some(authority.host_instance_id.as_str())
            && self.terminal_epoch.as_deref() == Some(authority.terminal_epoch.as_str())
    }

    fn runtime(&self) -> Option<AgentRuntimeState> {
        serde_json::from_value(self.agent_runtime_state.clone()?).ok()
    }
}

/// The open episode this state shows whose failure another account can
/// continue, by the same rule the owner's exact inspection applies.
fn recoverable_failure(runtime: &AgentRuntimeState) -> Option<String> {
    let (reason, _) = runtime.settled_reason()?;
    reason.account_recovery_cause()?;
    runtime.attention_id().map(str::to_owned)
}

/// Probes one batch of exact Hosts and returns what each shows of its agent,
/// with its generation. A Host the batch cannot reach shows nothing.
async fn probe(
    state: &ServiceState,
    targets: &[(AgentIdV1, AgentCheckpointBindingAuthorityV1)],
) -> Result<Vec<(AgentIdV1, String, AgentRuntimeState)>, &'static str> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let selectors = targets
        .iter()
        .map(|(_, authority)| {
            serde_json::json!({
                "sessionId": authority.binding.session_id,
                "workspaceId": authority.runtime_workspace_id,
            })
        })
        .collect::<Vec<_>>();
    let Ok(value) = query_hmux_sessions(
        &state.hmux_identity,
        &[
            "session".into(),
            "probe-batch".into(),
            "--targets-json".into(),
            serde_json::Value::Array(selectors).to_string(),
            "--probe-budget-ms".into(),
            PROBE_BUDGET_MS.into(),
            "--include-runtime-state".into(),
        ],
    )
    .await
    else {
        return Ok(Vec::new());
    };
    let receipt: ProbeBatchReceipt =
        serde_json::from_value(value).map_err(|_| "hmux_session_payload_invalid")?;
    Ok(targets
        .iter()
        .filter_map(|(agent_id, authority)| {
            let probe = receipt
                .results
                .iter()
                .find(|probe| probe.observes(authority))?;
            Some((
                agent_id.clone(),
                probe.terminal_epoch.clone()?,
                probe.runtime()?,
            ))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(state: serde_json::Value) -> Option<String> {
        let probe: ProbeReceipt = serde_json::from_value(serde_json::json!({
            "sessionId": "session-1",
            "workspaceId": "workspace-1",
            "liveness": "alive",
            "status": "healthy",
            "runnerPrincipal": "principal",
            "runnerInstance": "instance",
            "channelEpoch": "1",
            "hostInstanceId": "host",
            "terminalEpoch": "terminal-1",
            "outputSequence": "9",
            "agentRuntimeState": state,
        }))
        .unwrap();
        recoverable_failure(&probe.runtime()?)
    }

    fn runtime_state(attention: &str, detail: Option<(&str, &str)>) -> serde_json::Value {
        let mut state = serde_json::json!({
            "terminal_epoch": "terminal-1",
            "revision": "3",
            "observed_through_output_seq": "9",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": attention,
            "attention_id": "attention-3",
            "source": "provider_event",
            "turn_completed_count": "1",
        });
        if let Some((field, token)) = detail {
            state[field] = token.into();
        }
        state
    }

    #[test]
    fn only_a_settled_failure_another_account_can_continue_wakes_the_owner() {
        for (attention, detail) in [
            ("error", ("turn_failure", "usage_limit")),
            ("error", ("turn_failure", "rate_limit")),
            ("input_required", ("startup_gate", "login")),
        ] {
            assert_eq!(
                failure(runtime_state(attention, Some(detail))).as_deref(),
                Some("attention-3")
            );
        }
        for (attention, detail) in [
            ("error", Some(("turn_failure", "provider_error"))),
            ("error", Some(("turn_failure", "a_future_reason"))),
            ("error", None),
            ("input_required", None),
            ("input_required", Some(("startup_gate", "a_future_gate"))),
        ] {
            assert_eq!(failure(runtime_state(attention, detail)), None);
        }
        // An unreadable state hides only its own Host's failure.
        assert_eq!(
            failure(serde_json::json!({ "lifecycle": "sleeping" })),
            None
        );
    }
}
