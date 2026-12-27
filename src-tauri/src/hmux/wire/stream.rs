use std::collections::VecDeque;

use hmux_client::{
    AgentRuntimeLifecycle, AgentRuntimeStateDescriptor, ClientError, FrameBody,
    ProviderConversationIdentityDescriptor, RetryDirective,
    project_agent_identity as project_agent_identity_descriptor,
    project_agent_runtime_state as project_agent_runtime_state_descriptor,
    project_provider_conversation_identity as project_provider_conversation_identity_descriptor,
    project_working_directory_projection as project_working_directory_descriptor,
};
use serde::Serialize;

use super::observer::{
    ObserverAgentIdentity, ObserverAgentRuntimeState, ObserverProviderConversationIdentity,
    ObserverWorkingDirectory, project_agent_identity, project_agent_runtime_state,
    project_provider_conversation_identity, project_working_directory,
};
use super::session::SessionSummary;
use crate::structured_terminal_access::{AttachedStream, StructuredTerminalDelivery};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StructuredTerminalAttachReceipt {
    pub(crate) terminal_epoch: String,
    pub(crate) through_output_seq: String,
    pub(crate) state_revision: String,
    pub(crate) initial_delivery_record_count: usize,
    pub(crate) selected_capabilities: Vec<String>,
    /// Tauri-adapter command duration. This is not part of the Hmux protocol.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) backend_command_us: Option<u64>,
    /// How many cells the terminal may have for its Host to show it, when the
    /// Host refused a larger one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_cells: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) session: Option<SessionSummary>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StructuredTerminalAttachFailure {
    code: String,
    message: String,
    retry_directive: RetryDirective,
}

impl StructuredTerminalAttachFailure {
    pub(crate) fn adapter(code: &'static str, message: impl Into<String>) -> Self {
        // Whatever attached the surface before is letting go of it: a pane
        // that turns between its terminal and what stands for it, for one.
        let retry_directive = if code == "hmux_structured_attach_conflict" {
            RetryDirective::RetryAfterResync
        } else {
            RetryDirective::Never
        };
        Self {
            code: code.into(),
            message: message.into(),
            retry_directive,
        }
    }
}

impl From<String> for StructuredTerminalAttachFailure {
    fn from(message: String) -> Self {
        Self::adapter("hmux_structured_attach_failed", message)
    }
}

impl From<ClientError> for StructuredTerminalAttachFailure {
    fn from(error: ClientError) -> Self {
        let retry_directive = error.retry_directive();
        Self {
            code: error.code().to_owned(),
            message: error.to_string(),
            retry_directive,
        }
    }
}

/// The unsent text that holds the agent's prompts back, for this pane's
/// person to send or clear (`DraftResolutionInputIntent`). Only the pane's
/// own terminal stream carries it, beside the runtime state rather than
/// inside it: session listings, the store and the window mirror keep the
/// count alone, so the person's text stays with the terminal it is in.
/// `Debug` never prints the text.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub(crate) struct ObserverHeldDraft {
    /// Decimal, like every other u64 the frontend reads.
    revision: String,
    preview: String,
}

impl std::fmt::Debug for ObserverHeldDraft {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ObserverHeldDraft")
            .field("revision", &self.revision)
            .field("preview_chars", &self.preview.chars().count())
            .finish()
    }
}

fn held_draft(state: &AgentRuntimeStateDescriptor) -> Option<ObserverHeldDraft> {
    if state.lifecycle != AgentRuntimeLifecycle::Running {
        return None;
    }
    let draft = state.held_prompts.as_ref()?.draft.as_ref()?;
    Some(ObserverHeldDraft {
        revision: draft.revision.to_string(),
        preview: draft.preview.clone(),
    })
}

/// One pane-stream record of the agent's runtime state, with the draft that
/// holds its prompts beside it.
fn agent_runtime_state_record<'a>(state: AgentRuntimeStateDescriptor) -> AdapterRecord<'a> {
    let held_draft = held_draft(&state).map(Box::new);
    AdapterRecord::AgentRuntimeState {
        state: project_agent_runtime_state(state),
        held_draft,
    }
}

/// One JSON record of a pane's structured terminal stream. Terminal-state
/// records travel as their binary envelopes; everything else is one of these.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum AdapterRecord<'a> {
    Control {
        body: &'a FrameBody,
    },
    AgentIdentity {
        identity: ObserverAgentIdentity,
    },
    AgentRuntimeState {
        state: ObserverAgentRuntimeState,
        /// Boxed: few records carry one, and every record is this size.
        #[serde(rename = "heldDraft", skip_serializing_if = "Option::is_none")]
        held_draft: Option<Box<ObserverHeldDraft>>,
    },
    WorkingDirectory {
        /// Explicit rename: the container's `rename_all` renames variants, not
        /// struct-variant fields.
        #[serde(rename = "workingDirectory")]
        working_directory: ObserverWorkingDirectory,
    },
    ProviderConversationIdentity {
        identity: ObserverProviderConversationIdentity,
    },
    Closed {
        code: &'a str,
        message: String,
        /// Explicit rename: the container's `rename_all` renames variants, not
        /// struct-variant fields, so an unrenamed field would ship as
        /// `retry_directive` and the frontend would never see the posture.
        #[serde(rename = "retryDirective")]
        retry_directive: RetryDirective,
    },
}

