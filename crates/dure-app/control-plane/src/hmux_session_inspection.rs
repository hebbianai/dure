pub(crate) use dure_provider_runtime::activity::{AgentActivityEvidence, AgentBusyReason};
use hmux_client::ManagedStopQuiescenceFence;
use hmux_session_protocol::{FreshPromptLetGoReason, FreshPromptProjection, FreshPromptState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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

/// What is known of the first prompt one start of an agent was given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FirstPrompt {
    /// The Host doesn't say, as one that predates the answer, or says
    /// something this backend doesn't know. Everybody is told what they were
    /// told before Hosts could say.
    NotSaid,
    /// The Host still keeps it.
    Held,
    /// It reached the terminal, whole or in part.
    Written,
    /// The Host let it go, and wrote nothing of it.
    LetGo(FreshPromptLetGoReason),
    /// The Host stopped, and nobody heard what became of it.
    Unknown,
}

impl FirstPrompt {
    /// Whether nothing the Host says later changes it.
    pub(crate) fn is_settled(self) -> bool {
        matches!(self, Self::Written | Self::LetGo(_))
    }

    pub(crate) fn of(said: Option<&FreshPromptProjection>) -> Self {
        let Some(said) = said else {
            return Self::NotSaid;
        };
        match said.state {
            FreshPromptState::Held => Self::Held,
            FreshPromptState::Written => Self::Written,
            _ => said.let_go_reason().map_or(Self::NotSaid, Self::LetGo),
        }
    }

