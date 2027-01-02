//! Refresh must never stay blocked by a source stop that changed nothing.
//! A provider may continue past its create-time conversation, and a stop
//! refused before termination is validated again by the next request.

use super::*;
use hmux_client::recovery_journal::{
    RecoveryReservationState, managed_replacement::PreparedReplacement, reserve_prepared,
};
use hmux_client::{
    AgentStateReport, AgentStateReportCausality, AgentStateReportOutcome,
    ManagedAgentStateReporter, ManagedAttachRequest, ProviderConversationIdentity, ReportWait,
    SessionDescriptor,
};
use hmux_runtime_contract::{ManagedStopConversationFence, ManagedStopRequest};

const CREATED: &str = "created-conversation";
const CONTINUED: &str = "continued-conversation";

struct RefreshFixture {
    name: &'static str,
    programs: HeldPrograms,
    state: tempfile::TempDir,
    discovery_root: std::path::PathBuf,
    cwd: std::path::PathBuf,
    request: ManagedCreateRequest,
}

impl RefreshFixture {
    fn new(name: &'static str) -> Self {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let programs = HeldPrograms::new(state.path());
        let request = ManagedCreateRequest::new(
            format!("{name}-create"),
            format!("{name}-session"),
            format!("{name}-workspace"),
            "fixture",
            PermissionMode::Default,
            &cwd,
            fixture_provider_command(),
            24,
            80,
        )
        .unwrap()
        .with_provider_state_environment(
            ProviderStateEnvironment::new(BTreeMap::from([(
                FIXTURE_STATE_DIR_ENV.into(),
                state.path().to_string_lossy().into_owned(),
            )]))
            .unwrap(),
        )
        .unwrap()
        .with_conversation_identity(
            ProviderConversationIdentitySeed::new("fixture", CREATED).unwrap(),
        )
        .unwrap()
        .with_required_managed_stop_request_version(
            hmux_client::MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
        )
        .unwrap();
        Self {
            name,
            programs,
            state,
            discovery_root,
            cwd,
            request,
        }
    }

    fn creator(&self) -> ManagedSessionCreator {
        ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
            .with_discovery_root(&self.discovery_root)
    }

    fn source(&self) -> SessionDescriptor {
        let source = self.creator().create(self.request.clone()).unwrap();
        source.session().descriptor().clone()
    }

    /// Start the source, whose provider then continues into a new
    /// conversation, as Claude does when a resume or a clear starts a new id.
    fn continued_source(&self) -> SessionDescriptor {
        let source = self.source();
        self.continue_conversation(&source);
        source
    }

    fn continue_conversation(&self, source: &SessionDescriptor) {
        let fence = source.fence().unwrap();
        let continued = ProviderConversationIdentity {
            provider_id: "fixture".into(),
            conversation_id: CONTINUED.into(),
            previous_conversation_id: Some(CREATED.into()),
            expected_fence: Some(fence.clone()),
        };
        let outcome = ManagedAgentStateReporter::new(
            env!("CARGO_BIN_EXE_hmux-runtime"),
            &self.cwd,
            ReportWait::Patient,
        )
        .with_discovery_root(&self.discovery_root)
        .report_agent_state_for_fence(
            ManagedAttachRequest::new(&source.session_id, &source.workspace_id).unwrap(),
            AgentStateReport {
                identity_only: false,
                causality: Some(AgentStateReportCausality {
                    sequence: 1,
                    work_id: None,
                }),
                ..AgentStateReport::identity_only(continued)
            },
            fence,
        )
        .unwrap();
        assert_eq!(outcome, AgentStateReportOutcome::Applied);
    }

    /// What a Refresh sends: the same source, resuming the conversation the
    /// agent runs now.
    fn refresh(&self) -> ManagedCreateRequest {
        self.request
            .clone()
            .with_conversation_identity(
                ProviderConversationIdentitySeed::new("fixture", CONTINUED).unwrap(),
            )
            .unwrap()
    }

    /// One exact stop of a generation, fenced on a conversation, as an
    /// account switch sends it.
    fn stop(
        &self,
        session: &SessionDescriptor,
        stop_id: &str,
        conversation: &str,
    ) -> Result<(), hmux_client::ClientError> {
        let request = conversation_stop(session, stop_id, conversation);
        ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &self.cwd)
            .with_discovery_root(&self.discovery_root)
            .stop(request)
            .map(|_| ())
    }

    /// An account switch starts the conversation again as an independent
    /// generation once the current one stopped.
    fn switched(&self) -> ManagedCreateRequest {
        let mut request = serde_json::to_value(self.refresh()).unwrap();
        request["idempotencyKey"] = serde_json::json!(format!("{}-switched-create", self.name));
        request["sessionId"] = serde_json::json!(format!("{}-switched-session", self.name));
        serde_json::from_value(request).unwrap()
    }

    fn lifecycle(&self, session: &SessionDescriptor) -> SessionLifecycle {
        LocalSessionCatalog::new(&self.discovery_root)
            .find(&SessionSelector::new(
                &session.session_id,
                Some(session.workspace_id.clone()),
            ))
            .unwrap()
            .lifecycle
    }

    fn wait_for_exited(&self, session: &SessionDescriptor) {
        wait_for_exited(
            &self.discovery_root,
            &session.workspace_id,
            &session.session_id,
        );
    }

    fn release(self, live: &SessionDescriptor) {
        self.programs.let_go();
        self.wait_for_exited(live);
    }
}

fn conversation_stop(
    session: &SessionDescriptor,
    stop_id: &str,
    conversation: &str,
) -> ManagedStopRequest {
    let fence = session.fence().unwrap();
    ManagedStopRequest::new(stop_id, &session.session_id, &session.workspace_id)
        .unwrap()
        .with_expected_fence(
            fence.runner_principal,
            fence.runner_instance,
            fence.channel_epoch,
            fence.host_instance_id,
            fence.terminal_epoch,
        )
        .unwrap()
        .with_expected_conversation(
            ManagedStopConversationFence::new("fixture", Some(conversation.into())).unwrap(),
        )
        .unwrap()
}

fn advanced(resolution: ManagedCreateAdvanceResolution) -> SessionDescriptor {
    match resolution {
        ManagedCreateAdvanceResolution::Advanced(target) => target.session().descriptor().clone(),
        other => panic!("Refresh did not return its new generation: {other:?}"),
    }
}

#[test]
fn refresh_retires_a_source_that_continued_past_its_created_conversation() {
    let fixture = RefreshFixture::new("refresh-continued");
    let source = fixture.continued_source();

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.refresh())
            .expect("Refresh must retire the exact source whatever conversation it continued"),
    );

    fixture.wait_for_exited(&source);
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

