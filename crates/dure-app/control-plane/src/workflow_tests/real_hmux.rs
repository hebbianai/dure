use super::*;

pub(super) struct RealHmux {
    pub root: PathBuf,
    pub discovery: PathBuf,
    runtime: PathBuf,
    requests: Arc<StdMutex<Vec<WorkflowSessionLaunchRequestV1>>>,
    refusals: Arc<StdMutex<VecDeque<WorkflowSessionLaunchFailureV1>>>,
    claude_reports_its_start: Arc<AtomicBool>,
}

impl RealHmux {
    pub fn install(root: TempDir, state: &mut ServiceState) -> Self {
        let guardian = PathBuf::from(std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").expect(
            "run this smoke through scripts/run-hmux-tests.mjs so fixture cleanup is supervised",
        ));
        assert!(
            dunce::canonicalize(root.path())
                .unwrap()
                .starts_with(guardian)
        );
        let runtime = dunce::canonicalize(PathBuf::from(
            std::env::var_os("DURE_QA_HMUX_RUNTIME").unwrap(),
        ))
        .unwrap();
        let cli = dunce::canonicalize(PathBuf::from(std::env::var_os("DURE_QA_HMUX_BIN").unwrap()))
            .unwrap();
        // Keep discovery evidence until the outer guardian has retired every
        // exact Host generation, including when a test panics during launch.
        let root = root.keep();
        let discovery = root.join("real-runtime-discovery");
        dure_private_files::create_private_directory(&discovery).unwrap();
        state.hmux_identity = resolve_hmux_toolchain_identity(&cli, &runtime, &discovery).unwrap();
        state.runtime_adapters = Arc::new(runtime_extension::local_hmux_runtime_registry(
            state.hmux_identity.clone(),
        ));
        let requests = Arc::new(StdMutex::new(Vec::new()));
        let refusals = Arc::new(StdMutex::new(VecDeque::new()));
        let claude_reports_its_start = Arc::new(AtomicBool::new(false));
        state.credential_aware_workflow_launcher = Arc::new(ObservedLauncher {
            inner: workflow_launch::HmuxWorkflowSessionLauncher::new(
                runtime.clone(),
                discovery.clone(),
            ),
            requests: Arc::clone(&requests),
            refusals: Arc::clone(&refusals),
            claude_hook: hmux_client::ManagedClaudeHookReporter::new(&runtime, &root)
                .with_discovery_root(&discovery),
            claude_reports_its_start: Arc::clone(&claude_reports_its_start),
            root: root.clone(),
        });
        state.workflow_prompt_deliverer =
            Arc::new(workflow_launch::HmuxWorkflowPromptDeliverer::new(
                discovery.clone(),
                state.agent_providers.clone(),
            ));
        state.workflow_prompt_activity_observer = Arc::new(
            workflow_launch::HmuxWorkflowPromptActivityObserver::new(discovery.clone()),
        );
        Self {
            root,
            discovery,
            runtime,
            requests,
            refusals,
            claude_reports_its_start,
        }
    }

    /// From now on each launched provider reports its start as a real Claude's
    /// `SessionStart` hook does, as the first report of its Host generation.
    /// The Host types a fresh Claude agent's brief only after that report
    /// (#2177); a fixture that only sleeps sends none, and its brief is held.
    pub fn claude_reports_its_start(&self) {
        self.claude_reports_its_start.store(true, Ordering::Release);
    }

    pub fn requests(&self) -> Vec<WorkflowSessionLaunchRequestV1> {
        self.requests.lock().unwrap().clone()
    }

    /// The next launch is refused with `code` before Hmux starts anything,
    /// as the launcher refuses a request it cannot carry.
    pub fn refuse_next_launch(&self, code: &'static str) {
        self.refusals
            .lock()
            .unwrap()
            .push_back(WorkflowSessionLaunchFailureV1::rejected(code).unwrap());
    }

    /// The next launch fails with `code` before Hmux starts anything, as a
    /// launch fails that a later attempt may still make.
    pub fn defer_next_launch(&self, code: &'static str) {
        self.refusals
            .lock()
            .unwrap()
            .push_back(WorkflowSessionLaunchFailureV1::new(code).unwrap());
    }

    pub fn session(&self, session: &WorkflowSessionGenerationV1) -> hmux_client::SessionDescriptor {
        hmux_client::LocalSessionCatalog::new(&self.discovery)
            .find(&hmux_client::SessionSelector::new(
                &session.session_id,
                Some(session.workspace_id.clone()),
            ))
            .unwrap()
    }

    pub async fn assert_exited(session: &hmux_client::SessionDescriptor) {
        // The stop reply precedes Host exit. Observe disappearance within the
        // existing shutdown window, without signals or guardian intervention.
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let exited = [&session.host_process, &session.provider_process]
                    .iter()
                    .all(|process| {
                        hmux_client::probe_local_process_generation(process).unwrap()
                            == hmux_client::LocalProcessGenerationStatus::Absent
                    });
                if exited {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("Product hibernation did not release the exact Host/provider generations");
    }

    pub fn stop(&self, session: &WorkflowSessionGenerationV1) {
        let request = ManagedStopRequest::new(
            format!("qa-stop-{}", session.session_id),
            &session.session_id,
            &session.workspace_id,
        )
        .unwrap()
        .with_expected_fence(
            &session.runner_principal,
            &session.runner_instance,
            session.channel_epoch.parse().unwrap(),
            &session.host_instance_id,
            &session.terminal_epoch,
        )
        .unwrap();
        let receipt = hmux_client::ManagedSessionStopper::new(&self.runtime, &self.root)
            .with_discovery_root(&self.discovery)
            .stop(request)
            .unwrap();
        assert!(matches!(
            receipt.outcome(),
            ManagedStopOutcome::Stopped | ManagedStopOutcome::AlreadyExited
        ));
    }
}

