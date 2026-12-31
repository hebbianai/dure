// End-to-end integration tests for `agent_unfinished.v1` native terminal
// evaluation, Host archiving, `child_result_delivery` worktree enrichment and
// single-notice guarantees, dismissals across lifecycle transitions and server
// restarts, and deleted provider transcripts (#4859, #3323).
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
#[path = "../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
    AGENT_SPAWN_SCHEMA_VERSION_V1, AGENT_TIMELINE_SCHEMA_VERSION_V1,
    AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionSessionIdV1,
    AgentProviderConversationPlanV1, AgentProviderRuntimeFenceV1, AgentRecordV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1,
    AgentRuntimeCloseIntentV1, AgentRuntimeCloseStore as _, AgentRuntimeSelectionV1,
    AgentRuntimeSourceStopPolicyV1, AgentRuntimeTransitionAdvanceRequestV1,
    AgentRuntimeTransitionAdvanceV1, AgentRuntimeTransitionIntentV1,
    AgentRuntimeTransitionStore as _, AgentSpawnAuthorityV1, AgentSpawnJournalEventBodyV1,
    AgentSpawnJournalEventV1, AgentSpawnJournalStore as _, AgentSpawnLaunchPlanV1,
    AgentSpawnParentAgentV1, AgentSpawnParentV1, AgentSpawnPermissionModeV1, AgentSpawnPlanDraftV1,
    AgentSpawnPreviewRequestV1, AgentSpawnPromptDigestV1, AgentSpawnRuntimePlanV1,
    AgentSpawnStageDispositionV1, AgentSpawnStageEvidenceV1, AgentSpawnStageInputsV1,
    AgentSpawnWorkspaceLeaseV1, AgentSpawnWorktreePolicyV1, AgentTimelineEpochV1,
    AgentTimelineStore as _, CapabilityIdV1, ChildResultNotifyV1, ChildResultPolicyV1,
    DomainStore as _, OperationEventIdV1, OperationIdV1, ProjectIdV1, ProjectRecordV1,
    ProviderIdV1, ProviderPermissionModeV1, RuntimeKindIdV1, SessionBindingRecordV1,
    WorkflowSessionGenerationV1, WorkspaceIdV1, WorkspaceRecordV1,
    agent_runtime_native_launch_identity_v1, create_agent_spawn_plan_v1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_backend_client::local_stream::connect_to_own;
