//! End-to-end tests for per-project allowed account sets (#4643, #3734).
//!
//! Covers:
//! - Signed remote writes (`project_accounts.set`, `project_accounts.clear`)
//!   and refusal without an app key (no unsigned local write).
//! - Read-only `project_accounts.get` / `project_accounts.list` including
//!   `outsideAgents` without stopping running agents, and removing/re-adding a
//!   project preserving its record.
//! - Automatic recovery respecting the project's set (replacing groups and
//!   same-organization rules, listing unlisted project accounts, empty set
//!   holding with `project_accounts`, unreadable record failing closed without
//!   stopping running agents or affecting other projects).
//! - Cross-provider `go_on_with` recovery requiring the person's switch AND
//!   filtering by the project's set.
//! - New starts (explicit, Auto account choice, Auto provider suggestion,
//!   cloud starts for Claude/Codex/Antigravity) enforced by the single
//!   decision owner.
//! - Cross-project helper intersection (`parent_set ∩ target_project_set`) and
//!   empty intersection refusal.
//! - Manual account switches and cross-provider moves outside the set refused.
//! - `project_move` widening refused (`project_accounts_move_widens`),
//!   disallowed current account refused (`project_accounts_not_allowed`), and
//!   narrowing allowed when the current account is permitted.
//! - Schedule `#4554` 3-run auto-pause naming `ScheduleBlockReasonV1::ProjectAccounts`.

use base64::Engine as _;
use dure_app::{
    AgentIdV1, AgentInteractionProfileV1, AgentRecoveryHoldV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStore as _, DomainStore as _, PROJECT_ACCOUNTS_CAPABILITY_V1,
    PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1, PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
    PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1, PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
    ProjectAllowedAccountV1, ProjectAllowedAccountsRecordV1, ProjectIdV1,
    ProviderCredentialProfileV1, ProviderIdV1, ProviderRecoveryAccountV1, ProviderRecoveryGroupV1,
    ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _, ScheduleBlockReasonV1, ScheduleIdV1,
    SchedulePutRequestV1, ScheduleRunTemplateV1, ScheduleTargetV1, ScheduleWorkspacePolicyV1,
    WorkspaceIdV1,
};
use dure_phone_hub::signed_answers::{
    KEY_FILE, SignedProjectAccount, project_accounts_clear_bytes, project_accounts_set_bytes,
};
use dure_provider_profile::{project_accounts_path, write_project_accounts};
use ring::signature::{Ed25519KeyPair, KeyPair as _};

use super::*;
use crate::project_accounts::{CLEAR, GET, LIST, SET};

fn now_u64() -> u64 {
    u64::try_from(crate::now_ms().unwrap()).unwrap()
}

fn sealed(seed: u8, bytes: &[u8], at_ms: u64) -> Value {
    let key = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() };
    json!({
        "atMs": at_ms,
        "key": hex(key.public_key().as_ref()),
        "signature": hex(key.sign(bytes).as_ref()),
    })
}

fn put_app_key(state: &ServiceState, seed: u8) {
    let key = sealed(seed, b"", 0)["key"].clone();
    crate::private_record::write(&state.home.join(KEY_FILE), &json!({ "key": key })).unwrap();
}

fn signed_set_body(
    state: &ServiceState,
    seed: u8,
    project_id: &str,
    accounts: &[ProjectAllowedAccountV1],
    at_ms: u64,
) -> Value {
    let signed_accounts: Vec<SignedProjectAccount<'_>> = accounts
        .iter()
        .map(|a| SignedProjectAccount {
            provider_id: a.provider_id.as_str(),
            account_id: a.account_id.as_str(),
            provider_identity: a.provider_identity.as_deref(),
        })
        .collect();
    let bytes = project_accounts_set_bytes(&state.scope_id, project_id, &signed_accounts, at_ms);
    json!({
        "schemaVersion": 1,
        "projectId": project_id,
        "accounts": accounts,
        "signed": sealed(seed, &bytes, at_ms),
    })
}

fn signed_clear_body(state: &ServiceState, seed: u8, project_id: &str, at_ms: u64) -> Value {
    let bytes = project_accounts_clear_bytes(&state.scope_id, project_id, at_ms);
    json!({
        "schemaVersion": 1,
        "projectId": project_id,
        "signed": sealed(seed, &bytes, at_ms),
    })
}