pub(crate) fn project_control_record(body: &FrameBody) -> Result<AdapterRecord<'_>, String> {
    Ok(match body {
        FrameBody::AgentIdentity(identity) => AdapterRecord::AgentIdentity {
            identity: project_agent_identity(project_agent_identity_descriptor(identity.clone())),
        },
        FrameBody::AgentRuntimeState(state) => agent_runtime_state_record(
            project_agent_runtime_state_descriptor(state.clone())
                .map_err(|error| format!("{}: {error}", error.code()))?,
        ),
        FrameBody::WorkingDirectory(projection) => AdapterRecord::WorkingDirectory {
            working_directory: project_working_directory(project_working_directory_descriptor(
                projection.clone(),
            )),
        },
        FrameBody::ProviderConversationIdentity(identity) => {
            AdapterRecord::ProviderConversationIdentity {
                identity: project_provider_conversation_identity(
                    project_provider_conversation_identity_descriptor(identity.clone()),
                ),
            }
        }
        body => AdapterRecord::Control { body },
    })
}

/// One encoded record a pull hands the WebView, and whether it ends the
/// stream.
pub(crate) struct StructuredTerminalPullRecord {
    pub(crate) encoded: Vec<u8>,
    pub(crate) terminal: bool,
}

fn encode_json(record: &impl Serialize) -> Result<Vec<u8>, String> {
    serde_json::to_vec(record)
        .map_err(|error| format!("encode structured terminal record failed: {error}"))
}

/// The records a new attachment replays before its live stream: the Host's
/// agent identity, runtime state, working directory and conversation
/// identity, then the initial terminal-state records this delivery forwards.
/// The caller observes the conversation identity before it is encoded.
pub(crate) fn encode_initial_records(
    stream: &AttachedStream,
    delivery: &StructuredTerminalDelivery,
    observe_conversation_identity: impl FnOnce(&ProviderConversationIdentityDescriptor),
) -> Result<VecDeque<Vec<u8>>, String> {
    let mut records = VecDeque::new();
    let AttachedStream::Viewport(surface) = stream else {
        // The state seed follows the ack as ordinary control records.
        return Ok(records);
    };
    if let Some(identity) = surface.initial_agent_identity().cloned() {
        records.push_back(encode_json(&AdapterRecord::AgentIdentity {
            identity: project_agent_identity(identity),
        })?);
    }
    if let Some(state) = surface.initial_agent_runtime_state().cloned() {
        records.push_back(encode_json(&agent_runtime_state_record(state))?);
    }
    if let Some(working_directory) = surface.initial_working_directory().cloned() {
        records.push_back(encode_json(&AdapterRecord::WorkingDirectory {
            working_directory: project_working_directory(working_directory),
        })?);
    }
    if let Some(identity) = surface.initial_provider_conversation_identity().cloned() {
        observe_conversation_identity(&identity);
        records.push_back(encode_json(&AdapterRecord::ProviderConversationIdentity {
            identity: project_provider_conversation_identity(identity),
        })?);
    }
    records.extend(delivery.initial_terminal_records(surface).iter().cloned());
    Ok(records)
}

pub(crate) fn encode_control_pull_record(
    body: &FrameBody,
) -> Result<StructuredTerminalPullRecord, String> {
    Ok(StructuredTerminalPullRecord {
        encoded: encode_json(&project_control_record(body)?)?,
        terminal: matches!(body, FrameBody::Exit(_) | FrameBody::Error(_)),
    })
}

/// The final record of a stream the client connection ended. The posture is
/// the one the client boundary owns; re-deriving it downstream from the code
/// string is what `hmux_client`'s error contract forbids.
///
/// A terminal that got too large for its Host is the exception: the Host can
/// only refuse it, but a pane that attaches again makes it smaller first. It
/// has a code of its own, because a pane does that only so many times.
pub(crate) fn encode_closed_pull_record(error: &ClientError) -> StructuredTerminalPullRecord {
    let (code, retry) = if error.is_terminal_too_large_to_show() {
        ("hmux_terminal_too_large", RetryDirective::Reconnect)
    } else {
        (error.code(), error.retry_directive())
    };
    StructuredTerminalPullRecord {
        encoded: encode_closed_record(code, error.to_string(), retry),
        terminal: true,
    }
}

pub(crate) fn encode_closed_record(
    code: &str,
    message: String,
    retry_directive: RetryDirective,
) -> Vec<u8> {
    serde_json::to_vec(&AdapterRecord::Closed {
        code,
        message,
        retry_directive,
    })
    .unwrap_or_else(|_| {
        br#"{"kind":"closed","code":"hmux_adapter_encoding_failed","retryDirective":"never"}"#
            .to_vec()
    })
}
