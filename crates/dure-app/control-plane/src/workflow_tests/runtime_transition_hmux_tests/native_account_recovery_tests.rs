//! A native terminal Agent whose turn ends at a usage limit, or whose sign-in
//! expired, moves to the next account in the terminal and continues, with
//! nothing typed by a person. With no account to move to, a limit continues in
//! the same terminal after the reset.

use super::super::agent_conversation_recovery_tests::iso_ms;
use super::*;
use crate::agent_runtime_transition_apply::left_work::NONE_RUNS;
use dure_app::{
    AgentNativeRecoveryContinuationV1, AgentNativeTurnFailureV1, AgentRecoveryAttemptV1,
    AgentRecoveryStopV1, AgentRecoveryStore, AgentTurnFailureReasonV1,
    ProviderCredentialProfileStore, ProviderCredentialProfileV1, ProviderRecoveryAccountV1,
    ProviderRecoveryPolicyPutV1, ProviderRecoveryStore,
};
use hmux_client::{AgentRuntimeActivity, AgentRuntimeAttention, AgentTurnFailure};

pub(super) struct NativeRecovery {
    pub(super) hmux: RealHmux,
    pub(super) state: ServiceState,
    pub(super) agent_id: AgentIdV1,
    pub(super) source: WorkflowSessionGenerationV1,
    pub(super) accounts: Vec<ProviderRecoveryAccountV1>,
    pub(super) prompts: FakePromptDeliverer,
}

/// A running terminal Agent on account A of a recovery pool [A, B], whose
/// Host knows its conversation.
async fn native_recovery(key: &str) -> NativeRecovery {
    native_recovery_adopted(key, Adopted::WithItsLogin).await
}

/// How the fixture's Agent came to own its terminal on account A.
#[derive(Clone, Copy)]
pub(super) enum Adopted {
    /// With the account's generation, as a switch selects it.
    WithItsLogin,
    /// The backend adopted the Host's launch on account A, as it does a
    /// terminal Agent the app started.
    ByFirstBinding,
    /// With account A's ID alone, as a first binding stored it until #1716.
    ByItsIdAlone,
}

pub(super) async fn native_recovery_adopted(key: &str, adopted: Adopted) -> NativeRecovery {
    native_recovery_running(key, adopted, "#!/bin/sh\nexec sleep 300\n").await
}

/// The provider of `native_recovery_reporting_status`: it also writes to its
/// terminal each state a test sends it (`program_reports`), as Claude Code
/// reports its own status (OSC 7501).
#[cfg(unix)]
const STATUS_REPORTING_PROVIDER: &str = r#"#!/bin/sh
states="${0%/*}/program-states"
[ -p "$states" ] || mkfifo "$states" || exit 1
exec 3<>"$states"
while read -r state <&3; do
    printf '\033]7501;state=%s:app=claude-code\007' "$state"
done
"#;

/// `native_recovery` whose provider reports its own status when told to
/// (`program_reports`).
#[cfg(unix)]
async fn native_recovery_reporting_status(key: &str) -> NativeRecovery {
    native_recovery_running(key, Adopted::WithItsLogin, STATUS_REPORTING_PROVIDER).await
}

/// Has the provider of `native_recovery_reporting_status` write `program`
/// to its terminal, and waits until its Host publishes it.
#[cfg(unix)]
fn program_reports(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    program: hmux_client::ProgramStatusState,
) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let states = hmux.root.join("program-states");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    // Until the provider reads its states, a write that does not wait fails.
    let mut provider = loop {
        match fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&states)
        {
            Ok(provider) => break provider,
            Err(error) => assert!(std::time::Instant::now() < deadline, "{error}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let token = serde_json::to_value(program).unwrap();
    writeln!(provider, "{}", token.as_str().unwrap()).unwrap();
    state_reporter::await_agent_state(hmux, source, |state| {
        state
            .program_status
            .as_ref()
            .is_some_and(|status| status.state == program)
    });
}

async fn native_recovery_running(key: &str, adopted: Adopted, provider: &str) -> NativeRecovery {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(root.path().join("codex-fixture"), provider);
    make_fixture_mutation_authority(&mut state);
    let directory = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("accounts");
    dure_private_files::create_private_folders(&directory).unwrap();
    let mut accounts = Vec::new();
    for name in ["account-a", "account-b"] {
        let profile_directory = format!("codex-{name}");
        dure_private_files::create_private_directory(&directory.join(&profile_directory)).unwrap();
        let profile = state
            .credential_profiles
            .register(
                provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                    schema_version: 1,
                    provider_id: "codex".into(),
                    reference_id: name.into(),
                    profile_directory_name: profile_directory,
                },
            )
            .await
            .unwrap();
        accounts.push(ProviderRecoveryAccountV1 {
            profile,
            name: name.into(),
        });
        // Each account is an individual plan in its own ChatGPT workspace.
        write_provider_login(
            directory.parent().unwrap(),
            "codex",
            Some(&format!("codex-{name}")),
            &format!("workspace-{name}"),
            "plus",
        );
    }
    let hmux = RealHmux::install(root, &mut state);
    // The Host, its stop fence and the account switch are real. Typing the
    // prompt needs the product runtime's agent prompt input, so the prompt
    // port records what the owner asked to type, as other real-Hmux
    // fixtures that are not about provider prompt semantics do.
    let prompts = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let agent_id = AgentIdV1::new(format!("{key}-agent")).unwrap();
    let source = match adopted {
        Adopted::WithItsLogin => launch(&state, &hmux, &format!("{key}-source")).await,
        Adopted::ByFirstBinding | Adopted::ByItsIdAlone => {
            launch_on_account(&state, &hmux, &format!("{key}-source"), &accounts[0]).await
        }
    };
    match adopted {
        Adopted::WithItsLogin => {
            bind_source_profile(
                &state,
                &agent_id,
                &source,
                Some(CONVERSATION),
                accounts[0].execution_profile(),
            )
            .await;
        }
        Adopted::ByItsIdAlone => {
            bind_source_profile(
                &state,
                &agent_id,
                &source,
                Some(CONVERSATION),
                AgentExecutionProfileV1::CredentialReference {
                    reference_id: accounts[0].profile.reference_id.clone(),
                    credential_generation: None,
                },
            )
            .await;
        }
        Adopted::ByFirstBinding => {
            ensure_binding(
                &state,
                BindingEnsureBody {
                    schema_version: 1,
                    agent_id: agent_id.clone(),
                    session_id: source.session_id.clone(),
                    workspace_id: source.workspace_id.clone(),
                    display_name: "Native fixture".into(),
                    worktree_path: hmux.root.to_str().unwrap().into(),
                    stop_fence: HmuxStopFence {
                        runner_principal: source.runner_principal.clone(),
                        runner_instance: source.runner_instance.clone(),
                        channel_epoch: source.channel_epoch.clone(),
                        host_instance_id: source.host_instance_id.clone(),
                        terminal_epoch: source.terminal_epoch.clone(),
                    },
                },
            )
            .await
            .unwrap();
        }
    }
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                expected_revision: 0,
                idempotency_key: format!("{key}-policy"),
                enabled: true,
                accounts: accounts.clone(),
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            // An hour ago, so a test can stage a failure seen before now.
            now_ms().unwrap() - 60 * 60 * 1000,
        )
        .await
        .unwrap();
    state_reporter::report_conversation(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
        Some(CONVERSATION),
    );
    NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        prompts,
    }
}

/// Launches account A's terminal the way the app does: with the account's
/// own provider state and a recipe that names the account, so a restart or a
/// first binding can tell which account it runs.
async fn launch_on_account(
    state: &ServiceState,
    hmux: &RealHmux,
    key: &str,
    account: &ProviderRecoveryAccountV1,
) -> WorkflowSessionGenerationV1 {
    let provider_id = ProviderIdV1::new("codex").unwrap();
    let login = account.execution_profile();
    let resolved = state
        .credential_profiles
        .resolve(&provider_id, &login)
        .await
        .unwrap();
    let environment = provider_credential_profile::native_provider_state_environment(
        &provider_id,
        resolved.as_ref(),
    )
    .unwrap();
    state
        .credential_aware_workflow_launcher
        .launch_with_provider_state(
            WorkflowSessionLaunchRequestV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                launch_idempotency_key: key.into(),
                session_id: key.into(),
                workspace_id: "workspace-1".into(),
                provider_id,
                provider_conversation_ref: Some(CONVERSATION.into()),
                permission_mode: ProviderPermissionModeV1::Default,
                provider_executable: hmux.root.join("codex-fixture").to_str().unwrap().into(),
                provider_arguments: vec!["resume".into(), CONVERSATION.into()],
                provider_resume: dure_app::WorkflowSessionResumePlanV1::from_arguments(
                    Some(vec![
                        "resume".into(),
                        hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
                    ]),
                    &login,
                ),
                initial_prompt: None,
                working_directory: hmux.root.to_str().unwrap().into(),
                prelaunch_command: None,
                first_run_prompts: Vec::new(),
                unattended: false,
            },
            environment,
            None,
        )
        .await
        .unwrap()
        .session
}

async fn native_attempt(
    state: &ServiceState,
    attempt_id: &str,
) -> dure_app::AgentNativeRecoveryRecordV1 {
    match state.store.agent_recovery(attempt_id).await.unwrap() {
        Some(AgentRecoveryAttemptV1::Native(record)) => *record,
        other => panic!("expected a native attempt, got {other:?}"),
    }
}

pub(super) async fn current_generation(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> WorkflowSessionGenerationV1 {
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap();
    WorkflowSessionGenerationV1 {
        session_id: authority.binding.session_id,
        workspace_id: authority.runtime_workspace_id,
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: authority.runner_principal,
        runner_instance: authority.runner_instance,
        channel_epoch: authority.channel_epoch,
        host_instance_id: authority.host_instance_id,
        terminal_epoch: authority.terminal_epoch,
    }
}

/// Turns account switching off and continuing after a reset on, so a limit
/// has no account to move to.
pub(super) async fn continue_after_reset_only(state: &ServiceState, key: &str) {
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                expected_revision: 1,
                idempotency_key: format!("{key}-continue"),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: true,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
}

/// What the app's Codex usage check last recorded for account A: its
/// five-hour window full until `resets_at_ms`, its weekly window not.
pub(super) fn record_full_window(state: &ServiceState, resets_at_ms: i64) {
    record_full_window_for(state, Some("account-a"), resets_at_ms);
}

/// The same reading for any login: the person's own without a credential.
pub(in crate::workflow_tests) fn record_full_window_for(
    state: &ServiceState,
    credential_id: Option<&str>,
    resets_at_ms: i64,
) {
    let now_s = now_ms().unwrap() / 1000;
    let snapshots = serde_json::json!({"schemaVersion": 1, "snapshots": [{
        "credentialId": credential_id, "capturedAt": now_s - 5, "attemptedAt": now_s - 5,
        "error": null, "rateLimits": [{"limitId": "codex",
            "usedPercent": 100.0, "resetsAt": resets_at_ms / 1000,
            "usedPercentWeekly": 40.0, "weeklyResetsAt": now_s + 3 * 24 * 60 * 60}]}]});
    fs::write(
        state
            .descriptor
            .database_path
            .parent()
            .unwrap()
            .join("codex-usage-snapshots.json"),
        serde_json::to_vec(&snapshots).unwrap(),
    )
    .unwrap();
}

/// What the source's Host shows now.
pub(super) async fn host(
    state: &ServiceState,
    source: &WorkflowSessionGenerationV1,
) -> crate::hmux_session_inspection::HmuxSessionInspection {
    crate::query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &source.session_id,
        &source.workspace_id,
        &crate::HmuxStopFence {
            runner_principal: source.runner_principal.clone(),
            runner_instance: source.runner_instance.clone(),
            channel_epoch: source.channel_epoch.clone(),
            host_instance_id: source.host_instance_id.clone(),
            terminal_epoch: source.terminal_epoch.clone(),
        },
    )
    .await
    .unwrap()
}