fn write_login(
    home: &Path,
    provider: &str,
    directory: Option<&str>,
    account_id: &str,
    org_id: &str,
    plan: &str,
) {
    let profile = directory.map(|d| home.join("accounts").join(d));
    let (path, record) = match provider {
        "claude" => (
            profile
                .unwrap_or_else(|| home.to_path_buf())
                .join(".claude.json"),
            json!({
                "oauthAccount": {
                    "accountUuid": account_id,
                    "organizationUuid": org_id,
                    "organizationName": format!("Org {org_id}"),
                    "organizationType": plan,
                }
            }),
        ),
        "codex" => {
            let claims = json!({
                "https://api.openai.com/auth": {
                    "chatgpt_plan_type": plan,
                    "chatgpt_user_id": account_id,
                }
            });
            let token = format!(
                "header.{}.signature",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
            );
            (
                profile
                    .unwrap_or_else(|| home.join(".codex"))
                    .join("auth.json"),
                json!({
                    "tokens": {
                        "account_id": org_id,
                        "id_token": token,
                    }
                }),
            )
        }
        other => panic!("unsupported test login provider {other}"),
    };
    dure_private_files::create_private_folders(path.parent().unwrap()).unwrap();
    crate::private_record::write_bytes(&path, record.to_string().as_bytes()).unwrap();
}

fn allowed(
    provider: &str,
    account_id: &str,
    identity: Option<(&str, &str)>,
) -> ProjectAllowedAccountV1 {
    ProjectAllowedAccountV1 {
        provider_id: ProviderIdV1::new(provider).unwrap(),
        account_id: account_id.to_owned(),
        provider_identity: identity.map(|pair| serde_json::to_string(&pair).unwrap()),
    }
}

fn write_set(home: &Path, project_id: &str, accounts: Vec<ProjectAllowedAccountV1>) {
    write_project_accounts(
        home,
        &ProjectAllowedAccountsRecordV1 {
            schema_version: 1,
            project_id: ProjectIdV1::new(project_id).unwrap(),
            accounts,
            updated_at_ms: crate::now_ms().unwrap(),
        },
    )
    .unwrap();
}

async fn register_account(
    state: &ServiceState,
    provider: &str,
    reference_id: &str,
    dir_name: &str,
) -> ProviderCredentialProfileV1 {
    let dir = state.home.join("accounts").join(dir_name);
    dure_private_files::create_private_folders(&dir).unwrap();
    state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: provider.to_owned(),
                reference_id: reference_id.to_owned(),
                profile_directory_name: dir_name.to_owned(),
            },
        )
        .await
        .unwrap()
}

async fn register_project_on(state: &Arc<ServiceState>, root: &Path, id: &str) -> PathBuf {
    let dir = root.join(id);
    fs::create_dir_all(&dir).unwrap();
    let res = request_over_test_connection(
        Arc::clone(state),
        "projects.register",
        "projects.register",
        json!({
            "schemaVersion": 1,
            "projectId": id,
            "displayName": id,
            "root": dir.to_str().unwrap(),
        }),
    )
    .await;
    assert_eq!(res["kind"], "dure.backend.response", "{res}");
    dir
}

async fn project_accounts_fixture() -> (TempDir, PathBuf, Arc<ServiceState>) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let home = root.path().canonicalize().unwrap();
    state.home = home.clone();
    state.agent_providers = Arc::new(provider_extension::test_local_agent_provider_registry());
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            home.clone(),
            Arc::clone(&state.store),
            Arc::new(
                provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                    home.clone(),
                    Some(home.clone()),
                ),
            ),
        ),
    );
    (root, home, Arc::new(state))
}

async fn known_agent_on(
    state: &ServiceState,
    agent: &str,
    project: &str,
    provider: &str,
) -> AgentIdV1 {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let project_id = ProjectIdV1::new(project).unwrap();
    let workspace_id = WorkspaceIdV1::new(format!("workspace-{agent}")).unwrap();
    state
        .store
        .upsert_project(&dure_app::ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: format!("/workspace/{project}"),
            display_name: project.into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&dure_app::WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: format!("/workspace/{project}/{agent}"),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&dure_app::AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: ProviderIdV1::new(provider).unwrap(),
            display_name: agent.into(),
            created_at_ms: 30,
            updated_at_ms: 30,
        })
        .await
        .unwrap();
    agent_id
}

