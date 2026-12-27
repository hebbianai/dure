//! The publication of a rehost or of a pane's Resume tells a Claude terminal
//! session Dure brought back after its last one had ended what its records
//! say it may have missed (#2954). A session stopped for its replacement is
//! not told, nor one a Resume replaces while it runs, nor one whose records
//! name no cron job and no wakeup.
use super::recorded_rehost_fixture::record_managed_replacement;
use super::*;

const CONVERSATION: &str = "019f0000-0000-7000-8000-000000002954";
const ACCOUNT_DIRECTORY: &str = "claude-restored";
const TARGET_SESSION: &str = "restore-notice-target";
const NEXT_SESSION: &str = "restore-notice-next";

fn iso(ms: u64, format: chrono::SecondsFormat) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).unwrap())
        .unwrap()
        .to_rfc3339_opts(format, true)
}

/// Claude's own records of the conversation, whose last message is from an
/// hour and 29 seconds before `started`: with `scheduled`, a recurring cron
/// job, and a wakeup that came due while the conversation had no session.
fn records(started: u64, scheduled: bool) -> String {
    let at = |before_ms: u64| iso(started - before_ms, chrono::SecondsFormat::Millis);
    let mut lines = vec![json!({"type": "user", "timestamp": at(3_629_000 + 120_000),
        "message": {"role": "user", "content": "Watch the deploy"}})];
    if scheduled {
        lines.extend([
            json!({"type": "assistant", "timestamp": at(3_629_000 + 31_000), "message": {
                "id": "message-job", "role": "assistant", "content": [{
                    "type": "tool_use", "id": "tool-job", "name": "CronCreate",
                    "input": {"cron": "*/5 * * * *", "prompt": "Check the inbox", "recurring": true}}]}}),
            json!({"type": "user", "timestamp": at(3_629_000 + 30_000), "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": "tool-job", "content": "ok"}]},
                "toolUseResult": {"id": "job-1", "humanSchedule": "*/5 * * * *", "recurring": true,
                    "durable": false, "nextFireAt": started - 3_600_000}}),
            json!({"type": "assistant", "timestamp": at(3_629_000 + 1_000), "message": {
                "id": "message-wakeup", "role": "assistant", "content": [{
                    "type": "tool_use", "id": "tool-wakeup", "name": "ScheduleWakeup",
                    "input": {"delaySeconds": 900, "reason": "Watch the deploy",
                        "prompt": "Check the deploy"}}]}}),
        ]);
    }
    let last = if scheduled {
        json!({"type": "user", "timestamp": at(3_629_000), "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "tool-wakeup", "content": "ok"}]},
            "toolUseResult": {"scheduledFor": started - 2_700_000, "clampedDelaySeconds": 900,
                "wasClamped": false, "endsTurnWhenAlone": false}})
    } else {
        json!({"type": "assistant", "timestamp": at(3_629_000), "message": {"role": "assistant",
            "stop_reason": "end_turn", "content": [{"type": "text", "text": "Done"}]}})
    };
    lines.push(last);
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// A Claude Agent on an account that holds its conversation's records.
struct ClaudeAgent {
    root: TempDir,
    state: ServiceState,
    deliverer: FakePromptDeliverer,
    launcher: FakeLauncher,
    agent_id: AgentIdV1,
    /// When its next session starts.
    started: u64,
}

async fn claude_agent(scheduled: bool, deliveries: Vec<DeliveryOutcome>) -> ClaudeAgent {
    let agent_id = AgentIdV1::new("restore-notice-agent").unwrap();
    let (root, mut state, launcher, deliverer, _) = fixture_with_source_launch_authority(
        Vec::new(),
        deliveries,
        Vec::new(),
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some(CONVERSATION.into()),
            agent_provider_id: ProviderIdV1::new("claude").unwrap(),
            source_provider_id: "claude",
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    // The session starts after its account was registered: a Resume reads
    // the account's login as of that start.
    let started = u64::try_from(now_ms().unwrap()).unwrap() + 60_000;
    let project = root
        .path()
        .join("accounts")
        .join(ACCOUNT_DIRECTORY)
        .join("projects/project-1");
    fs::create_dir_all(&project).unwrap();
    for directory in [
        root.path().join("accounts"),
        root.path().join("accounts").join(ACCOUNT_DIRECTORY),
    ] {
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(
        project.join(format!("{CONVERSATION}.jsonl")),
        records(started, scheduled),
    )
    .unwrap();
    state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "restored-account".into(),
                profile_directory_name: ACCOUNT_DIRECTORY.into(),
            },
        )
        .await
        .unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    ClaudeAgent {
        root,
        state,
        deliverer,
        launcher,
        agent_id,
        started,
    }
}

