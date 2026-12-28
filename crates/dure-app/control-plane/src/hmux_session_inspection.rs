use crate::first_prompt::FirstPrompt;
use hmux_client::ManagedStopQuiescenceFence;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default)]
enum SemanticIdleAge {
    #[default]
    Unavailable,
    Observed(Duration),
    Invalid,
}

impl<'de> Deserialize<'de> for SemanticIdleAge {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Optional policy evidence cannot invalidate the core descriptor used
        // by resume/rehost. Only the idle consumer rejects malformed metadata.
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Null => Self::Unavailable,
            serde_json::Value::String(value) => canonical_u64(&value)
                .map(|age| Self::Observed(Duration::from_millis(age)))
                .unwrap_or(Self::Invalid),
            _ => Self::Invalid,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HmuxSessionInspectionFailure {
    AuthorityStale,
    RuntimeIdentityChanged,
    DescriptorUnavailable,
    /// Hmux got no answer from the Host in time, as on a busy computer: its
    /// process was not shown to be gone.
    DescriptorUnprobed,
    DescriptorTimeout,
    DescriptorMalformed,
    DescriptorMismatch,
    AgentRuntimeStateMismatch,
    ProviderConversationIdentityMismatch,
}

impl HmuxSessionInspectionFailure {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::AuthorityStale => "agent_runtime_native_authority_stale",
            Self::RuntimeIdentityChanged => "hmux_runtime_identity_changed",
            Self::DescriptorUnavailable | Self::DescriptorUnprobed => "hmux_descriptor_unavailable",
            Self::DescriptorTimeout => "hmux_descriptor_timeout",
            Self::DescriptorMalformed => "hmux_descriptor_malformed",
            Self::DescriptorMismatch => "hmux_descriptor_mismatch",
            Self::AgentRuntimeStateMismatch => "hmux_agent_runtime_state_mismatch",
            Self::ProviderConversationIdentityMismatch => {
                "hmux_provider_conversation_identity_mismatch"
            }
        }
    }

    pub(crate) fn proves_identity_mismatch(self) -> bool {
        matches!(
            self,
            Self::AuthorityStale
                | Self::DescriptorMalformed
                | Self::DescriptorMismatch
                | Self::AgentRuntimeStateMismatch
                | Self::ProviderConversationIdentityMismatch
        )
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct HmuxSessionInspection {
    pub(crate) schema_version: u16,
    pub(crate) session_id: String,
    pub(crate) workspace_id: String,
    pub(crate) session_class: String,
    pub(crate) lifecycle: String,
    pub(crate) provider_id: String,
    pub(crate) runner_principal: String,
    pub(crate) runner_instance: String,
    pub(crate) channel_epoch: String,
    pub(crate) host_instance_id: String,
    #[serde(default)]
    pub(crate) host_build_version: String,
    pub(crate) terminal_epoch: String,
    #[serde(default)]
    pub(crate) output_seq: String,
    /// When the Host created this session, on the wall clock provider
    /// records use. Its provider process started no earlier.
    #[serde(default)]
    created_unix_ms: Option<String>,
    pub(crate) health: String,
    pub(crate) failure: Option<dure_hub_protocol::catalog::SessionFailureSummary>,
    #[serde(default, rename = "workingDirectory")]
    pub(crate) working_directory: Option<hmux_session_protocol::WorkingDirectoryProjection>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(rename = "agentRuntimeState")]
    pub(crate) agent_runtime_state: Option<AgentRuntimeState>,
    #[serde(rename = "controllerInputPending")]
    pub(crate) controller_input_pending: Option<bool>,
    #[serde(default, rename = "semanticIdleMs")]
    semantic_idle_age: SemanticIdleAge,
    #[serde(rename = "providerConversationIdentity")]
    pub(crate) provider_conversation_identity: Option<ProviderConversationIdentity>,
    #[serde(default)]
    provider_process: Option<ProviderProcess>,
    #[serde(default, rename = "exitReason")]
    exit_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct ProviderProcess {
    process_id: u32,
}

impl HmuxSessionInspection {
    /// The process this session's Host runs the provider in, while it runs.
    pub(crate) fn live_provider_process(&self) -> Option<u32> {
        self.provider_process
            .as_ref()
            .filter(|_| !self.is_exited_exact())
            .map(|process| process.process_id)
    }

    /// Every public managed Host publishes its semantic idle age: the managed
    /// class implies `semantic_idle_observation_v1` (`IMPLIED_CAPABILITIES_V1`).
    pub(crate) fn semantic_idle_age(&self) -> Result<Duration, &'static str> {
        // Idle is quiescence only: a settled turn failure may admit a stop,
        // but it is never idle time that hibernation can spend.
        if !self.is_agent_quiescent() {
            return Err("hmux_agent_runtime_not_quiescent");
        }
        self.managed_stop_quiescence_fence()?;
        match self.semantic_idle_age {
            SemanticIdleAge::Observed(age) if self.controller_input_pending == Some(false) => {
                Ok(age)
            }
            _ => Err("hmux_semantic_idle_observation_unavailable"),
        }
    }

    pub(crate) fn created_unix_ms(&self) -> Option<u64> {
        self.created_unix_ms.as_deref().and_then(canonical_u64)
    }

    pub(crate) fn turn_completed_count(&self) -> Option<u64> {
        self.agent_runtime_state
            .as_ref()
            .map(AgentRuntimeState::turn_completed_count)
    }

    /// Whether the provider itself has reported its state from this process,
    /// as a turn's start or end does, rather than the Host inferring it.
    pub(crate) fn provider_reported(&self) -> bool {
        self.agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.source.as_deref() == Some("provider_event"))
    }

    /// Whether the Host shows nothing said here yet: no conversation and no
    /// finished turn.
    pub(crate) fn before_first_turn(&self) -> bool {
        self.provider_conversation_identity.is_none() && self.turn_completed_count() == Some(0)
    }

    /// Whether this ended session's record shows that nothing was ever said in
    /// it: its Host wrote the exit itself and had heard of no conversation. A
    /// Host found dead left no word of one. A conversation only the launch
    /// named may have had messages before that launch.
    pub(crate) fn nothing_was_said(&self) -> bool {
        self.provider_conversation_identity.is_none()
            && self
                .exit_reason
                .as_deref()
                .is_some_and(|reason| !reason.starts_with("abandoned_"))
    }

    /// Why a restart can't start this source fresh, beyond a turn or a
    /// conversation, or `None` when its Host can say there is nothing more to
    /// lose. Only the provider's own reports count its turns, so a provider
    /// that never reported from this process can't show none ran, and the
    /// first prompt a Host holds for a start no report confirmed waits there
    /// unseen. Typed text left unsent is lost with the session too. A Host
    /// that can't say keeps the source (#2821).
    pub(crate) fn fresh_start_refusal(&self) -> Option<AgentBusyReason> {
        match self.controller_input_pending {
            Some(true) => Some(AgentBusyReason::InputPending),
            Some(false) if self.provider_reported() => None,
            _ => Some(AgentBusyReason::StateUnavailable),
        }
    }

    /// The Host's count of the changes to what it publishes about the agent.
    pub(crate) fn runtime_revision(&self) -> Option<&str> {
        self.agent_runtime_state
            .as_ref()
            .map(|state| state.revision())
    }

    /// The Host's ID for the pending question, approval or error. A new
    /// request gets a new ID, even within one turn.
    pub(crate) fn attention_id(&self) -> Option<&str> {
        self.agent_runtime_state.as_ref()?.attention_id.as_deref()
    }

    /// When the pending question, approval or error began, where the Host
    /// says it.
    pub(crate) fn attention_since_unix_ms(&self) -> Option<u64> {
        self.agent_runtime_state.as_ref()?.attention_since_unix_ms
    }

    /// Whether the provider is stopped at its sign-in now, whatever else is
    /// pending. Senders whose prompts wait are told so.
    pub(crate) fn is_signed_out(&self) -> bool {
        self.agent_runtime_state
            .as_ref()
            .is_some_and(AgentRuntimeState::is_signed_out)
    }

    /// Why the Host itself waits on the person, when no provider asked: a
    /// dialog the program shows in its terminal, or prompts the person's
    /// unsent text holds. Either is resolved in that terminal, and prompts
    /// wait until it is. A reason this backend does not know reads as none,
    /// a plain input wait.
    pub(crate) fn host_input_reason(&self) -> Option<hmux_session_protocol::AgentInputReason> {
        let state = self.agent_runtime_state.as_ref()?;
        if state.attention != AgentRuntimeAttention::InputRequired {
            return None;
        }
        let token = serde_json::Value::String(state.input_reason.clone()?);
        serde_json::from_value(token)
            .ok()
            .filter(|reason| *reason != hmux_session_protocol::AgentInputReason::Unknown)
    }

    /// See [`AgentRuntimeState::working_turn`].
    pub(crate) fn working_turn(&self) -> Option<u64> {
        self.agent_runtime_state.as_ref()?.working_turn()
    }

    /// See [`AgentRuntimeState::terminal_dialog`].
    pub(crate) fn terminal_dialog(&self) -> Option<&str> {
        self.agent_runtime_state.as_ref()?.terminal_dialog()
    }

    /// Whether a running provider does nothing until a person answers it in
    /// its terminal. A missing sign-in is not such a wait: recovery can move
    /// the conversation to another account instead.
    pub(crate) fn awaits_person(&self) -> bool {
        self.agent_runtime_state.as_ref().is_some_and(|state| {
            state.lifecycle == AgentRuntimeLifecycle::Running
                && state.attention == AgentRuntimeAttention::InputRequired
                && !state.is_signed_out()
        })
    }

    pub(crate) fn is_agent_working(&self) -> bool {
        self.agent_runtime_state.as_ref().is_some_and(|state| {
            state.lifecycle == AgentRuntimeLifecycle::Running
                && state.activity == AgentRuntimeActivity::Working
        })
    }

    pub(crate) fn has_background_work(&self) -> bool {
        self.agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.background_work)
    }

    pub(crate) fn is_agent_quiescent(&self) -> bool {
        self.agent_runtime_state.as_ref().is_some_and(|state| {
            state.lifecycle == AgentRuntimeLifecycle::Running
                && state.compacting_since_unix_ms.is_none()
                && state.activity == AgentRuntimeActivity::Waiting
                && state.attention == AgentRuntimeAttention::None
                && state.attention_id.is_none()
                && !state.background_work
        })
    }

    /// Whether the provider's turn is over with nothing running and nothing
    /// asked: idle, or with only prompts it scheduled to run later, which the
    /// Host publishes as background work of a working provider.
    pub(crate) fn is_agent_at_rest(&self) -> bool {
        self.is_agent_quiescent() || self.only_scheduled_work() == Some(true)
    }

    fn supports(&self, capability: &str) -> bool {
        let session_class = if self.session_class == "managed" {
            hmux_session_protocol::discovery::SessionClass::Managed
        } else {
            hmux_session_protocol::discovery::SessionClass::Standalone
        };
        hmux_session_protocol::lists_capability(session_class, &self.capabilities, capability)
    }

    /// The provider's turn settled on an error nobody has answered, whether
    /// or not its reporter named why: the prompt waits on that error with no
    /// background work, and no typed input is pending. Nothing runs and
    /// nothing more is coming until someone sends input.
    fn settled_error_state(&self) -> Option<&AgentRuntimeState> {
        if self.controller_input_pending != Some(false) {
            return None;
        }
        self.agent_runtime_state.as_ref().filter(|state| {
            state.lifecycle == AgentRuntimeLifecycle::Running
                && state.activity == AgentRuntimeActivity::Waiting
                && state.attention == AgentRuntimeAttention::Error
                && state.attention_id.is_some()
                && !state.background_work
        })
    }

    /// The provider's turn settled on an error, whether or not its reporter
    /// named why, and no typed input is pending: not a sign-in.
    pub(crate) fn is_settled_on_error(&self) -> bool {
        self.settled_error_state().is_some()
    }

    /// The provider's turn settled on an error whose reporter named no
    /// reason the Host knows, such as agy's (#1925), and no typed input is
    /// pending. Only another fact, such as the login's usage reading, can say
    /// why.
    pub(crate) fn settled_untyped_error(&self) -> bool {
        self.settled_error_state()
            .is_some_and(AgentRuntimeState::is_untyped_error)
    }

    /// Why the provider's turn cannot go on, when it settled on an error
    /// whose typed reason the Host negotiated or stopped at a sign-in the
    /// Host negotiated, and no typed input is pending. Recovery acts on that
    /// reason, and the Host admits a fenced stop there.
    pub(crate) fn settled_turn_failure(&self) -> Option<dure_app::AgentTurnFailureReasonV1> {
        if self.controller_input_pending != Some(false) {
            return None;
        }
        let (reason, capability) = self.agent_runtime_state.as_ref()?.settled_reason()?;
        self.supports(capability).then_some(reason)
    }

    /// The failure the provider's last turn stopped on, with its reason where
    /// the reporter named one this build knows.
    pub(crate) fn last_turn_failure(&self) -> Option<dure_app::AgentRestAfterFailureV1> {
        let state = self.agent_runtime_state.as_ref()?;
        (state.attention == AgentRuntimeAttention::Error).then(|| {
            dure_app::AgentRestAfterFailureV1 {
                reason: state.turn_failure(),
            }
        })
    }

    /// Whether a managed stop that preserves the conversation may end the
    /// provider here: it is idle, its turn settled on an error, or it is
    /// stopped at its sign-in, so a fenced stop ends it without losing work.
    /// A Host admits that stop at any settled error only when it says so; an
    /// older Host only at a typed failure. Typed input that was not sent is
    /// work a stop would lose, so it is no boundary either, as for the Host's
    /// own boundary and the stop fence (`managed_stop_fence`): a transition
    /// refuses it up front as `controller_input_pending` instead of a
    /// reasonless retained source (#2694). Consumers that need an idle
    /// provider, such as child results, use [`Self::is_agent_quiescent`].
    pub(crate) fn is_stop_boundary(&self) -> bool {
        self.controller_input_pending != Some(true) && self.is_stop_boundary_state()
    }

    /// Whether the provider's own turn is over with no open attention or
    /// unsent typed input, and only background work it started keeps the
    /// session busy. A restart that explicitly accepts stopping background
    /// work (`stop_background_work`) admits a stop here, while still refusing
    /// an active foreground turn, open attention, or unsent typed text.
    pub(crate) fn is_settled_with_background_work(&self) -> bool {
        self.lifecycle == "ready"
            && self.health == "healthy"
            && self.controller_input_pending != Some(true)
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.lifecycle == AgentRuntimeLifecycle::Running
                    && state.background_work
                    && state.attention == AgentRuntimeAttention::None
                    && state.attention_id.is_none()
            })
    }

    /// Why this observation cannot be stopped even by a restart that accepts
    /// ending background work: unsent typed text beside background work names
    /// `InputPending` rather than `BackgroundWork`, since background work is
    /// not what refused the restart.
    pub(crate) fn busy_reason_stopping_background_work(&self) -> AgentBusyReason {
        if self.controller_input_pending == Some(true)
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.lifecycle == AgentRuntimeLifecycle::Running
                    && state.background_work
                    && state.attention == AgentRuntimeAttention::None
                    && state.attention_id.is_none()
            })
        {
            return AgentBusyReason::InputPending;
        }
        self.busy_reason()
    }

    /// The provider's state at a stop boundary, before typed input is asked
    /// about: the stop fence names that input itself, after this, so its
    /// refusals keep their order.
    fn is_stop_boundary_state(&self) -> bool {
        self.is_agent_quiescent()
            || self.settled_turn_failure().is_some()
            || (self
                .supports(hmux_session_protocol::MANAGED_PROVIDER_SETTLED_ERROR_STOP_CAPABILITY)
                && self.settled_error_state().is_some())
    }

    /// The Host also raises `input_required` for unsent input that holds the
    /// agent's messages. Nothing asks for an answer there.
    fn holds_messages(&self) -> bool {
        self.host_input_reason() == Some(hmux_session_protocol::AgentInputReason::HeldPrompts)
    }

    /// Whether the terminal holds text its person typed and did not send.
    pub(crate) fn holds_unsent_text(&self) -> bool {
        self.holds_messages() || self.controller_input_pending == Some(true)
    }

    /// Names the Host evidence that keeps this observation from being an idle
    /// boundary, so an idle-only refusal can say what to wait for.
    pub(crate) fn busy_reason(&self) -> AgentBusyReason {
        let Some(state) = self.agent_runtime_state.as_ref() else {
            return AgentBusyReason::StateUnavailable;
        };
        match state.lifecycle {
            AgentRuntimeLifecycle::Starting => return AgentBusyReason::Starting,
            AgentRuntimeLifecycle::Exited => return AgentBusyReason::StateUnavailable,
            AgentRuntimeLifecycle::Running => {}
        }
        let holds_messages = self.holds_messages();
        let input_pending = self.holds_unsent_text();
        // Scheduled prompts alone do not hold a requested restart, so unsent
        // text beside them is what does.
        if input_pending && state.is_settled_with_scheduled_work() {
            return AgentBusyReason::InputPending;
        }
        AgentActivityEvidence {
            attention_required: state.attention != AgentRuntimeAttention::None && !holds_messages,
            background_work: Some(state.background_work),
            working: state.activity == AgentRuntimeActivity::Working
                || state.compacting_since_unix_ms.is_some(),
            input_pending,
        }
        .busy_reason()
        .unwrap_or(AgentBusyReason::StateUnavailable)
    }

    pub(crate) fn is_exited_exact(&self) -> bool {
        self.lifecycle == "exited" && self.health == "exited"
    }

    /// What this Host says became of the first prompt of the start that ran in
    /// `terminal_epoch`. A session that runs another terminal by now, or whose
    /// Host has stopped, can't say.
    pub(crate) fn first_prompt(&self, terminal_epoch: &str) -> FirstPrompt {
        if self.terminal_epoch != terminal_epoch {
            return FirstPrompt::Unknown;
        }
        match &self.agent_runtime_state {
            Some(state) if state.terminal_epoch == terminal_epoch => {
                FirstPrompt::of(state.fresh_prompt.as_ref())
            }
            None if self.is_exited_exact() => FirstPrompt::Unknown,
            _ => FirstPrompt::NotSaid,
        }
    }

    /// The account's usage or rate limit the provider's turn settled on, as
    /// the Host typed it, with or without work the turn left or unsent input
    /// beside it: unlike `settled_turn_failure`, which those keep from being
    /// a stop boundary. Nothing the provider runs goes on until the limit
    /// resets (#2662). A Host stops reporting the prompts the provider
    /// scheduled to run later once a turn settles there (measured on 0.2.142,
    /// #2694), so whether a wakeup is still pending can't be told.
    pub(crate) fn limit_failure(&self) -> Option<dure_app::AgentTurnFailureReasonV1> {
        self.agent_runtime_state
            .as_ref()
            .and_then(AgentRuntimeState::limit_failure)
    }

    pub(crate) fn managed_stop_quiescence_fence(
        &self,
    ) -> Result<ManagedStopQuiescenceFence, &'static str> {
        // The fence names typed input itself, after the provider's state.
        self.managed_stop_fence(|_| self.is_stop_boundary_state())
    }

    /// Whether only prompts the provider scheduled to run later keep it busy,
    /// from a Host that can say so.
    pub(crate) fn only_scheduled_work(&self) -> Option<bool> {
        self.supports(hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY)
            .then(|| {
                self.agent_runtime_state
                    .as_ref()
                    .is_some_and(AgentRuntimeState::is_settled_with_scheduled_work)
            })
    }

    /// The fence for a stop that ends a provider holding only prompts it
    /// scheduled to run later: the provider itself said that nothing runs, and
    /// the Host admits the stop at this exact observation. Whether to end it
    /// there is the caller's decision.
    pub(crate) fn managed_stop_scheduled_work_fence(
        &self,
    ) -> Result<ManagedStopQuiescenceFence, &'static str> {
        if !self.supports(hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY) {
            return Err("hmux_scheduled_work_stop_unavailable");
        }
        self.managed_stop_fence(AgentRuntimeState::is_settled_with_scheduled_work)
            .map(ManagedStopQuiescenceFence::ending_scheduled_work)
    }

    fn managed_stop_fence(
        &self,
        admits: impl FnOnce(&AgentRuntimeState) -> bool,
    ) -> Result<ManagedStopQuiescenceFence, &'static str> {
        let state = self
            .agent_runtime_state
            .as_ref()
            .filter(|_| self.lifecycle == "ready" && self.health == "healthy")
            .filter(|state| admits(state))
            .ok_or("hmux_agent_runtime_not_quiescent")?;
        // This is the Host's existing input protection, not inferred activity.
        // An older Host leaves it unknown and retains its exact stop fence;
        // missing inspection evidence never becomes an invented `false`.
        if self.controller_input_pending == Some(true) {
            return Err("hmux_controller_input_pending");
        }
        ManagedStopQuiescenceFence::new(
            state.terminal_epoch.clone(),
            canonical_positive_u64(&state.revision).ok_or("hmux_agent_runtime_state_mismatch")?,
            canonical_u64(&self.output_seq).ok_or("hmux_agent_runtime_state_mismatch")?,
        )
        .map_err(|_| "hmux_agent_runtime_state_mismatch")
    }
}

