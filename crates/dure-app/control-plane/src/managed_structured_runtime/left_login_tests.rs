//! A switch away from a Chat whose own login failed stops its driver
//! without that login, and the driver never serves the Chat on the way
//! (#2662). The driver is a published Hmux session that a fake Hmux runtime
//! reconciles and stops, with a fake Codex app-server on its socket that
//! notes what it is asked.

use super::*;
#[cfg(unix)]
use crate::agent_conversation::{
    AgentProviderCommandErrorV1, AgentProviderCommandFuture, AgentProviderCommands,
};
#[cfg(unix)]
use crate::managed_create_recovery_test_support::publish_completed_successor;
#[cfg(unix)]
use dure_app::{
    AgentInterruptTurnRequestV1, AgentPendingAnswerIntentV1, AgentPendingRequestV1,
    AgentQueueReadRequestV1,
};
#[cfg(unix)]
use futures_util::{SinkExt, StreamExt};
#[cfg(unix)]
use hmux_client::{ManagedStopOutcome, ManagedStopReceipt, ManagedStopRequest};
#[cfg(unix)]
use hmux_host::local_discovery::{DiscoveryRoot, LifetimeLock};
#[cfg(unix)]
use serde_json::{Value, json};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(unix)]
use tokio_tungstenite::tungstenite::Message;

/// What the fake app-server notes, and holds back, as if it were a method:
/// its answer to a connection's WebSocket handshake.
#[cfg(unix)]
pub(super) const HANDSHAKE: &str = "handshake";

/// How the Chat's own login fails.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FailedLogin {
    /// Another sign-in took the account's folder since the Chat started.
    Replaced,
    /// The account's folder is gone, and with it the thread's history,
    /// which Codex then refuses to resume.
    FolderGone,
    /// Codex says nobody is signed in there, as for a revoked or expired
    /// token.
    SignedOut,
    /// The Chat runs on Codex's own login, which has no folder of Dure's,
    /// and Codex says nobody is signed in to it.
    DefaultSignedOut,
}

#[cfg(unix)]
pub(super) struct Fixture {
    _root: TempDir,
    _host: LifetimeLock,
    hmux_runtime: PathBuf,
    pub(super) manager: Arc<ManagedStructuredRuntimeManager<SqliteDomainStore>>,
    pub(super) binding: AgentInteractionBindingV1,
    pub(super) selection: AgentRuntimeSelectionV1,
    /// The driver's Hmux session.
    descriptor: SessionDescriptor,
    /// The methods the fake app-server was asked, in order.
    asked: Arc<std::sync::Mutex<Vec<String>>>,
    /// Wakes waiters whenever `asked` records another method.
    asked_notify: Arc<tokio::sync::Notify>,
    /// The method the fake app-server doesn't answer for as long as it is
    /// set, as one that is busy or hangs.
    pub(super) held: tokio::sync::watch::Sender<Option<&'static str>>,
    /// The method the fake app-server refuses for as long as it is set, as
    /// a Codex that cannot serve it.
    pub(super) refused: tokio::sync::watch::Sender<Option<&'static str>>,
}

#[cfg(unix)]
impl Fixture {
    pub(super) fn asked(&self, method: &str) -> usize {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|asked| *asked == method)
            .count()
    }

    pub(super) fn asked_methods(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    pub(super) async fn wait_asked(&self, method: &str) {
        loop {
            let notified = self.asked_notify.notified();
            if self.asked(method) > 0 {
                return;
            }
            notified.await;
        }
    }

    /// The fixture's own folder: its account home is `home`, its Codex
    /// `codex`.
    pub(super) fn base(&self) -> PathBuf {
        dunce::canonicalize(self._root.path()).unwrap()
    }

    pub(super) fn hmux_calls(&self) -> String {
        fs::read_to_string(self.hmux_runtime.with_extension("calls")).unwrap_or_default()
    }

    /// Makes the driver gone, so that the next attach creates a new runtime,
    /// and answers that create with `advance`.
    pub(super) fn answer_creates(&self, advance: &hmux_client::ManagedCreateAdvanceBrokerResponse) {
        frame(
            &self.hmux_runtime.with_extension("create-reconcile"),
            &ManagedCreateReconcileBrokerResponse::NotFound,
        );
        frame(&self.hmux_runtime.with_extension("advance"), advance);
    }

    /// Whether the driver's Hmux session was asked to stop.
    pub(super) fn stopped(&self) -> bool {
        self.hmux_calls()
            .lines()
            .any(|call| call == MANAGED_STOP_BROKER_SUBCOMMAND)
    }

    /// A stop the switch would make, to `next_login`.
    async fn stop(
        &self,
        next_login: Option<&AgentExecutionProfileV1>,
    ) -> Result<StoppedManagedRuntime, Error> {
        self.manager
            .stop_binding_preserving_files(&self.binding, true, next_login)
            .await
    }

    /// Nothing serves the Chat: no runtime was registered at any point,
    /// which would have woken the input that waits for one, and none is in
    /// its slot.
    async fn assert_unattached(&self, case: FailedLogin) {
        assert!(
            timeout(
                Duration::from_millis(50),
                self.manager.runtime_registry.registered()
            )
            .await
            .is_err(),
            "{case:?}: a runtime was registered"
        );
        assert!(
            self.manager
                .runtime_registry
                .resolve(&self.binding)
                .is_err(),
            "{case:?}: a connection was registered"
        );
        let slot = self
            .manager
            .slots
            .lock()
            .await
            .get(&self.binding.interaction_session_id)
            .cloned();
        if let Some(slot) = slot {
            assert!(
                slot.lock().await.is_none(),
                "{case:?}: a runtime is in the slot"
            );
        }
    }

    /// Queues a prompt for the Chat's next turn.
    async fn queue_prompt(&self) {
        self.manager
            .conversation_service
            .enqueue_turn(
                &AgentStartTurnIntentV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: self.binding.interaction_session_id.clone(),
                    runtime: self.binding.runtime.clone(),
                    turn_id: AgentTurnIdV1::new("turn-queued").unwrap(),
                    client_message_id: AgentClientMessageIdV1::new("message-queued").unwrap(),
                    input: "queued for the old login".into(),
                    requested_at_ms: 10,
                },
                None,
                dure_app::AgentQueuedInputRouteV1::Sent,
            )
            .await
            .unwrap();
    }

    /// How many prompts wait in the Chat's queue.
    pub(super) async fn queued(&self) -> usize {
        self.manager
            .conversation_service
            .read_queue(&AgentQueueReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                after_sequence: 0,
            })
            .await
            .unwrap()
            .inputs
            .len()
    }
}

