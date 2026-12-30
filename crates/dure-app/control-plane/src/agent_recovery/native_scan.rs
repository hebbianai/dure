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
//!
//! An Agent of a provider that reports its quotas per group of models (agy,
//! #1925) is read whatever its provider's policy, and a turn its Host saw
//! end on an error with no reason is an episode too: the owner decides from
//! the account's usage reading whether it was the group's limit. While a
//! newer reading may decide such an episode again, a pass wakes the owner
//! again once the app wrote its readings since, and the owner compares the
//! account's reading with the one it decided on.
//!
//! A provider error may pass by itself (#4529), whatever the policy, so every
//! Agent the pass lists is read for one. The pass lists each open native
//! terminal Agent for `host_pass::ProviderConversations` anyway.

use std::collections::BTreeSet;
use std::sync::Arc;

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentTurnFailureReasonV1};
use dure_app_sqlite::NativeTerminalAgentV1;
use tokio::sync::mpsc;

use super::limit_episodes::{Episode, LimitEpisodes};
use super::target_wait::TargetWatches;
use crate::ServiceState;
use crate::hmux_session_inspection::AgentRuntimeState;
use crate::host_pass::{HostReader, HostReading};

/// Recovery's reader of the Host pass.
pub(crate) struct NativeFailures {
    wake: mpsc::UnboundedSender<AgentIdV1>,
    /// The Host failure episodes already sent to the owner by this process.
    sent: BTreeSet<Episode>,
    /// The open episodes this pass read.
    failing: BTreeSet<Episode>,
    /// Open native terminal Agents listed in this pass, so `finish` forgets
    /// limit-menu reset records only for Agents no longer open (not skipped or
    /// transiently unreachable ones).
    listed_agents: BTreeSet<AgentIdV1>,
    /// The Agents of this pass whose switched runtime the owner waits on.
    watched: BTreeSet<AgentIdV1>,
    /// The watched Agents this pass read unchanged.
    unchanged_watched: BTreeSet<AgentIdV1>,
    /// The Agents of this pass whose provider has an active recovery policy
    /// or an unfinished attempt.
    recovering: BTreeSet<AgentIdV1>,
    /// The Agents of this pass whose provider reports its quotas per group
    /// of models.
    quota_groups: BTreeSet<AgentIdV1>,
    /// The Agents of this pass whose provider writes limit messages beside a
    /// terminal dialog (#2662, #4592), whether recovery is on or off.
    dialogs: BTreeSet<AgentIdV1>,
    limits: LimitEpisodes,
    watches: Arc<TargetWatches>,
}

impl NativeFailures {
    pub(crate) fn new(
        wake: mpsc::UnboundedSender<AgentIdV1>,
        limits: LimitEpisodes,
        watches: Arc<TargetWatches>,
    ) -> Self {
        Self {
            wake,
            sent: BTreeSet::new(),
            failing: BTreeSet::new(),
            listed_agents: BTreeSet::new(),
            watched: BTreeSet::new(),
            unchanged_watched: BTreeSet::new(),
            recovering: BTreeSet::new(),
            quota_groups: BTreeSet::new(),
            dialogs: BTreeSet::new(),
            limits,
            watches,
        }
    }
}

impl HostReader for NativeFailures {
    fn widens(&mut self, _state: &ServiceState) -> bool {
        true
    }

    fn wants(
        &mut self,
        state: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        self.listed_agents.insert(agent.agent_id.clone());
        if let Some(waiting) = state.rehost_watches.waiting(&agent.agent_id, authority) {
            if waiting {
                return false;
            }
            // The same failure still needs its first attempt.
            self.sent
                .retain(|(agent_id, ..)| agent_id != &agent.agent_id);
        }
        if agent.recovery_candidate {
            self.recovering.insert(agent.agent_id.clone());
        }
        let reads_limit_dialogs =
            dure_provider_profile::transcript::writes_api_errors(agent.provider_id.as_str());
        if agent.reads_quota_groups {
            self.quota_groups.insert(agent.agent_id.clone());
        } else if reads_limit_dialogs {
            self.dialogs.insert(agent.agent_id.clone());
        }
        // An unfinished attempt is the owner's until it settles, and is only
        // probed while the owner waits for its Host to change.
        if agent.unfinished_attempt {
            if !authority.is_some_and(|authority| {
                self.watches
                    .watches(&agent.agent_id, &authority.terminal_epoch)
            }) {
                let _ = self.wake.send(agent.agent_id.clone());
                return false;
            }
            self.watched.insert(agent.agent_id.clone());
        }
        true
    }