    /// The answer as clients read it, or `None` where there is none to give.
    pub(crate) fn wire(self) -> Option<Value> {
        match self {
            Self::NotSaid => None,
            Self::Held => Some(json!({ "state": "held" })),
            Self::Written => Some(json!({ "state": "written" })),
            Self::LetGo(reason) => Some(json!({ "state": "let_go", "reason": reason })),
            Self::Unknown => Some(json!({ "state": "unknown" })),
        }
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

    /// Whether this session rests at its prompt before its provider's first
    /// report, as a resumed Antigravity terminal does before a new turn runs.
    /// Matches the Host's before-first-report stop boundary (`is_stop_boundary`)
    /// while excluding other providers and hookless controller-turn providers.
    pub(crate) fn rests_before_first_report_for_idle(&self) -> bool {
        if !self.is_agent_quiescent()
            || self.controller_input_pending != Some(false)
            || self.program_prevents_stop()
            || self.limit_menu_open()
            || self.turn_completed_count() != Some(0)
            || matches!(self.first_prompt(&self.terminal_epoch), FirstPrompt::Held)
        {
            return false;
        }
        let Some(state) = self.agent_runtime_state.as_ref() else {
            return false;
        };
        if state.source.as_deref() != Some("process_lifecycle") {
            return false;
        }
        state.program_status.as_deref().is_some_and(|status| {
            dure_provider_hooks::program_status::rests_before_first_report(
                &self.provider_id,
                status,
            )
        })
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
        self.agent_runtime_state.as_ref()?.attention_since_unix_ms()
    }

    /// Whether the provider is stopped at its sign-in now, whatever else is
    /// pending. Senders whose prompts wait are told so.
    pub(crate) fn is_signed_out(&self) -> bool {
        self.agent_runtime_state
            .as_ref()
            .is_some_and(AgentRuntimeState::is_signed_out)
    }

    /// When the running provider's usage-limit menu was first observed open
    /// below its prompt, on the Host's clock in Unix milliseconds.
    pub(crate) fn limit_menu_since_unix_ms(&self) -> Option<u64> {
        self.agent_runtime_state
            .as_ref()
            .and_then(AgentRuntimeState::limit_menu_since_unix_ms)
    }

    /// Whether the running provider's usage-limit menu is open below its
    /// prompt.
    pub(crate) fn limit_menu_open(&self) -> bool {
        self.limit_menu_since_unix_ms().is_some()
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
        !self.program_prevents_stop()
            && (self.is_agent_quiescent() || self.only_scheduled_work() == Some(true))
    }

    pub(crate) fn program_prevents_stop(&self) -> bool {
        let Some(status) = self
            .agent_runtime_state
            .as_ref()
            .and_then(|state| state.program_status.as_deref())
        else {
            return false;
        };
        status.state == hmux_session_protocol::ProgramStatusState::Working
            && status
                .app
                .as_deref()
                .and_then(|app| {
                    dure_provider_hooks::program_status::controller_turn(app, status.state)
                })
                .is_some_and(|(provider, _)| provider.as_str() == self.provider_id)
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
        if self.controller_input_pending != Some(false) || self.program_prevents_stop() {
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
        self.turn_failure_beside_text()
            .filter(|_| self.controller_input_pending == Some(false))
    }

    /// [`Self::settled_turn_failure`], whatever stands unsent in the terminal:
    /// nothing may stop or type there, but a move that waits for that text
    /// still has its failure (#2857).
    pub(crate) fn turn_failure_beside_text(&self) -> Option<dure_app::AgentTurnFailureReasonV1> {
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
        !self.program_prevents_stop()
            && self.lifecycle == "ready"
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
        if self.program_prevents_stop() {
            return false;
        }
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
        self.managed_stop_fence(|state| {
            !self.program_prevents_stop() && state.is_settled_with_scheduled_work()
        })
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
    #[serde(default)]
    pub(crate) last_turn_by_person: bool,
    /// Who the Host learned this state from, as its token: `provider_event`
    /// is the provider's own report from this process. Kept as a token like
    /// `turn_failure`, so a source this backend does not know reads as none.
    #[serde(default)]
    source: Option<String>,
    #[serde(default, deserialize_with = "readable_projection")]
    program_status: Option<Box<hmux_session_protocol::ProgramStatusProjection>>,
    pub(crate) lifecycle: AgentRuntimeLifecycle,
    pub(crate) activity: AgentRuntimeActivity,
    pub(crate) attention: AgentRuntimeAttention,
    attention_id: Option<String>,
    /// When that attention began, on its Host's clock in Unix milliseconds.
    /// Older Hosts never say it.
    #[serde(default)]
    attention_since_unix_ms: Option<u64>,
    /// The Host publishes this only after sustained silence and low CPU.
    #[serde(default, deserialize_with = "readable_projection")]
    quiet_since_unix_ms: Option<u64>,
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
    #[serde(default, deserialize_with = "readable_projection")]
    fresh_prompt: Option<hmux_session_protocol::FreshPromptProjection>,
    /// When the running provider's usage-limit menu was first observed open
    /// below its prompt, on the Host's clock in Unix milliseconds. Older Hosts
    /// omit it.
    #[serde(default)]
    limit_menu_since_unix_ms: Option<u64>,
}

fn readable_projection<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    value: D,
) -> Result<Option<T>, D::Error> {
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

    pub(crate) fn turn_completed_count(&self) -> u64 {
        canonical_u64(&self.turn_completed_count)
            .expect("validated Hmux runtime state must retain a canonical completion count")
    }

    pub(crate) fn attention_since_unix_ms(&self) -> Option<u64> {
        self.attention_since_unix_ms
    }

    pub(crate) fn quiet_since_unix_ms(&self) -> Option<u64> {
        self.quiet_since_unix_ms.filter(|&since| {
            since > 0
                && self.lifecycle == AgentRuntimeLifecycle::Running
                && self.is_turn_running()
                && self.attention == AgentRuntimeAttention::None
                && self.compacting_since_unix_ms.is_none()
        })
    }

    pub(crate) fn has_background_work(&self) -> bool {
        self.background_work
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

    pub(crate) fn limit_menu_since_unix_ms(&self) -> Option<u64> {
        (self.lifecycle == AgentRuntimeLifecycle::Running)
            .then_some(self.limit_menu_since_unix_ms)
            .flatten()
    }

    pub(crate) fn limit_menu_open(&self) -> bool {
        self.limit_menu_since_unix_ms().is_some()
    }

    /// Whether this Host reading shows the session resting at its prompt and
    /// ready to accept a queued inbox wake (#2410): running, prompt accepting
    /// input (either waiting or resting beside background work after an ended
    /// turn, matching `runtime_agent_prompt_admission`), and neither awaiting
    /// a person's input nor stopped at a usage/rate limit or limit menu.
    pub(crate) fn ready_for_wake(&self, terminal_epoch: &str) -> bool {
        self.is_well_formed(terminal_epoch)
            && self.lifecycle == AgentRuntimeLifecycle::Running
            && !self.limit_menu_open()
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
        self.input_wait(hmux_session_protocol::AgentInputReason::TerminalDialog)
    }

    pub(crate) fn input_wait(
        &self,
        reason: hmux_session_protocol::AgentInputReason,
    ) -> Option<&str> {
        (self.lifecycle == AgentRuntimeLifecycle::Running
            && self.attention == AgentRuntimeAttention::InputRequired
            && self.input_reason.as_deref() == Some(reason.as_str()))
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

    fn inspection_with_provider(
        provider_id: &str,
        runtime_overrides: serde_json::Value,
        controller_input_pending: Option<bool>,
    ) -> HmuxSessionInspection {
        let mut state = json!({
            "terminal_epoch": "terminal-1",
            "revision": "2",
            "observed_through_output_seq": "5",
            "turn_completed_count": "0",
            "source": "process_lifecycle",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "background_work": false,
            "program_status": { "state": "idle", "app": "antigravity" },
        });
        state
            .as_object_mut()
            .unwrap()
            .extend(runtime_overrides.as_object().unwrap().clone());
        let expected = ExpectedHmuxSession {
            session_id: "session-1",
            workspace_id: "workspace-1",
            runner_principal: "principal-1",
            runner_instance: "instance-1",
            channel_epoch: "1",
            host_instance_id: "host-1",
            terminal_epoch: "terminal-1",
        };
        let payload = json!({
            "schema_version": 1,
            "session_id": expected.session_id,
            "workspace_id": expected.workspace_id,
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": provider_id,
            "runner_principal": expected.runner_principal,
            "runner_instance": expected.runner_instance,
            "channel_epoch": expected.channel_epoch,
            "host_instance_id": expected.host_instance_id,
            "terminal_epoch": expected.terminal_epoch,
            "output_seq": "5",
            "health": "healthy",
            "failure": null,
            "agentRuntimeState": state,
            "controllerInputPending": controller_input_pending,
            "semanticIdleMs": null,
            "providerConversationIdentity": null,
        });
        parse_exact_hmux_session(&serde_json::to_vec(&payload).unwrap(), &expected).unwrap()
    }

    fn inspection_with(
        runtime_overrides: serde_json::Value,
        controller_input_pending: Option<bool>,
    ) -> HmuxSessionInspection {
        inspection_with_provider("antigravity", runtime_overrides, controller_input_pending)
    }

    #[test]
    fn rests_before_first_report_for_idle_requires_idle_or_freed_review_and_clean_prompt() {
        assert!(inspection_with(json!({}), Some(false)).rests_before_first_report_for_idle());
        assert!(
            inspection_with(
                json!({
                    "program_status": {
                        "state": "done",
                        "app": "antigravity",
                        "message": "Approve plan"
                    }
                }),
                Some(false),
            )
            .rests_before_first_report_for_idle()
        );

        for provider in ["claude", "codex", "goose"] {
            assert!(
                !inspection_with_provider(provider, json!({}), Some(false))
                    .rests_before_first_report_for_idle(),
                "{provider} must not rest before first report"
            );
        }

        for (label, overrides, pending) in [
            ("input pending", json!({}), Some(true)),
            ("input unknown", json!({}), None),
            (
                "limit menu open",
                json!({ "limit_menu_since_unix_ms": 100 }),
                Some(false),
            ),
            (
                "missing program app",
                json!({ "program_status": { "state": "idle" } }),
                Some(false),
            ),
            (
                "mismatched program app",
                json!({ "program_status": { "state": "idle", "app": "goose" } }),
                Some(false),
            ),
            (
                "no program status",
                json!({ "program_status": null }),
                Some(false),
            ),
            (
                "plain done",
                json!({ "program_status": { "state": "done", "app": "antigravity" } }),
                Some(false),
            ),
            (
                "blocked review",
                json!({
                    "program_status": {
                        "state": "blocked",
                        "blocked_kind": "permission",
                        "app": "antigravity",
                        "message": "Approve plan"
                    }
                }),
                Some(false),
            ),
            (
                "program working",
                json!({ "program_status": { "state": "working", "app": "antigravity" } }),
                Some(false),
            ),
            (
                "working activity",
                json!({ "activity": "working" }),
                Some(false),
            ),
            (
                "background work",
                json!({ "background_work": true }),
                Some(false),
            ),
            (
                "scheduled work",
                json!({ "background_work": true, "scheduled_only": true }),
                Some(false),
            ),
            (
                "controller input source",
                json!({ "source": "controller_input" }),
                Some(false),
            ),
            (
                "provider event source",
                json!({ "source": "provider_event" }),
                Some(false),
            ),
            (
                "completed turn",
                json!({ "turn_completed_count": "1" }),
                Some(false),
            ),
            (
                "held fresh prompt",
                json!({ "fresh_prompt": { "state": "held" } }),
                Some(false),
            ),
            (
                "attention open",
                json!({ "attention": "input_required", "attention_id": "attn-1" }),
                Some(false),
            ),
        ] {
            assert!(
                !inspection_with(overrides, pending).rests_before_first_report_for_idle(),
                "{label} must not rest before first report"
            );
        }
    }
}
