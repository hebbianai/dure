//! Switching a busy session to an account whose folder already holds own
//! entries where Dure links shared ones must surface that folder conflict
//! before asking to stop work, without mutating either account or stopping
//! the running agent (#3530).

use super::*;
use crate::hmux_session_inspection::AgentActivityEvidence;
use std::path::PathBuf;

/// Register a second Codex account directory under `root/accounts/` and return
/// its registered execution profile and directory path.
async fn register_target_account(
    root: &TempDir,
    state: &ServiceState,
    reference_id: &str,
    directory_name: &str,
) -> (AgentExecutionProfileV1, PathBuf) {
    let dir = root.path().join("accounts").join(directory_name);
    dure_private_files::create_private_directory(&dir).unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: reference_id.into(),
                profile_directory_name: directory_name.into(),
            },
        )
        .await
        .unwrap();
    (
        AgentExecutionProfileV1::CredentialReference {
            reference_id: registered.reference_id,
            credential_generation: Some(registered.credential_generation),
        },
        dir,
    )
}

fn account_switch_body(
    interaction_profile: AgentInteractionProfileV1,
    target_execution_profile: AgentExecutionProfileV1,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("coordinator-1").unwrap(),
        target_interaction_profile: interaction_profile,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(target_execution_profile),
        target_launch_selection: None,
        target_provider_id: None,
    }
}

fn working_activity() -> AgentActivityEvidence {
    AgentActivityEvidence {
        attention_required: false,
        background_work: None,
        working: true,
        input_pending: false,
    }
}

