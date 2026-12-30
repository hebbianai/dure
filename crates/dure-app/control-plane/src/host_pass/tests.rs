//! The pass over a real store and a scripted `hmux`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentInteractionProfileV1,
    AgentRecordV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionStore, ProviderIdV1,
    ProviderPermissionModeV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1,
    ProviderRecoveryStore, RuntimeKindIdV1, SessionBindingRecordV1, WorkspaceIdV1,
};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::fixture_executable::write_fixture_executable;

/// A provider whose policy switches accounts.
pub(crate) const RECOVERING: &str = "codex";
/// A provider without a recovery policy.
pub(crate) const OTHER: &str = "claude";

/// A backend whose `hmux` answers each probe batch with what the test's
/// Hosts show and records the sessions each batch asked for. The Agent
/// named `a` runs in session `a-session`, at terminal epoch `a-terminal`.
/// `hmux session show` answers a session's exact Host once a test
/// [`FakeHosts::inspect`]s it.
pub(crate) struct FakeHosts {
    _root: TempDir,
    pub(crate) state: ServiceState,
    receipt: PathBuf,
    calls: PathBuf,
    /// The sessions `hmux session show` was asked for.
    inspected: PathBuf,
    shown: BTreeMap<String, Value>,
}

impl FakeHosts {
    pub(crate) async fn new() -> Self {
        let (root, mut state) = crate::service_fixture::goal_runtime_fixture().await;
        let receipt = root.path().join("probe-receipt.json");
        let calls = root.path().join("probe-calls");
        let inspected = root.path().join("show-calls");
        let hmux = root.path().join("hosts-hmux");
        write_fixture_executable(
            &hmux,
            format!(
                "#!/bin/sh\nif [ \"$5\" = show ]; then printf '%s\\n' \"$6\" >> '{inspected}'; \
                 if [ -e '{root}/show-'\"$6\" ]; then exec cat '{root}/show-'\"$6\"; fi; fi\n\
                 printf '%s\\n' \"$7\" >> '{calls}'\ncat '{receipt}'\n",
                inspected = inspected.display(),
                root = root.path().display(),
                calls = calls.display(),
                receipt = receipt.display()
            ),
        );
        state.hmux_identity = crate::resolve_hmux_toolchain_identity(
            &hmux,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: ProviderIdV1::new(RECOVERING).unwrap(),
                    expected_revision: 0,
                    idempotency_key: "host-pass-policy".into(),
                    enabled: true,
                    accounts: ["account-a", "account-b"]
                        .into_iter()
                        .map(|reference| ProviderRecoveryAccountV1 {
                            profile: dure_app::ProviderCredentialProfileV1 {
                                schema_version: 1,
                                provider_id: ProviderIdV1::new(RECOVERING).unwrap(),
                                reference_id: reference.into(),
                                credential_generation: format!("{reference}-generation"),
                            },
                            name: reference.into(),
                        })
                        .collect(),
                    continue_after_reset: false,
                    groups: Vec::new(),
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                100,
            )
            .await
            .unwrap();
        let hosts = Self {
            _root: root,
            state,
            receipt,
            calls,
            inspected,
            shown: BTreeMap::new(),
        };
        hosts.write();
        hosts
    }

    /// The backend as its watches share it, and the folder it lives in. What
    /// the Hosts show stays as it is.
    pub(crate) fn share(self) -> (Arc<ServiceState>, TempDir) {
        (Arc::new(self.state), self._root)
    }

