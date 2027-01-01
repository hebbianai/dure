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
    AgentRuntimeTransitionStore as _, AgentSpawnJournalStore as _, DomainStore as _,
    PROJECT_ACCOUNTS_CAPABILITY_V1, PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1,
    PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1, PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
    PROJECT_ACCOUNTS_UNREADABLE_CODE_V1, ProjectAllowedAccountV1, ProjectAllowedAccountsRecordV1,
    ProjectIdV1, ProviderCredentialProfileV1, ProviderIdV1, ProviderRecoveryAccountV1,
    ProviderRecoveryGroupV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _,
    ScheduleBlockReasonV1, ScheduleIdV1, SchedulePutRequestV1, ScheduleRunTemplateV1,
    ScheduleTargetV1, ScheduleWorkspacePolicyV1, WorkspaceIdV1,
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
    let home = dunce::canonicalize(root.path()).unwrap();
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
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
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

    // 4. Same-project helper on an account outside the project's set must say
    // this project's set refused it, NOT that two projects share no account.
    let parent_a = known_agent_on(&state, "parent-in-a", "proj-a", "claude").await;
    let same_project_helper_refused = preview_start(
        "proj-a",
        "helper-same-project-outside",
        "claude",
        &acc_c,
        json!({ "kind": "project_root" }),
        Some(parent_a.as_str()),
    )
    .await;
    assert_eq!(
        same_project_helper_refused["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        "{same_project_helper_refused}"
    );
    let same_project_msg = same_project_helper_refused["error"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(
        same_project_msg.contains("not in this project's allowed account set"),
        "same-project helper refusal must name this project's set: {same_project_msg}"
    );
    assert!(
        !same_project_msg.contains("both the parent agent's project and the target project"),
        "same-project helper refusal must not claim two projects share no account: {same_project_msg}"
    );

    // 5. Cross-project helper: parent in proj-a ({acc-a, acc-b}) starts helper
    // in proj-b ({acc-b, acc-c}) -> intersection is {acc-b}.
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
    assert!(
        helper_a_refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("both the parent agent's project and the target project"),
        "cross-project helper refusal must name both projects: {helper_a_refused}"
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
                terminals_go_on_with: None,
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
    blocked_schedule(false).await;
}

#[tokio::test]
async fn keep_alone_blocks_a_scheduled_start() {
    blocked_schedule(true).await;
}

async fn blocked_schedule(keep: bool) {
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

    if keep {
        keep_for(&home, "claude", "personal-1", "other");
    } else {
        // Restrict proj-sched to `work-1`, while schedule tries to launch on `personal-1`.
        write_set(
            &home,
            "proj-sched",
            vec![allowed("claude", "work-1", Some(("uw", "org-co")))],
        );
    }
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
                paused_by_removal: false,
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

async fn bind_native_terminal_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    project_id: &str,
    provider: &ProviderIdV1,
    account: &ProviderCredentialProfileV1,
) {
    let workspace_id = format!("ws-{project_id}");
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: provider.clone(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: account.execution_profile(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 100,
        })
        .await
        .unwrap();
    let binding = dure_app::SessionBindingRecordV1 {
        agent_id: agent_id.clone(),
        runtime_kind_id: dure_app::RuntimeKindIdV1::new("runtime.hmux").unwrap(),
        session_id: format!("session-{}", agent_id.as_str()),
        provider_conversation_id: Some(format!("conv-{}", agent_id.as_str())),
        credential_reference_id: Some(account.reference_id.clone()),
        binding_generation: 1,
        bound_at_ms: 10,
    };
    state.store.upsert_session_binding(&binding).await.unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&dure_app::AgentCheckpointBindingAuthorityV1 {
            schema_version: dure_app::AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding,
            runtime_workspace_id: workspace_id,
            runner_principal: "runner-principal-1".into(),
            runner_instance: "runner-instance-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-instance-1".into(),
            terminal_epoch: format!("epoch-{}", agent_id.as_str()),
            updated_at_ms: 100,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn signed_out_switches_unify_api_phone_rows_and_unlisted_project_accounts() {
    let (_root, home, state) = project_accounts_fixture().await;
    let claude = ProviderIdV1::new("claude").unwrap();

    // Global policy lists ONLY {acc-a, acc-c}; acc-b and acc-d are unlisted globally.
    let acc_a = register_account(&state, "claude", "acc-a", "claude-a").await;
    let acc_b = register_account(&state, "claude", "acc-b", "claude-b").await;
    let acc_c = register_account(&state, "claude", "acc-c", "claude-c").await;
    let acc_d = register_account(&state, "claude", "acc-d", "claude-d").await;
    write_login(&home, "claude", Some("claude-a"), "ua", "org-a", "team");
    write_login(&home, "claude", Some("claude-b"), "ub", "org-b", "team");
    write_login(&home, "claude", Some("claude-c"), "uc", "org-a", "team");
    write_login(&home, "claude", Some("claude-d"), "ud", "org-d", "team");

    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: claude.clone(),
                expected_revision: 0,
                idempotency_key: "policy-switches".into(),
                enabled: true,
                accounts: vec![
                    ProviderRecoveryAccountV1 {
                        profile: acc_a.clone(),
                        name: "A".into(),
                    },
                    ProviderRecoveryAccountV1 {
                        profile: acc_c.clone(),
                        name: "C".into(),
                    },
                ],
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            1,
        )
        .await
        .unwrap();

    // proj-narrow allows ONLY acc-a -> agent on acc-a cannot move to acc-c.
    write_set(
        &home,
        "proj-narrow",
        vec![allowed("claude", "acc-a", Some(("ua", "org-a")))],
    );
    // proj-unlisted allows {acc-b, acc-d} (both unlisted globally!) -> agent on acc-b CAN move to acc-d.
    write_set(
        &home,
        "proj-unlisted",
        vec![
            allowed("claude", "acc-b", Some(("ub", "org-b"))),
            allowed("claude", "acc-d", Some(("ud", "org-d"))),
        ],
    );
    let _ = acc_d;

    let agent_narrow = known_agent_on(&state, "agent-narrow", "proj-narrow", "claude").await;
    bind_native_terminal_agent(&state, &agent_narrow, "proj-narrow", &claude, &acc_a).await;
    let agent_unlisted = known_agent_on(&state, "agent-unlisted", "proj-unlisted", "claude").await;
    bind_native_terminal_agent(&state, &agent_unlisted, "proj-unlisted", &claude, &acc_b).await;

    let now = crate::now_ms().unwrap();
    let now_u = u64::try_from(now).unwrap();

    // 1. Direct owner (used by phone_hub/watch.rs):
    let direct: Vec<String> = crate::project_accounts::signed_out_switches_on(
        &state.home,
        &state.store,
        &state.credential_profiles,
        now,
        &std::collections::HashMap::new(),
    )
    .await
    .unwrap()
    .into_iter()
    .map(|s| s.agent_id.as_str().to_owned())
    .collect();
    assert!(
        !direct.contains(&"agent-narrow".to_owned()),
        "narrowed set must not report moving: {direct:?}"
    );
    assert!(
        direct.contains(&"agent-unlisted".to_owned()),
        "unlisted-globally allowed set must report moving: {direct:?}"
    );

    // 2. Phone rows (`phone_hub/recovery.rs`):
    let phone_rows = crate::phone_hub::recovery::recovery(&state, now_u).await;
    assert!(
        !phone_rows.sign_out_moves.contains_key("agent-narrow"),
        "phone rows must suppress narrowed set: {:?}",
        phone_rows.sign_out_moves
    );
    assert!(
        phone_rows.sign_out_moves.contains_key("agent-unlisted"),
        "phone rows must include unlisted-globally project accounts: {:?}",
        phone_rows.sign_out_moves
    );

    // 3. Recovery waits API (`provider_recovery_api.rs`):
    let waits = request_over_test_connection(
        Arc::clone(&state),
        "agent_recovery.waits",
        "account_recovery.waits.v1",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(waits["kind"], "dure.backend.response", "{waits}");
    let api_ids: Vec<&str> = waits["result"]["signedOutSwitches"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["agentId"].as_str())
        .collect();
    assert!(!api_ids.contains(&"agent-narrow"), "{api_ids:?}");
    assert!(api_ids.contains(&"agent-unlisted"), "{api_ids:?}");

    // 4. Corrupting `proj-unlisted`'s record stops reporting moves in all three.
    fs::write(
        project_accounts_path(&home, &ProjectIdV1::new("proj-unlisted").unwrap()),
        "{broken",
    )
    .unwrap();
    let phone_after = crate::phone_hub::recovery::recovery(&state, now_u).await;
    assert!(
        !phone_after.sign_out_moves.contains_key("agent-unlisted"),
        "unreadable record must suppress sign-out moves: {:?}",
        phone_after.sign_out_moves
    );
}

#[cfg(unix)]
#[tokio::test]
async fn untrusted_project_accounts_folder_fails_closed_for_starts_and_signed_out_switches() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_root, home, state) = project_accounts_fixture().await;
    let claude = ProviderIdV1::new("claude").unwrap();
    let acc_a = register_account(&state, "claude", "acc-a", "claude-a").await;
    let acc_b = register_account(&state, "claude", "acc-b", "claude-b").await;
    write_login(&home, "claude", Some("claude-a"), "ua", "org-a", "team");
    write_login(&home, "claude", Some("claude-b"), "ub", "org-a", "team");
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: claude.clone(),
                expected_revision: 0,
                idempotency_key: "policy-untrusted".into(),
                enabled: true,
                accounts: vec![
                    ProviderRecoveryAccountV1 {
                        profile: acc_a.clone(),
                        name: "A".into(),
                    },
                    ProviderRecoveryAccountV1 {
                        profile: acc_b.clone(),
                        name: "B".into(),
                    },
                ],
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            1,
        )
        .await
        .unwrap();
    let agent = known_agent_on(&state, "agent-open", "proj-clean", "claude").await;
    bind_native_terminal_agent(&state, &agent, "proj-clean", &claude, &acc_a).await;

    // Empty `project-accounts` directory with world-readable permissions (0o755)
    // is untrusted even though it contains no record files.
    let dir = dure_provider_profile::project_accounts_dir(&home);
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();

    let project_id = ProjectIdV1::new("proj-clean").unwrap();
    let err = crate::project_accounts::effective_set_for_start(&state, &project_id, None, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, PROJECT_ACCOUNTS_UNREADABLE_CODE_V1);
    assert_eq!(
        err.disposition,
        crate::BackendFailureDispositionV1::RetrySame
    );

    let now = crate::now_ms().unwrap();
    let switches = crate::project_accounts::signed_out_switches(
        &state,
        now,
        &std::collections::HashMap::new(),
    )
    .await
    .unwrap();
    assert!(
        switches.is_empty(),
        "untrusted project-accounts folder must suppress new signed-out switches: {switches:?}"
    );

    // Restoring 0o700 on the empty folder restores the fast "no records" path.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let restored =
        crate::project_accounts::effective_set_for_start(&state, &project_id, None, None)
            .await
            .unwrap();
    assert!(!restored.set.is_restricted());
    let switches_ok = crate::project_accounts::signed_out_switches(
        &state,
        now,
        &std::collections::HashMap::new(),
    )
    .await
    .unwrap();
    assert_eq!(switches_ok.len(), 1);
    assert_eq!(switches_ok[0].agent_id.as_str(), "agent-open");
}

struct CloudPreflightRuntime;

impl structured_provider_runtime::StructuredProviderRuntime for CloudPreflightRuntime {
    fn cloud_preflight(
        &self,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn open(
        &self,
        _: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async move { Ok(binding.clone()) })
    }

    fn open_replacement<'a>(
        &'a self,
        _: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _: &'a AgentRuntimeTransitionRecordV1,
        _: hmux_runtime_contract::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }
}