/// Records in Hmux that a replacement, as a pane's Resume asks for, started
/// the new session over `replaced`, with its stop of that session ended as
/// `source_stop`, and shows the new session running.
fn record_replacement(
    agent: &ClaudeAgent,
    replaced: &WorkflowSessionGenerationV1,
    source_stop: hmux_client::ManagedStopOutcome,
) {
    record_managed_replacement(
        &agent.state.hmux_identity.discovery_root,
        ManagedReplacementEdge {
            source_create_key: "restore-notice-source",
            source: replaced,
            target_create_key: "restore-notice-resume",
            target: &target(),
            conversation_id: CONVERSATION,
            provider_cwd: agent.root.path(),
            permission_mode: HmuxPermissionMode::Default,
            // The Resume's own request names the account; this is not asked.
            provider_state_environment: hmux_client::ProviderStateEnvironment::default(),
        },
        source_stop,
    );
    write_ready_hmux_session_with_created_ms(
        &agent.state,
        &target(),
        CONVERSATION,
        Some(agent.started),
    );
}

/// Records in Hmux a completed rehost of the session `from` into the new
/// session `into`, with its stop of `from` ended as `stop`, and returns
/// its request with the two receipts a lineage names it by.
fn record_rehost_edge(
    state: &ServiceState,
    operation: &str,
    from: &WorkflowSessionGenerationV1,
    into: &WorkflowSessionGenerationV1,
    stop: hmux_client::ManagedStopOutcome,
) -> (
    hmux_client::ManagedRehostRequest,
    hmux_client::ManagedStopReceipt,
    hmux_client::ManagedCreateReceipt,
) {
    let request = hmux_client::ManagedRehostRequest::new(
        operation,
        from.session_id.as_str(),
        from.workspace_id.as_str(),
        from.runner_principal.as_str(),
        from.runner_instance.as_str(),
        from.channel_epoch.parse().unwrap(),
        from.host_instance_id.as_str(),
        from.terminal_epoch.as_str(),
        true,
    )
    .unwrap();
    let stopped =
        hmux_client::ManagedStopReceipt::from_request(request.source(), stop, "fixture source")
            .unwrap();
    let replacement = hmux_client::ManagedCreateReceipt::new(
        format!("{operation}-create"),
        into.session_id.as_str(),
        into.workspace_id.as_str(),
        "claude",
        hmux_client::PermissionMode::Default,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            into.runner_principal.as_str(),
            into.runner_instance.as_str(),
            into.channel_epoch.parse().unwrap(),
            into.host_instance_id.as_str(),
            into.terminal_epoch.as_str(),
        )
        .unwrap(),
    )
    .unwrap();
    let receipt = hmux_client::ManagedRehostReceipt::new(
        &request,
        stopped.clone(),
        replacement.clone(),
        CONVERSATION,
        Some(ACCOUNT_DIRECTORY.to_owned()),
        false,
    )
    .unwrap();
    record_completion(&state.hmux_identity.discovery_root, &request, &receipt);
    (request, stopped, replacement)
}

/// Shows `lineage` as what Hmux resolves, and its last session, `current`,
/// running since `created`.
fn show_lineage(
    state: &ServiceState,
    lineage: &hmux_client::ManagedRehostResolution,
    current: &WorkflowSessionGenerationV1,
    created: u64,
) {
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(lineage).unwrap(),
    )
    .unwrap();
    write_ready_hmux_session_with_created_ms(state, current, CONVERSATION, Some(created));
}