    /// An open native terminal Agent of `provider` on account A, whose Host
    /// shows nothing yet.
    pub(crate) async fn add(&self, name: &str, provider: &str) -> AgentIdV1 {
        self.add_on(
            name,
            provider,
            AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-a".into(),
                credential_generation: Some("account-a-generation".into()),
            },
            None,
        )
        .await
    }

    /// [`FakeHosts::add`] on `login`, the account A it names, running `model`.
    pub(crate) async fn add_on(
        &self,
        name: &str,
        provider: &str,
        login: AgentExecutionProfileV1,
        model: Option<&str>,
    ) -> AgentIdV1 {
        let agent_id = AgentIdV1::new(name).unwrap();
        let provider_id = ProviderIdV1::new(provider).unwrap();
        let store = &self.state.store;
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: provider_id.clone(),
                display_name: name.into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                provider_id,
                interaction_profile: AgentInteractionProfileV1::NativeCli,
                execution_profile: login,
                permission_mode: ProviderPermissionModeV1::Default,
                model: model
                    .map(|model| dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                binding: SessionBindingRecordV1 {
                    agent_id: agent_id.clone(),
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    session_id: format!("{name}-session"),
                    provider_conversation_id: None,
                    credential_reference_id: Some("account-a".into()),
                    binding_generation: 1,
                    bound_at_ms: 1,
                },
                runtime_workspace_id: format!("{name}-workspace"),
                runner_principal: format!("{name}-runner"),
                runner_instance: format!("{name}-instance"),
                channel_epoch: "1".into(),
                host_instance_id: format!("{name}-host"),
                terminal_epoch: format!("{name}-terminal"),
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        agent_id
    }

    /// The Host of `name` answers healthy with `runtime` as its agent's state.
    pub(crate) fn show(&mut self, name: &str, runtime: Value) {
        self.answer(name, healthy(name, runtime));
    }

    /// `hmux session show` answers the exact Host of `name`, which runs
    /// `provider`, with `runtime` as its agent's state: it names the
    /// conversation `name-conversation` and no typed input is pending.
    pub(crate) fn inspect(&self, name: &str, provider: &str, runtime: &Value) {
        let mut runtime = runtime.clone();
        runtime["terminal_epoch"] = format!("{name}-terminal").into();
        let exact = json!({
            "session_id": format!("{name}-session"),
            "workspace_id": format!("{name}-workspace"),
            "runner_principal": format!("{name}-runner"),
            "runner_instance": format!("{name}-instance"),
            "channel_epoch": "1",
            "host_instance_id": format!("{name}-host"),
            "terminal_epoch": format!("{name}-terminal"),
        });
        let mut identity = exact.clone();
        identity["provider_id"] = provider.into();
        identity["conversation_id"] = format!("{name}-conversation").into();
        let mut inspection = exact;
        for (field, value) in [
            ("schema_version", json!(1)),
            ("session_class", json!("managed")),
            ("lifecycle", json!("ready")),
            ("provider_id", json!(provider)),
            ("output_seq", json!("9")),
            ("health", json!("healthy")),
            (
                "capabilities",
                json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]),
            ),
            ("controllerInputPending", json!(false)),
            ("agentRuntimeState", runtime),
            ("providerConversationIdentity", identity),
        ] {
            inspection[field] = value;
        }
        fs::write(
            self._root.path().join(format!("show-{name}-session")),
            inspection.to_string(),
        )
        .unwrap();
    }

    /// `hmux session show` reads the Host of `name` as `health`: `unprobed`
    /// when it answers too late, `stale_transport` when nobody is there.
    pub(crate) fn inspect_unanswered(&self, name: &str, health: &str) {
        let shown = self._root.path().join(format!("show-{name}-session"));
        let mut inspection: Value = serde_json::from_slice(&fs::read(&shown).unwrap()).unwrap();
        inspection["health"] = health.into();
        fs::write(shown, inspection.to_string()).unwrap();
    }

    /// How many times `hmux session show` was asked since the last call.
    pub(crate) fn inspections(&self) -> usize {
        let calls = fs::read_to_string(&self.inspected).unwrap_or_default();
        let _ = fs::remove_file(&self.inspected);
        calls.lines().count()
    }

    /// The Host of `name` answers with `result` as its probe result.
    pub(crate) fn answer(&mut self, name: &str, result: Value) {
        self.answer_each([(name.to_owned(), result)]);
    }

    /// Each Host named answers with its probe result.
    fn answer_each(&mut self, results: impl IntoIterator<Item = (String, Value)>) {
        self.shown.extend(results);
        self.write();
    }

    /// The checkpoint of `name` names the conversation `name-conversation`,
    /// which recovery needs to move its agent to another account.
    pub(crate) async fn converse(&self, name: &str) {
        let store = &self.state.store;
        let current = store
            .agent_checkpoint_binding_authority(&AgentIdV1::new(name).unwrap())
            .await
            .unwrap()
            .unwrap();
        store
            .converge_agent_checkpoint_provider_conversation(
                &current,
                &format!("{name}-conversation"),
            )
            .await
            .unwrap();
    }

    /// `name` resumes: a new Host generation replaces the one its checkpoint
    /// named, as Resume and rehost publish it.
    async fn resume(&self, name: &str) {
        let agent_id = AgentIdV1::new(name).unwrap();
        let store = &self.state.store;
        let current = store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                binding: SessionBindingRecordV1 {
                    binding_generation: current.binding.binding_generation + 1,
                    ..current.binding.clone()
                },
                host_instance_id: format!("{name}-host-resumed"),
                terminal_epoch: format!("{name}-terminal-resumed"),
                updated_at_ms: current.updated_at_ms + 1,
                ..current
            })
            .await
            .unwrap();
    }

    /// The Host of `name` no longer answers.
    pub(crate) fn silence(&mut self, name: &str) {
        self.shown.remove(name);
        self.write();
    }

    /// The checkpoint authority of `name` can no longer be read: its runner
    /// principal is no identifier.
    pub(crate) async fn corrupt_authority(&self, name: &str) {
        self.set_runner_principal(name, "").await;
        let agent_id = AgentIdV1::new(name).unwrap();
        assert!(
            self.state
                .store
                .agent_checkpoint_binding_authority(&agent_id)
                .await
                .is_err()
        );
    }

    /// The checkpoint authority of `name` can be read again.
    pub(crate) async fn mend_authority(&self, name: &str) {
        self.set_runner_principal(name, &format!("{name}-runner"))
            .await;
        let agent_id = AgentIdV1::new(name).unwrap();
        assert!(
            self.state
                .store
                .agent_checkpoint_binding_authority(&agent_id)
                .await
                .unwrap()
                .is_some()
        );
    }

    /// How many times `hmux` ran since the last call to [`Self::probes`].
    fn calls(&self) -> usize {
        fs::read_to_string(&self.calls)
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// The Agents the Host pass archived, in Agent order.
    fn archived(&self) -> Vec<String> {
        self.state.host_absences.archived()
    }

    /// Binds `name` to the session of `other`, as a legacy duplicate is,
    /// keeping its own Host generation.
    pub(crate) async fn share_session(&self, name: &str, other: &str) {
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(self.state.store.database_path()),
        )
        .await
        .unwrap();
        for statement in [
            "UPDATE session_bindings SET session_id = \
             (SELECT session_id FROM session_bindings WHERE agent_id = ?2) WHERE agent_id = ?1",
            "UPDATE agent_checkpoint_binding_authorities SET (session_id, \
             runtime_workspace_id) = (SELECT session_id, runtime_workspace_id \
             FROM agent_checkpoint_binding_authorities WHERE agent_id = ?2) \
             WHERE agent_id = ?1",
        ] {
            sqlx::query(statement)
                .bind(name)
                .bind(other)
                .execute(&pool)
                .await
                .unwrap();
        }
        pool.close().await;
    }

    async fn set_runner_principal(&self, name: &str, principal: &str) {
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(self.state.store.database_path()),
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE agent_checkpoint_binding_authorities SET runner_principal = ?2 \
             WHERE agent_id = ?1",
        )
        .bind(name)
        .bind(principal)
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
    }

    /// `hmux` prints `payload` in place of a receipt, or fails when `None`.
    pub(crate) fn print(&self, payload: Option<&str>) {
        match payload {
            Some(payload) => fs::write(&self.receipt, payload).unwrap(),
            None => fs::remove_file(&self.receipt).unwrap(),
        }
    }

    fn write(&self) {
        let receipt = json!({ "results": self.shown.values().collect::<Vec<_>>() });
        fs::write(&self.receipt, receipt.to_string()).unwrap();
    }

    /// The Agents each probe batch since the last call asked for, in order.
    /// Only while no read runs: a batch that starts between the read and the
    /// removal of its file is lost.
    pub(crate) fn probes(&self) -> Vec<Vec<String>> {
        let calls = fs::read_to_string(&self.calls).unwrap_or_default();
        let _ = fs::remove_file(&self.calls);
        calls
            .lines()
            .map(|line| {
                serde_json::from_str::<Vec<Value>>(line)
                    .unwrap()
                    .iter()
                    .map(|target| {
                        let session = target["sessionId"].as_str().unwrap();
                        session.strip_suffix("-session").unwrap().to_owned()
                    })
                    .collect()
            })
            .collect()
    }
}

/// The probe result for the Host of `name` with `status`, of the generation
/// its checkpoint names. A session with no Host record names none.
pub(crate) fn probed(name: &str, status: &str) -> Value {
    let mut result = json!({
        "sessionId": format!("{name}-session"),
        "workspaceId": format!("{name}-workspace"),
        "liveness": if status == "healthy" { "alive" } else { "dead" },
        "status": status,
    });
    if status != "not_found" {
        for (key, value) in [
            ("runnerPrincipal", format!("{name}-runner")),
            ("runnerInstance", format!("{name}-instance")),
            ("channelEpoch", "1".to_owned()),
            ("hostInstanceId", format!("{name}-host")),
            ("terminalEpoch", format!("{name}-terminal")),
        ] {
            result[key] = value.into();
        }
    }
    result
}

/// The Host of `name` healthy, with `runtime` as its agent's state.
fn healthy(name: &str, runtime: Value) -> Value {
    let mut result = probed(name, "healthy");
    result["outputSequence"] = "9".into();
    result["agentRuntimeState"] = runtime;
    result
}