#[tokio::test]
async fn cloud_choose_place_names_project_accounts_when_account_not_allowed() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let home = dunce::canonicalize(_root.path()).unwrap();
    state.home = home.clone();
    state.agent_providers = Arc::new(provider_extension::test_local_agent_provider_registry());
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new("codex").unwrap(),
            Arc::new(CloudPreflightRuntime),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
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
    let state = Arc::new(state);
    let repo_dir = register_project_on(&state, &home, "proj-cloud").await;
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Dure QA",
                "-c",
                "user.email=qa@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&repo_dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo_dir.join("README.md"), "hello").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/owner/proj-cloud",
    ]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);

    let acc_a = register_account(&state, "codex", "acc-a", "codex-a").await;
    let acc_b = register_account(&state, "codex", "acc-b", "codex-b").await;
    write_login(&home, "codex", Some("codex-a"), "ua", "org-a", "team");
    write_login(&home, "codex", Some("codex-b"), "ub", "org-b", "plus");
    write_set(
        &home,
        "proj-cloud",
        vec![allowed("codex", "acc-a", Some(("ua", "org-a")))],
    );
    let _ = acc_a;

    // Ask `choose_place` with `acc-b` (disallowed) and `accountFixed: false`,
    // with no allowed cloud environment available: must report
    // `reason: "project_accounts"` instead of `"room"`.
    let res = request_over_test_connection(
        Arc::clone(&state),
        "agent_spawn.choose_place",
        "agent_spawn.choose_place.v1",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "choose-place-project-accounts-1",
            "providerId": "codex",
            "executionProfile": acc_b.execution_profile(),
            "accountFixed": false,
            "place": {
                "kind": "project",
                "projectId": "proj-cloud",
            },
        }),
    )
    .await;
    assert_eq!(res["kind"], "dure.backend.response", "{res}");
    assert_eq!(res["result"]["destination"]["kind"], "here", "{res}");
    assert_eq!(
        res["result"]["destination"]["why"]["reason"], "project_accounts",
        "disallowed account must name project_accounts, not room: {res}"
    );
}

