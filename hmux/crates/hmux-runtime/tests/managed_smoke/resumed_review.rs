use super::*;
use hmux_client::AgentRuntimeAttention;
use hmux_host::local_protocol::ProgramStatusState;

/// "Approve plan", as agy reports it.
const REVIEW: &str =
    "\x1b]7501;state=blocked:kind=permission:app=antigravity:msg=QXBwcm92ZSBwbGFu\x07";

/// agy as it resumes a conversation, and its next review once the test says.
#[test]
#[ignore = "launched as the provider by the resumed review smoke"]
fn resumed_agy_fixture_provider() {
    let program = std::path::PathBuf::from(std::env::args_os().next().unwrap());
    if program.file_name().is_none_or(|name| name != "agy") {
        return;
    }
    println!("\x1b]7501;?\x07FIRST_REVIEW{REVIEW}");
    while !program.with_extension("again").exists() {
        thread::sleep(Duration::from_millis(20));
    }
    println!("SECOND_REVIEW{REVIEW}");
    loop {
        thread::park();
    }
}

/// agy says "Approve plan" as it loads a conversation whose last turn wrote
/// an artifact, and runs no hook. The launch's word on that turn passes the
/// channel runtime and the Host's socket, and frees that review alone.
#[test]
fn a_launch_frees_the_review_its_resumed_conversation_shows() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    // The Host sees an agent by its program's name.
    let agy = state.path().join("agy");
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &agy).unwrap();
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
    let created = ManagedSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "resumed-review-create",
                "resumed-review",
                "workspace-resumed-review",
                "antigravity",
                PermissionMode::Default,
                &cwd,
                vec![
                    agy.to_string_lossy().into_owned(),
                    "--ignored".into(),
                    "--exact".into(),
                    "resumed_review::resumed_agy_fixture_provider".into(),
                    "--nocapture".into(),
                ],
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();
    let attach =
        || ManagedAttachRequest::new("resumed-review", "workspace-resumed-review").unwrap();
    let name_resumed_turn = || {
        ManagedAgentStateReporter::new(runtime, &cwd, ReportWait::Patient)
            .with_discovery_root(&discovery_root)
            .report_agent_state(
                attach(),
                AgentStateReport {
                    approval_request: None,
                    question_request: None,
                    progress: None,
                    identity_only: false,
                    activity: hmux_client::AgentRuntimeActivity::Waiting,
                    attention: AgentRuntimeAttention::None,
                    turn_completed: false,
                    turn_completion_id: Some("turn-before".into()),
                    causality: None,
                    working_ttl_ms: None,
                    conversation_identity: None,
                    expected_observation: None,
                    background_work: false,
                    scheduled_only: false,
                    startup_gate: None,
                    turn_failure: None,
                    resolved_startup_gate: None,
                    compacting: None,
                    compaction_pending: false,
                },
            )
    };
    let program = || loop {
        let observer = LocalSessionObserver::connect(
            &LocalSessionCatalog::new(&discovery_root),
            &SessionSelector::new("resumed-review", Some("workspace-resumed-review".into())),
            ObserverAttachOptions::default(),
        )
        .unwrap();
        // None until an inspection has found the program.
        if let Some(state) = &observer.attachment().initial_snapshot.agent_runtime_state {
            assert_eq!(state.turn_completed_count, "0", "no turn ended here");
            break state.program_status.as_ref().unwrap().state;
        }
        thread::sleep(Duration::from_millis(50));
    };

    wait_for_screen_text(created.session(), &["FIRST_REVIEW"]);
    assert_eq!(program(), ProgramStatusState::Blocked);
    assert_eq!(
        name_resumed_turn().unwrap(),
        AgentStateReportOutcome::Applied
    );
    assert_eq!(program(), ProgramStatusState::Done);

    fs::write(agy.with_extension("again"), b"").unwrap();
    wait_for_screen_text(created.session(), &["SECOND_REVIEW"]);
    assert_eq!(program(), ProgramStatusState::Blocked);
    assert_eq!(name_resumed_turn().unwrap(), AgentStateReportOutcome::NoOp);
    assert_eq!(program(), ProgramStatusState::Blocked);

    let stopped = ManagedSessionStopper::new(runtime, &cwd)
        .with_discovery_root(&discovery_root)
        .stop(exact_managed_stop_request(
            "resumed-review-stop",
            created.session().descriptor(),
        ))
        .unwrap();
    assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
}