#[cfg(unix)]
fn frame<T: serde::Serialize>(path: &Path, response: &T) {
    let payload = serde_json::to_vec(response).unwrap();
    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
    frame.extend(payload);
    fs::write(path, frame).unwrap();
}

#[cfg(unix)]
fn generation(digit: char) -> String {
    format!("credential-v2-{}", digit.to_string().repeat(64))
}

/// A Codex Chat on account `codex-a`, whose login fails as `failed` says, if any,
/// with its driver running since an earlier backend and no runtime attached:
/// its newest turn has `status`.
#[cfg(unix)]
pub(super) async fn fixture(
    failed: impl Into<Option<FailedLogin>>,
    status: &'static str,
) -> Fixture {
    chat_fixture(ManagedProviderKind::Codex, failed.into(), Some(status)).await
}

#[cfg(unix)]
pub(super) async fn chat_fixture(
    kind: ManagedProviderKind,
    failed: Option<FailedLogin>,
    status: Option<&'static str>,
) -> Fixture {
    driver_fixture(kind, failed, status, None).await
}

#[cfg(unix)]
async fn driver_fixture(
    kind: ManagedProviderKind,
    failed: Option<FailedLogin>,
    status: Option<&'static str>,
    wake: Option<&mut crate::ServiceState>,
) -> Fixture {
    let root = tempfile::Builder::new()
        .prefix("dll")
        .tempdir_in("/tmp")
        .unwrap();
    let base = dunce::canonicalize(root.path()).unwrap();
    let discovery_root = base.join("discovery");
    let state_root = base.join("state");
    let credential_home = base.join("home");
    let account = credential_home.join("accounts").join("codex-a");
    for directory in [
        &discovery_root,
        &state_root,
        &credential_home,
        &credential_home.join("accounts"),
        &account,
    ] {
        owner_directory(directory);
    }
    let provider = base.join("codex");
    write_fixture_executable(&provider, "#!/bin/sh\nexit 97\n");
    let hmux_runtime = base.join("hmux-runtime");
    write_fixture_executable(
        &hmux_runtime,
        format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$2\" >> \"$0.calls\"\ncase \"$2\" in\n  \
             {MANAGED_CREATE_RECONCILE_BROKER_SUBCOMMAND}) exec cat \"$0.create-reconcile\" ;;\n  \
             {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND}) exec cat \"$0.stop-reconcile\" ;;\n  \
             {MANAGED_STOP_BROKER_SUBCOMMAND}) exec cat \"$0.stop\" ;;\n  \
             {MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND}) [ -f \"$0.advance\" ] || exit 64; \
             exec cat \"$0.advance\" ;;\n  *) exit 64 ;;\nesac\n"
        ),
    );

    let store = Arc::new(
        SqliteDomainStore::open(base.join("domain.sqlite"))
            .await
            .unwrap(),
    );
    seed_provider(&store, &base, 1, kind.id()).await;
    let agent = store
        .agent(&AgentIdV1::new(format!("agent-{}-scale-0", kind.id())).unwrap())
        .await
        .unwrap()
        .unwrap();
    let registered = |generation: String| CredentialFixture {
        directory_name: ProviderCredentialProfileDirectoryNameV1::new(
            &ProviderIdV1::new(CODEX_PROVIDER_ID).unwrap(),
            "codex-a",
        )
        .unwrap(),
        generation,
        reference_id: "codex-a".into(),
    };
    let own = registered(generation('1'));
    let own = (kind == ManagedProviderKind::Codex && failed != Some(FailedLogin::DefaultSignedOut))
        .then_some(&own);
    let login = execution_profile(&store, &credential_home, own).await;
    match failed {
        Some(FailedLogin::Replaced) => {
            let marker = account.join(".dure-profile-generation-v1");
            fs::write(&marker, format!("{}\n", generation('2'))).unwrap();
            fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
        }
        Some(FailedLogin::FolderGone) => {
            fs::rename(&account, base.join("codex-a-moved")).unwrap();
        }
        Some(FailedLogin::SignedOut | FailedLogin::DefaultSignedOut) | None => {}
    }

    let request = StructuredProviderOpenRequestV1 {
        agent_id: agent.agent_id.clone(),
        execution_profile: login.clone(),
        provider_conversation_ref: status.map(|_| "thread-left".into()),
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
    };
    let binding = initial_binding(&agent, &request, "generation-1").unwrap();
    let conversation_service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    conversation_service.create(&binding).await.unwrap();
    // The Chat ran under an earlier backend, which settled its history.
    let binding = if status.is_some() {
        settle_history(&conversation_service, &binding).await
    } else {
        binding
    };
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent.agent_id.clone(),
        provider_id: ProviderIdV1::new(kind.id()).unwrap(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: login,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 3,
    };
    store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let manager = ManagedStructuredRuntimeManager::new(
        ManagedStructuredRuntimeConfiguration::new(
            "generation-1",
            ManagedProviderExecutable::new(kind, provider.clone()),
            provider,
            hmux_runtime.clone(),
            discovery_root.clone(),
            state_root.clone(),
            state_root,
        )
        .unwrap(),
        Arc::new(ProviderCredentialProfileRegistry::new(
            credential_home,
            Arc::clone(&store),
        )),
        Arc::clone(&conversation_service),
        Arc::new(AgentConversationRuntimeRegistry::default()),
        Arc::clone(&store),
    );

    // The backend published the target binding and started its driver,
    // but did not get to record TargetStarted.
    let waking = wake.is_some();
    let binding = if let Some(state) = wake {
        state.store = Arc::clone(&store);
        let asleep = crate::service_fixture::put_to_rest(state, &agent.agent_id, "rest").await;
        let dure_app::AgentRuntimeTransitionEffectAuthorizationV1::Authorized(woken) = store
            .authorize_agent_runtime_transition_wake(
                &dure_app::AgentRuntimeTransitionWakeRequestV1 {
                    schema_version: 1,
                    operation_id: asleep.intent.operation_id,
                    expected_journal_revision: asleep.journal_revision,
                    wake_operation_id: OperationIdV1::new("wake").unwrap(),
                    woken_at_ms: asleep.updated_at_ms + 1,
                },
            )
            .await
            .unwrap()
        else {
            panic!("first wake")
        };
        manager
            .replace_binding(&binding, &request, transition_runtime(&woken))
            .await
            .unwrap()
    } else {
        binding
    };

    // The driver an earlier backend started, which only its exact stop ends.
    let files = runtime_files(&manager.configuration, &binding).unwrap();
    ensure_runtime_directory(&files.directory).unwrap();
    let workspace_id = agent.workspace_id.as_str();
    let (host, receipt) = publish_completed_successor(
        &discovery_root,
        workspace_id,
        &files.session_id,
        &files.idempotency_key,
        kind.id(),
    );
    if waking {
        // A new installation has a different launcher command. Replaying
        // create cannot reproduce the earlier request digest.
        managed_create_checkpoint::prepare_managed_create_checkpoint(
            &files,
            workspace_id,
            &files.session_id,
            &files.idempotency_key,
            &digest("earlier launcher"),
        )
        .unwrap();
        use hmux_client::recovery_journal::managed_create_ledger::{
            ManagedCreateLedgerState, reserve,
        };
        let ManagedCreateLedgerState::Prepared(mut launch) = reserve(
            &discovery_root,
            workspace_id,
            &files.session_id,
            &files.idempotency_key,
            &"a".repeat(64),
        )
        .unwrap() else {
            panic!("first launch")
        };
        launch.checkpoint_pre_spawn_absence().unwrap();
        launch
            .mark_spawn_reserved(ProcessDescriptor {
                process_id: 999_991,
                start_marker: "999991-1".into(),
            })
            .unwrap();
        launch.release_with_barrier_proof().unwrap();
        launch
            .complete(serde_json::to_string(&receipt).unwrap())
            .unwrap();
    }
    frame(
        &hmux_runtime.with_extension("create-reconcile"),
        &ManagedCreateReconcileBrokerResponse::Completed(Box::new(receipt)),
    );
    let descriptor = SessionDescriptor::from(
        DiscoveryRoot::open(&discovery_root)
            .unwrap()
            .find_manifest_by_session(workspace_id, &files.session_id)
            .unwrap(),
    );
    let stop = ManagedStopRequest::new(
        format!(
            "{}-stop-{}",
            kind.process_namespace(),
            &digest(&descriptor.session_id)[..24]
        ),
        &descriptor.session_id,
        &descriptor.workspace_id,
    )
    .and_then(|request| {
        request.with_expected_fence(
            &descriptor.runner_principal,
            &descriptor.runner_instance,
            descriptor.channel_epoch.parse().unwrap(),
            &descriptor.host_instance_id,
            &descriptor.terminal_epoch,
        )
    })
    .unwrap();
    frame(
        &hmux_runtime.with_extension("stop-reconcile"),
        &ManagedStopBrokerResponse::refused(
            "hmux_managed_stop_intent_not_found",
            "no prior stop intent",
        ),
    );
    frame(
        &hmux_runtime.with_extension("stop"),
        &ManagedStopBrokerResponse::Completed(Box::new(
            ManagedStopReceipt::from_request(&stop, ManagedStopOutcome::Stopped, "test-stopped")
                .unwrap(),
        )),
    );

    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let asked_notify = Arc::new(tokio::sync::Notify::new());
    let held = tokio::sync::watch::Sender::new(None);
    let refused = tokio::sync::watch::Sender::new(None);
    app_server(
        &files.endpoint,
        &exact_directory(&base.join("workspace-0")).unwrap(),
        &account,
        failed,
        status.unwrap_or("completed"),
        crate::pi_session_client::SessionId::for_binding(&binding).ok(),
        Arc::clone(&asked),
        Arc::clone(&asked_notify),
        (held.subscribe(), refused.subscribe()),
    );
    Fixture {
        _root: root,
        _host: host,
        hmux_runtime,
        manager: Arc::new(manager),
        binding,
        selection,
        descriptor,
        asked,
        asked_notify,
        held,
        refused,
    }
}

