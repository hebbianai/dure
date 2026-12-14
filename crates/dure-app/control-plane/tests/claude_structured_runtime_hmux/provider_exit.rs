use super::*;
use hmux_session_protocol::exit::ProviderExitDiagnostic;

/// hebbianai/dure#777 on the real stack: the shared SDK Host, the Claude
/// process relay in Hmux, and a Claude CLI that ends by itself after a turn.
/// The ended Query stops taking input, and the next launch of the same
/// conversation relaunches Claude on it instead of returning the dead one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires built Hmux, the pinned Node executable, and Claude driver dependencies"]
async fn a_claude_process_that_ends_by_itself_relaunches_on_the_same_conversation() {
    let stack = ProductionClaudeStack::new("dure-claude-exit-").await;
    let service = Arc::clone(&stack.service);
    let (registry, _host, manager) = stack.controller("backend-provider-exit");
    let opened = manager
        .open(ClaudeStructuredOpenRequestV1 {
            agent_id: AgentIdV1::new("agent-claude-managed-runtime").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: None,
            permission_mode: dure_app::ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
        })
        .await
        .unwrap();
    let first = stack.claude_sessions().remove(0);
    let mut first_guard = ExactSessionGuard(Some(first.clone()));
    let api = AgentConversationApi::new(Arc::clone(&service), Arc::clone(&registry));
    let interaction = opened.binding.interaction_session_id.clone();

    // Claude answers, then its process ends by itself.
    let response = api
        .dispatch(
            START_TURN_OPERATION,
            &start_turn_intent(&opened.binding, "provider-exit-last", "exit-after-turn"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response["receipt"]["state"], "accepted");
    wait_for_assistant(&service, &interaction, "sdk-echo:exit-after-turn").await;
    wait_for_process_absence(&first.provider_process);

    // Hmux keeps how Claude itself ended, and what it last wrote to stderr,
    // with the relay session's failure (#1564). Only an exact read of the
    // session carries it; a catalog row leaves it out.
    let diagnostic = wait_for_exit_diagnostic(&stack, &first).await;
    assert_eq!(diagnostic.exit_code, Some(0));
    assert_eq!(diagnostic.signal, None);
    assert_eq!(diagnostic.stderr_tail, "fake claude: ending after its turn");
    assert!(!diagnostic.stderr_truncated);
    let row = stack
        .claude_sessions()
        .into_iter()
        .find(|descriptor| descriptor.session_id == first.session_id)
        .and_then(|descriptor| descriptor.failure)
        .expect("the catalog lists the relay session's failure");
    assert_eq!(row.provider_diagnostic, None);

    // Input meets no runtime, which is what starts a relaunch, instead of
    // failing against the exited Query.
    let deadline = Instant::now() + Duration::from_secs(10);
    let refusal = loop {
        match api
            .dispatch(
                START_TURN_OPERATION,
                &start_turn_intent(
                    &opened.binding,
                    "provider-exit-after-exit",
                    "must not reach the exited Query",
                ),
            )
            .await
            .unwrap()
        {
            Err(error) if error.code() == "agent_conversation_runtime_unavailable" => {
                break error;
            }
            outcome => {
                assert!(
                    Instant::now() < deadline,
                    "the exited Query kept taking input: {outcome:?}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    assert_eq!(refusal.code(), "agent_conversation_runtime_unavailable");

    // The next launch relaunches Claude on the same conversation. Claude's
    // session reference may be committed after open returned, so the count
    // starts here.
    let before_relaunch = service.binding(&interaction).await.unwrap().unwrap();
    let relaunched = manager
        .launch(ClaudeStructuredLaunchRequestV1 {
            interaction_session_id: interaction.clone(),
        })
        .await
        .unwrap_or_else(|error| {
            panic!("relaunch failed: {error:?}; {:?}", stack.journal_failures())
        });
    assert_ne!(
        relaunched.runtime_generation,
        opened.launch.runtime_generation
    );
    let current = service.binding(&interaction).await.unwrap().unwrap();
    assert_eq!(
        current.runtime.runtime_generation,
        relaunched.runtime_generation
    );
    assert_eq!(
        current.binding_revision,
        before_relaunch.binding_revision + 1,
        "the relaunch replaced the runtime once"
    );
    assert!(current.provider_conversation_ref.is_some());
    let second = stack
        .claude_sessions()
        .into_iter()
        .find(|descriptor| descriptor.session_id != first.session_id)
        .expect("the relaunch started a new Claude relay");
    first_guard.0 = None;
    let mut second_guard = ExactSessionGuard(Some(second.clone()));

    let response = api
        .dispatch(
            START_TURN_OPERATION,
            &start_turn_intent(
                &current,
                "provider-exit-relaunched",
                "hello after the relaunch",
            ),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response["receipt"]["state"], "accepted");
    wait_for_assistant(&service, &interaction, "sdk-echo:hello after the relaunch").await;
    wait_for_turn_idle(&service, &interaction).await;

    assert!(
        manager
            .stop(&interaction, &relaunched.runtime_generation)
            .await
            .unwrap()
    );
    wait_for_process_absence(&second.provider_process);
    second_guard.0 = None;
}

/// hebbianai/dure#1081 on the real stack: Dure's own Claude driver ends the
/// session, here on a message it cannot follow. The relay's
/// Hmux session records that end as the session's provider failure, which is
/// what `dure ls` and `dure inspect` show, and the conversation's exit row
/// names the driver's error. A first launch's relay session learns Claude's
/// session from its first turn, so Hmux files the end under the provider's
/// runtime, as for a relaunch (#1091).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires built Hmux, the pinned Node executable, and Claude driver dependencies"]
async fn a_session_the_driver_ends_records_its_failure_and_names_the_error() {
    let stack = ProductionClaudeStack::new("dure-claude-driver-end-").await;
    let service = Arc::clone(&stack.service);
    let (registry, _host, manager) = stack.controller("backend-driver-end");
    let opened = manager
        .open(ClaudeStructuredOpenRequestV1 {
            agent_id: AgentIdV1::new("agent-claude-managed-runtime").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: None,
            permission_mode: dure_app::ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
        })
        .await
        .unwrap();
    let session = stack.claude_sessions().remove(0);
    let mut guard = ExactSessionGuard(Some(session.clone()));
    let api = AgentConversationApi::new(Arc::clone(&service), Arc::clone(&registry));
    let interaction = opened.binding.interaction_session_id.clone();

    let response = api
        .dispatch(
            START_TURN_OPERATION,
            &start_turn_intent(&opened.binding, "driver-end-first", "hello"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response["receipt"]["state"], "accepted");
    wait_for_assistant(&service, &interaction, "sdk-echo:hello").await;
    wait_for_turn_idle(&service, &interaction).await;
    let recorded = service
        .binding(&interaction)
        .await
        .unwrap()
        .unwrap()
        .provider_conversation_ref
        .expect("Claude's first turn recorded its session");
    assert_eq!(
        wait_for_hmux_conversation(&stack, &session).await,
        ("claude".to_string(), recorded),
        "the relay session runs the conversation the timeline recorded"
    );

    let response = api
        .dispatch(
            START_TURN_OPERATION,
            &start_turn_intent(&opened.binding, "driver-end", "invalid-message-after-turn"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response["receipt"]["state"], "accepted");
    wait_for_assistant(
        &service,
        &interaction,
        "sdk-echo:invalid-message-after-turn",
    )
    .await;
    wait_for_process_absence(&session.provider_process);
    guard.0 = None;

    assert_eq!(
        wait_for_session_exit(&service, &interaction).await,
        serde_json::json!({ "reason": "sdk_stream_failed:assistant_content_invalid" })
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let failure = loop {
        let recorded = stack
            .claude_sessions()
            .into_iter()
            .find(|descriptor| descriptor.session_id == session.session_id)
            .and_then(|descriptor| descriptor.failure);
        if let Some(failure) = recorded {
            break failure;
        }
        assert!(
            Instant::now() < deadline,
            "Hmux recorded no failure for the relay session"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(failure.exit_code, Some(76), "{failure:?}");
    assert_eq!(failure.code, "provider_exited", "{failure:?}");
    assert_eq!(failure.phase, "provider_runtime", "{failure:?}");
}

/// The provider exit diagnostic on an exited session's recorded failure, as
/// an exact read of the session gives it.
async fn wait_for_exit_diagnostic(
    stack: &ProductionClaudeStack,
    session: &SessionDescriptor,
) -> ProviderExitDiagnostic {
    let catalog = LocalSessionCatalog::new(&stack.discovery_root);
    let selector = SessionSelector::new(&session.session_id, Some(session.workspace_id.clone()));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let diagnostic = catalog
            .open(&selector)
            .ok()
            .and_then(|exact| exact.exact_descriptor().failure)
            .and_then(|failure| failure.provider_diagnostic);
        if let Some(diagnostic) = diagnostic {
            return diagnostic;
        }
        assert!(
            Instant::now() < deadline,
            "Hmux kept no exit diagnostic with the relay session's failure"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The provider and conversation the live Hmux session holds, once it holds
/// one.
async fn wait_for_hmux_conversation(
    stack: &ProductionClaudeStack,
    session: &SessionDescriptor,
) -> (String, String) {
    let catalog = LocalSessionCatalog::new(&stack.discovery_root);
    let selector = SessionSelector::new(&session.session_id, Some(session.workspace_id.clone()));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let observer =
            LocalSessionObserver::connect(&catalog, &selector, ObserverAttachOptions::default())
                .unwrap();
        let identity = observer
            .attachment()
            .initial_snapshot
            .provider_conversation_identity
            .clone();
        observer.detach().unwrap();
        if let Some(identity) = identity {
            assert_eq!(identity.session_id, session.session_id);
            assert_eq!(identity.terminal_epoch, session.terminal_epoch);
            return (identity.provider_id, identity.conversation_id);
        }
        assert!(
            Instant::now() < deadline,
            "the relay session never learned its conversation"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The detail of the conversation's `session_exited` row, once committed.
async fn wait_for_session_exit(
    service: &AgentConversationService<SqliteDomainStore>,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let read = service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 32,
            })
            .await
            .unwrap();
        if let AgentTimelineReadV1::Page { page } = &read {
            let detail = page.rows.iter().find_map(|row| match &row.item.body {
                dure_app::AgentTimelineItemBodyV1::Lifecycle {
                    state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                    detail: Some(detail),
                } => Some(detail.clone()),
                _ => None,
            });
            if let Some(detail) = detail {
                return serde_json::from_str(&detail).unwrap();
            }
        }
        assert!(
            Instant::now() < deadline,
            "the session exit was not committed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
