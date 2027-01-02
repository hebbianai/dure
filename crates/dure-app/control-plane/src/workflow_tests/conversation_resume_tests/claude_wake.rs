use super::*;
use crate::agent_runtime_transition_apply::{
    TransitionDriveOutcome,
    deferred::{WakeBodyV1, wake},
    drive_locked,
};
use crate::backend_log;
use crate::service_fixture::held_chat::*;
use crate::structured_provider_runtime::{
    StructuredProviderRuntime, StructuredProviderRuntimeErrorKindV1,
    StructuredProviderRuntimeRegistry,
};
use dure_provider_runtime::claude_structured_runtime::{
    ClaudeStructuredRuntimeManager, managed_create_fixture,
};
use hmux_client::{
    MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND as CREATE,
    ManagedCreateAdvanceBrokerResponse as Answer,
};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE as HELD;

type Manager = ClaudeStructuredRuntimeManager<dure_app_sqlite::SqliteDomainStore>;

struct Chat {
    root: TempDir,
    state: ServiceState,
    manager: Arc<Manager>,
    selection: AgentRuntimeSelectionV1,
    source: AgentInteractionBindingV1,
}

fn install(root: &Path, state: &mut ServiceState) -> Arc<Manager> {
    let manager = Arc::new(managed_create_fixture::manager(
        root,
        &root.join("broker"),
        Arc::clone(&state.store),
        Arc::clone(state.agent_conversations.service()),
        Arc::clone(&state.agent_conversation_runtimes),
        &state.descriptor.generation,
    ));
    let mut runtimes = StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(ProviderIdV1::new("claude").unwrap(), manager.clone())
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    manager
}

impl Chat {
    async fn new() -> Self {
        let (root, mut state, _, _) = fixture(succeeding(1)).await;
        make_fixture_mutation_authority(&mut state);
        state.agent_providers = Arc::new(
            provider_extension::test_structured_agent_provider_registry("claude"),
        );
        write_fixture_executable(
            root.path().join("broker"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$2\" >> \"$0.calls\"\ncat >> \"$0.requests\"\n[ \"$2\" = {CREATE} ] && cat \"$0.answer\"\n"
            ),
        );
        let manager = install(root.path(), &mut state);
        let mut agent = state
            .store
            .agent(&AgentIdV1::new("coordinator-1").unwrap())
            .await
            .unwrap()
            .unwrap();
        agent.agent_id = AgentIdV1::new("agent-claude").unwrap();
        agent.provider_id = ProviderIdV1::new("claude").unwrap();
        state.store.upsert_agent(&agent).await.unwrap();
        let (selection, source) = initialize_structured_source_as(
            &state,
            agent.agent_id,
            agent.provider_id,
            Some(CONVERSATION),
            None,
            AgentExecutionProfileV1::ProviderDefault,
            "claude-chat",
        )
        .await;
        manager.seed_stopped(&source).await;
        Self {
            root,
            state,
            manager,
            selection,
            source,
        }
    }

    async fn restart(&mut self) {
        self.state =
            reopen_goal_runtime_fixture(&self.state, &self.root.path().join("domain.sqlite")).await;
        self.manager = install(self.root.path(), &mut self.state);
    }