#[cfg(unix)]
async fn updated_backend(old: &crate::ServiceState, chat: &Fixture) -> crate::ServiceState {
    use crate::service_fixture::reopen_goal_runtime_fixture;

    let mut state = reopen_goal_runtime_fixture(old, &chat.base().join("domain.sqlite")).await;
    state.hmux_identity.discovery_root = chat.manager.configuration.discovery_root.clone();
    let mut config = chat.manager.configuration.clone();
    config
        .backend_generation
        .clone_from(&state.descriptor.generation);
    config.provider_launcher_executable = chat.base().join("new-launcher");
    write_fixture_executable(&config.provider_launcher_executable, "#!/bin/sh\nexit 97\n");
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::new(
        chat.base().join("home"),
        Arc::clone(&state.store),
    ));
    let manager = ManagedStructuredRuntimeManager::new(
        config,
        Arc::clone(&state.credential_profiles),
        Arc::clone(state.agent_conversations.service()),
        Arc::clone(&state.agent_conversation_runtimes),
        Arc::clone(&state.store),
    );
    let mut runtimes =
        crate::structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(chat.selection.provider_id.clone(), Arc::new(manager))
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    state
}

#[cfg(unix)]
#[tokio::test]
async fn an_update_during_wake_adopts_the_running_chat_in_one_pass() {
    use crate::agent_runtime_transition_apply::{TransitionDriveOutcome, drive_locked};
    use crate::service_fixture::goal_runtime_fixture;

    let (_root, mut old) = goal_runtime_fixture().await;
    let chat = driver_fixture(
        ManagedProviderKind::Codex,
        None,
        Some("completed"),
        Some(&mut old),
    )
    .await;
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let _guard = state.agent_operations.acquire(agent).await;
    let wake = state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wake.journal_revision, 3);
    let outcome = drive_locked(&state, wake, None).await;
    assert!(
        matches!(outcome, Ok(TransitionDriveOutcome::Committed(_))),
        "{outcome:?}"
    );
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { authority, .. } =
        crate::agent_runtime_projection::read_locked(&state, agent)
            .await
            .unwrap()
    else {
        panic!("wake did not commit")
    };
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = *authority else {
        panic!("expected Chat")
    };
    assert!(binding.same_runtime_authority(&chat.binding));
    assert_eq!(
        binding.provider_conversation_ref.as_deref(),
        Some("thread-left")
    );
    assert_eq!(chat.asked("thread/resume"), 1);
    assert!(!chat.stopped());
    assert!(
        !chat
            .hmux_calls()
            .contains(MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND)
    );
    assert_eq!(
        LocalSessionCatalog::new(&chat.manager.configuration.discovery_root)
            .list()
            .unwrap()
            .len(),
        1
    );
}

