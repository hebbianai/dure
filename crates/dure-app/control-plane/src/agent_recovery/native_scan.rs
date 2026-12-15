//! Wakes the recovery owner for native terminal Agents.
//!
//! A Chat Agent's failure arrives as a conversation notification. A native
//! terminal's failure lives only in its Hmux Host, so this reader of the Host
//! pass reads the Hosts of open native Agents whose provider switches
//! accounts or continues after a reset, and sends the owner each Agent that
//! shows a settled failure another account can continue: a limit, or a
//! sign-in that expired. It decides nothing: the owner inspects the exact
//! Host again under its per-Agent order before any attempt exists. The same
//! readings also watch the runtimes a switch started that the owner waits on,
//! such as at a question only a person can answer, and wake the owner when
//! one changes. Agents the pass lists for other readers are not its own.

use std::collections::BTreeSet;

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1};
use dure_app_sqlite::NativeTerminalAgentV1;
use tokio::sync::mpsc;

use crate::ServiceState;
use crate::hmux_session_inspection::AgentRuntimeState;
use crate::host_pass::{HostReader, HostReading};

/// One Host failure episode already sent to the owner by this process.
type Episode = (AgentIdV1, String, String);

/// Recovery's reader of the Host pass.
pub(crate) struct NativeFailures {
    wake: mpsc::UnboundedSender<AgentIdV1>,
    sent: BTreeSet<Episode>,
    /// The open episodes this pass read.
    failing: BTreeSet<Episode>,
    /// The Agents of this pass whose switched runtime the owner waits on.
    watched: BTreeSet<AgentIdV1>,
}

impl NativeFailures {
    pub(crate) fn new(wake: mpsc::UnboundedSender<AgentIdV1>) -> Self {
        Self {
            wake,
            sent: BTreeSet::new(),
            failing: BTreeSet::new(),
            watched: BTreeSet::new(),
        }
    }
}

impl HostReader for NativeFailures {
    fn wants(
        &mut self,
        state: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        if !agent.recovery_candidate {
            return false;
        }
        // An unfinished attempt is the owner's until it settles, and is only
        // probed while the owner waits for its Host to change.
        if agent.unfinished_attempt {
            if !authority.is_some_and(|authority| {
                state
                    .native_recovery_watches
                    .watches(&agent.agent_id, &authority.terminal_epoch)
            }) {
                let _ = self.wake.send(agent.agent_id.clone());
                return false;
            }
            self.watched.insert(agent.agent_id.clone());
        }
        true
    }

    fn read(&mut self, state: &ServiceState, reading: &HostReading) {
        if self.watched.contains(&reading.agent_id) {
            if !state
                .native_recovery_watches
                .saw(&reading.agent_id, reading.runtime.revision())
            {
                let _ = self.wake.send(reading.agent_id.clone());
            }
            return;
        }
        let Some(attention_id) = recoverable_failure(&reading.runtime) else {
            return;
        };
        let episode = (
            reading.agent_id.clone(),
            reading.terminal_epoch().to_owned(),
            attention_id,
        );
        if !self.sent.contains(&episode) {
            let _ = self.wake.send(episode.0.clone());
        }
        self.failing.insert(episode);
    }

    fn finish(&mut self, complete: bool) {
        let failing = std::mem::take(&mut self.failing);
        self.watched.clear();
        // Each episode is sent at most once per process; one that ended is
        // forgotten, so the set only holds failures that are still open.
        if complete {
            self.sent = failing;
        }
    }
}

/// One pass with recovery as its only reader.
#[cfg(test)]
pub(crate) async fn scan(
    state: &ServiceState,
    wake: &mpsc::UnboundedSender<AgentIdV1>,
    sent: &mut BTreeSet<Episode>,
) -> Result<(), &'static str> {
    let mut failures = NativeFailures {
        sent: std::mem::take(sent),
        ..NativeFailures::new(wake.clone())
    };
    let outcome = crate::host_pass::HostPass::default()
        .read(state, &mut [&mut failures as &mut dyn HostReader])
        .await;
    *sent = failures.sent;
    outcome
}

