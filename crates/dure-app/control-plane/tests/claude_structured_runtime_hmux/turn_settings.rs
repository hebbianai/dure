use super::*;

fn selection(
    binding: &dure_app::AgentInteractionBindingV1,
    revision: i64,
    model: &str,
    effort: &str,
) -> AgentRuntimeSelectionV1 {
    AgentRuntimeSelectionV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        agent_id: binding.agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: dure_app::ProviderPermissionModeV1::Default,
        model: Some(dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
        effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
        revision,
        selected_by_operation_id: (revision > 1)
            .then(|| dure_app::OperationIdV1::new(format!("pick-{revision}")).unwrap()),
        updated_at_ms: binding.updated_at_ms,
    }
}

/// Asks the fake Claude what its session was told to run since its launch,
/// and waits for `answer`.
async fn expect_flag_settings(
    api: &AgentConversationApi<SqliteDomainStore>,
    service: &AgentConversationService<SqliteDomainStore>,
    binding: &dure_app::AgentInteractionBindingV1,
    suffix: &str,
    answer: &str,
) {
    let response = api
        .dispatch(
            START_TURN_OPERATION,
            &start_turn_intent(binding, suffix, "flag-settings-through-sdk"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response["receipt"]["state"], "accepted");
    wait_for_assistant(
        service,
        &binding.interaction_session_id,
        &format!("sdk-flag-settings:{answer}"),
    )
    .await;
    wait_for_turn_idle(service, &binding.interaction_session_id).await;
}

/// hebbianai/dure#3902 on the real stack: a live Claude takes a pick of its
/// model and effort without a restart. Its SDK session is told the pick, and
/// the manager holds the same runtime for the selection that names it. A
/// session that refuses a pick is told again when its next turn starts. A
/// control plane that starts later gives the Claude it adopts its selection
/// again, as after a backend that ended between the commit and the pick.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires built Hmux, the pinned Node executable, and Claude driver dependencies"]
async fn a_live_claude_takes_a_pick_of_its_model_and_effort_without_a_restart() {
    let stack = ProductionClaudeStack::new("dure-claude-pick-").await;
    let service = Arc::clone(&stack.service);
    let (registry, host, manager) = stack.controller("backend-pick-1");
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
    let interaction = opened.binding.interaction_session_id.clone();
    let relay_session = stack.claude_sessions().remove(0);
    let mut session_guard = ExactSessionGuard(Some(relay_session.clone()));
    let api = AgentConversationApi::new(Arc::clone(&service), Arc::clone(&registry));

    // Launched without a model or effort, the session was told neither.
    expect_flag_settings(
        &api,
        &service,
        &opened.binding,
        "pick-before",
        r#"{"effortLevel":null,"model":null,"ultracode":null}"#,
    )
    .await;
    // Claude's session reference may be committed after open returned.
    let binding = service.binding(&interaction).await.unwrap().unwrap();
    let launched = AgentRuntimeSelectionV1 {
        model: None,
        effort: None,
        ..selection(&binding, 1, "claude-sonnet-4-6", "high")
    };
    assert_eq!(
        manager
            .attach_existing(&launched, &binding)
            .await
            .unwrap()
            .runtime,
        opened.binding.runtime
    );

    // The pick reaches the running session, and nothing restarts.
    let picked = selection(&binding, 2, "claude-sonnet-4-6", "high");
    assert!(manager.takes_turn_settings(&binding).await.unwrap());
    assert!(
        manager
            .take_turn_settings(&binding, &picked.model, &picked.effort)
            .await
            .unwrap()
    );
    expect_flag_settings(
        &api,
        &service,
        &binding,
        "pick-after",
        r#"{"effortLevel":"high","model":"claude-sonnet-4-6","ultracode":null}"#,
    )
    .await;
    // The manager holds the same runtime for the selection that names the
    // pick, and no longer for the one it was launched with.
    assert_eq!(
        manager
            .attach_existing(&picked, &binding)
            .await
            .unwrap()
            .runtime,
        opened.binding.runtime
    );
    assert!(matches!(
        manager.attach_existing(&launched, &binding).await,
        Err(dure_control_plane::claude_structured_runtime::ClaudeStructuredRuntimeErrorV1::RuntimeConflict)
    ));
    assert_eq!(host.host_launch_count().unwrap(), 1);
    assert_eq!(
        probe_local_process_generation(&relay_session.provider_process).unwrap(),
        LocalProcessGenerationStatus::Live,
        "the pick kept the running Claude"
    );
    assert_eq!(
        stack
            .claude_sessions()
            .into_iter()
            .map(|descriptor| descriptor.session_id)
            .collect::<Vec<_>>(),
        vec![relay_session.session_id.clone()],
        "no replacement relay was started"
    );

    // The fake Claude refuses the first change to low effort. The pick is
    // the selection's all the same: the manager holds the runtime for it, and
    // the session is told again when its next turn starts.
    let refused = selection(&binding, 3, "claude-sonnet-4-6", "low");
    assert!(
        !manager
            .take_turn_settings(&binding, &refused.model, &refused.effort)
            .await
            .unwrap()
    );
    assert_eq!(
        manager
            .attach_existing(&refused, &binding)
            .await
            .unwrap()
            .runtime,
        opened.binding.runtime
    );
    expect_flag_settings(
        &api,
        &service,
        &binding,
        "pick-told-again",
        r#"{"effortLevel":"low","model":"claude-sonnet-4-6","ultracode":null}"#,
    )
    .await;

    // The control plane exits; the next one adopts the running Claude for a
    // selection whose pick never reached it, and gives it that pick.
    drop(api);
    drop(manager);
    drop(host);
    drop(registry);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (registry, host, manager) = stack.controller("backend-pick-2");
    let api = AgentConversationApi::new(Arc::clone(&service), Arc::clone(&registry));
    let missed = selection(&binding, 4, "claude-opus-4-6", "max");
    let reattached = manager
        .attach_existing(&missed, &binding)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "startup recovery failed: {error:?}; {:?}",
                stack.journal_failures()
            )
        });
    assert_eq!(reattached.runtime, opened.binding.runtime);
    assert_eq!(
        host.host_launch_count().unwrap(),
        0,
        "the restarted control plane adopts the running SDK Host"
    );
    expect_flag_settings(
        &api,
        &service,
        &reattached,
        "pick-adopted",
        r#"{"effortLevel":"max","model":"claude-opus-4-6","ultracode":null}"#,
    )
    .await;
    assert_eq!(
        probe_local_process_generation(&relay_session.provider_process).unwrap(),
        LocalProcessGenerationStatus::Live,
        "the restart kept the running Claude"
    );

    assert!(
        manager
            .stop(&interaction, &opened.launch.runtime_generation)
            .await
            .unwrap()
    );
    wait_for_process_absence(&relay_session.provider_process);
    session_guard.0 = None;
}