/// A Codex app-server on `socket` running thread `thread-left` in `cwd` on
/// the login in `home`, which fails there as `failed` says. Its newest turn
/// has `status`. It notes each method it is asked in `asked`, and answers
/// the one in `held` only once it no longer is, and refuses the one in
/// `refused`. It leaves the thread's turns to pages when those are held.
#[allow(clippy::too_many_arguments)]
#[cfg(unix)]
fn app_server(
    socket: &Path,
    cwd: &Path,
    home: &Path,
    failed: Option<FailedLogin>,
    status: &'static str,
    session: Option<crate::pi_session_client::SessionId>,
    asked: Arc<std::sync::Mutex<Vec<String>>>,
    asked_notify: Arc<tokio::sync::Notify>,
    (held, refused): (
        tokio::sync::watch::Receiver<Option<&'static str>>,
        tokio::sync::watch::Receiver<Option<&'static str>>,
    ),
) {
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    let home = home.to_string_lossy().into_owned();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (cwd, home, asked, asked_notify) = (
                cwd.clone(),
                home.clone(),
                Arc::clone(&asked),
                Arc::clone(&asked_notify),
            );
            let session = session.clone();
            let (mut held, refused) = (held.clone(), refused.clone());
            tokio::spawn(async move {
                asked.lock().unwrap().push(HANDSHAKE.into());
                asked_notify.notify_waiters();
                let _ = held.wait_for(|held| *held != Some(HANDSHAKE)).await;
                let mut socket = accept_async(stream).await.unwrap();
                let mut running = false;
                while let Some(Ok(Message::Text(source))) = socket.next().await {
                    let request: Value = serde_json::from_str(&source).unwrap();
                    let Some(id) = request.get("id").cloned() else {
                        continue;
                    };
                    let method = request["method"].as_str().unwrap_or_default().to_owned();
                    asked.lock().unwrap().push(method.clone());
                    asked_notify.notify_waiters();
                    let paged = *held.borrow() == Some("thread/turns/list");
                    let _ = held.wait_for(|held| *held != Some(method.as_str())).await;
                    if *refused.borrow() == Some("disconnect") {
                        return;
                    }
                    let reply = match method.as_str() {
                        method if *refused.borrow() == Some(method) => {
                            json!({ "id": id, "error": { "code": -32600, "message": "refused" } })
                        }
                        "thread/start" => {
                            json!({"id":id, "result":{"thread":{"id":"thread-left","turns":[]},"cwd":cwd}})
                        }
                        "turn/start" => json!({"id":id,"result":{"turn":{"id":"provider-turn-1"}}}),
                        "turn/steer" | "turn/interrupt" | "abort" => json!({"id":id,"result":{}}),
                        "get_state" => json!({"id":id,"result":{
                            "sessionId":session.as_ref().unwrap().as_str(),"sessionFile":format!("{cwd}/session.jsonl"),
                            "isStreaming":running,"isCompacting":false,"pendingMessageCount":0,"pendingPrompt":false,
                            "pendingUi":[],"thinkingLevel":"off","model":{"provider":"fixture","id":"model"}
                        }}),
                        "get_entries" => json!({"id":id,"result":{"entries":[],"leafId":null}}),
                        "prompt_status" => json!({"id":id,"result":{"status":"missing"}}),
                        "prompt" => {
                            running = true;
                            json!({"id":id,"result":{"accepted":true}})
                        }
                        "initialize" => json!({ "id": id, "result": { "codexHome": home } }),
                        "account/read"
                            if matches!(
                                failed,
                                Some(FailedLogin::SignedOut | FailedLogin::DefaultSignedOut)
                            ) =>
                        {
                            json!({ "id": id, "result": {
                                "account": null, "requiresOpenaiAuth": true,
                            }})
                        }
                        "account/read" => {
                            json!({ "id": id, "result": { "account": { "type": "apiKey" } } })
                        }
                        "config/read" => json!({ "id": id, "result": { "config": {} } }),
                        // Codex 0.179.0's answer when the thread's rollout
                        // was in the folder that is gone.
                        "thread/resume" if failed == Some(FailedLogin::FolderGone) => {
                            json!({ "id": id, "error": {
                                "code": -32600,
                                "message": "invalid paginated history lineage for thread-left: missing source rollout",
                            }})
                        }
                        "thread/resume" if paged => json!({ "id": id, "result": {
                            "thread": { "id": "thread-left", "turns": [] },
                            "turnsBackwardsCursor": "newest",
                            "cwd": cwd,
                        }}),
                        "thread/resume" => json!({ "id": id, "result": {
                            "thread": { "id": "thread-left", "turns": [turn(status)] },
                            "cwd": cwd,
                        }}),
                        "thread/turns/list" => {
                            json!({ "id": id, "result": {
                                "data": [turn(status)], "nextCursor": null,
                            }})
                        }
                        "model/list" => json!({ "id": id, "result": { "data": [] } }),
                        _ => {
                            json!({ "id": id, "error": { "code": -32601, "message": "unavailable" } })
                        }
                    };
                    if socket
                        .send(Message::Text(reply.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    });
}

#[cfg(unix)]
fn turn(status: &str) -> Value {
    json!({
        "id": "provider-turn-1",
        "status": status,
        "startedAt": 1,
        "completedAt": (status == "completed").then_some(2),
        "items": [{ "type": "userMessage", "id": "user-1", "content": [{ "text": "Prompt 1" }] }],
    })
}

#[cfg(unix)]
#[tokio::test]
async fn a_login_preview_leaves_the_account_files_alone() {
    let fixture = fixture(None, "idle").await;
    let home = fixture._root.path().join("home");
    let account = home.join("accounts/codex-a");
    let marker = account.join(".dure-profile-generation-v1");
    fs::write(&marker, format!("{}\n", generation('1'))).unwrap();
    fs::set_permissions(marker, fs::Permissions::from_mode(0o600)).unwrap();
    owner_directory(&home.join(".codex"));
    fs::write(home.join(".codex/config.toml"), "# shared").unwrap();
    let files = || {
        fs::read_dir(&account)
            .unwrap()
            .map(|f| f.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = files();
    let binding = &fixture.binding;
    let confirmed = fixture
        .manager
        .confirm_login(
            &binding.provider_id,
            &binding.execution_profile,
            crate::codex_structured_connection::SWITCH_LOGIN_PROBE,
        )
        .await
        .unwrap();
    assert!(!confirmed, "the fixture executable gives no answer");
    assert_eq!(files(), before);
}

/// A switch to another login stops the driver of a Chat whose own login
/// failed as `case` says, and asks that login nothing: no `account/read`
/// beyond the one that found a signed-out Codex, no `model/list`, which a
/// ready session asks for. A prompt queued for the Chat never reaches the
/// old driver: no turn starts there, nothing is registered that would take
/// it, and it waits for the Chat's next login.
#[cfg(unix)]
async fn assert_a_switch_stops_the_driver_without_the_login(case: FailedLogin) {
    let fixture = fixture(case, "completed").await;
    fixture.queue_prompt().await;
    assert_eq!(fixture.queued().await, 1, "{case:?}");

    let stopped = fixture
        .stop(Some(&AgentExecutionProfileV1::ProviderDefault))
        .await
        .unwrap_or_else(|error| {
            panic!(
                "{case:?}: {error:?}; hmux: {}; asked: {:?}",
                fixture.hmux_calls(),
                fixture.asked.lock().unwrap(),
            )
        });

    assert!(stopped.descriptor.is_some(), "{case:?}");
    assert!(fixture.stopped(), "{case:?}: {}", fixture.hmux_calls());
    assert_eq!(fixture.asked("thread/resume"), 1, "{case:?}");
    assert_eq!(
        fixture.asked("account/read"),
        usize::from(case == FailedLogin::SignedOut),
        "{case:?}"
    );
    assert_eq!(fixture.asked("model/list"), 0, "{case:?}");
    assert_eq!(fixture.asked("turn/start"), 0, "{case:?}");
    assert_eq!(
        fixture.queued().await,
        1,
        "{case:?}: the prompt left the queue"
    );
    fixture.assert_unattached(case).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_switch_stops_the_driver_of_a_replaced_login() {
    assert_a_switch_stops_the_driver_without_the_login(FailedLogin::Replaced).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_switch_stops_the_driver_of_a_signed_out_login() {
    assert_a_switch_stops_the_driver_without_the_login(FailedLogin::SignedOut).await;
}

/// A switch away from a login whose folder is gone keeps the source, and
/// says why: the thread's history went with the folder, so no login can
/// continue the conversation, and its driver is the only live copy. The
/// stop doesn't reach the driver at all, so nothing it could answer from
/// memory decides.
#[cfg(unix)]
#[tokio::test]
async fn a_switch_keeps_a_source_whose_login_folder_is_gone() {
    let case = FailedLogin::FolderGone;
    let fixture = fixture(case, "completed").await;
    fixture.queue_prompt().await;

    let error = fixture
        .stop(Some(&AgentExecutionProfileV1::ProviderDefault))
        .await
        .unwrap_err();

    assert_eq!(
        (error.kind, error.code.as_str()),
        (
            ErrorKind::CredentialUnavailable,
            "managed_provider_credential_unavailable"
        ),
        "{error:?}"
    );
    assert!(error.retains_source(), "{error:?}");
    assert!(fixture.asked.lock().unwrap().is_empty());
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
    assert_eq!(fixture.queued().await, 1);
    fixture.assert_unattached(case).await;
}

/// A driver of a login left behind that is busy stays as it was: nothing
/// stops it, it runs on unattached, and the Chat's next turn meets the
/// login check again.
#[cfg(unix)]
#[tokio::test]
async fn a_busy_driver_of_a_login_left_behind_runs_on_unattached() {
    let case = FailedLogin::Replaced;
    let fixture = fixture(case, "inProgress").await;

    let error = fixture
        .stop(Some(&AgentExecutionProfileV1::ProviderDefault))
        .await
        .unwrap_err();

    assert_eq!(error.kind, ErrorKind::SourceBusy, "{error:?}");
    assert!(error.retains_source(), "{error:?}");
    assert_eq!(fixture.asked("thread/resume"), 1);
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
    fixture.assert_unattached(case).await;
    let next = fixture
        .manager
        .attach_existing_runtime(&fixture.selection, &fixture.binding)
        .await
        .unwrap_err();
    assert!(next.kind.is_login_failure(), "{next:?}");
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

/// A stop that keeps the login, as a sleep, a restart or a move does,
/// keeps a source whose login failed, as before: the Chat would start on
/// that login again. It reaches neither the driver nor Codex.
#[cfg(unix)]
#[tokio::test]
async fn a_stop_that_keeps_the_login_keeps_a_source_whose_login_failed() {
    let case = FailedLogin::Replaced;
    let fixture = fixture(case, "completed").await;
    let same = fixture.binding.execution_profile.clone();

    for next_login in [None, Some(&same)] {
        let error = fixture.stop(next_login).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::CredentialStale, "{error:?}");
        assert!(error.retains_source(), "{error:?}");
    }

    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(fixture.asked.lock().unwrap().is_empty());
    fixture.assert_unattached(case).await;
}

/// A connection to a driver busy with a turn, which can let go of it as a
/// Codex connection does (`detaches`) or can't, as OpenCode's and Pi's.
#[derive(Default)]
#[cfg(unix)]
struct BusyConnection {
    detaches: bool,
    detached: AtomicBool,
    commands: AtomicUsize,
}

#[cfg(unix)]
impl BusyConnection {
    fn command(&self) -> AgentProviderCommandFuture<'_> {
        self.commands.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Err(AgentProviderCommandErrorV1::new(
                "test_command",
                "a connection attached to stop takes no commands",
            ))
        })
    }
}

#[cfg(unix)]
impl AgentProviderCommands for BusyConnection {
    fn start_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.command()
    }

    fn answer_pending<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentPendingAnswerIntentV1,
        _request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.command()
    }

    fn interrupt_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.command()
    }
}

#[cfg(unix)]
impl ManagedProviderConnection for BusyConnection {
    fn is_connected(&self) -> bool {
        true
    }

    fn begin_idle_drain(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        Box::pin(async { false })
    }

    fn cancel_drain(&self) {}

    fn activity(&self) -> crate::managed_provider_connection::ActivityFuture<'_> {
        Box::pin(async { None })
    }

    fn detach(
        &self,
    ) -> Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>>> {
        self.detaches.then(|| {
            Box::pin(async {
                self.detached.store(true, Ordering::SeqCst);
            }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>>
        })
    }
}

/// A connection attached only to stop a busy driver lets go of it, whether
/// it can detach (Codex) or not (OpenCode, Pi): its handler ends, it takes
/// no command, and nothing stops the driver, which runs on unattached.
#[cfg(unix)]
#[tokio::test]
async fn a_connection_attached_to_stop_a_busy_driver_lets_go_of_it() {
    let fixture = fixture(FailedLogin::Replaced, "completed").await;
    for detaches in [true, false] {
        let connection = Arc::new(BusyConnection {
            detaches,
            ..BusyConnection::default()
        });
        let (held, ended) = tokio::sync::oneshot::channel::<()>();
        let handler = tokio::spawn(async move {
            let _held = held;
            std::future::pending::<()>().await;
        });
        let attached = AttachedProviderConnection {
            binding: fixture.binding.clone(),
            connection: Arc::clone(&connection) as Arc<dyn ManagedProviderConnection>,
            commands: Arc::clone(&connection) as Arc<dyn AgentProviderCommands>,
            handler,
        };

        let error = fixture
            .manager
            .stop_or_let_go(&fixture.binding, &fixture.descriptor, attached)
            .await
            .unwrap_err();

        assert_eq!(error.kind, ErrorKind::SourceBusy, "{detaches}: {error:?}");
        assert_eq!(connection.detached.load(Ordering::SeqCst), detaches);
        assert!(
            timeout(Duration::from_secs(5), ended)
                .await
                .unwrap()
                .is_err(),
            "{detaches}: the handler still runs"
        );
        assert_eq!(connection.commands.load(Ordering::SeqCst), 0);
        assert!(!fixture.stopped(), "{detaches}: {}", fixture.hmux_calls());
    }
}

#[cfg(unix)]
struct CancellingDrainConnection {
    accepting: AtomicBool,
}

#[cfg(unix)]
impl AgentProviderCommands for CancellingDrainConnection {
    fn queue_ready<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<bool, AgentProviderCommandErrorV1>> + Send + 'a,
        >,
    > {
        let ready = self.accepting.load(Ordering::SeqCst);
        Box::pin(async move { Ok(ready) })
    }

    fn start_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async {
            Err(AgentProviderCommandErrorV1::new(
                "test_command",
                "unexpected start_turn",
            ))
        })
    }

    fn answer_pending<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentPendingAnswerIntentV1,
        _request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async {
            Err(AgentProviderCommandErrorV1::new(
                "test_command",
                "unexpected answer_pending",
            ))
        })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async {
            Err(AgentProviderCommandErrorV1::new(
                "test_command",
                "unexpected interrupt_turn",
            ))
        })
    }
}

