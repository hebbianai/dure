use crate::connection::{ConnectionOptions, LocalAttachRole};
use crate::error::host_refused;
#[cfg(feature = "local-runtime")]
use crate::managed_attach::ManagedSessionAttacher;
use crate::{AgentCompaction, ClientError, LocalSession, SessionFence};
#[cfg(feature = "local-runtime")]
use crate::{ManagedAttachRequest, SessionDescriptor};
use hmux_session_protocol::AGENT_STATE_REPORT_BACKGROUND_WORK_CAPABILITY;
use hmux_session_protocol::AGENT_STATE_REPORT_CAUSALITY_CAPABILITY;
use hmux_session_protocol::PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY;
use hmux_session_protocol::{
    AGENT_STATE_REPORT_APPROVAL_REQUEST_CAPABILITY, AGENT_STATE_REPORT_QUESTION_REQUEST_CAPABILITY,
    AGENT_STATE_REPORT_TERMINAL_ONLY_REQUEST_CAPABILITY, AgentApprovalRequest,
    AgentQuestionRequest,
};
use hmux_session_protocol::{
    AGENT_STATE_REPORT_CAPABILITY, AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY,
    AGENT_STATE_REPORT_OBSERVATION_FENCE_CAPABILITY, AgentRuntimeActivity, AgentRuntimeAttention,
    AgentStateReport as AgentStateReportFrame,
    AgentStateReportObservationFence as HostAgentStateReportObservationFence,
    AgentStateReportOutcome as HostAgentStateReportOutcome,
    FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY, FrameBody,
    MANAGED_AUTHORIZATION_GRANT_CAPABILITY, PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
    PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY, ProviderConversationIdentityReport,
};
use hmux_session_protocol::{
    AGENT_STATE_REPORT_COMPACTION_CAPABILITY, AGENT_STATE_REPORT_STARTUP_GATE_RESOLVED_CAPABILITY,
    AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY, AgentTurnFailure,
};
use hmux_session_protocol::{AGENT_STATE_REPORT_STARTUP_GATE_CAPABILITY, AgentStartupGate};
use serde::Serialize;
use std::fmt;
#[cfg(feature = "local-runtime")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const REPORT_RECEIPT_TIMEOUT: Duration = Duration::from_secs(3);

/// How long a caller of [`ManagedAgentStateReporter`] can stand to wait for a
/// Host that does not answer (#3588). There is no default: what waits behind
/// the report differs with each caller, and only the caller knows it.
///
/// Either way a report first waits for a Host that is still starting
/// ([`LocalSessionCatalog::wait_for_host_start`]) when it names its generation.
///
/// [`LocalSessionCatalog::wait_for_host_start`]: crate::LocalSessionCatalog::wait_for_host_start
#[cfg(feature = "local-runtime")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReportWait {
    /// One try. It ends at the first step that the Host leaves unanswered for
    /// 3 s: the grant's hello, the grant, the report's hello or its receipt.
    /// For a caller that holds something else back meanwhile, or that can
    /// report again itself.
    OneTry,
    /// Up to [`HOST_START_TIMEOUT`] in all, for the Host's start, every try and
    /// the receipt. For a caller that reports a thing only once and holds
    /// back no event stream and nobody's input meanwhile.
    ///
    /// [`HOST_START_TIMEOUT`]: crate::HOST_START_TIMEOUT
    Patient,
}

/// When a patient report asked for at `asked`, whose Host had started by
/// `started`, ends. A busy machine keeps a Host from answering for as long as
/// it keeps one from starting, so both share the time the state-report broker
/// gives them too. A Host that needed all of it to start still gets the time
/// of one step to answer.
///
/// The runtime that asks the Host for each try's grant keeps deadlines of its
/// own, so a grant still outstanding here can end the report some seconds
/// later.
#[cfg(feature = "local-runtime")]
fn patient_deadline(asked: Instant, started: Instant) -> Instant {
    (asked + crate::HOST_START_TIMEOUT).max(started + REPORT_RECEIPT_TIMEOUT)
}

/// One try at a patient managed report.
struct ReportTry {
    /// When the whole report ends, whatever this try is doing.
    deadline: Instant,
    /// The Host answered the hello, so the report may be on its way.
    #[cfg(feature = "local-runtime")]
    hello_answered: bool,
}

/// One externally observed agent state report delivered through an ephemeral
/// observer attach. The vocabulary is provider-neutral: activity, attention,
/// and turn completion. Lifecycle is Host truth and cannot be reported.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentStateReport {
    pub progress: Option<hmux_session_protocol::AgentProgressReport>,
    /// Preserve Host-owned runtime state and establish only the exact provider
    /// conversation identity.
    pub identity_only: bool,
    pub activity: AgentRuntimeActivity,
    pub attention: AgentRuntimeAttention,
    pub turn_completed: bool,
    /// Stable source-issued event identity. A negotiated Host applies one
    /// id at most once within the exact terminal generation. Without a
    /// completed turn it names the one a resumed conversation had ended with;
    /// see [`hmux_session_protocol::AgentStateReport::turn_completion_id`].
    pub turn_completion_id: Option<String>,
    /// Source order and work identity, for reporters of ordered events only;
    /// see [`hmux_session_protocol::AgentStateReport::causality`].
    pub causality: Option<hmux_session_protocol::AgentStateReportCausality>,
    /// Bounded lifetime of a `working` observation. Current Hosts default an
    /// omitted value to 30 seconds and publish `waiting` when it expires.
    pub working_ttl_ms: Option<u64>,
    pub conversation_identity: Option<ProviderConversationIdentity>,
    pub expected_observation: Option<AgentStateReportObservationFence>,
    /// Background work the provider started is in flight. `waiting` says the
    /// provider's turn ended and its prompt accepts input; `working` says the
    /// observed work is background work. Hosts without
    /// `agent_state_report_background_work_v1` receive the plain working
    /// report instead, see [`AgentStateReport::without_background_work`].
    pub background_work: bool,
    /// Beside `waiting` background work: the provider itself says that
    /// nothing runs and only prompts it scheduled to run later are pending.
    pub scheduled_only: bool,
    /// The provider is stopped at this first-run prompt before any
    /// conversation, as the adapter read from provider state. Only beside
    /// `waiting` with `input_required`. Hosts without
    /// `agent_state_report_startup_gate_v1` receive the report without it.
    pub startup_gate: Option<AgentStartupGate>,
    /// What the provider asks the person to approve: the tool, a bounded
    /// summary of its input and the answers offered. Only beside `waiting`
    /// with `approval_required`. Hosts without
    /// `agent_state_report_approval_request_v1` receive the report without it,
    /// and so do those without `agent_state_report_terminal_only_request_v1`
    /// when it is asked in its dialog alone (`AgentApprovalDialog::terminal_only`).
    pub approval_request: Option<AgentApprovalRequest>,
    /// What the provider asks the person with a question of its own: each
    /// question and the options it offers. Only beside `waiting` with
    /// `input_required` and no startup gate. Hosts without
    /// `agent_state_report_question_request_v1` receive the report without it.
    pub question_request: Option<AgentQuestionRequest>,
    /// Why the provider's turn ended on an API error, as the adapter read it
    /// from the provider's failure event. Only beside `waiting` with `error`.
    /// Hosts without `agent_state_report_turn_failure_v1` receive the report
    /// without it.
    pub turn_failure: Option<AgentTurnFailure>,
    /// The startup gate the provider moved past without a turn, such as a
    /// sign-in that succeeded. Only beside `waiting` with no attention. The
    /// Host ends that gate's episode only while the gate is current. Hosts
    /// without `agent_state_report_startup_gate_resolved_v1` receive the
    /// plain waiting report, which keeps the episode.
    pub resolved_startup_gate: Option<AgentStartupGate>,
    /// An optional compaction signal, independent of turn completion.
    pub compaction: Option<AgentCompaction>,
}