    fn answer(&self, response: Answer) {
        fs::write(self.root.path().join("broker.answer"), framed(&response)).unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("broker.calls")).unwrap()
    }

    async fn wake(&self, code: &str, message: bool) -> BackendDispatchError {
        let agent = &self.source.agent_id;
        let rest = put_to_rest(&self.state, agent, "rest").await;
        if message {
            queue_message(&self.state, agent).await;
        }
        self.answer(Answer::refused(code, "held"));
        Box::pin(wake(
            &self.state,
            "wake",
            WakeBodyV1 {
                schema_version: 1,
                agent_id: agent.clone(),
                operation_id: rest.intent.operation_id,
                expected_journal_revision: rest.journal_revision,
                expected_provider_conversation_ref: Some(CONVERSATION.into()),
                message: None,
            },
        ))
        .await
        .unwrap_err()
    }

    async fn held(&self, message: bool) -> &'static str {
        let session = reserve_competing_writer(&self.state, "claude", CONVERSATION);
        name_holder(&self.state, &self.source.agent_id, session).await;
        let error = Box::pin(self.wake(HELD, message)).await;
        assert_eq!(error.code, HELD, "{error:?}");
        let details = error.details.unwrap();
        assert_eq!(details["conversationHolderSessionId"], session);
        assert_eq!(details["conversationHolder"]["name"], "Release notes");
        session
    }

    async fn step(&self) -> AgentRuntimeTransitionRecordV1 {
        self.state
            .store
            .active_agent_runtime_transition(&self.source.agent_id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn binding(&self) -> AgentInteractionBindingV1 {
        self.state
            .store
            .agent_interaction_for_agent(&self.source.agent_id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn retry(&self) -> Result<TransitionDriveOutcome, String> {
        let _guard = self
            .state
            .agent_operations
            .acquire(&self.source.agent_id)
            .await;
        Box::pin(drive_locked(&self.state, self.step().await, None)).await
    }

    async fn starts_once(&self, target: &AgentInteractionBindingV1) {
        let (_host, receipt) = self.manager.answer_prepared_launch(target).await;
        self.answer(Answer::Current(Box::new(receipt)));
        let before = self.calls();
        let outcome = Box::pin(self.retry()).await;
        assert!(
            matches!(outcome, Ok(TransitionDriveOutcome::Committed(_))),
            "{outcome:?}"
        );
        assert_eq!(self.calls(), format!("{before}{CREATE}\n"));
        assert!(target.same_runtime_authority(&self.binding().await));
        assert_eq!(
            target.provider_conversation_ref,
            self.source.provider_conversation_ref
        );
    }
}

async fn wait_and_start(restart: bool) {
    let mut chat = Chat::new().await;
    let holder = Box::pin(chat.held(false)).await;
    let target = chat.binding().await;
    let _ = backend_log::take_recorded();
    if restart {
        chat.restart().await;
    }
    for _ in 0..3 {
        assert_eq!(Box::pin(chat.retry()).await.unwrap_err(), HELD);
    }
    assert_eq!(
        backend_log::take_recorded()
            .iter()
            .filter(|event| event.name() == "chat_wake_blocked")
            .count(),
        usize::from(restart)
    );
    release_competing_writer(&chat.state, holder);
    Box::pin(chat.starts_once(&target)).await;
    let requests: Vec<hmux_client::ManagedCreateAdvanceRequest> =
        decode_frames(&fs::read(chat.root.path().join("broker.requests")).unwrap());
    assert_eq!(requests.len(), 5);
    for request in &requests[1..] {
        assert_eq!(
            request.request().session_id(),
            requests[0].request().session_id()
        );
        assert_eq!(
            request.request().idempotency_key(),
            requests[0].request().idempotency_key()
        );
    }
}

#[tokio::test]
async fn names_the_holder_and_starts_once_when_released() {
    Box::pin(wait_and_start(false)).await;
}

#[tokio::test]
async fn restart_during_the_wait_keeps_the_launch_identity() {
    Box::pin(wait_and_start(true)).await;
}

#[tokio::test]
async fn continuing_the_conversation_elsewhere_ends_the_wait() {
    let mut chat = Chat::new().await;
    let holder = Box::pin(chat.held(false)).await;
    let before = chat.calls();
    release_competing_writer(&chat.state, holder);
    let project = ClaudeProject::new(chat.root.path(), &mut chat.state).await;
    let (_, resumed) = preview_and_apply_request(&chat.state, &project.request("continued")).await;
    assert_eq!(resumed["receipt"]["state"], "succeeded", "{resumed}");
    assert_wake_ended(&chat.state, &chat.source.agent_id, &resumed).await;
    assert_eq!(chat.calls(), before);
}

#[tokio::test]
async fn another_refusal_parks_the_wake() {
    let mut chat = Chat::new().await;
    let _ = Box::pin(chat.wake("another_refusal", false)).await;
    let parked = chat.step().await;
    assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
    assert_eq!(
        parked.target_failure.unwrap().provider_code,
        "claude_conversation_managed_create_recovery_required"
    );
    // A previous build left the same failure for a writer refusal.
    let before = chat.calls();
    chat.restart().await;
    assert!(matches!(
        Box::pin(chat.retry()).await.unwrap(),
        TransitionDriveOutcome::RepairRequired
    ));
    assert_eq!(chat.calls(), before);
}

#[tokio::test]
async fn a_stable_chat_refused_by_a_writer_still_waits_for_a_person() {
    let chat = Chat::new().await;
    chat.answer(Answer::refused(HELD, "held"));
    let error = chat
        .manager
        .resume_existing(&chat.selection, &chat.source)
        .await
        .unwrap_err();
    assert_eq!(
        error.kind,
        StructuredProviderRuntimeErrorKindV1::ExplicitRecoveryRequired
    );
    assert_eq!(
        error.code,
        "claude_conversation_managed_create_recovery_required"
    );
    let failed = chat.binding().await;
    let before = chat.calls();
    assert!(crate::agent_runtime_recovery::keep_refusal(&chat.state, &failed, &error).await);
    assert_eq!(
        chat.manager
            .attach_existing(&chat.selection, &failed)
            .await
            .unwrap_err()
            .code(),
        error.code
    );
    assert_eq!(chat.calls(), before);
}

#[tokio::test]
async fn a_replacement_refused_by_a_writer_still_requires_repair() {
    let chat = Chat::new().await;
    stop_for_replacement(&chat.state, &chat.source.agent_id, "change", false).await;
    let refused = Box::pin(crate::agent_runtime_close_apply::apply(
        &chat.state,
        "stop",
        crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: chat.source.agent_id.clone(),
        },
    ))
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_stop_conflict");
    chat.answer(Answer::refused(HELD, "held"));
    assert!(matches!(
        Box::pin(chat.retry()).await.unwrap(),
        TransitionDriveOutcome::RepairRequired
    ));
    assert_eq!(chat.calls().trim(), CREATE);
}

#[tokio::test]
async fn stopping_a_held_claude_chat_preserves_the_message_until_resume() {
    let mut chat = Chat::new().await;
    let holder = Box::pin(chat.held(true)).await;
    let before = chat.calls();
    let agent = chat.source.agent_id.clone();
    let queued = Box::pin(stop_wait(&chat.state, &agent)).await;
    assert_eq!(chat.calls(), before);
    release_competing_writer(&chat.state, holder);
    chat.restart().await;
    assert_quiet(&chat.state, &agent, &queued).await;
    assert_eq!(chat.calls(), before);
    chat.answer(Answer::Pending);
    Box::pin(resume_after_stop(
        &chat.state,
        &agent,
        "claude_conversation_managed_create_recovery_pending",
    ))
    .await;
    Box::pin(chat.starts_once(&chat.binding().await)).await;
}
