//! The Chat agents a usage limit stopped, as `agent_recovery.waits` and the
//! phone's hub list them, with when their limit resets (#4588).
use super::*;
use dure_app::{
    AgentRestAfterFailureV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelineMutationV1, AgentTurnFailureReasonV1,
};

const HOUR_MS: i64 = 60 * 60 * 1000;

/// A Claude Chat agent on the default login, which its account's limit
/// stopped, and what the account's usage check last read.
struct Stopped {
    _root: TempDir,
    state: Arc<ServiceState>,
    binding: AgentInteractionBindingV1,
    /// The whole second the readings' resets count from.
    now_ms: i64,
    sequence: i64,
}

/// One full or partly used window: its kind, its model, the share used and
/// the hours until it resets.
type Window = (&'static str, Option<&'static str>, f64, i64);

impl Stopped {
    /// `reported` is the reset the provider named for the failed turn.
    async fn new(model: Option<&str>, windows: &[Window], reported: Option<i64>) -> Self {
        let now_ms = now_ms().unwrap() / 1000 * 1000;
        let windows: Vec<_> = windows
            .iter()
            .map(|(kind, model, used, hours)| {
                json!({"id": kind, "kind": kind, "model": model, "usedPercent": used,
                    "resetsAt": now_ms / 1000 + hours * 3600})
            })
            .collect();
        let (root, state, _, agent_id) = recovery_pool_fixture_on(
            "claude",
            model,
            &["other"],
            &[],
            |state, home| {
                logins_signed_in(state, home);
                if windows.is_empty() {
                    return false;
                }
                let path = home.join("claude-usage-snapshots.json");
                let read = json!({"credentialId": null, "capturedAt": now_ms / 1000 - 10,
                    "attemptedAt": now_ms / 1000 - 10, "error": null, "windows": windows});
                fs::write(
                    &path,
                    json!({"schemaVersion": 1, "snapshots": [read]}).to_string(),
                )
                .unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
                false
            },
            reported,
        )
        .await;
        let binding = state
            .store
            .agent_interaction_for_agent(&agent_id)
            .await
            .unwrap()
            .unwrap();
        Self {
            _root: root,
            state,
            binding,
            now_ms,
            sequence: 1,
        }
    }

    /// The next event of its provider, as rows of the message `input`.
    async fn commit(&mut self, input: &str, rows: Vec<(&str, AgentTimelineItemBodyV1)>) {
        self.sequence += 1;
        let at_ms = now_ms().unwrap();
        let mutations = rows
            .into_iter()
            .map(|(id, body)| AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new(id).unwrap(),
                    turn_id: Some(
                        dure_app::AgentTurnIdV1::new(format!("turn-of-{input}")).unwrap(),
                    ),
                    client_message_id: Some(dure_app::AgentClientMessageIdV1::new(input).unwrap()),
                    provider_message_id: None,
                    body,
                    created_at_ms: at_ms,
                },
            })
            .collect();
        self.state
            .agent_conversations
            .service()
            .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                event: dure_app::AgentProviderEventIdentityV1 {
                    runtime: self.binding.runtime.clone(),
                    sequence: self.sequence,
                },
                source_fingerprint: format!("limit-event-{}", self.sequence),
                recorded_at_ms: at_ms,
                mutations,
            })
            .await
            .unwrap();
    }

    /// A turn that `reason` stops, with what the provider said.
    async fn fails(&mut self, input: &str, reason: &str, words: &str) {
        let message = AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: "Go on".into(),
        };
        let (asked, started) = (format!("asked-{input}"), format!("started-{input}"));
        let (said, failed) = (format!("said-{input}"), format!("failed-{input}"));
        self.commit(
            input,
            vec![
                (asked.as_str(), message),
                (
                    started.as_str(),
                    lifecycle(AgentTimelineLifecycleStateV1::TurnStarted, None),
                ),
                (
                    said.as_str(),
                    AgentTimelineItemBodyV1::Error {
                        code: dure_app::AGENT_PROVIDER_ERROR_CODE_V1.into(),
                        message: words.into(),
                    },
                ),
                (
                    failed.as_str(),
                    lifecycle(AgentTimelineLifecycleStateV1::TurnFailed, Some(reason)),
                ),
            ],
        )
        .await;
    }

    /// The Chat agents the backend lists at a limit, once the feed of every
    /// client has read the conversation.
    async fn listed(&self) -> Value {
        self.seen().await;
        self.waits().await["chatLimitsReached"].take()
    }

    async fn seen(&self) {
        crate::agent_conversation_activity::observe(
            &self.state.store,
            &self.state.agent_conversation_runtimes,
            &self.binding.agent_id,
        )
        .await
        .unwrap()
        .unwrap();
    }

    async fn waits(&self) -> Value {
        waits(&self.state).await
    }

    /// It as the list names it: stopped by `failure` until `hours` from now.
    fn at_limit(&self, failure: &str, hours: i64) -> Value {
        let epoch = dure_phone_hub::row_state::chat_count(
            self.binding.interaction_session_id.as_str(),
            self.binding.timeline_epoch.as_str(),
        );
        json!([{"agentId": self.binding.agent_id, "terminalEpoch": epoch,
            "attentionId": failure, "resetsAtMs": self.now_ms + hours * HOUR_MS}])
    }
}