/// The sign-out moves the backend's recovery read lists.
async fn signed_out_switches(state: &ServiceState) -> serde_json::Value {
    crate::provider_recovery_api::invoke(
        state,
        "agent_recovery.waits",
        &json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap()["signedOutSwitches"]
        .clone()
}

pub(super) async fn recovery_rows(state: &ServiceState, agent_id: &AgentIdV1) -> usize {
    state
        .store
        .agent_native_recovery_candidates(None, 128)
        .await
        .unwrap()
        .into_iter()
        .filter(|candidate| &candidate.agent_id == agent_id && candidate.unfinished_attempt)
        .count()
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_usage_limit_switches_account_and_continues_uses_real_hmux() {
    limit_failure_moves_the_conversation_and_continues_it_once().await;
    a_person_who_resumed_first_supersedes_the_attempt().await;
    a_writer_conflict_stops_recovery_without_setting_accounts_aside().await;
}

async fn limit_failure_moves_the_conversation_and_continues_it_once() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        prompts,
    } = native_recovery("native-limit").await;
    let original = hmux.session(&source);
    // An untyped error is a person's to read; recovery leaves it alone.
    state_reporter::report_turn_failure(&hmux, &source, None);
    assert!(
        !agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(hmux.requests().len(), 1);

    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
    // A subagent the failed turn left running calls a tool, then the
    // provider stops with it still running: neither moves the stopped
    // foreground past its limit.
    for activity in [AgentRuntimeActivity::Working, AgentRuntimeActivity::Waiting] {
        state_reporter::report_background_work(&hmux, &source, activity);
    }
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    let projection = inspect(&state, &agent_id).await;
    assert_eq!(
        projection["receipt"]["selectionRevision"], 2,
        "{projection}"
    );
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selection.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    assert_eq!(selection.execution_profile, accounts[1].execution_profile());
    let requests = hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION),
        "the next account resumes the same conversation"
    );
    RealHmux::assert_exited(&original).await;
    let operation_id = selection.selected_by_operation_id.clone().unwrap();
    // The unfinished attempt resumes as it is; reading it writes nothing.
    let attempt = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap();
    // The source's own login is never a target, so the pool sets it aside
    // and the switch runs as the attempt's next target.
    assert_eq!(
        attempt
            .as_ref()
            .map(|attempt| attempt.runtime_operation_id().unwrap()),
        Some(operation_id.clone()),
        "the switch is the recovery attempt's own operation"
    );
    let Some(AgentRecoveryAttemptV1::Native(switched)) = attempt else {
        panic!("the switch leaves one unfinished native attempt");
    };
    assert_eq!(switched.unusable_targets, vec![accounts[0].profile.clone()]);
    // The move is listed for every client, naming both accounts and their
    // workspaces; a terminal Agent has no failed Chat item.
    let moves = serde_json::to_value(
        agent_recovery::agent_recovery_moves(&state, &agent_id)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        moves,
        serde_json::json!([{
            "attemptId": switched.attempt_id,
            "from": { "name": "account-a", "organization": {
                "id": "workspace-account-a", "plan": "plus", "kind": "personal" } },
            "to": { "name": "account-b", "organization": {
                "id": "workspace-account-b", "plan": "plus", "kind": "personal" } },
        }])
    );
    assert_eq!(
        switched.continuation,
        AgentNativeRecoveryContinuationV1::NotStarted
    );
    assert_eq!(switched.target.as_ref(), Some(&accounts[1]));
    let transition = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        transition.state,
        dure_app::AgentRuntimeTransitionStateV1::Committed
    );
    assert_eq!(
        transition.intent.target_interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );

    // The resumed conversation is not ready yet: nothing is typed into it.
    let target = current_generation(&state, &agent_id).await;
    assert_ne!(target.terminal_epoch, source.terminal_epoch);
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(recovery_rows(&state, &agent_id).await, 1);
    assert!(prompts.requests().is_empty());

    // Once its Host reports the conversation waiting, it gets one prompt.
    state_reporter::report_conversation(
        &hmux,
        &target,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    let attempt = native_attempt(&state, &switched.attempt_id).await;
    let AgentNativeRecoveryContinuationV1::Delivered { evidence } = &attempt.continuation else {
        panic!("the continuation was not delivered: {attempt:?}");
    };
    assert!(matches!(
        evidence,
        dure_app::WorkflowPromptDeliveryEvidenceV1::AgentPrompt(prompt)
            if prompt.terminal_epoch == target.terminal_epoch
    ));
    assert_eq!(attempt.stopped, None);
    assert_eq!(recovery_rows(&state, &agent_id).await, 0);
    let typed = prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session, target);
    assert_eq!(
        typed[0].delivery_idempotency_key,
        format!("recovery:{}", attempt.attempt_id)
    );
    assert_eq!(
        typed[0].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::ExistingConversation {
            provider_conversation_id: CONVERSATION.into(),
        }
    );
    // It also says what did not carry over, the restart gap (#4645), and
    // that nothing still runs (#4681).
    assert!(
        typed[0].handoff.starts_with(&format!(
            "Your previous turn stopped at a usage limit. Dure moved this conversation from \
             account \"account-a\" (organization \"workspace-account-a\") to account \
             \"account-b\" (organization \"workspace-account-b\"); continue where you left \
             off. {} The restart was asked for at ",
            agent_recovery::ACCOUNT_MOVE_ENDED
        )),
        "{}",
        typed[0].handoff
    );
    assert!(
        typed[0].handoff.ends_with(&format!(
            " later: a cron job due in between may not have fired.{NONE_RUNS}"
        )),
        "{}",
        typed[0].handoff
    );

    // Later wakes never type it again.
    let delivered = attempt.clone();
    assert!(
        !agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(
        native_attempt(&state, &delivered.attempt_id).await,
        delivered
    );
    assert_eq!(prompts.requests().len(), 1);
    agent_runtime_close_apply::apply(
        &state,
        "close-native-limit-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// A terminal Agent the backend adopted at its first binding knows which
/// login it runs on, so recovery moves it at its limit to another account of
/// the same kind of plan and continues the conversation there (#1716). One
/// stored with its account ID alone moves too while its login is older than
/// its Host, and stays where its account's folder was replaced since.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminal_agent_moves_from_the_login_it_was_started_on_uses_real_hmux() {
    for (key, adopted, moves) in [
        ("first-binding", Adopted::ByFirstBinding, true),
        ("id-alone", Adopted::ByItsIdAlone, true),
        ("replaced-login", Adopted::ByItsIdAlone, false),
    ] {
        let NativeRecovery {
            hmux,
            state,
            agent_id,
            source,
            accounts,
            prompts,
        } = native_recovery_adopted(key, adopted).await;
        let stored = state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile;
        match adopted {
            Adopted::ByFirstBinding => assert_eq!(stored, accounts[0].execution_profile(), "{key}"),
            _ => assert_eq!(stored.unclaimed_reference_id(), Some("account-a"), "{key}"),
        }
        if !moves {
            // The account's folder is signed in again while the Agent runs.
            let accounts_root = state
                .descriptor
                .database_path
                .parent()
                .unwrap()
                .join("accounts");
            fs::rename(
                accounts_root.join("codex-account-a"),
                accounts_root.join("codex-account-a-retired"),
            )
            .unwrap();
            dure_private_files::create_private_directory(&accounts_root.join("codex-account-a"))
                .unwrap();
            write_provider_login(
                accounts_root.parent().unwrap(),
                "codex",
                Some("codex-account-a"),
                "workspace-account-a",
                "plus",
            );
            state
                .credential_profiles
                .register(
                    provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                        schema_version: 1,
                        provider_id: "codex".into(),
                        reference_id: "account-a".into(),
                        profile_directory_name: "codex-account-a".into(),
                    },
                )
                .await
                .unwrap();
        }

        state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
        let advanced = agent_recovery::advance(&state, &agent_id).await;
        let attempt = state
            .store
            .agent_recovery_attempts(&agent_id)
            .await
            .unwrap()
            .pop()
            .unwrap();
        if !moves {
            assert_eq!(
                advanced,
                Err("agent_recovery_accounts_exhausted"),
                "{key}: {attempt:?}"
            );
            assert_eq!(attempt.target(), None, "{key}");
            assert_eq!(hmux.requests().len(), 1, "{key}: the source keeps running");
            assert!(prompts.requests().is_empty(), "{key}");
            continue;
        }
        assert!(advanced.unwrap().owns(), "{key}: {attempt:?}");
        assert_eq!(attempt.target(), Some(&accounts[1]), "{key}");
        let selection = state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            selection.execution_profile,
            accounts[1].execution_profile(),
            "{key}"
        );
        let requests = hmux.requests();
        assert_eq!(requests.len(), 2, "{key}");
        assert_eq!(
            requests[1].provider_conversation_ref.as_deref(),
            Some(CONVERSATION),
            "{key}: the next account resumes the same conversation"
        );
        let target = current_generation(&state, &agent_id).await;
        state_reporter::report_conversation(
            &hmux,
            &target,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
            Some(CONVERSATION),
        );
        assert!(
            agent_recovery::advance(&state, &agent_id)
                .await
                .unwrap()
                .owns(),
            "{key}"
        );
        let typed = prompts.requests();
        assert_eq!(typed.len(), 1, "{key}");
        assert_eq!(typed[0].session, target, "{key}");
        assert!(
            typed[0].handoff.starts_with(
                "Your previous turn stopped at a usage limit. Dure moved this conversation from \
                 account \"account-a\" (organization \"workspace-account-a\") to account \
                 \"account-b\" (organization \"workspace-account-b\")"
            ),
            "{key}: {}",
            typed[0].handoff
        );
        agent_runtime_close_apply::apply(
            &state,
            &format!("close-{key}"),
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id,
            },
        )
        .await
        .unwrap();
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_sign_in_gate_switches_account_and_continues_uses_real_hmux() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        prompts,
    } = native_recovery("native-sign-in").await;
    let original = hmux.session(&source);
    // A question is a person's to answer; recovery leaves it alone.
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    assert!(
        !agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert!(hmux.session(&source).same_generation(&original));

    // Clients learn before any sign-out that recovery would move one in
    // this terminal, so they need not call a person for it.
    assert_eq!(
        signed_out_switches(&state).await,
        json!([{ "agentId": agent_id, "terminalEpoch": source.terminal_epoch }])
    );

    // The sign-in expired: the same conversation moves to the next account,
    // and the login it left is set aside as signed out for every Agent.
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    state_reporter::report_sign_in_gate(&hmux, &source);
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.execution_profile, accounts[1].execution_profile());
    let requests = hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION),
        "the next account resumes the same conversation"
    );
    RealHmux::assert_exited(&original).await;
    let signed_out = state
        .store
        .provider_recovery_signed_out(&accounts[0].profile.provider_id)
        .await
        .unwrap();
    assert_eq!(
        signed_out
            .iter()
            .map(|login| &login.profile)
            .collect::<Vec<_>>(),
        vec![&accounts[0].profile]
    );

    // Once the resumed conversation waits, it gets one prompt naming why.
    let target = current_generation(&state, &agent_id).await;
    assert_eq!(
        signed_out_switches(&state).await,
        json!([{ "agentId": agent_id, "terminalEpoch": target.terminal_epoch }]),
        "the move stays listed in the terminal it continues in"
    );
    state_reporter::report_conversation(
        &hmux,
        &target,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    let typed = prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session, target);
    assert!(
        typed[0].handoff.starts_with(&format!(
            "Your previous turn stopped because this account's sign-in expired. Dure moved \
             this conversation from account \"account-a\" (organization \
             \"workspace-account-a\") to account \"account-b\" (organization \
             \"workspace-account-b\"); continue where you left off. {} \
             The restart was asked for at ",
            agent_recovery::ACCOUNT_MOVE_ENDED
        )),
        "{}",
        typed[0].handoff
    );
    assert!(
        typed[0].handoff.ends_with(&format!(
            " later: a cron job due in between may not have fired.{NONE_RUNS}"
        )),
        "{}",
        typed[0].handoff
    );
    agent_runtime_close_apply::apply(
        &state,
        "close-native-sign-in-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// A provider that keeps a server running in a process session of its own, as
/// a script started in the background, and a helper in the provider's.
#[cfg(unix)]
const PROVIDER_WITH_A_SERVER: &str = r#"#!/bin/sh
folder="${0%/*}"
if [ ! -f "$folder/server.pid" ]; then
    perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' sleep 631 &
    echo "$!" > "$folder/server.next"
    sleep 632 &
    echo "$!" > "$folder/helper.pid"
    mv "$folder/server.next" "$folder/server.pid"
fi
exec sleep 300
"#;

/// Recovery's own move, through the real stop of a real Host, leaves the
/// server its provider had started running, and the new session is told of it
/// by process ID and program, not of the helper that ended with the provider
/// (#4681).
// It ends the server its provider left with a Unix signal.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_limit_move_names_the_server_the_stopped_session_left_uses_real_hmux() {
    /// Ends the server this test's provider started, also when it fails.
    struct Ends(hmux_client::ProcessDescriptor);
    impl Drop for Ends {
        fn drop(&mut self) {
            let pid = libc::pid_t::try_from(self.0.process_id).unwrap();
            // SAFETY: `kill` takes no pointers, and this test recorded the
            // server its own provider started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }

    let NativeRecovery {
        hmux,
        mut state,
        agent_id,
        source,
        prompts,
        ..
    } = native_recovery_running("left-server", Adopted::WithItsLogin, PROVIDER_WITH_A_SERVER).await;
    let recorded = |name: &str| {
        let path = hmux.root.join(name);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !path.exists() {
            assert!(std::time::Instant::now() < deadline, "no {name}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let pid = fs::read_to_string(path).unwrap().trim().parse().unwrap();
        hmux_client::exact_local_process_generation(pid).unwrap()
    };
    let server = Ends(recorded("server.pid"));
    let helper = recorded("helper.pid");
    let runs = |process: &hmux_client::ProcessDescriptor| {
        hmux_client::probe_local_process_generation(process).unwrap()
            == hmux_client::LocalProcessGenerationStatus::Live
    };
    assert!(runs(&server.0) && runs(&helper));
    let original = hmux.session(&source);

    // A Chat's process is found through the Host of its live generation.
    let (chat, _) = super::super::child_result_delivery_tests::chat_agent(
        &state,
        "left-server-chat",
        "Chat",
        "chat-conversation",
        "chat-interaction",
    )
    .await;
    let binding = chat.binding;
    let mut chats = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    chats
        .register(
            binding.provider_id.clone(),
            Arc::new(HostingChatRuntime {
                session: source.clone(),
                binding: binding.clone(),
                recorded_relay: None,
                activity: ProviderActivity::Unreported,
            }),
        )
        .unwrap();
    let kept = std::mem::replace(&mut state.structured_runtimes, Arc::new(chats));
    assert_eq!(
        crate::agent_runtime_transition_apply::left_work::chat_process(&state, &binding).await,
        Some(original.provider_process.process_id)
    );
    state.structured_runtimes = kept;

    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    RealHmux::assert_exited(&original).await;
    assert!(runs(&server.0), "nothing stops the server");
    assert!(!runs(&helper), "the helper ends with its provider");

    let target = current_generation(&state, &agent_id).await;
    state_reporter::report_conversation(
        &hmux,
        &target,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    let told = prompts.requests();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].session, target);
    let (_, left) = told[0]
        .handoff
        .split_once("stopped none of them: ")
        .unwrap_or_else(|| panic!("{}", told[0].handoff));
    let (named, _) = left.split_once(". ").unwrap();
    let server_id = format!(" ({})", server.0.process_id);
    assert!(named.ends_with(&server_id), "{named}");
    assert!(runs(&server.0));
    agent_runtime_close_apply::apply(
        &state,
        "close-left-server-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// Claude names no limit while its own limit dialog is open, nor when only
/// a subagent's turn failed; here the provider waits at a dialog and its
/// Host types nothing. This host's reading of the account says it is used
/// up all the same, so a person's switch goes at once past the dialog, as at
/// a typed limit: the real stop ends the session unfenced, the chosen
/// account resumes the conversation, and the new session goes on with the
/// turn (#2662).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_account_switch_at_a_used_up_account_goes_past_its_dialog_uses_real_hmux() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        prompts,
    } = native_recovery("used-up-dialog").await;
    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(accounts[1].execution_profile()),
        target_launch_selection: None,
        target_provider_id: None,
    };
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    // Without a reading that says the account is used up, the dialog is a
    // person's to answer.
    let error = agent_runtime_transition_apply::apply(&state, "dialog-switch", body.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_busy", "{error:?}");
    assert_eq!(hmux.requests().len(), 1);

    record_full_window(&state, now_ms().unwrap() + 3 * 60 * 60 * 1000);
    let original = hmux.session(&source);
    let receipt = agent_runtime_transition_apply::apply(&state, "used-up-switch", body)
        .await
        .unwrap();
    let projection = serde_json::to_value(&receipt).unwrap();
    assert_eq!(projection["selectionRevision"], 2, "{projection}");
    assert_eq!(projection["providerConversationRef"], CONVERSATION);
    assert_eq!(
        projection["continuesTurnStoppedBy"], "usage_limit",
        "{projection}"
    );
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.execution_profile, accounts[1].execution_profile());
    let requests = hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION),
        "the chosen account resumes the same conversation"
    );
    RealHmux::assert_exited(&original).await;
    let told = prompts.requests();
    assert_eq!(told.len(), 1);
    assert_ne!(told[0].session, source);
    assert!(
        told[0].handoff.contains(&format!(
            "as requested; continue where you left off. {} The restart was asked for at ",
            agent_recovery::ACCOUNT_MOVE_ENDED
        )),
        "{}",
        told[0].handoff
    );
    assert!(
        told[0].handoff.ends_with(&format!(
            " later: a cron job due in between may not have fired.{NONE_RUNS}"
        )),
        "{}",
        told[0].handoff
    );
    agent_runtime_close_apply::apply(
        &state,
        "close-used-up-dialog-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// The Work detail's account switch on a signed-out terminal agent: the
/// default Preserve switch is refused while the provider asks a question, and
/// moves the same conversation to the chosen account once it is stopped at
/// its sign-in.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_account_switch_moves_a_signed_out_agent_uses_real_hmux() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        ..
    } = native_recovery("manual-sign-in").await;
    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(accounts[1].execution_profile()),
        target_launch_selection: None,
        target_provider_id: None,
    };
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    let error = agent_runtime_transition_apply::apply(&state, "question-switch", body.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_busy", "{error:?}");
    assert_eq!(hmux.requests().len(), 1);

    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    state_reporter::report_sign_in_gate(&hmux, &source);
    let original = hmux.session(&source);
    let receipt = agent_runtime_transition_apply::apply(&state, "signed-out-switch", body)
        .await
        .unwrap();
    let projection = serde_json::to_value(&receipt).unwrap();
    assert_eq!(projection["selectionRevision"], 2, "{projection}");
    assert_eq!(projection["providerConversationRef"], CONVERSATION);
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.execution_profile, accounts[1].execution_profile());
    let requests = hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION),
        "the chosen account resumes the same conversation"
    );
    RealHmux::assert_exited(&original).await;
    agent_runtime_close_apply::apply(
        &state,
        "close-manual-sign-in-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// Moves every time the committed switch records this far into the past, as
/// if the person had left its runtime waiting that long.
async fn age_switch(hmux: &RealHmux, operation_id: &dure_app::OperationIdV1, by_ms: i64) {
    fn shift(value: &mut serde_json::Value, by_ms: i64) {
        match value {
            serde_json::Value::Object(fields) => {
                for (name, value) in fields {
                    // The fixture's own source is older than any clock.
                    match value
                        .as_i64()
                        .filter(|at| name.ends_with("AtMs") && *at > by_ms)
                    {
                        Some(at) => *value = json!(at - by_ms),
                        None => shift(value, by_ms),
                    }
                }
            }
            serde_json::Value::Array(values) => {
                values.iter_mut().for_each(|value| shift(value, by_ms));
            }
            _ => {}
        }
    }
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(hmux.root.join("domain.sqlite")),
    )
    .await
    .unwrap();
    let record: String = sqlx::query_scalar(
        "SELECT record_json FROM agent_runtime_transitions WHERE operation_id = ?1",
    )
    .bind(operation_id.as_str())
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut record = serde_json::from_str(&record).unwrap();
    shift(&mut record, by_ms);
    sqlx::query(
        "UPDATE agent_runtime_transitions SET created_at_ms = created_at_ms - ?1, \
         updated_at_ms = updated_at_ms - ?1, record_json = ?2 WHERE operation_id = ?3",
    )
    .bind(by_ms)
    .bind(record.to_string())
    .bind(operation_id.as_str())
    .execute(&pool)
    .await
    .unwrap();
}

