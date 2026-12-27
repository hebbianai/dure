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
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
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
    std::os::unix::fs::symlink(&outside, wrong_target_dir.join("sessions")).unwrap();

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