#[test]
fn a_stop_refused_before_termination_is_validated_again_by_the_same_request() {
    let fixture = RefreshFixture::new("stop-refused-live");
    let source = fixture.source();

    // A stop fenced on a conversation the source does not run yet changes
    // nothing. The same stop, once the source runs that conversation, does.
    assert!(
        fixture
            .stop(&source, "account-switch-stop", CONTINUED)
            .is_err(),
        "a conversation fence the source does not match must refuse"
    );
    assert_eq!(fixture.lifecycle(&source), SessionLifecycle::Ready);
    fixture.continue_conversation(&source);
    if let Err(error) = fixture.stop(&source, "account-switch-stop", CONTINUED) {
        panic!("the same stop must be validated again, not replay its refusal: {error}");
    }
    fixture.wait_for_exited(&source);
    fixture.release(&source);
}

/// The state the founder's agent reached: a Refresh started its target,
/// froze a source stop fenced on the create-time conversation, and the Host
/// refused that stop before termination because the provider had continued
/// into another conversation. The replacement stayed pending and replayed its
/// refusal on every Refresh. With `launched_target`, the target that Refresh
/// had already started runs too; it started before the source's continuation
/// was recorded, as on runtimes whose writer claim did not follow it.
struct FrozenReplacement {
    source: SessionDescriptor,
    target: Option<SessionDescriptor>,
    refresh: ManagedCreateRequest,
}

fn frozen_refused_replacement(
    fixture: &RefreshFixture,
    launched_target: bool,
) -> FrozenReplacement {
    let source = fixture.source();
    let refresh = fixture.refresh();
    let target = launched_target.then(|| {
        let target = hmux_client::managed_replacement_root_request(&refresh).unwrap();
        let target = fixture.creator().create(target).unwrap();
        target.session().descriptor().clone()
    });
    fixture.continue_conversation(&source);
    let frozen = conversation_stop(&source, "frozen-replacement-stop", CREATED);
    assert!(
        fixture
            .stop(&source, "frozen-replacement-stop", CREATED)
            .is_err(),
        "the create-time conversation fence must refuse the continued source"
    );
    let payload = serde_json::to_string(&PreparedReplacement {
        request: refresh.clone(),
        stop: frozen,
    })
    .unwrap();
    let RecoveryReservationState::Pending(pending) = reserve_prepared(
        &fixture.discovery_root,
        hmux_client::recovery_journal::managed_replacement::identity(&refresh),
        Some(payload),
    )
    .unwrap() else {
        panic!("the frozen replacement must stay pending")
    };
    drop(pending);
    FrozenReplacement {
        source,
        target,
        refresh,
    }
}

/// One Refresh through the broker with test-only environment; `None` when the
/// broker was cut before it answered.
fn refresh_broker(
    fixture: &RefreshFixture,
    refresh: &ManagedCreateRequest,
    environment: &[(&str, &std::ffi::OsStr)],
) -> Option<ManagedCreateAdvanceBrokerResponse> {
    let (_, response) = run_advance_broker(
        &fixture.discovery_root,
        &fixture.cwd,
        &ManagedCreateAdvanceRequest::replace_current(refresh.clone()).unwrap(),
        environment,
    );
    response
}

/// The replayed Refresh adopts the target the first one started, never a
/// second one.
fn assert_adopted(expected: Option<&SessionDescriptor>, adopted: &SessionDescriptor) {
    if let Some(expected) = expected {
        assert_eq!(adopted.session_id, expected.session_id);
        assert_eq!(adopted.host_instance_id, expected.host_instance_id);
    }
}

/// Refresh re-plans the exact-generation stop from the create ledger instead of
/// replaying the frozen refusal, while the source still runs.
#[test]
fn refresh_after_a_refused_source_stop_retires_the_still_running_source() {
    let fixture = RefreshFixture::new("refresh-refused-live");
    let frozen = frozen_refused_replacement(&fixture, true);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(frozen.refresh)
            .expect("Refresh must stop the current source, not replay the first refusal"),
    );
    fixture.wait_for_exited(&frozen.source);
    assert_adopted(frozen.target.as_ref(), &target);
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// The re-planned stop terminated the source and checkpointed its ledger
/// retirement, then the broker died before finalizing it. Ledger retirement is
/// exact to that stop, so the next Refresh finishes it instead of the frozen
/// one.
#[test]
fn refresh_after_a_re_planned_stop_cut_between_its_ledger_writes_finishes_that_stop() {
    let fixture = RefreshFixture::new("refresh-replanned-cut");
    let frozen = frozen_refused_replacement(&fixture, true);
    let cut = refresh_broker(
        &fixture,
        &frozen.refresh,
        &[(
            "HMUX_TEST_MANAGED_STOP_FAULT",
            "after_create_ledger_retirement_checkpoint".as_ref(),
        )],
    );
    assert!(cut.is_none(), "the re-planned stop was not cut: {cut:?}");
    fixture.wait_for_exited(&frozen.source);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(frozen.refresh)
            .expect("Refresh must finish the stop that owns the source's retirement"),
    );
    assert_adopted(frozen.target.as_ref(), &target);
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// The target launch fails after Refresh stopped the source. The next Refresh
/// resumes from the durable stop receipt without asking for a second stop and
/// starts the target; a later one replays it.
#[test]
fn refresh_after_a_failed_target_launch_resumes_without_a_second_stop() {
    let fixture = RefreshFixture::new("refresh-launch-failed");
    let frozen = frozen_refused_replacement(&fixture, false);
    let spawn_fault = fixture.state.path().join("target-spawn-fault");
    fs::write(&spawn_fault, b"fail").unwrap();
    let failed = refresh_broker(
        &fixture,
        &frozen.refresh,
        &[(
            "HMUX_RUNTIME_TEST_HOST_SPAWN_BEFORE_START_FAULT_MARKER",
            spawn_fault.as_os_str(),
        )],
    );
    assert!(
        matches!(&failed, Some(response) if !matches!(response, ManagedCreateAdvanceBrokerResponse::Advanced(_))),
        "the failed target launch must not report a new generation: {failed:?}"
    );
    assert_eq!(fs::read(&spawn_fault).unwrap(), b"observed");
    fixture.wait_for_exited(&frozen.source);

    let replayed = refresh_broker(
        &fixture,
        &frozen.refresh,
        &[(
            "HMUX_BROKER_TIMING_REQUEST",
            frozen.refresh.idempotency_key().as_ref(),
        )],
    );
    let Some(ManagedCreateAdvanceBrokerResponse::Advanced(target)) = replayed else {
        panic!("the next Refresh must start the target of the stopped source: {replayed:?}");
    };
    let timing = fs::read_to_string(
        fixture
            .discovery_root
            .join(".diagnostics/runtime-v1/broker-timing.jsonl"),
    )
    .unwrap();
    let timing: serde_json::Value = serde_json::from_str(timing.trim()).unwrap();
    assert!(
        timing["phases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|phase| phase["phase"] != "source_stop"),
        "a replay with a durable stop receipt asked for a second stop: {timing}"
    );
    let again = advanced(
        fixture
            .creator()
            .replace_current_and_advance(frozen.refresh)
            .expect("a completed Refresh replays its target"),
    );
    assert_eq!(again.session_id, target.session_id());
    assert_eq!(
        again.host_instance_id,
        target.generation_fence().unwrap().host_instance_id()
    );
    fixture.release(&again);
}

/// An account switch stopped the source after the refusal. Refresh counts that
/// exited source as stopped, and the agent still takes an account switch.
#[test]
fn refresh_after_a_refused_source_stop_counts_an_exited_source_as_stopped() {
    let fixture = RefreshFixture::new("refresh-refused");
    let frozen = frozen_refused_replacement(&fixture, true);
    fixture
        .stop(&frozen.source, "account-switch-source-stop", CONTINUED)
        .expect("the account switch must stop the exact source");
    fixture.wait_for_exited(&frozen.source);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(frozen.refresh)
            .expect("Refresh must validate the current source, not replay the first refusal"),
    );
    assert_adopted(frozen.target.as_ref(), &target);
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);

    // The agent is not wedged: an account switch stops the new generation
    // and starts another one on the same conversation.
    fixture
        .stop(&target, "account-switch-target-stop", CONTINUED)
        .expect("the account switch must stop the Refresh generation");
    wait_for_conversation_writer_release(
        &fixture.discovery_root,
        &target.workspace_id,
        &target.session_id,
    );
    let switched = fixture
        .creator()
        .create(fixture.switched())
        .expect("an account switch must start the conversation once its writer stopped");
    let switched = switched.session().descriptor().clone();
    assert_eq!(fixture.lifecycle(&switched), SessionLifecycle::Ready);
    fixture.release(&switched);
}