/// An Agent recovery moved to account B, whose provider then stopped at a
/// dialog of its own, such as who continues a conversation of another account.
struct AskedAfterMove {
    recovery: NativeRecovery,
    target: WorkflowSessionGenerationV1,
    attempt_id: String,
}

impl AskedAfterMove {
    /// The question stands since `asked_ms` ago, and recovery looked at it.
    async fn new(key: &str, asked_ms: i64) -> Self {
        let recovery = native_recovery(key).await;
        let NativeRecovery {
            hmux,
            state,
            agent_id,
            source,
            ..
        } = &recovery;
        state_reporter::report_turn_failure(hmux, source, Some(AgentTurnFailure::RateLimit));
        assert!(advance(state, agent_id).await);
        let selection = state
            .store
            .agent_runtime_selection(agent_id)
            .await
            .unwrap()
            .unwrap();
        let operation_id = selection.selected_by_operation_id.unwrap();
        let attempt = state
            .store
            .prepare_agent_recovery(agent_id, now_ms().unwrap(), None)
            .await
            .unwrap()
            .unwrap();
        let asked = Self {
            target: current_generation(state, agent_id).await,
            attempt_id: attempt.attempt_id().to_owned(),
            recovery,
        };
        asked.report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::InputRequired,
            false,
        );
        age_switch(&asked.recovery.hmux, &operation_id, asked_ms).await;
        assert!(
            asked.advance().await,
            "recovery keeps the continuation while a person has not answered"
        );
        assert!(asked.recovery.prompts.requests().is_empty());
        asked
    }

    fn report(
        &self,
        activity: AgentRuntimeActivity,
        attention: AgentRuntimeAttention,
        completed: bool,
    ) {
        state_reporter::report_conversation(
            &self.recovery.hmux,
            &self.target,
            activity,
            attention,
            completed,
            Some(CONVERSATION),
        );
    }

    /// The provider goes past its question and rests at its prompt, after a
    /// whole turn when one `completed`.
    fn leave_the_question(&self, completed: bool) {
        self.report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        self.report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            completed,
        );
    }

    async fn advance(&self) -> bool {
        advance(&self.recovery.state, &self.recovery.agent_id).await
    }

    /// The Agents one scan wakes the owner for.
    async fn scan(&self) -> Vec<AgentIdV1> {
        let (wake, mut woken) = tokio::sync::mpsc::unbounded_channel();
        agent_recovery::scan(&self.recovery.state, &wake, &mut Default::default())
            .await
            .unwrap();
        std::iter::from_fn(|| woken.try_recv().ok()).collect()
    }

    async fn close(self, key: &str) {
        agent_runtime_close_apply::apply(
            &self.recovery.state,
            key,
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id: self.recovery.agent_id,
            },
        )
        .await
        .unwrap();
    }
}

/// Whether recovery still owns the Agent's next turn after one step.
async fn advance(state: &ServiceState, agent_id: &AgentIdV1) -> bool {
    agent_recovery::advance(state, agent_id)
        .await
        .unwrap()
        .owns()
}

const TEN_MINUTES_MS: i64 = 10 * 60 * 1000;

/// A question on the next account is a wait for a person, not a runtime that
/// failed to start. While it stands the owner sleeps, and the answer wakes it.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn an_unanswered_question_after_a_move_wakes_recovery_once_answered_uses_real_hmux() {
    let asked = AskedAfterMove::new("native-dialog", TEN_MINUTES_MS).await;
    assert_eq!(
        asked.scan().await,
        Vec::<AgentIdV1>::new(),
        "an unchanged question wakes nobody"
    );
    // The answer takes the provider past its question, to its prompt.
    asked.leave_the_question(false);
    assert_eq!(asked.scan().await, vec![asked.recovery.agent_id.clone()]);
    assert!(asked.advance().await);
    assert_eq!(asked.recovery.prompts.requests().len(), 1);
    assert_eq!(
        recovery_rows(&asked.recovery.state, &asked.recovery.agent_id).await,
        0
    );
    asked.close("close-native-dialog-fixture").await;
}

/// A long wait outlives a Host that does not answer one look.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_failed_look_at_the_host_keeps_the_continuation_uses_real_hmux() {
    let mut asked = AskedAfterMove::new("native-unseen", TEN_MINUTES_MS).await;
    let hmux_identity = asked.recovery.state.hmux_identity.clone();
    asked.recovery.state.hmux_identity.executable_path = "/unavailable/hmux".into();
    assert!(asked.advance().await);
    asked.recovery.state.hmux_identity = hmux_identity;
    asked.leave_the_question(false);
    assert!(asked.advance().await);
    assert_eq!(asked.recovery.prompts.requests().len(), 1);
    asked.close("close-native-unseen-fixture").await;
}

/// A person who answered and finished a turn between two looks continued the
/// conversation, though the Host shows it at rest again. That holds right
/// after the switch as well as long after it.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_turn_after_the_answer_supersedes_the_continuation_uses_real_hmux() {
    for (key, asked_ms) in [
        ("native-went-on", 0),
        ("native-went-on-later", TEN_MINUTES_MS),
    ] {
        let asked = AskedAfterMove::new(key, asked_ms).await;
        asked.leave_the_question(true);
        assert!(!asked.advance().await, "{key}");
        assert_eq!(asked.recovery.prompts.requests().len(), 0, "{key}");
        assert_eq!(
            native_attempt(&asked.recovery.state, &asked.attempt_id)
                .await
                .stopped,
            Some(AgentRecoveryStopV1::Superseded),
            "{key}"
        );
        asked.close(&format!("close-{key}-fixture")).await;
    }
}

/// A person who typed right after the switch continued the conversation, even
/// when their turn ends while the runtime could still be starting. A turn
/// nobody saw begin is the provider's own, and the continuation still goes out.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_turn_seen_running_after_a_move_supersedes_the_continuation_uses_real_hmux() {
    for (key, seen, prompts) in [("native-typed", true, 0), ("native-own-turn", false, 1)] {
        let recovery = native_recovery(key).await;
        let NativeRecovery {
            hmux,
            state,
            agent_id,
            source,
            ..
        } = &recovery;
        state_reporter::report_turn_failure(hmux, source, Some(AgentTurnFailure::RateLimit));
        assert!(advance(state, agent_id).await);
        let target = current_generation(state, agent_id).await;
        let report = |activity, completed| {
            state_reporter::report_conversation(
                hmux,
                &target,
                activity,
                AgentRuntimeAttention::None,
                completed,
                Some(CONVERSATION),
            );
        };
        report(AgentRuntimeActivity::Working, false);
        if seen {
            assert!(advance(state, agent_id).await, "{key}");
        }
        report(AgentRuntimeActivity::Waiting, true);
        advance(state, agent_id).await;
        assert_eq!(recovery.prompts.requests().len(), prompts, "{key}");
        assert_eq!(recovery_rows(state, agent_id).await, 0, "{key}");
        agent_runtime_close_apply::apply(
            state,
            &format!("close-{key}-fixture"),
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
            },
        )
        .await
        .unwrap();
    }
}

async fn a_person_who_resumed_first_supersedes_the_attempt() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        ..
    } = native_recovery("native-resumed").await;
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    let observed = hmux_client::LocalSessionCatalog::new(&hmux.discovery)
        .find(&hmux_client::SessionSelector::new(
            &source.session_id,
            Some(source.workspace_id.clone()),
        ))
        .unwrap();
    // An earlier wake recorded the attempt and stopped before switching.
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: source.terminal_epoch.clone(),
        attention_id: crate::query_hmux_for_runtime_transition(
            &state.hmux_identity,
            &source.session_id,
            &source.workspace_id,
            &crate::HmuxStopFence {
                runner_principal: source.runner_principal.clone(),
                runner_instance: source.runner_instance.clone(),
                channel_epoch: source.channel_epoch.clone(),
                host_instance_id: source.host_instance_id.clone(),
                terminal_epoch: source.terminal_epoch.clone(),
            },
        )
        .await
        .unwrap()
        .attention_id()
        .unwrap()
        .to_owned(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now_ms().unwrap(),
        turn_completed_count: None,
        limit_resets_at_ms: None,
        source_credential_generation: None,
        go_on_window: None,
    };
    let Some(AgentRecoveryAttemptV1::Native(prepared)) = state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), Some((&failure).into()))
        .await
        .unwrap()
    else {
        panic!("the settled limit failure prepares a native attempt");
    };
    // Then the person resumed the conversation in the terminal. Nothing
    // switches under their turn, and its end decides.
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(
        native_attempt(&state, &prepared.attempt_id).await.stopped,
        None
    );
    assert_eq!(hmux.requests().len(), 1, "no account switch started");
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    assert!(
        !agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(
        native_attempt(&state, &prepared.attempt_id).await.stopped,
        Some(AgentRecoveryStopV1::Superseded)
    );
    assert_eq!(hmux.requests().len(), 1, "no account switch started");
    assert!(hmux.session(&source).same_generation(&observed));
    assert_eq!(
        inspect(&state, &agent_id).await["receipt"]["selectionRevision"],
        1
    );
    agent_runtime_close_apply::apply(
        &state,
        "close-native-resumed-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// A target refused for a reason every account would meet is not that
/// account's fault. Here another live session still holds the conversation's
/// writer claim, so resuming it on the next account is refused with a writer
/// conflict: recovery stops with that code and leaves the next account
/// usable for a later attempt. Only the source's own login, which is never a
/// target, is set aside.
async fn a_writer_conflict_stops_recovery_without_setting_accounts_aside() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        accounts,
        prompts,
    } = native_recovery("native-writer-conflict").await;
    let holder =
        continue_into_a_held_conversation(&state, &hmux, &source, "native-writer-conflict-holder")
            .await;
    let held = hmux.session(&holder);
    let original = hmux.session(&source);
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
    assert_eq!(
        agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_failed")
    );
    let attempts = state
        .store
        .agent_recovery_attempts(&agent_id)
        .await
        .unwrap();
    let [AgentRecoveryAttemptV1::Native(attempt)] = attempts.as_slice() else {
        panic!("expected one native attempt, got {attempts:?}");
    };
    assert_eq!(
        attempt.stopped,
        Some(AgentRecoveryStopV1::Failed {
            code: hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE.into()
        })
    );
    assert_eq!(attempt.unusable_targets, vec![accounts[0].profile.clone()]);
    assert!(prompts.requests().is_empty());
    // The stopped attempt owns nothing and launches nothing more.
    let launched = hmux.requests().len();
    // The retained source still reports this failure, so replay returns
    // the stopped attempt's failure too.
    assert_eq!(
        agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_failed")
    );
    assert_eq!(hmux.requests().len(), launched);
    assert!(
        !agent_recovery::owns_unfinished_attempt(&state, &agent_id)
            .await
            .unwrap(),
        "stopped recovery owns no unfinished work"
    );
    assert!(prompts.requests().is_empty());
    assert_eq!(
        native_attempt(&state, &attempt.attempt_id).await.stopped,
        attempt.stopped,
        "re-driving recovery keeps the specific refusal"
    );
    // Recovery stopped nothing it does not own: the writer keeps running.
    assert!(hmux.session(&holder).same_generation(&held));
    // Handoff refuses the switch before the source stops, too.
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(
        hmux.session(&source).lifecycle,
        hmux_client::SessionLifecycle::Ready
    );
}

