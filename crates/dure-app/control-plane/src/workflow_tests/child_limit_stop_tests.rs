//! What the agent that started a Run hears when the Run stops at its
//! provider's limit (#2672): that it was the limit, when it resets, and
//! whether account recovery continues the Run by itself.
use super::child_result_delivery_tests::{
    ChatConversation, PARENT_SESSION, PARENT_WORKSPACE, move_child_to_chat, parent_message,
    report_child, spawn_child_linked_to,
};
use super::*;
use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
use dure_app::{
    AgentNativeFailureObservationV1, AgentNativeTurnFailureV1, AgentRecoveryStopV1,
    AgentRecoveryStore as _, AgentSpawnJournalReceiptV1, AgentSpawnParentV1,
    AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelineMutationV1, AgentTurnFailureReasonV1, ProviderRecoveryPolicyPutV1,
    ProviderRecoveryStore as _,
};

const MINUTE_MS: i64 = 60 * 1_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;

/// The rows of a turn the provider stopped for `reason`, as a chat bridge
/// commits them: the reset it named, if any, then the failure.
pub(super) fn limited_turn(
    chat: &ChatConversation,
    id: &str,
    reason: &str,
    resets_at_ms: Option<i64>,
) -> Vec<AgentTimelineMutationV1> {
    let mut rows = vec![
        chat.message(
            &format!("user-{id}"),
            AgentTimelineMessageRoleV1::User,
            "Fix #12",
        ),
        chat.lifecycle(
            &format!("started-{id}"),
            AgentTimelineLifecycleStateV1::TurnStarted,
        ),
    ];
    rows.extend(resets_at_ms.map(|resets_at_ms| {
        chat.row(
            &format!("reset-{id}"),
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                value: json!({ "resetsAtMs": resets_at_ms }),
            },
        )
    }));
    rows.push(chat.row(
        &format!("failed-{id}"),
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some(reason.into()),
        },
    ));
    rows
}

/// The rows of a turn a lost connection cut off at `cut_at_ms`, as the Claude
/// bridge commits them: why, what Claude said, then the failure.
pub(super) fn cut_off_turn(
    chat: &ChatConversation,
    cut_at_ms: i64,
) -> Vec<AgentTimelineMutationV1> {
    let cause = dure_app::AgentTurnFailureCauseV1 {
        error: Some("server_error".into()),
        status: None,
        required_runtime_version: None,
    };
    let words = AgentTimelineItemBodyV1::Error {
        code: dure_app::AGENT_PROVIDER_ERROR_CODE_V1.into(),
        message: "Connection error.".into(),
    };
    let mut rows = vec![
        chat.message("cut-user", AgentTimelineMessageRoleV1::User, "Fix #12"),
        chat.row("cut-cause", cause.into_body("provider.claude")),
        chat.row("cut-words", words),
        chat.lifecycle("cut-failed", AgentTimelineLifecycleStateV1::TurnFailed),
    ];
    for row in &mut rows {
        let AgentTimelineMutationV1::Append { item } = row else {
            unreachable!()
        };
        item.created_at_ms = cut_at_ms;
    }
    rows
}

/// A terminal lead and the Run it started, with what the lead was told of it.
struct LimitedChild {
    _root: TempDir,
    _repository: TempDir,
    state: ServiceState,
    context: Value,
    child: AgentSpawnJournalReceiptV1,
    prompts: FakePromptDeliverer,
    deliveries: ChildResultDeliveries,
}

impl LimitedChild {
    async fn new() -> Self {
        Self::of("codex").await
    }