impl Stopped {
    /// As [`Self::at_limit`], at the own limit of `models`.
    fn at_models_limit(&self, hours: i64, models: &str) -> Value {
        let mut listed = self.at_limit("limited-failure", hours);
        listed[0]["models"] = models.into();
        listed
    }
}

fn lifecycle(
    state: AgentTimelineLifecycleStateV1,
    detail: Option<&str>,
) -> AgentTimelineItemBodyV1 {
    AgentTimelineItemBodyV1::Lifecycle {
        state,
        detail: detail.map(str::to_owned),
    }
}

async fn waits(state: &Arc<ServiceState>) -> Value {
    let mut answer = request_over_test_connection(
        Arc::clone(state),
        "agent_recovery.waits",
        "account_recovery.waits.v1",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    answer["result"].take()
}

/// The agent runs again once the last full window that holds it resets, which
/// is what its row says, as its alert does. It is listed apart from the terminal agents, whose
/// list older apps draw rows by.
#[tokio::test]
async fn a_chat_agent_at_its_accounts_limit_is_listed_with_the_reset() {
    let agent = Stopped::new(
        Some("claude-fable-5-2"),
        &[
            ("fiveHour", None, 100.0, 2),
            ("weekly", None, 100.0, 9),
            ("modelWeekly", Some("Fable"), 100.0, 90),
        ],
        None,
    )
    .await;
    assert_eq!(agent.listed().await, agent.at_models_limit(90, "Fable"));
    assert_eq!(agent.waits().await["limitsReached"], json!([]));
    assert_eq!(
        crate::chat_limits::resets(&agent.state, agent.now_ms).await,
        [(
            agent.binding.agent_id.to_string(),
            u64::try_from(agent.now_ms + 90 * HOUR_MS).unwrap()
        )]
        .into(),
        "the hub serves the same time"
    );
}

/// One model's own limit resets when that model's window does. Where the
/// agent is set to no model, only a full window over every model says so.
#[tokio::test]
async fn a_chat_agent_at_one_models_limit_is_listed_with_that_models_reset() {
    let windows = [
        ("weekly", None, 57.0, 9),
        ("modelWeekly", Some("Fable"), 100.0, 90),
        ("modelWeekly", Some("Opus"), 100.0, 40),
    ];
    let agent = Stopped::new(Some("claude-fable-5-2"), &windows, None).await;
    assert_eq!(agent.listed().await, agent.at_models_limit(90, "Fable"));

    let agent = Stopped::new(None, &windows, None).await;
    assert_eq!(agent.listed().await, Value::Null, "which model is unknown");
}

/// The reset the provider reported with the failure needs no reading of the
/// account's usage, and comes before one.
#[tokio::test]
async fn a_chat_agent_is_listed_with_the_reset_its_provider_reported() {
    let reported = now_ms().unwrap() / 1000 * 1000 + 3 * HOUR_MS;
    let readings: [&[Window]; 2] = [&[], &[("weekly", None, 100.0, 9)]];
    for windows in readings {
        let agent = Stopped::new(None, windows, Some(reported)).await;
        assert_eq!(agent.listed().await[0]["resetsAtMs"], reported);
        let listed = crate::chat_limits::reached(&agent.state, reported).await;
        assert!(listed.is_empty(), "the time has passed");
    }
}

/// Without a reading or a reported reset nothing says when, and a reset that
/// has passed holds nobody.
#[tokio::test]
async fn a_chat_agent_with_no_reading_or_a_reset_that_passed_is_not_listed() {
    let agent = Stopped::new(None, &[], None).await;
    assert_eq!(agent.listed().await, Value::Null);

    let agent = Stopped::new(None, &[("weekly", None, 100.0, -1)], None).await;
    assert_eq!(agent.listed().await, Value::Null);

    let agent = Stopped::new(None, &[("weekly", None, 100.0, 9)], None).await;
    assert_eq!(agent.listed().await, agent.at_limit("limited-failure", 9));
    let resets = agent.now_ms + 9 * HOUR_MS;
    let listed = async |at| crate::chat_limits::reached(&agent.state, at).await.len();
    assert_eq!(listed(resets - 1).await, 1);
    assert_eq!(listed(resets).await, 0, "the time has passed");
}

/// The next turn ends it, also before any feed read the conversation again.
#[tokio::test]
async fn a_chat_agent_that_goes_on_is_listed_no_more() {
    let mut agent = Stopped::new(None, &[("weekly", None, 100.0, 9)], None).await;
    assert_eq!(agent.listed().await, agent.at_limit("limited-failure", 9));
    let message = AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::User,
        markdown: "Go on".into(),
    };
    agent
        .commit(
            "next",
            vec![
                ("asked-next", message),
                (
                    "started-next",
                    lifecycle(AgentTimelineLifecycleStateV1::TurnStarted, None),
                ),
            ],
        )
        .await;
    assert_eq!(agent.waits().await["chatLimitsReached"], Value::Null);
    let stopped = || {
        agent
            .state
            .agent_conversation_runtimes
            .stopped_at_limit()
            .len()
    };
    assert_eq!(stopped(), 1, "no feed has read it yet");
    agent.seen().await;
    assert_eq!(stopped(), 0, "its conversation is read for this no more");
}