/// When the backend's inbox wake asks the Host to hold its prompt: only
/// while the Host shows a typed limit and the app's latest usage reading
/// found that login's window used up, until that window resets. It reads no
/// recovery policy, so an Agent without recovery is held the same way.
async fn wake_hold_until(
    state: &ServiceState,
    source: &WorkflowSessionGenerationV1,
) -> Option<i64> {
    crate::interaction_wake::recorded_limit_reset(
        state,
        &RuntimeKindIdV1::new("runtime.hmux").unwrap(),
        source,
        &host(state, source).await,
    )
    .await
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn an_inbox_wake_is_held_only_until_a_recorded_reset_uses_real_hmux() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        ..
    } = native_recovery("wake-hold").await;
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
    assert_eq!(
        wake_hold_until(&state, &source).await,
        None,
        "a limit without a usage reading holds nothing"
    );
    let reset_at_ms = (now_ms().unwrap() / 1000 + 60 * 60) * 1000;
    record_full_window(&state, reset_at_ms);
    assert_eq!(wake_hold_until(&state, &source).await, Some(reset_at_ms));
    record_full_window(&state, (now_ms().unwrap() / 1000 - 60) * 1000);
    assert_eq!(
        wake_hold_until(&state, &source).await,
        None,
        "a reset that has passed holds nothing"
    );
    record_full_window(&state, reset_at_ms);
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::ProviderError));
    assert_eq!(
        wake_hold_until(&state, &source).await,
        None,
        "a turn that failed for another reason holds nothing"
    );
    agent_runtime_close_apply::apply(
        &state,
        "close-wake-hold-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_usage_limit_continues_after_the_reset_uses_real_hmux() {
    a_limit_with_a_recorded_reset_waits_for_it_without_typing().await;
    a_passed_reset_continues_in_the_same_terminal_once().await;
}

async fn a_limit_with_a_recorded_reset_waits_for_it_without_typing() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        prompts,
        ..
    } = native_recovery("native-reset-wait").await;
    continue_after_reset_only(&state, "native-reset-wait").await;
    let reset_at_ms = (now_ms().unwrap() / 1000 + 60 * 60) * 1000;
    record_full_window(&state, reset_at_ms);
    let original = hmux.session(&source);
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    let hold = agent_recovery::advance(&state, &agent_id).await.unwrap();
    let agent_recovery::AgentRecoveryHoldV1::WaitsUntil(resume_at_ms) = hold else {
        panic!("expected a wait for the recorded reset: {hold:?}");
    };
    assert!(
        (reset_at_ms + 60_000..=reset_at_ms + 180_000).contains(&resume_at_ms),
        "{resume_at_ms} vs {reset_at_ms}"
    );
    // Waiting types nothing and leaves the terminal and its account alone.
    assert!(prompts.requests().is_empty());
    assert_eq!(hmux.requests().len(), 1);
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(recovery_rows(&state, &agent_id).await, 1);
    assert_eq!(
        agent_recovery::advance(&state, &agent_id).await,
        Ok(agent_recovery::AgentRecoveryHoldV1::WaitsUntil(
            resume_at_ms
        ))
    );
    // A person who answers in the terminal takes over the wait once their
    // turn ends. While it runs, the wait stands.
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    assert_eq!(
        agent_recovery::advance(&state, &agent_id).await,
        Ok(agent_recovery::AgentRecoveryHoldV1::WaitsUntil(
            resume_at_ms
        ))
    );
    assert_eq!(recovery_rows(&state, &agent_id).await, 1);
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    assert!(
        !agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(recovery_rows(&state, &agent_id).await, 0);
    assert!(prompts.requests().is_empty());
    agent_runtime_close_apply::apply(
        &state,
        "close-native-reset-wait-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// While Claude Code waits at its limit, its cron jobs go on firing. It takes
/// each prompt up and drops it (#2463), which reads as a turn until the Host
/// shows the same stop again. A look at the Host in between leaves the wait
/// to that turn's end, and the wait outlives the prompt (#2466).
// Its provider reads its states from a Unix named pipe.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_prompt_dropped_at_the_limit_keeps_the_wait_uses_real_hmux() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        prompts,
        ..
    } = native_recovery_reporting_status("native-dropped-prompt").await;
    continue_after_reset_only(&state, "native-dropped-prompt").await;
    record_full_window(&state, (now_ms().unwrap() / 1000 + 60 * 60) * 1000);
    program_reports(&hmux, &source, hmux_client::ProgramStatusState::Error);
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    let stop = host(&state, &source)
        .await
        .attention_id()
        .unwrap()
        .to_owned();
    let hold = agent_recovery::advance(&state, &agent_id).await.unwrap();
    assert!(
        matches!(hold, agent_recovery::AgentRecoveryHoldV1::WaitsUntil(_)),
        "{hold:?}"
    );

    // A cron job fires, and Claude Code takes its prompt up.
    program_reports(&hmux, &source, hmux_client::ProgramStatusState::Working);
    state_reporter::report_prompt_taken_up(&hmux, &source, 1, "cron-1");
    assert!(host(&state, &source).await.is_agent_working());
    assert_eq!(agent_recovery::advance(&state, &agent_id).await, Ok(hold));
    assert_eq!(recovery_rows(&state, &agent_id).await, 1);

    // It drops the prompt and shows its error again, and the Host stands at
    // the same stop.
    program_reports(&hmux, &source, hmux_client::ProgramStatusState::Error);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let shown = host(&state, &source).await;
        if shown.settled_turn_failure().is_some() {
            assert_eq!(shown.attention_id(), Some(stop.as_str()));
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the Host never stood at the stop again"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(agent_recovery::advance(&state, &agent_id).await, Ok(hold));
    assert_eq!(recovery_rows(&state, &agent_id).await, 1);
    assert!(prompts.requests().is_empty());
    agent_runtime_close_apply::apply(
        &state,
        "close-native-dropped-prompt-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

async fn a_passed_reset_continues_in_the_same_terminal_once() {
    let NativeRecovery {
        hmux,
        state,
        agent_id,
        source,
        prompts,
        ..
    } = native_recovery("native-reset-due").await;
    continue_after_reset_only(&state, "native-reset-due").await;
    let original = hmux.session(&source);
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    let shown = host(&state, &source).await;
    // An earlier wake recorded this failure with the reset its login's
    // provider reported, which has passed since.
    let now = now_ms().unwrap();
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: source.terminal_epoch.clone(),
        attention_id: shown.attention_id().unwrap().to_owned(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now - 30 * 60 * 1000,
        turn_completed_count: shown.turn_completed_count(),
        limit_resets_at_ms: Some(now - 10 * 60 * 1000),
        source_credential_generation: None,
        go_on_window: None,
    };
    let Some(AgentRecoveryAttemptV1::Native(waiting)) = state
        .store
        .prepare_agent_recovery(&agent_id, failure.observed_at_ms, Some((&failure).into()))
        .await
        .unwrap()
    else {
        panic!("the limit failure prepares a native attempt");
    };
    assert_eq!(waiting.target, None);
    assert_eq!(waiting.stopped, None);
    assert!(waiting.resume_at_ms.is_some_and(|at| at <= now));

    // Due: the same terminal gets one prompt and keeps its account.
    assert!(
        agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    let attempt = native_attempt(&state, &waiting.attempt_id).await;
    assert!(
        matches!(
            attempt.continuation,
            AgentNativeRecoveryContinuationV1::Delivered { .. }
        ),
        "the continuation was not delivered: {attempt:?}"
    );
    let typed = prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session, source);
    assert_eq!(
        typed[0].delivery_idempotency_key,
        format!("recovery:{}", attempt.attempt_id)
    );
    assert_eq!(
        typed[0].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::ExistingConversation {
            provider_conversation_id: CONVERSATION.into(),
        }
    );
    assert_eq!(
        typed[0].handoff,
        "Your previous turn stopped at a usage limit, which has now reset; continue where you \
         left off."
    );
    assert_eq!(hmux.requests().len(), 1, "no account switch started");
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(
        inspect(&state, &agent_id).await["receipt"]["selectionRevision"],
        1
    );

    // Still limited: the continued turn fails again before any turn
    // completes. The owner reads the login's recorded reset and still stops
    // for a person instead of waiting twice.
    let reset_at_ms = (now / 1000 + 60 * 60) * 1000;
    record_full_window(&state, reset_at_ms);
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    assert_eq!(
        agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_accounts_exhausted")
    );
    let shown = host(&state, &source).await;
    assert_ne!(shown.attention_id(), Some(failure.attention_id.as_str()));
    let Some(AgentRecoveryAttemptV1::Native(again)) = state
        .store
        .prepare_agent_recovery(
            &agent_id,
            now_ms().unwrap(),
            Some(
                (&AgentNativeTurnFailureV1 {
                    attention_id: shown.attention_id().unwrap().to_owned(),
                    ..failure
                })
                    .into(),
            ),
        )
        .await
        .unwrap()
    else {
        panic!("the second failure keeps its attempt");
    };
    assert_ne!(again.attempt_id, waiting.attempt_id);
    assert_eq!(again.stopped, Some(AgentRecoveryStopV1::Exhausted));
    assert_eq!(again.resume_at_ms, None);
    assert_eq!(again.native_failure.limit_resets_at_ms, Some(reset_at_ms));
    assert_eq!(prompts.requests().len(), 1);
    agent_runtime_close_apply::apply(
        &state,
        "close-native-reset-due-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// A Claude terminal Agent whose attempt waits for the reset of the limit it
/// stopped at.
pub(super) struct ClaudeAtALimit {
    pub(super) hmux: RealHmux,
    pub(super) state: ServiceState,
    pub(super) agent_id: AgentIdV1,
    pub(super) source: WorkflowSessionGenerationV1,
    prompts: FakePromptDeliverer,
    waiting: dure_app::AgentNativeRecoveryRecordV1,
    /// The profile directory of its account.
    account: PathBuf,
}

impl ClaudeAtALimit {
    /// Writes the conversation's records, one line each.
    pub(super) fn write_records(&self, records: &[serde_json::Value]) {
        let project = self.account.join("projects").join("-work-project");
        fs::create_dir_all(&project).unwrap();
        let lines: String = records.iter().map(|record| format!("{record}\n")).collect();
        fs::write(project.join(format!("{CONVERSATION}.jsonl")), lines).unwrap();
    }

    /// Has Dure prepare the account's folder, as the launch of a session on
    /// it does. The folder then links the conversations the accounts share,
    /// which is where the records written after this go.
    pub(super) async fn prepare_account(&self) {
        let selection = self
            .state
            .store
            .agent_runtime_selection(&self.agent_id)
            .await
            .unwrap()
            .unwrap();
        self.state
            .credential_profiles
            .prepare_for_launch(&selection.provider_id, &selection.execution_profile)
            .await
            .unwrap();
        let shared = fs::read_link(self.account.join("projects"))
            .expect("a prepared account folder links the shared conversations");
        fs::create_dir_all(shared).unwrap();
    }

    /// Removes the conversation's records.
    pub(super) fn remove_records(&self) {
        let project = self.account.join("projects").join("-work-project");
        fs::remove_file(project.join(format!("{CONVERSATION}.jsonl"))).unwrap();
    }

    /// Turns account switching on, with one more account to move to.
    async fn add_an_account(&self, key: &str) {
        let directory = self.account.with_file_name("claude-other");
        dure_private_files::create_private_folders(&directory).unwrap();
        self.state
            .credential_profiles
            .register(
                provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                    schema_version: 1,
                    provider_id: "claude".into(),
                    reference_id: "other".into(),
                    profile_directory_name: "claude-other".into(),
                },
            )
            .await
            .unwrap();
        let provider_id = ProviderIdV1::new("claude").unwrap();
        let accounts = self
            .state
            .store
            .provider_credential_profiles(&provider_id)
            .await
            .unwrap()
            .into_iter()
            .map(|profile| ProviderRecoveryAccountV1 {
                name: profile.reference_id.clone(),
                profile,
            })
            .collect();
        self.state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id,
                    expected_revision: 1,
                    idempotency_key: format!("{key}-switching"),
                    enabled: true,
                    accounts,
                    continue_after_reset: true,
                    groups: Vec::new(),
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                now_ms().unwrap(),
            )
            .await
            .unwrap();
    }

    pub(super) async fn close(&self, key: &str) {
        agent_runtime_close_apply::apply(
            &self.state,
            &format!("close-{key}-fixture"),
            agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id: self.agent_id.clone(),
            },
        )
        .await
        .unwrap();
    }
}

pub(super) fn iso_now() -> String {
    iso_ms(u64::try_from(now_ms().unwrap()).unwrap())
}

/// A Claude terminal that stopped at a limit whose reset is `resets_in_ms` from
/// now.
pub(super) async fn claude_at_a_limit(key: &str, resets_in_ms: i64) -> ClaudeAtALimit {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let executable = root.path().join("claude-fixture");
    write_fixture_executable(&executable, "#!/bin/sh\nexec sleep 300\n");
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        executable.to_str().unwrap(),
        false,
    ));
    let accounts = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("accounts");
    let account = accounts.join("claude-account");
    dure_private_files::create_private_folders(&account).unwrap();
    let provider_id = ProviderIdV1::new("claude").unwrap();
    let profile = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "account".into(),
                profile_directory_name: "claude-account".into(),
            },
        )
        .await
        .unwrap();
    let hmux = RealHmux::install(root, &mut state);
    let prompts = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let agent_id = AgentIdV1::new(format!("{key}-agent")).unwrap();
    let source = launch_provider(
        &state,
        &hmux,
        &format!("{key}-source"),
        "claude",
        Some(CONVERSATION),
    )
    .await;
    bind_source_profile(
        &state,
        &agent_id,
        &source,
        Some(CONVERSATION),
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "account".into(),
            credential_generation: Some(profile.credential_generation),
        },
    )
    .await;
    let now = now_ms().unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id,
                expected_revision: 0,
                idempotency_key: format!("{key}-policy"),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: true,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            now - 60 * 60 * 1000,
        )
        .await
        .unwrap();
    state_reporter::report_conversation(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
        Some(CONVERSATION),
    );
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::UsageLimit));
    let shown = host(&state, &source).await;
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: source.terminal_epoch.clone(),
        attention_id: shown.attention_id().unwrap().to_owned(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now - 30 * 60 * 1000,
        turn_completed_count: shown.turn_completed_count(),
        limit_resets_at_ms: Some(now + resets_in_ms),
        source_credential_generation: None,
        go_on_window: None,
    };
    let Some(AgentRecoveryAttemptV1::Native(waiting)) = state
        .store
        .prepare_agent_recovery(&agent_id, failure.observed_at_ms, Some((&failure).into()))
        .await
        .unwrap()
    else {
        panic!("the limit failure prepares a native attempt");
    };
    assert_eq!(waiting.stopped, None);
    ClaudeAtALimit {
        hmux,
        state,
        agent_id,
        source,
        prompts,
        waiting: *waiting,
        account,
    }
}