/// A busy Codex Chat switching to an occupied target folder surfaces the
/// target folder conflict before asking to interrupt the running turn, keeps
/// the active files and running session intact, still returns busy for an
/// empty or unknown target, and switches normally once idle (#3530).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn busy_chat_surfaces_occupied_target_before_busy_without_blocking_empty_or_unknown() {
    let (root, _destination, mut state, runtime) = structured::fixture("codex", false, false).await;
    make_fixture_mutation_authority(&mut state);
    *runtime.activity.lock().unwrap() = Some(working_activity());

    // 1. Occupied target (own sessions directory where Dure links shared ones).
    let (occupied_profile, occupied_dir) =
        register_target_account(&root, &state, "occupied-account", "codex-occupied").await;
    let active_file = occupied_dir.join("sessions/active-rollout.jsonl");
    fs::create_dir_all(active_file.parent().unwrap()).unwrap();
    fs::write(&active_file, b"active session data\n").unwrap();

    let occupied_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-chat-occupied",
        account_switch_body(
            AgentInteractionProfileV1::StructuredProtocol,
            occupied_profile.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        occupied_err.code,
        provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code(),
        "occupied target must refuse with credential unavailable, not busy: {occupied_err:?}"
    );
    assert_eq!(
        occupied_err
            .details
            .as_ref()
            .and_then(|d| d["reasonCheck"].as_str()),
        Some("credential_overlay_wrong_type"),
        "{occupied_err:?}"
    );
    assert!(
        occupied_err.message.contains("sessions"),
        "{occupied_err:?}"
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert!(source_busy::active_switch(&state).await.is_none());
    assert_eq!(
        fs::read_to_string(&active_file).unwrap(),
        "active session data\n",
        "active files in occupied folder must stay untouched"
    );

    // 1b. Same busy Chat asking `atRest`, when the host cannot report rest
    // (`shows_structured_rest == false`) and when it can (`== true`): both
    // surface the folder conflict instead of busy or queuing a doomed wait.
    for (label, tells_of_work_left) in [
        ("busy-chat-at-rest-no-rest", true),
        ("busy-chat-at-rest-reports-rest", false),
    ] {
        runtime
            .tells_of_work_left
            .store(tells_of_work_left, Ordering::SeqCst);
        let mut req = orchestration_backend_request(&state, label, "", Value::Null);
        req.operation = "agent_runtime.transition".into();
        req.expected.required_capabilities.clear();
        req.body = serde_json::to_value(account_switch_body(
            AgentInteractionProfileV1::StructuredProtocol,
            occupied_profile.clone(),
        ))
        .unwrap();
        req.body["atRest"] = json!({});
        let at_rest_err = dispatch(&state, &req).await.unwrap_err();
        assert_eq!(
            at_rest_err.code,
            provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code(),
            "{label}: {at_rest_err:?}"
        );
        assert_eq!(
            at_rest_err
                .details
                .as_ref()
                .and_then(|d| d["reasonCheck"].as_str()),
            Some("credential_overlay_wrong_type"),
            "{label}: {at_rest_err:?}"
        );
    }
    runtime.tells_of_work_left.store(false, Ordering::SeqCst);

    // 2. Occupied target via wrong-target symlink.
    let (wrong_target_profile, wrong_target_dir) =
        register_target_account(&root, &state, "wrong-link-account", "codex-wrong-link").await;
    let outside = root.path().join("other-sessions");
    fs::create_dir(&outside).unwrap();
    link_directory(&outside, wrong_target_dir.join("sessions")).unwrap();

    let wrong_target_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-chat-wrong-target",
        account_switch_body(
            AgentInteractionProfileV1::StructuredProtocol,
            wrong_target_profile,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        wrong_target_err
            .details
            .as_ref()
            .and_then(|d| d["reasonCheck"].as_str()),
        Some("credential_overlay_wrong_target"),
        "{wrong_target_err:?}"
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    // 3. Busy source + empty target still reports busy and does not mutate the empty folder.
    let (empty_profile, empty_dir) =
        register_target_account(&root, &state, "empty-account", "codex-empty").await;
    let empty_busy_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-chat-empty",
        account_switch_body(
            AgentInteractionProfileV1::StructuredProtocol,
            empty_profile.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        empty_busy_err.code, "agent_runtime_source_busy",
        "{empty_busy_err:?}"
    );
    assert!(
        !empty_dir.join("sessions").exists()
            && fs::symlink_metadata(empty_dir.join("sessions")).is_err(),
        "busy refusal must not prepare or mutate an empty target folder"
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    // 4. Busy source + unreadable/unknown target (missing folder on disk) does not block early.
    let (unknown_profile, unknown_dir) =
        register_target_account(&root, &state, "unknown-account", "codex-unknown").await;
    fs::remove_dir_all(&unknown_dir).unwrap();
    let unknown_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-chat-unknown",
        account_switch_body(
            AgentInteractionProfileV1::StructuredProtocol,
            unknown_profile,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        unknown_err.code, "agent_runtime_source_busy",
        "unknown/unreadable target must not add a blocking prerequisite ahead of busy: {unknown_err:?}"
    );

    // 5. Once idle, switching to the empty target works normally with no extra interaction.
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence {
        working: false,
        ..working_activity()
    });
    let applied = agent_runtime_transition_apply::apply(
        &state,
        "idle-chat-empty",
        account_switch_body(AgentInteractionProfileV1::StructuredProtocol, empty_profile),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(&applied).unwrap()["selectionRevision"],
        2
    );
}

/// A busy Terminal session switching to an occupied target folder surfaces the
/// folder conflict before asking to interrupt work, while empty and unknown
/// targets keep the existing busy refusal (#3530).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn busy_terminal_surfaces_occupied_target_before_busy_without_blocking_empty_or_unknown() {
    let (root, _destination, mut state, launcher) = setup(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    source_busy::write_restart_inspection(
        &mut state,
        "codex",
        json!({"activity": "working"}),
        false,
        None,
    );

    let (occupied_profile, occupied_dir) =
        register_target_account(&root, &state, "occupied-account", "codex-occupied").await;
    fs::create_dir_all(occupied_dir.join("sessions")).unwrap();
    fs::write(occupied_dir.join("sessions/live.jsonl"), b"live\n").unwrap();

    let occupied_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-term-occupied",
        account_switch_body(AgentInteractionProfileV1::NativeCli, occupied_profile),
    )
    .await
    .unwrap_err();
    assert_eq!(
        occupied_err.code,
        provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code(),
        "{occupied_err:?}"
    );
    assert_eq!(
        occupied_err
            .details
            .as_ref()
            .and_then(|d| d["reasonCheck"].as_str()),
        Some("credential_overlay_wrong_type"),
        "{occupied_err:?}"
    );
    assert!(launcher.requests().is_empty());
    assert!(source_busy::active_switch(&state).await.is_none());

    let (empty_profile, empty_dir) =
        register_target_account(&root, &state, "empty-account", "codex-empty").await;
    let empty_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-term-empty",
        account_switch_body(AgentInteractionProfileV1::NativeCli, empty_profile),
    )
    .await
    .unwrap_err();
    assert_eq!(empty_err.code, "agent_runtime_source_busy", "{empty_err:?}");
    assert!(
        !empty_dir.join("sessions").exists()
            && fs::symlink_metadata(empty_dir.join("sessions")).is_err(),
        "busy refusal must not prepare or mutate an empty target folder"
    );
    assert!(launcher.requests().is_empty());

    let (unknown_profile, unknown_dir) =
        register_target_account(&root, &state, "unknown-account", "codex-unknown").await;
    fs::remove_dir_all(&unknown_dir).unwrap();
    let unknown_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-term-unknown",
        account_switch_body(AgentInteractionProfileV1::NativeCli, unknown_profile),
    )
    .await
    .unwrap_err();
    assert_eq!(
        unknown_err.code, "agent_runtime_source_busy",
        "unknown/unreadable target must not add a blocking prerequisite ahead of busy: {unknown_err:?}"
    );
    assert!(launcher.requests().is_empty());
}