/// An agent state at rest, at revision `revision`.
pub(crate) fn resting(revision: u32) -> Value {
    json!({
        "terminal_epoch": "terminal",
        "revision": revision.to_string(),
        "observed_through_output_seq": "9",
        "lifecycle": "running",
        "activity": "waiting",
        "attention": "none",
        "attention_id": null,
        "source": "provider_event",
        "turn_completed_count": "1",
    })
}

/// An agent state at work.
fn working() -> Value {
    let mut state = resting(2);
    state["activity"] = "working".into();
    state
}

/// A turn that settled on a usage limit, as episode `attention`.
pub(crate) fn usage_limit(attention: &str) -> Value {
    json!({
        "terminal_epoch": "terminal",
        "revision": "3",
        "observed_through_output_seq": "9",
        "lifecycle": "running",
        "activity": "waiting",
        "attention": "error",
        "attention_id": attention,
        "source": "provider_event",
        "turn_completed_count": "1",
        "turn_failure": "usage_limit",
    })
}

pub(crate) fn between_reader() -> impl HostReader {
    Recorder {
        between: true,
        ..Recorder::widening()
    }
}

/// Reads every Agent it is offered and keeps what each pass read.
#[derive(Default)]
struct Recorder {
    widens: bool,
    /// It reads between two passes.
    between: bool,
    reading: Vec<String>,
    /// Each ended pass: whether it was complete, and the Agents it read.
    passes: Vec<(bool, Vec<String>)>,
    /// Told each ended pass too.
    ended: Option<tokio::sync::mpsc::UnboundedSender<(bool, Vec<String>)>>,
    /// The Agents the pass skipped for an unreadable authority.
    unread: Vec<String>,
    /// The Agents the pass offered it, since a test last took them.
    offered: Vec<String>,
}

impl Recorder {
    fn widening() -> Self {
        Self {
            widens: true,
            ..Self::default()
        }
    }

    fn last(&self) -> (bool, Vec<String>) {
        self.passes.last().cloned().unwrap()
    }
}

impl HostReader for Recorder {
    fn widens(&mut self, _: &ServiceState) -> bool {
        self.widens
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        _: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        self.offered.push(agent.agent_id.as_str().into());
        true
    }

    fn unread(&mut self, _: &ServiceState, agent: &NativeTerminalAgentV1) {
        self.unread.push(agent.agent_id.as_str().into());
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        assert_eq!(
            reading.terminal_epoch(),
            format!("{}-terminal", reading.agent_id.as_str())
        );
        self.reading.push(reading.agent_id.as_str().into());
    }

    fn finish(&mut self, complete: bool) {
        let read = std::mem::take(&mut self.reading);
        if let Some(ended) = &self.ended {
            let _ = ended.send((complete, read.clone()));
        }
        self.passes.push((complete, read));
    }

    fn reads_between(&mut self, _: &ServiceState, _: Between) -> bool {
        self.between
    }