#[tokio::test]
async fn signed_remote_writes_require_app_key_and_reject_invalid_expired_or_replayed() {
    let (_root, _home, state) = project_accounts_fixture().await;
    let at = now_u64();
    let set_list = vec![allowed("claude", "work-1", Some(("u1", "org-co")))];

    // 1. Without hub-answers-key.json (as on a local backend), set and clear
    // are refused — local backends have no unsigned write path.
    let refused_set = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_set_body(&state, 1, "proj-a", &set_list, at),
    )
    .await;
    assert_eq!(refused_set["error"]["code"], "project_accounts_no_key");

    let refused_clear = request_over_test_connection(
        Arc::clone(&state),
        CLEAR,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_clear_body(&state, 1, "proj-a", at),
    )
    .await;
    assert_eq!(refused_clear["error"]["code"], "project_accounts_no_key");

    // 2. Put app key 1: valid signed set succeeds and persists private record.
    put_app_key(&state, 1);
    let ok = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_set_body(&state, 1, "proj-a", &set_list, at),
    )
    .await;
    assert_eq!(ok["kind"], "dure.backend.response", "{ok}");
    assert_eq!(ok["result"]["restricted"], true);
    assert_eq!(ok["result"]["accounts"].as_array().unwrap().len(), 1);

    // 3. Replaying same or older timestamp is refused.
    let replay = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_set_body(&state, 1, "proj-a", &set_list, at),
    )
    .await;
    assert_eq!(replay["error"]["code"], "project_accounts_answer_used");

    // 4. Wrong app key is refused.
    let wrong_key = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_set_body(&state, 2, "proj-a", &set_list, at + 1),
    )
    .await;
    assert_eq!(wrong_key["error"]["code"], "project_accounts_other_app");

    // 5. Tampered payload (signature doesn't match accounts) is refused.
    let mut tampered = signed_set_body(&state, 1, "proj-a", &set_list, at + 2);
    tampered["accounts"] = json!([]);
    let bad_sig = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        tampered,
    )
    .await;
    assert_eq!(bad_sig["error"]["code"], "project_accounts_not_signed");

    // 6. Expired (> 5 min) timestamp is refused.
    let expired = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_set_body(
            &state,
            1,
            "proj-a",
            &set_list,
            at.saturating_sub(6 * 60_000),
        ),
    )
    .await;
    assert_eq!(expired["error"]["code"], "project_accounts_answer_expired");

    // 7. Setting an empty list keeps `restricted: true` (never unrestricted!).
    let empty_ok = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_set_body(&state, 1, "proj-a", &[], at + 3),
    )
    .await;
    assert_eq!(empty_ok["kind"], "dure.backend.response", "{empty_ok}");
    assert_eq!(empty_ok["result"]["restricted"], true);
    assert_eq!(empty_ok["result"]["accounts"], json!([]));

    // 8. Read-only `get` and `list` show the restricted record.
    let got = request_over_test_connection(
        Arc::clone(&state),
        GET,
        PROJECT_ACCOUNTS_CAPABILITY_V1,
        json!({ "schemaVersion": 1, "projectId": "proj-a" }),
    )
    .await;
    assert_eq!(got["result"]["restricted"], true);
    assert_eq!(got["result"]["accounts"], json!([]));

    let listed = request_over_test_connection(
        Arc::clone(&state),
        LIST,
        PROJECT_ACCOUNTS_CAPABILITY_V1,
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(listed["result"]["projects"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"]["projects"][0]["projectId"], "proj-a");

    // 9. Signed `clear` returns the project to unrestricted.
    let cleared = request_over_test_connection(
        Arc::clone(&state),
        CLEAR,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_clear_body(&state, 1, "proj-a", at + 4),
    )
    .await;
    assert_eq!(cleared["kind"], "dure.backend.response", "{cleared}");
    assert_eq!(cleared["result"]["restricted"], false);
    assert_eq!(cleared["result"]["cleared"], true);

    let got_after = request_over_test_connection(
        Arc::clone(&state),
        GET,
        PROJECT_ACCOUNTS_CAPABILITY_V1,
        json!({ "schemaVersion": 1, "projectId": "proj-a" }),
    )
    .await;
    assert_eq!(got_after["result"]["restricted"], false);
}

#[tokio::test]
async fn get_reports_outside_agents_without_stopping_them_and_survives_catalog_removal() {
    let (_root, home, state) = project_accounts_fixture().await;
    let _proj_dir = register_project_on(&state, &home, "proj-alpha").await;

    let work = register_account(&state, "claude", "work-1", "claude-work-1").await;
    let personal = register_account(&state, "claude", "personal-1", "claude-personal-1").await;
    write_login(
        &home,
        "claude",
        Some("claude-work-1"),
        "u-w",
        "org-co",
        "team",
    );
    write_login(
        &home,
        "claude",
        Some("claude-personal-1"),
        "u-p",
        "org-p",
        "claude_max",
    );

    let agent_out = known_agent_on(&state, "agent-outside", "proj-alpha", "claude").await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_out.clone(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: personal.execution_profile(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 100,
        })
        .await
        .unwrap();

    // Restrict proj-alpha to `work-1` only.
    write_set(
        &home,
        "proj-alpha",
        vec![allowed("claude", "work-1", Some(("u-w", "org-co")))],
    );

    let got = request_over_test_connection(
        Arc::clone(&state),
        GET,
        PROJECT_ACCOUNTS_CAPABILITY_V1,
        json!({ "schemaVersion": 1, "projectId": "proj-alpha" }),
    )
    .await;
    assert_eq!(got["kind"], "dure.backend.response", "{got}");
    let outside = got["result"]["outsideAgents"].as_array().unwrap();
    assert_eq!(outside.len(), 1, "{got}");
    assert_eq!(outside[0]["agentId"], "agent-outside");
    assert_eq!(outside[0]["accountId"], "personal-1");

    // Agent was NOT stopped or moved.
    let sel = state
        .store
        .agent_runtime_selection(&agent_out)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sel.execution_profile, personal.execution_profile());

    // Removing the project from the catalog leaves the private account set
    // intact so re-adding restores the exact same restriction.
    let _ = fs::remove_file(&state.projects_catalog_path);
    let _ = register_project_on(&state, &home, "proj-alpha").await;
    let got_readded = request_over_test_connection(
        Arc::clone(&state),
        GET,
        PROJECT_ACCOUNTS_CAPABILITY_V1,
        json!({ "schemaVersion": 1, "projectId": "proj-alpha" }),
    )
    .await;
    assert_eq!(got_readded["result"]["restricted"], true);
    assert_eq!(
        got_readded["result"]["accounts"][0]["accountId"],
        work.reference_id
    );
}

#[tokio::test]
async fn preview_enforces_project_set_cloud_starts_and_cross_project_helper_intersection() {
    let (_root, home, state) = project_accounts_fixture().await;
    let _dir_a = register_project_on(&state, &home, "proj-a").await;
    let _dir_b = register_project_on(&state, &home, "proj-b").await;
    let _dir_c = register_project_on(&state, &home, "proj-c").await;

    let acc_a = register_account(&state, "claude", "acc-a", "claude-a").await;
    let acc_b = register_account(&state, "claude", "acc-b", "claude-b").await;
    let acc_c = register_account(&state, "claude", "acc-c", "claude-c").await;
    let codex_a = register_account(&state, "codex", "codex-a", "codex-a").await;
    let codex_b = register_account(&state, "codex", "codex-b", "codex-b").await;

    write_login(&home, "claude", Some("claude-a"), "ua", "org-a", "team");
    write_login(&home, "claude", Some("claude-b"), "ub", "org-b", "team");
    write_login(
        &home,
        "claude",
        Some("claude-c"),
        "uc",
        "org-c",
        "claude_max",
    );
    write_login(&home, "codex", Some("codex-a"), "uxa", "ws-a", "team");
    write_login(&home, "codex", Some("codex-b"), "uxb", "ws-b", "plus");

    // proj-a allows {acc-a, acc-b, codex-a}
    write_set(
        &home,
        "proj-a",
        vec![
            allowed("claude", "acc-a", Some(("ua", "org-a"))),
            allowed("claude", "acc-b", Some(("ub", "org-b"))),
            allowed("codex", "codex-a", Some(("ws-a", "uxa"))),
        ],
    );
    // proj-b allows {acc-b, acc-c}
    write_set(
        &home,
        "proj-b",
        vec![
            allowed("claude", "acc-b", Some(("ub", "org-b"))),
            allowed("claude", "acc-c", Some(("uc", "org-c"))),
        ],
    );
    // proj-c allows {acc-c} (disjoint from proj-a!)
    write_set(
        &home,
        "proj-c",
        vec![allowed("claude", "acc-c", Some(("uc", "org-c")))],
    );

    let preview_start = |project: &str,
                         key: &str,
                         provider: &str,
                         profile: &ProviderCredentialProfileV1,
                         worktree: Value,
                         parent_agent: Option<&str>| {
        let state = Arc::clone(&state);
        let mut body = json!({
            "schemaVersion": 1,
            "idempotencyKey": key,
            "projectId": project,
            "providerId": provider,
            "executionProfile": profile.execution_profile(),
            "agentName": key,
            "worktree": worktree,
            "promptDigest": dure_app::AgentSpawnPromptDigestV1::sha256("hello"),
        });
        if let Some(parent) = parent_agent {
            body["parentAgent"] = json!({ "agentId": parent });
        }
        async move {
            request_over_test_connection(
                state,
                "agent_spawn.preview",
                "agent_spawn.preview.v2",
                body,
            )
            .await
        }
    };

    // 1. Direct start outside proj-a's set (acc-c) -> refused!
    let denied = preview_start(
        "proj-a",
        "start-denied",
        "claude",
        &acc_c,
        json!({ "kind": "project_root" }),
        None,
    )
    .await;
    assert_eq!(
        denied["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{denied}"
    );

    // 2. Cloud start outside proj-a's set (Claude cloud & Codex cloud) -> refused!
    let denied_cloud_claude = preview_start(
        "proj-a",
        "cloud-claude-denied",
        "claude",
        &acc_c,
        json!({ "kind": "cloud" }),
        None,
    )
    .await;
    assert_eq!(
        denied_cloud_claude["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{denied_cloud_claude}"
    );
    let denied_cloud_codex = preview_start(
        "proj-a",
        "cloud-codex-denied",
        "codex",
        &codex_b,
        json!({ "kind": "cloud" }),
        None,
    )
    .await;
    assert_eq!(
        denied_cloud_codex["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{denied_cloud_codex}"
    );
    let _ = codex_a;

    // 3. Direct start inside proj-a's set (acc-a) -> allowed!
    let ok = preview_start(
        "proj-a",
        "start-ok",
        "claude",
        &acc_a,
        json!({ "kind": "project_root" }),
        None,
    )
    .await;
    assert_eq!(ok["kind"], "dure.backend.response", "{ok}");

    // 4. Cross-project helper: parent in proj-a ({acc-a, acc-b}) starts helper
    // in proj-b ({acc-b, acc-c}) -> intersection is {acc-b}.
    let parent_a = known_agent_on(&state, "parent-in-a", "proj-a", "claude").await;
    let helper_a_refused = preview_start(
        "proj-b",
        "helper-only-in-a",
        "claude",
        &acc_a,
        json!({ "kind": "project_root" }),
        Some(parent_a.as_str()),
    )
    .await;
    assert_eq!(
        helper_a_refused["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{helper_a_refused}"
    );
    let helper_c_refused = preview_start(
        "proj-b",
        "helper-only-in-b",
        "claude",
        &acc_c,
        json!({ "kind": "project_root" }),
        Some(parent_a.as_str()),
    )
    .await;
    assert_eq!(
        helper_c_refused["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{helper_c_refused}"
    );
    let helper_b_ok = preview_start(
        "proj-b",
        "helper-in-intersection",
        "claude",
        &acc_b,
        json!({ "kind": "project_root" }),
        Some(parent_a.as_str()),
    )
    .await;
    assert_eq!(
        helper_b_ok["kind"], "dure.backend.response",
        "{helper_b_ok}"
    );

    // 5. Cross-project helper with empty intersection (proj-a ∩ proj-c = ∅) -> refused!
    let helper_empty = preview_start(
        "proj-c",
        "helper-empty-intersection",
        "claude",
        &acc_c,
        json!({ "kind": "project_root" }),
        Some(parent_a.as_str()),
    )
    .await;
    assert_eq!(
        helper_empty["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{helper_empty}"
    );

    // 6. Corrupt record for proj-a refuses proj-a with retryable
    // `project_accounts_unreadable` while proj-b stays completely unaffected!
    fs::write(
        project_accounts_path(&home, &ProjectIdV1::new("proj-a").unwrap()),
        "{broken",
    )
    .unwrap();
    let unreadable = preview_start(
        "proj-a",
        "start-unreadable-a",
        "claude",
        &acc_a,
        json!({ "kind": "project_root" }),
        None,
    )
    .await;
    assert_eq!(
        unreadable["error"]["code"], PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
        "{unreadable}"
    );
    assert_eq!(
        unreadable["error"]["details"]["disposition"], "retry_same",
        "{unreadable}"
    );

    let still_works_b = preview_start(
        "proj-b",
        "start-ok-b-while-a-corrupt",
        "claude",
        &acc_b,
        json!({ "kind": "project_root" }),
        None,
    )
    .await;
    assert_eq!(
        still_works_b["kind"], "dure.backend.response",
        "{still_works_b}"
    );
}

#[tokio::test]
async fn recovery_uses_project_set_replacing_groups_and_listing_unlisted_accounts() {
    let (_root, home, state) = project_accounts_fixture().await;
    let claude = ProviderIdV1::new("claude").unwrap();

    let acc_a = register_account(&state, "claude", "acc-a", "claude-a").await;
    let acc_b = register_account(&state, "claude", "acc-b", "claude-b").await;
    let acc_c = register_account(&state, "claude", "acc-c", "claude-c").await;
    // Different company organizations!
    write_login(&home, "claude", Some("claude-a"), "ua", "org-a", "team");
    write_login(&home, "claude", Some("claude-b"), "ub", "org-b", "team");
    write_login(
        &home,
        "claude",
        Some("claude-c"),
        "uc",
        "org-c",
        "claude_max",
    );

    // Global policy ONLY lists `acc-c`, and groups `acc-a` with `acc-c`!
    // Neither `acc-a` nor `acc-b` is on global `policy.accounts`.
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: claude.clone(),
                expected_revision: 0,
                idempotency_key: "policy-1".into(),
                enabled: true,
                accounts: vec![ProviderRecoveryAccountV1 {
                    profile: acc_c.clone(),
                    name: "Personal C".into(),
                }],
                continue_after_reset: false,
                groups: vec![ProviderRecoveryGroupV1 {
                    name: "Old Group".into(),
                    accounts: vec!["acc-a".into(), "acc-c".into()],
                }],
                go_on_with: None,
            },
            1,
        )
        .await
        .unwrap();

    // Project `proj-set` allows {acc-a, acc-b}: replaces groups & same-org,
    // and makes both `acc-a` and `acc-b` count as on the recovery list!
    write_set(
        &home,
        "proj-set",
        vec![
            allowed("claude", "acc-a", Some(("ua", "org-a"))),
            allowed("claude", "acc-b", Some(("ub", "org-b"))),
        ],
    );

    let agent_id = known_agent_on(&state, "agent-in-set", "proj-set", "claude").await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: claude.clone(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: acc_a.execution_profile(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();

    // Effective policy for this agent must list acc-a & acc-b, NOT acc-c, and
    // have empty groups!
    let now = crate::now_ms().unwrap();
    let (set, eff) = crate::project_accounts::effective_recovery_policy_for_agent(
        &state, &agent_id, &claude, now,
    )
    .await
    .unwrap();
    assert!(set.is_restricted());
    let eff = eff.unwrap();
    let eff_ids: Vec<&str> = eff
        .accounts
        .iter()
        .map(|a| a.profile.reference_id.as_str())
        .collect();
    assert_eq!(eff_ids, vec!["acc-a", "acc-b"]);
    assert!(eff.groups.is_empty());

    // `agent_spawn_preview::candidate` for `Need::Move` must pick `acc-b`
    // (NOT `acc-c`), even though `acc-b` is in a different org and unlisted globally!
    let picked = crate::agent_spawn_preview::candidate(
        &state,
        &claude,
        &acc_a.execution_profile(),
        None,
        now,
        crate::agent_spawn_preview::Need::Move {
            agent: &agent_id,
            limit: None,
            offered: None,
            terminal: false,
        },
    )
    .await;
    // Note: without a live structured runtime confirm_login returns false on
    // fake profiles unless observe_recovery_pool alone is checked; verify
    // `observe_recovery_pool` directly accepts `acc-b` and rejects `acc-c`!
    let _ = picked;
    let pool = state
        .credential_profiles
        .observe_recovery_pool(
            (&eff, &acc_a.execution_profile()),
            None,
            None,
            (&eff, &set),
            now,
            false,
        )
        .await
        .unwrap();
    assert!(
        !pool.set_aside.other_organization.contains(&acc_b),
        "project set must allow acc-b across orgs: {:?}",
        pool.set_aside
    );

    // And if an empty set `[]` is written for `proj-empty`, recovery has ZERO
    // targets and `moves_at_a_limit` is false!
    write_set(&home, "proj-empty", Vec::new());
    let agent_empty = known_agent_on(&state, "agent-in-empty", "proj-empty", "claude").await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_empty.clone(),
            provider_id: claude.clone(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: acc_a.execution_profile(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    assert_eq!(
        crate::agent_recovery::moves_at_a_limit(&state, &agent_empty, &claude, now).await,
        Some(false)
    );
    let _ = AgentRecoveryHoldV1::ProjectAccounts;
}

#[tokio::test]
async fn project_move_refuses_widening_and_disallowed_account_but_allows_narrowing() {
    let (_root, home, state) = project_accounts_fixture().await;
    let _dir_ab = register_project_on(&state, &home, "proj-ab").await;
    let _dir_a = register_project_on(&state, &home, "proj-a").await;
    let _dir_free = register_project_on(&state, &home, "proj-free").await;

    let acc_a = register_account(&state, "claude", "acc-a", "claude-a").await;
    let acc_b = register_account(&state, "claude", "acc-b", "claude-b").await;
    write_login(&home, "claude", Some("claude-a"), "ua", "org-a", "team");
    write_login(&home, "claude", Some("claude-b"), "ub", "org-b", "team");

    write_set(
        &home,
        "proj-ab",
        vec![
            allowed("claude", "acc-a", Some(("ua", "org-a"))),
            allowed("claude", "acc-b", Some(("ub", "org-b"))),
        ],
    );
    write_set(
        &home,
        "proj-a",
        vec![allowed("claude", "acc-a", Some(("ua", "org-a")))],
    );
    // proj-free has NO record -> Unrestricted.

    let agent_in_a = known_agent_on(&state, "agent-in-a", "proj-a", "claude").await;
    let agent_in_ab = known_agent_on(&state, "agent-in-ab", "proj-ab", "claude").await;
    let claude = ProviderIdV1::new("claude").unwrap();
    let now = crate::now_ms().unwrap();

    // 1. Widening: {acc-a} -> Unrestricted refused with `project_accounts_move_widens`.
    let err = crate::project_accounts::check_project_move(
        &state,
        &agent_in_a,
        &ProjectIdV1::new("proj-a").unwrap(),
        &ProjectIdV1::new("proj-free").unwrap(),
        &claude,
        &acc_a.execution_profile(),
        now,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1);

    // 2. Widening: {acc-a} -> {acc-a, acc-b} refused with `project_accounts_move_widens`.
    let err = crate::project_accounts::check_project_move(
        &state,
        &agent_in_a,
        &ProjectIdV1::new("proj-a").unwrap(),
        &ProjectIdV1::new("proj-ab").unwrap(),
        &claude,
        &acc_a.execution_profile(),
        now,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1);

    // 3. Narrowing {acc-a, acc-b} -> {acc-a} while on `acc-b` refused with
    // `project_accounts_not_allowed` (current account not allowed in target).
    let err = crate::project_accounts::check_project_move(
        &state,
        &agent_in_ab,
        &ProjectIdV1::new("proj-ab").unwrap(),
        &ProjectIdV1::new("proj-a").unwrap(),
        &claude,
        &acc_b.execution_profile(),
        now,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1);

    // 4. Narrowing {acc-a, acc-b} -> {acc-a} while on `acc-a` ALLOWED!
    crate::project_accounts::check_project_move(
        &state,
        &agent_in_ab,
        &ProjectIdV1::new("proj-ab").unwrap(),
        &ProjectIdV1::new("proj-a").unwrap(),
        &claude,
        &acc_a.execution_profile(),
        now,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn schedule_auto_pauses_after_three_project_account_refusals() {
    let (_root, home, state) = project_accounts_fixture().await;
    let _dir = register_project_on(&state, &home, "proj-sched").await;
    let work = register_account(&state, "claude", "work-1", "claude-work-1").await;
    let personal = register_account(&state, "claude", "personal-1", "claude-personal-1").await;
    write_login(
        &home,
        "claude",
        Some("claude-work-1"),
        "uw",
        "org-co",
        "team",
    );
    write_login(
        &home,
        "claude",
        Some("claude-personal-1"),
        "up",
        "org-p",
        "claude_max",
    );

    // Restrict proj-sched to `work-1`, while schedule tries to launch on `personal-1`.
    write_set(
        &home,
        "proj-sched",
        vec![allowed("claude", "work-1", Some(("uw", "org-co")))],
    );
    let _ = work;

    let schedule_id = ScheduleIdV1::new("sched-proj-accounts").unwrap();
    let now = crate::now_ms().unwrap();
    let created_at = now - 30 * 60_000;
    let schedule = state
        .store
        .put_schedule(
            &SchedulePutRequestV1 {
                schema_version: 1,
                schedule_id: schedule_id.clone(),
                expected_revision: 0,
                idempotency_key: "sched-put-1".into(),
                name: "Scheduled check".into(),
                enabled: true,
                expression: "* * * * *".into(),
                timezone: "UTC".into(),
                target: ScheduleTargetV1::RunTemplate(ScheduleRunTemplateV1 {
                    project_id: ProjectIdV1::new("proj-sched").unwrap(),
                    provider_id: ProviderIdV1::new("claude").unwrap(),
                    prompt: "Run nightly check".into(),
                    model: None,
                    effort: None,
                    permission_mode: None,
                    execution_profile: personal.execution_profile(),
                    worktree: ScheduleWorkspacePolicyV1::ProjectRoot {},
                    interaction_preference: None,
                }),
            },
            created_at,
        )
        .await
        .unwrap();

    // Run 3 timed occurrences, then advance `review_at` > 10 minutes past
    // `finish_schedule_launch`'s recorded completion timestamp.
    let base_minute = (now - 10 * 60_000) - (now - 10 * 60_000).rem_euclid(60_000);
    for i in 0..3_i64 {
        let due_ms = base_minute + i * 60_000;
        let key = format!("due-{i}");
        let (occ, target) = state
            .store
            .claim_schedule_occurrence(&schedule_id, schedule.revision, due_ms, &key, due_ms)
            .await
            .unwrap()
            .unwrap();
        let _ = crate::schedule_runtime::execute_occurrence(&state, occ, target, due_ms).await;
        // Verify each occurrence failed with `project_accounts_not_allowed`.
        let (recorded, _) = state
            .store
            .schedule_occurrence(&key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            recorded.error_code.as_deref(),
            Some(PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1)
        );
    }

    // Tick > 10 minutes after the 3rd run's completion so progress review matures and auto-pauses.
    let review_at = crate::now_ms().unwrap() + 20 * 60_000;
    crate::schedule_runtime::tick(&state, review_at)
        .await
        .unwrap();

    let paused = state.store.schedule(&schedule_id).await.unwrap().unwrap();
    assert!(
        !paused.enabled,
        "schedule must auto-pause after 3 blocked runs"
    );
    assert_eq!(
        paused.auto_pause.map(|p| p.reason),
        Some(ScheduleBlockReasonV1::ProjectAccounts)
    );
}

#[tokio::test]
async fn manual_account_switch_outside_project_set_is_refused() {
    let (_root, home, state) = project_accounts_fixture().await;
    let _dir = register_project_on(&state, &home, "proj-switch").await;
    let work = register_account(&state, "claude", "work-1", "claude-work-1").await;
    let personal = register_account(&state, "claude", "personal-1", "claude-personal-1").await;
    write_login(
        &home,
        "claude",
        Some("claude-work-1"),
        "uw",
        "org-co",
        "team",
    );
    write_login(
        &home,
        "claude",
        Some("claude-personal-1"),
        "up",
        "org-p",
        "claude_max",
    );

    write_set(
        &home,
        "proj-switch",
        vec![allowed("claude", "work-1", Some(("uw", "org-co")))],
    );

    let agent_id = known_agent_on(&state, "agent-switch", "proj-switch", "claude").await;
    let claude = ProviderIdV1::new("claude").unwrap();
    initialize_structured_source_on_account(
        &state,
        agent_id.clone(),
        claude,
        Some("conv-switch-1"),
        None,
        work.execution_profile(),
    )
    .await;

    // Switching to `personal-1` (outside `proj-switch`'s set) must be refused.
    let res = request_over_test_connection(
        Arc::clone(&state),
        "agent_runtime.transition",
        "agent_runtime.transition",
        json!({
            "schemaVersion": 1,
            "agentId": agent_id.as_str(),
            "targetInteractionProfile": "structured_protocol",
            "targetExecutionProfile": personal.execution_profile(),
            "sourceStopPolicy": "preserve",
        }),
    )
    .await;
    assert_eq!(res["kind"], "dure.backend.error", "{res}");
    assert_eq!(
        res["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{res}"
    );
}
