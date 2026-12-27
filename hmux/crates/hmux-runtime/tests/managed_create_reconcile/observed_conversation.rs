//! A session created without a conversation claims the first one its Host
//! observes (#2958). Its own Resume and Refresh hand that claim over, any
//! other create of the conversation is refused with its name while it may
//! still run, and recording the claim never fails the Host's report.

use super::*;
use crate::fixture_executable::write_fixture_executable;
use hmux_client::{
    AgentStateReport, AgentStateReportOutcome, ManagedAgentStateReporter, ManagedAttachRequest,
    ProviderConversationIdentity, ReportWait, SessionDescriptor,
};

pub(super) const OBSERVED: &str = "observed-conversation";

pub(super) struct FreshFixture {
    name: &'static str,
    programs: HeldPrograms,
    state: tempfile::TempDir,
    pub(super) discovery_root: std::path::PathBuf,
    cwd: std::path::PathBuf,
    pub(super) request: ManagedCreateRequest,
}

impl FreshFixture {
    pub(super) fn new(name: &'static str) -> Self {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let programs = HeldPrograms::new(state.path());
        let request = Self::request_for(name, "", &state, &cwd);
        Self {
            name,
            programs,
            state,
            discovery_root,
            cwd,
            request,
        }
    }

    /// A create of session `name{suffix}` that names no conversation.
    fn request_for(
        name: &str,
        suffix: &str,
        state: &tempfile::TempDir,
        cwd: &std::path::Path,
    ) -> ManagedCreateRequest {
        ManagedCreateRequest::new(
            format!("{name}{suffix}-create"),
            format!("{name}{suffix}-session"),
            format!("{name}-workspace"),
            "fixture",
            PermissionMode::Default,
            cwd,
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
        .with_required_managed_stop_request_version(
            hmux_client::MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
        )
        .unwrap()
    }

    fn creator(&self) -> ManagedSessionCreator {
        ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
            .with_discovery_root(&self.discovery_root)
    }

    fn conversation(&self) -> ProviderConversationIdentitySeed {
        ProviderConversationIdentitySeed::new("fixture", OBSERVED).unwrap()
    }

    /// Start the fresh session; its provider then names its conversation.
    pub(super) fn observed_source(&self) -> SessionDescriptor {
        let source = self
            .creator()
            .create(self.request.clone())
            .unwrap()
            .session()
            .descriptor()
            .clone();
        assert_eq!(self.report_first(&source), AgentStateReportOutcome::Applied);
        assert_eq!(
            self.holder(),
            Some(source.session_id.clone()),
            "the session claimed the conversation its Host observed"
        );
        source
    }

    /// The first conversation identity the provider reports, as Claude's
    /// SessionStart hook or Codex's thread start does.
    fn report_first(&self, source: &SessionDescriptor) -> AgentStateReportOutcome {
        let fence = source.fence().unwrap();
        ManagedAgentStateReporter::new(
            env!("CARGO_BIN_EXE_hmux-runtime"),
            &self.cwd,
            ReportWait::Patient,
        )
        .with_discovery_root(&self.discovery_root)
        .report_agent_state_for_fence(
            ManagedAttachRequest::new(&source.session_id, &source.workspace_id).unwrap(),
            AgentStateReport::identity_only(ProviderConversationIdentity {
                provider_id: "fixture".into(),
                conversation_id: OBSERVED.into(),
                previous_conversation_id: None,
                expected_fence: Some(fence.clone()),
            }),
            fence,
        )
        .unwrap()
    }

    /// What the Resume button and Refresh send: the same session, resuming
    /// the conversation it observed.
    pub(super) fn resume(&self) -> ManagedCreateRequest {
        self.request
            .clone()
            .with_conversation_identity(self.conversation())
            .unwrap()
    }

    /// Another session's create of the same conversation.
    fn other_create(&self) -> ManagedCreateRequest {
        Self::request_for(self.name, "-other", &self.state, &self.cwd)
            .with_conversation_identity(self.conversation())
            .unwrap()
    }

    fn holder(&self) -> Option<String> {
        managed_create_ledger::conversation_writer_holder(
            &self.discovery_root,
            &self.conversation(),
            &[],
        )
        .unwrap()
        .map(|holder| holder.session_id().to_string())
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

    /// The session that a create of `request` ends up at, held like the first.
    pub(super) fn advance(&self, request: ManagedCreateRequest) -> SessionDescriptor {
        self.programs.hold();
        advanced(
            self.creator()
                .create_or_reconcile_and_advance(request)
                .unwrap(),
        )
    }

    pub(super) fn release(&self, live: &SessionDescriptor) {
        self.programs.let_go();
        wait_for_exited(&self.discovery_root, &live.workspace_id, &live.session_id);
    }
}

fn refused_writer<T>(result: Result<T, hmux_client::ClientError>) -> String {
    let Err(error) = result else {
        panic!("another create of the observed conversation must be refused");
    };
    assert_eq!(
        error.code(),
        hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE,
        "{error}"
    );
    error.to_string()
}

fn advanced(resolution: ManagedCreateAdvanceResolution) -> SessionDescriptor {
    match resolution {
        ManagedCreateAdvanceResolution::Advanced(target) => target.session().descriptor().clone(),
        other => panic!("Resume did not return its new generation: {other:?}"),
    }
}

#[test]
fn a_fresh_session_claims_the_conversation_its_host_observes_first() {
    let fixture = FreshFixture::new("observed-claim");
    let source = fixture.observed_source();

    assert_eq!(fixture.holder(), Some(source.session_id.clone()));
    let refused = refused_writer(fixture.creator().create(fixture.other_create()));
    assert!(refused.contains(&source.session_id), "{refused}");
    assert_eq!(fixture.lifecycle(&source), SessionLifecycle::Ready);

    fixture.release(&source);
    // Every later read proves the same exit again: the release writes nothing
    // that a shipped reader would refuse.
    for read in ["first", "second"] {
        assert_eq!(
            fixture.holder(),
            None,
            "{read} read: {} released the conversation when it exited",
            source.session_id
        );
    }
}

#[test]
fn resume_of_a_running_fresh_session_hands_over_the_conversation_it_observed() {
    let fixture = FreshFixture::new("observed-refresh");
    let source = fixture.observed_source();

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.resume())
            .expect("Resume of the session that observed the conversation hands its claim over"),
    );