/// A Claude terminal that stopped at a limit whose reset is `resets_in_ms` from
/// now, and then ran a turn of `origin` to its end while cron jobs stay
/// scheduled. What the owner holds then, its attempt, and what it typed.
async fn a_turn_after_the_limit(
    key: &str,
    origin: &str,
    resets_in_ms: i64,
) -> (
    agent_recovery::AgentRecoveryHoldV1,
    dure_app::AgentNativeRecoveryRecordV1,
    Vec<String>,
) {
    let claude = claude_at_a_limit(key, resets_in_ms).await;
    claude.write_records(&[json!({"type": "user", "turnOrigin": origin,
        "timestamp": iso_now(),
        "message": {"role": "user", "content": "Check the deploy"}})]);
    state_reporter::report_only_scheduled_work(&claude.hmux, &claude.source);
    assert_eq!(
        host(&claude.state, &claude.source).await.attention_id(),
        None
    );

    let hold = agent_recovery::advance(&claude.state, &claude.agent_id)
        .await
        .unwrap();
    let attempt = native_attempt(&claude.state, &claude.waiting.attempt_id).await;
    claude.close(key).await;
    let typed = claude
        .prompts
        .requests()
        .into_iter()
        .map(|request| request.handoff)
        .collect();
    (hold, attempt, typed)
}

/// Once the limit reset, Claude Code runs a cron job's prompt as a real turn.
/// Its end leaves the interrupted task to recovery, while the end of a turn a
/// person started ends the wait (#2487).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_scheduled_turn_keeps_the_wait_a_persons_ends_it_uses_real_hmux() {
    const MINUTE_MS: i64 = 60 * 1000;
    let (hold, attempt, typed) =
        a_turn_after_the_limit("native-cron-due", "scheduled", -10 * MINUTE_MS).await;
    assert!(hold.owns(), "{attempt:?}");
    assert!(
        matches!(
            attempt.continuation,
            AgentNativeRecoveryContinuationV1::Delivered { .. }
        ),
        "{attempt:?}"
    );
    assert_eq!(typed.len(), 1);

    let (hold, attempt, typed) =
        a_turn_after_the_limit("native-cron-early", "scheduled", 10 * MINUTE_MS).await;
    assert_eq!(
        hold,
        agent_recovery::AgentRecoveryHoldV1::WaitsUntil(attempt.resume_at_ms.unwrap())
    );
    assert!(typed.is_empty());

    let (hold, attempt, typed) =
        a_turn_after_the_limit("native-person-due", "human", -10 * MINUTE_MS).await;
    assert!(!hold.owns());
    assert_eq!(attempt.stopped, Some(AgentRecoveryStopV1::Superseded));
    assert!(typed.is_empty());
}

/// A Claude terminal whose cron jobs stay scheduled was continued after a
/// reset, and then stopped at a limit that resets in an hour. `finished` says
/// whether the continued turn came to its end before that limit. With
/// `other_account`, recovery has one more account, which its usage reading
/// shows used up only once it was picked. What the owner makes of the second
/// limit, and that limit's reset.
async fn a_second_limit(
    key: &str,
    finished: bool,
    other_account: bool,
) -> (
    Result<agent_recovery::AgentRecoveryHoldV1, &'static str>,
    i64,
) {
    let claude = claude_at_a_limit(key, -10 * 60 * 1000).await;
    assert!(
        agent_recovery::advance(&claude.state, &claude.agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_eq!(claude.prompts.requests().len(), 1);
    let first = host(&claude.state, &claude.source).await;

    let continued = json!({"type": "user", "turnOrigin": "human", "timestamp": iso_now(),
        "message": {"role": "user", "content": "Continue where you left off."}});
    let end = json!({"type": "assistant", "timestamp": iso_now(),
        "message": {"role": "assistant", "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "The deploy is up."}]}});
    // What Claude Code writes when the limit refuses a turn.
    let refused = json!({"type": "assistant", "timestamp": iso_now(),
        "isApiErrorMessage": true, "error": "rate_limit",
        "message": {"role": "assistant", "model": "<synthetic>", "stop_reason": "stop_sequence",
            "content": [{"type": "text", "text": "You've hit your limit"}]}});
    if finished {
        claude.write_records(&[continued, end, refused]);
        state_reporter::report_only_scheduled_work(&claude.hmux, &claude.source);
    } else {
        claude.write_records(&[continued, refused]);
        state_reporter::report(
            &claude.hmux,
            &claude.source,
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
    }

    if other_account {
        claude.add_an_account(key).await;
    }
    let now_s = now_ms().unwrap() / 1000;
    let reset_s = now_s + 60 * 60;
    let usage = claude
        .state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .join("claude-usage-snapshots.json");
    let full = |account: &str| {
        json!({"credentialId": account, "capturedAt": now_s - 5, "attemptedAt": now_s - 5,
            "error": null, "windows": [{"id": "five_hour", "kind": "fiveHour", "model": null,
                "usedPercent": 100.0, "resetsAt": reset_s}]})
    };
    let check = json!({"schemaVersion": 1, "snapshots": [full("account"), full("other")]});
    crate::fixture_files::write_private(&usage, check.to_string());
    state_reporter::report_turn_failure(
        &claude.hmux,
        &claude.source,
        Some(AgentTurnFailure::UsageLimit),
    );
    let second = host(&claude.state, &claude.source).await;
    assert_ne!(second.attention_id(), first.attention_id());
    assert_eq!(
        second.turn_completed_count(),
        first.turn_completed_count(),
        "a turn that leaves cron jobs scheduled is not counted as completed"
    );
    let hold = agent_recovery::advance(&claude.state, &claude.agent_id).await;
    assert_eq!(claude.prompts.requests().len(), 1);
    let attempts = claude
        .state
        .store
        .agent_recovery_attempts(&claude.agent_id)
        .await
        .unwrap();
    let [AgentRecoveryAttemptV1::Native(latest)] = attempts
        .iter()
        .filter(|attempt| attempt.attempt_id() != claude.waiting.attempt_id)
        .collect::<Vec<_>>()[..]
    else {
        panic!("the second limit has its own native attempt: {attempts:?}");
    };
    assert_eq!(
        !latest.unusable_targets.is_empty() || !latest.other_organization_targets.is_empty(),
        other_account,
        "the other account was picked, and set aside: {latest:?}"
    );
    claude.close(key).await;
    (hold, reset_s * 1000)
}

/// While a cron job stays scheduled, the Host counts no turn as completed. A
/// turn the conversation finished since the last wait still makes the next
/// limit a new one, which waits for its own reset. Refused again with nothing
/// finished, the terminal waits for a person (#3611).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_limit_after_a_finished_turn_waits_with_a_cron_job_scheduled_uses_real_hmux() {
    for (key, other_account) in [("native-cron-again", false), ("native-cron-pool", true)] {
        let (hold, reset_at_ms) = a_second_limit(key, true, other_account).await;
        let Ok(agent_recovery::AgentRecoveryHoldV1::WaitsUntil(resume_at_ms)) = hold else {
            panic!("{key}: expected a wait for the second reset: {hold:?}");
        };
        assert!(
            (reset_at_ms + 60_000..=reset_at_ms + 180_000).contains(&resume_at_ms),
            "{key}: {resume_at_ms} vs {reset_at_ms}"
        );
    }

    let (hold, _) = a_second_limit("native-cron-refused", false, false).await;
    assert_eq!(hold, Err("agent_recovery_accounts_exhausted"));
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_preserve_switch_admits_a_settled_turn_failure_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 60\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    let agent_id = AgentIdV1::new("failed-turn-native-agent").unwrap();
    let source = launch(&state, &hmux, "failed-turn-native-source").await;
    bind_source(&state, &agent_id, &source).await;
    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-6-astra").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        target_provider_id: None,
    };
    state_reporter::report_conversation(
        &hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    // A turn that is still running keeps its session.
    let error = agent_runtime_transition_apply::apply(&state, "running-turn-switch", body.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_busy", "{error:?}");
    assert_eq!(hmux.requests().len(), 1);

    // Once it ended on an error, even one the provider did not name, the
    // same switch keeps the conversation.
    state_reporter::report_turn_failure(&hmux, &source, None);
    let original = hmux.session(&source);
    let receipt = agent_runtime_transition_apply::apply(&state, "failed-turn-switch", body)
        .await
        .unwrap();
    let projection = serde_json::to_value(&receipt).unwrap();
    assert_eq!(projection["selectionRevision"], 2);
    assert_eq!(projection["providerConversationRef"], CONVERSATION);
    assert_eq!(hmux.requests().len(), 2);
    RealHmux::assert_exited(&original).await;
    agent_runtime_close_apply::apply(
        &state,
        "close-failed-turn-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// A Claude session that only holds prompts scheduled to run later is
/// switched on request. Its new session starts with no prompt on its command
/// line, which Claude's launch refuses (#2431), and the notice of what
/// carried over is sent to that exact session as its first prompt. While
/// anything runs, the same switch is refused. A switch whose launch was
/// refused that way, as 0.2.138 refused it, resumes, and the resumed session
/// is told the same way.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn native_preserve_switch_goes_ahead_over_scheduled_prompts_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let arguments = root.path().join("provider-arguments");
    let executable = root.path().join("claude-fixture");
    write_fixture_executable(
        &executable,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}.new'\nmv '{0}.new' '{0}'\nexec sleep 60\n",
            arguments.display()
        ),
    );
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        executable.to_str().unwrap(),
        false,
    ));
    let hmux = RealHmux::install(root, &mut state);
    // The Host, its stop fence, the launch and the switch are real. Typing
    // the prompt needs the product runtime's agent prompt input, so the prompt
    // port records what the backend asked to type, and the Host holds it.
    let prompts = FakePromptDeliverer::new([
        DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
        DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
    ]);
    state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let agent_id = AgentIdV1::new("scheduled-native-agent").unwrap();
    let source = launch_provider(
        &state,
        &hmux,
        "scheduled-native-source",
        "claude",
        Some(CONVERSATION),
    )
    .await;
    bind_source(&state, &agent_id, &source).await;
    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("claude-sonnet-5-5").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        target_provider_id: None,
    };
    state_reporter::report_conversation(
        &hmux,
        &source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    state_reporter::report_background_work(&hmux, &source, AgentRuntimeActivity::Waiting);
    let error = agent_runtime_transition_apply::apply(&state, "running-work-switch", body.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_busy", "{error:?}");
    assert_eq!(hmux.requests().len(), 1);

    state_reporter::report_only_scheduled_work(&hmux, &source);
    let original = hmux.session(&source);
    let receipt = agent_runtime_transition_apply::apply(&state, "scheduled-work-switch", body)
        .await
        .unwrap();
    let receipt = serde_json::to_value(&receipt).unwrap();
    assert_eq!(receipt["selectionRevision"], 2, "{receipt}");
    assert_eq!(receipt["providerConversationRef"], CONVERSATION);
    assert_eq!(receipt["scheduledBeforeRestart"], json!([]), "{receipt}");
    RealHmux::assert_exited(&original).await;
    assert_eq!(hmux.requests().len(), 2);
    assert_eq!(hmux.requests()[1].initial_prompt, None);
    let switched = latest_session(&hmux);
    let launched = wait_for_file(&arguments, "claude-sonnet-5-5").await;
    assert!(launched.contains(CONVERSATION), "{launched}");
    assert!(!launched.contains("carried over"), "{launched}");
    told(&prompts, &switched, 1);

    // 0.2.138 put the notice on the command line, and the launch refused it
    // after the source had stopped, parking the switch (#2431).
    state_reporter::report_only_scheduled_work(&hmux, &switched);
    hmux.refuse_next_launch("initial_prompt_launch_unsupported");
    let parked_body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(2),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("claude-opus-5-5").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        target_provider_id: None,
    };
    let refused = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-parked-switch",
        parked_body.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_repair_required", "{refused:?}");
    RealHmux::assert_exited(&hmux.session(&switched)).await;
    let parked = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        parked.state,
        dure_app::AgentRuntimeTransitionStateV1::RepairRequired
    );
    assert_eq!(parked.intent.pending_scheduled_prompts, Some(Vec::new()));

    // `dure runs resume` replaces the parked change with its source.
    let resumed = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-resume",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            expected_operation_id: Some(parked.intent.operation_id.clone()),
            expected_journal_revision: None,
            target_launch_selection: None,
            ..parked_body
        },
    )
    .await
    .unwrap();
    let resumed = serde_json::to_value(&resumed).unwrap();
    assert_eq!(resumed["selectionRevision"], 3, "{resumed}");
    assert_eq!(resumed["providerConversationRef"], CONVERSATION);
    assert_eq!(hmux.requests().len(), 4);
    assert_eq!(hmux.requests()[3].initial_prompt, None);
    told(&prompts, &latest_session(&hmux), 2);
    agent_runtime_close_apply::apply(
        &state,
        "close-scheduled-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}

/// The session Hmux started last.
pub(super) fn latest_session(hmux: &RealHmux) -> WorkflowSessionGenerationV1 {
    let request = hmux.requests().last().unwrap().clone();
    let session = hmux_client::LocalSessionCatalog::new(&hmux.discovery)
        .find(&hmux_client::SessionSelector::new(
            &request.session_id,
            Some(request.workspace_id),
        ))
        .unwrap();
    WorkflowSessionGenerationV1 {
        session_id: session.session_id,
        workspace_id: session.workspace_id,
        provider_id: request.provider_id,
        runner_principal: session.runner_principal,
        runner_instance: session.runner_instance,
        channel_epoch: session.channel_epoch,
        host_instance_id: session.host_instance_id,
        terminal_epoch: session.terminal_epoch,
    }
}

/// `path` once it holds `text`, within five seconds.
async fn wait_for_file(path: &std::path::Path, text: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let read = fs::read_to_string(path).unwrap_or_default();
        if read.contains(text) || std::time::Instant::now() > deadline {
            return read;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The backend asked once, `times` in all, to type the notice into exactly
/// `session` as its first prompt.
fn told(prompts: &FakePromptDeliverer, session: &WorkflowSessionGenerationV1, times: usize) {
    let requests = prompts.requests();
    assert_eq!(requests.len(), times);
    let last = requests.last().unwrap();
    assert_eq!(&last.session, session);
    assert_eq!(
        last.intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    assert!(
        last.handoff
            .contains("Any cron job you had scheduled carried over."),
        "{}",
        last.handoff
    );
}

/// Lets the fixture's Agent go on with a Codex login, and the request by which
/// its person asks for that (#2857).
async fn codex_to_go_on_with(
    fixture: &mut ClaudeAtALimit,
) -> impl Fn() -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 + use<> {
    let accounts = fixture.account.parent().unwrap();
    let root = accounts.parent().unwrap().to_owned();
    let executable = root.join("codex-move-fixture");
    write_fixture_executable(&executable, "#!/bin/sh\nexec sleep 300\n");
    let executable = executable.to_str().unwrap();
    // The launcher looks for a login's earlier notes in this process's home, not
    // in the fixture's. A launch that names a memory folder has none to find.
    let settings = root.join("managed-claude-settings.json");
    crate::fixture_files::write_private(
        &settings,
        json!({ "autoMemoryDirectory": "/notes" }).to_string(),
    );
    let programs = [
        ("dure.test.claude", "claude", executable),
        ("dure.test.codex", "codex", executable),
    ];
    fixture.state.agent_providers = Arc::new(provider_extension::test_terminal_provider_registry(
        &programs, &settings,
    ));
    super::super::provider_move_tests::use_personal_logins(&mut fixture.state, &root);
    let folder = fixture.account.with_file_name("codex-work");
    dure_private_files::create_private_folders(&folder).unwrap();
    let login = fixture
        .state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "codex-work".into(),
                profile_directory_name: "codex-work".into(),
            },
        )
        .await
        .unwrap();
    let agent_id = fixture.agent_id.clone();
    move || agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(AgentExecutionProfileV1::CredentialReference {
            reference_id: login.reference_id.clone(),
            credential_generation: Some(login.credential_generation.clone()),
        }),
        target_launch_selection: None,
        target_provider_id: Some(ProviderIdV1::new("codex").unwrap()),
    }
}

/// What the Agent was asked last.
fn asked_for_semicolons() -> serde_json::Value {
    json!({ "type": "user", "sessionId": CONVERSATION,
        "message": { "role": "user", "content": "Export as CSV with semicolons." } })
}

/// Allows the fixture's terminals to go on by themselves with the Codex login
/// of `ask`, or takes that back.
async fn terminals_go_on(
    fixture: &ClaudeAtALimit,
    ask: &agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
    allowed: bool,
    groups: Vec<dure_app::ProviderRecoveryGroupV1>,
) {
    let Some(AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation: Some(credential_generation),
    }) = ask.target_execution_profile.clone()
    else {
        unreachable!("a registered login")
    };
    let store = &fixture.state.store;
    let provider_id = ProviderIdV1::new("claude").unwrap();
    let now = store
        .provider_recovery_policy(&provider_id)
        .await
        .unwrap()
        .unwrap();
    let account = ProviderRecoveryAccountV1 {
        profile: ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: ProviderIdV1::new("codex").unwrap(),
            reference_id,
            credential_generation,
        },
        name: "Codex".into(),
    };
    store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id,
                expected_revision: now.revision,
                idempotency_key: format!("terminals-{}", now.revision),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: false,
                groups,
                go_on_with: None,
                terminals_go_on_with: Some(allowed.then_some(account).into_iter().collect()),
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
}