#[cfg(unix)]
impl ManagedProviderConnection for CancellingDrainConnection {
    fn is_connected(&self) -> bool {
        true
    }

    fn begin_idle_drain(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        self.accepting.store(false, Ordering::SeqCst);
        Box::pin(async { false })
    }

    fn cancel_drain(&self) {
        self.accepting.store(true, Ordering::SeqCst);
    }

    fn activity(&self) -> crate::managed_provider_connection::ActivityFuture<'_> {
        Box::pin(async { None })
    }
}

/// Cancelling an idle drain after `drain_and_stop` fails restores turn
/// acceptance and publishes a Runtime notification so continuation wakes any
/// queued turn that saw the drain refuse.
#[cfg(unix)]
#[tokio::test]
async fn cancelling_an_idle_drain_publishes_a_runtime_notification() {
    let fixture = fixture(FailedLogin::Replaced, "completed").await;
    let connection = Arc::new(CancellingDrainConnection {
        accepting: AtomicBool::new(true),
    });
    let files = runtime_files(&fixture.manager.configuration, &fixture.binding).unwrap();
    let slot = fixture.manager.slot(&fixture.binding).await;
    *slot.lock().await = Some(ActiveManagedRuntime {
        binding: fixture.binding.clone(),
        cwd: fixture.base(),
        descriptor: fixture.descriptor.clone(),
        files,
        settings: ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
        bridge: Arc::clone(&connection) as Arc<dyn ManagedProviderConnection>,
    });

    let mut notifications = fixture.manager.conversation_service.subscribe_state();
    let error = fixture
        .manager
        .stop_binding(&fixture.binding, true)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::SourceBusy, "{error:?}");
    assert!(
        connection.accepting.load(Ordering::SeqCst),
        "cancel_drain must restore turn acceptance before notifying"
    );
    let notice = notifications
        .try_recv()
        .expect("cancelling an idle drain must publish a Runtime notification");
    assert_eq!(
        notice.interaction_session_id,
        fixture.binding.interaction_session_id
    );
    assert!(
        notice
            .kinds
            .contains(&crate::agent_conversation::AgentConversationNotificationKindV1::Runtime),
        "{:?}",
        notice.kinds
    );
}