/// Refresh retires its running source before its target starts, so the
/// conversation never has two writers, and a refused stop leaves no target.
#[test]
fn refresh_starts_its_target_only_after_the_source_exited() {
    let fixture = RefreshFixture::new("refresh-order");
    let source = fixture.continued_source();

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.refresh())
            .expect("Refresh must replace the running source"),
    );

    let exited = LocalSessionCatalog::new(&fixture.discovery_root)
        .find(&SessionSelector::new(
            &source.session_id,
            Some(source.workspace_id.clone()),
        ))
        .unwrap();
    assert_eq!(exited.lifecycle, SessionLifecycle::Exited);
    let millis = |value: &str| value.parse::<u64>().unwrap();
    assert!(
        millis(&target.created_unix_ms) >= millis(&exited.lifecycle_changed_unix_ms),
        "the target started at {} while the source ran until {}",
        target.created_unix_ms,
        exited.lifecycle_changed_unix_ms
    );
    fixture.release(&target);
}

/// A fresh Refresh stops the source, then its target launch fails. Nothing is
/// left half done: the next Refresh resumes from the durable stop receipt and
/// starts the target, and a later one replays that same target.
#[test]
fn refresh_after_a_failed_target_launch_resumes_from_the_stopped_source() {
    let fixture = RefreshFixture::new("refresh-launch-failed-fresh");
    let source = fixture.continued_source();
    let refresh = fixture.refresh();
    let spawn_fault = fixture.state.path().join("target-spawn-fault");
    fs::write(&spawn_fault, b"fail").unwrap();
    let failed = refresh_broker(
        &fixture,
        &refresh,
        &[(
            "HMUX_RUNTIME_TEST_HOST_SPAWN_BEFORE_START_FAULT_MARKER",
            spawn_fault.as_os_str(),
        )],
    );
    assert!(
        matches!(&failed, Some(response) if !matches!(response, ManagedCreateAdvanceBrokerResponse::Advanced(_))),
        "the failed target launch must not report a new generation: {failed:?}"
    );
    assert_eq!(fs::read(&spawn_fault).unwrap(), b"observed");
    fixture.wait_for_exited(&source);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh.clone())
            .expect("the next Refresh must start the target of the stopped source"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    let replayed = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh)
            .expect("a completed Refresh replays its target"),
    );
    assert_eq!(replayed.session_id, target.session_id);
    assert_eq!(replayed.host_instance_id, target.host_instance_id);
    fixture.release(&target);
}

/// A provider that continued into a new conversation is its writer: another
/// create that resumes it, such as an account switch from another path, is
/// refused while the provider runs and starts once it stopped.
#[test]
fn a_continued_conversation_has_one_writer() {
    let fixture = RefreshFixture::new("continued-writer");
    let source = fixture.continued_source();

    let error = fixture
        .creator()
        .create(fixture.switched())
        .expect_err("a second writer of the continued conversation must be refused");
    assert_eq!(
        error.code(),
        hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE
    );
    assert_eq!(fixture.lifecycle(&source), SessionLifecycle::Ready);

    fixture
        .stop(&source, "continued-writer-stop", CONTINUED)
        .expect("the continued source stops");
    wait_for_conversation_writer_release(
        &fixture.discovery_root,
        &source.workspace_id,
        &source.session_id,
    );
    let switched = fixture
        .creator()
        .create(fixture.switched())
        .expect("the conversation starts once its writer stopped");
    let switched = switched.session().descriptor().clone();
    assert_eq!(fixture.lifecycle(&switched), SessionLifecycle::Ready);
    fixture.release(&switched);
}