/// Records in Hmux a completed rehost of the Agent's session into the new
/// one, with its stop of the old session ended as `stop`, shows the new
/// session running, and returns the rehost's request with its lineage.
fn record_rehost(
    state: &ServiceState,
    stop: hmux_client::ManagedStopOutcome,
    started: u64,
) -> (
    hmux_client::ManagedRehostRequest,
    hmux_client::ManagedRehostResolution,
) {
    let (request, stopped, replacement) = record_rehost_edge(
        state,
        "restore-notice-operation",
        &source(),
        &target(),
        stop,
    );
    let lineage = hmux_client::ManagedRehostResolution::from_receipts(
        request.operation_id(),
        &stopped,
        &replacement,
    )
    .unwrap();
    show_lineage(state, &lineage, &target(), started);
    (request, lineage)
}

/// A Claude Agent whose session ended and was rehosted, with nobody having
/// published the new session yet, on a backend that may publish it.
async fn unpublished_restore(deliveries: Vec<DeliveryOutcome>) -> (ClaudeAgent, ProviderIdV1) {
    let mut agent = claude_agent(true, deliveries).await;
    record_rehost(
        &agent.state,
        hmux_client::ManagedStopOutcome::AlreadyExited,
        agent.started,
    );
    make_fixture_mutation_authority(&mut agent.state);
    (agent, ProviderIdV1::new("claude").unwrap())
}

/// The session the conversation ran in before, as the Agent is bound to it.
fn source() -> WorkflowSessionGenerationV1 {
    source_on("coordinator-instance")
}

/// That session as the runner `instance` ran it.
fn source_on(instance: &str) -> WorkflowSessionGenerationV1 {
    serde_json::from_value(json!({
        "sessionId": "coordinator-session", "workspaceId": "coordinator-workspace",
        "providerId": "claude", "runnerPrincipal": "coordinator-runner",
        "runnerInstance": instance, "channelEpoch": "1",
        "hostInstanceId": "coordinator-host", "terminalEpoch": "coordinator-terminal",
    }))
    .unwrap()
}

/// The session the conversation comes back in.
fn target() -> WorkflowSessionGenerationV1 {
    serde_json::from_value(json!({
        "sessionId": TARGET_SESSION, "workspaceId": "coordinator-workspace",
        "providerId": "claude", "runnerPrincipal": "target-runner", "runnerInstance": "target-instance",
        "channelEpoch": "2", "hostInstanceId": "target-host", "terminalEpoch": "target-terminal",
    }))
    .unwrap()
}

/// What a client sends to publish the completed rehost `request` asked for.
fn completed_rehost_body(
    agent_id: &AgentIdV1,
    request: &hmux_client::ManagedRehostRequest,
) -> Value {
    json!({
        "schemaVersion": 1, "agentId": agent_id, "operationId": request.operation_id(),
        "sourceSessionId": request.source().session_id(),
        "sourceWorkspaceId": request.source().workspace_id(),
    })
}

/// Publishes a completed rehost of a Claude session whose source Hmux
/// stopped as `stop` says, and returns what the new session was sent, with
/// when it started.
async fn publish_restore(
    stop: hmux_client::ManagedStopOutcome,
    scheduled: bool,
    deliveries: Vec<DeliveryOutcome>,
) -> (Vec<WorkflowPromptDeliveryRequestV1>, u64) {
    let ClaudeAgent {
        root: _root,
        state,
        deliverer,
        agent_id,
        started,
        ..
    } = claude_agent(scheduled, deliveries).await;
    let (request, _) = record_rehost(&state, stop, started);
    let body = completed_rehost_body(&agent_id, &request);
    let first = dispatch(&state, &native_rehost_request(&state, body.clone()))
        .await
        .unwrap();
    assert_eq!(
        first["receipt"]["executionProfile"]["reference_id"],
        "restored-account"
    );
    // Asked again, the publication answers the same and tells nobody.
    let replay = dispatch(&state, &native_rehost_request(&state, body))
        .await
        .unwrap();
    assert_eq!(first, replay);
    (deliverer.requests(), started)
}

/// Records the Agent's session as stopped, as its end is recorded.
async fn end_session(state: &ServiceState, agent_id: &AgentIdV1) {
    let source = state.store.agent_runtime_selection(agent_id).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await;
    let operation = OperationIdV1::new("restore-notice-stop").unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: 1,
            operation_id: operation.clone(),
            idempotency_key: "restore-notice-stop".into(),
            source: source.unwrap().unwrap(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: authority.unwrap().unwrap(),
            },
            stopped_transition: None,
            requested_at_ms: 20,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation,
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
}