impl AgentStateReport {
    /// Establish only this provider conversation identity. The Host keeps
    /// the runtime state it owns; a Host that negotiated identity-only
    /// reports ignores the activity and attention given here.
    #[must_use]
    pub fn identity_only(identity: ProviderConversationIdentity) -> Self {
        Self {
            progress: None,
            identity_only: true,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            turn_completed: false,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: None,
            conversation_identity: Some(identity),
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            approval_request: None,
            question_request: None,
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        }
    }

    /// The report a Host that predates background work has always received:
    /// background work keeps the session working, so idle-time operations
    /// cannot stop it.
    #[must_use]
    pub fn without_background_work(mut self) -> Self {
        if self.background_work {
            self.background_work = false;
            self.scheduled_only = false;
            self.activity = AgentRuntimeActivity::Working;
            self.working_ttl_ms
                .get_or_insert(hmux_session_protocol::AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
        }
        self
    }

    /// The report a Host with these capabilities takes. Each optional
    /// detail only says more about the same activity and attention, so a
    /// Host that predates it receives the report without it: the same
    /// waiting, input-required report without a startup gate, the same
    /// approval without its request, or without one it asks in its dialog
    /// alone, the same question without what it asks, the same error without
    /// why the turn failed, the same idle
    /// report without the gate it resolves (the Host keeps the gate until
    /// the next turn, as before), and background work as the plain working
    /// report.
    #[must_use]
    pub fn for_host(mut self, supports: impl Fn(&str) -> bool) -> Self {
        if !supports(AGENT_STATE_REPORT_BACKGROUND_WORK_CAPABILITY) {
            self = self.without_background_work();
        }
        if !supports(AGENT_STATE_REPORT_STARTUP_GATE_CAPABILITY) {
            self.startup_gate = None;
        }
        if !supports(AGENT_STATE_REPORT_APPROVAL_REQUEST_CAPABILITY)
            || (self.asks_in_its_dialog_alone()
                && !supports(AGENT_STATE_REPORT_TERMINAL_ONLY_REQUEST_CAPABILITY))
        {
            self.approval_request = None;
        }
        if !supports(AGENT_STATE_REPORT_QUESTION_REQUEST_CAPABILITY) {
            self.question_request = None;
        }
        if !supports(AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY) {
            self.turn_failure = None;
        }
        if !supports(AGENT_STATE_REPORT_COMPACTION_CAPABILITY) {
            self.compaction = None;
        }
        if !supports(AGENT_STATE_REPORT_STARTUP_GATE_RESOLVED_CAPABILITY) {
            self.resolved_startup_gate = None;
        }
        self
    }

    /// Whether its approval is asked in its dialog alone, such as Claude
    /// Code's plan review.
    fn asks_in_its_dialog_alone(&self) -> bool {
        self.approval_request
            .as_ref()
            .and_then(|request| request.dialog.as_ref())
            .is_some_and(|dialog| dialog.terminal_only)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentStateReportObservationFence {
    pub terminal_epoch: String,
    pub runtime_revision: u64,
    pub output_sequence: u64,
}

#[derive(Clone, Eq, PartialEq)]
pub struct ProviderConversationIdentity {
    pub provider_id: String,
    pub conversation_id: String,
    /// Exact predecessor verified by the provider adapter; never an arbitrary replacement.
    pub previous_conversation_id: Option<String>,
    pub expected_fence: Option<SessionFence>,
}

impl fmt::Debug for ProviderConversationIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderConversationIdentity")
            .field("provider_id", &self.provider_id)
            .field("conversation_id_len", &self.conversation_id.len())
            .field("expected_fence", &self.expected_fence)
            .finish()
    }
}

/// Receipt outcome for one delivered report. `DroppedExited` is a success
/// shape: the Host proved the provider epoch already exited and discarded the
/// report instead of resurrecting state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStateReportOutcome {
    Applied,
    DroppedExited,
    NoOp,
}

impl From<HostAgentStateReportOutcome> for AgentStateReportOutcome {
    fn from(outcome: HostAgentStateReportOutcome) -> Self {
        match outcome {
            HostAgentStateReportOutcome::Applied => Self::Applied,
            HostAgentStateReportOutcome::DroppedExited => Self::DroppedExited,
            HostAgentStateReportOutcome::NoOp => Self::NoOp,
        }
    }
}

/// Product-facing reporter for managed sessions. Managed Hosts require the
/// adapter-minted authorization proof, and only the private managed broker is
/// allowed to mint it, so this wrapper runs the broker per report and keeps
/// the proof inside the crate boundary — mirroring [`ManagedSessionStopper`]
/// (product callers never handle the proof).
///
/// [`ManagedSessionStopper`]: crate::ManagedSessionStopper
// Only this wrapper needs the broker. `LocalSession::report_agent_state`
// below carries no such dependency, so a standalone session stays reportable
// from any transport.
#[cfg(feature = "local-runtime")]
#[derive(Clone, Debug)]
pub struct ManagedAgentStateReporter {
    attacher: ManagedSessionAttacher,
    wait: ReportWait,
}

#[cfg(feature = "local-runtime")]
fn validate_report_source_generation(
    session: &LocalSession,
    expected_fence: Option<&SessionFence>,
) -> Result<(), ClientError> {
    if expected_fence.is_some_and(|expected| !session.descriptor().matches_fence(expected)) {
        return Err(ClientError::transport(
            "hmux_agent_state_report_source_mismatch",
            "managed agent state report source generation changed",
        ));
    }
    Ok(())
}

#[cfg(feature = "local-runtime")]
impl ManagedAgentStateReporter {
    #[must_use]
    pub fn new(
        runtime_executable: impl Into<PathBuf>,
        runtime_working_directory: impl Into<PathBuf>,
        wait: ReportWait,
    ) -> Self {
        Self {
            attacher: ManagedSessionAttacher::new(runtime_executable, runtime_working_directory),
            wait,
        }
    }

    #[must_use]
    pub fn with_discovery_root(mut self, discovery_root: impl Into<PathBuf>) -> Self {
        self.attacher = self.attacher.with_discovery_root(discovery_root);
        self
    }

    /// Deliver one agent state report to the current managed session.
    pub fn report_agent_state(
        &self,
        request: ManagedAttachRequest,
        report: AgentStateReport,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        self.deliver(request, report, None, Instant::now())
    }

