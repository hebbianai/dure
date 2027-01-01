// End-to-end tests of main-window manual-move overrides (local one-time
// permits and signed remote proofs) for per-project allowed account sets
// (#4643, #3734), run over a real control-plane transport socket.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStore as _, AgentTimelineEpochV1, AgentTimelineStore as _,
    DomainStore as _, PROJECT_ACCOUNTS_CAPABILITY_V1, PROJECT_ACCOUNTS_MANUAL_MOVE_CAPABILITY_V1,
    PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1, PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
    PROJECT_ACCOUNTS_SCHEMA_VERSION_V1, ProjectAllowedAccountV1, ProjectAllowedAccountsRecordV1,
    ProjectIdV1, ProjectRecordV1, ProviderCredentialProfileDirectoryNameV1,
    ProviderCredentialProfileRegistrationV1, ProviderCredentialProfileStore as _,
    ProviderCredentialProfileV1, ProviderIdV1, ProviderPermissionModeV1, WorkspaceIdV1,
    WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_backend_client::local_stream::connect_to_own;
use dure_control_plane::agent_conversation_api::AgentConversationRuntimeRegistry;
use dure_control_plane::{
    ClaudeStructuredRuntimeOptions, ControlPlaneEndpoint, ServeOptions,
    prepare_with_agent_conversation_runtimes,
};
use dure_phone_hub::signed_answers::{
    KEY_FILE, SignedManualMoveTarget, project_accounts_manual_move_bytes,
};
use dure_provider_profile::{
    MANUAL_MOVE_PERMIT_TTL_MS, ManualMovePermitTargetV1, ProjectAccountsManualMovePermitV1,
    verify_manual_move_permit, write_manual_move_permit, write_project_accounts,
};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;
use tokio::time::timeout;

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn now_u64() -> u64 {
    u64::try_from(now_ms()).unwrap()
}

fn sealed(seed: u8, bytes: &[u8], at_ms: u64) -> Value {
    let key = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let hex = |raw: &[u8]| -> String { raw.iter().map(|b| format!("{b:02x}")).collect() };
    json!({
        "kind": "signed",
        "atMs": at_ms,
        "key": hex(key.public_key().as_ref()),
        "signature": hex(key.sign(bytes).as_ref()),
    })
}

fn write_app_key(home: &Path, seed: u8) {
    let key = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let hex: String = key
        .public_key()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = home.join(KEY_FILE);
    let body = serde_json::to_vec(&json!({ "key": hex })).unwrap();
    let mut file = dure_private_files::create_private_file(&path).unwrap();
    file.write_all(&body).unwrap();
    file.sync_all().unwrap();
}

struct ServerHarness {
    _temp: tempfile::TempDir,
    home: std::path::PathBuf,
    scope_id: String,
    store: SqliteDomainStore,
    endpoint: ControlPlaneEndpoint,
    task: tokio::task::JoinHandle<Result<(), dure_control_plane::ControlPlaneError>>,
}

impl ServerHarness {
    async fn start() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(temp.path()).unwrap();
        let backend_root = home.join("backend");
        let discovery_root = home.join("hmux-discovery");
        dure_private_files::create_private_directory(&backend_root).unwrap();
        dure_private_files::create_private_directory(&discovery_root).unwrap();
        let hmux = home.join("unused-hmux");
        fixture_executable::write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
        let claude_runtime_root = home.join("claude-runtime");
        dure_private_files::create_private_directory(&claude_runtime_root).unwrap();
        let node_bin = home.join("unused-node");
        fixture_executable::write_fixture_executable(&node_bin, b"#!/bin/sh\nexit 1\n");
        let relay_bin = home.join("unused-relay");
        fixture_executable::write_fixture_executable(&relay_bin, b"#!/bin/sh\nexit 1\n");
        let host_entrypoint = claude_runtime_root.join("host.mjs");
        fs::write(&host_entrypoint, b"process.exit(1);\n").unwrap();

        let database = backend_root.join("application-state.sqlite3");
        let store = SqliteDomainStore::open(&database).await.unwrap();

