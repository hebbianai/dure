use std::fmt;

use hmux_client::{
    AgentIdentityDescriptor, AgentIdentitySource, AgentProvider, AgentRuntimeActivity,
    AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeStateDescriptor,
    AgentRuntimeStateSource, ProviderConversationIdentityDescriptor,
    ProviderConversationIdentitySource, WorkingDirectoryDescriptor, WorkingDirectorySource,
};
use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverWorkingDirectory {
    pub terminal_epoch: String,
    pub observed_through_output_seq: String,
    pub path: String,
    pub source: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverAgentIdentity {
    pub terminal_epoch: String,
    pub observed_through_output_seq: String,
    pub agent: Option<&'static str>,
    pub source: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverAgentRuntimeState {
    pub terminal_epoch: String,
    pub revision: String,
    pub observed_through_output_seq: String,
    pub lifecycle: &'static str,
    pub activity: &'static str,
    pub attention: &'static str,
    pub attention_id: Option<String>,
    /// When that attention began, on the Host's clock (Unix ms). Omitted
    /// without one and by older Hosts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention_since_unix_ms: Option<u64>,
    /// This compaction's start on the Host clock, even between turns.
    /// Older Hosts omit it and older readers ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting_since_unix_ms: Option<u64>,
    /// Start of prolonged foreground silence with little process activity,
    /// on the Host clock. Presentation only. Older Hosts omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_since_unix_ms: Option<u64>,
    pub source: &'static str,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<hmux_client::AgentProgressProjection>,
    /// 완료 카운터(u64) — JS 정밀도 함정을 피해 revision과 같은 10진 문자열로 전달.
    pub turn_completed_count: String,
    /// Program-reported OSC 7501 status; presentation beside Host semantics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_status: Option<Box<hmux_client::ProgramStatusProjection>>,
    /// Working only on background work after the turn ended; the prompt
    /// accepts input. Omitted while false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub background_work: bool,
    /// Beside `background_work`: nothing runs, and only prompts the provider
    /// scheduled to run later are pending. Omitted while false and by older
    /// Hosts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub scheduled_only: bool,
    /// What the pending approval asks, when its provider reported it. Only
    /// beside `approval_required`; omitted otherwise and by older Hosts. Boxed:
    /// few records carry one, and every stream record is this size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_request: Option<Box<ObserverApprovalRequest>>,
    /// What the pending question asks, while the terminal shows it. Only
    /// beside `input_required`; omitted otherwise and by older Hosts. Boxed
    /// for the same reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question_request: Option<Box<ObserverQuestionRequest>>,
    /// How many agent prompts, such as inbox messages, the person's input
    /// holds back, and since when. Omitted while it holds none and by older
    /// Hosts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held_prompts: Option<ObserverHeldPrompts>,
    /// The gate the provider is stopped at, such as an expired sign-in
    /// (`login`). Only beside `input_required`; omitted otherwise and by
    /// older Hosts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup_gate: Option<&'static str>,
    /// Why the Host reports `input_required` itself: a dialog the program
    /// shows in its terminal, or prompts the person's unsent text holds.
    /// Only beside `input_required`; omitted otherwise and by older Hosts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_reason: Option<&'static str>,
    /// Why the provider's turn ended on an API error. Only beside `error`;
    /// omitted otherwise and by older Hosts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_failure: Option<&'static str>,
}

/// The distinct messages the Host could not hand over because unsent text, or
/// what the person's Enter opened, stands at the prompt, when the first was
/// refused (Unix ms), and who sent the most of them. Never the unsent text itself: that rides only on the
/// pane's own stream (`stream::ObserverHeldDraft`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverHeldPrompts {
    pub count: u64,
    pub since_unix_ms: u64,
    /// What the person's Enter opened holds them, not unsent text. Omitted
    /// otherwise and by older Hosts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub opened_by_enter: bool,
    /// At most five, most first, as the sender's Backend recorded them.
    /// Omitted while none is named and by older Hosts.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub senders: Vec<ObserverHeldSender>,
}

/// Who sent some held messages: the Agent id, else the label the sender
/// chose, or answers to the agent's own questions (`decisionAnswer`), else
/// none of these (an unknown sender), and how many.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverHeldSender {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub decision_answer: bool,
    pub messages: u64,
}