    /// A Run of `provider`.
    async fn of(provider: &str) -> Self {
        let (root, mut state, _launcher, prompts) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed; 4],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let executable = crate::fixture_programs::shell();
        let executable = executable.to_str().unwrap();
        match provider {
            "claude" => {
                state.agent_providers = Arc::new(
                    provider_extension::test_bundled_provider_registry(provider, executable, false),
                );
            }
            "opencode" | "kilocode" => {
                state.agent_providers = Arc::new(
                    provider_extension::test_launcher_provider_registry(provider, executable),
                );
            }
            _ => {}
        }
        let (child, repository) = spawn_child_linked_to(
            &state,
            json!({
                "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE },
                "providerId": provider,
            }),
        )
        .await;
        let deliveries = ChildResultDeliveries::new(&state);
        Self {
            _root: root,
            _repository: repository,
            state,
            context,
            child,
            prompts,
            deliveries,
        }
    }

    async fn authority(&self) -> AgentCheckpointBindingAuthorityV1 {
        self.state
            .store
            .agent_checkpoint_binding_authority(&self.child.plan.agent_id)
            .await
            .unwrap()
            .unwrap()
    }

    /// Show a settled terminal failure and return its outcome marker.
    async fn shows_failure(&self, reason: &str) -> String {
        let authority = self.authority().await;
        let attention = ("error", Some("attention-3"));
        report_child(&self.state, &authority, "ready", "waiting", attention, "0");
        let shown = self
            .state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id));
        let mut host: Value = serde_json::from_str(&fs::read_to_string(&shown).unwrap()).unwrap();
        host["provider_id"] = json!(self.child.plan.request.provider_id);
        host["agentRuntimeState"]["turn_failure"] = json!(reason);
        host["capabilities"] =
            json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]);
        fs::write(&shown, host.to_string()).unwrap();
        format!("error:{}:0:attention-3", authority.terminal_epoch)
    }

    async fn in_chat(&self) -> ChatConversation {
        ChatConversation {
            binding: move_child_to_chat(&self.state, &self.child.plan.agent_id).await,
            sequence: 0,
        }
    }

    /// Account recovery for the child's provider, with no other account to
    /// move to.
    async fn continues_after_a_reset(&self) {
        self.state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: ProviderIdV1::new("codex").unwrap(),
                    expected_revision: 0,
                    idempotency_key: "continue-after-reset".into(),
                    enabled: false,
                    accounts: Vec::new(),
                    continue_after_reset: true,
                    groups: Vec::new(),
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                1,
            )
            .await
            .unwrap();
    }

    async fn tick(&mut self) {
        child_result_delivery::tick(&self.state, &mut self.deliveries)
            .await
            .unwrap();
    }

    fn told(&self) -> usize {
        self.prompts.requests().len()
    }

    /// The title and text of the Message about the outcome `marker` names.
    async fn message(&self, marker: &str) -> (String, String) {
        let parent = ChildParent::Session(AgentSpawnParentV1 {
            session_id: PARENT_SESSION.into(),
            workspace_id: PARENT_WORKSPACE.into(),
        });
        let id = child_result_delivery::interaction_id(&self.child.operation_id, &parent, marker);
        let message = parent_message(&self.state, &self.context, &id).await;
        let text = |field: &str| message["common"][field].as_str().unwrap().to_owned();
        (text("title"), text("descriptionMarkdown"))
    }
}

/// With recovery off, nothing continues a child its provider's weekly limit
/// stopped, so its lead is told at once, with the reset the provider named
/// and that the reset alone starts nothing.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_lead_hears_when_the_limit_that_stopped_its_child_resets() {
    let mut run = LimitedChild::new().await;
    let mut chat = run.in_chat().await;
    let resets_at_ms = chat.at_ms() + 70 * HOUR_MS;
    chat.commit(
        &run.state,
        limited_turn(&chat, "1", "rate_limit", Some(resets_at_ms)),
    )
    .await;
    run.tick().await;

    let (title, body) = run.message("error:child-chat:failed-1").await;
    assert_eq!(title, "fix-12 stopped at its provider's limit");
    assert!(
        body.starts_with(&format!(
            "Your child Run **fix-12** stopped at its provider's limit and is waiting. \
             The limit resets at {}. Account recovery does not continue it, and the reset \
             alone does not start it again.\n",
            utc_minute(resets_at_ms)
        )),
        "{body}"
    );
    assert!(body.contains("outcome `error`"), "{body}");

    // The lead is told once, also by a restarted control plane.
    run.tick().await;
    run.deliveries = ChildResultDeliveries::new(&run.state);
    run.tick().await;
    assert_eq!(run.told(), 1);
}

/// A client reads which login a limit is about beside the page, so that the
/// Agent's move to another one never credits it there (#4493). A failure no
/// account answers names none.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_read_names_the_login_a_limit_is_about() {
    for (reason, named) in [("usage_limit", true), ("provider_error", false)] {
        let run = LimitedChild::new().await;
        let mut chat = run.in_chat().await;
        chat.commit(&run.state, limited_turn(&chat, "1", reason, None))
            .await;
        let read = crate::child_result_notices::serve(
            &run.state,
            crate::agent_conversation_api::READ_OPERATION,
            &json!({
                "schemaVersion": 1,
                "interactionSessionId": chat.binding.interaction_session_id,
                "direction": "tail",
                "cursor": null,
                "limit": 1,
            }),
            crate::agent_conversation_api::ReadForm::V10,
            None,
        )
        .await
        .expect("a read is the conversation's to answer")
        .expect("reads");

        assert_eq!(read["read"]["page"]["latestFailure"]["reason"], reason);
        let login = json!({
            "providerId": chat.binding.provider_id,
            "credentialReferenceId": chat.binding.execution_profile.reference_id(),
        });
        assert_eq!(read.get("failedOn"), named.then_some(&login), "{reason}");
    }
}

