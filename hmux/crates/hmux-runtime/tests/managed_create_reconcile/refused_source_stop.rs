//! Refresh must never stay blocked by a source stop that changed nothing.
//! A provider may continue past its create-time conversation, and a stop
//! refused before termination is validated again by the next request.

use super::*;
use hmux_client::recovery_journal::{
    RecoveryReservationState, managed_replacement::PreparedReplacement, reserve_prepared,
};
use hmux_client::{
    AgentStateReport, AgentStateReportCausality, AgentStateReportOutcome,
    ManagedAgentStateReporter, ManagedAttachRequest, ProviderConversationIdentity,
    SessionDescriptor,
};
use hmux_runtime_contract::{ManagedStopConversationFence, ManagedStopRequest};

const CREATED: &str = "created-conversation";
const CONTINUED: &str = "continued-conversation";

struct RefreshFixture {
    name: &'static str,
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
        fs::write(state.path().join("hold-open"), b"1").unwrap();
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
        let outcome = ManagedAgentStateReporter::new(env!("CARGO_BIN_EXE_hmux-runtime"), &self.cwd)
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
        fs::remove_file(self.state.path().join("hold-open")).unwrap();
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

/// The state the founder's agent reached: a Refresh froze a source stop fenced
/// on the create-time conversation, and the Host refused it before
/// termination because its provider had continued into another conversation.
/// That replacement stayed pending and replayed its refusal on every Refresh.
fn frozen_refused_replacement(
    fixture: &RefreshFixture,
) -> (SessionDescriptor, ManagedCreateRequest) {
    let source = fixture.continued_source();
    let refresh = fixture.refresh();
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
    (source, refresh)
}

/// Refresh re-plans the exact-generation stop from the create ledger instead of
/// replaying the frozen refusal, while the source still runs.
#[test]
fn refresh_after_a_refused_source_stop_retires_the_still_running_source() {
    let fixture = RefreshFixture::new("refresh-refused-live");
    let (source, refresh) = frozen_refused_replacement(&fixture);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh)
            .expect("Refresh must stop the current source, not replay the first refusal"),
    );
    fixture.wait_for_exited(&source);
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    fixture.release(&target);
}

/// An account switch stopped the source after the refusal. Refresh counts that
/// exited source as stopped, and the agent still takes an account switch.
#[test]
fn refresh_after_a_refused_source_stop_counts_an_exited_source_as_stopped() {
    let fixture = RefreshFixture::new("refresh-refused");
    let (source, refresh) = frozen_refused_replacement(&fixture);
    fixture
        .stop(&source, "account-switch-source-stop", CONTINUED)
        .expect("the account switch must stop the exact source");
    fixture.wait_for_exited(&source);

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(refresh)
            .expect("Refresh must validate the current source, not replay the first refusal"),
    );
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