use dure_control_plane::agent_conversation_api::AgentConversationRuntimeRegistry;
use dure_control_plane::{
    ControlPlaneEndpoint, ServeOptions, prepare_with_agent_conversation_runtimes,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

const REST_AFTER_MS: i64 = 60 * 60 * 1000;
const TWO_HOURS_MS: &str = "7200000";
const PARENT_SESSION: &str = "coordinator-session";
const PARENT_WORKSPACE: &str = "coordinator-workspace";

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo(dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-b", "main"]);
    run_git(dir, &["config", "user.email", "test@example.com"]);
    run_git(dir, &["config", "user.name", "Test"]);
    std::fs::write(dir.join("tracked.txt"), "base\n").unwrap();
    run_git(dir, &["add", "tracked.txt"]);
    run_git(dir, &["commit", "-m", "initial"]);
    run_git(dir, &["rev-parse", "HEAD"])
}

async fn poll_until<T, F, Fut>(label: &str, mut f: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    timeout(Duration::from_secs(15), async {
        loop {
            if let Some(value) = f().await {
                return value;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {label}"))
}

struct DeliveryEnv {
    _temp: tempfile::TempDir,
    root: PathBuf,
    discovery_root: PathBuf,
    hmux: PathBuf,
    repo: PathBuf,
    base_sha: String,
    project_id: ProjectIdV1,
    store: SqliteDomainStore,
    endpoint: Option<ControlPlaneEndpoint>,
    last_generation: Option<String>,
    task: Option<tokio::task::JoinHandle<Result<(), dure_control_plane::ControlPlaneError>>>,
}

impl Drop for DeliveryEnv {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl DeliveryEnv {
    async fn new() -> Self {
        let temp = fixture_files::private_tempdir("dure-unfinished-");
        let root = temp.path().to_path_buf();
        let backend_root = root.join("backend");
        let discovery_root = root.join("hmux-discovery");
        let repo = root.join("repo");
        dure_private_files::create_private_directory(&backend_root).unwrap();
        dure_private_files::create_private_directory(&discovery_root).unwrap();
        let base_sha = init_repo(&repo);

        let hmux = root.join("hmux-fixture");
        let script = format!(
            "#!/bin/sh\n\
             if [ \"${{5:-}}\" = probe-batch ] && [ -f '{0}/probe-batch-first.json' ]; then\n\
               cat '{0}/probe-batch-first.json'\n\
               mv '{0}/probe-batch-first.json' '{0}/probe-batch-first.read'\n\
               exit 0\n\
             fi\n\
             if [ \"${{5:-}}\" = probe-batch ] && [ -f '{0}/probe-batch.json' ]; then\n\
               cat '{0}/probe-batch.json'\n\
               exit 0\n\
             fi\n\
             if [ \"${{4:-}}\" = session ] && [ \"${{5:-}}\" = show ] && [ -f \"{0}/session-${{6:-}}.json\" ]; then\n\
               cat \"{0}/session-${{6:-}}.json\"\n\
               exit 0\n\
             fi\n\
             exit 1\n",
            discovery_root.display(),
        );
        fixture_executable::write_fixture_executable(&hmux, script.as_bytes());

        let database = backend_root.join("application-state.sqlite3");
        let store = SqliteDomainStore::open(&database).await.unwrap();
        let project_id = ProjectIdV1::new("proj-delivery").unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project_id.clone(),
                root_path: repo.to_string_lossy().into_owned(),
                display_name: "Delivery".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("ws-lead").unwrap(),
                project_id: project_id.clone(),
                root_path: repo.to_string_lossy().into_owned(),
                base_commit_sha: Some(base_sha.clone()),
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .await
            .unwrap();
        Self {
            _temp: temp,
            root,
            discovery_root,
            hmux,
            repo,
            base_sha,
            project_id,
            store,
            endpoint: None,
            last_generation: None,
            task: None,
        }
    }

    async fn start(&mut self) {
        assert!(self.task.is_none(), "server already running");
        let prepared = prepare_with_agent_conversation_runtimes(
            ServeOptions {
                home: self.root.clone(),
                hmux_bin: self.hmux.clone(),
                hmux_runtime_bin: self.hmux.clone(),
                hmux_discovery_root: self.discovery_root.clone(),
                claude_structured_runtime: None,
                launch_executable: None,
                expected_generation: self.last_generation.clone(),
                activation_source_generation: None,
                staged: false,
                person_home: None,
            },
            Arc::new(AgentConversationRuntimeRegistry::default()),
        )
        .await
        .unwrap();
        let (ready_tx, ready_rx) = oneshot::channel();
        let task = tokio::spawn(prepared.serve_with_publication(ready_tx));
        let endpoint = timeout(Duration::from_secs(10), ready_rx)
            .await
            .unwrap()
            .unwrap();
        self.last_generation = Some(endpoint.generation.clone());
        self.endpoint = Some(endpoint);
        self.task = Some(task);
    }

    async fn stop(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            let mut stream = connect_to_own(&endpoint.socket_path).await.unwrap();
            let req = json!({
                "schemaVersion": 1,
                "apiVersion": "dure.backend-transport/v1",
                "kind": "dure.backend.request",
                "requestId": "stop",
                "operation": "backend.shutdown",
                "expected": {
                    "backendId": endpoint.backend_id,
                    "generation": endpoint.generation,
                    "protocol": { "minimum": { "major": 1, "minor": 0 }, "maximum": { "major": 1, "minor": 0 } },
                    "requiredCapabilities": [],
                },
                "body": { "schemaVersion": 2, "mode": "stop" },
            });
            stream
                .write_all(format!("{req}\n").as_bytes())
                .await
                .unwrap();
            let mut line = String::new();
            let mut reader = BufReader::new(stream);
            timeout(Duration::from_secs(5), reader.read_line(&mut line))
                .await
                .expect("timed out reading shutdown response")
                .unwrap();
            let resp: Value = serde_json::from_str(&line).expect("parse shutdown response");
            assert_eq!(
                resp["result"]["status"], "stopping",
                "shutdown resp: {resp}"
            );
        }
        if let Some(task) = self.task.take() {
            timeout(Duration::from_secs(10), task)
                .await
                .expect("server task timed out shutting down")
                .unwrap()
                .unwrap();
        }
    }

    async fn restart(&mut self) {
        self.stop().await;
        self.start().await;
    }

    async fn shutdown(mut self) {
        self.stop().await;
        self.store.close().await;
    }

    fn endpoint(&self) -> &ControlPlaneEndpoint {
        self.endpoint.as_ref().expect("server not running")
    }

    async fn call_op(&self, id: &str, op: &str, caps: &[&str], body: Value) -> Value {
        let ep = self.endpoint();
        let req = json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-transport/v1",
            "kind": "dure.backend.request",
            "requestId": id,
            "operation": op,
            "expected": {
                "backendId": ep.backend_id,
                "generation": ep.generation,
                "protocol": { "minimum": { "major": 1, "minor": 0 }, "maximum": { "major": 1, "minor": 0 } },
                "requiredCapabilities": caps,
            },
            "body": body,
        });
        let mut stream = connect_to_own(&ep.socket_path).await.unwrap();
        stream
            .write_all(format!("{req}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        let mut reader = BufReader::new(stream);
        timeout(Duration::from_secs(5), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn list(&self, ids: &[&str]) -> Vec<Value> {
        let resp = self
            .call_op(
                "list",
                "agent_unfinished.list",
                &["agent_unfinished.v1"],
                json!({ "schemaVersion": 1, "agentIds": ids }),
            )
            .await;
        assert_eq!(resp["kind"], "dure.backend.response", "{resp}");
        resp["result"]["unfinished"].as_array().unwrap().clone()
    }

    async fn dismiss(&self, agent_id: &str, episode: &str) -> bool {
        let resp = self
            .call_op(
                "dismiss",
                "agent_unfinished.dismiss",
                &["agent_unfinished.v1"],
                json!({ "schemaVersion": 1, "agentId": agent_id, "episode": episode }),
            )
            .await;
        assert_eq!(resp["kind"], "dure.backend.response", "{resp}");
        resp["result"]["changed"].as_bool().unwrap()
    }

    /// Creates a hibernated Chat lead that accepts child notices directly into
    /// its durable conversation queue without needing a live provider process.
    async fn create_chat_lead(
        &self,
        id: &str,
        now: i64,
    ) -> (AgentIdV1, AgentInteractionSessionIdV1) {
        let agent_id = AgentIdV1::new(id).unwrap();
        let provider_id = ProviderIdV1::new("codex").unwrap();
        let interaction_session_id = AgentInteractionSessionIdV1::new(format!("int-{id}")).unwrap();
        self.store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: WorkspaceIdV1::new("ws-lead").unwrap(),
                provider_id: provider_id.clone(),
                display_name: id.into(),
                created_at_ms: now,
                updated_at_ms: now,
            })
            .await
            .unwrap();
        let selection = AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: now,
        };
        self.store
            .initialize_agent_runtime_selection(&selection)
            .await
            .unwrap();
        let binding = AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction_session_id.clone(),
            agent_id: agent_id.clone(),
            provider_id,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some(format!("conv-{id}")),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-lead".into(),
                provider_epoch: "provider-lead".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-lead").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.store.create_agent_interaction(&binding).await.unwrap();
        let op = OperationIdV1::new(format!("lead-hib-{id}")).unwrap();
        let adm = self
            .store
            .admit_deferred_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id: op.clone(),
                idempotency_key: format!("lead-hib-k-{id}"),
                source: selection,
                source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
                source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: AgentProviderConversationPlanV1::from_option(Some(
                    format!("conv-{id}"),
                ))
                .unwrap(),
                target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
                target_launch_selection: None,
                workspace_move: None,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
                requested_at_ms: now,
            })
            .await
            .unwrap();
        self.store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: op,
                expected_journal_revision: adm.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: now,
            })
            .await
            .unwrap();
        (agent_id, interaction_session_id)
    }

    async fn unfinished_inputs(&self, lead_session: &AgentInteractionSessionIdV1) -> Vec<String> {
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(self.store.database_path()),
        )
        .await
        .unwrap();
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT client_message_id FROM agent_turn_effects \
             WHERE interaction_session_id = ?1 \
               AND client_message_id >= 'child-unfinished-' \
               AND client_message_id < 'child-unfinished.' \
             UNION \
             SELECT client_message_id FROM agent_queued_turns \
             WHERE interaction_session_id = ?1 \
               AND client_message_id >= 'child-unfinished-' \
               AND client_message_id < 'child-unfinished.' \
             ORDER BY 1",
        )
        .bind(lead_session.as_str())
        .fetch_all(&pool)
        .await
        .unwrap();
        pool.close().await;
        rows
    }

    /// Seeds a succeeded native terminal child Run in SQLite with a dedicated
    /// git worktree (optional dirty edit and optional first prompt).
    #[allow(clippy::too_many_arguments)]
    async fn seed_native_child(
        &self,
        key: &str,
        parent_agent: Option<&AgentIdV1>,
        parent_session: Option<(&str, &str)>,
        prompt: Option<&str>,
        dirty: Option<&str>,
        attention_only: bool,
        now: i64,
    ) -> SeededChild {
        let worktree = self.root.join(format!("wt-{key}"));
        let branch = format!("agent/{key}");
        run_git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                worktree.to_str().unwrap(),
                &self.base_sha,
            ],
        );
        if let Some(content) = dirty {
            std::fs::write(worktree.join("tracked.txt"), content).unwrap();
        }
        let op_id = OperationIdV1::new(format!("run-{key}")).unwrap();
        let agent_id = AgentIdV1::new(format!("agent-{key}")).unwrap();
        let workspace_id = WorkspaceIdV1::new(format!("ws-{key}")).unwrap();
        let session_id = format!("sess-{key}");
        let terminal_epoch = format!("ep-{key}");
        let provider_id = ProviderIdV1::new("codex").unwrap();

        self.store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id: self.project_id.clone(),
                root_path: worktree.to_string_lossy().into_owned(),
                base_commit_sha: Some(self.base_sha.clone()),
                created_at_ms: now,
                updated_at_ms: now,
            })
            .await
            .unwrap();
        let plan = create_agent_spawn_plan_v1(AgentSpawnPlanDraftV1 {
            schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
            operation_id: op_id.clone(),
            authority: AgentSpawnAuthorityV1 {
                backend_id: "backend-test".into(),
                backend_generation: "gen-test".into(),
                project_id: self.project_id.clone(),
                root_id: "root_0123456789abcdef0123456789abcdef".into(),
                repository_id: "repo_fedcba9876543210fedcba9876543210".into(),
            },
            request: AgentSpawnPreviewRequestV1 {
                schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
                idempotency_key: format!("spawn-{key}"),
                project_id: self.project_id.clone(),
                provider_id: provider_id.clone(),
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                agent_name: format!("w-{key}"),
                worktree: AgentSpawnWorktreePolicyV1::Dedicated {
                    base_commit_sha: self.base_sha.clone(),
                    branch: branch.clone(),
                    branch_mode: Default::default(),
                    checkout_path: None,
                },
                provider_conversation_fork: None,
                provider_conversation_ref: AgentProviderConversationPlanV1::fresh(),
                permission_mode: AgentSpawnPermissionModeV1::Default,
                prompt_digest: prompt.map(AgentSpawnPromptDigestV1::sha256),
                setup_command: None,
                model: None,
                effort: None,
                interaction_preference: None,
                parent: parent_session.map(|(s, w)| AgentSpawnParentV1 {
                    session_id: s.into(),
                    workspace_id: w.into(),
                }),
                parent_agent: parent_agent.map(|id| AgentSpawnParentAgentV1 {
                    agent_id: id.clone(),
                }),
                parent_client: None,
                send_delivery: None,
                agent_name_supplied: false,
            },
            agent_id: agent_id.clone(),
            workspace_id: workspace_id.clone(),
            launch: AgentSpawnLaunchPlanV1::NativeCli {
                session_id: session_id.clone(),
                runtime: AgentSpawnRuntimePlanV1 {
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    required_capabilities: vec![CapabilityIdV1::new("session.create").unwrap()],
                },
            },
            provider_launch_defaults: None,
        })
        .unwrap();
        let lease = AgentSpawnWorkspaceLeaseV1::for_dedicated(&workspace_id, &branch).unwrap();
        let mut events = vec![
            (
                1,
                AgentSpawnJournalEventBodyV1::Planned {
                    plan: Box::new(plan.clone()),
                },
            ),
            (
                2,
                AgentSpawnJournalEventBodyV1::StagePrepared {
                    attempt: 1,
                    inputs: AgentSpawnStageInputsV1::Worktree {
                        workspace_id: workspace_id.clone(),
                        project_root_id: plan.authority.root_id.clone(),
                        repository_id: plan.authority.repository_id.clone(),
                        policy: plan.request.worktree.clone(),
                    },
                },
            ),
            (
                3,
                AgentSpawnJournalEventBodyV1::StageCommitted {
                    attempt: 1,
                    evidence: AgentSpawnStageEvidenceV1::Worktree {
                        workspace_id: workspace_id.clone(),
                        disposition: AgentSpawnStageDispositionV1::CreatedDureOwned,
                        lease: Some(lease),
                    },
                },
            ),
            (
                4,
                AgentSpawnJournalEventBodyV1::StagePrepared {
                    attempt: 1,
                    inputs: AgentSpawnStageInputsV1::RuntimeLaunch {
                        agent_id: agent_id.clone(),
                        workspace_id: workspace_id.clone(),
                        session_id: session_id.clone(),
                        runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                        provider_id: provider_id.clone(),
                        provider_conversation_fork: None,
                        provider_conversation_ref: AgentProviderConversationPlanV1::fresh(),
                        permission_mode: ProviderPermissionModeV1::Default,
                        setup_command: None,
                        model: None,
                        effort: None,
                    },
                },
            ),
            (
                5,
                AgentSpawnJournalEventBodyV1::StageCommitted {
                    attempt: 1,
                    evidence: AgentSpawnStageEvidenceV1::RuntimeLaunch {
                        launch_idempotency_key: Some(format!("spawn-runtime:{}", op_id.as_str())),
                        session: WorkflowSessionGenerationV1 {
                            session_id: session_id.clone(),
                            workspace_id: workspace_id.as_str().into(),
                            provider_id: provider_id.clone(),
                            runner_principal: "runner".into(),
                            runner_instance: "inst".into(),
                            channel_epoch: "1".into(),
                            host_instance_id: "host".into(),
                            terminal_epoch: terminal_epoch.clone(),
                        },
                        initial_prompt_accepted: false,
                        startup_gate: None,
                    },
                },
            ),
        ];
        if let Some(digest) = plan.request.prompt_digest.clone() {
            events.push((
                6,
                AgentSpawnJournalEventBodyV1::StagePrepared {
                    attempt: 1,
                    inputs: AgentSpawnStageInputsV1::PromptDelivery {
                        session_id: session_id.clone(),
                        prompt_digest: digest,
                    },
                },
            ));
            events.push((
                7,
                AgentSpawnJournalEventBodyV1::StageCommitted {
                    attempt: 1,
                    evidence: AgentSpawnStageEvidenceV1::PromptDelivery {
                        session_id: session_id.clone(),
                        delivery_id: format!("delivery-{key}"),
                    },
                },
            ));
            events.push((8, AgentSpawnJournalEventBodyV1::Succeeded));
        } else {
            events.push((6, AgentSpawnJournalEventBodyV1::Succeeded));
        }
        for (seq, body) in events {
            self.store
                .append_agent_spawn_event(&AgentSpawnJournalEventV1 {
                    event_id: OperationEventIdV1::new(format!("ev-{key}-{seq}")).unwrap(),
                    operation_id: op_id.clone(),
                    sequence: seq,
                    plan_token: plan.plan_token.clone(),
                    body,
                    recorded_at_ms: now + i64::from(seq),
                })
                .await
                .unwrap();
        }
        self.store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: workspace_id.clone(),
                provider_id: provider_id.clone(),
                display_name: format!("w-{key}"),
                created_at_ms: now,
                updated_at_ms: now,
            })
            .await
            .unwrap();
        let selection = AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: now,
        };
        self.store
            .initialize_agent_runtime_selection(&selection)
            .await
            .unwrap();
        let authority = AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: agent_id.clone(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id,
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: now,
            },
            runtime_workspace_id: workspace_id.as_str().into(),
            runner_principal: "runner".into(),
            runner_instance: "inst".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host".into(),
            terminal_epoch,
            updated_at_ms: now,
        };
        self.store
            .upsert_agent_checkpoint_binding_authority(&authority)
            .await
            .unwrap();
        if attention_only {
            self.store
                .put_child_result_policy(&ChildResultPolicyV1 {
                    schema_version: 1,
                    operation_id: op_id.clone(),
                    notify: ChildResultNotifyV1::Attention,
                    updated_at_ms: now,
                })
                .await
                .unwrap();
        }
        SeededChild {
            op_id,
            agent_id,
            worktree,
            authority,
        }
    }

    fn write_session(
        &self,
        auth: &AgentCheckpointBindingAuthorityV1,
        lifecycle: &str,
        turns: &str,
        idle_ms: Option<&str>,
        error: Option<(&str, i64)>,
    ) {
        let (att, att_id, since) = match error {
            Some((id, at)) => ("error", Some(id), Some(at as u64)),
            None => ("none", None, None),
        };
        let body = json!({
            "schema_version": 1,
            "session_id": auth.binding.session_id,
            "workspace_id": auth.runtime_workspace_id,
            "session_class": "managed",
            "lifecycle": lifecycle,
            "provider_id": "codex",
            "runner_principal": auth.runner_principal,
            "runner_instance": auth.runner_instance,
            "channel_epoch": auth.channel_epoch,
            "host_instance_id": auth.host_instance_id,
            "host_build_version": "fixture-host",
            "terminal_epoch": auth.terminal_epoch,
            "output_seq": "9",
            "health": if lifecycle == "exited" { "exited" } else { "healthy" },
            "controllerInputPending": false,
            "semanticIdleMs": idle_ms,
            "agentRuntimeState": {
                "terminal_epoch": auth.terminal_epoch,
                "revision": if lifecycle == "exited" { "4" } else { "3" },
                "observed_through_output_seq": "9",
                "turn_completed_count": turns,
                "source": "provider_event",
                "lifecycle": if lifecycle == "exited" { "exited" } else { "running" },
                "activity": "waiting",
                "attention": att,
                "attention_id": att_id,
                "attention_since_unix_ms": since,
                "background_work": false,
            }
        });
        let path = self
            .discovery_root
            .join(format!("session-{}.json", auth.binding.session_id));
        std::fs::write(path, serde_json::to_vec(&body).unwrap()).unwrap();
    }

    fn remove_session(&self, auth: &AgentCheckpointBindingAuthorityV1) {
        let path = self
            .discovery_root
            .join(format!("session-{}.json", auth.binding.session_id));
        let _ = std::fs::remove_file(path);
    }

    fn write_probe_batch(&self, results: Vec<Value>) {
        std::fs::write(
            self.discovery_root.join("probe-batch.json"),
            serde_json::to_vec(&json!({ "results": results })).unwrap(),
        )
        .unwrap();
    }

    /// The batch the first `probe-batch` answers; later ones answer
    /// [`Self::write_probe_batch`]'s.
    fn write_first_probe_batch(&self, results: Vec<Value>) {
        std::fs::write(
            self.discovery_root.join("probe-batch-first.json"),
            serde_json::to_vec(&json!({ "results": results })).unwrap(),
        )
        .unwrap();
    }

    /// A healthy probe of a terminal working on its first turn.
    fn working_probe_entry(auth: &AgentCheckpointBindingAuthorityV1) -> Value {
        let mut entry = Self::probe_entry(auth, "healthy");
        entry["agentRuntimeState"] = json!({
            "terminal_epoch": auth.terminal_epoch,
            "revision": "3",
            "observed_through_output_seq": "9",
            "turn_completed_count": "0",
            "source": "provider_event",
            "lifecycle": "running",
            "activity": "working",
            "attention": "none",
            "attention_id": null,
            "attention_since_unix_ms": null,
            "background_work": false,
        });
        entry
    }

    fn probe_entry(auth: &AgentCheckpointBindingAuthorityV1, status: &str) -> Value {
        json!({
            "sessionId": auth.binding.session_id,
            "workspaceId": auth.runtime_workspace_id,
            "status": status,
            "runnerPrincipal": auth.runner_principal,
            "runnerInstance": auth.runner_instance,
            "channelEpoch": auth.channel_epoch,
            "hostInstanceId": auth.host_instance_id,
            "terminalEpoch": auth.terminal_epoch,
        })
    }

    async fn stop_native(
        &self,
        agent_id: &AgentIdV1,
        auth: &AgentCheckpointBindingAuthorityV1,
        tag: &str,
        now: i64,
    ) {
        let sel = self
            .store
            .agent_runtime_selection(agent_id)
            .await
            .unwrap()
            .unwrap();
        let close = self
            .store
            .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
                schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                operation_id: OperationIdV1::new(format!("stop-{tag}")).unwrap(),
                idempotency_key: format!("stop-k-{tag}"),
                source: sel,
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: auth.clone(),
                },
                stopped_transition: None,
                requested_at_ms: now,
            })
            .await
            .unwrap();
        self.store
            .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
                schema_version: 1,
                operation_id: close.intent.operation_id,
                expected_journal_revision: close.journal_revision,
                advance: AgentRuntimeCloseAdvanceV1::Stopped,
                advanced_at_ms: now,
            })
            .await
            .unwrap();
    }

    async fn set_selection(
        &self,
        agent_id: &AgentIdV1,
        sel: &AgentRuntimeSelectionV1,
        at: Option<i64>,
    ) {
        let json_str = serde_json::to_string(sel).unwrap();
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(self.store.database_path()),
        )
        .await
        .unwrap();
        let sql = if at.is_some() {
            "UPDATE agent_runtime_selections SET selection_json = ?1, updated_at_ms = ?2 WHERE agent_id = ?3"
        } else {
            "UPDATE agent_runtime_selections SET selection_json = ?1 WHERE agent_id = ?2"
        };
        let q = sqlx::query(sql).bind(json_str);
        match at {
            Some(ms) => q
                .bind(ms)
                .bind(agent_id.as_str())
                .execute(&pool)
                .await
                .unwrap(),
            None => q.bind(agent_id.as_str()).execute(&pool).await.unwrap(),
        };
        pool.close().await;
    }

    async fn hibernate_native(
        &self,
        agent_id: &AgentIdV1,
        auth: &AgentCheckpointBindingAuthorityV1,
        tag: &str,
        at: i64,
    ) {
        let mut sel = self
            .store
            .agent_runtime_selection(agent_id)
            .await
            .unwrap()
            .unwrap();
        if at < sel.updated_at_ms {
            sel.updated_at_ms = at;
            self.set_selection(agent_id, &sel, Some(at)).await;
        }
        let op = OperationIdV1::new(format!("hib-{tag}")).unwrap();
        let prof = sel.execution_profile.clone();
        let conv = AgentProviderConversationPlanV1::from_option(
            auth.binding.provider_conversation_id.clone(),
        )
        .unwrap();
        let adm = self
            .store
            .admit_deferred_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id: op.clone(),
                idempotency_key: format!("hib-k-{tag}"),
                source: sel,
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: auth.clone(),
                },
                source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: conv,
                target_interaction_profile: AgentInteractionProfileV1::NativeCli,
                target_execution_profile: prof,
                target_launch_selection: None,
                workspace_move: None,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
                requested_at_ms: at,
            })
            .await
            .unwrap();
        self.store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: op,
                expected_journal_revision: adm.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: at,
            })
            .await
            .unwrap();
    }

    async fn move_native(
        &self,
        agent_id: &AgentIdV1,
        src: &AgentCheckpointBindingAuthorityV1,
        tag: &str,
        epoch: &str,
        acct: &str,
        at: i64,
    ) -> AgentCheckpointBindingAuthorityV1 {
        let sel = self
            .store
            .agent_runtime_selection(agent_id)
            .await
            .unwrap()
            .unwrap();
        let op = OperationIdV1::new(format!("mv-{tag}")).unwrap();
        let tid = agent_runtime_native_launch_identity_v1(&op);
        let at = at.max(sel.updated_at_ms + 1).max(src.updated_at_ms + 1);
        let mut dst = src.clone();
        dst.binding.session_id = tid.session_id;
        dst.binding.credential_reference_id = Some(acct.into());
        dst.binding.binding_generation += 1;
        dst.terminal_epoch = epoch.into();
        dst.updated_at_ms = at;
        let conv = AgentProviderConversationPlanV1::from_option(
            src.binding.provider_conversation_id.clone(),
        )
        .unwrap();
        self.store
            .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id: op.clone(),
                idempotency_key: format!("mv-k-{tag}"),
                source: sel,
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: src.clone(),
                },
                source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: conv,
                target_interaction_profile: AgentInteractionProfileV1::NativeCli,
                target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                    reference_id: acct.into(),
                    credential_generation: Some(format!("{acct}-g")),
                },
                target_launch_selection: None,
                workspace_move: None,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
                requested_at_ms: at,
            })
            .await
            .unwrap();
        self.store
            .upsert_agent_checkpoint_binding_authority(&dst)
            .await
            .unwrap();
        for (i, adv) in [
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: dst.clone(),
                }),
                launch_idempotency_key: Some(tid.launch_idempotency_key),
                workspace: None,
            },
            AgentRuntimeTransitionAdvanceV1::Committed,
        ]
        .into_iter()
        .enumerate()
        {
            self.store
                .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                    schema_version: 1,
                    operation_id: op.clone(),
                    expected_journal_revision: i64::try_from(i).unwrap() + 1,
                    advance: adv,
                    advanced_at_ms: at,
                })
                .await
                .unwrap();
        }
        dst
    }

    async fn bind_codex(
        &self,
        agent_id: &AgentIdV1,
        ref_id: &str,
        cred_gen: &str,
        conv: &str,
    ) -> AgentCheckpointBindingAuthorityV1 {
        let mut auth = self
            .store
            .agent_checkpoint_binding_authority(agent_id)
            .await
            .unwrap()
            .unwrap();
        auth.binding.credential_reference_id = Some(ref_id.into());
        auth.binding.provider_conversation_id = Some(conv.into());
        auth.binding.binding_generation += 1;
        auth.updated_at_ms += 1;
        self.store
            .upsert_agent_checkpoint_binding_authority(&auth)
            .await
            .unwrap();
        let mut sel = self
            .store
            .agent_runtime_selection(agent_id)
            .await
            .unwrap()
            .unwrap();
        sel.execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: ref_id.into(),
            credential_generation: Some(cred_gen.into()),
        };
        self.set_selection(agent_id, &sel, None).await;
        auth
    }

    /// Creates an exact-session orchestration run for a terminal parent so
    /// `child_result_delivery` can open durable `workflow_interactions`
    /// messages in its inbox.
    async fn setup_terminal_parent(&self, now: i64) {
        let coord_id = AgentIdV1::new("coordinator-1").unwrap();
        let ws_id = WorkspaceIdV1::new(PARENT_WORKSPACE).unwrap();
        self.store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: ws_id.clone(),
                project_id: self.project_id.clone(),
                root_path: self.repo.to_string_lossy().into_owned(),
                base_commit_sha: Some(self.base_sha.clone()),
                created_at_ms: now,
                updated_at_ms: now,
            })
            .await
            .unwrap();
        self.store
            .upsert_agent(&AgentRecordV1 {
                agent_id: coord_id.clone(),
                workspace_id: ws_id,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                display_name: "Coordinator".into(),
                created_at_ms: now,
                updated_at_ms: now,
            })
            .await
            .unwrap();
        let auth = AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: coord_id,
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: PARENT_SESSION.into(),
                provider_conversation_id: Some("coordinator-conversation".into()),
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: now,
            },
            runtime_workspace_id: PARENT_WORKSPACE.into(),
            runner_principal: "coordinator-runner".into(),
            runner_instance: "coordinator-instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "coordinator-host".into(),
            terminal_epoch: "coordinator-terminal".into(),
            updated_at_ms: now,
        };
        self.store
            .upsert_agent_checkpoint_binding_authority(&auth)
            .await
            .unwrap();
        self.write_session(&auth, "ready", "1", None, None);

        let resp = self
            .call_op(
                "create-parent-run",
                "orchestration.invoke",
                &["orchestration.invoke"],
                json!({
                    "apiVersion": "dure.orchestration/v1",
                    "method": "run.create",
                    "body": {
                        "schemaVersion": 1,
                        "workflowKindRef": "workflow.existing-session-reporting",
                        "task": {
                            "summary": "Parent session",
                            "instructions": "Receive child results."
                        },
                        "session": {
                            "sessionId": PARENT_SESSION,
                            "workspaceId": PARENT_WORKSPACE,
                            "providerId": "codex",
                            "runnerPrincipal": "coordinator-runner",
                            "runnerInstance": "coordinator-instance",
                            "channelEpoch": "1",
                            "hostInstanceId": "coordinator-host",
                            "terminalEpoch": "coordinator-terminal"
                        },
                        "integrationReceipt": {
                            "installRootRef": "install-codex-fixture",
                            "version": "fixture-v1",
                            "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                            "channel": "test",
                            "capabilities": [
                                "event_cursor_v1",
                                "idempotent_delivery_receipt_v1",
                                "interaction_message_v1",
                                "interaction_decision_v1",
                                "mcp_stdio_v1"
                            ]
                        },
                        "runtimeRef": "runtime.hmux",
                        "targetReference": "orchestration.current-session",
                        "idempotencyKey": "uf-parent-run-create",
                        "createdAtMs": now
                    }
                }),
            )
            .await;
        assert_eq!(resp["kind"], "dure.backend.response", "{resp}");
    }
}