/// A failure that is no limit reads as it did.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_child_that_failed_for_another_reason_is_not_said_to_be_at_a_limit() {
    let mut run = LimitedChild::new().await;
    let mut chat = run.in_chat().await;
    chat.commit(&run.state, limited_turn(&chat, "1", "provider_error", None))
        .await;
    run.tick().await;
    let (title, body) = run.message("error:child-chat:failed-1").await;
    assert_eq!(title, "fix-12 stopped on an error");
    assert!(
        body.starts_with("Your child Run **fix-12** stopped on an error and is waiting.\n"),
        "{body}"
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_lead_hears_once_for_repeated_observations_of_a_terminal_limit() {
    for provider in ["opencode", "kilocode"] {
        for reason in ["usage_limit", "rate_limit"] {
            let mut run = LimitedChild::of(provider).await;
            let marker = run.shows_failure(reason).await;
            run.tick().await;
            run.tick().await;
            let (title, body) = run.message(&marker).await;
            assert_eq!(title, "fix-12 stopped at its provider's limit");
            assert!(
                body.contains("When the limit resets is not known here."),
                "{body}"
            );
            assert_eq!(run.told(), 1, "{provider} {reason}");
        }
    }
}

/// A Claude terminal's provider error may be one recovery goes on after, so
/// its lead hears of it only once recovery had the time to take it up.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_lead_hears_of_a_claude_terminals_error_once_recovery_left_it() {
    let mut run = LimitedChild::of("claude").await;
    let marker = run.shows_failure("provider_error").await;
    run.tick().await;
    assert_eq!(run.told(), 0);
    run.deliveries.minutes_later(1);
    run.tick().await;
    let (title, _) = run.message(&marker).await;
    assert_eq!(title, "fix-12 stopped on an error");
    assert_eq!(run.told(), 1);
}

/// While recovery goes on after the error the lead hears nothing, and once
/// when it gives up (#4529).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_lead_hears_once_that_recovery_gave_up_on_a_passing_fault() {
    let mut run = LimitedChild::of("claude").await;
    let marker = run.shows_failure("provider_error").await;
    run.tick().await;
    let now = now_ms().unwrap();
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: run.authority().await.terminal_epoch,
        attention_id: "attention-3".into(),
        reason: AgentTurnFailureReasonV1::ProviderError,
        observed_at_ms: now,
        turn_completed_count: Some(0),
        limit_resets_at_ms: None,
        source_credential_generation: None,
        go_on_window: None,
    };
    let attempt = run
        .state
        .store
        .prepare_agent_recovery(
            &run.child.plan.agent_id,
            now,
            Some(
                AgentNativeFailureObservationV1 {
                    passes: true,
                    ..(&failure).into()
                }
                .into(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
    run.deliveries.minutes_later(5);
    run.tick().await;
    assert_eq!(run.told(), 0);

    run.state
        .store
        .stop_agent_recovery(attempt.attempt_id(), &AgentRecoveryStopV1::Exhausted)
        .await
        .unwrap();
    run.deliveries.minutes_later(1);
    for _ in 0..2 {
        run.tick().await;
        assert_eq!(run.told(), 1);
    }
    let (title, _) = run.message(&marker).await;
    assert_eq!(title, "fix-12 stopped on an error");
}

/// With recovery on, what it does with the stop decides what the lead
/// hears, so the lead is told once it has decided: here, that it continues
/// the child by itself after the reset.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_lead_hears_of_a_limit_once_recovery_has_decided_what_it_does() {
    let mut run = LimitedChild::new().await;
    run.continues_after_a_reset().await;
    let mut chat = run.in_chat().await;
    let resets_at_ms = chat.at_ms() + 2 * HOUR_MS;
    chat.commit(
        &run.state,
        limited_turn(&chat, "1", "usage_limit", Some(resets_at_ms)),
    )
    .await;
    run.tick().await;
    assert_eq!(run.told(), 0);

    let agent_id = run.child.plan.agent_id.clone();
    let attempt = run
        .state
        .store
        .prepare_agent_recovery(&agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    run.state
        .agent_conversations
        .publish_recovery_change(&agent_id)
        .await
        .unwrap();
    run.tick().await;
    let (title, body) = run.message("error:child-chat:failed-1").await;
    assert_eq!(title, "fix-12 stopped at its provider's limit");
    assert!(
        body.contains(&format!(
            "The limit resets at {}. Account recovery continues it by itself at {}.",
            utc_minute(resets_at_ms),
            utc_minute(attempt.resume_at_ms().unwrap())
        )),
        "{body}"
    );
    assert!(!body.contains("does not continue it"), "{body}");
    assert_eq!(run.told(), 1);
}

/// Recovery that never decides keeps a lead from hearing only for a moment.
/// Then the lead is told of the limit, and nothing of what recovery does.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_recovery_that_does_not_decide_never_silences_the_stop() {
    let mut run = LimitedChild::new().await;
    run.continues_after_a_reset().await;
    let mut chat = run.in_chat().await;
    chat.commit(
        &run.state,
        limited_turn(&chat, "1", "rate_limit", Some(chat.at_ms() + HOUR_MS)),
    )
    .await;
    run.tick().await;
    assert_eq!(run.told(), 0);
    run.deliveries.minutes_later(1);
    run.tick().await;
    let (_, body) = run.message("error:child-chat:failed-1").await;
    assert!(body.contains("The limit resets at "), "{body}");
    assert!(!body.contains("recovery"), "{body}");
    assert_eq!(run.told(), 1);
}

/// Recovery may continue a child while the parent is still kept from
/// hearing of its stop. A child that works again is no news, even when the
/// change was not announced before its next reading.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_child_recovery_continued_meanwhile_is_not_said_to_have_failed() {
    let mut run = LimitedChild::new().await;
    run.continues_after_a_reset().await;
    let mut chat = run.in_chat().await;
    chat.commit(
        &run.state,
        limited_turn(&chat, "1", "rate_limit", Some(chat.at_ms() + HOUR_MS)),
    )
    .await;
    run.tick().await;
    let next_turn = vec![
        chat.message("user-2", AgentTimelineMessageRoleV1::User, "Go on"),
        chat.lifecycle("started-2", AgentTimelineLifecycleStateV1::TurnStarted),
    ];
    chat.write_unannounced(&run.state, next_turn).await;
    run.deliveries.minutes_later(1);
    run.tick().await;
    assert_eq!(run.told(), 0);
}