        let prepared = prepare_with_agent_conversation_runtimes(
            ServeOptions {
                home: home.clone(),
                hmux_bin: hmux.clone(),
                hmux_runtime_bin: hmux,
                hmux_discovery_root: discovery_root,
                claude_structured_runtime: Some(ClaudeStructuredRuntimeOptions {
                    node_bin,
                    host_entrypoint,
                    relay_bin,
                    runtime_root: claude_runtime_root,
                }),
                launch_executable: None,
                expected_generation: None,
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
        let scope_json: Value =
            serde_json::from_slice(&fs::read(backend_root.join("scope.json")).unwrap()).unwrap();
        let scope_id = scope_json["scopeId"].as_str().unwrap().to_owned();
        Self {
            _temp: temp,
            home,
            scope_id,
            store,
            endpoint,
            task,
        }
    }

    async fn call(&self, request_id: &str, op: &str, caps: &[&str], body: Value) -> Value {
        let mut stream = connect_to_own(&self.endpoint.socket_path).await.unwrap();
        let req = json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-transport/v1",
            "kind": "dure.backend.request",
            "requestId": request_id,
            "operation": op,
            "expected": {
                "backendId": self.endpoint.backend_id,
                "generation": self.endpoint.generation,
                "protocol": { "minimum": { "major": 1, "minor": 0 }, "maximum": { "major": 1, "minor": 0 } },
                "requiredCapabilities": caps,
            },
            "body": body,
        });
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