    fn reads_working(&self) -> bool {
        self.between
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// The Agents recovery woke the owner for since the last call.
fn woken(wakes: &mut tokio::sync::mpsc::UnboundedReceiver<AgentIdV1>) -> Vec<String> {
    std::iter::from_fn(|| wakes.try_recv().ok())
        .map(|agent_id| agent_id.as_str().to_owned())
        .collect()
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn without_a_widening_reader_the_pass_reads_only_recovery_candidates() {
    let mut hosts = FakeHosts::new().await;
    for (name, provider) in [("a", RECOVERING), ("b", OTHER), ("c", RECOVERING)] {
        hosts.add(name, provider).await;
        hosts.show(name, resting(1));
    }
    let mut recorder = Recorder::default();
    let mut pass = HostPass::default();
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a", "c"])]);
    assert_eq!(recorder.last(), (true, names(&["a", "c"])));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_widening_reader_reads_every_open_native_agent_and_recovery_still_reads_its_own() {
    let mut hosts = FakeHosts::new().await;
    for (name, provider) in [("a", RECOVERING), ("b", OTHER)] {
        hosts.add(name, provider).await;
        hosts.show(name, usage_limit("attention-3"));
    }
    let (wake, mut wakes) = tokio::sync::mpsc::unbounded_channel();
    let mut recovery = crate::agent_recovery::NativeFailures::new(
        wake,
        hosts.state.native_limits.clone(),
        Arc::clone(&hosts.state.native_recovery_watches),
    );
    let mut recorder = Recorder::widening();
    let mut pass = HostPass::default();
    pass.read(
        &hosts.state,
        &mut [
            &mut recovery as &mut dyn HostReader,
            &mut recorder as &mut dyn HostReader,
        ],
    )
    .await
    .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a", "b"])]);
    assert_eq!(recorder.last(), (true, names(&["a", "b"])));
    // Agent b fails the same way, but recovery does not cover its provider.
    assert_eq!(woken(&mut wakes), names(&["a"]));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn an_unreadable_authority_of_an_agent_only_the_widening_lists_skips_only_that_agent() {
    let mut hosts = FakeHosts::new().await;
    for (name, provider) in [("a", RECOVERING), ("b", OTHER)] {
        hosts.add(name, provider).await;
        hosts.show(name, usage_limit("attention-3"));
    }
    hosts.corrupt_authority("b").await;
    let (wake, mut wakes) = tokio::sync::mpsc::unbounded_channel();
    let mut recovery = crate::agent_recovery::NativeFailures::new(
        wake,
        hosts.state.native_limits.clone(),
        Arc::clone(&hosts.state.native_recovery_watches),
    );
    let mut recorder = Recorder::widening();
    let mut pass = HostPass::default();
    pass.read(
        &hosts.state,
        &mut [
            &mut recovery as &mut dyn HostReader,
            &mut recorder as &mut dyn HostReader,
        ],
    )
    .await
    .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
    assert_eq!(recorder.last(), (true, names(&["a"])));
    assert_eq!(recorder.unread, names(&["b"]));
    assert_eq!(woken(&mut wakes), names(&["a"]));

    // A candidate's unreadable authority still ends the pass, as it does
    // without the widening.
    hosts.corrupt_authority("a").await;
    assert_eq!(
        pass.read(
            &hosts.state,
            &mut [
                &mut recovery as &mut dyn HostReader,
                &mut recorder as &mut dyn HostReader,
            ],
        )
        .await,
        Err("host_pass_store_failed")
    );
    assert_eq!(recorder.last(), (false, Vec::new()));
    assert_eq!(hosts.probes(), Vec::<Vec<String>>::new());
}

/// Hmux refuses a batch that names a session twice, so Agents bound to one
/// session, such as legacy duplicates, share one target.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn agents_bound_to_one_session_are_probed_as_one_target() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b"] {
        hosts.add(name, OTHER).await;
    }
    hosts.share_session("b", "a").await;
    let shared = hosts
        .state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new("b").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared.binding.session_id, "a-session");
    hosts.show("a", resting(1));
    let mut recorder = Recorder::widening();
    HostPass::default()
        .read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    // Both are targets, under one name: unlike `[a, a]`, hmux takes it.
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
    // The Host answers for its own generation only.
    assert_eq!(recorder.last(), (true, names(&["a"])));
}

/// More Agents than one batch takes: the store lists them in pages, and the
/// pass probes each once, in two batches.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn more_agents_than_a_batch_are_listed_in_pages_and_probed_in_two_batches() {
    let mut hosts = FakeHosts::new().await;
    let every = (0..BATCH + 2)
        .map(|index| format!("agent-{index:03}"))
        .collect::<Vec<_>>();
    for name in &every {
        hosts.add(name, RECOVERING).await;
        hosts.show(name, resting(1));
    }
    let (first, second) = every.split_at(BATCH as usize);
    // Recovery's candidates, then every open native terminal Agent: here
    // the same Agents, through both lists.
    for mut recorder in [Recorder::default(), Recorder::widening()] {
        HostPass::default()
            .read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
            .await
            .unwrap();
        assert_eq!(hosts.probes(), [first.to_vec(), second.to_vec()]);
        assert_eq!(recorder.last(), (true, every.clone()));
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn each_pass_begins_one_agent_further_and_reads_every_agent_once() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b", "c"] {
        hosts.add(name, OTHER).await;
        hosts.show(name, resting(1));
    }
    let mut recorder = Recorder::widening();
    let mut pass = HostPass::default();
    for order in [["a", "b", "c"], ["b", "c", "a"]] {
        read_in(&mut pass, &mut recorder, &hosts, &order).await;
    }
    // The turn follows Agents, not places: an Agent listed before the next
    // start does not move it.
    hosts.add("aa", OTHER).await;
    hosts.show("aa", resting(1));
    for order in [
        ["c", "a", "aa", "b"],
        ["a", "aa", "b", "c"],
        ["aa", "b", "c", "a"],
    ] {
        read_in(&mut pass, &mut recorder, &hosts, &order).await;
    }
}

/// One pass that probes the Agents in `order` in one batch and reads each.
async fn read_in(pass: &mut HostPass, recorder: &mut Recorder, hosts: &FakeHosts, order: &[&str]) {
    pass.read(&hosts.state, &mut [&mut *recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(hosts.probes(), vec![names(order)]);
    assert_eq!(recorder.last(), (true, names(order)));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_host_that_does_not_answer_gives_no_reading() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b", "c", "d", "e"] {
        hosts.add(name, OTHER).await;
        hosts.show(name, resting(1));
    }
    // b's Host is not reached, c's state is unreadable, d answers for
    // another Host generation and e's Host is not healthy.
    hosts.silence("b");
    hosts.show("c", json!({ "lifecycle": "sleeping" }));
    let mut other_generation = hosts.shown["d"].clone();
    other_generation["terminalEpoch"] = "d-terminal-2".into();
    hosts.answer("d", other_generation);
    let mut unhealthy = hosts.shown["e"].clone();
    unhealthy["status"] = "unknown".into();
    hosts.answer("e", unhealthy);
    let mut recorder = Recorder::widening();
    let mut pass = HostPass::default();
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(recorder.last(), (true, names(&["a"])));

    // A batch `hmux` could not run reads nothing, and the pass goes on.
    hosts.print(None);
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(recorder.last(), (true, Vec::new()));
    // A receipt the pass cannot read ends it short.
    hosts.print(Some("{}"));
    assert_eq!(
        pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
            .await,
        Err("hmux_session_payload_invalid")
    );
    assert_eq!(recorder.last(), (false, Vec::new()));
}

/// Between two passes, the quick pace reads again only the Agents whose last
/// reading showed them working, for the readers that read between: a reader
/// that does not, as recovery, sees nothing of it. A wait is not work. It
/// moves no rotation, and with nobody working it asks nobody and probes
/// nothing.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn the_quick_pace_reads_only_the_working_agents_for_the_readers_that_read_between() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b", "c"] {
        hosts.add(name, OTHER).await;
    }
    hosts.show("a", resting(1));
    hosts.show("b", working());
    let mut waiting = working();
    waiting["attention"] = "approval_required".into();
    waiting["attention_id"] = "attention-1".into();
    hosts.show("c", waiting);
    let mut quick = Recorder {
        between: true,
        ..Recorder::widening()
    };
    let mut recovery = Recorder::default();
    let mut pass = HostPass::default();
    pass.read(
        &hosts.state,
        &mut [
            &mut quick as &mut dyn HostReader,
            &mut recovery as &mut dyn HostReader,
        ],
    )
    .await
    .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a", "b", "c"])]);

    let mut quick_read =
        async |hosts: &FakeHosts, quick: &mut Recorder, recovery: &mut Recorder| {
            pass.read_working(
                &hosts.state,
                &mut [
                    quick as &mut dyn HostReader,
                    recovery as &mut dyn HostReader,
                ],
            )
            .await
            .unwrap();
            hosts.probes()
        };
    assert_eq!(
        quick_read(&hosts, &mut quick, &mut recovery).await,
        vec![names(&["b"])]
    );
    assert_eq!(quick.last(), (false, names(&["b"])));
    // b rests: its last reading showed it working, so it is read once more.
    hosts.show("b", resting(3));
    assert_eq!(
        quick_read(&hosts, &mut quick, &mut recovery).await,
        vec![names(&["b"])]
    );
    assert_eq!(
        quick_read(&hosts, &mut quick, &mut recovery).await,
        Vec::<Vec<String>>::new()
    );
    assert_eq!(quick.passes.len(), 3, "nobody works: nobody is asked");
    assert_eq!(recovery.passes.len(), 1);

    // The next pass begins one Agent further, as without the quick reads.
    pass.read(
        &hosts.state,
        &mut [
            &mut quick as &mut dyn HostReader,
            &mut recovery as &mut dyn HostReader,
        ],
    )
    .await
    .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["b", "c", "a"])]);
}

/// Two readers read between passes, and one sits a quick read out, as the
/// phone hub's watch does while a screen is attached or its task is behind.
/// The working Agent keeps its quick pace for that reader.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_reader_that_sits_a_quick_read_out_keeps_its_quick_pace() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", working());
    let mut watch = Recorder {
        between: true,
        ..Recorder::widening()
    };
    let mut children = Recorder {
        between: true,
        ..Recorder::widening()
    };
    let mut pass = HostPass::default();
    pass.read(
        &hosts.state,
        &mut [
            &mut watch as &mut dyn HostReader,
            &mut children as &mut dyn HostReader,
        ],
    )
    .await
    .unwrap();
    for sits_out in [true, false] {
        watch.between = !sits_out;
        pass.read_working(
            &hosts.state,
            &mut [
                &mut watch as &mut dyn HostReader,
                &mut children as &mut dyn HostReader,
            ],
        )
        .await
        .unwrap();
        assert_eq!(children.last(), (false, names(&["a"])));
    }
    assert_eq!(watch.last(), (false, names(&["a"])));
    assert_eq!(watch.passes.len(), 2, "one pass and the quick read it took");
}

