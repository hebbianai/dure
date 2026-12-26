//! A provider runs before its Host publishes the session as Ready, so its
//! first report can arrive while the session is still Starting (#3483, #3457).
use super::*;
use hmux_client::ManagedClaudeHookReporter;
use std::path::PathBuf;

/// Kills the Host this test stopped, whichever way the test ends.
struct StoppedHost(ProcessDescriptor);

impl StoppedHost {
    fn resume(&self) {
        drop(PausedExactManagedTestHost(self.0.clone()));
    }
}

impl Drop for StoppedHost {
    fn drop(&mut self) {
        terminate_owned_test_process_if_live(&self.0);
    }
}

/// A session whose provider runs while its Host is stopped before Ready.
struct StartingSession {
    discovery_root: PathBuf,
    cwd: PathBuf,
    request: ManagedCreateRequest,
    fence: SessionFence,
    create: std::process::Child,
    host: StoppedHost,
    _state: tempfile::TempDir,
}

fn start_session_that_is_not_ready(provider: &str) -> StartingSession {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let host_stopped = state.path().join("host-stopped");
    let epoch = state.path().join("terminal-epoch");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let request = ManagedCreateRequest::new(
        format!("start-report-create-{provider}"),
        format!("start-report-{provider}"),
        "workspace-start-report",
        provider,
        PermissionMode::Default,
        &cwd,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf %s \"$HMUX_TERMINAL_EPOCH\" > \"$1.tmp\"; mv \"$1.tmp\" \"$1\"; exec /bin/sleep 60"
                .into(),
            "--".into(),
            epoch.to_string_lossy().into_owned(),
        ],
        24,
        80,
    )
    .unwrap();
    // The Host stops itself once its provider runs, before it is Ready.
    let mut create = spawn_managed_create_at_guardian_cut(
        &discovery_root,
        &cwd,
        &request,
        &host_stopped,
        "provider_spawned",
    );
    wait_for_child_marker(&mut create, &host_stopped);
    wait_for_path(&epoch);
    let starting = read_starting_manifest(
        &discovery_root,
        request.workspace_id(),
        request.session_id(),
    );
    let host = StoppedHost(ProcessDescriptor {
        process_id: starting.common.host_process.process_id,
        start_marker: starting.common.host_process.start_marker.clone(),
    });
    let fence = SessionFence {
        workspace_id: request.workspace_id().into(),
        session_id: request.session_id().into(),
        runner_principal: starting.common.lifetime.runner_principal.clone(),
        runner_instance: starting.common.lifetime.runner_instance.clone(),
        channel_epoch: starting.common.lifetime.channel_epoch,
        host_instance_id: starting.common.host_instance_id.clone(),
        terminal_epoch: fs::read_to_string(&epoch).unwrap(),
    };
    StartingSession {
        discovery_root,
        cwd,
        request,
        fence,
        create,
        host,
        _state: state,
    }
}

impl StartingSession {
    /// The report waits for the Host, which takes it once it is Ready.
    fn reaches_the_host<E: std::fmt::Debug + Send + 'static>(
        mut self,
        report: impl FnOnce(SessionFence) -> Result<AgentStateReportOutcome, E> + Send + 'static,
    ) {
        let fence = self.fence.clone();
        let report = thread::spawn(move || report(fence));
        thread::sleep(Duration::from_millis(500));
        assert!(
            !report.is_finished(),
            "the report gave up on a starting session: {:?}",
            report.join()
        );
        self.host.resume();
        assert_eq!(
            report.join().unwrap().unwrap(),
            AgentStateReportOutcome::Applied
        );
        assert!(self.create.wait().unwrap().success());

        let observer = LocalSessionObserver::connect(
            &LocalSessionCatalog::new(&self.discovery_root),
            &SessionSelector::new(
                self.request.session_id(),
                Some(self.request.workspace_id().into()),
            ),
            ObserverAttachOptions::default(),
        )
        .unwrap();
        let runtime = observer
            .attachment()
            .initial_snapshot
            .agent_runtime_state
            .clone()
            .expect("the Host holds the provider's report");
        observer.detach().unwrap();
        assert_eq!(
            runtime.source,
            hmux_client::AgentRuntimeStateSource::ProviderEvent
        );
        stop_ready_managed_test_sessions(&self.discovery_root, &self.cwd);
    }
}