    wait_for_exited(
        &fixture.discovery_root,
        &source.workspace_id,
        &source.session_id,
    );
    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    assert_eq!(fixture.holder(), Some(target.session_id.clone()));
    fixture.release(&target);
}

#[test]
fn resume_of_a_killed_fresh_session_hands_over_the_conversation_it_observed() {
    let fixture = FreshFixture::new("observed-killed");
    let source = fixture.observed_source();
    // A crash or reboot ends the Host and provider; the record is not retired.
    terminate_exact_provider_session(&source.provider_process, "observed provider");
    terminate_exact_process(&source.host_process, "observed Host");

    let target = advanced(
        fixture
            .creator()
            .replace_current_and_advance(fixture.resume())
            .expect("Resume of a killed session that observed the conversation is admitted"),
    );

    assert_eq!(fixture.lifecycle(&target), SessionLifecycle::Ready);
    assert_eq!(fixture.holder(), Some(target.session_id.clone()));
    fixture.release(&target);
}

#[test]
fn a_fresh_session_whose_provider_may_still_run_keeps_its_observed_conversation() {
    let fixture = FreshFixture::new("observed-unknown");
    fs::write(fixture.state.path().join("survive-host"), b"1").unwrap();
    let source = fixture.observed_source();
    // Only the Host ends; nothing proves its provider gone.
    terminate_exact_process(&source.host_process, "observed Host");

    let refused = refused_writer(fixture.creator().create(fixture.other_create()));

    assert!(
        refused.contains(&source.session_id),
        "the refusal names the session that may still write it: {refused}"
    );
    fixture.programs.let_go();
    wait_for_exact_process_absence(&source.provider_process, "observed provider");
}

#[test]
fn a_writer_claim_hmux_cannot_record_never_fails_the_hosts_report() {
    let fixture = FreshFixture::new("observed-unrecorded");
    // The Host's runtime log shows that it tried the claim.
    let log = fixture.state.path().join("host.log");
    let runtime = fixture.state.path().join("runtime");
    let quoted = |path: &std::path::Path| {
        let path = path.to_str().unwrap();
        assert!(!path.contains('\''), "{path}");
        format!("'{path}'")
    };
    write_fixture_executable(
        &runtime,
        format!(
            "#!/bin/sh\nexport HMUX_RUNTIME_LOG={}\nexec {} \"$@\"\n",
            quoted(&log),
            quoted(std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime"))),
        ),
    );
    let source = ManagedSessionCreator::new(&runtime)
        .with_discovery_root(&fixture.discovery_root)
        .create(fixture.request.clone())
        .unwrap()
        .session()
        .descriptor()
        .clone();
    // No conversation writer shard can be read or written.
    let ledger = fixture.discovery_root.join(".managed-create-v2");
    for index in 0..=0xff_u8 {
        let blocked = ledger.join(format!("conversation_writer_{index:02x}.json"));
        fs::create_dir(&blocked).unwrap();
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    }

    assert_eq!(
        fixture.report_first(&source),
        AgentStateReportOutcome::Applied
    );
    assert_eq!(fixture.report_first(&source), AgentStateReportOutcome::NoOp);

    let logged = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        logged.contains("conversation writer claim is degraded"),
        "the Host tried the claim and logged why it failed: {logged:?}"
    );
    assert_eq!(fixture.lifecycle(&source), SessionLifecycle::Ready);
    assert!(
        managed_create_ledger::conversation_writer_holder(
            &fixture.discovery_root,
            &fixture.conversation(),
            &[],
        )
        .is_err(),
        "the claim store stays unreadable, and the report went through anyway"
    );
    fixture.release(&source);
}