/// The backend keeps a session whose own login failed with these codes, and
/// the CLI and the desktop app word exactly the ones their list names.
#[test]
fn login_failure_codes_are_the_clients_list() {
    let module = include_str!("../../../../../cli/lib/contracts/agent-login-failures.mjs");
    let list = module
        .split_once("AGENT_LOGIN_FAILURES = Object.freeze([")
        .and_then(|(_, rest)| rest.split_once("]);"))
        .expect("the list the CLI and the app read")
        .0;
    let listed: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
    let failures = [
        super::super::map_credential_error(ProviderCredentialProfileErrorV1::Unavailable),
        super::super::map_credential_error(ProviderCredentialProfileErrorV1::StaleGeneration),
        crate::codex_structured_connection::signed_out(),
        crate::codex_structured_connection::runs_on_another_home(),
    ];
    for failure in &failures {
        assert!(failure.kind.is_login_failure(), "{failure:?}");
    }
    let codes: Vec<&str> = failures
        .iter()
        .map(|failure| failure.code.as_str())
        .collect();
    assert_eq!(codes, listed);

    // A change that restarts the session on its own login is refused by the
    // account registry before anything stops; the clients word that refusal
    // as the failure this runtime maps it to.
    let refusals = [
        ProviderCredentialProfileErrorV1::Unavailable,
        ProviderCredentialProfileErrorV1::StaleGeneration,
    ];
    let registry: Vec<String> = refusals
        .into_iter()
        .flat_map(|refusal| {
            [
                refusal.code().to_owned(),
                super::super::map_credential_error(refusal).code.to_string(),
            ]
        })
        .collect();
    assert_eq!(client_map(module, "OWN_LOGIN_REFUSALS"), registry);

    // Claude's runtime maps the same refusals to its own codes, which only a
    // Resume names (#2662).
    let claude: Vec<String> = refusals
        .into_iter()
        .flat_map(|refusal| {
            let claude = crate::structured_provider_runtime::claude_error(
                crate::claude_structured_runtime::map_credential_error(refusal),
            );
            let managed = super::super::map_credential_error(refusal);
            assert_eq!(claude.kind, managed.kind, "{refusal:?}");
            [claude.code, managed.code]
        })
        .collect();
    assert_eq!(client_map(module, "RESUME_LOGIN_REFUSALS"), claude);
}