/// Claude reports its session start once, and the Host types a fresh brief
/// only after it: a report lost to the start would hold the brief for good.
#[test]
fn a_report_that_beats_the_hosts_ready_publication_reaches_the_host() {
    let session = start_session_that_is_not_ready("claude");
    let reporter = ManagedClaudeHookReporter::new(env!("CARGO_BIN_EXE_hmux-runtime"), &session.cwd)
        .with_discovery_root(&session.discovery_root);
    let session_start = serde_json::json!({
        "hook_event_name": "SessionStart",
        "source": "startup",
        "session_id": "conversation-start-report",
    });

    // Another generation's report has nothing to wait for here.
    let other = SessionFence {
        host_instance_id: "another-host".into(),
        ..session.fence.clone()
    };
    let refused = reporter
        .report(other, session_start.clone(), 1, None)
        .unwrap_err();
    assert_eq!(refused.code(), "hmux_claude_hook_report_refused");

    session.reaches_the_host(move |fence| {
        reporter
            .report(fence, session_start, 2, None)
            .map(|receipt| receipt.outcome)
    });
}

/// Codex's driver ends Codex when the Host does not take its first report,
/// that its app-server is ready, before any conversation (#3457).
#[test]
fn a_drivers_readiness_that_beats_the_hosts_ready_publication_reaches_the_host() {
    let session = start_session_that_is_not_ready("codex");
    let reporter = ManagedAgentStateReporter::new(
        env!("CARGO_BIN_EXE_hmux-runtime"),
        &session.cwd,
        ReportWait::Patient,
    )
    .with_discovery_root(&session.discovery_root);
    let request =
        ManagedAttachRequest::new(session.request.session_id(), session.request.workspace_id())
            .unwrap();
    let ready = AgentStateReport {
        identity_only: false,
        conversation_identity: None,
        ..AgentStateReport::identity_only(ProviderConversationIdentity {
            provider_id: "codex".into(),
            conversation_id: "unused".into(),
            previous_conversation_id: None,
            expected_fence: None,
        })
    };

    // Another generation's report has nothing to wait for here.
    let other = SessionFence {
        host_instance_id: "another-host".into(),
        ..session.fence.clone()
    };
    let refused = reporter
        .report_agent_state_for_fence(request.clone(), ready.clone(), other)
        .unwrap_err();
    assert_eq!(refused.code(), "hmux_managed_attach_refused");

    session.reaches_the_host(move |fence| {
        reporter.report_agent_state_for_fence(request, ready, fence)
    });
}

/// A Host that is Ready can still be too busy to answer: on a slow disk it
/// waits for its own writes. Nothing repeats a resumed Claude's session start,
/// and its Host takes no prompt before it (#3458).
#[cfg(feature = "terminal-state-stream")]
#[test]
fn a_session_start_outlasts_a_host_too_busy_to_answer() {
    let fixture = UnixAgentPromptFixture::with_launch(
        "busy-start-report",
        "exec /bin/sleep 60",
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "claude",
        |request| request,
    );
    let reporter = ManagedClaudeHookReporter::new(&fixture.runtime, &fixture.cwd)
        .with_discovery_root(&fixture.discovery_root);
    let fence = fixture.expected_fence.clone();
    let paused =
        pause_exact_managed_test_host(&fixture.created.session().descriptor().host_process);
    let report = thread::spawn(move || {
        reporter.report(
            fence,
            serde_json::json!({
                "hook_event_name": "SessionStart",
                "source": "resume",
                "session_id": "conversation-busy-start-report",
            }),
            1,
            None,
        )
    });
    // Longer than the client waits for any one answer.
    thread::sleep(Duration::from_secs(5));
    assert!(
        !report.is_finished(),
        "the report gave up on a busy Host: {:?}",
        report.join()
    );
    drop(paused);
    let receipt = report.join().unwrap().unwrap();
    assert_eq!(receipt.outcome, AgentStateReportOutcome::Applied);
    stop_ready_managed_test_sessions(&fixture.discovery_root, &fixture.cwd);
}