/// What the records hold of the session a pane's Resume replaces.
enum Before {
    /// The backend recorded its stop.
    Stopped,
    /// No stop is on record, and Hmux's replacement of it ended as said:
    /// it had already ended, or it still ran and was stopped for the new one.
    Replaced(hmux_client::ManagedStopOutcome),
    /// No stop is on record, and the replacement Hmux recorded found ended
    /// what another runner had run under the session's name, not the
    /// session the Agent is bound to.
    ReplacedOfAnotherRunner,
    /// No stop is on record and Hmux holds no record of a replacement.
    Unrecorded,
}

/// The session a rehost of the restored one starts.
fn next() -> WorkflowSessionGenerationV1 {
    serde_json::from_value(json!({
        "sessionId": NEXT_SESSION, "workspaceId": "coordinator-workspace",
        "providerId": "claude", "runnerPrincipal": "next-runner", "runnerInstance": "next-instance",
        "channelEpoch": "3", "hostInstanceId": "next-host", "terminalEpoch": "next-terminal",
    }))
    .unwrap()
}

/// Publishes a pane's Resume of the conversation in a new session over the
/// session `before` describes, and returns what the new session was sent.
async fn publish_resume(
    before: Before,
    deliveries: Vec<DeliveryOutcome>,
) -> Vec<WorkflowPromptDeliveryRequestV1> {
    let agent = claude_agent(true, deliveries).await;
    match before {
        Before::Stopped => end_session(&agent.state, &agent.agent_id).await,
        Before::Replaced(source_stop) => record_replacement(&agent, &source(), source_stop),
        Before::ReplacedOfAnotherRunner => record_replacement(
            &agent,
            &source_on("another-instance"),
            hmux_client::ManagedStopOutcome::AlreadyExited,
        ),
        Before::Unrecorded => {}
    }
    let ClaudeAgent {
        root: _root,
        state,
        deliverer,
        agent_id,
        started,
        ..
    } = agent;
    write_ready_hmux_session_with_created_ms(&state, &target(), CONVERSATION, Some(started));
    let body = json!({
        "schemaVersion": 1, "agentId": agent_id, "operationId": "restore-notice-resume",
        "providerId": "claude",
        "targetCredential": { "kind": "credential_reference", "referenceId": "restored-account" },
        "providerConversationRef": CONVERSATION, "permissionMode": "default",
        "launchIdempotencyKey": "restore-notice-resume",
        "target": generation_json(
            TARGET_SESSION,
            "target-runner",
            "target-instance",
            "2",
            "target-host",
            "target-terminal",
        ),
    });
    let first = dispatch(&state, &native_resume_request(&state, body.clone()))
        .await
        .unwrap();
    // Asked again, the publication answers the same and tells nobody.
    let replay = dispatch(&state, &native_resume_request(&state, body))
        .await
        .unwrap();
    assert_eq!(first, replay);
    deliverer.requests()
}

#[tokio::test]
async fn a_session_restored_after_it_ended_is_told_once_what_it_may_have_missed() {
    let (told, started) = publish_restore(
        hmux_client::ManagedStopOutcome::AlreadyExited,
        true,
        vec![DeliveryOutcome::Succeed],
    )
    .await;
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].session.session_id, TARGET_SESSION);
    assert_eq!(
        told[0].intent,
        dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
    );
    // The restore's own request waits for the provider's start only briefly.
    assert_eq!(told[0].start_wait, Some(std::time::Duration::from_secs(2)));
    let handoff = &told[0].handoff;
    let at = |before_ms: u64| iso(started - before_ms, chrono::SecondsFormat::Secs);
    let opening = format!(
        "Dure brought this conversation back in a new session after the one before had ended. \
        The last record here is from {} and this session started at {}, 1 hour 29 seconds later: \
        a cron job due in between may not have fired. These cron jobs you had scheduled carried \
        over: job-1 (*/5 * * * *, recurring). If one came due in that time, check whether its \
        work still needs doing. Do not create one again unless CronList shows that it is \
        missing. The wakeup you had set with ScheduleWakeup did not carry over. Its time, \
        {}, has passed, so it is due now: if you still need it, set it again with the shortest \
        delay with ScheduleWakeup {{\"delaySeconds\":60,",
        at(3_629_000),
        at(0),
        at(2_700_000),
    );
    assert!(handoff.starts_with(&opening), "{handoff}");
}