/// The pending approval's tool, input summary and offered answers, for the
/// chat views that show and answer it.
#[derive(Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverApprovalRequest {
    pub tool_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub choices: Vec<hmux_client::AgentApprovalChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog_name: Option<String>,
    /// The tool name and the summary say the whole request.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// What "Always allow" saves beside `dialog_name`, as the dialog shows
    /// it: a card offers that choice only with it, and shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub always_rule: Option<String>,
    /// Why the program asks, as its dialog says under the request, beside
    /// `dialog_name`: a card shows it with the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl fmt::Debug for ObserverApprovalRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A command line can carry secrets; diagnostics name only its size.
        formatter
            .debug_struct("ObserverApprovalRequest")
            .field("tool_name", &self.tool_name)
            .field("summary_len", &self.summary.len())
            .field("choices", &self.choices)
            .field("dialog_named", &self.dialog_name.is_some())
            .field(
                "always_rule_len",
                &self.always_rule.as_ref().map(String::len),
            )
            .field("reason_len", &self.reason.as_ref().map(String::len))
            .finish()
    }
}

/// The pending question's questions and the options each offers, for the
/// chat views that show it and answer it.
#[derive(Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverQuestionRequest {
    pub questions: Vec<ObserverQuestion>,
    /// The question's dialog while it takes an answer from outside the
    /// terminal: a card offers the options only beside it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog_name: Option<String>,
    /// The Host takes the person's answers to all of the questions and hands
    /// them to the agent: a card then sends them instead of a key.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub takes_answers: bool,
}

#[derive(Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverQuestion {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub header: String,
    pub question: String,
    pub options: Vec<ObserverQuestionOption>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    /// The person may answer in their own words instead.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub other_answer: bool,
}

#[derive(Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverQuestionOption {
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl fmt::Debug for ObserverQuestionRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The provider's texts stay out of diagnostics; only how much it asks.
        formatter
            .debug_struct("ObserverQuestionRequest")
            .field(
                "options",
                &self
                    .questions
                    .iter()
                    .map(|question| question.options.len())
                    .collect::<Vec<_>>(),
            )
            .field("dialog_named", &self.dialog_name.is_some())
            .field("takes_answers", &self.takes_answers)
            .finish()
    }
}

impl From<hmux_client::AgentQuestionRequest> for ObserverQuestionRequest {
    fn from(request: hmux_client::AgentQuestionRequest) -> Self {
        Self {
            questions: request
                .questions
                .into_iter()
                .map(|question| ObserverQuestion {
                    header: question.header,
                    question: question.question,
                    options: question
                        .options
                        .into_iter()
                        .map(|option| ObserverQuestionOption {
                            label: option.label,
                            description: option.description,
                        })
                        .collect(),
                    multi_select: question.multi_select,
                    other_answer: question.other_answer,
                })
                .collect(),
            dialog_name: request.dialog_name,
            takes_answers: request.takes_answers,
        }
    }
}

#[derive(Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserverProviderConversationIdentity {
    pub session_id: String,
    pub workspace_id: String,
    pub runner_principal: String,
    pub runner_instance: String,
    pub channel_epoch: String,
    pub host_instance_id: String,
    pub terminal_epoch: String,
    pub revision: String,
    pub observed_through_output_seq: String,
    pub provider_id: String,
    pub conversation_id: String,
    pub source: &'static str,
}

impl fmt::Debug for ObserverProviderConversationIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ObserverProviderConversationIdentity")
            .field("session_id", &self.session_id)
            .field("workspace_id", &self.workspace_id)
            .field("runner_principal", &self.runner_principal)
            .field("runner_instance", &self.runner_instance)
            .field("channel_epoch", &self.channel_epoch)
            .field("host_instance_id", &self.host_instance_id)
            .field("terminal_epoch", &self.terminal_epoch)
            .field("revision", &self.revision)
            .field(
                "observed_through_output_seq",
                &self.observed_through_output_seq,
            )
            .field("provider_id", &self.provider_id)
            .field("conversation_id_len", &self.conversation_id.len())
            .field("source", &self.source)
            .finish()
    }
}

pub(crate) fn project_agent_identity(
    agent_identity: AgentIdentityDescriptor,
) -> ObserverAgentIdentity {
    ObserverAgentIdentity {
        terminal_epoch: agent_identity.terminal_epoch,
        observed_through_output_seq: agent_identity.observed_through_output_seq,
        agent: agent_identity.agent.map(AgentProvider::as_str),
        source: match agent_identity.source {
            AgentIdentitySource::ProcessInspection => "process_inspection",
        },
    }
}

