//! Occupied-folder account selection and refusal tests (#5218).
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dure_app::{
    AgentExecutionProfileV1, AgentSpawnJournalStore as _, DomainStore as _,
    ProjectAllowedAccountV1, ProjectAllowedAccountsRecordV1, ProjectIdV1, ProviderIdV1,
    ProviderRecoveryAccountV1, ProviderRecoveryGroupV1, ProviderRecoveryPolicyPutV1,
    ProviderRecoveryPolicyV1, ProviderRecoveryStore as _, ProviderRecoveryUsageV1, WorkspaceIdV1,
};
use dure_provider_profile::write_project_accounts;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::service_fixture::write_provider_login;
use crate::workflow_tests::agent_recovery_tests::{
    logins_signed_in, recovery_group_identity::write_codex_account, recovery_pool_fixture,
};
use crate::workflow_tests::child_result_delivery_tests::register_child_project;
use crate::workflow_tests::orchestration_backend_request;
use crate::{
    BackendFailureDispositionV1, BackendRequest, BackendRequestAuthority, ServiceState, dispatch,
    now_ms,
};

struct OccupiedFolderHarness {
    _root: TempDir,
    _repository: TempDir,
    state: Arc<ServiceState>,
    home_dir: PathBuf,
    provider: ProviderIdV1,
    initial_policy: ProviderRecoveryPolicyV1,
    now_secs: i64,
}

impl OccupiedFolderHarness {
    async fn new(
        accounts: &[&str],
        prepare_host: impl FnOnce(&mut ServiceState, &Path) -> bool,
    ) -> Self {
        let now_secs = now_ms().unwrap() / 1000;
        let (_root, state, _, _) = recovery_pool_fixture(accounts, &[], prepare_host).await;
        let _repository = register_child_project(&state).await;
        let home_dir = state
            .descriptor
            .database_path
            .parent()
            .unwrap()
            .to_path_buf();
        let provider = ProviderIdV1::new("codex").unwrap();
        let initial_policy = state
            .store
            .provider_recovery_policy(&provider)
            .await
            .unwrap()
            .unwrap();
        Self {
            _root,
            _repository,
            state,
            home_dir,
            provider,
            initial_policy,
            now_secs,
        }
    }

    fn account(&self, id: &str) -> ProviderRecoveryAccountV1 {
        self.initial_policy
            .accounts
            .iter()
            .find(|account| account.profile.reference_id == id)
            .unwrap()
            .clone()
    }

    fn login(&self, id: &str) -> AgentExecutionProfileV1 {
        self.account(id).execution_profile()
    }

    async fn set_policy(
        &self,
        key: &str,
        revision: u64,
        ids: &[&str],
        groups: Vec<ProviderRecoveryGroupV1>,
    ) -> ProviderRecoveryPolicyV1 {
        self.state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: self.provider.clone(),
                    expected_revision: revision,
                    idempotency_key: key.into(),
                    enabled: true,
                    accounts: self
                        .initial_policy
                        .accounts
                        .iter()
                        .filter(|account| ids.contains(&account.profile.reference_id.as_str()))
                        .cloned()
                        .collect(),
                    continue_after_reset: false,
                    groups,
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                now_ms().unwrap(),
            )
            .await
            .unwrap()
    }

    fn write_usage(&self, snapshots: Value) {
        fs::write(
            self.home_dir.join("codex-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": snapshots}).to_string(),
        )
        .unwrap();
    }

    fn weekly_reading(&self, id: &str, five_hour: f64, weekly: f64, hours: i64) -> Value {
        json!({
            "credentialId": id, "capturedAt": self.now_secs - 60, "attemptedAt": self.now_secs - 60, "error": null,
            "rateLimits": [{
                "limitId": "codex", "usedPercent": five_hour, "resetsAt": self.now_secs + 600,
                "usedPercentWeekly": weekly, "weeklyResetsAt": self.now_secs + hours * 3600
            }]
        })
    }

    fn five_hour_only(&self, id: &str, five_hour: f64) -> Value {
        json!({
            "credentialId": id, "capturedAt": self.now_secs - 60, "attemptedAt": self.now_secs - 60, "error": null,
            "rateLimits": [{
                "limitId": "codex", "usedPercent": five_hour, "resetsAt": self.now_secs + 600
            }]
        })
    }

    fn start_wire(&self, key: &str, id: &str, choice: &str) -> BackendRequest {
        let version = if choice == "automatic" { "v3" } else { "v1" };
        let mut wire = orchestration_backend_request(&self.state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            format!("agent_spawn.account_choice.{version}"),
        ];
        wire.body = json!({
            "schemaVersion": 1, "idempotencyKey": key, "note": "Describe the changes",
            "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
            "worktree": {"kind": "project_root"}, "prepareOnly": true,
            "executionProfile": self.login(id), "accountChoice": choice
        });
        wire
    }
}