struct SignedInDelegate {
    native: provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer,
}

impl provider_credential_profile::ProviderCredentialProfileLaunchPreparer for SignedInDelegate {
    fn platform_home(&self) -> Option<&std::path::Path> {
        self.native.platform_home()
    }
    fn check_links(
        &self,
        provider_id: &ProviderIdV1,
        directory: &std::path::Path,
    ) -> Result<(), provider_credential_profile::ProviderCredentialLaunchFailureV1> {
        self.native.check_links(provider_id, directory)
    }
    fn blocked_links(
        &self,
        provider_id: &ProviderIdV1,
        directory: &std::path::Path,
    ) -> Option<dure_provider_profile::BlockedProfileLinks> {
        self.native.blocked_links(provider_id, directory)
    }
    fn prepare(
        &self,
        provider_id: &ProviderIdV1,
        directory: &std::path::Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        provider_credential_profile::ProviderCredentialLaunchFailureV1,
    > {
        self.native.prepare(provider_id, directory)
    }
    fn observe_login(
        &self,
        _provider_id: &ProviderIdV1,
        directory: Option<&std::path::Path>,
        _reference_ids: &[String],
        observed_at_ms: i64,
    ) -> crate::provider_login_observation::ProviderLoginObservationV1 {
        crate::provider_login_observation::ProviderLoginObservationV1 {
            usage: dure_provider_profile::login_usage::LoginUsageV1 {
                captured_at_ms: Some(observed_at_ms),
                five_hour: Some(dure_provider_profile::login_usage::UsageWindowV1 {
                    used_percent: 15.0,
                    resets_at_ms: Some(observed_at_ms + 3_600_000),
                    captured_at_ms: observed_at_ms,
                }),
                ..Default::default()
            },
            account: directory
                .and_then(|dir| dir.file_name())
                .and_then(|name| name.to_str())
                .map(str::to_owned),
            organization: Some(dure_app::ProviderOrganizationV1 {
                id: "org-1".into(),
                name: None,
                plan: Some("plus".into()),
                kind: Some(dure_app::ProviderOrganizationKindV1::Personal),
            }),
            signed_in: Some(true),
            ..Default::default()
        }
    }
    fn login_signed_in<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _environment: &'a ProviderStateEnvironment,
        _observed_at_ms: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async { Some(true) })
    }
}

