use super::child_result_delivery_tests::{apply_registered_child, register_child_project};
use super::*;
use structured_provider_runtime::{
    StructuredProviderOpenRequestV1, StructuredProviderRuntime, StructuredProviderRuntimeErrorV1,
    StructuredProviderRuntimeFuture, StructuredProviderRuntimeRegistry, StructuredProviderWaitV1,
};
use tokio::sync::Semaphore;

const OBSERVATION_CAPABILITY: &str = "agent_spawn.wait_observation.v1";

/// A chat runtime whose first chats wait for its download, until one permit
/// each lets them go on. They fail then, which ends their starts.
struct DownloadingRuntime {
    download: StdMutex<Option<StructuredProviderWaitV1>>,
    opened: Semaphore,
    released: Semaphore,
}

impl StructuredProviderRuntime for DownloadingRuntime {
    fn new_session_availability(&self) -> Result<(), StructuredProviderRuntimeErrorV1> {
        Ok(())
    }

    fn waiting_for(&self) -> Option<StructuredProviderWaitV1> {
        *self.download.lock().unwrap()
    }

    fn open(
        &self,
        _: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async {
            self.opened.add_permits(1);
            self.released.acquire().await.unwrap().forget();
            Err(CountingStructuredRuntime::unavailable())
        })
    }

    fn attach_existing<'a>(
        &'a self,
        _: &'a AgentRuntimeSelectionV1,
        _: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        unreachable!("a start never attaches")
    }

    fn open_replacement<'a>(
        &'a self,
        _: StructuredProviderOpenRequestV1,
        _: &'a AgentRuntimeTransitionRecordV1,
        _: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        unreachable!("a start replaces nothing")
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        unreachable!("a start replaces nothing")
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        unreachable!("a start replaces nothing")
    }

    fn stop_current<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        unreachable!("the chat never opened")
    }
}

/// The status of the start with this key, as the app asks for it.
async fn start_status(state: &ServiceState, key: &str, observe: bool) -> Value {
    let mut wire = orchestration_backend_request(state, "observe-start", "", Value::Null);
    wire.operation = "agent_spawn.status".into();
    wire.expected.required_capabilities = vec!["agent_spawn.status".into()];
    wire.body = json!({ "schemaVersion": 1, "idempotencyKey": key });
    if observe {
        wire.expected
            .required_capabilities
            .push(OBSERVATION_CAPABILITY.into());
        wire.body["observeWait"] = json!(true);
    }
    dispatch(state, &wire).await.unwrap()
}

#[tokio::test]
async fn a_starts_status_tells_what_its_chat_waits_for() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let runtime = Arc::new(DownloadingRuntime {
        download: StdMutex::new(Some(StructuredProviderWaitV1::ClaudeChatRuntime {
            received_bytes: 4096,
            total_bytes: Some(9000),
        })),
        opened: Semaphore::new(0),
        released: Semaphore::new(0),
    });
    let mut runtimes = StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(ProviderIdV1::new("codex").unwrap(), runtime.clone())
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let _repository = register_child_project(&state).await;
    let state = Arc::new(state);

    // A start in a terminal never waits for a chat's download.
    apply_registered_child(&state, json!({ "idempotencyKey": "in-a-terminal" }), None).await;
    let status = start_status(&state, "in-a-terminal", true).await;
    assert!(status.get("waitingFor").is_none());

    // Two chats wait for the same download, and both say so.
    let starts = ["first-chat", "second-chat"].map(|key| {
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            let fields =
                json!({ "idempotencyKey": key, "agentName": key, "interactionPreference": null });
            apply_registered_child(&state, fields, None).await
        })
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        runtime.opened.acquire_many(2),
    )
    .await
    .expect("both starts open their chat")
    .unwrap()
    .forget();
    let downloading =
        json!({ "kind": "claude_chat_runtime", "receivedBytes": 4096, "totalBytes": 9000 });
    for key in ["first-chat", "second-chat"] {
        assert_eq!(
            start_status(&state, key, true).await["waitingFor"],
            downloading
        );
        // A client that doesn't ask reads the status exactly as before.
        let plain = start_status(&state, key, false).await;
        assert_eq!(plain.as_object().unwrap().len(), 2);
    }

    // The size is optional, and a download that is gone is left out.
    *runtime.download.lock().unwrap() = Some(StructuredProviderWaitV1::ClaudeChatRuntime {
        received_bytes: 0,
        total_bytes: None,
    });
    assert_eq!(
        start_status(&state, "first-chat", true).await["waitingFor"],
        json!({ "kind": "claude_chat_runtime", "receivedBytes": 0 })
    );
    let download = runtime.download.lock().unwrap().take();
    assert!(
        start_status(&state, "first-chat", true)
            .await
            .get("waitingFor")
            .is_none()
    );

    // A start that has ended waits for nothing, whatever another one does.
    *runtime.download.lock().unwrap() = download;
    runtime.released.add_permits(2);
    for start in starts {
        start.await.unwrap();
    }
    assert!(
        start_status(&state, "first-chat", true)
            .await
            .get("waitingFor")
            .is_none()
    );
}
