//! One pass reads the Hmux Hosts of this backend's native terminal Agents.
//!
//! A native terminal Agent's state lives only in its Host. Every 15 s, with
//! mutation authority, the pass lists the Agents, probes their exact Hosts in
//! bounded batches and hands each reading to the readers that asked for that
//! Agent. Account recovery is one reader. The pass lists recovery's candidates
//! unless a reader widens it to every open native terminal Agent; a reader
//! still sees only the Agents it asks for.

use std::sync::Arc;

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1, DomainStore};
use dure_app_sqlite::NativeTerminalAgentV1;
use serde::Deserialize;
use tokio::time::{Duration, MissedTickBehavior};

use crate::hmux_session_inspection::AgentRuntimeState;
use crate::{ServiceState, query_hmux_sessions};

const PASS_INTERVAL: Duration = Duration::from_secs(15);
/// One probe batch, the most targets `hmux session probe-batch` takes.
const BATCH: u32 = hmux_client::MAX_EXACT_SESSION_PROBE_TARGETS as u32;
/// Shared by discovery and the batch's probes, inside the query timeout.
const PROBE_BUDGET_MS: &str = "2000";

/// What one Agent's exact Host shows in one pass.
pub(crate) struct HostReading {
    pub(crate) agent_id: AgentIdV1,
    /// The checkpoint's Host generation the probe observed.
    pub(crate) authority: AgentCheckpointBindingAuthorityV1,
    pub(crate) runtime: AgentRuntimeState,
    /// The same state as the Host reported it, for a reader that reads more
    /// of it than [`AgentRuntimeState`] keeps.
    pub(crate) reported: serde_json::Value,
}

impl HostReading {
    pub(crate) fn terminal_epoch(&self) -> &str {
        &self.authority.terminal_epoch
    }
}

/// One user of the pass's readings.
pub(crate) trait HostReader: Send {
    /// Whether the pass lists every open native terminal Agent instead of
    /// only account recovery's candidates. Asked of every reader as each pass
    /// starts, so a reader settles there what it does in the pass.
    fn widens(&mut self, _state: &ServiceState) -> bool {
        false
    }

    /// Whether to read this listed Agent's Host in this pass. Asked once per
    /// Agent and pass, with its checkpoint authority when it has one; the
    /// Host of an Agent without one is never probed. An Agent only the
    /// widening lists is not offered while its authority cannot be read: it
    /// goes to [`HostReader::unread`] instead.
    fn wants(
        &mut self,
        state: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool;

    /// The pass skips this Agent, which only the widening lists, because its
    /// authority cannot be read: which session it is bound to is not known
    /// in this pass.
    fn unread(&mut self, _state: &ServiceState, _agent: &NativeTerminalAgentV1) {}

    /// What the Host of an Agent this reader wanted shows now. A Host that
    /// does not answer gives no reading.
    fn read(&mut self, state: &ServiceState, reading: &HostReading);

    /// The pass ended. It is `complete` when it read every listed Agent; a
    /// store or payload failure cuts it short.
    fn finish(&mut self, complete: bool);
}

/// Reads the Hosts every 15 s while this backend has mutation authority,
/// until the task is aborted.
pub(crate) async fn run(state: Arc<ServiceState>, mut readers: Vec<Box<dyn HostReader>>) {
    let mut pass = HostPass::default();
    let mut timer = tokio::time::interval(PASS_INTERVAL);
    timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        timer.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        let mut readers = readers
            .iter_mut()
            .map(|reader| &mut **reader as &mut dyn HostReader)
            .collect::<Vec<_>>();
        if let Err(code) = pass.read(&state, &mut readers).await {
            eprintln!("Dure Host pass failed: {code}");
        }
    }
}

/// The passes of one reading loop.
#[derive(Default)]
pub(crate) struct HostPass {
    /// The Agent the last pass began with.
    began_with: Option<AgentIdV1>,
}

/// A Host to probe, and the readers that asked for it.
struct Target {
    agent_id: AgentIdV1,
    authority: AgentCheckpointBindingAuthorityV1,
    readers: Vec<usize>,
}