/// The open episode this state shows whose failure another account can
/// continue, by the same rule the owner's exact inspection applies.
fn recoverable_failure(runtime: &AgentRuntimeState) -> Option<String> {
    let (reason, _) = runtime.settled_reason()?;
    reason.account_recovery_cause()?;
    runtime.attention_id().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentNativeTurnFailureV1, AgentRecoveryStopV1, AgentRecoveryStore, AgentTurnFailureReasonV1,
    };

    use super::super::target_wait::TargetFacts;
    use super::*;
    use crate::hmux_session_inspection::HmuxSessionInspection;
    use crate::host_pass::HostPass;
    use crate::host_pass::tests::{FakeHosts, RECOVERING, resting, usage_limit};

    fn failure(state: serde_json::Value) -> Option<String> {
        recoverable_failure(&serde_json::from_value(state).ok()?)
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

    /// The Agents one pass woke the owner for.
    async fn scan_wakes(hosts: &FakeHosts, sent: &mut BTreeSet<Episode>) -> Vec<String> {
        let (wake, mut woken) = mpsc::unbounded_channel();
        scan(&hosts.state, &wake, sent).await.unwrap();
        drain(&mut woken)
    }

    /// One pass of a reader that lives across passes, and the Agents it
    /// woke the owner for.
    async fn read_with(
        hosts: &FakeHosts,
        failures: &mut NativeFailures,
        woken: &mut mpsc::UnboundedReceiver<AgentIdV1>,
    ) -> Vec<String> {
        HostPass::default()
            .read(&hosts.state, &mut [failures as &mut dyn HostReader])
            .await
            .unwrap();
        drain(woken)
    }

    fn drain(woken: &mut mpsc::UnboundedReceiver<AgentIdV1>) -> Vec<String> {
        std::iter::from_fn(|| woken.try_recv().ok())
            .map(|agent_id| agent_id.as_str().to_owned())
            .collect()
    }

    const NOBODY: [&str; 0] = [];

    #[tokio::test]
    async fn a_failure_wakes_the_owner_once_while_it_stands() {
        let mut hosts = FakeHosts::new().await;
        for name in ["a", "b"] {
            hosts.add(name, RECOVERING).await;
            hosts.show(name, resting(1));
        }
        hosts.show("a", usage_limit("attention-3"));
        let mut sent = BTreeSet::new();
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["a"]);
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
        hosts.show("a", usage_limit("attention-4"));
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["a"]);
        // An episode that ended is forgotten.
        hosts.show("a", resting(5));
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
        hosts.show("a", usage_limit("attention-4"));
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["a"]);
        // So is one a pass could not read.
        hosts.print(None);
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
        hosts.show("b", resting(1));
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["a"]);
        // A pass cut short keeps what was sent.
        hosts.print(Some("{}"));
        let (wake, _woken) = mpsc::unbounded_channel();
        assert!(scan(&hosts.state, &wake, &mut sent).await.is_err());
        hosts.show("b", resting(1));
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
    }

    /// The owner's attempt for a usage limit `a` reached at `attention-3`,
    /// before it settles.
    async fn unfinished_attempt(hosts: &FakeHosts, agent_id: &AgentIdV1) -> String {
        let failure = AgentNativeTurnFailureV1 {
            terminal_epoch: "a-terminal".into(),
            attention_id: "attention-3".into(),
            reason: AgentTurnFailureReasonV1::UsageLimit,
            observed_at_ms: 200,
            turn_completed_count: Some(1),
            limit_resets_at_ms: None,
            source_credential_generation: None,
        };
        hosts
            .state
            .store
            .prepare_agent_recovery(agent_id, 300, Some(&failure))
            .await
            .unwrap()
            .unwrap()
            .attempt_id()
            .to_owned()
    }

    /// The owner waits on the Host of `a` as it saw it at `revision`.
    fn watch(hosts: &FakeHosts, agent_id: &AgentIdV1, revision: u32) {
        let seen: HmuxSessionInspection = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "session_id": "a-session",
            "workspace_id": "a-workspace",
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": RECOVERING,
            "runner_principal": "a-runner",
            "runner_instance": "a-instance",
            "channel_epoch": "1",
            "host_instance_id": "a-host",
            "terminal_epoch": "a-terminal",
            "output_seq": "9",
            "health": "healthy",
            "agentRuntimeState": resting(revision),
        }))
        .unwrap();
        hosts.state.native_recovery_watches.wait(
            agent_id,
            "a-terminal",
            Some((&seen, TargetFacts::of(&seen, true))),
        );
    }

    #[tokio::test]
    async fn an_unfinished_attempt_wakes_the_owner_unprobed_until_the_owner_watches_its_host() {
        let mut hosts = FakeHosts::new().await;
        let agent_id = hosts.add("a", RECOVERING).await;
        hosts.show("a", usage_limit("attention-3"));
        unfinished_attempt(&hosts, &agent_id).await;
        let mut sent = BTreeSet::new();
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["a"]);
        assert_eq!(hosts.probes(), Vec::<Vec<String>>::new());

        // The owner waits on the Host as it saw it: only a change wakes it.
        hosts.show("a", resting(3));
        watch(&hosts, &agent_id, 3);
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
        assert_eq!(hosts.probes(), [["a"]]);
        hosts.show("a", resting(4));
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["a"]);
    }

    /// Recovery still owns an unfinished attempt of an Agent the Host pass
    /// archived, so the pass still probes its Host while the owner watches it.
    #[tokio::test]
    async fn an_archived_agent_with_an_unfinished_attempt_is_still_probed() {
        use dure_app::DomainStore;

        let mut hosts = FakeHosts::new().await;
        let agent_id = hosts.add("a", RECOVERING).await;
        hosts.show("a", resting(3));
        unfinished_attempt(&hosts, &agent_id).await;
        watch(&hosts, &agent_id, 3);
        let authority = hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap();
        hosts.state.host_absences.record(&authority);
        let mut sent = BTreeSet::new();
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
        assert_eq!(hosts.probes(), [["a"]]);
    }

    /// A pass forgets which Agents it watched: once the attempt settled, a
    /// failure of the same Agent is an episode like any other.
    #[tokio::test]
    async fn an_agent_watched_in_one_pass_is_read_for_failures_once_its_attempt_settled() {
        let mut hosts = FakeHosts::new().await;
        let agent_id = hosts.add("a", RECOVERING).await;
        hosts.show("a", resting(3));
        let attempt_id = unfinished_attempt(&hosts, &agent_id).await;
        watch(&hosts, &agent_id, 3);
        let (wake, mut woken) = mpsc::unbounded_channel();
        let mut failures = NativeFailures::new(wake);
        assert_eq!(read_with(&hosts, &mut failures, &mut woken).await, NOBODY);

        hosts
            .state
            .store
            .stop_agent_recovery(&attempt_id, &AgentRecoveryStopV1::Superseded)
            .await
            .unwrap();
        hosts.state.native_recovery_watches.settle(&agent_id);
        hosts.show("a", usage_limit("attention-4"));
        assert_eq!(read_with(&hosts, &mut failures, &mut woken).await, ["a"]);
        assert_eq!(read_with(&hosts, &mut failures, &mut woken).await, NOBODY);
        assert!(failures.sent.contains(&(
            agent_id,
            "a-terminal".to_owned(),
            "attention-4".to_owned()
        )));
    }
}