/// Only an agent at a limit is read for one: any other failure leaves it out
/// of what is read at all.
#[tokio::test]
async fn a_chat_agent_another_failure_stopped_is_not_read_for_a_limit() {
    let mut agent = Stopped::new(None, &[("weekly", None, 100.0, 9)], None).await;
    agent
        .fails("next", "provider_error", "API Error: 500")
        .await;
    assert_eq!(agent.listed().await, Value::Null);
    let runtimes = &agent.state.agent_conversation_runtimes;
    assert!(runtimes.stopped_at_limit().is_empty());
}

/// The limit of the account it left doesn't hold it, though the failed turn
/// stays its last.
#[tokio::test]
async fn a_chat_agent_moved_to_another_account_is_listed_no_more() {
    let resets_at_s = now_ms().unwrap() / 1000 + 3600;
    let (_root, state, _, agent_id) = recovery_pool_fixture(&["other"], &[], |_, home| {
        let read = |id: Option<&str>| {
            json!({"credentialId": id, "capturedAt": resets_at_s - 3700,
                "attemptedAt": resets_at_s - 3700, "error": null,
                "rateLimits": [{"limitId": "codex", "usedPercent": 100, "resetsAt": resets_at_s}]})
        };
        fs::write(
            home.join("codex-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": [read(None), read(Some("other"))]}).to_string(),
        )
        .unwrap();
        false
    })
    .await;
    let listed = async || {
        let runtimes = &state.agent_conversation_runtimes;
        crate::agent_conversation_activity::observe(&state.store, runtimes, &agent_id)
            .await
            .unwrap()
            .unwrap();
        waits(&state).await["chatLimitsReached"].take()
    };
    assert_eq!(listed().await[0]["resetsAtMs"], resets_at_s * 1000);
    switch_to_first_account(&state, &agent_id, "a-person-switches").await;
    assert_eq!(listed().await, Value::Null);
}

/// Resting after its limit stopped it doesn't settle that: its row still
/// says so. A backend that started since reads it from the rest's own record.
#[tokio::test]
async fn a_chat_agent_that_rests_after_its_limit_is_still_listed() {
    let agent = Stopped::new(None, &[("weekly", None, 100.0, 9)], None).await;
    let selection = agent
        .state
        .store
        .agent_runtime_selection(&agent.binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let at_ms = agent.binding.updated_at_ms + 1;
    let operation_id = OperationIdV1::new("rest-1").unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: "rest-key-1".into(),
        source: selection.clone(),
        source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: agent.binding.clone(),
        },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
            agent.binding.provider_conversation_ref.clone(),
        )
        .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        target_execution_profile: selection.execution_profile,
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: at_ms,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    let failure = AgentRestAfterFailureV1 {
        reason: Some(AgentTurnFailureReasonV1::UsageLimit),
    };
    let admitted = agent
        .state
        .store
        .admit_agent_rest(&intent, Some(failure))
        .await
        .unwrap();
    agent
        .state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: at_ms + 1,
        })
        .await
        .unwrap();
    assert_eq!(agent.listed().await, agent.at_limit("limited-failure", 9));
}