/// An exact Resume of another conversation stopped the source, then its
/// target launch failed. The next Refresh asks for the source's own
/// conversation: it re-plans the pending replacement and never launches the
/// frozen one, whose unstarted target releases its conversation.
#[test]
fn a_pending_replacement_whose_target_never_started_follows_the_next_request() {
    let fixture = RefreshFixture::new("replan-after-failed-launch");
    let source = fixture.source();
    let resume_other = fixture.refresh();
    let spawn_fault = fixture.state.path().join("target-spawn-fault");
    fs::write(&spawn_fault, b"fail").unwrap();
    let failed = refresh_broker(
        &fixture,
        &resume_other,
        &[(
            "HMUX_RUNTIME_TEST_HOST_SPAWN_BEFORE_START_FAULT_MARKER",
            spawn_fault.as_os_str(),
        )],
    );
    assert!(
        matches!(&failed, Some(response) if !matches!(response, ManagedCreateAdvanceBrokerResponse::Advanced(_))),
        "the failed target launch must not report a new generation: {failed:?}"
    );
    fixture.wait_for_exited(&source);

    let refresh = fixture.request.clone();
    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh.clone())
            .expect("Refresh must start the conversation it asks for"),
    );
    let expected = hmux_client::managed_replacement_root_request(&refresh).unwrap();
    assert_eq!(
        target.session_id,
        expected.session_id(),
        "Refresh launched the frozen request of another conversation"
    );
    let frozen = hmux_client::managed_replacement_root_request(&resume_other).unwrap();
    assert!(matches!(
        reconcile_identity(
            &fixture.discovery_root,
            &ManagedCreateReconcileRequest::new(
                frozen.idempotency_key(),
                frozen.session_id(),
                frozen.workspace_id(),
            )
            .unwrap(),
        )
        .unwrap(),
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion
    ));
    fixture.release(&target);
}

/// Refresh pressed while the source is still starting: Hmux cannot name its
/// generation yet, so it retries instead of starting a target beside it.
#[test]
fn refresh_of_a_source_still_starting_launches_nothing() {
    let mut fixture = CheckpointedRetryFixture::new("refresh-starting-source");
    let refreshed = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&fixture.discovery_root)
        .replace_current_and_advance(fixture.request.clone());
    let started = match &refreshed {
        Ok(ManagedCreateAdvanceResolution::Advanced(target)) => Some((
            target.session().descriptor().host_process.clone(),
            target.session().descriptor().provider_process.clone(),
        )),
        _ => None,
    };
    let spawn_count = fs::read_to_string(&fixture.provider_pids)
        .unwrap()
        .lines()
        .count();
    terminate_exact_provider_session(
        fixture.generation.provider_process(),
        "checkpointed provider",
    );
    if let Some((host, provider)) = &started {
        terminate_exact_provider_session(provider, "unexpected target provider");
        terminate_exact_process(host, "unexpected target Host");
    }
    fixture.stop_broker();

    assert!(
        started.is_none(),
        "Refresh started a target beside a source it could not stop: {refreshed:?}"
    );
    assert_eq!(spawn_count, 1, "only the starting source's provider ran");
}

/// A Refresh reserved its replacement but was cut before stopping the source.
/// Meanwhile another generation started writing the target conversation. The
/// replay refuses before stopping anything, as a fresh Refresh would.
#[test]
fn a_replayed_refresh_refuses_before_stopping_when_another_writer_took_the_target() {
    let fixture = RefreshFixture::new("replay-writer-preflight");
    let source = fixture.source();
    let resume_other = fixture.refresh();
    let cut = refresh_broker(
        &fixture,
        &resume_other,
        &[("HMUX_TEST_MANAGED_STOP_FAULT", "after_reserve".as_ref())],
    );
    assert!(cut.is_none(), "the source stop was not cut: {cut:?}");
    assert_eq!(fixture.lifecycle(&source), SessionLifecycle::Ready);
    let other = fixture
        .creator()
        .create(fixture.switched())
        .expect("another generation takes the target conversation");
    let other = other.session().descriptor().clone();

    let error = fixture
        .creator()
        .replace_current_and_advance(resume_other)
        .expect_err("the replay must not stop the source for a conversation another writes");
    assert_eq!(
        error.code(),
        hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE
    );
    assert_eq!(fixture.lifecycle(&source), SessionLifecycle::Ready);
    assert_eq!(fixture.lifecycle(&other), SessionLifecycle::Ready);
    fixture.programs.let_go();
    fixture.wait_for_exited(&other);
    fixture.wait_for_exited(&source);
}

/// The replacement root identity of a request.
fn replacement_root(request: &ManagedCreateRequest) -> ManagedCreateReconcileRequest {
    let root = hmux_client::managed_replacement_root_request(request).unwrap();
    ManagedCreateReconcileRequest::new(
        root.idempotency_key(),
        root.session_id(),
        root.workspace_id(),
    )
    .unwrap()
}

fn wait_for_ready(
    fixture: &RefreshFixture,
    identity: &ManagedCreateReconcileRequest,
) -> SessionDescriptor {
    let catalog = LocalSessionCatalog::new(&fixture.discovery_root);
    let selector = SessionSelector::new(
        identity.session_id(),
        Some(identity.workspace_id().to_string()),
    );
    let deadline = Instant::now() + STATE_WAIT;
    loop {
        if let Ok(descriptor) = catalog.find(&selector) {
            if descriptor.lifecycle == SessionLifecycle::Ready {
                return descriptor;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the released target did not become ready"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// An exact Resume of another conversation stopped the source, and its target
/// Host got Ready only after the launch had given up on it (a Host slower than
/// the launch wait). No one took that target: the replacement completes only
/// with it. The next Refresh asks for the source's own conversation, so it
/// retires that target and starts its own, never answering with the other.
#[test]
fn a_pending_replacement_whose_target_got_ready_late_follows_the_next_request() {
    let fixture = RefreshFixture::new("replan-after-late-target");
    let source = fixture.source();
    let resume_other = fixture.refresh();
    let cut = refresh_broker(
        &fixture,
        &resume_other,
        &[(
            "HMUX_TEST_MANAGED_CREATE_FAULT",
            "after_host_launch_packet_write".as_ref(),
        )],
    );
    assert!(cut.is_none(), "the target launch was not cut: {cut:?}");
    fixture.wait_for_exited(&source);
    let late = wait_for_ready(&fixture, &replacement_root(&resume_other));

    let refresh = fixture.request.clone();
    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh.clone())
            .expect("Refresh must start the conversation it asks for"),
    );
    assert_eq!(
        target.session_id,
        replacement_root(&refresh).session_id(),
        "Refresh answered with the target of another conversation"
    );
    fixture.wait_for_exited(&late);
    fixture.release(&target);
}

/// The frozen target's Host was released but died before it started its
/// provider. On Windows every post-spawn failure leaves this record: it is
/// never reset to pre-spawn. The next Refresh asks for the source's own
/// conversation: it abandons that dead target and starts its own.
#[test]
fn a_pending_replacement_whose_target_died_after_release_follows_the_next_request() {
    let fixture = RefreshFixture::new("replan-after-dead-target");
    let source = fixture.source();
    let resume_other = fixture.refresh();
    let cut = refresh_broker(
        &fixture,
        &resume_other,
        &[(
            "HMUX_TEST_MANAGED_CREATE_FAULT",
            "after_launch_released_before_packet_write".as_ref(),
        )],
    );
    assert!(cut.is_none(), "the target launch was not cut: {cut:?}");
    fixture.wait_for_exited(&source);
    let frozen = replacement_root(&resume_other);
    let host = match reconcile_identity(&fixture.discovery_root, &frozen).unwrap() {
        ManagedCreateReconcileLedgerState::LaunchReleased { host_process, .. } => host_process,
        _ => panic!("the cut target must stay released, as a Windows post-spawn failure leaves it"),
    };
    wait_for_exact_process_absence(&host, "released target Host");

    let refresh = fixture.request.clone();
    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh.clone())
            .expect("Refresh must start the conversation it asks for"),
    );
    assert_eq!(
        target.session_id,
        replacement_root(&refresh).session_id(),
        "Refresh launched the frozen request of another conversation"
    );
    assert!(matches!(
        reconcile_identity(&fixture.discovery_root, &frozen).unwrap(),
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion
    ));
    fixture.release(&target);
}