/// Why an exact observation is not idle. Codes are the `reasonCode` of an
/// `agent_runtime_source_busy` refusal, and of an
/// `agent_runtime_source_retained` one whose stop found the session busy;
/// clients own the guidance they show. They read the list in
/// `cli/lib/contracts/agent-busy-reasons.mjs`, which a test keeps equal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AgentBusyReason {
    /// No usable provider report: none yet, or one that cannot fence a stop.
    StateUnavailable,
    Starting,
    /// The provider reports work. Reporters without the background-work fact
    /// also report background work that outlived a turn this way.
    Working,
    /// The turn ended, but background work the provider started is running.
    BackgroundWork,
    /// The provider waits for an approval, an answer or error handling.
    AttentionRequired,
    /// The Host holds typed input that was not submitted.
    InputPending,
    /// The source changed after the caller's exact idle observation.
    ObservationChanged,
}

/// What a live provider reports doing, from either runtime mode's Host. One
/// precedence names why it is not idle, so a Terminal and a Chat session
/// refuse the same idle-only transition with the same reason.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct AgentActivityEvidence {
    pub(crate) attention_required: bool,
    /// Whether the turn ended while work the provider started is still
    /// running. `None` when the provider doesn't report it, which says
    /// nothing either way.
    pub(crate) background_work: Option<bool>,
    pub(crate) working: bool,
    pub(crate) input_pending: bool,
}