pub(crate) fn project_agent_runtime_state(
    state: AgentRuntimeStateDescriptor,
) -> ObserverAgentRuntimeState {
    ObserverAgentRuntimeState {
        terminal_epoch: state.terminal_epoch,
        revision: state.revision,
        observed_through_output_seq: state.observed_through_output_seq,
        lifecycle: match state.lifecycle {
            AgentRuntimeLifecycle::Starting => "starting",
            AgentRuntimeLifecycle::Running => "running",
            AgentRuntimeLifecycle::Exited => "exited",
        },
        activity: match state.activity {
            AgentRuntimeActivity::Working => "working",
            AgentRuntimeActivity::Waiting => "waiting",
        },
        attention: match state.attention {
            AgentRuntimeAttention::None => "none",
            AgentRuntimeAttention::InputRequired => "input_required",
            AgentRuntimeAttention::ApprovalRequired => "approval_required",
            AgentRuntimeAttention::Error => "error",
        },
        attention_id: state.attention_id,
        attention_since_unix_ms: state.attention_since_unix_ms,
        compacting_since_unix_ms: state.compacting_since_unix_ms,
        quiet_since_unix_ms: state.quiet_since_unix_ms,
        source: match state.source {
            AgentRuntimeStateSource::ProviderEvent => "provider_event",
            AgentRuntimeStateSource::OrchestrationEvent => "orchestration_event",
            AgentRuntimeStateSource::ControllerInput => "controller_input",
            AgentRuntimeStateSource::ProcessLifecycle => "process_lifecycle",
        },
        progress: state.progress,
        turn_completed_count: state.turn_completed_count,
        program_status: state.program_status,
        background_work: state.background_work,
        scheduled_only: state.scheduled_only,
        approval_request: state.approval_request.map(|request| {
            Box::new(ObserverApprovalRequest {
                tool_name: request.tool_name,
                summary: request.summary,
                choices: request.choices,
                dialog_name: request.dialog_name,
                whole: request.whole,
                always_rule: request.always.map(|always| always.rule),
                reason: request.reason,
            })
        }),
        question_request: state
            .question_request
            .map(|request| Box::new((*request).into())),
        held_prompts: state.held_prompts.map(|held| ObserverHeldPrompts {
            count: held.count,
            since_unix_ms: held.since_unix_ms,
            opened_by_enter: held.opened_by_enter,
            senders: held
                .senders
                .into_iter()
                .map(|sender| ObserverHeldSender {
                    agent_id: sender.agent_id,
                    label: sender.label,
                    decision_answer: sender.decision_answer,
                    messages: sender.messages,
                })
                .collect(),
        }),
        startup_gate: state
            .startup_gate
            .map(hmux_client::AgentStartupGate::as_str),
        // A reason this app does not know is a plain input wait: omitted.
        input_reason: state
            .input_reason
            .filter(|reason| *reason != hmux_session_protocol::AgentInputReason::Unknown)
            .map(hmux_session_protocol::AgentInputReason::as_str),
        turn_failure: state
            .turn_failure
            .map(hmux_session_protocol::AgentTurnFailure::as_str),
    }
}

pub(crate) fn project_provider_conversation_identity(
    identity: ProviderConversationIdentityDescriptor,
) -> ObserverProviderConversationIdentity {
    ObserverProviderConversationIdentity {
        session_id: identity.session_id,
        workspace_id: identity.workspace_id,
        runner_principal: identity.runner_principal,
        runner_instance: identity.runner_instance,
        channel_epoch: identity.channel_epoch,
        host_instance_id: identity.host_instance_id,
        terminal_epoch: identity.terminal_epoch,
        revision: identity.revision,
        observed_through_output_seq: identity.observed_through_output_seq,
        provider_id: identity.provider_id,
        conversation_id: identity.conversation_id,
        source: match identity.source {
            ProviderConversationIdentitySource::LaunchRequest => "launch_request",
            ProviderConversationIdentitySource::ProviderEvent => "provider_event",
        },
    }
}

pub(crate) fn project_working_directory(
    working_directory: WorkingDirectoryDescriptor,
) -> ObserverWorkingDirectory {
    ObserverWorkingDirectory {
        terminal_epoch: working_directory.terminal_epoch,
        observed_through_output_seq: working_directory.observed_through_output_seq,
        path: working_directory.path,
        source: match working_directory.source {
            WorkingDirectorySource::LaunchFallback => "launch_fallback",
            WorkingDirectorySource::Osc7 => "osc7",
            WorkingDirectorySource::ProcessInspection => "process_inspection",
        },
    }
}