#[tokio::test]
async fn a_session_stopped_for_its_replacement_is_not_told_as_restored() {
    // No outcome is queued: a prompt would fail the publication's test.
    let (told, _) =
        publish_restore(hmux_client::ManagedStopOutcome::Stopped, true, Vec::new()).await;
    assert!(told.is_empty());
}

#[tokio::test]
async fn a_restored_session_whose_records_name_no_job_and_no_wakeup_gets_no_prompt() {
    let (told, _) = publish_restore(
        hmux_client::ManagedStopOutcome::AlreadyExited,
        false,
        Vec::new(),
    )
    .await;
    assert!(told.is_empty());
}

#[tokio::test]
async fn a_session_a_pane_resumes_after_its_stop_is_told_what_it_may_have_missed() {
    let told = publish_resume(Before::Stopped, vec![DeliveryOutcome::Succeed]).await;
    assert_told_once(&told);
}

#[tokio::test]
async fn a_session_a_pane_resumes_after_it_ended_by_itself_is_told_what_it_may_have_missed() {
    // Nothing recorded the end of a session whose Host died: Hmux found it
    // ended when the pane's Resume replaced it.
    let told = publish_resume(
        Before::Replaced(hmux_client::ManagedStopOutcome::AlreadyExited),
        vec![DeliveryOutcome::Succeed],
    )
    .await;
    assert_told_once(&told);
}

#[tokio::test]
async fn a_running_session_a_pane_replaces_is_not_told_as_restored() {
    // No outcome is queued: a prompt would fail the publication's test.
    let told = publish_resume(
        Before::Replaced(hmux_client::ManagedStopOutcome::Stopped),
        Vec::new(),
    )
    .await;
    assert!(told.is_empty());
}