impl AgentActivityEvidence {
    /// `None` when nothing reported keeps the provider from being idle.
    pub(crate) fn busy_reason(self) -> Option<AgentBusyReason> {
        if self.attention_required {
            Some(AgentBusyReason::AttentionRequired)
        } else if self.background_work == Some(true) {
            Some(AgentBusyReason::BackgroundWork)
        } else if self.working {
            Some(AgentBusyReason::Working)
        } else if self.input_pending {
            Some(AgentBusyReason::InputPending)
        } else {
            None
        }
    }
}

impl AgentBusyReason {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::StateUnavailable => "agent_state_unavailable",
            Self::Starting => "agent_starting",
            Self::Working => "agent_working",
            Self::BackgroundWork => "agent_background_work",
            Self::AttentionRequired => "agent_attention_required",
            Self::InputPending => "controller_input_pending",
            Self::ObservationChanged => "agent_observation_changed",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgentRuntimeLifecycle {
    Starting,
    Running,
    Exited,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgentRuntimeActivity {
    Working,
    Waiting,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgentRuntimeAttention {
    None,
    InputRequired,
    ApprovalRequired,
    Error,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AgentRuntimeState {
    terminal_epoch: String,
    revision: String,
    observed_through_output_seq: String,
    #[serde(default = "zero_u64_string")]
    turn_completed_count: String,
    /// Who the Host learned this state from, as its token: `provider_event`
    /// is the provider's own report from this process. Kept as a token like
    /// `turn_failure`, so a source this backend does not know reads as none.
    #[serde(default)]
    source: Option<String>,
    pub(crate) lifecycle: AgentRuntimeLifecycle,
    pub(crate) activity: AgentRuntimeActivity,
    pub(crate) attention: AgentRuntimeAttention,
    attention_id: Option<String>,
    /// When that attention began, on its Host's clock in Unix milliseconds.
    /// Older Hosts never say it.
    #[serde(default)]
    attention_since_unix_ms: Option<u64>,
    /// A manual compaction can hold the session between turns.
    compacting_since_unix_ms: Option<u64>,
    /// Projected beside `working` by Hosts that negotiate background work:
    /// the turn ended while work the provider started is still running.
    #[serde(default)]
    background_work: bool,
    /// Beside `background_work`: nothing runs, and only prompts the provider
    /// scheduled to run later are pending. Older Hosts never say so.
    #[serde(default)]
    scheduled_only: bool,
    /// Why the turn ended on an API error, beside `error`, from Hosts that
    /// negotiate turn failures. Kept as its token so a reason this backend
    /// does not know reads as none instead of an unreadable descriptor.
    #[serde(default)]
    turn_failure: Option<String>,
    /// The gate the provider is stopped at, beside `input_required`, from
    /// Hosts that negotiate the sign-in gate. Kept as its token like
    /// `turn_failure`.
    #[serde(default)]
    startup_gate: Option<String>,
    /// Why the Host itself reports `input_required` when no provider report
    /// asked for input, such as a dialog the program shows in its terminal.
    /// Kept as its token like `turn_failure`, so a reason this backend does
    /// not know reads as a plain input wait.
    #[serde(default)]
    input_reason: Option<String>,
    /// What became of the first prompt the Host was given to hold, for this
    /// terminal. Anything this backend can't read is left out, never an
    /// unreadable descriptor. Older Hosts never say it.
    #[serde(default, deserialize_with = "readable_fresh_prompt")]
    fresh_prompt: Option<hmux_session_protocol::FreshPromptProjection>,
}

fn readable_fresh_prompt<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<hmux_session_protocol::FreshPromptProjection>, D::Error> {
    serde_json::Value::deserialize(value).map(|value| serde_json::from_value(value).ok())
}

impl AgentRuntimeState {
    /// Whether this state is one the Host of `terminal_epoch` may publish:
    /// its own generation, canonical counts, and an attention ID exactly
    /// while attention is open.
    pub(crate) fn is_well_formed(&self, terminal_epoch: &str) -> bool {
        self.terminal_epoch == terminal_epoch
            && canonical_positive_u64(&self.revision).is_some()
            && canonical_u64(&self.turn_completed_count).is_some()
            && canonical_u64(&self.observed_through_output_seq).is_some()
            && match self.attention {
                AgentRuntimeAttention::None => self.attention_id.is_none(),
                _ => self.attention_id.as_deref().is_some_and(valid_token),
            }
    }

    fn turn_completed_count(&self) -> u64 {
        canonical_u64(&self.turn_completed_count)
            .expect("validated Hmux runtime state must retain a canonical completion count")
    }

    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    pub(crate) fn attention_id(&self) -> Option<&str> {
        self.attention_id.as_deref()
    }

    /// Whether the provider's own foreground turn is running, rather than only
    /// background work left beside a ready prompt (`hostTurnRuns`,
    /// `row_state::turn_runs`).
    pub(crate) fn is_turn_running(&self) -> bool {
        self.activity == AgentRuntimeActivity::Working && !self.background_work
    }

    /// Whether this Host reading shows the session resting at its prompt and
    /// ready to accept a queued inbox wake (#2410): running, prompt accepting
    /// input (either waiting or resting beside background work after an ended
    /// turn, matching `runtime_agent_prompt_admission`), and neither awaiting
    /// a person's input nor stopped at a usage/rate limit.
    pub(crate) fn ready_for_wake(&self, terminal_epoch: &str) -> bool {
        self.is_well_formed(terminal_epoch)
            && self.lifecycle == AgentRuntimeLifecycle::Running
            && (self.activity == AgentRuntimeActivity::Waiting || self.background_work)
            && match self.attention {
                AgentRuntimeAttention::None => true,
                AgentRuntimeAttention::Error => self.limit_failure().is_none(),
                AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired => {
                    false
                }
            }
    }

    /// Whether this Host reading may show the Agent at rest (#3902): its
    /// turn is over, nothing it started still runs but prompts it scheduled
    /// for later, and it asks nothing. A turn that ended on an error rests
    /// too, and one that ended on its account's limit whatever it left
    /// running, which a change to another account goes over (#2662). Only
    /// when to look: the change's admission reads the session itself.
    pub(crate) fn may_be_at_rest(&self, terminal_epoch: &str) -> bool {
        let asks_nothing = matches!(
            self.attention,
            AgentRuntimeAttention::None | AgentRuntimeAttention::Error
        );
        self.is_well_formed(terminal_epoch)
            && self.lifecycle == AgentRuntimeLifecycle::Running
            && self.compacting_since_unix_ms.is_none()
            && ((self.activity == AgentRuntimeActivity::Waiting
                && !self.background_work
                && asks_nothing)
                || self.is_settled_with_scheduled_work()
                || self.limit_failure().is_some())
    }

    /// The turn ended, nothing runs, and only prompts the provider scheduled
    /// keep the session busy: no attention is open.
    fn is_settled_with_scheduled_work(&self) -> bool {
        self.lifecycle == AgentRuntimeLifecycle::Running
            && self.background_work
            && self.scheduled_only
            && self.attention == AgentRuntimeAttention::None
            && self.attention_id.is_none()
    }

    /// The typed failure the provider's turn ended on, while its prompt
    /// waits on that error, with or without work beside it.
    fn typed_turn_failure(&self) -> Option<dure_app::AgentTurnFailureReasonV1> {
        if self.lifecycle != AgentRuntimeLifecycle::Running
            || self.activity != AgentRuntimeActivity::Waiting
            || self.attention != AgentRuntimeAttention::Error
        {
            return None;
        }
        self.turn_failure()
    }

    /// The typed failure the turn ended on, when the account's limit caused it.
    pub(crate) fn limit_failure(&self) -> Option<dure_app::AgentTurnFailureReasonV1> {
        self.typed_turn_failure().filter(|reason| {
            reason.account_recovery_cause() == Some(dure_app::AccountRecoveryCauseV1::Limit)
        })
    }

    /// The provider is stopped at its sign-in, as a Host that projects the
    /// gate reports it: it runs nothing and takes no prompt until a person
    /// signs in or recovery moves the conversation to another account.
    fn is_signed_out(&self) -> bool {
        self.lifecycle == AgentRuntimeLifecycle::Running
            && self.attention == AgentRuntimeAttention::InputRequired
            && self.startup_gate.as_deref()
                == Some(hmux_session_protocol::AgentStartupGate::Login.as_str())
    }

    /// The turns completed before the one the running provider works on,
    /// with nothing open for a person and not only prompts it scheduled: a
    /// turn its limit stopped, after a dialog over it was closed, reads so
    /// too, as no hook ended it.
    pub(crate) fn working_turn(&self) -> Option<u64> {
        (self.lifecycle == AgentRuntimeLifecycle::Running
            && self.activity == AgentRuntimeActivity::Working
            && self.attention == AgentRuntimeAttention::None
            && !self.is_settled_with_scheduled_work())
        .then(|| canonical_u64(&self.turn_completed_count))
        .flatten()
    }

    /// The turns completed before the dialog the Host waits on, as
    /// [`AgentRuntimeState::terminal_dialog`] reads it.
    pub(crate) fn dialog_turn(&self) -> Option<u64> {
        self.terminal_dialog()
            .and_then(|_| canonical_u64(&self.turn_completed_count))
    }

    /// The attention of a dialog the running provider shows in its terminal,
    /// which the Host waits on though no hook asked: it knows dialogs only as
    /// such, so only another fact says what one is about.
    pub(crate) fn terminal_dialog(&self) -> Option<&str> {
        (self.lifecycle == AgentRuntimeLifecycle::Running
            && self.attention == AgentRuntimeAttention::InputRequired
            && self.input_reason.as_deref()
                == Some(hmux_session_protocol::AgentInputReason::TerminalDialog.as_str()))
        .then_some(self.attention_id.as_deref())
        .flatten()
    }

    /// The provider's turn settled on an error with no background work, and
    /// its reporter named no reason this backend knows (`turn_failure`).
    pub(crate) fn settled_untyped_error(&self) -> Option<&str> {
        (self.lifecycle == AgentRuntimeLifecycle::Running
            && self.activity == AgentRuntimeActivity::Waiting
            && self.attention == AgentRuntimeAttention::Error
            && !self.background_work
            && self.is_untyped_error())
        .then_some(self.attention_id.as_deref())
        .flatten()
    }

    fn is_untyped_error(&self) -> bool {
        self.turn_failure().is_none()
    }

    /// Why the provider's last turn failed, when its reporter named a reason
    /// this backend knows.
    pub(crate) fn turn_failure(&self) -> Option<dure_app::AgentTurnFailureReasonV1> {
        self.turn_failure
            .as_deref()
            .and_then(dure_app::AgentTurnFailureReasonV1::from_token)
    }

    /// Why the provider's turn cannot go on without someone, from the
    /// Host's typed facts alone, with the capability under which a Host
    /// reports that fact: a turn that settled on a typed failure, or a
    /// provider stopped at its sign-in. Terminal output never counts.
    pub(crate) fn settled_reason(
        &self,
    ) -> Option<(dure_app::AgentTurnFailureReasonV1, &'static str)> {
        if self.lifecycle != AgentRuntimeLifecycle::Running
            || self.activity != AgentRuntimeActivity::Waiting
            || self.attention_id.is_none()
            || self.background_work
        {
            return None;
        }
        match self.attention {
            AgentRuntimeAttention::Error => self.typed_turn_failure().map(|reason| {
                (
                    reason,
                    hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY,
                )
            }),
            AgentRuntimeAttention::InputRequired => self.is_signed_out().then_some((
                dure_app::AgentTurnFailureReasonV1::AuthenticationFailed,
                hmux_session_protocol::AGENT_RUNTIME_SIGN_IN_GATE_CAPABILITY,
            )),
            AgentRuntimeAttention::None | AgentRuntimeAttention::ApprovalRequired => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ProviderConversationIdentity {
    session_id: String,
    workspace_id: String,
    runner_principal: String,
    runner_instance: String,
    channel_epoch: String,
    host_instance_id: String,
    terminal_epoch: String,
    provider_id: String,
    pub(crate) conversation_id: String,
}

impl ProviderConversationIdentity {
    /// Whether this Host-reported conversation identity belongs to the exact
    /// native checkpoint generation `authority` and names a valid conversation
    /// token.
    pub(crate) fn matches_authority(
        &self,
        authority: &dure_app::AgentCheckpointBindingAuthorityV1,
    ) -> bool {
        self.session_id == authority.binding.session_id
            && self.workspace_id == authority.runtime_workspace_id
            && self.runner_principal == authority.runner_principal
            && self.runner_instance == authority.runner_instance
            && self.channel_epoch == authority.channel_epoch
            && self.host_instance_id == authority.host_instance_id
            && self.terminal_epoch == authority.terminal_epoch
            && valid_token(&self.conversation_id)
    }

    pub(crate) fn provider_id(&self) -> &str {
        &self.provider_id
    }
}

pub(crate) struct ExpectedHmuxSession<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) workspace_id: &'a str,
    pub(crate) runner_principal: &'a str,
    pub(crate) runner_instance: &'a str,
    pub(crate) channel_epoch: &'a str,
    pub(crate) host_instance_id: &'a str,
    pub(crate) terminal_epoch: &'a str,
}

pub(crate) fn parse_exact_hmux_session(
    source: &[u8],
    expected: &ExpectedHmuxSession<'_>,
) -> Result<HmuxSessionInspection, HmuxSessionInspectionFailure> {
    parse_exact_hmux_session_with_lifecycle(source, expected, false)
}

pub(crate) fn parse_exact_hmux_session_for_transition(
    source: &[u8],
    expected: &ExpectedHmuxSession<'_>,
) -> Result<HmuxSessionInspection, HmuxSessionInspectionFailure> {
    parse_exact_hmux_session_with_lifecycle(source, expected, true)
}

fn parse_exact_hmux_session_with_lifecycle(
    source: &[u8],
    expected: &ExpectedHmuxSession<'_>,
    allow_exited: bool,
) -> Result<HmuxSessionInspection, HmuxSessionInspectionFailure> {
    let session: HmuxSessionInspection = serde_json::from_slice(source)
        .map_err(|_| HmuxSessionInspectionFailure::DescriptorMalformed)?;
    let exact_lifecycle = (session.lifecycle == "ready" && session.health == "healthy")
        || (allow_exited && session.lifecycle == "exited" && session.health == "exited");
    if session.schema_version != 1
        || session.session_id != expected.session_id
        || session.workspace_id != expected.workspace_id
        || session.session_class != "managed"
        || session.runner_principal != expected.runner_principal
        || session.runner_instance != expected.runner_instance
        || session.channel_epoch != expected.channel_epoch
        || session.host_instance_id != expected.host_instance_id
        || session.terminal_epoch != expected.terminal_epoch
        || (allow_exited && canonical_u64(&session.output_seq).is_none())
    {
        return Err(HmuxSessionInspectionFailure::DescriptorMismatch);
    }
    if !exact_lifecycle {
        // A stale transport cannot prove that an in-flight stop retained its
        // provider. Keep observation failure separate from identity mismatch.
        return Err(if session.health == "unprobed" {
            HmuxSessionInspectionFailure::DescriptorUnprobed
        } else {
            HmuxSessionInspectionFailure::DescriptorUnavailable
        });
    }
    if session.agent_runtime_state.as_ref().is_some_and(|state| {
        let output_seq = canonical_u64(&session.output_seq);
        !state.is_well_formed(&session.terminal_epoch)
            || canonical_u64(&state.observed_through_output_seq)
                .zip(output_seq)
                .is_none_or(|(observed, output)| observed > output)
    }) {
        return Err(HmuxSessionInspectionFailure::AgentRuntimeStateMismatch);
    }
    if session
        .provider_conversation_identity
        .as_ref()
        .is_some_and(|identity| {
            identity.session_id != session.session_id
                || identity.workspace_id != session.workspace_id
                || identity.runner_principal != session.runner_principal
                || identity.runner_instance != session.runner_instance
                || identity.channel_epoch != session.channel_epoch
                || identity.host_instance_id != session.host_instance_id
                || identity.terminal_epoch != session.terminal_epoch
                || identity.provider_id != session.provider_id
                || !valid_token(&identity.conversation_id)
        })
    {
        return Err(HmuxSessionInspectionFailure::ProviderConversationIdentityMismatch);
    }
    Ok(session)
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-')
        })
}

fn canonical_u64(value: &str) -> Option<u64> {
    let parsed = value.parse::<u64>().ok()?;
    (parsed.to_string() == value).then_some(parsed)
}

fn canonical_positive_u64(value: &str) -> Option<u64> {
    canonical_u64(value).filter(|value| *value > 0)
}

fn zero_u64_string() -> String {
    "0".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every busy reason, in order. Adding a variant fails this match: chain
    /// it in before `None`, and the test below asks for its code in the list
    /// the CLI and the app read.
    fn next_busy_reason(reason: Option<AgentBusyReason>) -> Option<AgentBusyReason> {
        use AgentBusyReason::*;
        match reason {
            None => Some(StateUnavailable),
            Some(StateUnavailable) => Some(Starting),
            Some(Starting) => Some(Working),
            Some(Working) => Some(BackgroundWork),
            Some(BackgroundWork) => Some(AttentionRequired),
            Some(AttentionRequired) => Some(InputPending),
            Some(InputPending) => Some(ObservationChanged),
            Some(ObservationChanged) => None,
        }
    }

    #[test]
    fn busy_reason_codes_are_the_clients_list() {
        let module = include_str!("../../../../cli/lib/contracts/agent-busy-reasons.mjs");
        let list = module
            .split_once("AGENT_BUSY_REASONS = Object.freeze([")
            .and_then(|(_, rest)| rest.split_once("]);"))
            .expect("the list the CLI and the app read")
            .0;
        let listed: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
        let codes: Vec<&str> = std::iter::successors(next_busy_reason(None), |reason| {
            next_busy_reason(Some(*reason))
        })
        .map(AgentBusyReason::code)
        .collect();
        assert_eq!(codes, listed);
    }

    fn inspection() -> serde_json::Value {
        json!({
            "schema_version": 1,
            "session_id": "session-1",
            "workspace_id": "workspace-1",
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": "claude",
            "runner_principal": "runner-principal-1",
            "runner_instance": "runner-instance-1",
            "channel_epoch": "1",
            "host_instance_id": "host-instance-1",
            "terminal_epoch": "terminal-epoch-1",
            "output_seq": "9",
            "health": "healthy",
            "agentRuntimeState": {
                "terminal_epoch": "terminal-epoch-1",
                "revision": "3",
                "observed_through_output_seq": "9",
                "lifecycle": "running",
                "activity": "waiting",
                "attention": "none",
                "attention_id": null,
                "source": "provider_event",
                "turn_completed_count": "1"
            },
            "providerConversationIdentity": {
                "session_id": "session-1",
                "workspace_id": "workspace-1",
                "runner_principal": "runner-principal-1",
                "runner_instance": "runner-instance-1",
                "channel_epoch": "1",
                "host_instance_id": "host-instance-1",
                "terminal_epoch": "terminal-epoch-1",
                "revision": "1",
                "observed_through_output_seq": "9",
                "provider_id": "claude",
                "conversation_id": "conversation-1",
                "source": "provider_event"
            }
        })
    }

    fn expected() -> ExpectedHmuxSession<'static> {
        ExpectedHmuxSession {
            session_id: "session-1",
            workspace_id: "workspace-1",
            runner_principal: "runner-principal-1",
            runner_instance: "runner-instance-1",
            channel_epoch: "1",
            host_instance_id: "host-instance-1",
            terminal_epoch: "terminal-epoch-1",
        }
    }

    #[test]
    fn only_a_record_that_can_tell_shows_that_nothing_was_said() {
        let nothing_was_said = |named: bool, exit: Option<&str>| {
            let mut value = inspection();
            value["lifecycle"] = json!("exited");
            value["health"] = json!("exited");
            value["exitReason"] = json!(exit);
            if !named {
                value["providerConversationIdentity"] = serde_json::Value::Null;
            }
            serde_json::from_value::<HmuxSessionInspection>(value)
                .unwrap()
                .nothing_was_said()
        };
        assert!(nothing_was_said(false, Some("provider_exit")));
        assert!(!nothing_was_said(true, Some("provider_exit")));
        // Its Host died without a word, or the record doesn't say how it ended.
        assert!(!nothing_was_said(false, Some("abandoned_ready_generation")));
        assert!(!nothing_was_said(false, None));
    }

    #[test]
    fn what_became_of_a_first_prompt_is_read_of_its_own_terminal_only() {
        use hmux_session_protocol::FreshPromptLetGoReason::AgentExited;

        let of = |said: Option<serde_json::Value>, terminal_epoch: &str| {
            let mut value = inspection();
            if let Some(said) = said {
                value["agentRuntimeState"]["fresh_prompt"] = said;
            }
            let session: HmuxSessionInspection = serde_json::from_value(value).unwrap();
            // What it can't read of this costs nothing of the rest.
            assert!(session.provider_reported());
            session.first_prompt(terminal_epoch)
        };
        let gone = json!({"state": "let_go", "reason": "agent_exited"});
        let own = "terminal-epoch-1";
        assert_eq!(of(Some(gone.clone()), own), FirstPrompt::LetGo(AgentExited));
        assert_eq!(of(Some(gone), "terminal-epoch-2"), FirstPrompt::Unknown);
        // An older Host says nothing, and a newer one what this can't know.
        assert_eq!(of(None, own), FirstPrompt::NotSaid);
        for said in [
            json!(null),
            json!("held"),
            json!({"reason": "agent_exited"}),
            json!({"state": "handed_over"}),
            json!({"state": "let_go", "reason": "moon_phase"}),
        ] {
            assert_eq!(of(Some(said), own), FirstPrompt::NotSaid);
        }

        let mut stopped = inspection();
        stopped["lifecycle"] = json!("exited");
        stopped["health"] = json!("exited");
        stopped["agentRuntimeState"] = json!(null);
        let stopped: HmuxSessionInspection = serde_json::from_value(stopped).unwrap();
        assert_eq!(stopped.first_prompt(own), FirstPrompt::Unknown);
    }

    #[test]
    fn only_the_providers_own_report_counts_as_reported() {
        let parsed = |value: serde_json::Value| {
            serde_json::from_value::<HmuxSessionInspection>(value).unwrap()
        };
        assert!(parsed(inspection()).provider_reported());
        let mut inferred = inspection();
        inferred["agentRuntimeState"]["source"] = json!("process_lifecycle");
        assert!(!parsed(inferred).provider_reported());
        let mut unknown = inspection();
        unknown["agentRuntimeState"]["source"] = json!("a_later_source");
        assert!(!parsed(unknown).provider_reported());
        let mut none = inspection();
        none["agentRuntimeState"] = json!(null);
        assert!(!parsed(none).provider_reported());
    }

    /// A fresh start needs the provider's own report and the Host's word that
    /// nothing typed waits; anything less keeps the source (#2821).
    #[test]
    fn a_fresh_start_needs_the_providers_report_and_nothing_typed() {
        let mut fresh = inspection();
        fresh["controllerInputPending"] = json!(false);
        fresh
            .as_object_mut()
            .unwrap()
            .remove("providerConversationIdentity");
        fresh["agentRuntimeState"]
            .as_object_mut()
            .unwrap()
            .remove("turn_completed_count");
        let parsed = |value: &serde_json::Value| {
            serde_json::from_value::<HmuxSessionInspection>(value.clone()).unwrap()
        };
        assert!(parsed(&fresh).before_first_turn());
        assert_eq!(parsed(&fresh).fresh_start_refusal(), None);

        let mut answered = fresh.clone();
        answered["agentRuntimeState"]["turn_completed_count"] = json!("1");
        assert!(!parsed(&answered).before_first_turn());
        let mut resumed = fresh.clone();
        resumed["providerConversationIdentity"] =
            inspection()["providerConversationIdentity"].clone();
        assert!(!parsed(&resumed).before_first_turn());

        let mut typed = fresh.clone();
        typed["controllerInputPending"] = json!(true);
        assert_eq!(
            parsed(&typed).fresh_start_refusal(),
            Some(AgentBusyReason::InputPending)
        );
        let mut unknown = fresh.clone();
        unknown
            .as_object_mut()
            .unwrap()
            .remove("controllerInputPending");
        let mut inferred = fresh.clone();
        inferred["agentRuntimeState"]["source"] = json!("process_lifecycle");
        for cannot_say in [unknown, inferred] {
            assert_eq!(
                parsed(&cannot_say).fresh_start_refusal(),
                Some(AgentBusyReason::StateUnavailable),
                "{cannot_say}"
            );
        }
    }

    #[test]
    fn compaction_refuses_the_stop_fence_for_switch_when_idle_and_the_rest_clock() {
        let mut observed = inspection();
        observed["controllerInputPending"] = json!(false);
        observed["semanticIdleMs"] = json!("1000");
        let read = |value: &serde_json::Value| {
            parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
        };
        let idle = read(&observed);
        assert!(idle.is_agent_quiescent());
        assert!(idle.managed_stop_quiescence_fence().is_ok());
        assert_eq!(idle.semantic_idle_age(), Ok(Duration::from_secs(1)));
        observed["agentRuntimeState"]["compacting_since_unix_ms"] = json!(123);
        for activity in ["waiting", "working"] {
            observed["agentRuntimeState"]["activity"] = json!(activity);
            let busy = read(&observed);
            assert!(!busy.is_agent_quiescent());
            assert!(!busy.is_stop_boundary());
            assert!(!busy.is_agent_at_rest());
            let runtime = busy.agent_runtime_state.as_ref().unwrap();
            assert!(!runtime.may_be_at_rest(&runtime.terminal_epoch));
            assert_eq!(busy.busy_reason(), AgentBusyReason::Working);
            assert_eq!(
                busy.managed_stop_quiescence_fence().unwrap_err(),
                "hmux_agent_runtime_not_quiescent"
            );
            assert!(busy.semantic_idle_age().is_err());
        }
    }

    /// The managed class implies semantic idle observation, so a managed
    /// inspection that lists no capability still reads its idle age, and a
    /// malformed age refuses without breaking ordinary inspection.
    #[test]
    fn semantic_idle_age_is_read_from_every_managed_host_without_breaking_ordinary_inspection() {
        for value in [
            json!(null),
            json!(1),
            json!(true),
            json!({}),
            json!("01"),
            json!("-1"),
            json!("18446744073709551616"),
            json!("1000 "),
        ] {
            let mut observed = inspection();
            observed["semanticIdleMs"] = value.clone();
            observed["controllerInputPending"] = json!(false);
            let parsed =
                parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected())
                    .unwrap();
            assert!(parsed.is_agent_quiescent());
            assert!(parsed.managed_stop_quiescence_fence().is_ok());
            assert_eq!(
                parsed.semantic_idle_age(),
                Err("hmux_semantic_idle_observation_unavailable")
            );
        }
        let mut observed = inspection();
        observed["controllerInputPending"] = json!(false);
        let parse = |value: &serde_json::Value| {
            parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
        };
        assert_eq!(
            parse(&observed).semantic_idle_age(),
            Err("hmux_semantic_idle_observation_unavailable")
        );
        for age in [0, 86_400_000, u64::MAX] {
            observed["semanticIdleMs"] = json!(age.to_string());
            assert_eq!(
                parse(&observed).semantic_idle_age(),
                Ok(Duration::from_millis(age))
            );
        }
        observed["controllerInputPending"] = json!(null);
        assert_eq!(
            parse(&observed).semantic_idle_age(),
            Err("hmux_semantic_idle_observation_unavailable")
        );
        observed["controllerInputPending"] = json!(true);
        assert_eq!(
            parse(&observed).semantic_idle_age(),
            Err("hmux_controller_input_pending")
        );
        observed["controllerInputPending"] = json!(false);
        observed["agentRuntimeState"]["activity"] = json!("working");
        assert_eq!(
            parse(&observed).semantic_idle_age(),
            Err("hmux_agent_runtime_not_quiescent")
        );
    }

    /// At a limit the Host may report the turn's failure with or without the
    /// work beside it; either way the limit is what is named. Other failures,
    /// and a limit the Host did not type, are not limits.
    #[test]
    fn a_turn_settled_on_a_usage_or_rate_limit_is_at_the_provider_limit() {
        let at = |failure: &str, background_work: bool| {
            let mut observed = inspection();
            let state = &mut observed["agentRuntimeState"];
            state["activity"] = json!("waiting");
            state["attention"] = json!("error");
            state["attention_id"] = json!("attention-3");
            state["turn_failure"] = json!(failure);
            state["background_work"] = json!(background_work);
            parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected()).unwrap()
        };
        use dure_app::AgentTurnFailureReasonV1::{RateLimit, UsageLimit};
        for (failure, background_work, limit) in [
            ("usage_limit", false, Some(UsageLimit)),
            ("rate_limit", false, Some(RateLimit)),
            ("rate_limit", true, Some(RateLimit)),
            ("authentication_failed", false, None),
            ("provider_error", false, None),
            ("quota_exhausted_v9", false, None),
        ] {
            assert_eq!(
                at(failure, background_work).limit_failure(),
                limit,
                "{failure}, background work {background_work}"
            );
        }
        // Beside work its turn left, the limit is no stop boundary, but it
        // is the limit all the same.
        assert_eq!(at("rate_limit", true).settled_turn_failure(), None);
        let idle =
            parse_exact_hmux_session(&serde_json::to_vec(&inspection()).unwrap(), &expected())
                .unwrap();
        assert_eq!(idle.limit_failure(), None);
    }