/// The keys and values of one of the clients' frozen maps, in order.
fn client_map<'a>(module: &'a str, name: &str) -> Vec<&'a str> {
    module
        .split_once(&format!("{name} = Object.freeze({{"))
        .and_then(|(_, rest)| rest.split_once("});"))
        .expect("the map the CLI and the app read")
        .0
        .split(['"', ':', ',', ' ', '\n'])
        .filter(|part| !part.is_empty())
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn a_wake_held_by_another_session_names_it_once_and_leaves_it_alone() {
    use crate::agent_runtime_transition_apply::{
        AgentRuntimeInspectBodyV1,
        deferred::{WakeBodyV1, wake},
        drive_locked, inspect_projection,
    };
    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateLedgerState, reserve_with_rehost_recipe_and_conversation,
    };
    use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE as HELD;

    let (_root, old) = crate::service_fixture::goal_runtime_fixture().await;
    let chat = fixture(None, "completed").await;
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let asleep = crate::service_fixture::put_to_rest(&state, agent, "rest").await;
    let session = "session-0123456789abcdef0123456789abcdef";
    let conversation =
        hmux_client::ProviderConversationIdentitySeed::new("codex", "thread-left").unwrap();
    let ManagedCreateLedgerState::Prepared(mut other) =
        reserve_with_rehost_recipe_and_conversation(
            &state.hmux_identity.discovery_root,
            "another-workspace",
            session,
            "other-start",
            &"a".repeat(64),
            None,
            Some(&conversation),
        )
        .unwrap()
    else {
        panic!("expected a writer")
    };
    other.checkpoint_pre_spawn_absence().unwrap();
    drop(other);
    frame(
        &chat.hmux_runtime.with_extension("advance"),
        &hmux_client::ManagedCreateAdvanceBrokerResponse::refused(HELD, "held"),
    );
    let mut body = WakeBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
        operation_id: asleep.intent.operation_id,
        expected_journal_revision: asleep.journal_revision,
        expected_provider_conversation_ref: Some("thread-left".into()),
        message: None,
    };
    let _ = backend_log::take_recorded();
    let first = wake(&state, "first", body.clone()).await.unwrap_err();
    assert_eq!(first.code, HELD, "{first:?}");
    let step = state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
        .unwrap();
    body.expected_journal_revision = step.journal_revision;
    for _ in 0..2 {
        let _guard = state.agent_operations.acquire(agent).await;
        assert_eq!(
            drive_locked(&state, step.clone(), None).await.unwrap_err(),
            HELD
        );
    }
    let inspect = || {
        inspect_projection(
            &state,
            AgentRuntimeInspectBodyV1 {
                schema_version: 1,
                agent_id: agent.clone(),
            },
        )
    };
    let observed = serde_json::to_value(inspect().await.unwrap()).unwrap();
    assert_eq!(observed["conversationHolderSessionId"], session);
    let refusal = wake(&state, "new-wake", body).await.unwrap_err();
    assert_eq!(refusal.code, HELD);
    assert_eq!(
        refusal.details.unwrap()["conversationHolderSessionId"],
        session
    );
    assert!(!chat.stopped());
    let logged: Vec<_> = backend_log::take_recorded()
        .into_iter()
        .filter(|event| event.name() == "chat_wake_held")
        .collect();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].field("session"), Some(&json!(session)));
    assert_eq!(logged[0].field("cause"), Some(&json!(HELD)));

    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateReconcileLedgerState, reconcile_identity,
    };
    let launch = hmux_client::ManagedCreateReconcileRequest::new(
        "other-start",
        session,
        "another-workspace",
    )
    .unwrap();
    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut other) =
        reconcile_identity(&state.hmux_identity.discovery_root, &launch).unwrap()
    else {
        panic!("the other session was changed")
    };
    other.abandon_before_completion().unwrap();
    drop(other);
    let freed = serde_json::to_value(inspect().await.unwrap()).unwrap();
    assert!(freed.get("conversationHolderSessionId").is_none());
}