    fn read(&mut self, _state: &ServiceState, reading: &HostReading) {
        let open_limit_menu = reading
            .runtime
            .limit_menu_since_unix_ms()
            .map(|since| (reading.terminal_epoch(), since));
        self.limits
            .saw_limit_menu(&reading.agent_id, open_limit_menu);
        if self.watched.contains(&reading.agent_id) {
            if self.watches.read(reading) {
                self.unchanged_watched.insert(reading.agent_id.clone());
            }
            return;
        }
        // An episode only a usage reading, or the provider's own records,
        // make a limit: agy's error with no reason, or another provider's
        // dialog, which the owner reads once, and again on a newer reading.
        let untyped = if self.quota_groups.contains(&reading.agent_id) {
            reading.runtime.settled_untyped_error().map(str::to_owned)
        } else if self.dialogs.contains(&reading.agent_id) {
            self.dialog_or_after(reading)
        } else {
            None
        };
        // One that Claude's own records say passes by itself, or not.
        let untyped = untyped.or_else(|| provider_error(&reading.runtime));
        self.limits.saw(
            &reading.agent_id,
            untyped
                .as_deref()
                .map(|attention_id| (reading.terminal_epoch(), attention_id)),
        );
        let recoverable = recoverable_failure(&reading.runtime)
            .filter(|_| self.recovering.contains(&reading.agent_id));
        let Some(attention_id) = recoverable.or(untyped) else {
            return;
        };
        let episode = (
            reading.agent_id.clone(),
            reading.terminal_epoch().to_owned(),
            attention_id,
        );
        if !self.sent.contains(&episode) || self.limits.awaits_reading(&episode) {
            let _ = self.wake.send(episode.0.clone());
        }
        self.failing.insert(episode);
    }

    fn finish(&mut self, complete: bool) {
        let failing = std::mem::take(&mut self.failing);
        let listed_agents = std::mem::take(&mut self.listed_agents);
        let unchanged = std::mem::take(&mut self.unchanged_watched);
        self.watched.clear();
        self.recovering.clear();
        self.quota_groups.clear();
        if complete {
            self.limits.retain_dialog_turns(&self.dialogs);
            self.limits.retain_limit_menu_agents(&listed_agents);
        }
        self.dialogs.clear();
        for agent_id in self.watches.finish(&unchanged, complete) {
            let _ = self.wake.send(agent_id);
        }
        // Each episode is sent at most once per process, unless a newer
        // usage reading may decide it again; one that ended is forgotten, so
        // the set only holds failures that are still open, and so do the
        // decisions.
        if complete {
            self.limits.retain_open(&failing);
            self.sent = failing;
        }
    }
}