/// The exact Host generation `session` names, as a provider's hook reads it
/// from its environment.
pub(super) fn fence(session: &WorkflowSessionGenerationV1) -> hmux_client::SessionFence {
    hmux_client::SessionFence {
        workspace_id: session.workspace_id.clone(),
        session_id: session.session_id.clone(),
        runner_principal: session.runner_principal.clone(),
        runner_instance: session.runner_instance.clone(),
        channel_epoch: session.channel_epoch.parse().unwrap(),
        host_instance_id: session.host_instance_id.clone(),
        terminal_epoch: session.terminal_epoch.clone(),
    }
}

struct ObservedLauncher {
    inner: workflow_launch::HmuxWorkflowSessionLauncher,
    requests: Arc<StdMutex<Vec<WorkflowSessionLaunchRequestV1>>>,
    refusals: Arc<StdMutex<VecDeque<WorkflowSessionLaunchFailureV1>>>,
    claude_hook: hmux_client::ManagedClaudeHookReporter,
    claude_reports_its_start: Arc<AtomicBool>,
    root: PathBuf,
}

impl workflow_launch::CredentialAwareWorkflowSessionLauncher for ObservedLauncher {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        environment: ProviderStateEnvironment,
        predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        self.requests.lock().unwrap().push(request.clone());
        let resumed = request.provider_conversation_ref.clone();
        if let Some(failure) = self.refusals.lock().unwrap().pop_front() {
            return Box::pin(async move { Err(failure) });
        }
        let launch = self
            .inner
            .launch_with_provider_state(request, environment, predecessor);
        if !self.claude_reports_its_start.load(Ordering::Acquire) {
            return launch;
        }
        let claude_hook = self.claude_hook.clone();
        let root = self.root.clone();
        Box::pin(async move {
            let launched = launch.await?;
            let start = if let Some(conversation) = resumed {
                // Claude resumes only a conversation it wrote down, and the
                // Host takes its name from that transcript.
                let transcript = root.join(format!("resumed-{conversation}.jsonl"));
                fs::write(&transcript, "").unwrap();
                json!({
                    "hook_event_name": "SessionStart", "source": "resume",
                    "session_id": conversation, "transcript_path": transcript,
                })
            } else {
                json!({
                    "hook_event_name": "SessionStart", "source": "startup",
                    "session_id": format!("conversation-{}", launched.session.session_id),
                })
            };
            let receipt = claude_hook
                .report(fence(&launched.session), start, 1, None)
                .unwrap();
            assert_eq!(
                receipt.outcome,
                hmux_client::AgentStateReportOutcome::Applied
            );
            Ok(launched)
        })
    }
}