    /// Deliver one report only if the private broker resolves the exact source
    /// generation. The fence is checked against the broker transaction's
    /// manifest before any report is sent. While that generation is still
    /// starting, the report waits for its Host
    /// ([`LocalSessionCatalog::wait_for_host_start`]).
    ///
    /// [`LocalSessionCatalog::wait_for_host_start`]: crate::LocalSessionCatalog::wait_for_host_start
    pub fn report_agent_state_for_fence(
        &self,
        request: ManagedAttachRequest,
        report: AgentStateReport,
        expected_fence: SessionFence,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        let asked = Instant::now();
        self.attacher
            .catalog()?
            .wait_for_host_start(&expected_fence)?;
        self.deliver(request, report, Some(expected_fence), asked)
    }

    /// Tell this exact managed session generation which provider conversation
    /// its provider runs, keeping the runtime state the Host owns. Until it
    /// knows, the Host files a provider exit as one before conversation
    /// identity. A Host that predates identity-only reports refuses with
    /// [`ClientError::MissingCapability`] before any broker runs.
    pub fn establish_conversation_identity(
        &self,
        session: &SessionDescriptor,
        conversation_id: &str,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        if !session.lists_capability(PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY) {
            return Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
            });
        }
        let fence = session.fence()?;
        let request = ManagedAttachRequest::new(&session.session_id, &session.workspace_id)
            .map_err(|error| {
                ClientError::transport("hmux_managed_attach_request_invalid", error.to_string())
            })?;
        let identity = ProviderConversationIdentity {
            provider_id: session.provider_id.clone(),
            conversation_id: conversation_id.to_owned(),
            previous_conversation_id: None,
            expected_fence: Some(fence.clone()),
        };
        self.report_agent_state_for_fence(request, AgentStateReport::identity_only(identity), fence)
    }

    /// The report asked for at `asked`, now that its Host has started, for as
    /// long as this reporter's caller waits.
    fn deliver(
        &self,
        request: ManagedAttachRequest,
        report: AgentStateReport,
        expected_fence: Option<SessionFence>,
        asked: Instant,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        match self.wait {
            ReportWait::OneTry => self.try_report(request, report, expected_fence.as_ref(), None),
            ReportWait::Patient => self.report_agent_state_until(
                request,
                report,
                expected_fence,
                patient_deadline(asked, Instant::now()),
            ),
        }
    }

    /// Tries again only while the Host has not answered a hello, so nothing
    /// was delivered. Each try has a grant of its own, because the Host may
    /// still read the abandoned hello and use that one up. A report that was
    /// sent is never sent again; it waits for its receipt instead.
    ///
    /// The state-report broker (`hmux-runtime`'s `managed_agent_state_report`)
    /// has a rule of its own, because its reports differ: the ones it sends
    /// again carry a `causality`, by which the Host knows a repeat, so it
    /// repeats them after a missed receipt too, and at the Host's connection
    /// cap. Most reports here carry neither that nor a completed turn, and the
    /// Host would apply them twice.
    fn report_agent_state_until(
        &self,
        request: ManagedAttachRequest,
        report: AgentStateReport,
        expected_fence: Option<SessionFence>,
        deadline: Instant,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        let mut attempt = ReportTry {
            deadline,
            hello_answered: false,
        };
        loop {
            match self.try_report(
                request.clone(),
                report.clone(),
                expected_fence.as_ref(),
                Some(&mut attempt),
            ) {
                Err(error)
                    if !attempt.hello_answered
                        && error.missed_deadline()
                        && Instant::now() < attempt.deadline => {}
                delivered => return delivered,
            }
        }
    }

    /// One try, with a grant of its own.
    fn try_report(
        &self,
        request: ManagedAttachRequest,
        report: AgentStateReport,
        expected_fence: Option<&SessionFence>,
        attempt: Option<&mut ReportTry>,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        self.attacher.with_prepared_receipt(request, |receipt| {
            let proof = receipt.authorization_proof_reference().to_string();
            let session = LocalSession::from_manifest(receipt.manifest().clone())?;
            validate_report_source_generation(&session, expected_fence)?;
            session.deliver_agent_state_report(report, Some(proof), attempt)
        })
    }
}

impl LocalSession {
    /// Deliver one agent state report through an ephemeral observer attach:
    /// connect, confirm the Host selected `agent_state_report_v1` before any
    /// report frame is written (an unknown frame kind closes older Host
    /// connections), send, and wait for the correlated receipt.
    ///
    /// Managed Hosts require the adapter-minted authorization proof for the
    /// current Host generation; standalone Hosts refuse any proof because
    /// same-user transport plus the manifest token is already the standalone
    /// authority, so callers must pass `None` for them.
    pub fn report_agent_state(
        &self,
        report: AgentStateReport,
        authorization_proof_reference: Option<String>,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        self.deliver_agent_state_report(report, authorization_proof_reference, None)
    }

    /// Bounded variant of [`Self::report_agent_state`]: applies `deadline` to
    /// dial, handshake, report frame write, receipt read, and detach.
    pub fn report_agent_state_before(
        &self,
        report: AgentStateReport,
        authorization_proof_reference: Option<String>,
        deadline: Instant,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        let mut attempt = ReportTry {
            deadline,
            #[cfg(feature = "local-runtime")]
            hello_answered: false,
        };
        self.deliver_agent_state_report(report, authorization_proof_reference, Some(&mut attempt))
    }