impl NativeFailures {
    /// The dialog the Agent's Host waits on, or the one it waited on over the
    /// turn it reads as working once that dialog was closed: the episode
    /// stays the dialog's. Any other turn is no such episode.
    fn dialog_or_after(&self, reading: &HostReading) -> Option<String> {
        let epoch = reading.terminal_epoch();
        if let Some(attention_id) = reading.runtime.terminal_dialog() {
            match reading.runtime.dialog_turn() {
                Some(turn) => self
                    .limits
                    .saw_dialog(&reading.agent_id, epoch, turn, attention_id),
                None => self.limits.dialog_turn_ended(&reading.agent_id),
            }
            return Some(attention_id.to_owned());
        }
        let after = reading
            .runtime
            .working_turn()
            .and_then(|turn| self.limits.dialog_of(&reading.agent_id, epoch, turn));
        if after.is_none() && reading.runtime.attention_id().is_none() {
            // That turn ended, or another terminal runs.
            self.limits.dialog_turn_ended(&reading.agent_id);
        }
        after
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
        ..NativeFailures::new(
            wake.clone(),
            state.native_limits.clone(),
            Arc::clone(&state.native_recovery_watches),
        )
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

/// The open episode of a turn that settled on a provider error.
fn provider_error(runtime: &AgentRuntimeState) -> Option<String> {
    let (reason, _) = runtime.settled_reason()?;
    (reason == AgentTurnFailureReasonV1::ProviderError)
        .then(|| runtime.attention_id().map(str::to_owned))
        .flatten()
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use dure_app::{AgentNativeTurnFailureV1, AgentRecoveryStopV1, AgentRecoveryStore};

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

    #[test]
    fn an_error_with_no_reason_is_an_episode_of_its_own() {
        let untyped = |state: serde_json::Value| {
            serde_json::from_value::<AgentRuntimeState>(state)
                .unwrap()
                .settled_untyped_error()
                .map(str::to_owned)
        };
        // agy names no reason; one this backend does not know reads the same.
        for detail in [None, Some(("turn_failure", "a_future_reason"))] {
            assert_eq!(
                untyped(runtime_state("error", detail)).as_deref(),
                Some("attention-3")
            );
        }
        // A typed reason is the Host's own, recoverable or not.
        for reason in ["usage_limit", "provider_error"] {
            assert_eq!(
                untyped(runtime_state("error", Some(("turn_failure", reason)))),
                None
            );
        }
        let mut busy = runtime_state("error", None);
        busy["background_work"] = true.into();
        assert_eq!(untyped(busy), None);
        assert_eq!(untyped(runtime_state("input_required", None)), None);
    }

    /// Only a provider that reports its quotas per group of models has an
    /// error with no reason read, whatever its policy.
    #[tokio::test]
    async fn an_error_with_no_reason_wakes_the_owner_only_for_quota_groups() {
        let mut hosts = FakeHosts::new().await;
        hosts.add("a", RECOVERING).await;
        hosts.add("g", "antigravity").await;
        let mut error = resting(3);
        error["attention"] = "error".into();
        error["attention_id"] = "attention-3".into();
        for name in ["a", "g"] {
            hosts.show(name, error.clone());
        }
        let mut sent = BTreeSet::new();
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["g"]);
        assert_eq!(hosts.probes(), [["a", "g"]]);
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
        // While a newer reading may decide it, and whether the app wrote
        // one since cannot be told, each pass asks the owner again.
        let g = AgentIdV1::new("g").unwrap();
        let limits = hosts.state.native_limits.clone();
        limits.decide(
            &g,
            "g-terminal",
            "attention-3",
            super::super::limit_episodes::LimitDecisionV1::Undecided { read_at_ms: None },
            None,
        );
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["g"]);
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["g"]);
        // Its next episode drops that decision.
        error["attention_id"] = "attention-4".into();
        hosts.show("g", error);
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["g"]);
        assert!(!limits.unchanged(&g, None, None, None));
        assert_eq!(scan_wakes(&hosts, &mut sent).await, NOBODY);
    }

    /// A provider error may pass by itself, so it wakes the owner once whatever
    /// the policy (#4529); any other failure of such an Agent wakes nobody.
    #[tokio::test]
    async fn a_provider_error_wakes_the_owner_without_a_policy() {
        let mut hosts = FakeHosts::new().await;
        for (name, reason) in [("x", "provider_error"), ("y", "usage_limit")] {
            hosts.add(name, "claude").await;
            hosts.show(name, runtime_state("error", Some(("turn_failure", reason))));
        }
        let (wake, mut woken) = mpsc::unbounded_channel();
        let mut failures = NativeFailures::new(
            wake,
            hosts.state.native_limits.clone(),
            Arc::clone(&hosts.state.native_recovery_watches),
        );
        for expected in [vec!["x"], vec![]] {
            HostPass::default()
                .read(
                    &hosts.state,
                    &mut [
                        &mut failures as &mut dyn HostReader,
                        &mut crate::host_pass::ProviderConversations as &mut dyn HostReader,
                    ],
                )
                .await
                .unwrap();
            assert_eq!(drain(&mut woken), expected);
        }
    }

    /// An Agent listed only because its provider reports quota groups costs
    /// only its own reading when its authority cannot be read; a policy's
    /// candidate still fails the pass, as before.
    #[tokio::test]
    async fn an_unreadable_quota_group_agent_without_a_policy_skips_only_itself() {
        let mut hosts = FakeHosts::new().await;
        hosts.add("a", RECOVERING).await;
        hosts.add("g", "antigravity").await;
        hosts.show("a", usage_limit("attention-3"));
        hosts.corrupt_authority("g").await;
        let mut sent = BTreeSet::new();
        assert_eq!(scan_wakes(&hosts, &mut sent).await, ["a"]);
        assert_eq!(hosts.probes(), [["a"]]);
        hosts.mend_authority("g").await;
        hosts.corrupt_authority("a").await;
        let (wake, _woken) = mpsc::unbounded_channel();
        assert_eq!(
            scan(&hosts.state, &wake, &mut sent).await,
            Err("host_pass_store_failed")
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
            go_on_window: None,
        };
        hosts
            .state
            .store
            .prepare_agent_recovery(agent_id, 300, Some((&failure).into()))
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

        // A watched Host that stops answering in a complete pass also wakes
        // the owner under the shared complete-pass rule (#2172).
        watch(&hosts, &agent_id, 4);
        hosts.print(None);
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
        let mut failures = NativeFailures::new(
            wake,
            hosts.state.native_limits.clone(),
            Arc::clone(&hosts.state.native_recovery_watches),
        );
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
