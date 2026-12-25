//! A Chat that only a person's Resume can start again reads input queued for
//! it as waiting on that person, until that wait ends (#2662).
use super::*;
use crate::runtime_login_failures::WaitsFor;
use structured_provider_runtime::StructuredProviderRuntimeErrorKindV1 as Kind;

/// The Agent's activity. A relaunch running meanwhile may change its binding
/// between the reader's two reads, which the reader reports for a next read,
/// as the activity feed takes it.
async fn read(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> crate::agent_conversation_activity::AgentActivityV1 {
    for _ in 0..500 {
        match crate::agent_conversation_activity::observe(
            &state.store,
            &state.agent_conversation_runtimes,
            &binding.agent_id,
        )
        .await
        {
            Err(error) if error == "agent_activity_binding_changed" => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            observed => return observed.unwrap().unwrap(),
        }
    }
    panic!("the binding kept changing under every read");
}

/// Activity, attention and the attention's id, as every reader reads them.
async fn reading(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> (&'static str, &'static str, Option<String>) {
    let activity = read(state, binding).await;
    (activity.activity, activity.attention, activity.attention_id)
}

async fn queue(state: &ServiceState, binding: &AgentInteractionBindingV1, message: &str) {
    state
        .agent_conversations
        .deliver_input(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new(format!("turn-{message}")).unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new(message).unwrap(),
                input: "continue the work".into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
}

async fn withdraw(state: &ServiceState, binding: &AgentInteractionBindingV1, message: &str) {
    state
        .agent_conversations
        .cancel_queued(&dure_app::AgentCancelQueuedTurnV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            client_message_id: dure_app::AgentClientMessageIdV1::new(message).unwrap(),
            notice_revision: None,
        })
        .await
        .unwrap();
}

/// What `dure wait` and a Run's status read of the conversation.
async fn waited(state: &ServiceState, binding: &AgentInteractionBindingV1) -> (String, String) {
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let page = crate::agent_conversation_outcome::read_tail(&state.store, &current, 1)
        .await
        .unwrap()
        .unwrap();
    let observed = crate::agent_conversation_outcome::ConversationOutcome::read(
        &page,
        &state.agent_conversation_runtimes,
    )
    .observation(&current, None);
    (
        observed["activity"].as_str().unwrap().to_owned(),
        observed["attention"].as_str().unwrap().to_owned(),
    )
}

/// The reasons of the conversation's session exits, oldest first.
async fn exit_reasons(state: &ServiceState, binding: &AgentInteractionBindingV1) -> Vec<String> {
    crate::agent_conversation_outcome::read_tail(&state.store, binding, 64)
        .await
        .unwrap()
        .unwrap()
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                detail,
            } => {
                let detail: serde_json::Value =
                    serde_json::from_str(detail.as_deref().unwrap()).unwrap();
                Some(detail["reason"].as_str().unwrap().to_owned())
            }
            _ => None,
        })
        .collect()
}