/// A terminal child's Host says why its turn failed, and not when the limit
/// resets; this machine's usage readings do, where the app wrote them. Text
/// someone left at the child's prompt changes neither.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminal_child_at_its_limit_names_the_reset_this_machine_read() {
    for (read, unsent_text) in [(true, false), (true, true), (false, false)] {
        let mut run = LimitedChild::new().await;
        let home = run.state.descriptor.database_path.parent().unwrap();
        run.state.credential_profiles = Arc::new(
            provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
                home.to_path_buf(),
                Arc::clone(&run.state.store),
                Arc::new(
                    provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                        home.to_path_buf(),
                        Some(home.to_path_buf()),
                    ),
                ),
            ),
        );
        let authority = run
            .state
            .store
            .agent_checkpoint_binding_authority(&run.child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        let now_s = now_ms().unwrap() / 1_000;
        let resets_at_s = now_s + 3 * 60 * 60;
        if read {
            fs::write(
                home.join("codex-usage-snapshots.json"),
                json!({"schemaVersion": 1, "snapshots": [{
                    "credentialId": null, "capturedAt": now_s - 10,
                    "attemptedAt": now_s - 10, "error": null,
                    "rateLimits": [{"limitId": "codex", "usedPercent": 100.0,
                        "resetsAt": resets_at_s}]}]})
                .to_string(),
            )
            .unwrap();
        }
        report_child(
            &run.state,
            &authority,
            "ready",
            "waiting",
            ("error", Some("attention-3")),
            "0",
        );
        let shown = run
            .state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id));
        let mut host: Value = serde_json::from_str(&fs::read_to_string(&shown).unwrap()).unwrap();
        host["agentRuntimeState"]["turn_failure"] = json!("usage_limit");
        host["controllerInputPending"] = json!(unsent_text);
        fs::write(&shown, host.to_string()).unwrap();
        run.tick().await;

        let (title, body) = run
            .message(&format!("error:{}:0:attention-3", authority.terminal_epoch))
            .await;
        assert_eq!(title, "fix-12 stopped at its provider's limit");
        let reset = if read {
            format!("The limit resets at {}.", utc_minute(resets_at_s * 1_000))
        } else {
            "When the limit resets is not known here.".to_owned()
        };
        assert!(body.contains(&reset), "{body}");
        assert!(body.contains("`dure read fix-12`"), "{body}");
    }
}

/// A Chat child that a passing fault cut off is no news while recovery gets to
/// repair it (#4529). When it doesn't, its lead hears once, though nothing in
/// the conversation changed.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_lead_hears_once_of_a_cut_off_chat_nobody_repairs() {
    let mut run = LimitedChild::new().await;
    let mut chat = run.in_chat().await;
    let ends_ms = now_ms().unwrap() + 1_000;
    let cut_at_ms = ends_ms - dure_app::PASSING_FAULT_DECIDED_WITHIN_MS;
    let rows = cut_off_turn(&chat, cut_at_ms);
    chat.commit(&run.state, rows).await;
    run.tick().await;
    assert_eq!(run.told(), 0);

    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    // A computer that just woke gets to ask the provider first.
    run.tick().await;
    assert_eq!(run.told(), 0);
    run.deliveries.minutes_later(1);
    run.tick().await;
    run.tick().await;
    assert_eq!(run.told(), 1);
}