/// The loop, as the backend runs it: a pass at once, the Agent it is nudged
/// to read at once, and the Agents the pass read working at the quick pace,
/// all before the next pass. Nudges for one session that come before the
/// loop takes them are one read.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn the_loop_reads_a_nudged_agent_at_once_and_the_working_ones_at_the_quick_pace() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b"] {
        hosts.add(name, OTHER).await;
    }
    hosts.show("a", working());
    hosts.show("b", resting(1));
    let (ended, mut reads) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = Recorder {
        between: true,
        ended: Some(ended),
        ..Recorder::widening()
    };
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let mut readers = [&mut reader as &mut dyn HostReader];
    let reading = pass.keep_reading(&hosts.state, &mut readers, &nudges);
    let checks = async {
        assert_eq!(reads.recv().await.unwrap(), (true, names(&["a", "b"])));
        let passed = Instant::now();
        for _ in 0..3 {
            nudges.nudge("b-session");
        }
        assert_eq!(reads.recv().await.unwrap(), (false, names(&["b"])));
        assert!(passed.elapsed() < QUICK_INTERVAL);
        assert_eq!(reads.recv().await.unwrap(), (false, names(&["a"])));
        assert!(passed.elapsed() >= QUICK_INTERVAL - Duration::from_secs(1));
    };
    tokio::select! {
        () = reading => unreachable!("the loop reads until it is dropped"),
        () = checks => {}
    }
    assert_eq!(
        hosts.probes(),
        vec![names(&["a", "b"]), names(&["b"]), names(&["a"])]
    );
}

/// Asked for a whole pass, as when a phone comes to look while no reader
/// reads for it, the loop takes one at once, and the next a whole interval
/// later. Asking again within the interval takes none.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn the_loop_takes_a_whole_pass_when_asked_and_no_more_than_its_pace() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", resting(1));
    let (ended, mut reads) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = Recorder {
        ended: Some(ended),
        ..Recorder::widening()
    };
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let mut readers = [&mut reader as &mut dyn HostReader];
    let reading = pass.keep_reading(&hosts.state, &mut readers, &nudges);
    let checks = async {
        assert_eq!(reads.recv().await.unwrap(), (true, names(&["a"])));
        let passed = Instant::now();
        for _ in 0..3 {
            nudges.pass_now();
        }
        assert_eq!(reads.recv().await.unwrap(), (true, names(&["a"])));
        assert!(passed.elapsed() < QUICK_INTERVAL);
        nudges.pass_now();
        assert!(
            tokio::time::timeout(Duration::from_secs(2), reads.recv())
                .await
                .is_err(),
            "asked again within the pace"
        );
    };
    tokio::select! {
        () = reading => unreachable!("the loop reads until it is dropped"),
        () = checks => {}
    }
    assert_eq!(hosts.probes(), vec![names(&["a"]), names(&["a"])]);
}

/// A working Agent is kept for the quick pace only for a reader that reads
/// between passes: with none, as while the watch does not run, the loop
/// never wakes for it.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn no_working_agent_is_kept_without_a_reader_that_reads_it_between() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", working());
    let mut recovery = Recorder::widening();
    let mut pass = HostPass::default();
    pass.read(&hosts.state, &mut [&mut recovery as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
    assert_eq!(recovery.last(), (true, names(&["a"])));
    assert!(pass.working.is_empty());
}

/// The Agents each probe batch since the last call asked for, in Agent order:
/// the pass rotates where it begins.
fn probed_in_order(hosts: &FakeHosts) -> Vec<Vec<String>> {
    let mut probes = hosts.probes();
    for batch in &mut probes {
        batch.sort();
    }
    probes
}

/// A Host gone for good archives its Agent, and the next pass probes it no
/// more: no Host record for its session, or its exact generation exited. A
/// Host whose record is stale, that the batch did not reach, or whose record
/// names another generation is probed again. Resume publishes a new
/// generation, which the next pass probes at once.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_host_gone_for_good_archives_its_agent_until_it_resumes() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b", "c", "d", "e", "f"] {
        hosts.add(name, OTHER).await;
    }
    let mut replaced = probed("f", "exited");
    replaced["terminalEpoch"] = "f-terminal-earlier".into();
    hosts.answer_each([
        ("a".to_owned(), healthy("a", resting(1))),
        ("b".to_owned(), probed("b", "not_found")),
        ("c".to_owned(), probed("c", "exited")),
        ("d".to_owned(), probed("d", "stale_transport")),
        ("e".to_owned(), probed("e", "unprobed")),
        ("f".to_owned(), replaced),
    ]);
    let mut recorder = Recorder::widening();
    let mut pass = HostPass::default();
    let read = async |pass: &mut HostPass, recorder: &mut Recorder| {
        pass.read(&hosts.state, &mut [recorder as &mut dyn HostReader])
            .await
            .unwrap();
    };
    let mut told = hosts.state.phone_hub.personal_progress.changes();
    read(&mut pass, &mut recorder).await;
    assert_eq!(
        probed_in_order(&hosts),
        vec![names(&["a", "b", "c", "d", "e", "f"])]
    );
    assert_eq!(recorder.last(), (true, names(&["a"])));
    assert_eq!(hosts.archived(), names(&["b", "c"]));
    // What the Work list says of a first message such a Host held turns
    // with the archive: open lists read again, once.
    assert!(told.has_changed().unwrap());
    let _ = *told.borrow_and_update();
    recorder.offered.clear();
    read(&mut pass, &mut recorder).await;
    assert!(!told.has_changed().unwrap());
    assert_eq!(probed_in_order(&hosts), vec![names(&["a", "d", "e", "f"])]);
    assert_eq!(recorder.last(), (true, names(&["a"])));
    // Its readers are still offered an archived Agent, which reads as a Host
    // that did not answer, as it did before the archive.
    recorder.offered.sort();
    assert_eq!(recorder.offered, names(&["a", "b", "c", "d", "e", "f"]));

    hosts.resume("b").await;
    read(&mut pass, &mut recorder).await;
    assert_eq!(
        probed_in_order(&hosts),
        vec![names(&["a", "b", "d", "e", "f"])]
    );
    // Nothing else is changed: the archived Agent's runtime reads as before.
    assert!(matches!(
        crate::agent_runtime_projection::read_from(
            &hosts.state.store,
            &AgentIdV1::new("c").unwrap()
        )
        .await
        .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. }
    ));
}