/// The Agent's next turn stops at the limit too: a new failure of its Host.
async fn stops_at_the_limit_again(fixture: &ClaudeAtALimit) {
    // The Host's clock says when, to the millisecond.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    state_reporter::report_conversation(
        &fixture.hmux,
        &fixture.source,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        true,
        Some(CONVERSATION),
    );
    state_reporter::report_turn_failure(
        &fixture.hmux,
        &fixture.source,
        Some(AgentTurnFailure::UsageLimit),
    );
}

/// What `agent_recovery.waits` says holds the Agent.
async fn held(state: &ServiceState, agent_id: &AgentIdV1) -> Option<String> {
    let waits = crate::provider_recovery_api::invoke(
        state,
        "agent_recovery.waits",
        &json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    waits["held"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["agentId"] == agent_id.as_str())
        .map(|entry| entry["held"].as_str().unwrap().to_owned())
}

/// Once its person allowed it, a Claude terminal at its limit goes on in a
/// Codex terminal by itself (#2857): not for a stop from before that, and not
/// while text stands unsent in it, which says why it waits.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminal_goes_on_in_codexs_terminal_by_itself_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("provider-by-itself", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let original = fixture.hmux.session(&fixture.source);
    let stays = || {
        let running = fixture.hmux.session(&fixture.source);
        assert!(running.same_generation(&original));
        assert_eq!(fixture.hmux.requests().len(), 1);
    };
    fixture.write_records(&[
        asked_for_semicolons(),
        json!({ "type": "assistant", "sessionId": CONVERSATION, "isApiErrorMessage": true,
            "error": "rate_limit",
            "message": { "role": "assistant", "stop_reason": "stop_sequence", "content": [
                { "type": "text", "text": "You've hit your session limit · resets 4pm" }] } }),
    ]);
    // It stopped before its person allowed that.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    terminals_go_on(&fixture, &ask(), true, Vec::new()).await;
    let _ = agent_recovery::advance(state, agent_id).await;
    stays();

    stops_at_the_limit_again(&fixture).await;
    let controller = hmux_client::LocalSessionCatalog::new(&fixture.hmux.discovery)
        .open(&hmux_client::SessionSelector::new(
            &fixture.source.session_id,
            Some(fixture.source.workspace_id.clone()),
        ))
        .unwrap();
    controller.send_input(b"ab".to_vec()).unwrap();
    // The new stop ends the wait for the first one's reset.
    let _ = agent_recovery::advance(state, agent_id).await;
    for _ in 0..2 {
        let waits = agent_recovery::advance(state, agent_id).await;
        assert!(
            matches!(
                waits,
                Ok(agent_recovery::AgentRecoveryHoldV1::WaitsUntil(_))
            ),
            "{waits:?}"
        );
        assert_eq!(held(state, agent_id).await.as_deref(), Some("unsent_text"));
        stays();
    }

    controller.send_input(b"\x7f\x7f".to_vec()).unwrap();
    let moved = agent_recovery::advance(state, agent_id).await;
    assert_eq!(held(state, agent_id).await, None, "{moved:?}");
    RealHmux::assert_exited(&original).await;
    let requests = fixture.hmux.requests();
    assert_eq!(requests.len(), 2, "{moved:?}");
    assert_eq!(requests[1].provider_id.as_str(), "codex");
    let typed = fixture.prompts.requests();
    assert_eq!(typed.len(), 1);
    typed[0].validate().unwrap();
    assert!(typed[0].handoff.contains("Export as CSV with semicolons."));
    assert!(!typed[0].handoff.contains("the person moved it to Codex"));
    let receipt = &inspect(state, agent_id).await["receipt"];
    assert_eq!(receipt["movedFromProvider"], "claude");
    assert_eq!(receipt["continuesTurnStoppedBy"], "usage_limit");
    assert!(receipt["scheduleNotice"].is_null());

    // Nothing more happens for the same stop.
    let _ = agent_recovery::advance(state, agent_id).await;
    assert_eq!(fixture.hmux.requests().len(), 2);
    assert_eq!(fixture.prompts.requests().len(), 1);
    fixture.close("provider-by-itself").await;
}

/// A terminal that may not go on elsewhere stays, and never says that it only
/// waits for its unsent text: its conversation can't be read, or a recovery
/// group keeps its account's work apart.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminal_that_may_not_go_on_elsewhere_stays_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("provider-stays", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let original = fixture.hmux.session(&fixture.source);
    let stays = async || {
        for _ in 0..2 {
            let _ = agent_recovery::advance(state, agent_id).await;
            assert_ne!(held(state, agent_id).await.as_deref(), Some("unsent_text"));
        }
        let running = fixture.hmux.session(&fixture.source);
        assert!(running.same_generation(&original));
        assert_eq!(fixture.hmux.requests().len(), 1);
        assert!(fixture.prompts.requests().is_empty());
    };
    terminals_go_on(&fixture, &ask(), true, Vec::new()).await;
    stops_at_the_limit_again(&fixture).await;
    stays().await;

    fixture.write_records(&[asked_for_semicolons()]);
    let apart = dure_app::ProviderRecoveryGroupV1 {
        name: "Client X".into(),
        accounts: vec!["account".into(), "claude-backup".into()],
    };
    terminals_go_on(&fixture, &ask(), true, vec![apart]).await;
    stops_at_the_limit_again(&fixture).await;
    let controller = hmux_client::LocalSessionCatalog::new(&fixture.hmux.discovery)
        .open(&hmux_client::SessionSelector::new(
            &fixture.source.session_id,
            Some(fixture.source.workspace_id.clone()),
        ))
        .unwrap();
    controller.send_input(b"ab".to_vec()).unwrap();
    stays().await;
    fixture.close("provider-stays").await;
}

/// A usage reading taken while the move waits for unsent text says that the
/// limit is over: the terminal stays, also once the text is gone.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_waiting_move_ends_with_its_limit_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("provider-limit-over", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let original = fixture.hmux.session(&fixture.source);
    fixture.write_records(&[asked_for_semicolons()]);
    terminals_go_on(&fixture, &ask(), true, Vec::new()).await;
    stops_at_the_limit_again(&fixture).await;
    let controller = hmux_client::LocalSessionCatalog::new(&fixture.hmux.discovery)
        .open(&hmux_client::SessionSelector::new(
            &fixture.source.session_id,
            Some(fixture.source.workspace_id.clone()),
        ))
        .unwrap();
    controller.send_input(b"ab".to_vec()).unwrap();
    for _ in 0..2 {
        let _ = agent_recovery::advance(state, agent_id).await;
    }
    assert_eq!(held(state, agent_id).await.as_deref(), Some("unsent_text"));

    // Readings count in seconds, and this window resets after the stop.
    tokio::time::sleep(std::time::Duration::from_millis(2_100)).await;
    let now_s = now_ms().unwrap() / 1_000;
    let read_at = |captured_s: i64| {
        fs::write(
            state.home.join("claude-usage-snapshots.json"),
            json!({ "schemaVersion": 1, "snapshots": [{ "credentialId": "account",
            "capturedAt": captured_s, "attemptedAt": captured_s, "error": null,
            "windows": [{ "id": "weekly", "kind": "weekly", "model": null,
                "usedPercent": 97.0, "resetsAt": now_s }] }] })
            .to_string(),
        )
        .unwrap();
    };
    // One from before the stop can't say which window ran out.
    read_at(now_s - 60);
    let _ = agent_recovery::advance(state, agent_id).await;
    assert_eq!(held(state, agent_id).await.as_deref(), Some("unsent_text"));
    read_at(now_s);
    let _ = agent_recovery::advance(state, agent_id).await;
    assert_eq!(held(state, agent_id).await, None);
    controller.send_input(b"\x7f\x7f".to_vec()).unwrap();
    let _ = agent_recovery::advance(state, agent_id).await;
    let running = fixture.hmux.session(&fixture.source);
    assert!(running.same_generation(&original));
    assert_eq!(fixture.hmux.requests().len(), 1);
    assert!(fixture.prompts.requests().is_empty());
    fixture.close("provider-limit-over").await;
}

/// The permission taken back while the move waits for unsent text ends the
/// move: once the text is gone, the terminal is as it was.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_permission_taken_back_ends_a_waiting_move_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("provider-taken-back", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let original = fixture.hmux.session(&fixture.source);
    fixture.write_records(&[asked_for_semicolons()]);
    terminals_go_on(&fixture, &ask(), true, Vec::new()).await;
    stops_at_the_limit_again(&fixture).await;
    let controller = hmux_client::LocalSessionCatalog::new(&fixture.hmux.discovery)
        .open(&hmux_client::SessionSelector::new(
            &fixture.source.session_id,
            Some(fixture.source.workspace_id.clone()),
        ))
        .unwrap();
    controller.send_input(b"ab".to_vec()).unwrap();
    for _ in 0..2 {
        let _ = agent_recovery::advance(state, agent_id).await;
    }
    assert_eq!(held(state, agent_id).await.as_deref(), Some("unsent_text"));

    terminals_go_on(&fixture, &ask(), false, Vec::new()).await;
    controller.send_input(b"\x7f\x7f".to_vec()).unwrap();
    let _ = agent_recovery::advance(state, agent_id).await;
    assert_eq!(held(state, agent_id).await, None);
    assert!(
        fixture
            .hmux
            .session(&fixture.source)
            .same_generation(&original)
    );
    assert_eq!(fixture.hmux.requests().len(), 1);
    assert!(fixture.prompts.requests().is_empty());
    fixture.close("provider-taken-back").await;
}

/// A Claude terminal at its limit goes on in a Codex terminal by its person's
/// own act (#2857): refused, with nothing stopped, while its conversation
/// can't be read, and else handed over once from the transcript.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminal_at_its_limit_goes_on_in_codexs_terminal_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("provider-move", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let state = &fixture.state;
    let original = fixture.hmux.session(&fixture.source);

    let unread = agent_runtime_transition_apply::apply(state, "move-unread", ask())
        .await
        .unwrap_err();
    assert_eq!(
        unread.code,
        "agent_runtime_provider_conversation_unavailable"
    );
    assert!(
        fixture
            .hmux
            .session(&fixture.source)
            .same_generation(&original)
    );
    assert_eq!(fixture.hmux.requests().len(), 1);

    fixture.write_records(&[
        asked_for_semicolons(),
        json!({ "type": "assistant", "sessionId": CONVERSATION, "timestamp": iso_now(),
            "message": { "role": "assistant", "stop_reason": "tool_use", "content": [
                { "type": "tool_use", "id": "wakeup-1", "name": "ScheduleWakeup", "input": {
                    "delaySeconds": 900, "reason": "Watch it", "prompt": "Check the deploy" } }
            ] } }),
        json!({ "type": "user", "sessionId": CONVERSATION, "timestamp": iso_now(),
            "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "wakeup-1", "content": "ok" }] },
            "toolUseResult": { "scheduledFor": now_ms().unwrap() + 900_000,
                "clampedDelaySeconds": 900, "wasClamped": false, "endsTurnWhenAlone": false } }),
        json!({ "type": "assistant", "sessionId": CONVERSATION,
            "message": { "role": "assistant", "stop_reason": "tool_use", "content": [
                { "type": "tool_use", "id": "call-1", "name": "Bash",
                  "input": { "command": "cargo test" } }] } }),
        json!({ "type": "assistant", "sessionId": CONVERSATION, "isApiErrorMessage": true,
            "error": "rate_limit",
            "message": { "role": "assistant", "stop_reason": "stop_sequence", "content": [
                { "type": "text", "text": "You've hit your session limit · resets 4pm" }] } }),
    ]);
    // Unsent text keeps the terminal. Once it is cleared, as the refusal asks,
    // the keys that did so no longer do.
    let controller = hmux_client::LocalSessionCatalog::new(&fixture.hmux.discovery)
        .open(&hmux_client::SessionSelector::new(
            &fixture.source.session_id,
            Some(fixture.source.workspace_id.clone()),
        ))
        .unwrap();
    controller.send_input(b"ab".to_vec()).unwrap();
    let unsent = agent_runtime_transition_apply::apply(state, "move-unsent", ask())
        .await
        .unwrap_err();
    assert_eq!(
        unsent.details.as_ref().unwrap()["reasonCode"],
        "controller_input_pending",
        "{unsent:?}"
    );
    assert!(
        fixture
            .hmux
            .session(&fixture.source)
            .same_generation(&original)
    );
    controller.send_input(b"\x7f\x7f".to_vec()).unwrap();
    agent_runtime_transition_apply::apply(state, "move-to-codex", ask())
        .await
        .unwrap();
    RealHmux::assert_exited(&original).await;
    let selection = state
        .store
        .agent_runtime_selection(&fixture.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.provider_id.as_str(), "codex");
    assert_eq!(
        selection.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    let requests = fixture.hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].provider_id.as_str(), "codex");
    assert_eq!(requests[1].provider_conversation_ref, None);
    let typed = fixture.prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session.provider_id.as_str(), "codex");
    assert_eq!(
        typed[0].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    for told in [
        "Until now it ran on Claude Code; the person moved it to Codex.",
        "Export as CSV with semicolons.",
        "- [no result] Bash: cargo test",
        "to do this: \"Check the deploy\", ended with the earlier session.",
        "Go on from where the last turn stopped.",
    ] {
        assert!(typed[0].handoff.contains(told), "{}", typed[0].handoff);
    }
    assert!(!typed[0].handoff.contains("You've hit your session limit"));
    assert!(inspect(state, &fixture.agent_id).await["receipt"]["scheduleNotice"].is_null());

    // The same request again moves nothing and tells nothing twice.
    agent_runtime_transition_apply::apply(state, "move-to-codex", ask())
        .await
        .unwrap();
    assert_eq!(fixture.hmux.requests().len(), 2);
    assert_eq!(fixture.prompts.requests().len(), 1);
    fixture.close("provider-move").await;
}