    async fn register_project(&self, id: &str, name: &str) -> std::path::PathBuf {
        let dir = self.home.join("repos").join(id);
        fs::create_dir_all(&dir).unwrap();
        let registered = self
            .call(
                &format!("reg-{id}"),
                "projects.register",
                &["projects.register"],
                json!({
                    "schemaVersion": 1,
                    "projectId": id,
                    "displayName": name,
                    "root": dir.to_str().unwrap(),
                }),
            )
            .await;
        assert_eq!(registered["kind"], "dure.backend.response", "{registered}");
        self.store
            .upsert_project(&ProjectRecordV1 {
                project_id: ProjectIdV1::new(id).unwrap(),
                root_path: dir.to_string_lossy().into_owned(),
                display_name: name.into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        self.store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new(format!("ws-{id}")).unwrap(),
                project_id: ProjectIdV1::new(id).unwrap(),
                root_path: dir.to_string_lossy().into_owned(),
                base_commit_sha: None,
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .await
            .unwrap();
        dir
    }

    async fn register_account(
        &self,
        provider: &str,
        account_id: &str,
        generation: &str,
    ) -> ProviderCredentialProfileV1 {
        let dir_name = format!("{provider}-{account_id}");
        let accounts_dir = self.home.join("accounts");
        if !accounts_dir.exists() {
            dure_private_files::create_private_directory(&accounts_dir).unwrap();
        }
        let dir = accounts_dir.join(&dir_name);
        if !dir.exists() {
            dure_private_files::create_private_directory(&dir).unwrap();
        }
        let (profile_device, profile_inode) =
            dure_private_files::Entry::at(&dir).unwrap().node_id();
        let profile = ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: ProviderIdV1::new(provider).unwrap(),
            reference_id: account_id.into(),
            credential_generation: generation.into(),
        };
        let registration = ProviderCredentialProfileRegistrationV1 {
            profile: profile.clone(),
            profile_directory_name: ProviderCredentialProfileDirectoryNameV1::new(
                &profile.provider_id,
                dir_name,
            )
            .unwrap(),
            profile_device,
            profile_inode,
        };
        self.store
            .register_provider_credential_profile(None, &registration)
            .await
            .unwrap();
        profile
    }

    async fn create_chat_agent(
        &self,
        agent_id: &str,
        project_id: &str,
        provider: &str,
        execution_profile: AgentExecutionProfileV1,
    ) {
        let aid = AgentIdV1::new(agent_id).unwrap();
        let pid = ProviderIdV1::new(provider).unwrap();
        self.store
            .upsert_agent(&AgentRecordV1 {
                agent_id: aid.clone(),
                workspace_id: WorkspaceIdV1::new(format!("ws-{project_id}")).unwrap(),
                provider_id: pid.clone(),
                display_name: agent_id.into(),
                created_at_ms: 10,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
        let selection = AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: aid.clone(),
            provider_id: pid.clone(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: execution_profile.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        };
        self.store
            .initialize_agent_runtime_selection(&selection)
            .await
            .unwrap();
        let conversation = format!("conv-{agent_id}");
        if provider == "claude"
            && let AgentExecutionProfileV1::CredentialReference { reference_id, .. } =
                &execution_profile
        {
            let dir = self
                .home
                .join("accounts")
                .join(format!("{provider}-{reference_id}"))
                .join("projects")
                .join("source-project");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join(format!("{conversation}.jsonl")),
                format!(
                    "{{\"type\":\"user\",\"sessionId\":\"{conversation}\",\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n"
                ),
            )
            .unwrap();
        }
        self.store
            .create_agent_interaction(&AgentInteractionBindingV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: AgentInteractionSessionIdV1::new(format!("int-{agent_id}"))
                    .unwrap(),
                agent_id: aid,
                provider_id: pid,
                execution_profile,
                provider_conversation_ref: Some(conversation),
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "rt-1".into(),
                    provider_epoch: "pe-1".into(),
                },
                timeline_epoch: AgentTimelineEpochV1::new("tl-1").unwrap(),
                binding_revision: 1,
                history_complete: true,
                created_at_ms: 10,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
    }
}

impl Drop for ServerHarness {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn write_allowed(home: &Path, project_id: &str, accounts: &[(&str, &str)]) {
    write_project_accounts(
        home,
        &ProjectAllowedAccountsRecordV1 {
            schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            project_id: ProjectIdV1::new(project_id).unwrap(),
            accounts: accounts
                .iter()
                .map(|(p, a)| ProjectAllowedAccountV1 {
                    provider_id: ProviderIdV1::new(*p).unwrap(),
                    account_id: (*a).into(),
                    provider_identity: None,
                })
                .collect(),
            updated_at_ms: now_ms(),
        },
    )
    .unwrap();
}

#[tokio::test]
async fn project_move_preview_requires_manual_override_and_leaves_permit_unconsumed() {
    let srv = ServerHarness::start().await;
    srv.register_project("proj-strict", "Strict").await;
    srv.register_project("proj-open", "Open").await;
    srv.register_project("proj-other", "Other").await;
    let work = srv.register_account("claude", "work", "gen-work").await;
    let work_exec = AgentExecutionProfileV1::CredentialReference {
        reference_id: work.reference_id.clone(),
        credential_generation: Some(work.credential_generation.clone()),
    };
    srv.create_chat_agent("agent-move", "proj-strict", "claude", work_exec)
        .await;

    write_allowed(&srv.home, "proj-strict", &[("claude", "work")]);
    write_allowed(&srv.home, "proj-other", &[("claude", "other")]);

    let preview_caps = &[
        "agent_runtime.project_move.preview.v1",
        PROJECT_ACCOUNTS_MANUAL_MOVE_CAPABILITY_V1,
    ];

    // 1. Widening move (strict -> open) without override is refused.
    let no_override = srv
        .call(
            "pm-1",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-1",
            }),
        )
        .await;
    assert_eq!(
        no_override["error"]["code"],
        PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1
    );

    // 2. Move to project disallowing current account (strict -> other) without override is refused.
    let disallowed = srv
        .call(
            "pm-2",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-other",
                "idempotencyKey": "pm-key-2",
            }),
        )
        .await;
    assert_eq!(
        disallowed["error"]["code"],
        PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
    );

    // 3. Permit for wrong target project or wrong agent or expired is refused.
    let now = now_ms();
    let wrong_target_token = "11111111111111111111111111111111";
    write_manual_move_permit(
        &srv.home,
        wrong_target_token,
        &ProjectAccountsManualMovePermitV1 {
            schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-move").unwrap(),
            target: ManualMovePermitTargetV1::Project {
                project_id: ProjectIdV1::new("proj-other").unwrap(),
            },
            issued_at_ms: now,
            expires_at_ms: now + MANUAL_MOVE_PERMIT_TTL_MS,
        },
    )
    .unwrap();
    let wrong_target_resp = srv
        .call(
            "pm-3",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-3",
                "projectAccountsOverride": {
                    "kind": "local_permit",
                    "token": wrong_target_token,
                }
            }),
        )
        .await;
    assert_eq!(
        wrong_target_resp["error"]["code"],
        PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1
    );

    let expired_token = "22222222222222222222222222222222";
    write_manual_move_permit(
        &srv.home,
        expired_token,
        &ProjectAccountsManualMovePermitV1 {
            schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-move").unwrap(),
            target: ManualMovePermitTargetV1::Project {
                project_id: ProjectIdV1::new("proj-open").unwrap(),
            },
            issued_at_ms: now - MANUAL_MOVE_PERMIT_TTL_MS - 1000,
            expires_at_ms: now - 1000,
        },
    )
    .unwrap();
    let expired_resp = srv
        .call(
            "pm-4",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-4",
                "projectAccountsOverride": {
                    "kind": "local_permit",
                    "token": expired_token,
                }
            }),
        )
        .await;
    assert_eq!(
        expired_resp["error"]["code"],
        PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1
    );

    // 4. Valid local permit allows preview WITHOUT consuming the permit.
    let good_token = "33333333333333333333333333333333";
    write_manual_move_permit(
        &srv.home,
        good_token,
        &ProjectAccountsManualMovePermitV1 {
            schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-move").unwrap(),
            target: ManualMovePermitTargetV1::Project {
                project_id: ProjectIdV1::new("proj-open").unwrap(),
            },
            issued_at_ms: now,
            expires_at_ms: now + MANUAL_MOVE_PERMIT_TTL_MS,
        },
    )
    .unwrap();
    let allowed = srv
        .call(
            "pm-5",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-5",
                "projectAccountsOverride": {
                    "kind": "local_permit",
                    "token": good_token,
                }
            }),
        )
        .await;
    assert!(
        allowed.get("error").is_none(),
        "expected preview to succeed with local permit, got: {allowed}"
    );
    assert!(
        verify_manual_move_permit(
            &srv.home,
            good_token,
            &AgentIdV1::new("agent-move").unwrap(),
            &ManualMovePermitTargetV1::Project {
                project_id: ProjectIdV1::new("proj-open").unwrap(),
            },
            now,
            false,
        )
        .unwrap(),
        "preview must not consume the local permit before apply"
    );

    // 5. Signed remote override: missing app key -> project_accounts_no_key,
    // wrong app key -> project_accounts_other_app, matching key -> succeeds without consuming.
    let at = now_u64();
    let bytes = project_accounts_manual_move_bytes(
        &srv.scope_id,
        "agent-move",
        SignedManualMoveTarget::Project {
            project_id: "proj-open",
        },
        at,
    );
    let no_key_resp = srv
        .call(
            "pm-6",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-6",
                "projectAccountsOverride": sealed(7, &bytes, at),
            }),
        )
        .await;
    assert_eq!(no_key_resp["error"]["code"], "project_accounts_no_key");

    write_app_key(&srv.home, 7);
    let wrong_key_resp = srv
        .call(
            "pm-7",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-7",
                "projectAccountsOverride": sealed(9, &bytes, at),
            }),
        )
        .await;
    assert_eq!(
        wrong_key_resp["error"]["code"],
        "project_accounts_other_app"
    );

    let signed_ok = srv
        .call(
            "pm-8",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-8",
                "projectAccountsOverride": sealed(7, &bytes, at),
            }),
        )
        .await;
    assert!(
        signed_ok.get("error").is_none(),
        "expected signed preview to succeed, got: {signed_ok}"
    );
    // Still not consumed by preview -> a second preview with the same timestamp works.
    let signed_again = srv
        .call(
            "pm-9",
            "agent_runtime.project_move.preview.v1",
            preview_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-move",
                "projectId": "proj-open",
                "idempotencyKey": "pm-key-9",
                "projectAccountsOverride": sealed(7, &bytes, at),
            }),
        )
        .await;
    assert!(
        signed_again.get("error").is_none(),
        "preview must not consume signed manual-move timestamp, got: {signed_again}"
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn account_switch_without_override_is_refused_and_valid_override_passes_gate_and_is_single_use()
 {
    exercise_account_switch(false, false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn keep_alone_requires_the_same_once_only_move_proof() {
    exercise_account_switch(true, false).await;
    exercise_account_switch(true, true).await;
}

async fn exercise_account_switch(keep: bool, signed: bool) {
    let srv = ServerHarness::start().await;
    srv.register_project("proj-strict", "Strict").await;
    let work = srv.register_account("claude", "work", "gen-work").await;
    let personal = srv
        .register_account("claude", "personal", "gen-personal")
        .await;
    let work_exec = AgentExecutionProfileV1::CredentialReference {
        reference_id: work.reference_id.clone(),
        credential_generation: Some(work.credential_generation.clone()),
    };
    srv.create_chat_agent("agent-switch", "proj-strict", "claude", work_exec)
        .await;
    if keep {
        dure_provider_profile::project_accounts::write_account_keep(
            &srv.home,
            &dure_app::AccountKeepRecordV1 {
                schema_version: 1,
                account: dure_app::ProjectAllowedAccountV1 {
                    provider_id: ProviderIdV1::new("claude").unwrap(),
                    account_id: "personal".into(),
                    provider_identity: None,
                },
                project_ids: vec![dure_app::ProjectIdV1::new("notes").unwrap()],
                updated_at_ms: 1,
            },
        )
        .unwrap();
    } else {
        write_allowed(&srv.home, "proj-strict", &[("claude", "work")]);
    }

    let transition_caps = &[
        "agent_runtime.transition",
        PROJECT_ACCOUNTS_CAPABILITY_V1,
        PROJECT_ACCOUNTS_MANUAL_MOVE_CAPABILITY_V1,
    ];
    let target_exec = json!({
        "kind": "credential_reference",
        "reference_id": personal.reference_id,
        "credential_generation": personal.credential_generation,
    });

    // 1. CLI / unconfirmed switch outside the project's accounts is refused.
    let refused = srv
        .call(
            "sw-1",
            "agent_runtime.transition",
            transition_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-switch",
                "expectedSourceRevision": 1,
                "targetInteractionProfile": "structured_protocol",
                "targetExecutionProfile": target_exec,
                "sourceStopPolicy": "preserve",
            }),
        )
        .await;
    assert_eq!(
        refused["error"]["code"],
        PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
    );

    // 2. Permit for a different account is refused.
    let now = now_ms();
    let wrong_acct_token = "44444444444444444444444444444444";
    write_manual_move_permit(
        &srv.home,
        wrong_acct_token,
        &ProjectAccountsManualMovePermitV1 {
            schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-switch").unwrap(),
            target: ManualMovePermitTargetV1::Account {
                provider_id: ProviderIdV1::new("claude").unwrap(),
                account_id: "other".into(),
            },
            issued_at_ms: now,
            expires_at_ms: now + MANUAL_MOVE_PERMIT_TTL_MS,
        },
    )
    .unwrap();
    let wrong_acct = srv
        .call(
            "sw-2",
            "agent_runtime.transition",
            transition_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-switch",
                "expectedSourceRevision": 1,
                "targetInteractionProfile": "structured_protocol",
                "targetExecutionProfile": target_exec,
                "sourceStopPolicy": "preserve",
                "projectAccountsOverride": {
                    "kind": "local_permit",
                    "token": wrong_acct_token,
                },
            }),
        )
        .await;
    assert_eq!(
        wrong_acct["error"]["code"],
        PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
    );

    if signed {
        write_app_key(&srv.home, 7);
        let at = now_u64();
        let bytes = project_accounts_manual_move_bytes(
            &srv.scope_id,
            "agent-switch",
            SignedManualMoveTarget::Account {
                provider_id: "claude",
                account_id: "personal",
            },
            at,
        );
        let body = json!({
            "schemaVersion":1, "agentId":"agent-switch","expectedSourceRevision":1,
            "targetInteractionProfile":"structured_protocol","targetExecutionProfile":target_exec,
            "sourceStopPolicy":"preserve","projectAccountsOverride":sealed(7,&bytes,at)
        });
        let response = srv
            .call(
                "sw-signed",
                "agent_runtime.transition",
                transition_caps,
                body,
            )
            .await;
        assert_ne!(
            response["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
            "{response}"
        );
        assert!(
            srv.home.join("project-accounts-moves-last.json").exists(),
            "{response}"
        );
        return;
    }
    // 3. Valid local permit passes the project-accounts gate and is consumed at admission.
    let good_switch_token = "55555555555555555555555555555555";
    write_manual_move_permit(
        &srv.home,
        good_switch_token,
        &ProjectAccountsManualMovePermitV1 {
            schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-switch").unwrap(),
            target: ManualMovePermitTargetV1::Account {
                provider_id: ProviderIdV1::new("claude").unwrap(),
                account_id: "personal".into(),
            },
            issued_at_ms: now,
            expires_at_ms: now + MANUAL_MOVE_PERMIT_TTL_MS,
        },
    )
    .unwrap();
    let with_permit = srv
        .call(
            "sw-3",
            "agent_runtime.transition",
            transition_caps,
            json!({
                "schemaVersion": 1,
                "agentId": "agent-switch",
                "expectedSourceRevision": 1,
                "targetInteractionProfile": "structured_protocol",
                "targetExecutionProfile": target_exec,
                "sourceStopPolicy": "preserve",
                "projectAccountsOverride": {
                    "kind": "local_permit",
                    "token": good_switch_token,
                },
            }),
        )
        .await;
    assert_ne!(
        with_permit["error"]["code"],
        json!(PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1),
        "valid local permit must pass the project-accounts gate: {with_permit}"
    );
    // The permit was consumed on admission, so it can no longer verify.
    assert!(
        !verify_manual_move_permit(
            &srv.home,
            good_switch_token,
            &AgentIdV1::new("agent-switch").unwrap(),
            &ManualMovePermitTargetV1::Account {
                provider_id: ProviderIdV1::new("claude").unwrap(),
                account_id: "personal".into(),
            },
            now,
            false,
        )
        .unwrap(),
        "local permit must be single-use once admitted"
    );
}