/// `provider_recovery.get` lists only occupied profiles in `blockedProfiles`
/// (omitting empty and unreadable folders), and occupied-target refusals name
/// the next usable account with room in `details.alternative` for both busy
/// and idle sources (#3530).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn provider_recovery_lists_blocked_profiles_and_refusal_names_alternative() {
    use dure_app::{
        ProviderCredentialProfileStore, ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1,
        ProviderRecoveryStore,
    };

    let (root, _destination, mut state, runtime) = structured::fixture("codex", false, false).await;
    make_fixture_mutation_authority(&mut state);
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            root.path().to_path_buf(),
            Arc::clone(&state.store),
            Arc::new(SignedInDelegate {
                native:
                    provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        root.path().to_path_buf(),
                        Some(root.path().to_path_buf()),
                    ),
            }),
        ),
    );
    *runtime.activity.lock().unwrap() = Some(working_activity());

    let (occupied_profile, occupied_dir) =
        register_target_account(&root, &state, "occupied-account", "codex-occupied").await;
    fs::create_dir_all(occupied_dir.join("sessions")).unwrap();
    fs::write(occupied_dir.join("sessions/live.jsonl"), b"live\n").unwrap();

    let (spare_profile, _spare_dir) =
        register_target_account(&root, &state, "spare-account", "codex-spare").await;

    let (_missing_profile, missing_dir) =
        register_target_account(&root, &state, "missing-account", "codex-missing").await;
    fs::remove_dir_all(&missing_dir).unwrap();

    // 1. `provider_recovery.get` reports only the occupied profile in `blockedProfiles`.
    let mut recovery_req = orchestration_backend_request(&state, "recovery-get", "", Value::Null);
    recovery_req.operation = "provider_recovery.get".into();
    recovery_req.expected.required_capabilities.clear();
    recovery_req.body = json!({ "schemaVersion": 1, "providerId": "codex" });
    let recovery = dispatch(&state, &recovery_req).await.unwrap();
    let blocked = recovery["blockedProfiles"].as_array().unwrap();
    assert_eq!(blocked.len(), 1, "{blocked:?}");
    assert_eq!(blocked[0]["referenceId"], "occupied-account");
    assert_eq!(blocked[0]["check"], "credential_overlay_wrong_type");
    assert_eq!(blocked[0]["entries"], json!(["sessions"]));
    assert!(blocked[0].get("more").is_none());

    // 2. Enable recovery policy with source, occupied, and spare accounts.
    let profiles = state
        .store
        .provider_credential_profiles(&ProviderIdV1::new("codex").unwrap())
        .await
        .unwrap();
    let find = |id: &str| {
        profiles
            .iter()
            .find(|p| p.reference_id == id)
            .unwrap()
            .clone()
    };
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                expected_revision: 0,
                idempotency_key: "policy-1".into(),
                enabled: true,
                accounts: vec![
                    ProviderRecoveryAccountV1 {
                        profile: find("move-account"),
                        name: "Move".into(),
                    },
                    ProviderRecoveryAccountV1 {
                        profile: find("occupied-account"),
                        name: "Occupied".into(),
                    },
                    ProviderRecoveryAccountV1 {
                        profile: find("spare-account"),
                        name: "Spare".into(),
                    },
                ],
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            10,
        )
        .await
        .unwrap();
    let _ = spare_profile;

    // 3. Busy source + occupied target includes `details.alternative: "spare-account"`.
    let busy_err = agent_runtime_transition_apply::apply(
        &state,
        "busy-alt",
        account_switch_body(
            AgentInteractionProfileV1::StructuredProtocol,
            occupied_profile.clone(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        busy_err.details,
        Some(json!({
            "reasonCheck": "credential_overlay_wrong_type",
            "alternative": "spare-account",
        }))
    );

    // 4. Idle source + occupied target includes the same `details.alternative`.
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence {
        working: false,
        ..working_activity()
    });
    let idle_err = agent_runtime_transition_apply::apply(
        &state,
        "idle-alt",
        account_switch_body(
            AgentInteractionProfileV1::StructuredProtocol,
            occupied_profile,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        idle_err.details,
        Some(json!({
            "reasonCheck": "credential_overlay_wrong_type",
            "alternative": "spare-account",
        }))
    );
}