/// Unsent text holds a move to Codex that waits (#2857), also at a limit, where
/// a change of account goes over it. Once it is cleared the terminal moves, and
/// its handover is typed once.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_move_that_waits_keeps_a_terminals_unsent_text_uses_real_hmux() {
    use super::native_at_rest_tests::{ask, held, look};
    use crate::agent_runtime_transition_apply::Tried;

    let mut fixture = claude_at_a_limit("provider-move-waits", 3 * 60 * 60 * 1000).await;
    let to_codex = codex_to_go_on_with(&mut fixture).await;
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let original = fixture.hmux.session(&fixture.source);
    fixture.write_records(&[asked_for_semicolons()]);
    let controller = hmux_client::LocalSessionCatalog::new(&fixture.hmux.discovery)
        .open(&hmux_client::SessionSelector::new(
            &fixture.source.session_id,
            Some(fixture.source.workspace_id.clone()),
        ))
        .unwrap();
    controller.send_input(b"ab".to_vec()).unwrap();

    let waits = ask(state, "move-waits", &to_codex(), json!({}))
        .await
        .unwrap();
    assert_eq!(waits["reasonCode"], "controller_input_pending", "{waits}");
    assert_eq!(look(state, agent_id).await, Tried::Waits);
    let running = fixture.hmux.session(&fixture.source);
    assert!(running.same_generation(&original));
    assert_eq!(fixture.hmux.requests().len(), 1);

    controller.send_input(b"\x7f\x7f".to_vec()).unwrap();
    assert_eq!(look(state, agent_id).await, Tried::Applied);
    RealHmux::assert_exited(&original).await;
    assert!(held(state, agent_id).await.is_none());
    let requests = fixture.hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].provider_id.as_str(), "codex");
    let typed = fixture.prompts.requests();
    assert_eq!(typed.len(), 1);
    assert!(typed[0].handoff.contains("Export as CSV with semicolons."));
    assert_eq!(look(state, agent_id).await, Tried::Nothing);
    fixture.close("provider-move-waits").await;
}

/// A terminal at rest is told of its work and, last of all, to wait (#2857):
/// moving it starts nothing, also where its last turn never finished.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_resting_terminal_is_told_to_wait_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("provider-move-rests", 3 * 60 * 60 * 1000).await;
    let to_codex = codex_to_go_on_with(&mut fixture).await;
    let original = fixture.hmux.session(&fixture.source);
    fixture.write_records(&[
        asked_for_semicolons(),
        json!({ "type": "assistant", "message": {
            "role": "assistant", "stop_reason": "tool_use", "content": [{
                "type": "tool_use", "id": "call-1", "name": "Bash",
                "input": { "command": "cargo test" } }] } }),
    ]);
    // A later turn, which its person interrupted, took the limit's stop away.
    state_reporter::report_prompt_taken_up(&fixture.hmux, &fixture.source, 1, "later-turn");
    state_reporter::report_turn_ended(&fixture.hmux, &fixture.source, 2, "later-turn");
    let rests = host(&fixture.state, &fixture.source).await;
    assert_eq!(rests.settled_turn_failure(), None);
    agent_runtime_transition_apply::apply(&fixture.state, "move-at-rest", to_codex())
        .await
        .unwrap();
    RealHmux::assert_exited(&original).await;
    let typed = fixture.prompts.requests();
    assert_eq!(typed.len(), 1);
    let told = &typed[0].handoff;
    assert!(told.contains("Export as CSV with semicolons."), "{told}");
    assert!(told.contains(" and stopped before it finished:"), "{told}");
    assert!(!told.contains("Go on from where"), "{told}");
    assert!(
        told.ends_with(dure_agent_transcripts::handover::WAITS),
        "{told}"
    );
    fixture.close("provider-move-rests").await;
}

/// Codex may not know the folder that Claude's terminal runs in (#2857). A move,
/// the person's own or one at a limit, asks first and leaves the terminal
/// running; Trust alone moves it, with its handover told once.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminal_whose_folder_codex_may_not_trust_stays_until_answered_uses_real_hmux() {
    use super::super::provider_move_tests::{answer, folder_questions, use_personal_logins};

    let mut fixture = claude_at_a_limit("provider-folder", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let root = fixture
        .account
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let trust = use_personal_logins(&mut fixture.state, &root);
    trust.given.store(false, Ordering::SeqCst);
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let original = fixture.hmux.session(&fixture.source);
    let stays = || {
        let running = fixture.hmux.session(&fixture.source);
        assert!(running.same_generation(&original));
        assert_eq!(fixture.hmux.requests().len(), 1);
    };
    fixture.write_records(&[asked_for_semicolons()]);

    let refused = agent_runtime_transition_apply::apply(state, "move-untrusted", ask())
        .await
        .unwrap_err();
    assert_eq!(refused.code, crate::folder_questions::WAITING);
    let asked = folder_questions(state).await;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["providerId"], "codex");
    assert_eq!(answer(state, &asked[0], "end").await, "ended");
    assert!(folder_questions(state).await.is_empty());
    stays();

    terminals_go_on(&fixture, &ask(), true, Vec::new()).await;
    stops_at_the_limit_again(&fixture).await;
    for _ in 0..3 {
        let _ = agent_recovery::advance(state, agent_id).await;
        assert_eq!(folder_questions(state).await.len(), 1);
        stays();
    }
    trust.given.store(true, Ordering::SeqCst);
    let asked = folder_questions(state).await;
    assert_eq!(answer(state, &asked[0], "go_on").await, "completed");
    RealHmux::assert_exited(&original).await;
    let _ = agent_recovery::advance(state, agent_id).await;
    let requests = fixture.hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].provider_id.as_str(), "codex");
    assert_eq!(fixture.prompts.requests().len(), 1);
    assert!(folder_questions(state).await.is_empty());
    fixture.close("provider-folder").await;
}

/// The conversation the tests' Agent has on Codex.
const THREAD: &str = "019b6a3c-5d1e-7f20-9a41-3c5d7e9f1b22";

/// Writes that conversation where the `codex-work` login of `accounts` keeps it.
fn write_codex_conversation(accounts: &std::path::Path) {
    let sessions = accounts.join("codex-work").join("sessions");
    if let Ok(shared) = fs::read_link(&sessions) {
        fs::create_dir_all(shared).unwrap();
    }
    let day = sessions.join("2026/12/29");
    fs::create_dir_all(&day).unwrap();
    let message = |role: &str, kind: &str, text: &str| {
        json!({ "timestamp": iso_now(), "type": "response_item", "payload": { "type": "message",
            "role": role, "content": [{ "type": kind, "text": text }] } })
    };
    let records = [
        json!({ "timestamp": iso_now(), "type": "session_meta", "payload": { "id": THREAD } }),
        message("user", "input_text", "Now add a header row."),
        message("assistant", "output_text", "The header row is in."),
    ];
    let lines: String = records.iter().map(|record| format!("{record}\n")).collect();
    let rollout = format!("rollout-2026-12-29T00-00-00-{THREAD}.jsonl");
    fs::write(day.join(rollout), lines).unwrap();
}

/// The permission modes a launch names to Claude Code.
fn named_modes(request: &WorkflowSessionLaunchRequestV1) -> Vec<&str> {
    let named = request.provider_arguments.windows(2);
    named
        .filter(|pair| pair[0] == "--permission-mode")
        .map(|pair| pair[1].as_str())
        .collect()
}

/// Once its person allowed it, a Codex terminal at its limit goes on in a
/// Claude terminal by itself (#2857). Nobody chose a permission mode there, so
/// each start names Default, whatever the account's settings store, until its
/// person picks one.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_codex_terminal_goes_on_in_claudes_by_itself_uses_real_hmux() {
    use super::super::provider_move_tests::{sql, use_personal_logins};
    const NEW: &str = "019f0000-0000-7000-8000-0000000000c2";

    let mut fixture = claude_at_a_limit("provider-back-by-itself", 3 * 60 * 60 * 1000).await;
    let to_codex = codex_to_go_on_with(&mut fixture).await;
    let accounts = fixture.account.parent().unwrap().to_owned();
    use_personal_logins(&mut fixture.state, accounts.parent().unwrap());
    // One for each move, and one for each later start.
    let prompts = FakePromptDeliverer::new([
        DeliveryOutcome::Succeed,
        DeliveryOutcome::Succeed,
        DeliveryOutcome::Succeed,
        DeliveryOutcome::Succeed,
    ]);
    fixture.state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    fixture.prepare_account().await;
    fs::write(
        fixture.account.join("settings.json"),
        json!({ "permissions": { "defaultMode": "bypassPermissions" } }).to_string(),
    )
    .unwrap();
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let store = &state.store;
    fixture.write_records(&[asked_for_semicolons()]);
    agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex())
        .await
        .unwrap();
    write_codex_conversation(&accounts);
    let codex = latest_session(&fixture.hmux);
    let running = fixture.hmux.session(&codex);

    let claude = ProviderIdV1::new("claude").unwrap();
    let logins = store.provider_credential_profiles(&claude).await.unwrap();
    let policy = ProviderRecoveryPolicyPutV1 {
        schema_version: 1,
        provider_id: ProviderIdV1::new("codex").unwrap(),
        expected_revision: 0,
        idempotency_key: "codex-terminals".into(),
        enabled: false,
        accounts: Vec::new(),
        continue_after_reset: false,
        groups: Vec::new(),
        go_on_with: None,
        terminals_go_on_with: Some(vec![ProviderRecoveryAccountV1 {
            name: "Claude".into(),
            profile: logins.last().unwrap().clone(),
        }]),
    };
    store
        .put_provider_recovery_policy(&policy, now_ms().unwrap())
        .await
        .unwrap();
    // Recovery takes up only a stop from after its person allowed that, and
    // goes back to Claude only once a reading since its limit shows room.
    // Readings count in seconds.
    tokio::time::sleep(std::time::Duration::from_millis(2_100)).await;
    let now_s = now_ms().unwrap() / 1_000;
    let usage = json!({ "schemaVersion": 1, "snapshots": [{ "credentialId": "account",
        "capturedAt": now_s, "attemptedAt": now_s, "error": null,
        "windows": [{ "id": "five_hour", "kind": "fiveHour", "model": null,
            "usedPercent": 5.0, "resetsAt": now_s + 4 * 60 * 60 }] }] });
    fs::write(
        state.home.join("claude-usage-snapshots.json"),
        usage.to_string(),
    )
    .unwrap();
    let reports = |session: &WorkflowSessionGenerationV1, activity, conversation| {
        state_reporter::report_conversation(
            &fixture.hmux,
            session,
            activity,
            AgentRuntimeAttention::None,
            true,
            Some(conversation),
        );
    };
    reports(&codex, AgentRuntimeActivity::Working, THREAD);
    state_reporter::report_turn_failure(&fixture.hmux, &codex, Some(AgentTurnFailure::UsageLimit));
    let moved = agent_recovery::advance(state, agent_id).await;
    let attempts = store.agent_recovery_attempts(agent_id).await.unwrap();
    assert_eq!(
        fixture.hmux.requests().len(),
        3,
        "{moved:?}: {:?}",
        attempts.last()
    );
    RealHmux::assert_exited(&running).await;
    let requests = fixture.hmux.requests();
    assert_eq!(requests[2].provider_id.as_str(), "claude");
    assert_eq!(named_modes(&requests[2]), ["default"]);
    let said = || {
        let typed = prompts.requests().into_iter();
        typed.map(|typed| typed.handoff).collect::<Vec<_>>()
    };
    let typed = said();
    assert_eq!(typed.len(), 2, "{typed:#?}");
    assert!(typed[1].contains("The header row is in."), "{}", typed[1]);
    // What the app asks before a start of its own, such as a Refresh.
    let app_names_default = async |known: Value| {
        let mut ask = orchestration_backend_request(state, "a-refresh", "", Value::Null);
        ask.operation = "agent_runtime.conversation_account.inspect".into();
        ask.expected.required_capabilities.clear();
        ask.body = json!({ "schemaVersion": 1, "providerId": "claude" });
        let body = ask.body.as_object_mut().unwrap();
        body.extend(known.as_object().unwrap().clone());
        dispatch(state, &ask).await.unwrap()["namesDefaultMode"] == true
    };
    let by_conversation = || json!({ "conversationId": NEW });
    let by_session = || {
        let session = latest_session(&fixture.hmux);
        json!({ "conversationId": "one it began since", "session": {
            "sessionId": session.session_id, "workspaceId": session.workspace_id } })
    };
    // Its new conversation isn't recorded yet: its terminal names the agent.
    assert!(!app_names_default(by_conversation()).await);
    assert!(app_names_default(by_session()).await);

    // An update restarts it, and then its person picks another mode.
    let rests = async || {
        reports(
            &latest_session(&fixture.hmux),
            AgentRuntimeActivity::Waiting,
            NEW,
        );
        let authority = store.agent_checkpoint_binding_authority(agent_id).await;
        let authority = authority.unwrap().unwrap();
        agent_runtime_transition_apply::record_native_provider_conversation_id(
            state, authority, NEW,
        )
        .await
        .unwrap();
        let selection = store.agent_runtime_selection(agent_id).await.unwrap();
        selection.unwrap().revision
    };
    let revision = rests().await;
    let mut restart = orchestration_backend_request(state, "update", "", Value::Null);
    restart.operation = "agent_runtime.hibernate".into();
    restart.expected.required_capabilities.clear();
    restart.body = json!({ "schemaVersion": 1, "agentId": agent_id,
        "expectedSourceRevision": revision, "wakeAfterStop": true });
    dispatch(state, &restart).await.unwrap();
    let requests = fixture.hmux.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(named_modes(&requests[3]), ["default"]);
    // Its handover isn't said again. The restart does say that this test's
    // conversation has no history on the disk.
    let handovers = said().into_iter();
    let handovers = handovers.filter(|said| said.contains("Until now it ran on"));
    assert_eq!(handovers.count(), 2, "{:#?}", said());
    assert!(app_names_default(by_conversation()).await);
    assert!(app_names_default(by_session()).await);
    // Closed, it says nothing of a new agent on its conversation.
    sql(
        state,
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         SELECT 'close', 'close', agent_id, 'stopped', 2, json_object('intent', \
         json_object('source', json_object('revision', revision))), 1, 1 \
         FROM agent_runtime_selections",
    )
    .await;
    assert!(!app_names_default(by_conversation()).await);
    assert!(app_names_default(by_session()).await);
    sql(state, "DELETE FROM agent_runtime_closes").await;

    let revision = rests().await;
    let picks = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(revision),
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: Some(dure_app::ProviderPermissionModeV1::AutoEdit),
        }),
        target_provider_id: None,
        ..to_codex()
    };
    agent_runtime_transition_apply::apply(state, "picks-a-mode", picks)
        .await
        .unwrap();
    let requests = fixture.hmux.requests();
    assert_eq!(requests.len(), 5);
    assert_eq!(named_modes(&requests[4]), ["acceptEdits"]);
    // The app's own start can't name that mode, and the account's may be wider.
    assert!(app_names_default(by_session()).await);
    fixture.close("provider-back-by-itself").await;
}