/// Each refusal recovery stops trying a runtime on, or only a person
/// clears, leaves input queued for it waiting on a person, on the activity
/// feed and in what `dure wait` reads. Nothing of it is written to the
/// conversation. The wait ends with its episode: the input withdrawn, a
/// runtime that registers (a Resume that works), a binding that changed, a
/// stop (`forget`, which a stop's close calls: `runtime_close_recovery_tests`).
#[tokio::test]
async fn input_queued_for_a_runtime_only_a_resume_restarts_waits_on_a_person_until_it_ends() {
    for kind in [
        Kind::ExplicitRecoveryRequired,
        Kind::RequestInvalid,
        Kind::StopFailed,
        Kind::SourceBusy,
    ] {
        let (_root, mut state, binding, _) =
            selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
        let mut runtimes =
            structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
        runtimes
            .register(
                binding.provider_id.clone(),
                Arc::new(CountingStructuredRuntime {
                    supports_new_sessions: true,
                    attach_count: Arc::new(AtomicUsize::new(0)),
                    attach_error: Some(kind),
                }),
            )
            .unwrap();
        state.structured_runtimes = Arc::new(runtimes);
        queue(&state, &binding, "message-1").await;
        assert_eq!(
            reading(&state, &binding).await,
            ("working", "none", None),
            "{kind:?}"
        );
        let mut told = state.agent_conversations.service().subscribe();

        dispatch(&state, &recovery_request(&state, &binding))
            .await
            .unwrap_err();
        let code = "counting_structured_runtime_recovery_required";
        // A Resume repeats an invalid request; the others it tries again.
        let (waits_for, kind_name) = match kind {
            Kind::RequestInvalid => (WaitsFor::Person, "person"),
            _ => (WaitsFor::Resume, "resume"),
        };
        let waiting = read(&state, &binding).await;
        assert_eq!(
            (
                waiting.activity,
                waiting.attention,
                waiting.attention_id.as_deref()
            ),
            (
                "waiting",
                "error",
                Some(format!("{kind_name}:{code}:message-1").as_str())
            ),
            "{kind:?}"
        );
        assert_eq!(
            state
                .agent_conversation_runtimes
                .reattach_failure(&binding)
                .map(|failure| failure.waits_for),
            Some(waits_for),
            "{kind:?}"
        );
        assert_eq!(
            waited(&state, &binding).await,
            ("waiting".into(), "error".into()),
            "{kind:?}"
        );
        assert!(told.try_recv().is_ok(), "{kind:?}: the park told no reader");
        // Refused again, it is the same wait, told nobody again, and
        // nothing is written to the conversation either time.
        dispatch(&state, &recovery_request(&state, &binding))
            .await
            .unwrap_err();
        assert!(told.try_recv().is_err(), "{kind:?}");
        assert!(exit_reasons(&state, &binding).await.is_empty(), "{kind:?}");

        // Withdrawn, nothing waits; queued again, it is a new wait.
        withdraw(&state, &binding, "message-1").await;
        assert_eq!(
            reading(&state, &binding).await,
            ("waiting", "none", None),
            "{kind:?}"
        );
        queue(&state, &binding, "message-2").await;
        assert_eq!(
            reading(&state, &binding).await.2,
            Some(format!("{kind_name}:{code}:message-2")),
            "{kind:?}"
        );

        // A Resume that works registers a runtime: the input is work again.
        state
            .agent_conversation_runtimes
            .register(binding.clone(), Arc::new(RecordingCommands::default()))
            .unwrap();
        assert_eq!(
            reading(&state, &binding).await,
            ("working", "none", None),
            "{kind:?}"
        );
        assert_eq!(
            waited(&state, &binding).await,
            ("working".into(), "none".into()),
            "{kind:?}"
        );
        assert_eq!(
            state.agent_conversation_runtimes.reattach_failure(&binding),
            None
        );

        // Parked again, a binding that changed is another runtime.
        state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap();
        dispatch(&state, &recovery_request(&state, &binding))
            .await
            .unwrap_err();
        assert_eq!(reading(&state, &binding).await.1, "error", "{kind:?}");
        let moved = state
            .store
            .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                expected_binding_revision: binding.binding_revision,
                source: binding.runtime.clone(),
                source_execution_profile: binding.execution_profile.clone(),
                target: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime-moved".into(),
                    provider_epoch: "provider-moved".into(),
                },
                target_execution_profile: binding.execution_profile.clone(),
                provider_conversation_ref: binding.provider_conversation_ref.clone(),
                replaced_at_ms: binding.updated_at_ms + 2,
                target_provider_id: None,
            })
            .await
            .unwrap();
        assert_eq!(reading(&state, &moved).await.1, "none", "{kind:?}");

        // Parked on that one, a close that stopped the conversation ends it.
        dispatch(&state, &recovery_request(&state, &moved))
            .await
            .unwrap_err();
        assert_eq!(reading(&state, &moved).await.1, "error", "{kind:?}");
        state
            .agent_conversation_runtimes
            .forget_reattach_failure(&moved.interaction_session_id);
        assert_eq!(reading(&state, &moved).await.1, "none", "{kind:?}");
    }
}

/// One row per explicit recovery's code: it waits for a Resume only where a
/// Resume by itself starts the runtime again (#3870). Any other only repeats
/// its refusal, until someone fixed the cause.
#[tokio::test]
async fn an_explicit_recovery_waits_for_a_resume_only_where_one_starts_it_again() {
    use crate::claude_structured_runtime::ClaudeStructuredRuntimeErrorV1 as Claude;
    let (_root, state, binding, _) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
    queue(&state, &binding, "message-1").await;
    let codex = |code| {
        structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
            Kind::ExplicitRecoveryRequired,
            code,
        )
    };
    let claude = structured_provider_runtime::claude_error;
    for (refused, waits_for) in [
        (claude(Claude::RuntimeLaunchRequired), WaitsFor::Resume),
        (claude(Claude::HostAttachFailed), WaitsFor::Resume),
        (claude(Claude::HostAttachRecoveryRequired), WaitsFor::Resume),
        (claude(Claude::RelayReadinessFailed), WaitsFor::Resume),
        (
            claude(Claude::RelayReadinessRecoveryRequired),
            WaitsFor::Resume,
        ),
        (
            claude(Claude::ManagedCreateRecoveryRequired),
            WaitsFor::Resume,
        ),
        (claude(Claude::RuntimeNoRoom), WaitsFor::Person),
        (claude(Claude::RuntimeChanged), WaitsFor::Person),
        (
            codex("managed_provider_recovery_required"),
            WaitsFor::Person,
        ),
        (
            codex("managed_provider_managed_create_rejected"),
            WaitsFor::Person,
        ),
    ] {
        assert_eq!(refused.kind, Kind::ExplicitRecoveryRequired);
        assert!(crate::agent_runtime_recovery::keep_refusal(&state, &binding, &refused).await);
        let kept = state
            .agent_conversation_runtimes
            .reattach_failure(&binding)
            .unwrap();
        assert_eq!(
            (kept.reason_code.as_str(), kept.waits_for),
            (refused.code.as_str(), waits_for)
        );
        state
            .agent_conversation_runtimes
            .forget_reattach_failure(&binding.interaction_session_id);
    }
}