    /// `attempt` bounds the hello and the receipt by its deadline, and learns
    /// whether the Host answered the hello. Without one, each has its default.
    fn deliver_agent_state_report(
        &self,
        mut report: AgentStateReport,
        authorization_proof_reference: Option<String>,
        attempt: Option<&mut ReportTry>,
    ) -> Result<AgentStateReportOutcome, ClientError> {
        if report.progress.as_ref().is_some_and(|p| !p.is_valid())
            || (report.identity_only && report.progress.is_some())
        {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "invalid agent progress",
            ));
        }
        if report.identity_only && report.expected_observation.is_some() {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "identity-only agent state reports cannot carry an observation fence",
            ));
        }
        if report.identity_only && report.causality.is_some() {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "identity-only reports cannot carry activity causality",
            ));
        }
        if report.expected_observation.is_some() && report.conversation_identity.is_some() {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "observation-fenced state reports cannot carry conversation identity",
            ));
        }
        if report.turn_completion_id.is_some()
            && !report.turn_completed
            && (report.activity != AgentRuntimeActivity::Waiting
                || report.attention != AgentRuntimeAttention::None)
        {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "turn completion identity requires a completed turn or a plain waiting report",
            ));
        }
        if report.startup_gate.is_some()
            && (report.identity_only
                || report.turn_completed
                || report.background_work
                || report.activity != AgentRuntimeActivity::Waiting
                || report.attention != AgentRuntimeAttention::InputRequired)
        {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "a startup gate is reported only while waiting for input",
            ));
        }
        if report.approval_request.as_ref().is_some_and(|request| {
            report.identity_only
                || report.turn_completed
                || report.background_work
                || report.activity != AgentRuntimeActivity::Waiting
                || report.attention != AgentRuntimeAttention::ApprovalRequired
                || !request.is_valid()
        }) {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "an approval request is reported only while waiting for approval",
            ));
        }
        if report.question_request.as_ref().is_some_and(|request| {
            report.identity_only
                || report.turn_completed
                || report.background_work
                || report.activity != AgentRuntimeActivity::Waiting
                || report.attention != AgentRuntimeAttention::InputRequired
                || report.startup_gate.is_some()
                || !request.is_valid()
        }) {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "a question request is reported only while waiting for input",
            ));
        }
        if report.turn_failure.is_some()
            && (report.identity_only
                || report.turn_completed
                || report.background_work
                || report.activity != AgentRuntimeActivity::Waiting
                || report.attention != AgentRuntimeAttention::Error)
        {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "a turn failure is reported only beside the error it ended with",
            ));
        }
        if report.resolved_startup_gate.is_some()
            && (report.identity_only
                || report.turn_completed
                || report.background_work
                || report.activity != AgentRuntimeActivity::Waiting
                || report.attention != AgentRuntimeAttention::None)
        {
            return Err(ClientError::transport(
                "hmux_invalid_agent_state_report",
                "a resolved startup gate is reported only beside an idle report",
            ));
        }
        // Refuse before connecting when discovery already proves the Host
        // predates the capability. The authoritative check below still runs
        // because discovery can be stale. What agent_state_report_v1 implies
        // (IMPLIED_CAPABILITIES_V1) needs no check of its own here.
        if !self
            .descriptor()
            .lists_capability(AGENT_STATE_REPORT_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: AGENT_STATE_REPORT_CAPABILITY,
            });
        }
        if report.conversation_identity.is_some()
            && !self
                .descriptor()
                .lists_capability(PROVIDER_CONVERSATION_IDENTITY_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
            });
        }
        report = report.for_host(|wanted| self.descriptor().lists_capability(wanted));
        let identified_completion = report.turn_completion_id.is_some();
        let causal = report.causality.is_some();
        let continuation = report
            .conversation_identity
            .as_ref()
            .is_some_and(|identity| identity.previous_conversation_id.is_some());
        if continuation
            && !self
                .descriptor()
                .lists_capability(PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            });
        }
        let fenced_identity = report
            .conversation_identity
            .as_ref()
            .is_some_and(|identity| identity.expected_fence.is_some());
        let fenced_observation = report.expected_observation.is_some();
        let mut optional_capabilities = if fenced_observation {
            vec![
                AGENT_STATE_REPORT_CAPABILITY,
                AGENT_STATE_REPORT_OBSERVATION_FENCE_CAPABILITY,
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            ]
        } else if fenced_identity && report.identity_only {
            vec![
                AGENT_STATE_REPORT_CAPABILITY,
                PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
                FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY,
                PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            ]
        } else if report.identity_only {
            vec![
                AGENT_STATE_REPORT_CAPABILITY,
                PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
                PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            ]
        } else if fenced_identity {
            vec![
                AGENT_STATE_REPORT_CAPABILITY,
                PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
                FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY,
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            ]
        } else if report.conversation_identity.is_some() {
            vec![
                AGENT_STATE_REPORT_CAPABILITY,
                PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            ]
        } else {
            vec![
                AGENT_STATE_REPORT_CAPABILITY,
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            ]
        };
        optional_capabilities.push(hmux_session_protocol::AGENT_PROGRESS_CAPABILITY);
        if identified_completion {
            optional_capabilities.push(AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY);
        }
        if causal {
            optional_capabilities.push(AGENT_STATE_REPORT_CAUSALITY_CAPABILITY);
        }
        if continuation {
            optional_capabilities.push(PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY);
        }
        if report.background_work {
            optional_capabilities.push(AGENT_STATE_REPORT_BACKGROUND_WORK_CAPABILITY);
        }
        if report.startup_gate.is_some() {
            optional_capabilities.push(AGENT_STATE_REPORT_STARTUP_GATE_CAPABILITY);
        }
        if report.approval_request.is_some() {
            optional_capabilities.push(AGENT_STATE_REPORT_APPROVAL_REQUEST_CAPABILITY);
        }
        if report.asks_in_its_dialog_alone() {
            optional_capabilities.push(AGENT_STATE_REPORT_TERMINAL_ONLY_REQUEST_CAPABILITY);
        }
        if report.question_request.is_some() {
            optional_capabilities.push(AGENT_STATE_REPORT_QUESTION_REQUEST_CAPABILITY);
        }
        if report.turn_failure.is_some() {
            optional_capabilities.push(AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY);
        }
        if report.compaction.is_some() {
            optional_capabilities.push(AGENT_STATE_REPORT_COMPACTION_CAPABILITY);
        }
        if report.resolved_startup_gate.is_some() {
            optional_capabilities.push(AGENT_STATE_REPORT_STARTUP_GATE_RESOLVED_CAPABILITY);
        }
        let mut options =
            ConnectionOptions::new(LocalAttachRole::Observer, authorization_proof_reference)
                .with_optional_capabilities(&optional_capabilities);
        let deadline = attempt.as_ref().map(|attempt| attempt.deadline);
        if let Some(deadline) = deadline {
            options = options.with_handshake_deadline(deadline);
        }
        let mut connection = self.connect_with_options(options)?;
        #[cfg(feature = "local-runtime")]
        if let Some(attempt) = attempt {
            attempt.hello_answered = true;
        }
        if !connection.supports(AGENT_STATE_REPORT_CAPABILITY) {
            return Err(ClientError::MissingCapability {
                capability: AGENT_STATE_REPORT_CAPABILITY,
            });
        }
        if causal && !connection.supports(AGENT_STATE_REPORT_CAUSALITY_CAPABILITY) {
            return Err(ClientError::MissingCapability {
                capability: AGENT_STATE_REPORT_CAUSALITY_CAPABILITY,
            });
        }
        if continuation && !connection.supports(PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY) {
            return Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            });
        }
        if fenced_observation
            && !connection.supports(AGENT_STATE_REPORT_OBSERVATION_FENCE_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: AGENT_STATE_REPORT_OBSERVATION_FENCE_CAPABILITY,
            });
        }
        if identified_completion
            && !connection.supports(AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY,
            });
        }
        if report.conversation_identity.is_some()
            && !connection.supports(PROVIDER_CONVERSATION_IDENTITY_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
            });
        }
        if fenced_identity
            && !connection.supports(FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY,
            });
        }
        if report.identity_only
            && !connection.supports(PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
            });
        }
        // Discovery can be stale: the handshake decides what this Host gets.
        report = report.for_host(|capability| connection.supports(capability));
        let request_id = next_report_request_id();
        let identity_only = report.identity_only;
        let expected_conversation_identity = report.conversation_identity.clone();
        let conversation_identity =
            report
                .conversation_identity
                .map(|identity| ProviderConversationIdentityReport {
                    provider_id: identity.provider_id,
                    conversation_id: identity.conversation_id,
                    previous_conversation_id: identity.previous_conversation_id,
                    expected_fence: identity.expected_fence,
                });
        let progress = connection
            .supports(hmux_session_protocol::AGENT_PROGRESS_CAPABILITY)
            .then_some(report.progress)
            .flatten();
        let receipt_deadline = deadline.unwrap_or_else(|| Instant::now() + REPORT_RECEIPT_TIMEOUT);
        connection.writer().send_before(
            FrameBody::AgentStateReport(AgentStateReportFrame {
                progress,
                request_id: request_id.clone(),
                identity_only,
                activity: report.activity,
                attention: report.attention,
                turn_completed: report.turn_completed,
                turn_completion_id: report.turn_completion_id,
                causality: report.causality,
                working_ttl_ms: report.working_ttl_ms,
                conversation_identity,
                expected_observation: report.expected_observation.map(|expected| {
                    HostAgentStateReportObservationFence {
                        terminal_epoch: expected.terminal_epoch,
                        runtime_revision: expected.runtime_revision,
                        output_sequence: expected.output_sequence,
                    }
                }),
                background_work: report.background_work,
                scheduled_only: report.scheduled_only,
                startup_gate: report.startup_gate,
                resolved_startup_gate: report.resolved_startup_gate,
                compaction: report.compaction,
                approval_request: report.approval_request,
                question_request: report.question_request,
                turn_failure: report.turn_failure,
            }),
            receipt_deadline,
        )?;

        let outcome = loop {
            let remaining = receipt_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ClientError::transport(
                    "hmux_agent_state_report_receipt_timeout",
                    "Hmux Host did not acknowledge the agent state report before the deadline",
                ));
            }
            connection.set_read_timeout(Some(remaining))?;
            if deadline.is_some() {
                connection.set_completion_timeout(Some(remaining));
            }
            match connection.read_body()? {
                FrameBody::AgentStateReportReceipt(receipt) if receipt.request_id == request_id => {
                    if !receipt_matches_fenced_identity(
                        &receipt,
                        expected_conversation_identity.as_ref(),
                    ) {
                        return Err(ClientError::InconsistentStream {
                            reason: "agent state report receipt does not match fenced conversation identity",
                        });
                    }
                    break receipt.outcome.into();
                }
                FrameBody::AgentStateReportReceipt(_) => {
                    return Err(ClientError::transport(
                        "hmux_agent_state_report_uncorrelated",
                        "Hmux Host returned an agent state report receipt for another request",
                    ));
                }
                FrameBody::Error(error) => return Err(host_refused(error)),
                // An Exit racing the receipt is not a failure: the read loop
                // still answers the report (as dropped when the epoch already
                // completed), so keep waiting for the correlated receipt.
                _ => {}
            }
        };
        let _ = connection.detach_before("agent_state_report_complete", receipt_deadline);
        Ok(outcome)
    }
}