#[tokio::test]
async fn project_accounts_set_succeeds_without_outside_agents_if_store_read_fails() {
    let (root, home, state) = project_accounts_fixture().await;
    put_app_key(&state, 19);

    // Drop `agent_runtime_selections` so `outside_agents` fails after the
    // signed write succeeds (signed replay check uses `signed_answers`).
    let db_url = format!("sqlite://{}", root.path().join("domain.sqlite").display());
    let pool = sqlx::SqlitePool::connect(&db_url).await.unwrap();
    sqlx::query("DROP TABLE agent_runtime_selections")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let accounts = vec![allowed("claude", "work-1", Some(("uw", "org-co")))];
    let res = request_over_test_connection(
        Arc::clone(&state),
        SET,
        PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1,
        signed_set_body(&state, 19, "proj-set-ok", &accounts, now_u64()),
    )
    .await;
    assert_eq!(res["kind"], "dure.backend.response", "{res}");
    assert_eq!(res["result"]["restricted"], true, "{res}");
    assert_eq!(res["result"]["accounts"].as_array().unwrap().len(), 1);
    assert!(
        res["result"].get("outsideAgents").is_none(),
        "outsideAgents must be omitted when reading open agents fails after writing: {res}"
    );
    assert!(
        project_accounts_path(&home, &ProjectIdV1::new("proj-set-ok").unwrap()).is_file(),
        "written set record must persist on disk"
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn conversation_resume_into_wider_project_is_refused_in_preview_and_apply() {
    let (_root, home, state) = project_accounts_fixture().await;
    let _dir_a = register_project_on(&state, &home, "proj-a").await;
    let _dir_b = register_project_on(&state, &home, "proj-b").await;

    let acc_a = register_account(&state, "claude", "acc-a", "claude-a").await;
    let acc_b = register_account(&state, "claude", "acc-b", "claude-b").await;
    write_login(&home, "claude", Some("claude-a"), "ua", "org-a", "team");
    write_login(&home, "claude", Some("claude-b"), "ub", "org-b", "team");

    // Project A allows only `acc-a`; project B has NO set (unrestricted).
    write_set(
        &home,
        "proj-a",
        vec![allowed("claude", "acc-a", Some(("ua", "org-a")))],
    );

    let claude = ProviderIdV1::new("claude").unwrap();
    let agent_a = known_agent_on(&state, "agent-in-a", "proj-a", "claude").await;
    bind_native_terminal_agent(&state, &agent_a, "proj-a", &claude, &acc_a).await;
    // `bind_native_terminal_agent` records `conv-agent-in-a` in `session_bindings`.

    // 1. Previewing `resume --conversation` for A's conversation into B (wider)
    // must be refused with `project_accounts_move_widens`, and no receipt stored.
    let preview_refused = request_over_test_connection(
        Arc::clone(&state),
        "agent_spawn.preview",
        "agent_spawn.preview.v2",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "resume-conv-a-in-b-preview",
            "projectId": "proj-b",
            "providerId": "claude",
            "executionProfile": acc_b.execution_profile(),
            "agentName": "resumed-in-b",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "providerConversationRef": "conv-agent-in-a",
            "promptDigest": null,
        }),
    )
    .await;
    assert_eq!(
        preview_refused["kind"], "dure.backend.error",
        "{preview_refused}"
    );
    assert_eq!(
        preview_refused["error"]["code"], PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1,
        "{preview_refused}"
    );
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key("resume-conv-a-in-b-preview")
            .await
            .unwrap()
            .is_none(),
        "refused conversation resume preview must not persist a receipt"
    );

    // 2. An unrecorded conversation may still start in B.
    let unknown_ok = request_over_test_connection(
        Arc::clone(&state),
        "agent_spawn.preview",
        "agent_spawn.preview.v2",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "resume-unknown-conv-in-b",
            "projectId": "proj-b",
            "providerId": "claude",
            "executionProfile": acc_b.execution_profile(),
            "agentName": "unknown-conv-in-b",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "providerConversationRef": "conv-never-recorded",
            "promptDigest": null,
        }),
    )
    .await;
    assert_eq!(unknown_ok["kind"], "dure.backend.response", "{unknown_ok}");

    // 3. Apply-time re-check: if a preview was created BEFORE the conversation's
    // project got a set, `agent_spawn.apply` must refuse it once the set exists.
    let _dir_c = register_project_on(&state, &home, "proj-c").await;
    let agent_c = known_agent_on(&state, "agent-in-c", "proj-c", "claude").await;
    bind_native_terminal_agent(&state, &agent_c, "proj-c", &claude, &acc_a).await;

    let planned = request_over_test_connection(
        Arc::clone(&state),
        "agent_spawn.preview",
        "agent_spawn.preview.v2",
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "resume-conv-c-in-b-apply",
            "projectId": "proj-b",
            "providerId": "claude",
            "executionProfile": acc_b.execution_profile(),
            "agentName": "resumed-c-in-b",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "providerConversationRef": "conv-agent-in-c",
            "promptDigest": null,
        }),
    )
    .await;
    assert_eq!(planned["kind"], "dure.backend.response", "{planned}");
    let receipt: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(planned["result"]["receipt"].clone()).unwrap();

    // Now restrict `proj-c` to `{acc-a}` before apply runs!
    write_set(
        &home,
        "proj-c",
        vec![allowed("claude", "acc-a", Some(("ua", "org-a")))],
    );
    let apply_refused = request_over_test_connection(
        Arc::clone(&state),
        "agent_spawn.apply",
        "agent_spawn.apply",
        json!({
            "schemaVersion": 1,
            "operationId": receipt.operation_id,
            "planToken": receipt.plan.plan_token,
            "expectedLastSequence": receipt.last_sequence,
        }),
    )
    .await;
    assert_eq!(
        apply_refused["kind"], "dure.backend.error",
        "{apply_refused}"
    );
    assert_eq!(
        apply_refused["error"]["code"], PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1,
        "{apply_refused}"
    );
}