/// The computer in #2175, as fixture Agents: of 809 open native terminal
/// Agents, 572 have no Host record and 120 a record of a generation that
/// exited, 70 Hosts are stale and 47 healthy. The first pass probes all of
/// them in 7 batches; every later one only the 117 whose Host may still
/// answer, in one. A restarted backend, which starts with no archive, and a
/// pass a day later each probe all of them once more.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn archived_agents_leave_the_probe_batches() {
    let mut hosts = FakeHosts::new().await;
    let mut results = Vec::new();
    for (count, status) in [
        (572, "not_found"),
        (120, "exited"),
        (70, "stale_transport"),
        (47, "healthy"),
    ] {
        for index in 0..count {
            let name = format!("{status}-{index:03}");
            hosts.add(&name, OTHER).await;
            let result = match status {
                "healthy" => healthy(&name, resting(1)),
                _ => probed(&name, status),
            };
            results.push((name, result));
        }
    }
    hosts.answer_each(results);
    let mut recorder = Recorder::widening();
    let mut pass = HostPass::default();
    let sizes = |probes: Vec<Vec<String>>| probes.iter().map(Vec::len).collect::<Vec<_>>();
    let every = vec![128, 128, 128, 128, 128, 128, 41];
    let mut passes = async |hosts: &FakeHosts, expected: &[Vec<usize>]| {
        for expected in expected {
            pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
                .await
                .unwrap();
            assert_eq!(&sizes(hosts.probes()), expected);
            assert_eq!(recorder.last().1.len(), 47);
        }
    };
    passes(&hosts, &[every.clone(), vec![117], vec![117]]).await;
    assert_eq!(hosts.archived().len(), 692);

    // A restart: the backend starts with no archive.
    hosts.state.host_absences = Arc::new(HostAbsences::default());
    passes(&hosts, &[every.clone(), vec![117]]).await;

    // A day later the pass reads every archived Host once more.
    hosts.state.host_absences.pass(absences::HOLDS);
    passes(&hosts, &[every, vec![117]]).await;
}

/// A Host that answers `stale_transport` may still come back (a slow or
/// capped Host reads so too), so however often the pass reads it, it records
/// no absence and probes it again.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_stale_transport_host_writes_no_absence() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.answer("a", probed("a", "stale_transport"));
    let mut recorder = Recorder::widening();
    let mut pass = HostPass::default();
    for _ in 0..3 {
        pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
            .await
            .unwrap();
        assert_eq!(hosts.probes(), vec![names(&["a"])]);
        assert_eq!(recorder.last(), (true, Vec::new()));
    }
    assert_eq!(hosts.archived(), Vec::<String>::new());
}

/// The idle scan runs no `session show` for an archived Agent: the Host pass
/// read its exact Host gone. A managed rehost may still have left a successor
/// to publish, which it looks for in the rehost journal, as it does for a
/// Host it reads gone itself.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn the_idle_scan_shows_no_archived_session_but_looks_for_its_successor() {
    use crate::agent_runtime_transition_apply::deferred::idle::hibernate_if_host_idle;
    use hmux_client::recovery_journal::{
        PreparedRecoveryIdentity, RecoveryReservationState, reserve_prepared,
    };
    use hmux_client::{MANAGED_REHOST_RECOVERY_ACTION, MANAGED_REHOST_RECOVERY_ID_PREFIX};

    let hosts = FakeHosts::new().await;
    let agent_id = hosts.add("a", OTHER).await;
    let authority = hosts
        .state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    hosts.state.host_absences.record(&authority);
    let idle = || hibernate_if_host_idle(&hosts.state, &agent_id, 1, Duration::from_secs(60));
    assert_eq!(idle().await, Err("runtime_idle_host_gone".to_owned()));
    assert_eq!(hosts.calls(), 0);

    let operation = "recovery4_0123456789abcdef_0000000000000000000000000000000000000000000000000000000000000000";
    let RecoveryReservationState::Pending(_) = reserve_prepared(
        &hosts.state.hmux_identity.discovery_root,
        PreparedRecoveryIdentity {
            recovery_id: format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{operation}"),
            source_session_id: "a-session".into(),
            source_workspace_id: "a-workspace".into(),
            action: MANAGED_REHOST_RECOVERY_ACTION,
            legacy_request_fingerprint: None,
        },
        Some(
            json!({
                "request": {
                    "schema": "managed-session-replacement-v5",
                    "operationId": operation,
                    "confirmed": true,
                },
                "conversationId": "00000000-0000-4000-8000-000000000000",
                "launchReference": "fixture-launch",
            })
            .to_string(),
        ),
    )
    .unwrap() else {
        panic!("a fresh rehost fixture must be pending")
    };
    let pending = idle().await.unwrap_err();
    assert!(pending.contains("rehost"), "{pending}");
    assert_eq!(hosts.calls(), 0);
}

/// A healthy reading proves an absence wrong, as when a backend read the
/// wrong discovery root: a nudged read of the archived Agent's session, which
/// lists nothing, drops the absence, and the next pass lists the Agent again.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_healthy_reading_drops_an_absence() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.answer("a", probed("a", "not_found"));
    let mut recorder = Recorder {
        between: true,
        ..Recorder::widening()
    };
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let mut told = hosts.state.phone_hub.personal_progress.changes();
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
    assert_eq!(hosts.archived(), names(&["a"]));
    // Work's open lists read again as the archive turns, either way.
    assert!(told.has_changed().unwrap());
    let _ = *told.borrow_and_update();

    hosts.show("a", resting(1));
    nudges.nudge("a-session");
    pass.read_nudged(
        &hosts.state,
        &mut [&mut recorder as &mut dyn HostReader],
        &nudges,
    )
    .await
    .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
    assert_eq!(hosts.archived(), Vec::<String>::new());
    assert!(told.has_changed().unwrap());
    let _ = *told.borrow_and_update();
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert!(!told.has_changed().unwrap());
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
    assert_eq!(recorder.last(), (true, names(&["a"])));
}

/// The Host of `name` healthy, reporting `conversation` for `provider` on the
/// exact generation its checkpoint names.
pub(crate) fn healthy_with_conversation(
    name: &str,
    provider: &str,
    conversation: &str,
    runtime: Value,
) -> Value {
    let mut result = healthy(name, runtime);
    result["providerConversationIdentity"] = json!({
        "session_id": format!("{name}-session"),
        "workspace_id": format!("{name}-workspace"),
        "runner_principal": format!("{name}-runner"),
        "runner_instance": format!("{name}-instance"),
        "channel_epoch": "1",
        "host_instance_id": format!("{name}-host"),
        "terminal_epoch": format!("{name}-terminal"),
        "revision": "2",
        "observed_through_output_seq": "9",
        "provider_id": provider,
        "conversation_id": conversation,
        "source": "provider_event",
    });
    result
}