/// The start hold of a conversation whose starts kept failing ends by
/// itself (#3099), so input queued for it doesn't wait on a person.
#[tokio::test]
async fn the_start_hold_is_no_wait_on_a_person() {
    let (_root, state, binding, _) =
        selected_codex_recovery_fixture(AgentExecutionProfileV1::ProviderDefault).await;
    queue(&state, &binding, "message-1").await;
    let held = structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
        Kind::ExplicitRecoveryRequired,
        crate::launch_failures::STARTS_FAILED,
    );

    assert!(crate::agent_runtime_recovery::keep_refusal(&state, &binding, &held).await);

    assert_eq!(reading(&state, &binding).await, ("working", "none", None));
    assert!(exit_reasons(&state, &binding).await.is_empty());

    // Also when a failed start comes from the Resume that a park held for:
    // the third start then refuses with the start hold, which a Resume after
    // it tries again, and its own session exit says so.
    let stop_failed = structured_provider_runtime::StructuredProviderRuntimeErrorV1::new(
        Kind::StopFailed,
        "managed_provider_stop_failed",
    );
    assert!(crate::agent_runtime_recovery::keep_refusal(&state, &binding, &stop_failed).await);
    assert_eq!(reading(&state, &binding).await.1, "error");
    state
        .agent_conversation_runtimes
        .forget_reattach_failure(&binding.interaction_session_id);
    assert!(crate::agent_runtime_recovery::keep_refusal(&state, &binding, &held).await);
    assert_eq!(reading(&state, &binding).await, ("working", "none", None));
    assert_eq!(
        state.agent_conversation_runtimes.reattach_failure(&binding),
        None
    );
}

/// A Chat refused until a person starts it again, whose timed retry then
/// works, reads its input as work again the moment its runtime registers,
/// and the input runs. Its relaunch wrote a new binding before it was
/// refused, as Claude's does before its host attach: that one waits.
#[tokio::test]
async fn a_timed_retry_that_works_ends_the_wait_at_once() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    runtime.recovery_required.store(true, Ordering::SeqCst);
    provider_ends_then_input_is_queued(&state, &binding, "continue the work").await;
    let parked = "resume:relaunching_runtime_host_attach_failed:message-after-exit";
    eventually(async || reading(&state, &binding).await.2.as_deref() == Some(parked))
        .await
        .expect("the refused attach left the input reading as work");
    let refused = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(refused.runtime, binding.runtime);
    assert_eq!(
        state
            .agent_conversation_runtimes
            .reattach_failure(&refused)
            .map(|failure| failure.waits_for),
        Some(WaitsFor::Resume)
    );
    assert_eq!(
        waited(&state, &binding).await,
        ("waiting".into(), "error".into())
    );
    assert!(exit_reasons(&state, &refused).await.is_empty());

    runtime.recovery_required.store(false, Ordering::SeqCst);
    crate::agent_runtime_recovery::request_stable(&state, &binding.agent_id).await;
    eventually(async || !runtime.commands.inputs.lock().unwrap().is_empty())
        .await
        .expect("the timed retry never ran the input");
    // Its registration cleared it, not only a newer binding read since.
    assert_eq!(
        state.agent_conversation_runtimes.reattach_failure(&refused),
        None
    );
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        state.agent_conversation_runtimes.reattach_failure(&current),
        None
    );
    assert_ne!(read(&state, &current).await.attention, "error");
    assert_eq!(
        *runtime.commands.inputs.lock().unwrap(),
        ["continue the work"]
    );
    for task in loops {
        task.abort();
    }
}

/// A failed relaunch's park, after its one retry, is a wait on a person
/// too, which a Resume tries again. Only its own failed restart (#3846) is
/// written to the conversation, once.
#[tokio::test]
async fn input_behind_a_failed_relaunch_s_park_waits_on_a_person() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    runtime.failed_launches.store(2, Ordering::SeqCst);
    provider_ends_then_input_is_queued(&state, &binding, "continue").await;
    // The activity is read for the Agent, on the binding the relaunch wrote.
    eventually(async || {
        reading(&state, &binding)
            .await
            .2
            .is_some_and(|id| id.starts_with("resume:") && id.ends_with(":message-after-exit"))
    })
    .await
    .expect("the parked relaunch left the input reading as work");
    let current = state
        .store
        .agent_interaction_for_agent(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        state
            .agent_conversation_runtimes
            .reattach_failure(&current)
            .map(|failure| failure.waits_for),
        Some(WaitsFor::Resume)
    );
    assert_eq!(read(&state, &current).await.activity, "waiting");
    assert_eq!(
        exit_reasons(&state, &current).await,
        [format!(
            "managed_provider_launch_failed: {}: thread/resume refused attempt 2",
            current.provider_id.as_str()
        )]
    );
    for task in loops {
        task.abort();
    }
}