fn receipt_matches_fenced_identity(
    receipt: &hmux_session_protocol::AgentStateReportReceipt,
    expected: Option<&ProviderConversationIdentity>,
) -> bool {
    let Some(expected) = expected else {
        return true;
    };
    let Some(expected_fence) = expected.expected_fence.as_ref() else {
        return true;
    };
    match receipt.outcome {
        HostAgentStateReportOutcome::DroppedExited => {
            receipt.provider_conversation_identity.is_none()
        }
        HostAgentStateReportOutcome::Applied | HostAgentStateReportOutcome::NoOp => {
            let Some(projection) = receipt.provider_conversation_identity.as_deref() else {
                return false;
            };
            projection.fence == *expected_fence
                && projection.provider_id == expected.provider_id
                && projection.conversation_id == expected.conversation_id
        }
    }
}

fn next_report_request_id() -> String {
    static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    format!(
        "agent_state_report_{}_{}",
        std::process::id(),
        REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(all(test, unix, feature = "local-runtime"))]
pub(crate) mod late_host;
#[cfg(all(test, unix, feature = "local-runtime"))]
mod late_host_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hmux_host::local_discovery::{
        ClaimLinkage, DiscoveredSession, DiscoveryManifest, HostLifetimeIdentity, LocalEndpoint,
        LocalEndpointKind, ManifestCommon, ReadyManifest, SessionClass,
    };
    use hmux_session_protocol::{
        AgentStateReportReceipt, PROTOCOL_V1, ProcessProof, ProviderConversationIdentityProjection,
        ProviderConversationIdentitySource, RuntimeContext, VersionRange,
    };

    fn session_with_capabilities(capabilities: Vec<String>) -> LocalSession {
        session_listening_at(capabilities, "/tmp/hmux-report-test.sock")
    }

    pub(crate) fn session_listening_at(capabilities: Vec<String>, socket: &str) -> LocalSession {
        let common = ManifestCommon {
            launch_program: None,
            schema_version: 1,
            host_build_version: "test".into(),
            supported_protocol: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            capabilities,
            lifetime: HostLifetimeIdentity {
                workspace_id: "workspace".into(),
                session_id: "standalone_report".into(),
                runner_principal: "standalone".into(),
                runner_instance: "standalone".into(),
                channel_epoch: 1,
            },
            host_instance_id: "host".into(),
            provider_id: "shell".into(),
            runtime_context: RuntimeContext::default(),
            claim_linkage: ClaimLinkage {
                claim_id: None,
                kickoff_action_id: None,
            },
            host_process: ProcessProof {
                process_id: 10,
                start_marker: "host-start".into(),
            },
            created_unix_ms: 1,
            session_class: SessionClass::Standalone,
            session_name: Some("report".into()),
            retirement_policy: None,
        };
        LocalSession::from_discovered(DiscoveredSession {
            key: hmux_host::local_discovery::DiscoveryKey::new(
                "workspace",
                "standalone_report",
                "standalone",
                1,
            )
            .unwrap(),
            manifest: DiscoveryManifest::Ready(ReadyManifest {
                common,
                provider_process: ProcessProof {
                    process_id: 11,
                    start_marker: "provider-start".into(),
                },
                terminal_epoch: "terminal".into(),
                ready_output_seq: 1,
                endpoint: LocalEndpoint {
                    kind: LocalEndpointKind::UnixSocket,
                    address: socket.into(),
                },
                capability_token: "token".into(),
                ready_unix_ms: 2,
            }),
            discovery_path: "/tmp/discovery".into(),
        })
    }

    #[test]
    fn hosts_without_the_capability_get_a_typed_error_before_any_connection() {
        let session = session_with_capabilities(vec!["screen_snapshot".into()]);

        let result = session.report_agent_state(
            AgentStateReport {
                approval_request: None,
                question_request: None,
                progress: None,
                identity_only: false,
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                turn_completed: false,
                turn_completion_id: None,
                causality: None,
                working_ttl_ms: None,
                conversation_identity: None,
                expected_observation: None,
                background_work: false,
                scheduled_only: false,
                startup_gate: None,
                turn_failure: None,
                resolved_startup_gate: None,
                compaction: None,
            },
            None,
        );

        assert!(matches!(
            result,
            Err(ClientError::MissingCapability {
                capability: AGENT_STATE_REPORT_CAPABILITY,
            })
        ));
    }

    #[test]
    fn older_hosts_receive_background_work_as_the_working_report() {
        let ended = AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            turn_completed: false,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: None,
            conversation_identity: None,
            expected_observation: None,
            background_work: true,
            scheduled_only: true,
            startup_gate: None,
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        };
        let older = ended.clone().without_background_work();
        assert_eq!(older.activity, AgentRuntimeActivity::Working);
        assert!(!older.background_work && !older.scheduled_only);
        assert_eq!(
            older.working_ttl_ms,
            Some(hmux_session_protocol::AGENT_STATE_REPORT_MAX_WORKING_TTL_MS)
        );
        let plain = AgentStateReport {
            background_work: false,
            scheduled_only: false,
            ..ended
        };
        assert_eq!(plain.clone().without_background_work(), plain);
    }

    /// Every public Host that lists agent_state_report_v1 lists what it
    /// implies, so discovery alone never refuses those fields: the report
    /// goes on to the Host, whose hello_ack decides.
    #[test]
    fn a_host_listing_agent_state_reports_is_asked_for_every_field_they_imply() {
        let session = session_with_capabilities(vec![
            AGENT_STATE_REPORT_CAPABILITY.to_string(),
            PROVIDER_CONVERSATION_IDENTITY_CAPABILITY.to_string(),
        ]);
        let plain = AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            turn_completed: false,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: None,
            conversation_identity: None,
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        };
        let reports = [
            AgentStateReport {
                expected_observation: Some(AgentStateReportObservationFence {
                    terminal_epoch: "terminal".into(),
                    runtime_revision: 1,
                    output_sequence: 0,
                }),
                ..plain.clone()
            },
            AgentStateReport {
                turn_completed: true,
                turn_completion_id: Some("turn-0199aaaa-bbbb-7ac2".into()),
                ..plain.clone()
            },
            AgentStateReport {
                turn_completion_id: Some("the-resumed-conversations-turn".into()),
                ..plain.clone()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Working,
                causality: Some(hmux_session_protocol::AgentStateReportCausality {
                    sequence: 1,
                    work_id: Some("current-work".into()),
                }),
                ..plain
            },
            AgentStateReport::identity_only(ProviderConversationIdentity {
                provider_id: "codex".into(),
                conversation_id: "conversation-1".into(),
                previous_conversation_id: None,
                expected_fence: Some(session.descriptor().fence().unwrap()),
            }),
        ];
        for report in reports {
            let error = session.report_agent_state(report, None).unwrap_err();
            assert_eq!(error.code(), "hmux_endpoint_unavailable", "{error}");
        }
    }

    /// The hello_ack still decides what a Host listing agent_state_report_v1
    /// takes: a field it doesn't select is refused, and no report reaches it.
    #[cfg(all(unix, feature = "local-runtime"))]
    #[test]
    fn a_field_the_host_does_not_select_is_refused_after_the_hello() {
        use hmux_session_protocol::{
            AuthorizationPosture, FrameCodec, FrameLimits, HelloAck, LifecycleState,
            ScreenSnapshot, WireFrame,
        };
        use std::io::Write;
        use std::os::unix::net::UnixListener;

        let directory = tempfile::TempDir::new().unwrap();
        let socket = directory.path().join("host.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let session = session_listening_at(
            vec![AGENT_STATE_REPORT_CAPABILITY.to_string()],
            socket.to_str().unwrap(),
        );
        let fence = session.descriptor().fence().unwrap();
        let host = std::thread::spawn(move || {
            let codec = FrameCodec::new(FrameLimits::default());
            let (mut accepted, _) = listener.accept().unwrap();
            let hello = codec.read_for_dispatch(&mut accepted).unwrap();
            let ack = HelloAck {
                selected_version: PROTOCOL_V1,
                selected_capabilities: [
                    "screen_snapshot",
                    "live_output",
                    AGENT_STATE_REPORT_CAPABILITY,
                ]
                .map(str::to_string)
                .to_vec(),
                actual_fence: fence.clone(),
                host_build_version: "test".into(),
                lifecycle: LifecycleState::Observing,
                host_process: ProcessProof {
                    process_id: 10,
                    start_marker: "host-start".into(),
                },
                provider_process: Some(ProcessProof {
                    process_id: 11,
                    start_marker: "provider-start".into(),
                }),
                earliest_retained_output_seq: 1,
                current_output_seq: 1,
                controller_generation: 1,
                authorization_posture: AuthorizationPosture::StandaloneLocalOwner,
            };
            let snapshot = ScreenSnapshot {
                fence,
                sequence_through: 1,
                rows: 24,
                columns: 80,
                encoding: hmux_session_protocol::ScreenSnapshotEncoding::AnsiRedrawV1,
                controller_input_pending: None,
                semantic_idle_ms: None,
                repaint_bytes: b"repaint".to_vec(),
                alternate_screen: false,
                cursor_visible: true,
                truncated: false,
                working_directory: None,
                execution_location: None,
                agent_identity: None,
                agent_runtime_state: None,
                provider_conversation_identity: None,
                actual_profile: None,
                in_reply_to_request_id: None,
                process_load: None,
                recovered_presentation: None,
            };
            for (frame_id, body) in [
                (1, FrameBody::HelloAck(ack)),
                (2, FrameBody::ScreenSnapshot(snapshot)),
            ] {
                let frame = WireFrame {
                    protocol_version: PROTOCOL_V1,
                    frame_id,
                    body,
                };
                accepted.write_all(&codec.encode(&frame).unwrap()).unwrap();
            }
            accepted.flush().unwrap();
            let mut later = Vec::new();
            while let Ok(frame) = codec.read_for_dispatch(&mut accepted) {
                later.push(frame.frame().body.clone());
            }
            (hello.frame().body.clone(), later)
        });

        let result = session.report_agent_state(
            AgentStateReport {
                approval_request: None,
                question_request: None,
                progress: None,
                identity_only: false,
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                turn_completed: false,
                turn_completion_id: None,
                causality: Some(hmux_session_protocol::AgentStateReportCausality {
                    sequence: 1,
                    work_id: Some("current-work".into()),
                }),
                working_ttl_ms: None,
                conversation_identity: None,
                expected_observation: None,
                background_work: false,
                scheduled_only: false,
                startup_gate: None,
                turn_failure: None,
                resolved_startup_gate: None,
                compaction: None,
            },
            None,
        );

        assert!(
            matches!(
                result,
                Err(ClientError::MissingCapability {
                    capability: AGENT_STATE_REPORT_CAUSALITY_CAPABILITY,
                })
            ),
            "{result:?}"
        );
        let (hello, later) = host.join().unwrap();
        let FrameBody::Hello(hello) = hello else {
            panic!("the client sent {hello:?} before its hello");
        };
        assert!(
            hello
                .requested_capabilities
                .iter()
                .any(|name| name == AGENT_STATE_REPORT_CAUSALITY_CAPABILITY),
            "a Host listing agent_state_report_v1 is asked for causality"
        );
        assert!(
            !later
                .iter()
                .any(|body| matches!(body, FrameBody::AgentStateReport(_))),
            "a report reached a Host that never selected causality: {later:?}"
        );
    }

    #[test]
    fn old_hosts_refuse_conversation_continuation_before_any_connection() {
        let session = session_with_capabilities(vec![
            AGENT_STATE_REPORT_CAPABILITY.into(),
            PROVIDER_CONVERSATION_IDENTITY_CAPABILITY.into(),
        ]);
        let result = session.report_agent_state(
            AgentStateReport {
                approval_request: None,
                question_request: None,
                progress: None,
                identity_only: false,
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                turn_completed: false,
                turn_completion_id: None,
                causality: Some(hmux_session_protocol::AgentStateReportCausality {
                    sequence: 1,
                    work_id: Some("work".into()),
                }),
                working_ttl_ms: None,
                conversation_identity: Some(ProviderConversationIdentity {
                    provider_id: "claude".into(),
                    conversation_id: "next".into(),
                    previous_conversation_id: Some("previous".into()),
                    expected_fence: None,
                }),
                expected_observation: None,
                background_work: false,
                scheduled_only: false,
                startup_gate: None,
                turn_failure: None,
                resolved_startup_gate: None,
                compaction: None,
            },
            None,
        );
        assert!(matches!(
            result,
            Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            })
        ));
    }

    #[cfg(feature = "local-runtime")]
    #[test]
    fn report_source_fence_distinguishes_a_replacement_generation() {
        let session = session_with_capabilities(vec![AGENT_STATE_REPORT_CAPABILITY.to_string()]);
        let mut expected = SessionFence {
            workspace_id: "workspace".into(),
            session_id: "standalone_report".into(),
            runner_principal: "standalone".into(),
            runner_instance: "standalone".into(),
            channel_epoch: 1,
            host_instance_id: "host".into(),
            terminal_epoch: "terminal".into(),
        };
        assert!(validate_report_source_generation(&session, Some(&expected)).is_ok());
        expected.terminal_epoch = "successor-terminal".into();
        let error = validate_report_source_generation(&session, Some(&expected)).unwrap_err();
        assert_eq!(error.code(), "hmux_agent_state_report_source_mismatch");
    }

    fn failed_turn_report() -> AgentStateReport {
        AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::Error,
            turn_completed: false,
            turn_completion_id: None,
            causality: Some(hmux_session_protocol::AgentStateReportCausality {
                sequence: 7,
                work_id: Some("work-1".into()),
            }),
            working_ttl_ms: None,
            conversation_identity: None,
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            turn_failure: Some(AgentTurnFailure::RateLimit),
            resolved_startup_gate: None,
            compaction: None,
        }
    }

    /// A Host that predates the failure receives exactly the waiting, error
    /// report it always has, whether discovery or the handshake says so.
    #[test]
    fn hosts_without_the_turn_failure_capability_get_the_plain_error_report() {
        let report = failed_turn_report();
        let current = report
            .clone()
            .for_host(|capability| capability == AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY);
        assert_eq!(current, report);

        let older = report.clone().for_host(|_| false);
        assert_eq!(
            older,
            AgentStateReport {
                turn_failure: None,
                ..report
            }
        );
    }

    #[test]
    fn a_turn_failure_is_reported_only_beside_the_error_it_ended_with() {
        let session = session_with_capabilities(vec![
            AGENT_STATE_REPORT_CAPABILITY.to_string(),
            AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY.to_string(),
        ]);
        for invalid in [
            AgentStateReport {
                attention: AgentRuntimeAttention::None,
                ..failed_turn_report()
            },
            AgentStateReport {
                attention: AgentRuntimeAttention::InputRequired,
                ..failed_turn_report()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                ..failed_turn_report()
            },
            AgentStateReport {
                turn_completed: true,
                ..failed_turn_report()
            },
        ] {
            let error = session.report_agent_state(invalid, None).unwrap_err();
            assert_eq!(error.code(), "hmux_invalid_agent_state_report");
        }
    }

    /// Claude Code's own question, with what it asks.
    fn question_report() -> AgentStateReport {
        AgentStateReport {
            attention: AgentRuntimeAttention::InputRequired,
            turn_failure: None,
            question_request: Some(AgentQuestionRequest {
                questions: vec![hmux_session_protocol::AgentQuestion {
                    header: String::new(),
                    question: "Which database?".into(),
                    options: vec![hmux_session_protocol::AgentQuestionOption {
                        label: "SQLite".into(),
                        description: String::new(),
                    }],
                    multi_select: false,
                    other_answer: true,
                }],
                ..Default::default()
            }),
            ..failed_turn_report()
        }
    }

    /// A Host that predates the question request receives the plain input
    /// request it always has.
    #[test]
    fn hosts_without_the_question_request_capability_get_the_plain_input_request() {
        let report = question_report();
        let current = report
            .clone()
            .for_host(|capability| capability == AGENT_STATE_REPORT_QUESTION_REQUEST_CAPABILITY);
        assert_eq!(current, report);
        let older = report.clone().for_host(|_| false);
        assert_eq!(
            older,
            AgentStateReport {
                question_request: None,
                ..report
            }
        );
    }

    /// Claude Code's plan review, asked in its dialog alone.
    fn plan_report() -> AgentStateReport {
        AgentStateReport {
            attention: AgentRuntimeAttention::ApprovalRequired,
            turn_failure: None,
            approval_request: Some(AgentApprovalRequest {
                tool_name: "ExitPlanMode".into(),
                summary: String::new(),
                choices: vec![
                    hmux_session_protocol::AgentApprovalChoice::Approve,
                    hmux_session_protocol::AgentApprovalChoice::Deny,
                ],
                whole: false,
                dialog: Some(hmux_session_protocol::AgentApprovalDialog {
                    name: "approve plan".into(),
                    drawing: None,
                    terminal_only: true,
                }),
                dialog_name: None,
                always: None,
                reason: None,
            }),
            ..failed_turn_report()
        }
    }

    /// A Host that cannot tell a request asked in its dialog alone receives
    /// the approval without it, as it always has, and would otherwise show
    /// the request where it can not be read or answered.
    #[test]
    fn hosts_without_the_terminal_only_capability_get_the_approval_without_its_request() {
        let report = plan_report();
        let current = report.clone().for_host(|capability| {
            capability == AGENT_STATE_REPORT_APPROVAL_REQUEST_CAPABILITY
                || capability == AGENT_STATE_REPORT_TERMINAL_ONLY_REQUEST_CAPABILITY
        });
        assert_eq!(current, report);
        let without = AgentStateReport {
            approval_request: None,
            ..report.clone()
        };
        let older = report
            .clone()
            .for_host(|capability| capability == AGENT_STATE_REPORT_APPROVAL_REQUEST_CAPABILITY);
        assert_eq!(older, without);
        assert_eq!(report.for_host(|_| false), without);
    }

    #[test]
    fn a_question_request_is_reported_only_beside_the_question_it_asks() {
        let session = session_with_capabilities(vec![
            AGENT_STATE_REPORT_CAPABILITY.to_string(),
            AGENT_STATE_REPORT_STARTUP_GATE_CAPABILITY.to_string(),
            AGENT_STATE_REPORT_QUESTION_REQUEST_CAPABILITY.to_string(),
        ]);
        for invalid in [
            AgentStateReport {
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..question_report()
            },
            AgentStateReport {
                startup_gate: Some(AgentStartupGate::Login),
                ..question_report()
            },
            AgentStateReport {
                turn_completed: true,
                ..question_report()
            },
        ] {
            let error = session.report_agent_state(invalid, None).unwrap_err();
            assert_eq!(error.code(), "hmux_invalid_agent_state_report");
        }
    }

    #[test]
    fn compaction_downgrades_without_losing_the_ordered_report() {
        let plain = AgentStateReport {
            resolved_startup_gate: None,
            ..signed_in_report()
        };
        for phase in [
            AgentCompaction::Pending,
            AgentCompaction::Started,
            AgentCompaction::Ended,
        ] {
            let report = AgentStateReport {
                compaction: Some(phase),
                ..plain.clone()
            };
            assert_eq!(report.clone().for_host(|_| false), plain);
            assert_eq!(
                report
                    .clone()
                    .for_host(|name| name == "agent_state_report_compaction_v1"),
                report
            );
        }
    }

    /// Claude Code's `auth_success`: idle, naming the sign-in it passed.
    fn signed_in_report() -> AgentStateReport {
        AgentStateReport {
            attention: AgentRuntimeAttention::None,
            turn_failure: None,
            resolved_startup_gate: Some(AgentStartupGate::Login),
            compaction: None,
            ..failed_turn_report()
        }
    }

    /// A Host that predates the resolution receives the plain idle report,
    /// which keeps the gate until the next turn as it always has.
    #[test]
    fn hosts_without_the_resolved_gate_capability_get_the_plain_idle_report() {
        let report = signed_in_report();
        let current = report.clone().for_host(|capability| {
            capability == AGENT_STATE_REPORT_STARTUP_GATE_RESOLVED_CAPABILITY
        });
        assert_eq!(current, report);

        let older = report.clone().for_host(|_| false);
        assert_eq!(
            older,
            AgentStateReport {
                resolved_startup_gate: None,
                compaction: None,
                ..report
            }
        );
    }

    #[test]
    fn a_resolved_gate_is_reported_only_beside_an_idle_report() {
        let session = session_with_capabilities(vec![
            AGENT_STATE_REPORT_CAPABILITY.to_string(),
            AGENT_STATE_REPORT_STARTUP_GATE_CAPABILITY.to_string(),
            AGENT_STATE_REPORT_STARTUP_GATE_RESOLVED_CAPABILITY.to_string(),
        ]);
        for invalid in [
            AgentStateReport {
                attention: AgentRuntimeAttention::InputRequired,
                ..signed_in_report()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Working,
                ..signed_in_report()
            },
            AgentStateReport {
                startup_gate: Some(AgentStartupGate::Login),
                ..signed_in_report()
            },
        ] {
            let error = session.report_agent_state(invalid, None).unwrap_err();
            assert_eq!(error.code(), "hmux_invalid_agent_state_report");
        }
    }

    #[test]
    fn old_hosts_refuse_identity_reports_before_any_connection() {
        let session = session_with_capabilities(vec![AGENT_STATE_REPORT_CAPABILITY.to_string()]);

        let result = session.report_agent_state(
            AgentStateReport {
                approval_request: None,
                question_request: None,
                progress: None,
                identity_only: false,
                activity: AgentRuntimeActivity::Waiting,
                attention: AgentRuntimeAttention::None,
                turn_completed: false,
                turn_completion_id: None,
                causality: None,
                working_ttl_ms: None,
                conversation_identity: Some(ProviderConversationIdentity {
                    provider_id: "codex".into(),
                    conversation_id: "conversation-1".into(),
                    previous_conversation_id: None,
                    expected_fence: None,
                }),
                expected_observation: None,
                background_work: false,
                scheduled_only: false,
                startup_gate: None,
                turn_failure: None,
                resolved_startup_gate: None,
                compaction: None,
            },
            None,
        );

        assert!(matches!(
            result,
            Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
            })
        ));
    }

    #[test]
    fn a_descriptor_fences_only_its_exact_generation() {
        let descriptor = session_with_capabilities(Vec::new()).descriptor().clone();
        let fence = descriptor.fence().unwrap();
        assert!(descriptor.matches_fence(&fence));
        for channel_epoch in ["0", "", "epoch"] {
            let invalid = crate::SessionDescriptor {
                channel_epoch: channel_epoch.into(),
                ..descriptor.clone()
            };
            assert_eq!(
                invalid.fence().unwrap_err().code(),
                "hmux_manifest_identity_invalid"
            );
        }
    }

    #[cfg(feature = "local-runtime")]
    #[test]
    fn establishing_identity_on_a_host_without_agent_state_reports_refuses_before_any_broker_runs()
    {
        let descriptor =
            session_with_capabilities(vec![PROVIDER_CONVERSATION_IDENTITY_CAPABILITY.to_string()])
                .descriptor()
                .clone();
        // This runtime would fail any broker run; the refusal comes first.
        let reporter = ManagedAgentStateReporter::new("/usr/bin/false", "/", ReportWait::OneTry);

        let result = reporter.establish_conversation_identity(&descriptor, "conversation-1");

        assert!(matches!(
            result,
            Err(ClientError::MissingCapability {
                capability: PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
            })
        ));
    }

    #[test]
    fn fenced_identity_receipt_requires_the_exact_host_projection() {
        let fence = SessionFence {
            workspace_id: "workspace".into(),
            session_id: "standalone_report".into(),
            runner_principal: "standalone".into(),
            runner_instance: "standalone".into(),
            channel_epoch: 1,
            host_instance_id: "host".into(),
            terminal_epoch: "terminal".into(),
        };
        let expected = ProviderConversationIdentity {
            provider_id: "codex".into(),
            conversation_id: "conversation-1".into(),
            previous_conversation_id: None,
            expected_fence: Some(fence.clone()),
        };
        let projection = ProviderConversationIdentityProjection {
            fence,
            revision: 1,
            observed_through_output_seq: 1,
            provider_id: "codex".into(),
            conversation_id: "conversation-1".into(),
            source: ProviderConversationIdentitySource::ProviderEvent,
        };
        let exact = AgentStateReportReceipt {
            request_id: "report-1".into(),
            outcome: HostAgentStateReportOutcome::NoOp,
            provider_conversation_identity: Some(Box::new(projection.clone())),
        };
        assert!(receipt_matches_fenced_identity(&exact, Some(&expected)));

        let mismatched = AgentStateReportReceipt {
            provider_conversation_identity: Some(Box::new(
                ProviderConversationIdentityProjection {
                    conversation_id: "conversation-2".into(),
                    ..projection.clone()
                },
            )),
            ..exact.clone()
        };
        assert!(!receipt_matches_fenced_identity(
            &mismatched,
            Some(&expected)
        ));
        let confirmed_revision = AgentStateReportReceipt {
            provider_conversation_identity: Some(Box::new(
                ProviderConversationIdentityProjection {
                    revision: 2,
                    ..projection
                },
            )),
            ..exact
        };
        assert!(receipt_matches_fenced_identity(
            &confirmed_revision,
            Some(&expected)
        ));
        let exited = AgentStateReportReceipt {
            request_id: "report-1".into(),
            outcome: HostAgentStateReportOutcome::DroppedExited,
            provider_conversation_identity: None,
        };
        assert!(receipt_matches_fenced_identity(&exited, Some(&expected)));
    }
}