    #[test]
    fn a_settled_limit_failure_is_a_stop_boundary_on_a_negotiated_host() {
        let failed = || {
            let mut observed = inspection();
            observed["capabilities"] =
                json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]);
            observed["controllerInputPending"] = json!(false);
            let state = &mut observed["agentRuntimeState"];
            state["activity"] = json!("waiting");
            state["attention"] = json!("error");
            state["attention_id"] = json!("attention-3");
            state["turn_failure"] = json!("rate_limit");
            observed
        };
        let parse = |value: &serde_json::Value| {
            parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
        };

        let parsed = parse(&failed());
        assert_eq!(
            parsed.settled_turn_failure(),
            Some(dure_app::AgentTurnFailureReasonV1::RateLimit)
        );
        assert!(parsed.is_stop_boundary());
        let fence = parsed.managed_stop_quiescence_fence().unwrap();
        assert_eq!(fence.runtime_revision(), 3);
        assert_eq!(fence.observed_through_output_seq(), 9);
        // A failed turn is never idle: hibernation and child results stay
        // quiescence-only.
        assert!(!parsed.is_agent_quiescent());
        let mut idle_capable = failed();
        idle_capable["capabilities"] = json!([
            hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY,
            hmux_session_protocol::SEMANTIC_IDLE_OBSERVATION_CAPABILITY,
        ]);
        idle_capable["semanticIdleMs"] = json!("1000");
        assert_eq!(
            parse(&idle_capable).semantic_idle_age(),
            Err("hmux_agent_runtime_not_quiescent")
        );

        let mut older_host = failed();
        older_host["capabilities"] = json!([]);
        let mut input_pending = failed();
        input_pending["controllerInputPending"] = json!(true);
        let mut input_unknown = failed();
        input_unknown
            .as_object_mut()
            .unwrap()
            .remove("controllerInputPending");
        let mut background = failed();
        background["agentRuntimeState"]["background_work"] = json!(true);
        let mut untyped = failed();
        untyped["agentRuntimeState"]
            .as_object_mut()
            .unwrap()
            .remove("turn_failure");
        let mut asking = failed();
        asking["agentRuntimeState"]["attention"] = json!("input_required");
        for refused in [
            older_host,
            input_pending,
            input_unknown,
            background,
            untyped,
            asking,
        ] {
            let parsed = parse(&refused);
            assert_eq!(parsed.settled_turn_failure(), None);
            assert!(!parsed.is_stop_boundary());
            assert!(parsed.managed_stop_quiescence_fence().is_err());
        }

        // A reason this backend does not know is no reason, never a
        // malformed descriptor.
        let mut unknown = failed();
        unknown["agentRuntimeState"]["turn_failure"] = json!("quota_exhausted_v9");
        let parsed = parse(&unknown);
        assert_eq!(parsed.settled_turn_failure(), None);
        assert!(parsed.managed_stop_quiescence_fence().is_err());
    }

    /// A dialog in the terminal waits for a person; a missing sign-in is
    /// recovery's to answer, and a running turn or an exit waits for nobody.
    #[test]
    fn only_an_unanswered_question_awaits_a_person() {
        let awaits = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut observed = inspection();
            let state = &mut observed["agentRuntimeState"];
            state["activity"] = json!("waiting");
            state["attention"] = json!("input_required");
            state["attention_id"] = json!("attention-3");
            change(state);
            parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected())
                .unwrap()
                .awaits_person()
        };
        assert!(awaits(&|_| ()));
        assert!(awaits(
            &|state| state["input_reason"] = json!("terminal_dialog")
        ));
        assert!(!awaits(&|state| state["startup_gate"] = json!("login")));
        assert!(!awaits(&|state| {
            state["attention"] = json!("none");
            state["attention_id"] = serde_json::Value::Null;
        }));
    }

    /// A provider stopped at its sign-in, on a Host that projects the gate,
    /// shows an authentication failure recovery acts on, and admits the
    /// fenced stop an account switch needs. A plain question, an older Host,
    /// unsent input or someone typing keeps the session.
    #[test]
    fn a_settled_sign_in_gate_is_a_recoverable_stop_boundary_on_a_negotiated_host() {
        let signed_out = || {
            let mut observed = inspection();
            observed["capabilities"] =
                json!([hmux_session_protocol::AGENT_RUNTIME_SIGN_IN_GATE_CAPABILITY]);
            observed["controllerInputPending"] = json!(false);
            let state = &mut observed["agentRuntimeState"];
            state["activity"] = json!("waiting");
            state["attention"] = json!("input_required");
            state["attention_id"] = json!("attention-3");
            state["startup_gate"] = json!("login");
            observed
        };
        let parse = |value: &serde_json::Value| {
            parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
        };

        let parsed = parse(&signed_out());
        assert_eq!(
            parsed.settled_turn_failure(),
            Some(dure_app::AgentTurnFailureReasonV1::AuthenticationFailed)
        );
        assert!(parsed.is_stop_boundary());
        assert!(parsed.managed_stop_quiescence_fence().is_ok());
        assert!(!parsed.is_agent_quiescent());

        let mut older_host = signed_out();
        older_host["capabilities"] =
            json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]);
        let mut question = signed_out();
        question["agentRuntimeState"]
            .as_object_mut()
            .unwrap()
            .remove("startup_gate");
        let mut input_pending = signed_out();
        input_pending["controllerInputPending"] = json!(true);
        let mut unknown_gate = signed_out();
        unknown_gate["agentRuntimeState"]["startup_gate"] = json!("workspace_trust_v9");
        for refused in [older_host, question, input_pending, unknown_gate] {
            let parsed = parse(&refused);
            assert_eq!(parsed.settled_turn_failure(), None);
            assert!(!parsed.is_stop_boundary());
            assert!(parsed.managed_stop_quiescence_fence().is_err());
        }
    }

    /// A turn that ended on any provider error is settled, whether or not its
    /// reporter named why, so a Host that admits that stop lets a switch end
    /// it. Recovery still acts only on a typed reason, and a running turn,
    /// a pending question or unsent input keeps the session.
    #[test]
    fn a_settled_error_without_a_reason_is_a_stop_boundary_on_a_host_that_admits_it() {
        let failed = || {
            let mut observed = inspection();
            observed["capabilities"] =
                json!([hmux_session_protocol::MANAGED_PROVIDER_SETTLED_ERROR_STOP_CAPABILITY]);
            observed["controllerInputPending"] = json!(false);
            let state = &mut observed["agentRuntimeState"];
            state["activity"] = json!("waiting");
            state["attention"] = json!("error");
            state["attention_id"] = json!("attention-3");
            observed
        };
        let parse = |value: &serde_json::Value| {
            parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
        };

        let mut unknown_reason = failed();
        unknown_reason["capabilities"] = json!([
            hmux_session_protocol::MANAGED_PROVIDER_SETTLED_ERROR_STOP_CAPABILITY,
            hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY,
        ]);
        unknown_reason["agentRuntimeState"]["turn_failure"] = json!("quota_exhausted_v9");
        for settled in [failed(), unknown_reason] {
            let parsed = parse(&settled);
            assert!(parsed.is_stop_boundary());
            let fence = parsed.managed_stop_quiescence_fence().unwrap();
            assert_eq!(fence.runtime_revision(), 3);
            assert_eq!(fence.observed_through_output_seq(), 9);
            assert_eq!(parsed.settled_turn_failure(), None);
            assert!(!parsed.is_agent_quiescent());
        }

        // A Host that admits a stop only at a typed failure would refuse it.
        let mut typed_only_host = failed();
        typed_only_host["capabilities"] =
            json!([hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY]);
        let mut running = failed();
        running["agentRuntimeState"]["activity"] = json!("working");
        running["agentRuntimeState"]["attention"] = json!("none");
        running["agentRuntimeState"]
            .as_object_mut()
            .unwrap()
            .remove("attention_id");
        let mut input_pending = failed();
        input_pending["controllerInputPending"] = json!(true);
        let mut input_unknown = failed();
        input_unknown
            .as_object_mut()
            .unwrap()
            .remove("controllerInputPending");
        let mut background = failed();
        background["agentRuntimeState"]["background_work"] = json!(true);
        let mut asking = failed();
        asking["agentRuntimeState"]["attention"] = json!("input_required");
        let mut approving = failed();
        approving["agentRuntimeState"]["attention"] = json!("approval_required");
        for refused in [
            typed_only_host,
            running,
            input_pending,
            input_unknown,
            background,
            asking,
            approving,
        ] {
            let parsed = parse(&refused);
            assert!(!parsed.is_stop_boundary(), "{refused}");
            assert!(parsed.managed_stop_quiescence_fence().is_err(), "{refused}");
        }
    }

    /// Scheduled prompts are never an idle boundary, but a Host that admits
    /// ending their provider gives the exact fence that says so. Work that
    /// runs, an open question, typed input or an older Host gives none.
    #[test]
    fn a_turn_that_ended_with_only_scheduled_prompts_takes_a_fence_that_says_so() {
        let ended = || {
            let mut observed = inspection();
            observed["capabilities"] =
                json!([hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY]);
            observed["controllerInputPending"] = json!(false);
            let state = &mut observed["agentRuntimeState"];
            state["activity"] = json!("working");
            state["background_work"] = json!(true);
            state["scheduled_only"] = json!(true);
            observed
        };
        let parse = |value: &serde_json::Value| {
            parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected()).unwrap()
        };

        let parsed = parse(&ended());
        assert!(!parsed.is_stop_boundary());
        assert!(parsed.managed_stop_quiescence_fence().is_err());
        let fence = parsed.managed_stop_scheduled_work_fence().unwrap();
        assert!(fence.ends_scheduled_work());
        assert_eq!(fence.runtime_revision(), 3);
        assert_eq!(fence.observed_through_output_seq(), 9);

        let mut older_host = ended();
        older_host["capabilities"] = json!([]);
        let mut running = ended();
        running["agentRuntimeState"]["scheduled_only"] = json!(false);
        let mut asking = ended();
        asking["agentRuntimeState"]["activity"] = json!("waiting");
        asking["agentRuntimeState"]["background_work"] = json!(false);
        asking["agentRuntimeState"]["scheduled_only"] = json!(false);
        asking["agentRuntimeState"]["attention"] = json!("input_required");
        asking["agentRuntimeState"]["attention_id"] = json!("attention-3");
        let mut input_pending = ended();
        input_pending["controllerInputPending"] = json!(true);
        let mut idle = ended();
        idle["agentRuntimeState"]["activity"] = json!("waiting");
        idle["agentRuntimeState"]["background_work"] = json!(false);
        idle["agentRuntimeState"]["scheduled_only"] = json!(false);
        // Unsent text is what holds the restart then, not the schedule.
        assert_eq!(
            parse(&input_pending).busy_reason(),
            AgentBusyReason::InputPending
        );
        assert_eq!(parse(&ended()).only_scheduled_work(), Some(true));
        assert_eq!(parse(&running).only_scheduled_work(), Some(false));
        assert_eq!(parse(&older_host).only_scheduled_work(), None);
        for refused in [older_host, running, asking, input_pending, idle] {
            assert!(
                parse(&refused).managed_stop_scheduled_work_fence().is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn pending_input_protects_a_waiting_provider_without_fabricating_legacy_evidence() {
        for pending in [None, Some(false), Some(true)] {
            let mut observed = inspection();
            if let Some(pending) = pending {
                observed["controllerInputPending"] = json!(pending);
            }
            let parsed =
                parse_exact_hmux_session(&serde_json::to_vec(&observed).unwrap(), &expected())
                    .unwrap();
            assert!(
                parsed.is_agent_quiescent(),
                "input is not provider activity"
            );
            assert_eq!(parsed.controller_input_pending, pending);
            // Unsent text is work a stop would lose: no stop boundary, and the
            // refusal names it. Input a Host leaves unknown keeps the idle
            // boundary, as the stop fence does (#2694).
            assert_eq!(parsed.is_stop_boundary(), pending != Some(true));
            let result = parsed.managed_stop_quiescence_fence();
            if pending == Some(true) {
                assert_eq!(parsed.busy_reason().code(), "controller_input_pending");
                assert_eq!(result.unwrap_err(), "hmux_controller_input_pending");
            } else {
                assert_eq!(result.unwrap().observed_through_output_seq(), 9);
            }
        }
    }

    #[test]
    fn exact_handshake_projects_the_provider_conversation_identity() {
        let parsed =
            parse_exact_hmux_session(&serde_json::to_vec(&inspection()).unwrap(), &expected())
                .unwrap();
        assert_eq!(
            parsed
                .provider_conversation_identity
                .as_ref()
                .unwrap()
                .conversation_id,
            "conversation-1"
        );
        assert_eq!(parsed.turn_completed_count(), Some(1));
        assert!(parsed.is_agent_quiescent());
    }

    #[test]
    fn runtime_completion_count_defaults_to_zero_and_rejects_noncanonical_values() {
        let mut fresh = inspection();
        fresh["agentRuntimeState"]
            .as_object_mut()
            .unwrap()
            .remove("turn_completed_count");
        let parsed =
            parse_exact_hmux_session(&serde_json::to_vec(&fresh).unwrap(), &expected()).unwrap();
        assert_eq!(parsed.turn_completed_count(), Some(0));

        fresh["agentRuntimeState"]["turn_completed_count"] = json!("01");
        assert_eq!(
            parse_exact_hmux_session(&serde_json::to_vec(&fresh).unwrap(), &expected())
                .unwrap_err(),
            HmuxSessionInspectionFailure::AgentRuntimeStateMismatch
        );
    }

    #[test]
    fn conversation_identity_from_another_generation_fails_closed() {
        let mut stale = inspection();
        stale["providerConversationIdentity"]["host_instance_id"] = json!("other-host");
        assert_eq!(
            parse_exact_hmux_session(&serde_json::to_vec(&stale).unwrap(), &expected())
                .unwrap_err(),
            HmuxSessionInspectionFailure::ProviderConversationIdentityMismatch
        );
    }

    #[test]
    fn runtime_state_ahead_of_the_exact_snapshot_fails_closed() {
        let mut future = inspection();
        future["agentRuntimeState"]["observed_through_output_seq"] = json!("10");
        assert_eq!(
            parse_exact_hmux_session(&serde_json::to_vec(&future).unwrap(), &expected())
                .unwrap_err(),
            HmuxSessionInspectionFailure::AgentRuntimeStateMismatch
        );
    }

    #[test]
    fn exact_stale_transport_is_unavailable_not_an_identity_mismatch() {
        let mut stale = inspection();
        stale["health"] = json!("stale_transport");
        stale["output_seq"] = json!("0");
        stale["agentRuntimeState"] = serde_json::Value::Null;
        stale["providerConversationIdentity"] = serde_json::Value::Null;
        let bytes = serde_json::to_vec(&stale).unwrap();

        for result in [
            parse_exact_hmux_session(&bytes, &expected()),
            parse_exact_hmux_session_for_transition(&bytes, &expected()),
        ] {
            let failure = result.unwrap_err();
            assert_eq!(failure, HmuxSessionInspectionFailure::DescriptorUnavailable);
            assert!(!failure.proves_identity_mismatch());
        }

        stale["health"] = json!("unprobed");
        assert_eq!(
            parse_exact_hmux_session(&serde_json::to_vec(&stale).unwrap(), &expected())
                .unwrap_err(),
            HmuxSessionInspectionFailure::DescriptorUnprobed
        );

        stale["host_instance_id"] = json!("different-host");
        assert_eq!(
            parse_exact_hmux_session_for_transition(
                &serde_json::to_vec(&stale).unwrap(),
                &expected(),
            )
            .unwrap_err(),
            HmuxSessionInspectionFailure::DescriptorMismatch,
        );
    }

    #[test]
    fn transition_inspection_accepts_only_the_exact_exited_tombstone() {
        let mut exited = inspection();
        exited["lifecycle"] = json!("exited");
        exited["health"] = json!("exited");
        exited["agentRuntimeState"] = serde_json::Value::Null;
        exited["providerConversationIdentity"] = serde_json::Value::Null;
        let bytes = serde_json::to_vec(&exited).unwrap();

        assert_eq!(
            parse_exact_hmux_session(&bytes, &expected()).unwrap_err(),
            HmuxSessionInspectionFailure::DescriptorUnavailable
        );
        assert!(
            parse_exact_hmux_session_for_transition(&bytes, &expected())
                .unwrap()
                .is_exited_exact()
        );
    }

    #[test]
    fn quiescence_fence_uses_the_same_exact_handshake_projection() {
        let parsed =
            parse_exact_hmux_session(&serde_json::to_vec(&inspection()).unwrap(), &expected())
                .unwrap();
        let fence = parsed.managed_stop_quiescence_fence().unwrap();
        assert_eq!(fence.terminal_epoch(), "terminal-epoch-1");
        assert_eq!(fence.runtime_revision(), 3);
        assert_eq!(fence.observed_through_output_seq(), 9);
    }

    #[test]
    fn exact_inspection_pairs_waiting_revision_with_current_output_high_water() {
        let mut advanced = inspection();
        advanced["output_seq"] = json!("10");
        let parsed =
            parse_exact_hmux_session(&serde_json::to_vec(&advanced).unwrap(), &expected()).unwrap();

        assert!(parsed.is_agent_quiescent());
        let fence = parsed.managed_stop_quiescence_fence().unwrap();
        assert_eq!(fence.runtime_revision(), 3);
        assert_eq!(fence.observed_through_output_seq(), 10);
    }

    #[test]
    fn ordinary_probe_preserves_pre_observation_snapshot_compatibility() {
        let mut legacy = inspection();
        legacy.as_object_mut().unwrap().remove("output_seq");
        legacy.as_object_mut().unwrap().remove("agentRuntimeState");
        legacy
            .as_object_mut()
            .unwrap()
            .remove("providerConversationIdentity");
        let bytes = serde_json::to_vec(&legacy).unwrap();

        assert!(parse_exact_hmux_session(&bytes, &expected()).is_ok());
        assert_eq!(
            parse_exact_hmux_session_for_transition(&bytes, &expected()).unwrap_err(),
            HmuxSessionInspectionFailure::DescriptorMismatch
        );
    }

    #[test]
    fn malformed_or_mismatched_descriptors_are_identity_failures_not_transport_failures() {
        assert_eq!(
            parse_exact_hmux_session(b"not-json", &expected()).unwrap_err(),
            HmuxSessionInspectionFailure::DescriptorMalformed
        );
        assert!(HmuxSessionInspectionFailure::DescriptorMalformed.proves_identity_mismatch());
        assert!(HmuxSessionInspectionFailure::DescriptorMismatch.proves_identity_mismatch());
        assert!(!HmuxSessionInspectionFailure::DescriptorUnavailable.proves_identity_mismatch());
        assert!(!HmuxSessionInspectionFailure::DescriptorTimeout.proves_identity_mismatch());
    }

    #[test]
    fn background_work_beside_ready_prompt_is_not_a_running_turn_and_is_ready_for_wake() {
        let parse = |value: &serde_json::Value| {
            parse_exact_hmux_session(&serde_json::to_vec(value).unwrap(), &expected())
                .unwrap()
                .agent_runtime_state
                .unwrap()
        };

        let waiting = parse(&inspection());
        assert!(!waiting.is_turn_running());
        assert!(waiting.ready_for_wake("terminal-epoch-1"));

        let mut foreground = inspection();
        foreground["agentRuntimeState"]["activity"] = json!("working");
        foreground["agentRuntimeState"]["background_work"] = json!(false);
        let foreground = parse(&foreground);
        assert!(foreground.is_turn_running());
        assert!(!foreground.ready_for_wake("terminal-epoch-1"));

        for scheduled_only in [false, true] {
            let mut background = inspection();
            background["agentRuntimeState"]["activity"] = json!("working");
            background["agentRuntimeState"]["background_work"] = json!(true);
            background["agentRuntimeState"]["scheduled_only"] = json!(scheduled_only);
            let background = parse(&background);
            assert!(
                !background.is_turn_running(),
                "scheduled_only={scheduled_only}"
            );
            assert!(
                background.ready_for_wake("terminal-epoch-1"),
                "scheduled_only={scheduled_only}"
            );
        }

        let mut approval = inspection();
        approval["agentRuntimeState"]["attention"] = json!("approval_required");
        approval["agentRuntimeState"]["attention_id"] = json!("att-1");
        assert!(!parse(&approval).ready_for_wake("terminal-epoch-1"));
    }
}