/// A Resume refused because another session writes its conversation changed
/// nothing, so it leaves no launch behind: once that writer stopped, the next
/// Resume of the conversation starts with its own policy, not the refused one.
#[test]
fn a_refused_resume_leaves_no_launch_for_the_next_one() {
    let fixture = RefreshFixture::new("refused-resume-policy");
    let source = fixture.source();
    let other = fixture
        .creator()
        .create(fixture.switched())
        .expect("another generation writes the conversation");
    let other = other.session().descriptor().clone();
    let mut bypass = serde_json::to_value(fixture.refresh()).unwrap();
    bypass["permissionMode"] = serde_json::json!("bypass_approvals");
    let bypass: ManagedCreateRequest = serde_json::from_value(bypass).unwrap();

    let error = fixture
        .creator()
        .replace_current_and_advance(bypass)
        .expect_err("a Resume of a conversation another session writes must be refused");
    assert_eq!(
        error.code(),
        hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE
    );
    assert_eq!(fixture.lifecycle(&source), SessionLifecycle::Ready);
    fixture
        .stop(&other, "other-writer-stop", CONTINUED)
        .expect("the other writer stops");
    wait_for_conversation_writer_release(
        &fixture.discovery_root,
        &other.workspace_id,
        &other.session_id,
    );

    let resumed = match fixture
        .creator()
        .replace_current_and_advance(fixture.refresh())
        .expect("the Resume starts once the other writer stopped")
    {
        ManagedCreateAdvanceResolution::Advanced(resumed) => resumed,
        other => panic!("the Resume did not start its target: {other:?}"),
    };
    let permission_mode = resumed.receipt().permission_mode();
    let resumed = resumed.session().descriptor().clone();
    fixture.wait_for_exited(&source);
    fixture.release(&resumed);
    assert_eq!(
        permission_mode,
        PermissionMode::Default,
        "the Resume launched the policy of the refused one"
    );
}

/// The source Host died while starting and its provider is gone too, so its
/// manifest stays Starting. Refresh retires that abandoned generation and
/// starts its target instead of asking for a retry that never succeeds.
#[test]
fn refresh_of_a_source_that_died_while_starting_starts_its_target() {
    let mut fixture = CheckpointedRetryFixture::new("refresh-dead-starting-source");
    terminate_exact_provider_session(
        fixture.generation.provider_process(),
        "checkpointed provider",
    );
    fixture.stop_broker();
    let refreshed = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&fixture.discovery_root)
        .replace_current_and_advance(fixture.request.clone());
    if let Ok(ManagedCreateAdvanceResolution::Advanced(target)) = &refreshed {
        let descriptor = target.session().descriptor();
        terminate_exact_provider_session(&descriptor.provider_process, "target provider");
        terminate_exact_process(&descriptor.host_process, "target Host");
    }
    assert!(
        matches!(refreshed, Ok(ManagedCreateAdvanceResolution::Advanced(_))),
        "Refresh must retire the abandoned source and start its target: {refreshed:?}"
    );
}

/// The same Refresh with a provider path that does not exist, so its target
/// fails definitely before it is Ready.
fn with_missing_provider(request: &ManagedCreateRequest, name: &str) -> ManagedCreateRequest {
    let mut request = serde_json::to_value(request).unwrap();
    request["command"] = serde_json::json!([format!("/nonexistent/{name}")]);
    serde_json::from_value(request).unwrap()
}

fn with_another_permission_mode(request: &ManagedCreateRequest) -> ManagedCreateRequest {
    let mut changed = serde_json::to_value(request).unwrap();
    changed["permissionMode"] = serde_json::json!("bypass_approvals");
    serde_json::from_value(changed).unwrap()
}

fn assert_failed(
    refreshed: &Result<ManagedCreateAdvanceResolution, hmux_client::ManagedCreateError>,
) {
    assert!(
        !matches!(
            refreshed,
            Ok(ManagedCreateAdvanceResolution::Current(_)
                | ManagedCreateAdvanceResolution::Advanced(_))
        ),
        "a provider path that does not exist must not start: {refreshed:?}"
    );
}