/// An automatic start whose selected account folder holds conflicting own
/// entries skips that folder for an eligible signed-in account instead of
/// failing before selection (#5218). Fixed, exhausted-pool, and plan-on-B
/// apply refusals fail without recording a workspace, naming the refused
/// account in `details.accountId` and any eligible alternative in
/// `details.alternative`.
#[tokio::test]
async fn a_new_agent_with_automatic_account_choice_skips_an_occupied_account_folder() {
    let h = OccupiedFolderHarness::new(&["work", "home", "same", "corp"], |state, home| {
        logins_signed_in(state, home);
        // `same` is a separate clean folder signed in to the same Codex
        // provider account as `work`; `corp` belongs to a company org.
        write_provider_login(home, "codex", Some("codex-same"), "personal-work", "plus");
        write_provider_login(home, "codex", Some("codex-corp"), "company-corp", "team");
        false
    })
    .await;

    // Populate `work`'s own `plugins` and `sessions` directories, matching the
    // conflict reported when a Codex account folder holds its own shared dirs.
    let work_dir = h.home_dir.join("accounts/codex-work");
    fs::create_dir_all(work_dir.join("plugins/store")).unwrap();
    fs::create_dir_all(work_dir.join("sessions/own")).unwrap();

    // 1. Automatic selection skips occupied `work` even when `work` has no
    // recent usage reading (the normal case when Codex's usage check fails on
    // a blocked folder), and starts on clean signed-in `home`.
    let listed = h
        .set_policy(
            "work-and-home",
            h.initial_policy.revision,
            &["work", "home"],
            vec![],
        )
        .await;
    h.write_usage(json!([h.weekly_reading("home", 30.0, 20.0, 22)]));
    let skipped = dispatch(
        &h.state,
        &h.start_wire("auto-unread-work", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        skipped["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("home"))
    );
    assert_eq!(
        skipped["accountNotice"],
        json!({"reason": "first", "leftPercent": 80, "resetsAtMs": (h.now_secs + 22 * 3600) * 1000})
    );

    // 2. Even if `work` has a cached reading whose week ends sooner than
    // `home`'s, automatic selection must not stay on occupied `work`.
    h.write_usage(json!([
        h.weekly_reading("work", 10.0, 5.0, 2),
        h.weekly_reading("home", 30.0, 20.0, 22)
    ]));
    let skipped_sooner = dispatch(
        &h.state,
        &h.start_wire("auto-sooner-work", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        skipped_sooner["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("home"))
    );

    // 3. Fixed selection keeps `work`, refuses with the occupied-folder check
    // and names both `details.accountId` (`work`) and `details.alternative`
    // (`home`) without recording a Run.
    let fixed_err = dispatch(&h.state, &h.start_wire("fixed-blocked", "work", "fixed"))
        .await
        .unwrap_err();
    assert_eq!(fixed_err.code, "credential_overlay_wrong_type");
    assert_eq!(fixed_err.disposition, BackendFailureDispositionV1::Terminal);
    assert!(
        fixed_err.message.contains("plugins and sessions"),
        "{}",
        fixed_err.message
    );
    assert_eq!(
        fixed_err.details,
        Some(json!({"accountId": "work", "alternative": "home"}))
    );
    assert!(
        h.state
            .store
            .agent_spawn_receipt_by_idempotency_key("fixed-blocked")
            .await
            .unwrap()
            .is_none()
    );

    // Legacy `agent_spawn.preview` also preserves `details.accountId` and
    // `details.alternative`.
    let mut legacy_wire = orchestration_backend_request(&h.state, "preview", "", Value::Null);
    legacy_wire.operation = "agent_spawn.preview".into();
    legacy_wire.expected.required_capabilities = vec!["agent_spawn.preview.v2".into()];
    legacy_wire.body = json!({
        "schemaVersion": 1, "idempotencyKey": "legacy-blocked", "projectId": "child-result-project",
        "providerId": "codex", "agentName": "demo", "worktree": {"kind": "project_root"},
        "executionProfile": h.login("work")
    });
    let legacy_err = dispatch(&h.state, &legacy_wire).await.unwrap_err();
    assert_eq!(legacy_err.code, "credential_overlay_wrong_type");
    assert_eq!(
        legacy_err.details,
        Some(json!({"accountId": "work", "alternative": "home"}))
    );

    // 4. Another clean folder signed in to the SAME provider account (`same`)
    // is eligible when `work` is only folder-blocked (not at a usage limit),
    // but NOT when `work` is at its usage limit.
    let listed = h
        .set_policy("work-and-same", listed.revision, &["work", "same"], vec![])
        .await;
    h.write_usage(json!([h.weekly_reading("same", 20.0, 10.0, 12)]));
    let same_account = dispatch(
        &h.state,
        &h.start_wire("auto-same-account", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        same_account["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("same"))
    );
    h.write_usage(json!([
        h.weekly_reading("work", 100.0, 20.0, 12),
        h.weekly_reading("same", 20.0, 10.0, 12)
    ]));
    let same_at_limit = dispatch(
        &h.state,
        &h.start_wire("auto-same-at-limit", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(same_at_limit.code, "credential_overlay_wrong_type");
    assert_eq!(same_at_limit.details, Some(json!({"accountId": "work"})));

    // 5. Organization boundary is preserved: automatic selection never crosses
    // from personal `work` to company `corp`, and refusal names no alternative.
    let listed = h
        .set_policy("work-and-corp", listed.revision, &["work", "corp"], vec![])
        .await;
    h.write_usage(json!([h.weekly_reading("corp", 10.0, 10.0, 10)]));
    let cross_org = dispatch(
        &h.state,
        &h.start_wire("auto-cross-org", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(cross_org.code, "credential_overlay_wrong_type");
    assert_eq!(cross_org.details, Some(json!({"accountId": "work"})));
    assert!(
        h.state
            .store
            .agent_spawn_receipt_by_idempotency_key("auto-cross-org")
            .await
            .unwrap()
            .is_none()
    );

    // 6. When no other eligible account is on the recovery list, automatic
    // selection refuses cleanly with no alternative and no recorded Run.
    h.set_policy("work-only", listed.revision, &["work"], vec![])
        .await;
    let alone = dispatch(&h.state, &h.start_wire("auto-alone", "work", "automatic"))
        .await
        .unwrap_err();
    assert_eq!(alone.code, "credential_overlay_wrong_type");
    assert_eq!(alone.details, Some(json!({"accountId": "work"})));
    assert!(
        h.state
            .store
            .agent_spawn_receipt_by_idempotency_key("auto-alone")
            .await
            .unwrap()
            .is_none()
    );

    // 7. When a previously planned key chose `home` (B) while the caller's
    // request named `work` (A), and `home`'s folder later becomes occupied
    // before launch, preview replay keeps the plan on `home` and starting or
    // applying the key refuses with `details.accountId == "home"` (the plan's
    // account, never `"work"`) without creating a workspace.
    h.state
        .phone_hub
        .host(Arc::downgrade(&h.state))
        .await
        .unwrap();
    fs::create_dir_all(h.home_dir.join("accounts/codex-home/sessions/own")).unwrap();
    let replayed_preview = dispatch(
        &h.state,
        &h.start_wire("auto-unread-work", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        replayed_preview["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("home"))
    );
    assert_eq!(
        replayed_preview["accountNotice"],
        json!({"reason": "planned"})
    );
    let mut apply_start = orchestration_backend_request(&h.state, "start", "", Value::Null);
    apply_start.operation = crate::agent_start::OPERATION.into();
    apply_start.expected.required_capabilities = vec![crate::agent_start::CAPABILITY.into()];
    apply_start.body = json!({
        "schemaVersion": 1, "idempotencyKey": "auto-unread-work", "note": "Describe the changes",
        "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
        "worktree": {"kind": "project_root"}, "prepareOnly": false,
        "executionProfile": h.login("home")
    });
    let replayed_err = dispatch(&h.state, &apply_start).await.unwrap_err();
    assert_eq!(replayed_err.code, "credential_overlay_wrong_type");
    assert_eq!(
        replayed_err.disposition,
        BackendFailureDispositionV1::Terminal
    );
    assert!(
        replayed_err.message.contains("sessions"),
        "{}",
        replayed_err.message
    );
    assert_eq!(replayed_err.details, Some(json!({"accountId": "home"})));
    let authority = BackendRequestAuthority {
        backend_id: h.state.descriptor.backend_id.clone(),
        generation: h.state.descriptor.generation.clone(),
    };
    let phone_body = json!({
        "schemaVersion": 1, "idempotencyKey": "auto-unread-work", "note": "Describe the changes",
        "providerId": "codex", "place": {"kind": "project", "projectId": "child-result-project"},
        "worktree": {"kind": "project_root"}, "prepareOnly": false
    });
    let phone_err = crate::agent_start::start(
        &h.state,
        &authority,
        crate::agent_start::Source::Phone,
        &phone_body,
    )
    .await
    .unwrap_err();
    assert_eq!(phone_err.code, "credential_overlay_wrong_type");
    assert_eq!(phone_err.disposition, BackendFailureDispositionV1::Terminal);
    assert_eq!(phone_err.details, Some(json!({"accountId": "home"})));
    let planned_workspace_id =
        WorkspaceIdV1::new(skipped["receipt"]["plan"]["workspaceId"].as_str().unwrap()).unwrap();
    assert!(
        h.state
            .store
            .workspace(&planned_workspace_id)
            .await
            .unwrap()
            .is_none()
    );
}

/// Covers the remaining occupied-folder selection invariants (#5218):
/// wrong-target symlinks, SQLite-recorded exhaustion blocking `allow_own`,
/// signed-out `same` filtering, recovery groups, and single-pass weekly vs
/// 5h-only fallback handling.
#[tokio::test]
async fn occupied_folder_selection_respects_store_limits_groups_wrong_target_and_weekly_fallback() {
    let h =
        OccupiedFolderHarness::new(&["work", "same", "short", "home", "corp"], |state, home| {
            logins_signed_in(state, home);
            write_provider_login(home, "codex", Some("codex-same"), "personal-work", "plus");
            write_provider_login(home, "codex", Some("codex-corp"), "company-corp", "team");
            false
        })
        .await;

    // 1. `credential_overlay_wrong_target` (foreign symlink) is skipped by
    // automatic selection and carries `details.accountId` + `details.alternative`
    // on fixed refusal.
    let elsewhere = h.home_dir.join("elsewhere-sessions");
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, h.home_dir.join("accounts/codex-work/sessions"))
        .unwrap();

    let listed = h
        .set_policy(
            "wrong-target",
            h.initial_policy.revision,
            &["work", "home"],
            vec![],
        )
        .await;
    h.write_usage(json!([h.weekly_reading("home", 20.0, 25.0, 18)]));
    let skipped = dispatch(
        &h.state,
        &h.start_wire("wrong-target-auto", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        skipped["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("home"))
    );
    let fixed_wrong_target = dispatch(
        &h.state,
        &h.start_wire("wrong-target-fixed", "work", "fixed"),
    )
    .await
    .unwrap_err();
    assert_eq!(fixed_wrong_target.code, "credential_overlay_wrong_target");
    assert_eq!(
        fixed_wrong_target.details,
        Some(json!({"accountId": "work", "alternative": "home"}))
    );

    // 2. Single-pass `require_week`: skip a 5h-only candidate (`short`) to
    // select a weekly candidate (`home`), and when only `short` is eligible,
    // refuse `work` while surfacing `short` as `details.alternative`.
    let listed = h
        .set_policy(
            "short-and-home",
            listed.revision,
            &["work", "short", "home"],
            vec![],
        )
        .await;
    h.write_usage(json!([
        h.five_hour_only("short", 5.0),
        h.weekly_reading("home", 40.0, 30.0, 20)
    ]));
    let picked_weekly = dispatch(
        &h.state,
        &h.start_wire("weekly-over-short", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        picked_weekly["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("home"))
    );
    let listed = h
        .set_policy("short-only", listed.revision, &["work", "short"], vec![])
        .await;
    h.write_usage(json!([h.five_hour_only("short", 5.0)]));
    let short_fallback = dispatch(
        &h.state,
        &h.start_wire("short-only-auto", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(short_fallback.code, "credential_overlay_wrong_target");
    assert_eq!(
        short_fallback.details,
        Some(json!({"accountId": "work", "alternative": "short"}))
    );

    // 3. Recovery groups bound automatic skip: grouping `work` with `corp`
    // excludes ungrouped personal `home` and selects `corp`.
    let group = ProviderRecoveryGroupV1 {
        name: "Work group".into(),
        accounts: vec!["work".into(), "corp".into()],
    };
    let listed = h
        .set_policy(
            "grouped",
            listed.revision,
            &["work", "home", "corp"],
            vec![group],
        )
        .await;
    h.write_usage(json!([
        h.weekly_reading("home", 10.0, 10.0, 4),
        h.weekly_reading("corp", 20.0, 20.0, 16)
    ]));
    let grouped = dispatch(&h.state, &h.start_wire("grouped-auto", "work", "automatic"))
        .await
        .unwrap();
    assert_eq!(
        grouped["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("corp"))
    );

    // 4. Signed-out `same` is excluded from `own_usable`.
    h.set_policy("work-and-same", listed.revision, &["work", "same"], vec![])
        .await;
    h.write_usage(json!([
        {"credentialId": "same", "capturedAt": null, "attemptedAt": h.now_secs - 10,
            "error": "codex_usage_not_signed_in", "rateLimits": []}
    ]));
    let same_signed_out = dispatch(
        &h.state,
        &h.start_wire("same-signed-out", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(same_signed_out.code, "credential_overlay_wrong_target");
    assert_eq!(same_signed_out.details, Some(json!({"accountId": "work"})));

    // 5. SQLite-recorded exhaustion on `work` (with no JSON snapshot for `work`)
    // disables `allow_own` so neither automatic selection nor fixed refusal
    // routes to `same`, which shares the exhausted provider account.
    h.write_usage(json!([h.weekly_reading("same", 10.0, 10.0, 10)]));
    h.state
        .store
        .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
            profile: h.account("work").profile,
            used_percent: Some(100.0),
            observed_at_ms: now_ms().unwrap() - 60_000,
        })
        .await
        .unwrap();
    let store_exhausted_auto = dispatch(
        &h.state,
        &h.start_wire("store-exhausted-auto", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(store_exhausted_auto.code, "credential_overlay_wrong_target");
    assert_eq!(
        store_exhausted_auto.details,
        Some(json!({"accountId": "work"}))
    );
    let store_exhausted_fixed = dispatch(
        &h.state,
        &h.start_wire("store-exhausted-fixed", "work", "fixed"),
    )
    .await
    .unwrap_err();
    assert_eq!(
        store_exhausted_fixed.code,
        "credential_overlay_wrong_target"
    );
    assert_eq!(
        store_exhausted_fixed.details,
        Some(json!({"accountId": "work"}))
    );
}

/// A project's allowed account set (#5136) still bounds occupied-folder
/// skipping and `allow_own`: a clean folder sharing the blocked folder's
/// provider account (`own_usable`) that falls outside the project's set must
/// never be auto-selected or suggested as `details.alternative` (#5218).
#[tokio::test]
async fn occupied_folder_never_picks_clean_same_login_folder_outside_project_account_set() {
    let h = OccupiedFolderHarness::new(&["work", "outsider", "same", "home"], |state, home| {
        logins_signed_in(state, home);
        // `work` and `outsider` share Codex workspace `ws-shared` (so
        // `outsider` enters `pool.own_usable`), while their distinct
        // `chatgpt_user_id` values keep `outsider` outside a project set that
        // allows only `work` (`("ws-shared", "user-1")`).
        write_codex_account(
            home,
            Some("codex-work"),
            "ws-shared",
            Some("user-1"),
            "team",
        );
        write_codex_account(
            home,
            Some("codex-outsider"),
            "ws-shared",
            Some("user-2"),
            "team",
        );
        write_codex_account(
            home,
            Some("codex-same"),
            "ws-shared",
            Some("user-1"),
            "team",
        );
        write_codex_account(
            home,
            Some("codex-home"),
            "ws-home",
            Some("user-home"),
            "plus",
        );
        false
    })
    .await;
    let allowed = |account_id: &str, workspace: &str, user: &str| ProjectAllowedAccountV1 {
        provider_id: h.provider.clone(),
        account_id: account_id.to_owned(),
        provider_identity: Some(serde_json::to_string(&(workspace, user)).unwrap()),
    };
    let write_set = |accounts: Vec<ProjectAllowedAccountV1>| {
        write_project_accounts(
            &h.state.home,
            &ProjectAllowedAccountsRecordV1 {
                schema_version: 1,
                project_id: ProjectIdV1::new("child-result-project").unwrap(),
                accounts,
                updated_at_ms: now_ms().unwrap(),
            },
        )
        .unwrap();
    };

    // Occupy `work`'s folder.
    fs::create_dir_all(h.home_dir.join("accounts/codex-work/sessions/own")).unwrap();

    // 1. Project allows only `work` (`("ws-shared", "user-1")`). Clean
    // `outsider` shares `ws-shared` (`own_usable`), but belongs to `user-2`
    // (outside the project's set). Neither automatic selection nor fixed
    // refusal may pick or suggest `outsider`.
    let listed = h
        .set_policy(
            "work-and-outsider",
            h.initial_policy.revision,
            &["work", "outsider"],
            vec![],
        )
        .await;
    write_set(vec![allowed("work", "ws-shared", "user-1")]);
    h.write_usage(json!([h.weekly_reading("outsider", 10.0, 10.0, 2)]));
    let auto_refused = dispatch(
        &h.state,
        &h.start_wire("proj-set-auto-outsider", "work", "automatic"),
    )
    .await
    .unwrap_err();
    assert_eq!(auto_refused.code, "credential_overlay_wrong_type");
    assert_eq!(auto_refused.details, Some(json!({"accountId": "work"})));
    let fixed_refused = dispatch(
        &h.state,
        &h.start_wire("proj-set-fixed-outsider", "work", "fixed"),
    )
    .await
    .unwrap_err();
    assert_eq!(fixed_refused.code, "credential_overlay_wrong_type");
    assert_eq!(fixed_refused.details, Some(json!({"accountId": "work"})));

    // 2. Adding `home` to the project's set lets automatic selection skip both
    // occupied `work` and out-of-set `outsider` (even with a sooner reset) and
    // start on allowed `home`.
    let listed = h
        .set_policy(
            "work-outsider-home",
            listed.revision,
            &["work", "outsider", "home"],
            vec![],
        )
        .await;
    write_set(vec![
        allowed("work", "ws-shared", "user-1"),
        allowed("home", "ws-home", "user-home"),
    ]);
    h.write_usage(json!([
        h.weekly_reading("outsider", 10.0, 10.0, 2),
        h.weekly_reading("home", 30.0, 20.0, 20)
    ]));
    let picked_home = dispatch(
        &h.state,
        &h.start_wire("proj-set-picks-home", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        picked_home["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("home"))
    );

    // 3. When the project's set excludes `work`'s login altogether (allowing
    // only `home`), automatic start requesting occupied `work` ignores clean
    // `same` (same login as `work`, outside the project's set) and starts on
    // allowed `home`.
    h.set_policy(
        "work-same-home",
        listed.revision,
        &["work", "same", "home"],
        vec![],
    )
    .await;
    write_set(vec![allowed("home", "ws-home", "user-home")]);
    h.write_usage(json!([
        h.weekly_reading("same", 5.0, 5.0, 1),
        h.weekly_reading("home", 30.0, 20.0, 20)
    ]));
    let excluded_same = dispatch(
        &h.state,
        &h.start_wire("proj-set-excludes-same", "work", "automatic"),
    )
    .await
    .unwrap();
    assert_eq!(
        excluded_same["receipt"]["plan"]["request"]["executionProfile"],
        json!(h.login("home"))
    );
}