/// A terminal Agent that moves to another conversation in the same process
/// (such as Claude's `/clear`) and later exits on its own keeps the newer
/// conversation on its checkpoint binding (#2366), even with no recovery
/// policy and no paired phone.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn host_pass_follows_provider_conversation_changes_across_clear_and_self_exit() {
    let mut hosts = FakeHosts::new().await;
    let agent_id = hosts.add("a", OTHER).await;
    hosts.answer(
        "a",
        healthy_with_conversation("a", OTHER, "conv-before-clear", resting(1)),
    );
    let mut pass = HostPass::default();
    let mut conversations = ProviderConversations;
    pass.read(
        &hosts.state,
        &mut [&mut conversations as &mut dyn HostReader],
    )
    .await
    .unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
    let authority = hosts
        .state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        Some("conv-before-clear")
    );
    assert_eq!(authority.binding.binding_generation, 1);

    // The same Host generation switches to a new conversation in process.
    hosts.answer(
        "a",
        healthy_with_conversation("a", OTHER, "conv-after-clear", resting(2)),
    );
    pass.read(
        &hosts.state,
        &mut [&mut conversations as &mut dyn HostReader],
    )
    .await
    .unwrap();
    let authority = hosts
        .state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        Some("conv-after-clear")
    );
    assert_eq!(authority.binding.binding_generation, 1);

    // The Agent exits on its own without a Dure stop: the Host is archived,
    // and the binding still names the conversation from after /clear.
    hosts.answer("a", probed("a", "exited"));
    pass.read(
        &hosts.state,
        &mut [&mut conversations as &mut dyn HostReader],
    )
    .await
    .unwrap();
    assert_eq!(hosts.archived(), names(&["a"]));
    let authority = hosts
        .state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        Some("conv-after-clear")
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn host_pass_ignores_mismatched_or_malformed_provider_conversation_identity() {
    let mut hosts = FakeHosts::new().await;
    let agent_id = hosts.add("a", OTHER).await;
    hosts.answer(
        "a",
        healthy_with_conversation("a", OTHER, "conv-initial", resting(1)),
    );
    let mut pass = HostPass::default();
    let mut recorder = Recorder::widening();
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(
        hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id
            .as_deref(),
        Some("conv-initial")
    );

    // Mismatched terminal_epoch inside providerConversationIdentity.
    let mut stale_epoch = healthy_with_conversation("a", OTHER, "conv-stale-epoch", resting(2));
    stale_epoch["providerConversationIdentity"]["terminal_epoch"] = "other-terminal".into();
    hosts.answer("a", stale_epoch);
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(recorder.last(), (true, names(&["a"])));
    assert_eq!(
        hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id
            .as_deref(),
        Some("conv-initial")
    );

    // Mismatched provider_id.
    hosts.answer(
        "a",
        healthy_with_conversation("a", RECOVERING, "conv-wrong-provider", resting(3)),
    );
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(recorder.last(), (true, names(&["a"])));
    assert_eq!(
        hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id
            .as_deref(),
        Some("conv-initial")
    );

    // Malformed conversation identity does not fail the batch or hide readings.
    let mut malformed = healthy("a", resting(4));
    malformed["providerConversationIdentity"] = json!({ "conversation_id": "" });
    hosts.answer("a", malformed);
    pass.read(&hosts.state, &mut [&mut recorder as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(recorder.last(), (true, names(&["a"])));
    assert_eq!(
        hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id
            .as_deref(),
        Some("conv-initial")
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn host_pass_skips_conversation_write_while_agent_operation_lock_is_held() {
    let mut hosts = FakeHosts::new().await;
    let agent_id = hosts.add("a", OTHER).await;
    hosts.answer(
        "a",
        healthy_with_conversation("a", OTHER, "conv-while-locked", resting(1)),
    );
    let mut pass = HostPass::default();
    let mut conversations = ProviderConversations;

    let guard = hosts.state.agent_operations.try_acquire(&agent_id).unwrap();
    pass.read(
        &hosts.state,
        &mut [&mut conversations as &mut dyn HostReader],
    )
    .await
    .unwrap();
    assert_eq!(
        hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id,
        None
    );

    drop(guard);
    pass.read(
        &hosts.state,
        &mut [&mut conversations as &mut dyn HostReader],
    )
    .await
    .unwrap();
    assert_eq!(
        hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id
            .as_deref(),
        Some("conv-while-locked")
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn host_pass_hands_converged_conversation_to_readers_in_the_same_pass() {
    struct ConversationCapture(Vec<Option<String>>);

    impl HostReader for ConversationCapture {
        fn widens(&mut self, _: &ServiceState) -> bool {
            true
        }

        fn wants(
            &mut self,
            _: &ServiceState,
            _: &NativeTerminalAgentV1,
            authority: Option<&AgentCheckpointBindingAuthorityV1>,
        ) -> bool {
            authority.is_some()
        }

        fn read(&mut self, _: &ServiceState, reading: &HostReading) {
            self.0
                .push(reading.authority.binding.provider_conversation_id.clone());
        }

        fn finish(&mut self, _: bool) {}
    }

    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.answer(
        "a",
        healthy_with_conversation("a", OTHER, "conv-fresh", resting(1)),
    );
    let mut capture = ConversationCapture(Vec::new());
    HostPass::default()
        .read(&hosts.state, &mut [&mut capture as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(capture.0, vec![Some("conv-fresh".into())]);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_subscription_nudges_once_for_the_seed_and_coalesces_changes_without_quick_probes() {
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    hosts.show("a", working());
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let mut reader = Recorder {
        between: true,
        ..Recorder::widening()
    };
    let mut readers = [&mut reader as &mut dyn HostReader];
    pass.read(&hosts.state, &mut readers).await.unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a"])]);

    let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
    change();
    pass.read_nudged(&hosts.state, &mut readers, &nudges)
        .await
        .unwrap();
    pass.read_working(&hosts.state, &mut readers).await.unwrap();
    assert_eq!(hosts.probes(), vec![names(&["a"])], "only the seed");

    hosts.show("a", resting(12));
    for _ in 0..10 {
        change();
    }
    tokio::time::timeout(QUICK_INTERVAL, async {
        nudges.nudged().await;
        pass.read_nudged(&hosts.state, &mut readers, &nudges)
            .await
            .unwrap();
    })
    .await
    .unwrap();
    assert_eq!(reader.last(), (false, names(&["a"])));
    assert!(pass.working.is_empty());
    assert_eq!(hosts.probes(), vec![names(&["a"])]);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn ten_minutes_of_rest_replay_every_pass_and_probe_three_times() {
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let mut runtime = resting(1);
    runtime["terminal_epoch"] = "a-terminal".into();
    hosts.show("a", runtime);
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
    change();
    let mut reader = Recorder {
        between: true,
        ..Recorder::widening()
    };
    for tick in 0..=40 {
        if tick != 0 {
            tokio::time::pause();
            tokio::time::advance(PASS_INTERVAL).await;
            tokio::time::resume();
        }
        pass.read(&hosts.state, &mut [&mut reader]).await.unwrap();
        assert_eq!(reader.last(), (true, names(&["a"])));
        assert_eq!(
            hosts.probes().len(),
            usize::from(matches!(tick, 0 | 19 | 38)),
            "tick {tick}"
        );
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_change_without_a_taker_waits_for_a_reader_without_starting_a_probe() {
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let mut runtime = resting(1);
    runtime["terminal_epoch"] = "a-terminal".into();
    hosts.show("a", runtime);
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
    change();
    pass.read_nudged(&hosts.state, &mut [&mut ProviderConversations], &nudges)
        .await
        .unwrap();
    assert!(hosts.probes().is_empty());
    assert!(pass.subscriptions.changes().contains("a-session"));

    let mut reader = Recorder::widening();
    pass.read(&hosts.state, &mut [&mut reader]).await.unwrap();
    assert_eq!(reader.last(), (true, names(&["a"])));
    assert_eq!(hosts.probes(), [["a"]]);
    assert!(pass.subscriptions.changes().is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_burst_during_the_gap_reads_the_last_state_once() {
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
    let mut reader = between_reader();
    hosts.show("a", working());
    change();
    pass.read_nudged(&hosts.state, &mut [&mut reader], &nudges)
        .await
        .unwrap();
    assert_eq!(hosts.probes(), [["a"]]);
    let mut readers = [&mut reader as &mut dyn HostReader];
    tokio::time::pause();
    pass.next_change = Some(Instant::now() + CHANGE_GAP);
    change();
    {
        let mut read = std::pin::pin!(pass.read_nudged(&hosts.state, &mut readers, &nudges));
        assert!(futures_util::poll!(&mut read).is_pending());
        assert!(nudges.waits(), "the queue is still open during the gap");
        for _ in 0..9 {
            change();
        }
        hosts.print(Some(
            &json!({ "results": [healthy("a", resting(12))] }).to_string(),
        ));
        tokio::time::advance(CHANGE_GAP).await;
        tokio::time::resume();
        read.await.unwrap();
    }
    pass.read_nudged(&hosts.state, &mut readers, &nudges)
        .await
        .unwrap();
    assert_eq!(hosts.probes(), [["a"]]);
    assert!(pass.working.is_empty(), "the last state was resting");
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_missed_nudged_read_retries_at_the_quick_pace_until_it_answers() {
    for initial in [working(), resting(1)] {
        let mut hosts = FakeHosts::new().await;
        let agent = hosts.add("a", OTHER).await;
        let mut pass = HostPass::default();
        let nudges = Nudges::default();
        let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
        let mut reader = Recorder {
            between: true,
            ..Recorder::widening()
        };
        hosts.show("a", initial);
        pass.read(&hosts.state, &mut [&mut reader]).await.unwrap();
        hosts.silence("a");
        change();
        pass.read_nudged(&hosts.state, &mut [&mut reader], &nudges)
            .await
            .unwrap();
        assert!(pass.needs_quick());
        assert!(pass.subscriptions.changes().contains("a-session"));
        assert!(!nudges.waits());
        hosts.show("a", working());
        pass.read_working(&hosts.state, &mut [&mut reader])
            .await
            .unwrap();
        assert_eq!(reader.last(), (false, names(&["a"])));
        assert_eq!(hosts.probes(), [["a"], ["a"], ["a"]]);
        assert!(!pass.needs_quick());
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_change_during_the_phone_lookup_also_reaches_the_child_reader() {
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    hosts.show("a", resting(1));
    let state = &hosts.state;
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let change = pass.subscribed_host(state, &agent, &nudges).await;
    let mut phone = Recorder {
        between: true,
        ..Recorder::widening()
    };
    let mut child = state.child_hosts.reader();
    state.child_hosts.watch_uninspected([agent.clone()].into());
    child.finish(true);
    state.child_hosts.take_due();
    nudges.nudge("a-session");
    let mut readers = [&mut phone as &mut dyn HostReader, &mut child];
    let mut read = std::pin::pin!(pass.read_nudged(state, &mut readers, &nudges));
    assert!(futures_util::poll!(&mut read).is_pending());
    assert!(!nudges.waits(), "the phone nudge was taken");
    change();
    read.await.unwrap();
    assert_eq!(state.child_hosts.take_due(), Due::These([agent].into()));
    assert_eq!(hosts.probes(), [["a"]]);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_change_only_reader_gets_the_retry_even_if_it_skips_ordinary_quick_reads() {
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
    hosts
        .state
        .child_hosts
        .watch_uninspected([agent.clone()].into());
    let mut child = hosts.state.child_hosts.reader();
    child.finish(true);
    hosts.state.child_hosts.take_due();
    change();
    pass.read_nudged(&hosts.state, &mut [&mut child], &nudges)
        .await
        .unwrap();
    assert_eq!(hosts.probes(), [["a"]]);
    assert!(pass.needs_quick());
    hosts.show("a", resting(2));
    pass.read_working(&hosts.state, &mut [&mut child])
        .await
        .unwrap();
    assert_eq!(hosts.probes(), [["a"]]);
    assert_eq!(
        hosts.state.child_hosts.take_due(),
        Due::These([agent].into())
    );
    assert!(!pass.needs_quick());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn one_session_change_reaches_a_child_on_the_second_binding() {
    let mut hosts = FakeHosts::new().await;
    let first = hosts.add("a", OTHER).await;
    let second = hosts.add("b", OTHER).await;
    hosts.share_session("b", "a").await;
    // Legacy bindings may even name the very same Host generation.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(hosts.state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE agent_checkpoint_binding_authorities SET
        runner_principal = 'a-runner', runner_instance = 'a-instance',
        host_instance_id = 'a-host', terminal_epoch = 'a-terminal' WHERE agent_id = 'b'",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    hosts.show("a", resting(1));
    let state = &hosts.state;
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let change = pass.subscribed_host(state, &first, &nudges).await;
    state.child_hosts.watch_uninspected([second.clone()].into());
    let mut child = state.child_hosts.reader();
    child.finish(true);
    state.child_hosts.take_due();
    change();
    pass.read_nudged(state, &mut [&mut child], &nudges)
        .await
        .unwrap();
    assert_eq!(hosts.probes(), [["a"]]);
    assert_eq!(state.child_hosts.take_due(), Due::These([second].into()));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_listed_pass_frees_ended_nudges_and_keeps_live_sessions_and_waiters() {
    let hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    pass.subscriptions.nudges = Some(nudges.clone());
    nudges.wait_long();
    let mut here = std::pin::pin!(nudges.here("waiting"));
    assert!(futures_util::poll!(&mut here).is_pending());
    {
        let mut cancelled = std::pin::pin!(nudges.here("cancelled"));
        assert!(futures_util::poll!(&mut cancelled).is_pending());
    }
    nudges.nudge("a-session");
    for i in 3..MAX_NUDGED {
        nudges.nudge(&format!("ended-{i}"));
    }
    assert_eq!(nudges.waiting().sessions.len(), MAX_NUDGED);
    nudges.nudged().await;
    pass.read(&hosts.state, &mut [&mut ProviderConversations])
        .await
        .unwrap();
    nudges.nudge("new");
    let waiting = nudges.take();
    assert_eq!(
        waiting.keys().cloned().collect::<Vec<_>>(),
        names(&["a-session", "new", "waiting"])
    );
    assert!(futures_util::poll!(std::pin::pin!(nudges.nudged())).is_ready());
    waiting["waiting"]
        .as_ref()
        .unwrap()
        .send(Some(true))
        .unwrap();
    assert_eq!(here.await, Some(true));
}