struct SeededChild {
    op_id: OperationIdV1,
    agent_id: AgentIdV1,
    worktree: PathBuf,
    authority: AgentCheckpointBindingAuthorityV1,
}

fn write_rollout(dir: &Path, conv: &str, turn: &str, ans: &str) -> PathBuf {
    let d = dir.join("sessions/2026/12/28");
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join(format!("rollout-2026-12-28T00-00-00-{conv}.jsonl"));
    let body: String = [
        json!({"type":"session_meta","timestamp":"2026-12-28T00:00:00.000Z","payload":{"id":conv}}),
        json!({"type":"event_msg","timestamp":"2026-12-28T00:00:01.000Z","payload":{"type":"task_started","turn_id":turn}}),
        json!({"type":"response_item","timestamp":"2026-12-28T00:00:01.000Z","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"work"}]}}),
        json!({"type":"event_msg","timestamp":"2026-12-28T00:00:02.000Z","payload":{"type":"task_complete","turn_id":turn,"last_agent_message":ans}}),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect();
    std::fs::write(&p, body).unwrap();
    p
}

#[tokio::test]
async fn stop_enrichment_rested_notice_archive_and_zero_turn_guards() {
    let mut env = DeliveryEnv::new().await;
    let now = now_ms();
    let (lead_id, lead_session) = env.create_chat_lead("lead-1", now).await;

    // 1. Explicit stop enriches "was stopped" in place and sends no second unfinished notice.
    let stopped = env
        .seed_native_child(
            "stop",
            Some(&lead_id),
            None,
            None,
            Some("dirty\n"),
            false,
            now,
        )
        .await;
    env.stop_native(&stopped.agent_id, &stopped.authority, "s1", now)
        .await;

    // 2. Delivered Error followed by transient Unknown (hmux unavailable) sends no duplicate notice.
    let errored = env
        .seed_native_child("err", Some(&lead_id), None, None, None, false, now)
        .await;
    env.write_session(
        &errored.authority,
        "ready",
        "0",
        None,
        Some(("err-1", now - 120_000)),
    );

    // 3. Rested prompted 0-turn child under notify=attention sends one unfinished notice across restart.
    let rested = env
        .seed_native_child(
            "rest",
            Some(&lead_id),
            None,
            Some("fix the bug"),
            None,
            true,
            now,
        )
        .await;
    env.write_session(&rested.authority, "ready", "0", Some(TWO_HOURS_MS), None);

    // 4. Archived 0-turn prompted terminal keeps NoCompletedTurn (observed at 0 turns, then archived):
    // the first Host pass reads it working on its first turn, and the pass that reads working
    // Agents again finds it gone.
    let archived = env
        .seed_native_child(
            "arch",
            Some(&lead_id),
            None,
            Some("do task"),
            None,
            true,
            now,
        )
        .await;
    env.write_session(&archived.authority, "ready", "0", None, None);

    // 5. Unprompted 0-turn terminal and moved 0-turn terminal on new Host are excluded.
    let unprompted = env
        .seed_native_child("unp", Some(&lead_id), None, None, None, true, now)
        .await;
    env.write_session(
        &unprompted.authority,
        "ready",
        "0",
        Some(TWO_HOURS_MS),
        None,
    );

    let moved = env
        .seed_native_child(
            "mv0",
            Some(&lead_id),
            None,
            Some("implement"),
            None,
            true,
            now,
        )
        .await;
    let moved_auth = env
        .move_native(
            &moved.agent_id,
            &moved.authority,
            "nh",
            "ep-nh-2",
            "acct-c",
            now,
        )
        .await;
    env.write_session(&moved_auth, "ready", "0", Some(TWO_HOURS_MS), None);

    env.write_first_probe_batch(vec![DeliveryEnv::working_probe_entry(&archived.authority)]);
    env.write_probe_batch(vec![DeliveryEnv::probe_entry(
        &archived.authority,
        "not_found",
    )]);
    env.start().await;

    // Verify 1: enriched "was stopped" notice.
    let stop_body = poll_until("stopped child notice", || async {
        let notice = env
            .store
            .child_result_notice(&stopped.op_id)
            .await
            .unwrap()?;
        notice
            .pending
            .as_ref()
            .or(notice.heard_part.as_ref())
            .map(|p| p.markdown.clone())
    })
    .await;
    assert!(
        stop_body.contains("was stopped")
            && stop_body.contains("Unfinished work in its worktree: 1 changed file not committed."),
        "got: {stop_body}"
    );

    // Verify 2: Error notice delivered first.
    poll_until("error child notice", || async {
        let notice = env
            .store
            .child_result_notice(&errored.op_id)
            .await
            .unwrap()?;
        (notice.pending.is_some() || notice.heard_part.is_some()).then_some(())
    })
    .await;

    // Verify 3: Rested prompted 0-turn child sent exactly one unfinished notice.
    let first_unfinished = poll_until("rested unfinished notice", || async {
        let inputs = env.unfinished_inputs(&lead_session).await;
        (!inputs.is_empty()).then_some(inputs)
    })
    .await;
    assert_eq!(first_unfinished.len(), 1);

    // Verify 4: Archived 0-turn prompted terminal is classified Ended + NoCompletedTurn.
    let arch_entry = poll_until("archived terminal unfinished", || async {
        env.list(&[archived.agent_id.as_str()])
            .await
            .into_iter()
            .next()
    })
    .await;
    assert_eq!(arch_entry["trigger"], "ended");
    assert_eq!(arch_entry["cause"], "no_completed_turn");

    // Verify 5: Unprompted and moved 0-turn terminals are excluded.
    assert!(
        env.list(&[unprompted.agent_id.as_str(), moved.agent_id.as_str()])
            .await
            .is_empty()
    );

    // Simulate transient Host loss for errored child + full backend restart:
    // neither stopped, errored, nor rested sends a duplicate unfinished notice.
    env.remove_session(&errored.authority);
    let sentinel = env
        .seed_native_child("sent1", Some(&lead_id), None, None, Some("s\n"), false, now)
        .await;
    env.stop_native(&sentinel.agent_id, &sentinel.authority, "sent1", now)
        .await;
    env.restart().await;
    poll_until("post-restart delivery pass", || async {
        let notice = env
            .store
            .child_result_notice(&sentinel.op_id)
            .await
            .unwrap()?;
        (notice.pending.is_some() || notice.heard_part.is_some()).then_some(())
    })
    .await;
    assert_eq!(env.unfinished_inputs(&lead_session).await, first_unfinished);

    env.shutdown().await;
}

#[tokio::test]
async fn dismissal_and_parent_notice_hold_across_exit_archive_stop_hibernate_move_and_reported_turn()
 {
    let mut env = DeliveryEnv::new().await;
    let now = now_ms();
    let two_h = now - 2 * REST_AFTER_MS;
    let (lead_id, lead_session) = env.create_chat_lead("lead-2", now).await;

    // 1. Dismissed at rest -> holds across exit, Host archive, restart, and explicit stop.
    let d1 = env
        .seed_native_child("d1", Some(&lead_id), None, None, Some("d1\n"), true, now)
        .await;
    env.write_session(&d1.authority, "ready", "1", Some(TWO_HOURS_MS), None);

    // 2. Dismissed at rest -> holds across hibernate and restart.
    let d2 = env
        .seed_native_child("d2", Some(&lead_id), None, None, Some("d2\n"), true, now)
        .await;
    env.write_session(&d2.authority, "ready", "1", Some(TWO_HOURS_MS), None);

    // 3. Dismissed at rest -> holds across account move at 0 turns; reappears after 1 new turn.
    let mv = env
        .seed_native_child("mv", Some(&lead_id), None, None, Some("mv\n"), true, now)
        .await;
    env.write_session(&mv.authority, "ready", "2", Some(TWO_HOURS_MS), None);

    // 4a. Chat parent already told turn_completed -> dirty + hibernate + restart -> no unfinished notice.
    let cp = env
        .seed_native_child("repc", Some(&lead_id), None, None, None, false, now)
        .await;
    env.write_session(&cp.authority, "ready", "1", None, None);

    // 5. Rest -> parent noticed -> hibernate + restart -> no second notice.
    let nh = env
        .seed_native_child("nh", Some(&lead_id), None, None, Some("nh\n"), true, now)
        .await;
    env.write_session(&nh.authority, "ready", "1", Some(TWO_HOURS_MS), None);

    env.start().await;

    // 4b. Terminal parent already told turn_completed -> dirty + hibernate + restart -> no unfinished notice.
    env.setup_terminal_parent(now).await;
    let tp = env
        .seed_native_child(
            "rept",
            None,
            Some((PARENT_SESSION, PARENT_WORKSPACE)),
            None,
            None,
            false,
            now,
        )
        .await;
    env.write_session(&tp.authority, "ready", "1", None, None);
    env.restart().await;

    // Wait for initial rest observations & turn_completed deliveries.
    let r1 = poll_until("d1 rested", || async {
        env.list(&[d1.agent_id.as_str()]).await.into_iter().next()
    })
    .await;
    assert_eq!(r1["trigger"], "rested");
    let ep1 = r1["episode"].as_str().unwrap().to_owned();

    let ep2 = poll_until("d2 rested", || async {
        env.list(&[d2.agent_id.as_str()])
            .await
            .into_iter()
            .next()
            .and_then(|v| v["episode"].as_str().map(str::to_owned))
    })
    .await;

    let mv_ep = poll_until("mv rested", || async {
        env.list(&[mv.agent_id.as_str()])
            .await
            .into_iter()
            .next()
            .and_then(|v| v["episode"].as_str().map(str::to_owned))
    })
    .await;

    poll_until("chat parent turn_completed delivered", || async {
        let notice = env.store.child_result_notice(&cp.op_id).await.unwrap()?;
        (notice.pending.is_some() || notice.heard_part.is_some()).then_some(())
    })
    .await;
    poll_until("terminal parent turn_completed delivered", || async {
        env.store
            .terminal_child_result_already_sent(&tp.op_id)
            .await
            .unwrap()
            .then_some(())
    })
    .await;

    // Wait for all four rested children (d1/d2/mv/nh) to deliver their single unfinished notices.
    let before_restart_inputs = poll_until("d1/d2/mv/nh unfinished notices", || async {
        let inputs = env.unfinished_inputs(&lead_session).await;
        (inputs.len() == 4).then_some(inputs)
    })
    .await;

    // Dismiss d1, d2, mv.
    assert!(env.dismiss(d1.agent_id.as_str(), &ep1).await);
    assert!(env.dismiss(d2.agent_id.as_str(), &ep2).await);
    assert!(env.dismiss(mv.agent_id.as_str(), &mv_ep).await);
    assert!(
        env.list(&[
            d1.agent_id.as_str(),
            d2.agent_id.as_str(),
            mv.agent_id.as_str()
        ])
        .await
        .is_empty()
    );

    // Transition 1: d1 exits, then archives across restart, then is explicitly stopped.
    env.write_session(&d1.authority, "exited", "1", None, None);
    env.write_probe_batch(vec![DeliveryEnv::probe_entry(&d1.authority, "exited")]);
    env.restart().await;
    assert!(env.list(&[d1.agent_id.as_str()]).await.is_empty());

    env.remove_session(&d1.authority);
    env.write_probe_batch(vec![DeliveryEnv::probe_entry(&d1.authority, "not_found")]);
    env.restart().await;
    assert!(env.list(&[d1.agent_id.as_str()]).await.is_empty());

    env.stop_native(&d1.agent_id, &d1.authority, "d1", now)
        .await;
    assert!(env.list(&[d1.agent_id.as_str()]).await.is_empty());

    // Transition 2: d2 hibernates across restart.
    env.hibernate_native(&d2.agent_id, &d2.authority, "d2", two_h)
        .await;
    // Transition 3: mv moves to new Host at 0 turns across restart.
    let mv_a2 = env
        .move_native(
            &mv.agent_id,
            &mv.authority,
            "acct",
            "ep-mv-2",
            "acct-b",
            now,
        )
        .await;
    env.write_session(&mv_a2, "ready", "0", Some(TWO_HOURS_MS), None);
    // Transition 4 & 5: cp & tp become dirty and hibernate; nh hibernates.
    std::fs::write(cp.worktree.join("tracked.txt"), "left-c\n").unwrap();
    env.hibernate_native(&cp.agent_id, &cp.authority, "repc", two_h)
        .await;
    std::fs::write(tp.worktree.join("tracked.txt"), "left-t\n").unwrap();
    env.hibernate_native(&tp.agent_id, &tp.authority, "rept", two_h)
        .await;
    env.hibernate_native(&nh.agent_id, &nh.authority, "nh", two_h)
        .await;

    let sentinel = env
        .seed_native_child("sent2", Some(&lead_id), None, None, Some("s\n"), false, now)
        .await;
    env.stop_native(&sentinel.agent_id, &sentinel.authority, "sent2", now)
        .await;
    env.restart().await;
    poll_until("post-restart sentinel2", || async {
        let notice = env
            .store
            .child_result_notice(&sentinel.op_id)
            .await
            .unwrap()?;
        (notice.pending.is_some() || notice.heard_part.is_some()).then_some(())
    })
    .await;

    assert!(env.list(&[d2.agent_id.as_str()]).await.is_empty());
    assert!(env.list(&[mv.agent_id.as_str()]).await.is_empty());
    assert!(
        !env.store
            .terminal_child_unfinished_already_sent(&tp.op_id)
            .await
            .unwrap()
    );
    assert_eq!(
        env.unfinished_inputs(&lead_session).await,
        before_restart_inputs
    );

    // Now mv completes 1 new turn on the new Host -> reappears with a new episode.
    env.write_session(&mv_a2, "ready", "1", Some(TWO_HOURS_MS), None);
    env.restart().await;
    let mv_after = poll_until("mv new turn episode", || async {
        env.list(&[mv.agent_id.as_str()]).await.into_iter().next()
    })
    .await;
    assert_ne!(mv_after["episode"].as_str().unwrap(), mv_ep);

    env.shutdown().await;
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
)]
async fn deleted_transcript_preserves_dismissal_and_parent_notice_across_restart() {
    let mut env = DeliveryEnv::new().await;
    let now = now_ms();
    let two_h = now - 2 * REST_AFTER_MS;
    let accounts = env.root.join("accounts");
    let profile_dir = accounts.join("codex-uf-tx");
    dure_private_files::create_private_directory(&accounts).unwrap();
    dure_private_files::create_private_directory(&profile_dir).unwrap();

    let (lead_id, lead_session) = env.create_chat_lead("lead-tx", now).await;
    env.start().await;

    let reg = env
        .call_op(
            "reg-codex",
            "provider_credential_profile.register",
            &["provider_credential_profile.register"],
            json!({
                "schemaVersion": 1,
                "providerId": "codex",
                "referenceId": "uf-tx-acct",
                "profileDirectoryName": "codex-uf-tx",
            }),
        )
        .await;
    assert_eq!(reg["kind"], "dure.backend.response", "{reg}");
    let ref_id = reg["result"]["profile"]["referenceId"]
        .as_str()
        .unwrap()
        .to_owned();
    let cred_gen = reg["result"]["profile"]["credentialGeneration"]
        .as_str()
        .unwrap()
        .to_owned();

    env.stop().await;

    // 1. Dismissed child with readable Codex transcript -> delete transcript -> holds across restart & hibernate.
    let d_child = env
        .seed_native_child("txd", Some(&lead_id), None, None, Some("tx1\n"), true, now)
        .await;
    let r_a = write_rollout(&profile_dir, "conv-uf-a", "turn-a", "Halfway through.");
    let a_a = env
        .bind_codex(&d_child.agent_id, &ref_id, &cred_gen, "conv-uf-a")
        .await;
    env.write_session(&a_a, "ready", "1", Some(TWO_HOURS_MS), None);

    // 2. Parent-noticed child with readable Codex transcript -> delete transcript -> no second notice across restart.
    let n_child = env
        .seed_native_child("txn", Some(&lead_id), None, None, Some("tx2\n"), true, now)
        .await;
    let r_b = write_rollout(&profile_dir, "conv-uf-b", "turn-b", "Still working.");
    let a_b = env
        .bind_codex(&n_child.agent_id, &ref_id, &cred_gen, "conv-uf-b")
        .await;
    env.write_session(&a_b, "ready", "1", Some(TWO_HOURS_MS), None);

    env.start().await;

    let with_tx = poll_until("d_child with transcript", || async {
        env.list(&[d_child.agent_id.as_str()])
            .await
            .into_iter()
            .next()
    })
    .await;
    let ep_a = with_tx["episode"].as_str().unwrap().to_owned();
    assert!(ep_a.starts_with("rest:turn:"), "got {ep_a}");
    assert_eq!(with_tx["lastSentence"], "Halfway through.");
    // Wait for both rested children (d_child and n_child) to deliver their
    // transcript-backed notices before dismissing and deleting the rollouts.
    let first_inputs = poll_until("d_child and n_child unfinished notices", || async {
        let inputs = env.unfinished_inputs(&lead_session).await;
        (inputs.len() == 2).then_some(inputs)
    })
    .await;

    assert!(env.dismiss(d_child.agent_id.as_str(), &ep_a).await);

    // Delete both rollout transcripts and restart.
    std::fs::remove_file(&r_a).unwrap();
    std::fs::remove_file(&r_b).unwrap();
    assert!(env.list(&[d_child.agent_id.as_str()]).await.is_empty());

    let sentinel = env
        .seed_native_child("sent3", Some(&lead_id), None, None, Some("s\n"), false, now)
        .await;
    env.stop_native(&sentinel.agent_id, &sentinel.authority, "sent3", now)
        .await;
    env.restart().await;
    poll_until("post-restart sentinel3", || async {
        let notice = env
            .store
            .child_result_notice(&sentinel.op_id)
            .await
            .unwrap()?;
        (notice.pending.is_some() || notice.heard_part.is_some()).then_some(())
    })
    .await;
    assert!(env.list(&[d_child.agent_id.as_str()]).await.is_empty());
    assert_eq!(env.unfinished_inputs(&lead_session).await, first_inputs);

    // Hibernate d_child after transcript deletion -> still dismissed across restart.
    env.hibernate_native(&d_child.agent_id, &a_a, "txd", two_h)
        .await;
    env.restart().await;
    assert!(env.list(&[d_child.agent_id.as_str()]).await.is_empty());

    env.shutdown().await;
}