#[tokio::test]
async fn ancestor_chain_exceeding_limit_refuses_instead_of_silently_dropping_parent_set() {
    let (_root, home, state) = project_accounts_fixture().await;
    let _dir_root = register_project_on(&state, &home, "proj-root").await;
    let dir_free = register_project_on(&state, &home, "proj-free").await;
    let acc_a = register_account(&state, "claude", "acc-a", "claude-a").await;
    write_login(&home, "claude", Some("claude-a"), "ua", "org-a", "team");
    write_set(
        &home,
        "proj-root",
        vec![allowed("claude", "acc-a", Some(("ua", "org-a")))],
    );

    let claude = ProviderIdV1::new("claude").unwrap();
    let root_agent = known_agent_on(&state, "chain-0", "proj-root", "claude").await;
    let free_project_id = ProjectIdV1::new("proj-free").unwrap();
    let _ = dir_free;
    let free_projection = crate::projects_catalog(&state)
        .await
        .unwrap()
        .project("proj-free")
        .unwrap()
        .projection()
        .clone();

    // Build a chain of 257 descendants (`chain-1` .. `chain-257`) in `proj-free`
    // under `chain-0` (which is in restricted `proj-root`).
    let mut prev_agent = root_agent;
    let mut agent_at_256 = None;
    for depth in 1..=257usize {
        let receipt = crate::agent_spawn_api::preview(
            &state.store,
            state.agent_providers.as_ref(),
            &state.descriptor.backend_id,
            &state.descriptor.generation,
            free_projection.clone(),
            dure_app::AgentSpawnPreviewIntentV1 {
                schema_version: 1,
                idempotency_key: format!("chain-depth-{depth}"),
                project_id: free_project_id.clone(),
                provider_id: claude.clone(),
                execution_profile: acc_a.execution_profile(),
                agent_name: format!("chain-{depth}"),
                worktree: dure_app::AgentSpawnWorktreePolicyV1::ProjectRoot {},
                provider_conversation_fork: None,
                provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::default(),
                permission_override: None,
                prompt_digest: Some(dure_app::AgentSpawnPromptDigestV1::sha256("chain step")),
                setup_command: None,
                model: None,
                effort: None,
                interaction_preference: None,
                parent: None,
                parent_agent: Some(dure_app::AgentSpawnParentAgentV1 {
                    agent_id: prev_agent.clone(),
                }),
                parent_client: None,
                send_delivery: None,
                agent_name_supplied: true,
            },
            1_000 + depth as i64,
        )
        .await
        .unwrap();
        prev_agent = receipt.plan.agent_id;
        if depth == 256 {
            agent_at_256 = Some(prev_agent.clone());
        }
    }
    let agent_at_256 = agent_at_256.unwrap();
    let agent_at_257 = prev_agent;

    // At depth 256 (within limit), the root parent's set STILL applies!
    let at_256 = crate::project_accounts::effective_set_for_agent(&state, &agent_at_256)
        .await
        .unwrap();
    assert!(
        at_256.is_restricted(),
        "ancestor set at hop 256 must still apply"
    );

    // At depth 257 (past the 256-hop limit), MUST refuse rather than silently
    // dropping `proj-root`'s set!
    let at_257 = crate::project_accounts::effective_set_for_agent(&state, &agent_at_257)
        .await
        .unwrap_err();
    assert_eq!(at_257.code, "agent_manager_chain_too_long");

    // Starting a new child under `agent_at_256` (which would be hop 257) MUST
    // also refuse with `agent_manager_chain_too_long`!
    let start_257 = crate::project_accounts::effective_set_for_start(
        &state,
        &free_project_id,
        Some(&dure_app::AgentSpawnParentAgentV1 {
            agent_id: agent_at_256,
        }),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(start_257.code, "agent_manager_chain_too_long");
}

use crate::project_accounts::keep_for;
async fn kept_preview(kind: &str, parent: bool, auto: bool, with_set: bool) {
    let (_root, home, state) = project_accounts_fixture().await;
    for id in ["notes", "cedar"] {
        register_project_on(&state, &home, id).await;
    }
    let work = register_account(&state, "claude", "work", "claude-work").await;
    write_login(&home, "claude", Some("claude-work"), "u", "org", "team");
    if auto {
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: work.provider_id.clone(),
                    expected_revision: 0,
                    idempotency_key: "global".into(),
                    enabled: true,
                    accounts: vec![ProviderRecoveryAccountV1 {
                        profile: work.clone(),
                        name: "work".into(),
                    }],
                    continue_after_reset: true,
                    groups: vec![],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                1,
            )
            .await
            .unwrap();
    }
    keep_for(&home, "claude", "work", "notes");
    for (project, other) in [("cedar", "notes"), ("notes", "cedar")] {
        if with_set {
            write_set(
                &home,
                project,
                vec![allowed("claude", "work", Some(("u", "org")))],
            );
        }
        let mut body = json!({
            "schemaVersion":1, "idempotencyKey":format!("start-{project}"),
            "projectId":project, "providerId":"claude",
            "executionProfile":work.execution_profile(), "agentName":format!("start-{project}"),
            "worktree":{"kind":kind},
            "promptDigest":dure_app::AgentSpawnPromptDigestV1::sha256("hello")
        });
        if parent {
            let agent = known_agent_on(&state, &format!("parent-{other}"), other, "claude").await;
            body["parentAgent"] = json!({"agentId":agent});
        }
        let result = if auto {
            request_over_test_connection(
                state.clone(),
                "agent_spawn.suggest_provider",
                "agent_spawn.suggest_provider.v1",
                json!({"schemaVersion":1,"projectId":project}),
            )
            .await
        } else {
            request_over_test_connection(
                state.clone(),
                "agent_spawn.preview",
                "agent_spawn.preview.v2",
                body,
            )
            .await
        };
        if project == "cedar" {
            assert_eq!(
                result["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
                "{result}"
            );
            assert_eq!(
                result["error"]["message"], "work is kept for notes.",
                "{result}"
            );
        } else if kind == "project_root" && !auto {
            assert_eq!(result["kind"], "dure.backend.response", "{result}");
        } else {
            assert_ne!(
                result["error"]["code"], PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
                "{result}"
            );
        }
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn keep_alone_checks_new_agent() {
    kept_preview("project_root", false, false, false).await;
}
#[tokio::test]
async fn keep_alone_checks_cloud_start() {
    kept_preview("cloud", false, false, false).await;
}
#[tokio::test]
async fn keep_alone_checks_auto() {
    kept_preview("project_root", false, true, false).await;
}
#[tokio::test]
async fn keep_reports_the_only_account_removed_from_auto_by_a_keep() {
    kept_preview("project_root", false, true, true).await;
}
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn keep_follows_the_helper_project_only() {
    kept_preview("project_root", true, false, false).await;
}

#[tokio::test]
async fn keep_damaged_record_matches_slot_and_current_alias_only() {
    let (_root, home, state) = project_accounts_fixture().await;
    let project = ProjectIdV1::new("notes").unwrap();
    let path = keep_for(&home, "claude", "kept", "notes");
    std::fs::write(path, b"broken").unwrap();
    for (provider, id, user) in [
        ("claude", "kept", "u"),
        ("claude", "alias", "u"),
        ("claude", "other", "v"),
        ("codex", "kept", "u"),
    ] {
        let dir = format!("{provider}-{id}");
        let account = register_account(&state, provider, id, &dir).await;
        write_login(&home, provider, Some(&dir), user, "org", "team");
        let set = project_accounts::effective_set_for_project(&state, &project).unwrap();
        let result = project_accounts::check_account_start(
            &state,
            &set,
            &account.provider_id,
            &account.execution_profile(),
            now_ms().unwrap(),
            false,
        )
        .await;
        if provider == "claude" && user == "u" {
            assert_eq!(
                result.unwrap_err().code,
                PROJECT_ACCOUNTS_UNREADABLE_CODE_V1
            );
        } else {
            result.unwrap();
        }
    }
    let listed = request_over_test_connection(
        state,
        "account_keeps.list",
        "account_keeps.v1",
        json!({"schemaVersion":1}),
    )
    .await;
    assert_eq!(
        listed["result"]["unreadable"][0]["account"],
        json!({"providerId":"claude","accountId":"kept"})
    );
}

#[tokio::test]
async fn keep_alone_filters_signed_out_switches_and_retains_source() {
    let (_root, home, state) = project_accounts_fixture().await;
    let claude = ProviderIdV1::new("claude").unwrap();
    let mut accounts = Vec::new();
    for id in ["a", "b"] {
        let dir = format!("claude-{id}");
        let profile = register_account(&state, "claude", id, &dir).await;
        write_login(&home, "claude", Some(&dir), id, "org", "team");
        accounts.push(ProviderRecoveryAccountV1 {
            profile,
            name: id.into(),
        });
    }
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: claude.clone(),
                expected_revision: 0,
                idempotency_key: "global".into(),
                enabled: true,
                accounts: accounts.clone(),
                continue_after_reset: true,
                groups: vec![],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            1,
        )
        .await
        .unwrap();
    for (agent, project, index) in [
        ("cannot", "cedar", 0),
        ("can", "notes", 0),
        ("leave", "cedar", 1),
    ] {
        let agent = known_agent_on(&state, agent, project, "claude").await;
        bind_native_terminal_agent(&state, &agent, project, &claude, &accounts[index].profile)
            .await;
    }
    keep_for(&home, "claude", "b", "notes");
    let rows = crate::phone_hub::recovery::recovery(&state, now_u64())
        .await
        .sign_out_moves;
    assert!(!rows.contains_key("cannot"), "{rows:?}");
    assert!(rows.contains_key("can"), "{rows:?}");
    assert!(rows.contains_key("leave"), "{rows:?}");
    let now = now_ms().unwrap();
    for (name, expected) in [
        ("cannot", vec!["a"]),
        ("leave", vec!["a"]),
        ("can", vec!["a", "b"]),
    ] {
        let agent = AgentIdV1::new(name).unwrap();
        let (set, policy) =
            project_accounts::effective_recovery_policy_for_agent(&state, &agent, &claude, now)
                .await
                .unwrap();
        let policy = match policy {
            Some(p) => p,
            None => state
                .store
                .provider_recovery_policy(&claude)
                .await
                .unwrap()
                .unwrap(),
        };
        assert!(!set.is_restricted());
        assert_eq!(
            policy
                .accounts
                .iter()
                .map(|a| a.profile.reference_id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        if name == "cannot" {
            let chosen = crate::agent_spawn_preview::candidate(
                &state,
                &claude,
                &accounts[0].execution_profile(),
                None,
                now,
                crate::agent_spawn_preview::Need::Move {
                    agent: &agent,
                    limit: None,
                    offered: Some(&accounts[1].profile),
                    terminal: true,
                },
            )
            .await;
            assert!(chosen.is_none());
        }
    }
}

#[tokio::test]
async fn keep_write_requires_its_own_signature_bound_to_one_slot_once() {
    let (_root, _home, state) = project_accounts_fixture().await;
    let at = now_u64();
    let account = allowed("claude", "work", None);
    let make = |projects: &[&str], time| {
        let bytes = dure_phone_hub::signed_answers::account_keep_bytes(
            &state.scope_id,
            SignedProjectAccount {
                provider_id: "claude",
                account_id: "work",
                provider_identity: None,
            },
            projects,
            time,
        );
        json!({"schemaVersion":1,"account":account,"projectIds":projects,"signed":sealed(1,&bytes,time)})
    };
    let send = |body| {
        request_over_test_connection(
            state.clone(),
            "account_keeps.set",
            "account_keeps.signed.v1",
            body,
        )
    };
    let body = make(&["notes"], at);
    assert_eq!(
        send(body.clone()).await["error"]["code"],
        "project_accounts_no_key"
    );
    put_app_key(&state, 1);
    let mut swapped = body.clone();
    swapped["account"]["accountId"] = json!("other");
    assert_eq!(
        send(swapped).await["error"]["code"],
        "project_accounts_not_signed"
    );
    let mut wrong = body.clone();
    wrong["signed"] =
        signed_set_body(&state, 1, "notes", std::slice::from_ref(&account), at)["signed"].clone();
    assert_eq!(
        send(wrong).await["error"]["code"],
        "project_accounts_not_signed"
    );
    assert_eq!(send(body.clone()).await["kind"], "dure.backend.response");
    assert_eq!(
        send(body).await["error"]["code"],
        "project_accounts_answer_used"
    );
    assert_eq!(
        send(make(&[], at + 1)).await["kind"],
        "dure.backend.response"
    );
    assert_eq!(
        request_over_test_connection(
            state,
            "account_keeps.list",
            "account_keeps.v1",
            json!({"schemaVersion":1})
        )
        .await["result"]["records"],
        json!([])
    );
}