impl HostPass {
    /// Lists the Agents, probes the Hosts the readers want and hands each
    /// reader its readings, then ends the pass for every reader.
    pub(crate) async fn read(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
    ) -> Result<(), &'static str> {
        let outcome = self.read_hosts(state, readers).await;
        for reader in readers.iter_mut() {
            reader.finish(outcome.is_ok());
        }
        outcome
    }

    async fn read_hosts(
        &mut self,
        state: &ServiceState,
        readers: &mut [&mut dyn HostReader],
    ) -> Result<(), &'static str> {
        let mut every_agent = false;
        for reader in readers.iter_mut() {
            every_agent |= reader.widens(state);
        }
        let mut agents = list(state, every_agent).await?;
        self.rotate(&mut agents);
        let mut targets = Vec::new();
        for agent in &agents {
            let authority = match state
                .store
                .agent_checkpoint_binding_authority(&agent.agent_id)
                .await
            {
                Ok(authority) => authority,
                // An Agent only the widening lists costs only its own reading,
                // so recovery's candidates are read as without the widening.
                Err(error) if !agent.recovery_candidate => {
                    eprintln!(
                        "Dure Host pass skipped Agent {}: its checkpoint authority is unreadable: \
                         {error}",
                        agent.agent_id
                    );
                    for reader in readers.iter_mut() {
                        reader.unread(state, agent);
                    }
                    continue;
                }
                Err(_) => return Err("host_pass_store_failed"),
            };
            let wanted_by = readers
                .iter_mut()
                .enumerate()
                .filter_map(|(index, reader)| {
                    reader
                        .wants(state, agent, authority.as_ref())
                        .then_some(index)
                })
                .collect::<Vec<_>>();
            if let Some(authority) = authority
                && !wanted_by.is_empty()
            {
                targets.push(Target {
                    agent_id: agent.agent_id.clone(),
                    authority,
                    readers: wanted_by,
                });
            }
        }
        for batch in targets.chunks(BATCH as usize) {
            for (target, runtime, reported) in probe(state, batch).await? {
                let reading = HostReading {
                    agent_id: target.agent_id.clone(),
                    authority: target.authority.clone(),
                    runtime,
                    reported,
                };
                for &index in &target.readers {
                    readers[index].read(state, &reading);
                }
            }
        }
        Ok(())
    }

    /// Begins with the Agent after the one the last pass began with, and
    /// wraps around. Each Agent in turn leads the first batch, so a slow
    /// Host does not starve the same Agents of every pass.
    fn rotate(&mut self, agents: &mut [NativeTerminalAgentV1]) {
        let start = self.began_with.as_ref().map_or(0, |began_with| {
            agents.partition_point(|agent| agent.agent_id <= *began_with)
        });
        agents.rotate_left(if start == agents.len() { 0 } else { start });
        self.began_with = agents.first().map(|agent| agent.agent_id.clone());
    }
}

/// Every Agent of this pass in Agent order: recovery's candidates, or every
/// open native terminal Agent.
async fn list(
    state: &ServiceState,
    every_agent: bool,
) -> Result<Vec<NativeTerminalAgentV1>, &'static str> {
    let mut agents = Vec::<NativeTerminalAgentV1>::new();
    loop {
        let after = agents.last().map(|agent| agent.agent_id.clone());
        let page = if every_agent {
            state
                .store
                .agent_native_terminal_agents(after.as_ref(), BATCH)
                .await
        } else {
            state
                .store
                .agent_native_recovery_candidates(after.as_ref(), BATCH)
                .await
                .map(|page| page.into_iter().map(Into::into).collect())
        }
        .map_err(|_| "host_pass_store_failed")?;
        let complete = page.len() < BATCH as usize;
        agents.extend(page);
        if complete {
            return Ok(agents);
        }
    }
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
    /// reading instead of the whole batch.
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

    fn runtime(&self) -> Option<(AgentRuntimeState, serde_json::Value)> {
        let reported = self.agent_runtime_state.clone()?;
        Some((serde_json::from_value(reported.clone()).ok()?, reported))
    }
}

/// Probes one batch of exact Hosts and returns what each shows of its agent.
/// A Host the batch cannot reach shows nothing.
async fn probe<'a>(
    state: &ServiceState,
    batch: &'a [Target],
) -> Result<Vec<(&'a Target, AgentRuntimeState, serde_json::Value)>, &'static str> {
    if batch.is_empty() {
        return Ok(Vec::new());
    }
    let selectors = batch
        .iter()
        .map(|target| {
            serde_json::json!({
                "sessionId": target.authority.binding.session_id,
                "workspaceId": target.authority.runtime_workspace_id,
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
    Ok(batch
        .iter()
        .filter_map(|target| {
            let probe = receipt
                .results
                .iter()
                .find(|probe| probe.observes(&target.authority))?;
            let (runtime, reported) = probe.runtime()?;
            Some((target, runtime, reported))
        })
        .collect())
}

#[cfg(test)]
pub(crate) mod tests;