#[tokio::test]
async fn a_resume_tells_nobody_for_an_ended_session_that_was_not_the_agents() {
    // No outcome is queued: a prompt would fail the publication's test.
    assert!(
        publish_resume(Before::ReplacedOfAnotherRunner, Vec::new())
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_resume_with_no_record_of_what_it_replaced_tells_nobody() {
    assert!(
        publish_resume(Before::Unrecorded, Vec::new())
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn phone_resume_publishes_the_desktops_unpublished_session_without_another_start() {
    use dure_hub_protocol::session_resume::ResumeOutcome;
    let (agent, _) = unpublished_restore(vec![DeliveryOutcome::Succeed]).await;
    let mut request = super::super::phone_resume_tests::target();
    request.agent_id = agent.agent_id.as_str().into();
    for _ in 0..2 {
        let result = crate::phone_hub::resumes::resume(
            &agent.state,
            &request,
            "phone",
            &dure_phone_hub::permission::PhonePermission::always(),
        )
        .await
        .unwrap();
        assert_eq!(
            result,
            ResumeOutcome::AlreadyResumed {
                session_id: TARGET_SESSION.into()
            }
        );
    }
    assert!(agent.launcher.requests().is_empty());
    assert_told_once(&agent.deliverer.requests());
}

#[tokio::test]
async fn a_restored_session_a_supervisor_publishes_is_told_what_it_may_have_missed() {
    // The supervisor that finds the Agent bound to the ended session
    // publishes the new one.
    let (agent, claude) = unpublished_restore(vec![DeliveryOutcome::Succeed]).await;
    let published = agent_runtime_native_rehost::request::publish_successor_of(
        &agent.state,
        &agent.agent_id,
        &claude,
        "coordinator-session",
        "coordinator-workspace",
    )
    .await
    .unwrap();
    assert!(published);
    assert_told_once(&agent.deliverer.requests());
}

#[tokio::test]
async fn a_restored_session_a_stop_publishes_to_end_it_is_told_nothing() {
    // No outcome is queued: a prompt would fail the publication's test.
    let (agent, claude) = unpublished_restore(Vec::new()).await;
    {
        let _agent_guard = agent.state.agent_operations.acquire(&agent.agent_id).await;
        let source = agent_runtime_native_rehost::request::native_source(
            &agent.state,
            &agent.agent_id,
            &claude,
        )
        .await
        .unwrap();
        agent_runtime_native_rehost::request::publish_running_successor_locked(
            &agent.state,
            source,
        )
        .await
        .unwrap();
    }
    assert_eq!(
        bound(&agent.state, &agent.agent_id)
            .await
            .binding
            .session_id,
        TARGET_SESSION
    );
    assert!(agent.deliverer.requests().is_empty());
}

#[tokio::test]
async fn a_restored_session_a_change_publishes_on_its_way_is_told_nothing() {
    // A change that finds the Agent bound to the ended session publishes
    // the new one and goes on with it. No outcome is queued: a prompt would
    // fail the publication's test.
    let (agent, _) = unpublished_restore(Vec::new()).await;
    let selection = agent
        .state
        .store
        .agent_runtime_selection(&agent.agent_id)
        .await
        .unwrap()
        .unwrap();
    let ended = bound(&agent.state, &agent.agent_id).await;
    {
        let _agent_guard = agent.state.agent_operations.acquire(&agent.agent_id).await;
        assert!(
            agent_runtime_native_rehost::request::publish_completed_successor_locked(
                &agent.state,
                &selection,
                &ended,
            )
            .await
            .unwrap()
        );
    }
    assert_eq!(
        bound(&agent.state, &agent.agent_id)
            .await
            .binding
            .session_id,
        TARGET_SESSION
    );
    assert!(agent.deliverer.requests().is_empty());
}

#[tokio::test]
async fn a_session_that_replaced_a_running_one_is_not_told_for_an_end_before_it() {
    // The one outcome is for the restore's notice. None is queued for the
    // publication after it: a prompt would fail that publication's test.
    let ClaudeAgent {
        root: _root,
        state,
        deliverer,
        agent_id,
        started,
        ..
    } = claude_agent(true, vec![DeliveryOutcome::Succeed]).await;
    let (restore, mut lineage) = record_rehost(
        &state,
        hmux_client::ManagedStopOutcome::AlreadyExited,
        started,
    );
    dispatch(
        &state,
        &native_rehost_request(&state, completed_rehost_body(&agent_id, &restore)),
    )
    .await
    .unwrap();
    assert_told_once(&deliverer.requests());

    // The restored session still runs when a rehost replaces it, and the
    // client that publishes the new one names the session the lineage began
    // with, as a pane that asked for the first rehost does.
    let (rehost, stopped, replacement) = record_rehost_edge(
        &state,
        "restore-notice-operation-2",
        &target(),
        &next(),
        hmux_client::ManagedStopOutcome::Stopped,
    );
    lineage
        .append(rehost.operation_id(), &stopped, &replacement)
        .unwrap();
    show_lineage(&state, &lineage, &next(), started + 60_000);
    let body = json!({
        "schemaVersion": 1, "agentId": agent_id, "operationId": rehost.operation_id(),
        "providerId": "claude",
        "targetCredential": { "kind": "credential_reference", "referenceId": "restored-account" },
        "source": generation_json(
            "coordinator-session",
            "coordinator-runner",
            "coordinator-instance",
            "1",
            "coordinator-host",
            "coordinator-terminal",
        ),
        "target": generation_json(
            NEXT_SESSION,
            "next-runner",
            "next-instance",
            "3",
            "next-host",
            "next-terminal",
        ),
    });
    dispatch(&state, &native_rehost_request(&state, body))
        .await
        .unwrap();
    assert_eq!(
        bound(&state, &agent_id).await.binding.session_id,
        NEXT_SESSION
    );
    assert_eq!(deliverer.requests().len(), 1);
}

/// The session the Agent is bound to.
async fn bound(state: &ServiceState, agent_id: &AgentIdV1) -> AgentCheckpointBindingAuthorityV1 {
    state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap()
}

/// The new session was sent the restore notice, and nothing else.
fn assert_told_once(told: &[WorkflowPromptDeliveryRequestV1]) {
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].session.session_id, TARGET_SESSION);
    assert!(
        told[0].handoff.starts_with(
            "Dure brought this conversation back in a new session after the one before had \
            ended. The last record here is from "
        ),
        "{}",
        told[0].handoff
    );
}