/// The agent that went on in Codex's terminal goes back to Claude's by its
/// person's own act (#2857): in a conversation of its own, told once what was
/// done on Codex, while the one it had on Claude first stays as it was. Codex's
/// terminal runs on while its conversation can't be read or Claude may not trust
/// the folder. Claude's own settings pick the permission mode, as for any
/// terminal a person starts.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminal_goes_back_to_claudes_terminal_uses_real_hmux() {
    use super::super::provider_move_tests::{folder_questions, try_answer, use_personal_logins};

    let mut fixture = claude_at_a_limit("provider-back", 3 * 60 * 60 * 1000).await;
    let to_codex = codex_to_go_on_with(&mut fixture).await;
    let accounts = fixture.account.parent().unwrap().to_owned();
    let trust = use_personal_logins(&mut fixture.state, accounts.parent().unwrap());
    let prompts = FakePromptDeliverer::new([
        DeliveryOutcome::Succeed,
        DeliveryOutcome::Fail("hmux_agent_prompt_uncertain", true),
    ]);
    fixture.state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    fixture.prepare_account().await;
    let (state, agent_id) = (&fixture.state, &fixture.agent_id);
    let store = &state.store;
    let on_claude = store.agent_runtime_selection(agent_id).await.unwrap();
    let claude_login = on_claude.unwrap().execution_profile;
    fixture.write_records(&[asked_for_semicolons()]);
    let first = fixture.account.join("projects").join("-work-project");
    let first = first.join(format!("{CONVERSATION}.jsonl"));
    let first_was = fs::read(&first).unwrap();
    agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex())
        .await
        .unwrap();
    let codex = latest_session(&fixture.hmux);
    let running = fixture.hmux.session(&codex);
    state_reporter::report_conversation(
        &fixture.hmux,
        &codex,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
        Some(THREAD),
    );
    state_reporter::report_turn_failure(&fixture.hmux, &codex, Some(AgentTurnFailure::UsageLimit));
    let stays = || {
        assert!(fixture.hmux.session(&codex).same_generation(&running));
        assert_eq!(fixture.hmux.requests().len(), 2);
    };
    let to_claude = || agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(2),
        target_execution_profile: Some(claude_login.clone()),
        target_provider_id: Some(ProviderIdV1::new("claude").unwrap()),
        ..to_codex()
    };

    let unread = agent_runtime_transition_apply::apply(state, "back-unread", to_claude())
        .await
        .unwrap_err();
    assert_eq!(
        unread.code, "agent_runtime_provider_conversation_unavailable",
        "{unread:?}"
    );
    stays();
    write_codex_conversation(&accounts);

    trust.of_claude.store(false, Ordering::SeqCst);
    let refused = agent_runtime_transition_apply::apply(state, "back-untrusted", to_claude())
        .await
        .unwrap_err();
    assert_eq!(
        refused.code,
        crate::folder_questions::WAITING,
        "{refused:?}"
    );
    stays();
    let asked = folder_questions(state).await;
    assert_eq!(asked[0]["providerId"], "claude");
    trust.of_claude.store(true, Ordering::SeqCst);
    let moved = try_answer(state, &asked[0], "go_on").await;
    let journal = store.active_agent_runtime_transition(agent_id).await;
    let moved = moved.unwrap_or_else(|refused| panic!("{refused:?}: {journal:?}"));
    assert_eq!(moved["receipt"]["status"], "completed");
    RealHmux::assert_exited(&running).await;

    let requests = fixture.hmux.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].provider_id.as_str(), "claude");
    assert_ne!(
        requests[2].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );
    assert!(named_modes(&requests[2]).is_empty());
    let typed = prompts.requests();
    assert_eq!(typed.len(), 2);
    assert_eq!(typed[1].session.provider_id.as_str(), "claude");
    assert_eq!(
        typed[1].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    for told in [
        "Until now it ran on Codex; the person moved it to Claude Code.",
        "Now add a header row.",
        "The header row is in.",
    ] {
        assert!(typed[1].handoff.contains(told), "{}", typed[1].handoff);
    }
    assert_eq!(fs::read(&first).unwrap(), first_was);

    // Claude names its conversation once it runs, and its binding learns it.
    // "Tell the agent again" then goes to that conversation, which was never
    // told anything: its Host takes the handover, once.
    let target = latest_session(&fixture.hmux);
    let selection = store.agent_runtime_selection(agent_id).await.unwrap();
    let selection = selection.unwrap();
    let authority = store.agent_checkpoint_binding_authority(agent_id).await;
    let authority = authority.unwrap().unwrap();
    let new = "019f0000-0000-7000-8000-0000000000c1";
    state_reporter::report_conversation(
        &fixture.hmux,
        &target,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
        Some(new),
    );
    let authority = agent_runtime_transition_apply::record_native_provider_conversation_id(
        state, authority, new,
    )
    .await
    .unwrap();
    let notice = async |state: &ServiceState| {
        inspect(state, agent_id).await["receipt"]["scheduleNotice"].clone()
    };
    assert_eq!(
        notice(state).await,
        json!({ "state": "uncertain", "revision": 1, "handover": true })
    );
    fixture.state.workflow_prompt_deliverer =
        Arc::new(workflow_launch::HmuxWorkflowPromptDeliverer::new(
            fixture.hmux.discovery.clone(),
            fixture.state.agent_providers.clone(),
        ));
    let state = &fixture.state;
    let again = async || {
        agent_runtime_transition_apply::schedule_notice::retry(state, &selection, &authority, 1)
            .await
    };
    let told = again().await.unwrap();
    assert_eq!(told["receipt"]["state"], "written_to_pty");
    assert_eq!(
        told["receipt"]["terminalEpoch"],
        target.terminal_epoch.as_str()
    );
    assert!(notice(state).await.is_null());
    assert_eq!(
        again().await.unwrap_err().code,
        "agent_runtime_native_changed"
    );
    fixture.close("provider-back").await;
}

/// Trust given once a terminal's program has exited by itself starts no other.
// It ends the program with a Unix signal.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminal_that_exits_takes_its_folder_question_with_it_uses_real_hmux() {
    use super::super::provider_move_tests::{folder_questions, try_answer, use_personal_logins};

    let mut fixture = claude_at_a_limit("provider-exit", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let root = fixture.account.ancestors().nth(2).unwrap().to_owned();
    let trust = use_personal_logins(&mut fixture.state, &root);
    trust.given.store(false, Ordering::SeqCst);
    let state = &fixture.state;
    fixture.write_records(&[asked_for_semicolons()]);
    agent_runtime_transition_apply::apply(state, "move-untrusted", ask())
        .await
        .unwrap_err();
    let asked = folder_questions(state).await;
    assert_eq!(asked.len(), 1);
    let running = fixture.hmux.session(&fixture.source);
    super::native_conversation_resume_tests::kill(&running.provider_process);
    RealHmux::assert_exited(&running).await;
    trust.given.store(true, Ordering::SeqCst);
    let late = try_answer(state, &asked[0], "go_on").await;
    assert_eq!(late.unwrap_err().code, "agent_spawn_operation_not_found");
    assert!(folder_questions(state).await.is_empty());
    assert_eq!(fixture.hmux.requests().len(), 1);
    fixture.close("provider-exit").await;
}

/// After a change whose new session didn't start, a move to Codex (#2857) is
/// refused while the conversation can't be read, and goes on once it can.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminals_move_after_a_failed_change_needs_its_conversation_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("parked-move", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    let state = &fixture.state;
    let original = fixture.hmux.session(&fixture.source);
    fixture
        .hmux
        .refuse_next_launch("initial_prompt_launch_unsupported");
    let failed = agent_runtime_transition_apply::apply(
        state,
        "failed-change",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            target_execution_profile: None,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(
                    dure_app::AgentSpawnModelSelectionV1::parse("claude-opus-5-5").unwrap(),
                ),
                effort: None,
                permission_mode: None,
            }),
            target_provider_id: None,
            ..ask()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(failed.code, "agent_runtime_repair_required", "{failed:?}");
    RealHmux::assert_exited(&original).await;
    let parked = async || {
        state
            .store
            .active_agent_runtime_transition(&fixture.agent_id)
            .await
            .unwrap()
    };
    let waiting = parked().await.unwrap();
    let launches = fixture.hmux.requests().len();
    let after = || agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        expected_operation_id: Some(waiting.intent.operation_id.clone()),
        ..ask()
    };

    let unread = agent_runtime_transition_apply::apply(state, "parked-unread", after())
        .await
        .unwrap_err();
    assert_eq!(
        unread.code,
        "agent_runtime_provider_conversation_unavailable"
    );
    assert_eq!(
        parked().await.unwrap().intent.operation_id,
        waiting.intent.operation_id
    );
    assert_eq!(fixture.hmux.requests().len(), launches);

    fixture.write_records(&[asked_for_semicolons()]);
    agent_runtime_transition_apply::apply(state, "parked-move", after())
        .await
        .unwrap();
    let requests = fixture.hmux.requests();
    assert_eq!(requests.last().unwrap().provider_id.as_str(), "codex");
    let typed = fixture.prompts.requests();
    assert!(
        typed
            .last()
            .unwrap()
            .handoff
            .contains("Export as CSV with semicolons.")
    );
    fixture.close("parked-move").await;
}

/// A backend that quits between the source's stop and the target's start
/// (#2857) finishes the move once one is back: in Codex's terminal, told once,
/// and the source never starts again. Where the new terminal's Host still
/// holds what it is told as that backend quits too, the next one says that it
/// may not have arrived.
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run pnpm test:hmux-native-account-recovery"]
async fn a_terminals_move_cut_off_after_its_stop_finishes_in_codexs_terminal_uses_real_hmux() {
    let mut fixture = claude_at_a_limit("cut-move", 3 * 60 * 60 * 1000).await;
    let ask = codex_to_go_on_with(&mut fixture).await;
    // More than a terminal takes as one prompt, with keys it refuses.
    let long = |n: usize| {
        let text = format!("{n}번 \u{1b}[31m빨강\r\n{}", "가".repeat(4000));
        json!({ "type": "user", "sessionId": CONVERSATION,
            "message": { "role": "user", "content": text } })
    };
    let mut records: Vec<_> = (1..=8).map(long).collect();
    records.push(asked_for_semicolons());
    fixture.write_records(&records);
    let ClaudeAtALimit {
        hmux,
        mut state,
        agent_id,
        source,
        ..
    } = fixture;
    let prompts = FakePromptDeliverer::new(vec![
        DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
        DeliveryOutcome::Fail("hmux_agent_prompt_uncertain", true),
    ]);
    state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let original = hmux.session(&source);
    hmux.defer_next_launch("qa_target_launch_deferred");
    let cut = agent_runtime_transition_apply::apply(&state, "cut-move", ask())
        .await
        .unwrap_err();
    assert_eq!(cut.code, "qa_target_launch_deferred", "{cut:?}");
    RealHmux::assert_exited(&original).await;
    assert!(prompts.requests().is_empty());

    // Another backend opens the same store.
    state.store = Arc::new(
        SqliteDomainStore::open(hmux.root.join("domain.sqlite"))
            .await
            .unwrap(),
    );
    let mut state = Arc::new(state);
    let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(&state)));
    let told = eventually(async || {
        inspect(&state, &agent_id).await["state"] == "stable" && !prompts.requests().is_empty()
    })
    .await;
    recovery.abort();
    let _ = recovery.await;
    told.expect("recovery finishes the move and tells the Agent");

    let providers = hmux
        .requests()
        .iter()
        .map(|request| request.provider_id.as_str().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(providers, ["claude", "codex", "codex"]);
    let typed = prompts.requests();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].session.provider_id.as_str(), "codex");
    assert!(typed[0].handoff.contains("Export as CSV with semicolons."));
    typed[0].validate().unwrap();
    assert!(typed[0].handoff.contains("8번 [31m빨강\n가"));
    let notice = async |state: &ServiceState| {
        inspect(state, &agent_id).await["receipt"]["scheduleNotice"].clone()
    };
    assert!(notice(&state).await.is_null(), "it is on its way");
    Arc::get_mut(&mut state)
        .expect("recovery let go of the state")
        .first_prompts = Default::default();
    assert_eq!(
        notice(&state).await,
        json!({ "state": "uncertain", "revision": 1, "handover": true })
    );
    // Told again, it is as short.
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    agent_runtime_transition_apply::schedule_notice::retry(&state, &selection, &authority, 1)
        .await
        .unwrap_err();
    let again = prompts.requests();
    assert_eq!(again.len(), 2);
    again[1].validate().unwrap();
    assert!(again[1].handoff.contains("Export as CSV with semicolons."));
    assert_eq!(notice(&state).await["state"], "uncertain");
    // The Host typed it after that backend had ended.
    state
        .first_prompts
        .answered(&typed[0].session, crate::first_prompt::FirstPrompt::Written);
    assert!(notice(&state).await.is_null());
    agent_runtime_close_apply::apply(
        &state,
        "close-cut-move-fixture",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
    .unwrap();
}