/// A Refresh whose launch failed definitely (a wrong provider path) stopped
/// the source and left its replacement pending. The app corrects the request:
/// the next Refresh starts the corrected launch, never the frozen failure.
#[test]
fn a_refresh_corrected_after_a_definite_launch_failure_starts() {
    let fixture = RefreshFixture::new("corrected-refresh");
    let source = fixture.source();
    assert_failed(
        &fixture
            .creator()
            .replace_current_and_advance(with_missing_provider(&fixture.request, "first")),
    );
    fixture.wait_for_exited(&source);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the corrected Refresh must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// A first correction that still fails definitely is corrected again: the
/// second correction starts too, past the launch the first one left behind.
#[test]
fn a_refresh_corrected_twice_after_definite_launch_failures_starts() {
    let fixture = RefreshFixture::new("twice-corrected-refresh");
    let source = fixture.source();
    for name in ["first", "second"] {
        assert_failed(
            &fixture
                .creator()
                .replace_current_and_advance(with_missing_provider(&fixture.request, name)),
        );
    }
    fixture.wait_for_exited(&source);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the second correction must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// A target that got Ready under the saved launch runs exactly once: a
/// Refresh that changed its policy before the first one completed adopts it
/// with that launch, never a second target.
#[test]
fn a_started_target_runs_once_when_the_next_refresh_changes_its_policy() {
    let fixture = RefreshFixture::new("started-target-once");
    let source = fixture.source();
    let cut = refresh_broker(
        &fixture,
        &fixture.request,
        &[(
            "HMUX_TEST_MANAGED_CREATE_ADVANCE_FAULT",
            "replacement_after_target_ready_before_completion".as_ref(),
        )],
    );
    assert!(cut.is_none(), "the replacement was not cut: {cut:?}");
    fixture.wait_for_exited(&source);
    let started = wait_for_ready(&fixture, &replacement_root(&fixture.request));

    let adopted = match fixture
        .creator()
        .replace_current_and_advance(with_another_permission_mode(&fixture.request))
        .expect("the Refresh must answer with the started target")
    {
        ManagedCreateAdvanceResolution::Advanced(adopted) => adopted,
        other => panic!("the Refresh did not answer with a generation: {other:?}"),
    };
    let permission_mode = adopted.receipt().permission_mode();
    let adopted = adopted.session().descriptor().clone();
    fixture.release(&adopted);
    assert_eq!(adopted.session_id, started.session_id);
    assert_eq!(adopted.host_instance_id, started.host_instance_id);
    assert_eq!(permission_mode, PermissionMode::Default);
}

/// The same Refresh with an exact-resume rehost recipe for `profile`, as the
/// desktop sends one that carries the account and permission mode.
fn with_rehost_profile(request: &ManagedCreateRequest, profile: &str) -> ManagedCreateRequest {
    request
        .clone()
        .with_managed_rehost_recipe(
            ManagedRehostRecipe::new(
                vec![
                    "fixture".into(),
                    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
                ],
                Some(profile.into()),
            )
            .unwrap(),
        )
        .unwrap()
}

/// The correction also changes the rehost recipe (another account or
/// permission mode): the corrected Refresh starts all the same.
#[test]
fn a_refresh_corrected_with_another_rehost_recipe_starts() {
    let fixture = RefreshFixture::new("corrected-recipe-refresh");
    let source = fixture.source();
    let broken = with_missing_provider(&with_rehost_profile(&fixture.request, "first"), "first");
    assert_failed(&fixture.creator().replace_current_and_advance(broken));
    fixture.wait_for_exited(&source);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(with_rehost_profile(&fixture.request, "second"))
            .expect("the corrected Refresh must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// A first correction was cut after it published its successor but before
/// that successor was recorded or started. The next correction starts.
#[test]
fn a_refresh_corrected_after_a_cut_correction_starts() {
    let fixture = RefreshFixture::new("cut-correction-refresh");
    let source = fixture.source();
    assert_failed(
        &fixture
            .creator()
            .replace_current_and_advance(with_missing_provider(&fixture.request, "first")),
    );
    fixture.wait_for_exited(&source);
    let cut = refresh_broker(
        &fixture,
        &with_missing_provider(&fixture.request, "second"),
        &[(
            "HMUX_TEST_MANAGED_CREATE_ADVANCE_FAULT",
            "after_successor_persist_before_target_create".as_ref(),
        )],
    );
    assert!(cut.is_none(), "the correction was not cut: {cut:?}");

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the next correction must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// The generation a successor chain ends at.
fn chain_tip(
    fixture: &RefreshFixture,
    root: &ManagedCreateReconcileRequest,
) -> ManagedCreateReconcileRequest {
    use managed_create_ledger::ManagedCreateSuccessorChainResolution as Chain;
    match managed_create_ledger::resolve_successor_chain(&fixture.discovery_root, root).unwrap() {
        Chain::NotFound => root.clone(),
        Chain::Completed { chain, .. }
        | Chain::Pending { chain }
        | Chain::UnbornSuccessor { chain, .. }
        | Chain::Retiring { chain, .. }
        | Chain::TerminalWithoutSuccessor { chain, .. } => chain.effective().clone(),
    }
}

/// Requests alternate between two conversations, and every launch is cut
/// after its Host packet, so each target gets Ready only after its launch gave
/// up. The third request advances the other conversation's retired root to a
/// successor. The fourth must retire that successor, the newest generation of
/// the frozen chain, not only its root: nothing keeps running unowned.
#[test]
fn a_replan_retires_the_newest_generation_of_the_frozen_chain() {
    let fixture = RefreshFixture::new("replan-chain-tip");
    let source = fixture.source();
    let resume_other = fixture.refresh();
    let refresh = fixture.request.clone();
    let cut: [(&str, &std::ffi::OsStr); 1] = [(
        "HMUX_TEST_MANAGED_CREATE_FAULT",
        "after_host_launch_packet_write".as_ref(),
    )];

    let first = refresh_broker(&fixture, &resume_other, &cut);
    assert!(first.is_none(), "the first launch was not cut: {first:?}");
    fixture.wait_for_exited(&source);
    let other_root = wait_for_ready(&fixture, &replacement_root(&resume_other));
    let second = refresh_broker(&fixture, &refresh, &cut);
    assert!(
        second.is_none(),
        "the second launch was not cut: {second:?}"
    );
    fixture.wait_for_exited(&other_root);
    let own_root = wait_for_ready(&fixture, &replacement_root(&refresh));
    let third = refresh_broker(&fixture, &resume_other, &cut);
    assert!(third.is_none(), "the third launch was not cut: {third:?}");
    fixture.wait_for_exited(&own_root);
    let successor = chain_tip(&fixture, &replacement_root(&resume_other));
    assert_ne!(
        successor,
        replacement_root(&resume_other),
        "the retired root must have advanced to a successor"
    );
    let successor = wait_for_ready(&fixture, &successor);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh)
            .expect("the fourth request must start its conversation"),
    );
    fixture.wait_for_exited(&successor);
    fixture.release(&target);
}

/// The target got Ready and exited, and the next Refresh was cut while it
/// retired that target, with the successor already recorded. Finishing that
/// retirement uncovers the successor, which was created under the old launch
/// and has to be abandoned too before the plan follows a changed request.
#[test]
fn a_changed_refresh_starts_after_a_cut_retirement_left_a_successor() {
    let fixture = RefreshFixture::new("cut-retirement-successor");
    let source = fixture.source();
    let ready = refresh_broker(
        &fixture,
        &fixture.request,
        &[(
            "HMUX_TEST_MANAGED_CREATE_ADVANCE_FAULT",
            "replacement_after_target_ready_before_completion".as_ref(),
        )],
    );
    assert!(ready.is_none(), "the replacement was not cut: {ready:?}");
    fixture.wait_for_exited(&source);
    let started = wait_for_ready(&fixture, &replacement_root(&fixture.request));
    fixture.programs.let_go();
    fixture.wait_for_exited(&started);
    fixture.programs.hold();
    let retiring = refresh_broker(
        &fixture,
        &fixture.request,
        &[(
            "HMUX_TEST_MANAGED_STOP_FAULT",
            "after_create_ledger_retirement_checkpoint".as_ref(),
        )],
    );
    assert!(
        retiring.is_none(),
        "the retirement was not cut: {retiring:?}"
    );

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(with_another_permission_mode(&fixture.request))
            .expect("the changed Refresh must start"),
    );
    assert_ne!(target.host_instance_id, started.host_instance_id);
    fixture.release(&target);
}

/// The same launch with a provider that starts and exits at once. Each run
/// adds a line to the returned file.
fn with_exiting_provider(
    fixture: &RefreshFixture,
    request: &ManagedCreateRequest,
) -> (ManagedCreateRequest, std::path::PathBuf) {
    let runs = fixture.state.path().join("exiting-provider-runs");
    let mut request = serde_json::to_value(request).unwrap();
    request["command"] = serde_json::json!([
        "/bin/sh",
        "-c",
        format!("echo run >> '{}'; exit 127", runs.display()),
    ]);
    (serde_json::from_value(request).unwrap(), runs)
}

/// Waits until nothing of a generation runs, however far its launch got.
fn wait_for_generation_to_end(fixture: &RefreshFixture, identity: &ManagedCreateReconcileRequest) {
    let catalog = LocalSessionCatalog::new(&fixture.discovery_root);
    let selector = SessionSelector::new(
        identity.session_id(),
        Some(identity.workspace_id().to_string()),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let ended = match reconcile_identity(&fixture.discovery_root, identity).unwrap() {
            ManagedCreateReconcileLedgerState::LaunchReleased { host_process, .. } => {
                probe_local_process_generation(&host_process).unwrap()
                    == LocalProcessGenerationStatus::Absent
            }
            ManagedCreateReconcileLedgerState::Completed(_) => catalog
                .find(&selector)
                .is_ok_and(|session| session.lifecycle == SessionLifecycle::Exited),
            _ => true,
        };
        if ended {
            return;
        }
        assert!(Instant::now() < deadline, "the generation did not end");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The launch is cut before it can see its Host Ready, so only the provider's
/// own exit is on record: what a launch that polls too late finds.
fn assert_next_refresh_replaces_an_exited_target(name: &'static str, corrected: bool) {
    let fixture = RefreshFixture::new(name);
    let source = fixture.source();
    let (exiting, runs) = with_exiting_provider(&fixture, &fixture.request);
    let cut = refresh_broker(
        &fixture,
        &exiting,
        &[(
            "HMUX_TEST_MANAGED_CREATE_FAULT",
            "after_host_launch_packet_write".as_ref(),
        )],
    );
    assert!(cut.is_none(), "the target launch was not cut: {cut:?}");
    fixture.wait_for_exited(&source);
    let exited = replacement_root(&exiting);
    wait_for_unfinished_launch_to_exit(&fixture.discovery_root, &exited);

    if !corrected {
        // The same request runs the provider once more, as a new generation.
        let again = fixture.creator().replace_current_and_advance(exiting);
        assert!(
            !matches!(&again, Err(error) if error.to_string().contains("explicit Resume")),
            "the exited target still blocks Refresh: {again:?}"
        );
        assert_eq!(fs::read_to_string(&runs).unwrap(), "run\nrun\n");
        // That Refresh can return while its provider still runs.
        wait_for_generation_to_end(&fixture, &chain_tip(&fixture, &exited));
    }
    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the corrected Refresh must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    assert_ne!(target.session_id, exited.session_id());
    fixture.release(&target);
}

#[test]
fn a_corrected_refresh_replaces_a_target_that_exited_before_it_was_seen_ready() {
    assert_next_refresh_replaces_an_exited_target("exited-target-corrected", true);
}

#[test]
fn the_same_refresh_replaces_a_target_that_exited_before_it_was_seen_ready() {
    assert_next_refresh_replaces_an_exited_target("exited-target-same", false);
}

/// The agent's own first launch ended the same way. Refresh starts it.
#[test]
fn a_refresh_replaces_a_source_that_exited_before_it_was_seen_ready() {
    assert_refresh_replaces_an_exited_source("exited-source", false);
}

/// The first Refresh was cut after it archived the source's exit and before
/// the create ledger settled it. The source must not keep its conversation.
#[test]
fn a_refresh_after_a_cut_one_replaces_a_source_that_exited_before_it_was_seen_ready() {
    assert_refresh_replaces_an_exited_source("exited-source-cut", true);
}

fn assert_refresh_replaces_an_exited_source(name: &'static str, cut_settling: bool) {
    let fixture = RefreshFixture::new(name);
    let (exiting, _) = with_exiting_provider(&fixture, &fixture.request);
    run_crashing_managed_create(
        &fixture.discovery_root,
        &fixture.cwd,
        &exiting,
        "after_host_launch_packet_write",
    );
    let source = ManagedCreateReconcileRequest::new(
        exiting.idempotency_key(),
        exiting.session_id(),
        exiting.workspace_id(),
    )
    .unwrap();
    wait_for_unfinished_launch_to_exit(&fixture.discovery_root, &source);
    if cut_settling {
        let cut = refresh_broker(
            &fixture,
            &fixture.request,
            &[(
                "HMUX_TEST_MANAGED_CREATE_FAULT",
                "after_checkpointed_starting_retirement_before_create_ledger_transition".as_ref(),
            )],
        );
        assert!(cut.is_none(), "the first Refresh was not cut: {cut:?}");
    }

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("Refresh must start an agent whose first launch exited"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// A retry of the create itself never runs the provider a second time.
#[test]
fn a_create_retry_never_reruns_a_provider_that_exited_before_it_was_seen_ready() {
    let fixture = RefreshFixture::new("exited-create-retry");
    let (exiting, runs) = with_exiting_provider(&fixture, &fixture.request);
    run_crashing_managed_create(
        &fixture.discovery_root,
        &fixture.cwd,
        &exiting,
        "after_host_launch_packet_write",
    );
    let identity = ManagedCreateReconcileRequest::new(
        exiting.idempotency_key(),
        exiting.session_id(),
        exiting.workspace_id(),
    )
    .unwrap();
    wait_for_unfinished_launch_to_exit(&fixture.discovery_root, &identity);

    for _ in 0..2 {
        let error = fixture
            .creator()
            .create(exiting.clone())
            .expect_err("the create already ran its provider");
        assert_eq!(error.code(), hmux_client::MANAGED_CREATE_RETIRED_EXACT_CODE);
    }
    assert_eq!(fs::read_to_string(&runs).unwrap(), "run\n");
}

/// A replaced agent exited, and the successor that the same request started
/// exited too, seen Ready or not. The next, corrected Refresh must pass the
/// exited successor instead of staying bound to its launch.
fn assert_corrected_refresh_passes_an_exited_successor(
    name: &'static str,
    seen_ready: bool,
    cut_settling: bool,
) {
    let fixture = RefreshFixture::new(name);
    fixture.source();
    let first = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the first Refresh must start"),
    );
    fixture.programs.let_go();
    fixture.wait_for_exited(&first);
    fixture.programs.hold();
    if seen_ready {
        let successor = advanced(
            fixture
                .creator()
                .replace_current_and_advance(fixture.request.clone())
                .expect("the second Refresh must start a successor"),
        );
        fixture.programs.let_go();
        fixture.wait_for_exited(&successor);
    } else {
        let cut = refresh_broker(
            &fixture,
            &fixture.request,
            &[(
                "HMUX_TEST_MANAGED_CREATE_FAULT",
                "after_host_launch_packet_write".as_ref(),
            )],
        );
        assert!(cut.is_none(), "the successor launch was not cut: {cut:?}");
        let successor = chain_tip(&fixture, &replacement_root(&fixture.request));
        assert_ne!(successor, replacement_root(&fixture.request));
        // It gets Ready, but no launch sees that.
        wait_for_ready(&fixture, &successor);
        fixture.programs.let_go();
        wait_for_unfinished_launch_to_exit(&fixture.discovery_root, &successor);
    }
    fixture.programs.hold();
    let corrected = with_another_permission_mode(&fixture.request);
    if cut_settling {
        let cut = refresh_broker(
            &fixture,
            &corrected,
            &[(
                "HMUX_TEST_MANAGED_STOP_FAULT",
                "after_create_ledger_retirement_checkpoint".as_ref(),
            )],
        );
        assert!(cut.is_none(), "the corrected Refresh was not cut: {cut:?}");
    }

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(corrected)
            .expect("the corrected Refresh must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

#[test]
fn a_corrected_refresh_passes_a_successor_that_got_ready_and_exited() {
    assert_corrected_refresh_passes_an_exited_successor("exited-successor-ready", true, false);
}

/// The first corrected Refresh was cut while it retired that successor.
#[test]
fn a_corrected_refresh_after_a_cut_one_passes_a_successor_that_got_ready_and_exited() {
    assert_corrected_refresh_passes_an_exited_successor("exited-successor-cut", true, true);
}

/// The successor's Host was killed, so no exit was ever published for it.
#[test]
fn a_corrected_refresh_passes_a_successor_whose_host_was_killed() {
    let fixture = RefreshFixture::new("killed-successor-host");
    fixture.source();
    let first = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the first Refresh must start"),
    );
    fixture.programs.let_go();
    fixture.wait_for_exited(&first);
    fixture.programs.hold();
    let successor = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the second Refresh must start a successor"),
    );
    let found = DiscoveryRoot::open(&fixture.discovery_root)
        .unwrap()
        .find_manifest_by_session(&successor.workspace_id, &successor.session_id)
        .unwrap();
    let DiscoveryManifest::Ready(ready) = found.manifest else {
        panic!("the successor must be Ready")
    };
    let process = |proof: ProcessProof| ProcessDescriptor {
        process_id: proof.process_id,
        start_marker: proof.start_marker,
    };
    terminate_exact_process(&process(ready.common.host_process), "successor Host");
    terminate_exact_provider_session(&process(ready.provider_process), "successor provider");

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(with_another_permission_mode(&fixture.request))
            .expect("the corrected Refresh must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    assert_ne!(target.session_id, successor.session_id);
    fixture.release(&target);
}

#[test]
fn a_corrected_refresh_passes_a_successor_that_exited_before_it_was_seen_ready() {
    assert_corrected_refresh_passes_an_exited_successor("exited-successor-unseen", false, false);
}

/// The same Refresh in a folder that does not exist, so its launch ends while
/// its generation is only prepared.
fn with_missing_folder(
    fixture: &RefreshFixture,
    request: &ManagedCreateRequest,
) -> ManagedCreateRequest {
    let mut request = serde_json::to_value(request).unwrap();
    request["providerCwd"] = serde_json::json!(fixture.state.path().join("missing-folder"));
    serde_json::from_value(request).unwrap()
}

/// The successor of an exited agent was only prepared: its folder was missing.
/// Nothing of it ran, so the corrected Refresh starts past it, also when
/// corrections before it fail the same way, one of them the first launch again.
#[test]
fn a_corrected_refresh_passes_a_successor_that_was_only_prepared() {
    let fixture = RefreshFixture::new("prepared-successor");
    fixture.source();
    let first = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the first Refresh must start"),
    );
    fixture.programs.let_go();
    fixture.wait_for_exited(&first);
    fixture.programs.hold();
    let missing = with_missing_folder(&fixture, &fixture.request);
    let mut prepared = Vec::new();
    for failing in [
        missing.clone(),
        with_another_permission_mode(&missing),
        missing,
    ] {
        assert_failed(&fixture.creator().replace_current_and_advance(failing));
        let tip = chain_tip(&fixture, &replacement_root(&fixture.request));
        assert!(matches!(
            reconcile_identity(&fixture.discovery_root, &tip).unwrap(),
            ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(_)
        ));
        prepared.push(tip);
    }
    prepared.dedup();
    assert_eq!(prepared.len(), 3, "each correction must be its own launch");

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the corrected Refresh must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    let replayed = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the same Refresh answers with the started agent"),
    );
    assert_eq!(replayed.host_instance_id, target.host_instance_id);
    fixture.release(&target);
}

/// The source is gone, so no replacement is recorded and every correction
/// follows the target's own chain.
#[test]
fn a_refresh_without_a_source_corrected_after_a_missing_folder_starts() {
    let fixture = RefreshFixture::new("prepared-without-source");
    let missing = with_missing_folder(&fixture, &fixture.request);
    for failing in [
        missing.clone(),
        with_another_permission_mode(&missing),
        missing,
    ] {
        assert_failed(&fixture.creator().replace_current_and_advance(failing));
    }
    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.request.clone())
            .expect("the second correction must start"),
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

#[path = "wake_recovery.rs"]
mod wake_recovery;
