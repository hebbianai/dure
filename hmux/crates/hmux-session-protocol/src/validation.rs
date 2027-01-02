use super::{
    ControlReceiptState, DismissLimitMenuRefusal, DismissLimitMenuState, FrameBody, Hello,
    HelloAck, InputReceiptState, ManagedProviderStopReceiptState, OperationReceiptReason,
    ProcessProof, ProtocolVersion, ResizeReceiptState, SessionFence,
    StandaloneTerminateReceiptState, VersionRange, WireFrame,
};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameLimits {
    pub max_frame_bytes: usize,
    pub max_identifier_bytes: usize,
    pub max_capabilities: usize,
    pub max_capability_bytes: usize,
    pub max_capability_token_bytes: usize,
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    pub max_snapshot_bytes: usize,
    pub max_message_bytes: usize,
    pub max_reason_bytes: usize,
    pub max_working_directory_bytes: usize,
    pub max_execution_target_bytes: usize,
    pub max_rows: u16,
    pub max_columns: u16,
    pub max_cells: usize,
}

/// The largest frame the protocol will ever move, as a `const` so a caller that
/// must budget time or memory for one can name it without constructing
/// [`FrameLimits`]. `hmux-client` derives its frame-completion deadline from it.
pub const DEFAULT_MAX_FRAME_BYTES: usize = 1024 * 1024;

impl Default for FrameLimits {
    fn default() -> Self {
        Self {
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            max_identifier_bytes: 256,
            max_capabilities: crate::MAX_ACCEPTED_CAPABILITIES_V1,
            max_capability_bytes: 128,
            max_capability_token_bytes: 512,
            max_input_bytes: 64 * 1024,
            max_output_bytes: 64 * 1024,
            // JSON/base64 expands binary data by one third. Keep enough room
            // inside the 1 MiB frame for a maximally bounded fence and metadata.
            max_snapshot_bytes: 700 * 1024,
            max_message_bytes: 1024,
            max_reason_bytes: 1024,
            max_working_directory_bytes: 4096,
            max_execution_target_bytes: 512,
            max_rows: 512,
            max_columns: 1024,
            max_cells: 256 * 1024,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FrameValidationError {
    Empty {
        field: &'static str,
    },
    TooLong {
        field: &'static str,
        actual: usize,
        maximum: usize,
    },
    TooMany {
        field: &'static str,
        actual: usize,
        maximum: usize,
    },
    OutOfRange {
        field: &'static str,
    },
    Inconsistent {
        field: &'static str,
    },
}

impl fmt::Display for FrameValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty { field } => write!(formatter, "{field} must not be empty"),
            Self::TooLong {
                field,
                actual,
                maximum,
            } => write!(
                formatter,
                "{field} length {actual} exceeds maximum {maximum}"
            ),
            Self::TooMany {
                field,
                actual,
                maximum,
            } => write!(
                formatter,
                "{field} count {actual} exceeds maximum {maximum}"
            ),
            Self::OutOfRange { field } => write!(formatter, "{field} is out of range"),
            Self::Inconsistent { field } => write!(formatter, "{field} is inconsistent"),
        }
    }
}

impl std::error::Error for FrameValidationError {}

impl WireFrame {
    pub fn validate(&self, limits: &FrameLimits) -> Result<(), FrameValidationError> {
        validate_version(self.protocol_version, "protocol_version")?;
        if self.frame_id == 0 {
            return Err(out_of_range("frame_id"));
        }
        validate_body(&self.body, self.protocol_version, limits)
    }
}

fn validate_body(
    body: &FrameBody,
    envelope_version: ProtocolVersion,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    match body {
        FrameBody::Hello(frame) => validate_hello(frame, limits),
        FrameBody::HelloAck(frame) => validate_hello_ack(frame, envelope_version, limits),
        FrameBody::ScreenSnapshot(frame) => {
            validate_fence(&frame.fence, limits)?;
            validate_dimensions(frame.rows, frame.columns, limits)?;
            if let Some(recovered) = &frame.recovered_presentation {
                validate_fence(&recovered.source_fence, limits)?;
                if recovered.captured_unix_ms == 0
                    || recovered.source_fence.workspace_id != frame.fence.workspace_id
                    || recovered.source_fence.runner_principal != frame.fence.runner_principal
                    || recovered.source_fence.terminal_epoch == frame.fence.terminal_epoch
                {
                    return Err(inconsistent("screen_snapshot.recovered_presentation"));
                }
            }
            if let Some(projection) = &frame.working_directory {
                validate_working_directory_projection(
                    projection,
                    &frame.fence.terminal_epoch,
                    frame.sequence_through,
                    limits,
                )?;
            }
            if let Some(projection) = &frame.execution_location {
                validate_execution_location_projection(
                    projection,
                    &frame.fence.terminal_epoch,
                    frame.sequence_through,
                    limits,
                )?;
            }
            if let Some(projection) = &frame.agent_identity {
                validate_agent_identity_projection(
                    projection,
                    &frame.fence.terminal_epoch,
                    frame.sequence_through,
                )?;
            }
            if let Some(projection) = &frame.agent_runtime_state {
                validate_agent_runtime_state_projection(
                    projection,
                    &frame.fence.terminal_epoch,
                    frame.sequence_through,
                    limits,
                )?;
            }
            if frame.semantic_idle_ms.is_some()
                && (frame.controller_input_pending != Some(false)
                    || !frame
                        .agent_runtime_state
                        .as_ref()
                        .is_some_and(|state| state.is_semantically_quiescent()))
            {
                return Err(inconsistent("screen_snapshot.semantic_idle_ms"));
            }
            if frame
                .process_load
                .is_some_and(|load| load.process_count == 0 || load.window_ms == 0)
            {
                return Err(inconsistent("screen_snapshot.process_load"));
            }
            if let Some(projection) = &frame.provider_conversation_identity {
                validate_provider_conversation_identity_projection(
                    projection,
                    &frame.fence,
                    frame.sequence_through,
                    limits,
                )?;
            }
            if let Some(in_reply_to) = &frame.in_reply_to_request_id {
                bounded_text(
                    "screen_snapshot.in_reply_to_request_id",
                    in_reply_to,
                    limits.max_identifier_bytes,
                    false,
                )?;
            }
            bounded_bytes(
                "screen_snapshot.repaint_bytes",
                &frame.repaint_bytes,
                limits.max_snapshot_bytes,
                false,
            )
        }
        FrameBody::ScreenSnapshotRequest(frame) => {
            bounded_text(
                "screen_snapshot_request.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            validate_fence(&frame.expected_fence, limits)
        }
        FrameBody::OutputDelta(frame) => {
            bounded_text(
                "output_delta.terminal_epoch",
                &frame.terminal_epoch,
                limits.max_identifier_bytes,
                false,
            )?;
            if frame.output_seq == 0 {
                return Err(out_of_range("output_delta.output_seq"));
            }
            match (frame.rows, frame.columns) {
                (Some(rows), Some(columns)) => validate_dimensions(rows, columns, limits)?,
                (None, None) => {}
                _ => return Err(inconsistent("output_delta.geometry")),
            }
            if let Some(projection) = &frame.working_directory {
                validate_working_directory_projection(
                    projection,
                    &frame.terminal_epoch,
                    frame.output_seq,
                    limits,
                )?;
            }
            if let Some(projection) = &frame.execution_location {
                validate_execution_location_projection(
                    projection,
                    &frame.terminal_epoch,
                    frame.output_seq,
                    limits,
                )?;
            }
            if let Some(projection) = &frame.agent_identity {
                validate_agent_identity_projection(
                    projection,
                    &frame.terminal_epoch,
                    frame.output_seq,
                )?;
            }
            bounded_bytes(
                "output_delta.bytes",
                &frame.bytes,
                limits.max_output_bytes,
                false,
            )
        }
        FrameBody::WorkingDirectory(frame) => validate_working_directory_projection(
            frame,
            &frame.terminal_epoch,
            frame.observed_through_output_seq,
            limits,
        ),
        FrameBody::AgentIdentity(frame) => bounded_text(
            "agent_identity.terminal_epoch",
            &frame.terminal_epoch,
            limits.max_identifier_bytes,
            false,
        ),
        FrameBody::AgentRuntimeState(frame) => validate_agent_runtime_state_projection(
            frame,
            &frame.terminal_epoch,
            frame.observed_through_output_seq,
            limits,
        ),
        FrameBody::ProviderConversationIdentity(frame) => {
            validate_provider_conversation_identity_projection(
                frame,
                &frame.fence,
                frame.observed_through_output_seq,
                limits,
            )
        }
        FrameBody::ReplayGap(frame) => {
            bounded_text(
                "replay_gap.terminal_epoch",
                &frame.cursor.terminal_epoch,
                limits.max_identifier_bytes,
                false,
            )?;
            let requested_next = frame.cursor.after_output_seq.saturating_add(1);
            if requested_next >= frame.earliest_retained_output_seq
                || frame.earliest_retained_output_seq > frame.current_output_seq.saturating_add(1)
            {
                return Err(inconsistent("replay_gap.sequence_range"));
            }
            Ok(())
        }
        FrameBody::Input(frame) => {
            bounded_text(
                "input.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            bounded_bytes("input.bytes", &frame.bytes, limits.max_input_bytes, false)
        }
        FrameBody::InputReceipt(frame) => {
            bounded_text(
                "input_receipt.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            validate_input_receipt_detail(frame.detail.as_deref())?;
            validate_input_receipt_reason(frame.state, frame.reason)
        }
        FrameBody::Resize(frame) => {
            bounded_text(
                "resize.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            validate_dimensions(frame.rows, frame.columns, limits)
        }
        FrameBody::ResizeReceipt(frame) => {
            bounded_text(
                "resize_receipt.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            validate_resize_receipt(frame, limits)
        }
        FrameBody::StandaloneTerminate(frame) => bounded_text(
            "standalone_terminate.request_id",
            &frame.request_id,
            limits.max_identifier_bytes,
            false,
        ),
        FrameBody::StandaloneTerminateReceipt(frame) => {
            bounded_text(
                "standalone_terminate_receipt.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            validate_standalone_terminate_receipt(frame)
        }
        FrameBody::ManagedProviderStop(frame) => {
            bounded_text(
                "managed_provider_stop.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            if let Some(expected) = &frame.expected_quiescence {
                bounded_text(
                    "managed_provider_stop.expected_quiescence.terminal_epoch",
                    &expected.terminal_epoch,
                    limits.max_identifier_bytes,
                    false,
                )?;
                if expected.runtime_revision == 0 {
                    return Err(out_of_range(
                        "managed_provider_stop.expected_quiescence.runtime_revision",
                    ));
                }
            }
            if let Some(expected) = &frame.expected_conversation {
                bounded_text(
                    "managed_provider_stop.expected_conversation.provider_id",
                    &expected.provider_id,
                    limits.max_identifier_bytes,
                    false,
                )?;
                if let Some(conversation_id) = &expected.conversation_id {
                    bounded_text(
                        "managed_provider_stop.expected_conversation.conversation_id",
                        conversation_id,
                        limits.max_identifier_bytes,
                        false,
                    )?;
                }
            }
            Ok(())
        }
        FrameBody::ManagedProviderStopReceipt(frame) => {
            bounded_text(
                "managed_provider_stop_receipt.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            validate_managed_provider_stop_receipt(frame)
        }
        FrameBody::DismissLimitMenu(frame) => {
            request_id("dismiss_limit_menu.request_id", &frame.request_id, limits)
        }
        FrameBody::DismissLimitMenuReceipt(frame) => {
            request_id(
                "dismiss_limit_menu_receipt.request_id",
                &frame.request_id,
                limits,
            )?;
            let valid = matches!(
                (frame.state, frame.reason),
                (DismissLimitMenuState::Written, None)
                    | (
                        DismissLimitMenuState::Refused,
                        Some(
                            DismissLimitMenuRefusal::NotOpen
                                | DismissLimitMenuRefusal::PersonActive
                                | DismissLimitMenuRefusal::Cooldown
                                | DismissLimitMenuRefusal::PasteOpen
                                | DismissLimitMenuRefusal::HostExiting
                                | DismissLimitMenuRefusal::AuthorizationDenied
                                | DismissLimitMenuRefusal::Unknown,
                        ),
                    )
                    | (
                        DismissLimitMenuState::Failed,
                        Some(
                            DismissLimitMenuRefusal::PtyWriteFailed
                                | DismissLimitMenuRefusal::Unknown,
                        ),
                    )
            );
            if !valid {
                return Err(inconsistent("dismiss_limit_menu_receipt.reason"));
            }
            Ok(())
        }
        FrameBody::ManagedAuthorizationGrantRequest(frame) => request_id(
            "managed_authorization_grant_request.request_id",
            &frame.request_id,
            limits,
        ),
        FrameBody::ManagedAuthorizationGrantReceipt(frame) => {
            bounded_text(
                "managed_authorization_grant_receipt.request_id",
                &frame.request_id,
                limits.max_identifier_bytes,
                false,
            )?;
            bounded_text(
                "managed_authorization_grant_receipt.authorization_proof_reference",
                &frame.authorization_proof_reference,
                limits.max_capability_token_bytes,
                false,
            )
        }
        FrameBody::AgentStateReport(frame) => validate_agent_state_report(frame, limits),
        FrameBody::AgentStateReportReceipt(frame) => {
            request_id(
                "agent_state_report_receipt.request_id",
                &frame.request_id,
                limits,
            )?;
            if let Some(projection) = &frame.provider_conversation_identity {
                validate_provider_conversation_identity_projection(
                    projection,
                    &projection.fence,
                    u64::MAX,
                    limits,
                )?;
            }
            Ok(())
        }
        FrameBody::AgentQuestionWait(frame) => {
            request_id("agent_question_wait.request_id", &frame.request_id, limits)
        }
        FrameBody::AgentQuestionWaitResult(frame) => request_id(
            "agent_question_wait_result.request_id",
            &frame.request_id,
            limits,
        ),
        FrameBody::ControlRequest(frame) => {
            request_id("control_request.request_id", &frame.request_id, limits)
        }
        FrameBody::ControlRelease(frame) => {
            request_id("control_release.request_id", &frame.request_id, limits)
        }
        FrameBody::ControlReceipt(frame) => {
            request_id("control_receipt.request_id", &frame.request_id, limits)?;
            validate_control_receipt(frame)
        }
        FrameBody::SessionRetirementRequest(frame) => {
            request_id(
                "session_retirement_request.request_id",
                &frame.request_id,
                limits,
            )?;
            validate_fence(&frame.expected_fence, limits)?;
            if let super::SessionRetirementAction::Configure {
                policy: Some(policy),
            } = frame.action
            {
                if !policy.is_valid() {
                    return Err(out_of_range("session_retirement_request.policy"));
                }
            }
            Ok(())
        }
        FrameBody::SessionRetirementReceipt(frame) => {
            request_id(
                "session_retirement_receipt.request_id",
                &frame.request_id,
                limits,
            )?;
            if frame.policy.is_some_and(|policy| !policy.is_valid()) {
                return Err(out_of_range("session_retirement_receipt.policy"));
            }
            let requires_reason = matches!(
                frame.state,
                super::SessionRetirementReceiptState::SessionPreserved
                    | super::SessionRetirementReceiptState::Refused
            );
            if requires_reason != frame.reason.is_some() {
                return Err(inconsistent("session_retirement_receipt.reason"));
            }
            Ok(())
        }
        FrameBody::Detach(frame) => optional_text(
            "detach.reason",
            frame.reason.as_deref(),
            limits.max_reason_bytes,
        ),
        FrameBody::Exit(frame) => {
            if frame.exit_code.is_none() && frame.platform_status.is_none() {
                return Err(inconsistent("exit.status"));
            }
            optional_text(
                "exit.platform_status",
                frame.platform_status.as_deref(),
                limits.max_reason_bytes,
            )?;
            bounded_text("exit.reason", &frame.reason, limits.max_reason_bytes, false)
        }
        FrameBody::Error(frame) => {
            optional_text(
                "error.origin_code",
                frame.origin_code.as_deref(),
                limits.max_identifier_bytes,
            )?;
            bounded_text(
                "error.message",
                &frame.message,
                limits.max_message_bytes,
                false,
            )?;
            optional_text(
                "error.required_capability",
                frame.required_capability.as_deref(),
                limits.max_capability_bytes,
            )?;
            if let Some(range) = frame.supported_versions {
                validate_version_range(range, "error.supported_versions")?;
            }
            optional_text(
                "error.in_reply_to_request_id",
                frame.in_reply_to_request_id.as_deref(),
                limits.max_identifier_bytes,
            )
        }
    }
}

fn validate_working_directory_projection(
    projection: &super::WorkingDirectoryProjection,
    terminal_epoch: &str,
    maximum_sequence: u64,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    if projection.terminal_epoch != terminal_epoch
        || projection.observed_through_output_seq > maximum_sequence
    {
        return Err(inconsistent("working_directory.fence_or_sequence"));
    }
    bounded_text(
        "working_directory.path",
        &projection.path,
        limits.max_working_directory_bytes,
        false,
    )?;
    if projection.path.chars().any(char::is_control) {
        return Err(inconsistent("working_directory.path"));
    }
    Ok(())
}

fn validate_execution_location_projection(
    projection: &super::ExecutionLocationProjection,
    terminal_epoch: &str,
    maximum_sequence: u64,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    if projection.terminal_epoch != terminal_epoch
        || projection.observed_through_output_seq > maximum_sequence
    {
        return Err(inconsistent("execution_location.fence_or_sequence"));
    }
    if let super::ExecutionLocation::Ssh { target } = &projection.location {
        bounded_text(
            "execution_location.target",
            target,
            limits.max_execution_target_bytes,
            false,
        )?;
        if target.trim() != target
            || target
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(inconsistent("execution_location.target"));
        }
    }
    Ok(())
}

fn validate_agent_identity_projection(
    projection: &super::AgentIdentityProjection,
    terminal_epoch: &str,
    maximum_sequence: u64,
) -> Result<(), FrameValidationError> {
    if projection.terminal_epoch != terminal_epoch
        || projection.observed_through_output_seq > maximum_sequence
    {
        return Err(inconsistent("agent_identity.fence_or_sequence"));
    }
    Ok(())
}

fn validate_agent_runtime_state_projection(
    projection: &super::AgentRuntimeStateProjection,
    terminal_epoch: &str,
    maximum_sequence: u64,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    use super::{AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle};

    if projection
        .progress
        .as_ref()
        .is_some_and(|p| !p.report.is_valid() || p.quiet_threshold_ms == 0)
    {
        return Err(inconsistent("agent_runtime_state.progress"));
    }
    bounded_text(
        "agent_runtime_state.terminal_epoch",
        &projection.terminal_epoch,
        limits.max_identifier_bytes,
        false,
    )?;
    if projection.terminal_epoch != terminal_epoch
        || projection.observed_through_output_seq > maximum_sequence
    {
        return Err(inconsistent("agent_runtime_state.fence_or_sequence"));
    }
    if projection.revision == 0 {
        return Err(out_of_range("agent_runtime_state.revision"));
    }
    if projection.last_turn_by_person && projection.turn_completed_count == 0 {
        return Err(inconsistent("agent_runtime_state.last_turn_by_person"));
    }

    match (projection.attention, projection.attention_id.as_deref()) {
        (AgentRuntimeAttention::None, None) => {}
        (AgentRuntimeAttention::None, Some(_)) | (_, None) => {
            return Err(inconsistent("agent_runtime_state.attention_id"));
        }
        (_, Some(attention_id)) => bounded_text(
            "agent_runtime_state.attention_id",
            attention_id,
            limits.max_identifier_bytes,
            false,
        )?,
    }
    if projection.compacting_since_unix_ms.is_some()
        && projection.lifecycle != AgentRuntimeLifecycle::Running
    {
        return Err(inconsistent("agent_runtime_state.compacting_since_unix_ms"));
    }
    if projection.quiet_since_unix_ms.is_some()
        && (projection.lifecycle != AgentRuntimeLifecycle::Running
            || projection.activity != AgentRuntimeActivity::Working
            || projection.background_work
            || projection.compacting_since_unix_ms.is_some())
    {
        return Err(inconsistent("agent_runtime_state.quiet_since_unix_ms"));
    }
    if projection.attention_since_unix_ms.is_some() && projection.attention_id.is_none() {
        return Err(inconsistent("agent_runtime_state.attention_since_unix_ms"));
    }
    if projection.attention != AgentRuntimeAttention::None
        && projection.activity != AgentRuntimeActivity::Waiting
    {
        return Err(inconsistent("agent_runtime_state.attention_activity"));
    }
    if projection.lifecycle == AgentRuntimeLifecycle::Exited
        && (projection.activity != AgentRuntimeActivity::Waiting
            || projection.attention != AgentRuntimeAttention::None)
    {
        return Err(inconsistent("agent_runtime_state.exited"));
    }
    if projection.program_status.as_ref().is_some_and(|status| {
        projection.lifecycle != AgentRuntimeLifecycle::Running || !status.is_valid()
    }) {
        return Err(inconsistent("agent_runtime_state.program_status"));
    }
    if projection.background_work
        && (projection.lifecycle != AgentRuntimeLifecycle::Running
            || projection.activity != AgentRuntimeActivity::Working)
    {
        return Err(inconsistent("agent_runtime_state.background_work"));
    }
    if projection.scheduled_only && !projection.background_work {
        return Err(inconsistent("agent_runtime_state.scheduled_only"));
    }
    if projection.approval_request.as_ref().is_some_and(|request| {
        projection.attention != AgentRuntimeAttention::ApprovalRequired || !request.is_valid()
    }) {
        return Err(inconsistent("agent_runtime_state.approval_request"));
    }
    if projection.question_request.as_ref().is_some_and(|request| {
        projection.lifecycle != AgentRuntimeLifecycle::Running
            || projection.attention != AgentRuntimeAttention::InputRequired
            || projection.startup_gate.is_some()
            || !request.is_valid()
    }) {
        return Err(inconsistent("agent_runtime_state.question_request"));
    }
    if projection.turn_failure.is_some()
        && (projection.lifecycle != AgentRuntimeLifecycle::Running
            || projection.attention != AgentRuntimeAttention::Error)
    {
        return Err(inconsistent("agent_runtime_state.turn_failure"));
    }
    if projection.startup_gate.is_some()
        && (projection.lifecycle != AgentRuntimeLifecycle::Running
            || projection.attention != AgentRuntimeAttention::InputRequired)
    {
        return Err(inconsistent("agent_runtime_state.startup_gate"));
    }
    if projection.held_prompts.as_ref().is_some_and(|held| {
        projection.lifecycle != AgentRuntimeLifecycle::Running || !held.is_valid()
    }) {
        return Err(inconsistent("agent_runtime_state.held_prompts"));
    }
    // A reason a newer Host adds may ride beside another state; only the
    // ones this build knows are checked. Held prompts are a wait only while
    // the Host still counts some.
    if projection
        .input_reason
        .is_some_and(|reason| reason != crate::AgentInputReason::Unknown)
        && (projection.lifecycle != AgentRuntimeLifecycle::Running
            || projection.attention != AgentRuntimeAttention::InputRequired
            || (projection.input_reason == Some(crate::AgentInputReason::HeldPrompts)
                && projection.held_prompts.is_none()))
    {
        return Err(inconsistent("agent_runtime_state.input_reason"));
    }
    if projection.limit_menu_since_unix_ms.is_some()
        && projection.lifecycle != AgentRuntimeLifecycle::Running
    {
        return Err(inconsistent("agent_runtime_state.limit_menu_since_unix_ms"));
    }
    Ok(())
}

/// Whether a report without a completed turn may name one: the turn that a
/// resumed conversation had ended with, in a report that says nothing else.
fn names_resumed_turn(frame: &super::AgentStateReport) -> bool {
    frame.activity == super::AgentRuntimeActivity::Waiting
        && frame.attention == super::AgentRuntimeAttention::None
        && !frame.identity_only
        && !frame.background_work
        && frame.causality.is_none()
        && frame.progress.is_none()
        && frame.conversation_identity.is_none()
        && frame.startup_gate.is_none()
        && frame.resolved_startup_gate.is_none()
}

fn validate_agent_state_report(
    frame: &super::AgentStateReport,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    use super::{
        AGENT_STATE_REPORT_MAX_WORKING_TTL_MS, AgentRuntimeActivity, AgentRuntimeAttention,
    };

    if frame.compaction.is_some()
        && (frame.compaction == Some(super::AgentCompaction::Pending)
            && frame.activity != AgentRuntimeActivity::Waiting
            || frame.turn_completed
            || frame.identity_only
            || frame.background_work
            || frame.attention != AgentRuntimeAttention::None
            || frame.resolved_startup_gate.is_some())
    {
        return Err(inconsistent("agent_state_report.compaction"));
    }
    if frame.progress.as_ref().is_some_and(|p| !p.is_valid())
        || (frame.identity_only && frame.progress.is_some())
    {
        return Err(inconsistent("agent_state_report.progress"));
    }
    bounded_text(
        "agent_state_report.request_id",
        &frame.request_id,
        limits.max_identifier_bytes,
        false,
    )?;
    if let Some(completion_id) = &frame.turn_completion_id {
        bounded_text(
            "agent_state_report.turn_completion_id",
            completion_id,
            limits.max_identifier_bytes,
            false,
        )?;
        if !(frame.turn_completed || names_resumed_turn(frame))
            || !safe_opaque_identity(completion_id)
        {
            return Err(inconsistent("agent_state_report.turn_completion_id"));
        }
    }
    if frame.attention != AgentRuntimeAttention::None
        && frame.activity != AgentRuntimeActivity::Waiting
    {
        return Err(inconsistent("agent_state_report.attention_activity"));
    }
    if frame.background_work
        && (frame.identity_only
            || frame.turn_completed
            || frame.attention != AgentRuntimeAttention::None)
    {
        return Err(inconsistent("agent_state_report.background_work"));
    }
    if frame.scheduled_only
        && (!frame.background_work || frame.activity != AgentRuntimeActivity::Waiting)
    {
        return Err(inconsistent("agent_state_report.scheduled_only"));
    }
    if frame.startup_gate.is_some()
        && (frame.identity_only
            || frame.turn_completed
            || frame.background_work
            || frame.activity != AgentRuntimeActivity::Waiting
            || frame.attention != AgentRuntimeAttention::InputRequired)
    {
        return Err(inconsistent("agent_state_report.startup_gate"));
    }
    if frame.approval_request.as_ref().is_some_and(|request| {
        frame.identity_only
            || frame.turn_completed
            || frame.background_work
            || frame.activity != AgentRuntimeActivity::Waiting
            || frame.attention != AgentRuntimeAttention::ApprovalRequired
            || !request.is_valid()
    }) {
        return Err(inconsistent("agent_state_report.approval_request"));
    }
    if frame.question_request.as_ref().is_some_and(|request| {
        frame.identity_only
            || frame.turn_completed
            || frame.background_work
            || frame.activity != AgentRuntimeActivity::Waiting
            || frame.attention != AgentRuntimeAttention::InputRequired
            || frame.startup_gate.is_some()
            || !request.is_valid()
    }) {
        return Err(inconsistent("agent_state_report.question_request"));
    }
    if frame.turn_failure.is_some()
        && (frame.identity_only
            || frame.turn_completed
            || frame.background_work
            || frame.activity != AgentRuntimeActivity::Waiting
            || frame.attention != AgentRuntimeAttention::Error)
    {
        return Err(inconsistent("agent_state_report.turn_failure"));
    }
    if frame.resolved_startup_gate.is_some()
        && (frame.identity_only
            || frame.turn_completed
            || frame.background_work
            || frame.activity != AgentRuntimeActivity::Waiting
            || frame.attention != AgentRuntimeAttention::None)
    {
        return Err(inconsistent("agent_state_report.resolved_startup_gate"));
    }
    if let Some(causality) = &frame.causality {
        if causality.sequence == 0 {
            return Err(out_of_range("agent_state_report.causality.sequence"));
        }
        if let Some(work_id) = &causality.work_id {
            bounded_text(
                "agent_state_report.causality.work_id",
                work_id,
                limits.max_identifier_bytes,
                false,
            )?;
            if !safe_opaque_identity(work_id) {
                return Err(inconsistent("agent_state_report.causality.work_id"));
            }
        }
        if frame.identity_only
            || (frame.turn_completed
                && (causality.work_id.is_none() || causality.work_id != frame.turn_completion_id))
        {
            return Err(inconsistent("agent_state_report.causality"));
        }
    }
    if let Some(working_ttl_ms) = frame.working_ttl_ms {
        if working_ttl_ms == 0 || working_ttl_ms > AGENT_STATE_REPORT_MAX_WORKING_TTL_MS {
            return Err(out_of_range("agent_state_report.working_ttl_ms"));
        }
    }
    if let Some(identity) = &frame.conversation_identity {
        bounded_text(
            "agent_state_report.conversation_identity.provider_id",
            &identity.provider_id,
            limits.max_identifier_bytes,
            false,
        )?;
        bounded_text(
            "agent_state_report.conversation_identity.conversation_id",
            &identity.conversation_id,
            limits.max_identifier_bytes,
            false,
        )?;
        if !safe_opaque_identity(&identity.provider_id)
            || !safe_opaque_identity(&identity.conversation_id)
        {
            return Err(inconsistent(
                "agent_state_report.conversation_identity.identifier",
            ));
        }
        if let Some(fence) = &identity.expected_fence {
            validate_fence(fence, limits)?;
        }
        if let Some(previous) = &identity.previous_conversation_id {
            bounded_text(
                "agent_state_report.conversation_identity.previous_conversation_id",
                previous,
                limits.max_identifier_bytes,
                false,
            )?;
            if !safe_opaque_identity(previous)
                || previous == &identity.conversation_id
                || identity.expected_fence.is_none()
                || frame.identity_only
            {
                return Err(inconsistent("agent_state_report.conversation_continuation"));
            }
        }
    }
    if let Some(expected) = &frame.expected_observation {
        bounded_text(
            "agent_state_report.expected_observation.terminal_epoch",
            &expected.terminal_epoch,
            limits.max_identifier_bytes,
            false,
        )?;
        if expected.runtime_revision == 0 {
            return Err(out_of_range(
                "agent_state_report.expected_observation.runtime_revision",
            ));
        }
    }
    if frame.identity_only && frame.conversation_identity.is_none() {
        return Err(inconsistent(
            "agent_state_report.identity_only_conversation_identity",
        ));
    }
    if frame.identity_only && frame.expected_observation.is_some() {
        return Err(inconsistent(
            "agent_state_report.identity_only_expected_observation",
        ));
    }
    if frame.expected_observation.is_some() && frame.conversation_identity.is_some() {
        return Err(inconsistent(
            "agent_state_report.expected_observation_conversation_identity",
        ));
    }
    Ok(())
}

pub(crate) fn validate_provider_conversation_identity_projection(
    projection: &super::ProviderConversationIdentityProjection,
    fence: &SessionFence,
    maximum_sequence: u64,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    validate_fence(&projection.fence, limits)?;
    if projection.fence != *fence
        || projection.revision == 0
        || projection.observed_through_output_seq > maximum_sequence
    {
        return Err(inconsistent(
            "provider_conversation_identity.fence_revision_or_sequence",
        ));
    }
    for (field, value) in [
        (
            "provider_conversation_identity.provider_id",
            projection.provider_id.as_str(),
        ),
        (
            "provider_conversation_identity.conversation_id",
            projection.conversation_id.as_str(),
        ),
    ] {
        bounded_text(field, value, limits.max_identifier_bytes, false)?;
        if !safe_opaque_identity(value) {
            return Err(inconsistent(field));
        }
    }
    Ok(())
}

fn safe_opaque_identity(value: &str) -> bool {
    value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'+' | b'-')
    })
}

fn validate_hello(frame: &Hello, limits: &FrameLimits) -> Result<(), FrameValidationError> {
    validate_version_range(frame.supported_versions, "hello.supported_versions")?;
    validate_capabilities(&frame.requested_capabilities, limits, "hello.capabilities")?;
    validate_fence(&frame.expected_fence, limits)?;
    if let Some(cursor) = &frame.reconnect_cursor {
        bounded_text(
            "hello.cursor.terminal_epoch",
            &cursor.terminal_epoch,
            limits.max_identifier_bytes,
            false,
        )?;
        if cursor.terminal_epoch != frame.expected_fence.terminal_epoch {
            return Err(inconsistent("hello.cursor.terminal_epoch"));
        }
    }
    bounded_text(
        "hello.capability_token",
        &frame.capability_token,
        limits.max_capability_token_bytes,
        false,
    )?;
    optional_text(
        "hello.authorization_proof_reference",
        frame.authorization_proof_reference.as_deref(),
        limits.max_identifier_bytes,
    )
}

// The optional receipt detail names a bounded underlying failure class and
// must never carry prose or provider bytes across the wire, even from a remote
// peer. Enforce the same snake_case token shape the producer bounds so an
// untrusted frame cannot smuggle arbitrary text into a durable diagnostic.
fn validate_input_receipt_detail(detail: Option<&str>) -> Result<(), FrameValidationError> {
    let Some(detail) = detail else {
        return Ok(());
    };
    let valid = detail.len() >= 3
        && detail.len() <= 64
        && detail
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && detail
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_lowercase);
    if valid {
        Ok(())
    } else {
        Err(inconsistent("input_receipt.detail"))
    }
}

fn validate_input_receipt_reason(
    state: InputReceiptState,
    reason: Option<OperationReceiptReason>,
) -> Result<(), FrameValidationError> {
    use InputReceiptState::{Accepted, Failed, Refused, Released, Revoked, WrittenToPty};
    use OperationReceiptReason::{
        AuthorizationDenied, ControllerConflict, HostExiting, InputTooLarge, PtyWriteFailed,
        ResourceLimit, StaleControllerGeneration,
    };

    let valid = matches!(
        (state, reason),
        (Accepted | WrittenToPty | Released, None)
            | (
                Refused,
                Some(
                    ControllerConflict
                        | StaleControllerGeneration
                        | AuthorizationDenied
                        | InputTooLarge
                        | ResourceLimit
                        | HostExiting
                )
            )
            | (Revoked, Some(StaleControllerGeneration))
            | (Failed, Some(PtyWriteFailed | ResourceLimit | HostExiting))
    );
    if !valid {
        return Err(inconsistent("input_receipt.reason"));
    }
    Ok(())
}

fn validate_resize_receipt(
    frame: &super::ResizeReceipt,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    let applied = frame.state == ResizeReceiptState::AppliedToTerminal;
    if applied {
        let (Some(rows), Some(columns)) = (frame.rows, frame.columns) else {
            return Err(inconsistent("resize_receipt.applied_dimensions"));
        };
        validate_dimensions(rows, columns, limits)?;
    } else if frame.rows.is_some() || frame.columns.is_some() {
        return Err(inconsistent("resize_receipt.applied_dimensions"));
    }

    use OperationReceiptReason::{
        AuthorizationDenied, ControllerConflict, HostExiting, InvalidTerminalDimensions,
        PlatformResizeFailed, ResourceLimit, StaleControllerGeneration,
    };
    use ResizeReceiptState::{Accepted, AppliedToTerminal, Failed, Refused, Revoked};
    let valid_reason = matches!(
        (frame.state, frame.reason),
        (Accepted | AppliedToTerminal, None)
            | (
                Refused,
                Some(
                    ControllerConflict
                        | StaleControllerGeneration
                        | AuthorizationDenied
                        | InvalidTerminalDimensions
                        | ResourceLimit
                        | HostExiting
                )
            )
            | (Revoked, Some(StaleControllerGeneration))
            | (
                Failed,
                Some(PlatformResizeFailed | ResourceLimit | HostExiting)
            )
    );
    if !valid_reason {
        return Err(inconsistent("resize_receipt.reason"));
    }
    Ok(())
}

fn validate_standalone_terminate_receipt(
    frame: &super::StandaloneTerminateReceipt,
) -> Result<(), FrameValidationError> {
    use OperationReceiptReason::{AuthorizationDenied, HostExiting, ResourceLimit};
    use StandaloneTerminateReceiptState::{Accepted, Failed, Refused};

    let valid = matches!(
        (frame.state, frame.reason),
        (Accepted, None)
            | (Refused, Some(AuthorizationDenied | HostExiting))
            | (Failed, Some(ResourceLimit | HostExiting))
    );
    if valid {
        Ok(())
    } else {
        Err(inconsistent("standalone_terminate_receipt.reason"))
    }
}

fn validate_managed_provider_stop_receipt(
    frame: &super::ManagedProviderStopReceipt,
) -> Result<(), FrameValidationError> {
    use ManagedProviderStopReceiptState::{Accepted, Failed, Refused};
    use OperationReceiptReason::{
        AgentRuntimeChanged, AuthorizationDenied, HostExiting, ResourceLimit,
    };

    let valid = matches!(
        (frame.state, frame.reason),
        (Accepted, None)
            | (
                Refused,
                Some(AuthorizationDenied | HostExiting | AgentRuntimeChanged)
            )
            | (Failed, Some(ResourceLimit | HostExiting))
    );
    if valid {
        Ok(())
    } else {
        Err(inconsistent("managed_provider_stop_receipt.reason"))
    }
}

fn validate_control_receipt(frame: &super::ControlReceipt) -> Result<(), FrameValidationError> {
    // Why: a successful ownership transition increments the fence before the
    // Host accepts any mutation from the new posture. Refusal or failure must
    // preserve the old generation so it cannot accidentally mint authority.
    let changes_generation = matches!(
        frame.state,
        ControlReceiptState::Granted | ControlReceiptState::Released
    );
    if changes_generation && frame.controller_generation <= frame.previous_controller_generation {
        return Err(inconsistent("control_receipt.controller_generation"));
    }
    if !changes_generation && frame.controller_generation != frame.previous_controller_generation {
        return Err(inconsistent("control_receipt.controller_generation"));
    }

    use ControlReceiptState::{Failed, Granted, Refused, Released};
    use OperationReceiptReason::{
        AuthorizationDenied, ControllerConflict, HostExiting, ResourceLimit,
        StaleControllerGeneration,
    };
    let valid_reason = matches!(
        (frame.state, frame.reason),
        (Granted | Released, None)
            | (
                Refused,
                Some(ControllerConflict | StaleControllerGeneration | AuthorizationDenied)
            )
            | (Failed, Some(ResourceLimit | HostExiting))
    );
    if !valid_reason {
        return Err(inconsistent("control_receipt.reason"));
    }
    Ok(())
}

fn validate_hello_ack(
    frame: &HelloAck,
    envelope_version: ProtocolVersion,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    validate_version(frame.selected_version, "hello_ack.selected_version")?;
    if frame.selected_version != envelope_version {
        return Err(inconsistent("hello_ack.selected_version"));
    }
    validate_capabilities(
        &frame.selected_capabilities,
        limits,
        "hello_ack.capabilities",
    )?;
    validate_fence(&frame.actual_fence, limits)?;
    bounded_text(
        "hello_ack.host_build_version",
        &frame.host_build_version,
        limits.max_identifier_bytes,
        false,
    )?;
    validate_process_proof(&frame.host_process, limits, "hello_ack.host_process")?;
    if let Some(provider_process) = frame.provider_process.as_ref() {
        validate_process_proof(provider_process, limits, "hello_ack.provider_process")?;
    }
    if frame.earliest_retained_output_seq > frame.current_output_seq.saturating_add(1) {
        return Err(inconsistent("hello_ack.retained_sequence_range"));
    }
    Ok(())
}

pub(crate) fn validate_fence(
    fence: &SessionFence,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    if fence.channel_epoch == 0 {
        return Err(out_of_range("fence.channel_epoch"));
    }
    for (field, value) in [
        ("fence.workspace_id", fence.workspace_id.as_str()),
        ("fence.session_id", fence.session_id.as_str()),
        ("fence.runner_principal", fence.runner_principal.as_str()),
        ("fence.runner_instance", fence.runner_instance.as_str()),
        ("fence.host_instance_id", fence.host_instance_id.as_str()),
        ("fence.terminal_epoch", fence.terminal_epoch.as_str()),
    ] {
        bounded_text(field, value, limits.max_identifier_bytes, false)?;
    }
    Ok(())
}

pub(crate) fn validate_process_proof(
    proof: &ProcessProof,
    limits: &FrameLimits,
    field: &'static str,
) -> Result<(), FrameValidationError> {
    if proof.process_id == 0 {
        return Err(out_of_range(field));
    }
    bounded_text(
        field,
        &proof.start_marker,
        limits.max_identifier_bytes,
        false,
    )
}

fn request_id(
    field: &'static str,
    value: &str,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    bounded_text(field, value, limits.max_identifier_bytes, false)
}

pub(crate) fn bounded_text(
    field: &'static str,
    value: &str,
    maximum: usize,
    allow_empty: bool,
) -> Result<(), FrameValidationError> {
    if !allow_empty && value.is_empty() {
        return Err(FrameValidationError::Empty { field });
    }
    if value.len() > maximum {
        return Err(FrameValidationError::TooLong {
            field,
            actual: value.len(),
            maximum,
        });
    }
    Ok(())
}

fn bounded_bytes(
    field: &'static str,
    value: &[u8],
    maximum: usize,
    allow_empty: bool,
) -> Result<(), FrameValidationError> {
    if !allow_empty && value.is_empty() {
        return Err(FrameValidationError::Empty { field });
    }
    if value.len() > maximum {
        return Err(FrameValidationError::TooLong {
            field,
            actual: value.len(),
            maximum,
        });
    }
    Ok(())
}

fn optional_text(
    field: &'static str,
    value: Option<&str>,
    maximum: usize,
) -> Result<(), FrameValidationError> {
    value.map_or(Ok(()), |value| bounded_text(field, value, maximum, false))
}

fn validate_capabilities(
    capabilities: &[String],
    limits: &FrameLimits,
    field: &'static str,
) -> Result<(), FrameValidationError> {
    if capabilities.len() > limits.max_capabilities {
        return Err(FrameValidationError::TooMany {
            field,
            actual: capabilities.len(),
            maximum: limits.max_capabilities,
        });
    }
    for capability in capabilities {
        bounded_text(field, capability, limits.max_capability_bytes, false)?;
    }
    Ok(())
}

fn validate_dimensions(
    rows: u16,
    columns: u16,
    limits: &FrameLimits,
) -> Result<(), FrameValidationError> {
    if rows == 0 || rows > limits.max_rows {
        return Err(out_of_range("terminal.rows"));
    }
    if columns == 0 || columns > limits.max_columns {
        return Err(out_of_range("terminal.columns"));
    }
    if usize::from(rows) * usize::from(columns) > limits.max_cells {
        return Err(out_of_range("terminal.cells"));
    }
    Ok(())
}

fn validate_version(
    version: ProtocolVersion,
    field: &'static str,
) -> Result<(), FrameValidationError> {
    if version.major == 0 {
        return Err(out_of_range(field));
    }
    Ok(())
}

pub(crate) fn validate_version_range(
    range: VersionRange,
    field: &'static str,
) -> Result<(), FrameValidationError> {
    validate_version(range.minimum, field)?;
    validate_version(range.maximum, field)?;
    if range.minimum > range.maximum {
        return Err(inconsistent(field));
    }
    Ok(())
}

fn out_of_range(field: &'static str) -> FrameValidationError {
    FrameValidationError::OutOfRange { field }
}

fn inconsistent(field: &'static str) -> FrameValidationError {
    FrameValidationError::Inconsistent { field }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentIdentityProjection, AgentIdentitySource, AgentProvider, AgentRuntimeActivity,
        AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeStateProjection,
        AgentRuntimeStateSource, AttachMode, AuthorizationPosture, ControlReceipt, ControlRelease,
        ControlRequest, FrameCodec, InputReceipt, LifecycleState, OperationReceiptReason,
        OutputDelta, PROTOCOL_V1, ProcessLoadProjection, ReconnectCursor, ResizeReceipt,
        ScreenSnapshot, ScreenSnapshotEncoding, ScreenSnapshotRequest, StandaloneTerminateReceipt,
        WorkingDirectoryProjection, WorkingDirectorySource,
    };

    fn fence(identifier: &str) -> SessionFence {
        SessionFence {
            workspace_id: identifier.into(),
            session_id: identifier.into(),
            runner_principal: identifier.into(),
            runner_instance: identifier.into(),
            channel_epoch: 1,
            host_instance_id: identifier.into(),
            terminal_epoch: identifier.into(),
        }
    }

    fn frame(body: FrameBody) -> WireFrame {
        WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id: 1,
            body,
        }
    }

    #[test]
    fn reconnect_cursor_must_match_the_expected_terminal_epoch() {
        let hello = Hello {
            supported_versions: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            requested_capabilities: vec![],
            expected_fence: fence("terminal-current"),
            requested_mode: AttachMode::Observer,
            reconnect_cursor: Some(ReconnectCursor {
                terminal_epoch: "terminal-stale".into(),
                after_output_seq: 4,
            }),
            capability_token: "token".into(),
            authorization_proof_reference: None,
            initial_snapshot_profile: None,
            input_actor: None,
        };

        assert_eq!(
            frame(FrameBody::Hello(hello)).validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "hello.cursor.terminal_epoch",
            })
        );
    }

    #[test]
    fn hello_input_actor_is_additive_and_roundtrips() {
        let legacy = Hello {
            supported_versions: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            requested_capabilities: vec![],
            expected_fence: fence("terminal-current"),
            requested_mode: AttachMode::Controller,
            reconnect_cursor: None,
            capability_token: "token".into(),
            authorization_proof_reference: None,
            initial_snapshot_profile: None,
            input_actor: None,
        };
        let encoded_none = serde_json::to_string(&legacy).unwrap();
        assert!(!encoded_none.contains("input_actor"));
        let decoded_none: Hello = serde_json::from_str(&encoded_none).unwrap();
        assert_eq!(decoded_none.input_actor, None);

        for actor in [crate::InputActor::Person, crate::InputActor::Automated] {
            let hello = Hello {
                input_actor: Some(actor),
                ..legacy.clone()
            };
            let encoded = serde_json::to_string(&hello).unwrap();
            let decoded: Hello = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded.input_actor, Some(actor));
            assert!(
                frame(FrameBody::Hello(decoded))
                    .validate(&FrameLimits::default())
                    .is_ok()
            );
        }

        // A future client sending a new InputActor word must still attach cleanly.
        let mut future_json: serde_json::Value = serde_json::to_value(&legacy).unwrap();
        future_json["input_actor"] = serde_json::json!("scheduled_agent");
        let decoded_future: Hello = serde_json::from_value(future_json).unwrap();
        assert_eq!(decoded_future.input_actor, Some(crate::InputActor::Other));
        assert!(
            frame(FrameBody::Hello(decoded_future))
                .validate(&FrameLimits::default())
                .is_ok()
        );
    }

    #[test]
    fn hello_ack_selected_version_must_match_the_envelope() {
        let ack = HelloAck {
            selected_version: ProtocolVersion { major: 2, minor: 0 },
            selected_capabilities: vec![],
            actual_fence: fence("terminal-current"),
            host_build_version: "host-build".into(),
            lifecycle: LifecycleState::Observing,
            host_process: ProcessProof {
                process_id: 10,
                start_marker: "host-start".into(),
            },
            provider_process: Some(ProcessProof {
                process_id: 11,
                start_marker: "provider-start".into(),
            }),
            earliest_retained_output_seq: 0,
            current_output_seq: 0,
            controller_generation: 0,
            authorization_posture: AuthorizationPosture::DaemonAuthorized,
        };

        assert_eq!(
            frame(FrameBody::HelloAck(ack)).validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "hello_ack.selected_version",
            })
        );
    }

    #[test]
    fn zero_channel_epoch_is_not_a_complete_session_fence() {
        let mut incomplete = fence("terminal-current");
        incomplete.channel_epoch = 0;
        let request = ScreenSnapshotRequest {
            request_id: "snapshot-request".into(),
            expected_fence: incomplete,
            profile: None,
        };

        assert_eq!(
            frame(FrameBody::ScreenSnapshotRequest(request)).validate(&FrameLimits::default()),
            Err(FrameValidationError::OutOfRange {
                field: "fence.channel_epoch",
            })
        );
    }

    #[test]
    fn non_success_input_receipt_requires_a_stable_reason() {
        let refused = InputReceipt {
            request_id: "request".into(),
            controller_generation: 2,
            state: InputReceiptState::Refused,
            reason: None,
            detail: None,
        };
        let explained = InputReceipt {
            reason: Some(OperationReceiptReason::ControllerConflict),
            detail: None,
            ..refused.clone()
        };

        assert!(
            frame(FrameBody::InputReceipt(refused))
                .validate(&FrameLimits::default())
                .is_err()
        );
        assert!(
            frame(FrameBody::InputReceipt(explained))
                .validate(&FrameLimits::default())
                .is_ok()
        );
    }

    #[test]
    fn invalid_resize_can_be_reported_without_fake_applied_dimensions() {
        let refused = ResizeReceipt {
            request_id: "request".into(),
            controller_generation: 2,
            rows: None,
            columns: None,
            state: ResizeReceiptState::Refused,
            reason: Some(OperationReceiptReason::InvalidTerminalDimensions),
        };
        let applied = ResizeReceipt {
            rows: Some(24),
            columns: Some(80),
            state: ResizeReceiptState::AppliedToTerminal,
            reason: None,
            ..refused.clone()
        };

        assert!(
            frame(FrameBody::ResizeReceipt(refused))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert!(
            frame(FrameBody::ResizeReceipt(applied))
                .validate(&FrameLimits::default())
                .is_ok()
        );
    }

    #[test]
    fn standalone_termination_receipt_requires_a_reason_on_failure() {
        let failed = StandaloneTerminateReceipt {
            request_id: "terminate-1".into(),
            state: StandaloneTerminateReceiptState::Failed,
            reason: None,
        };
        let explained = StandaloneTerminateReceipt {
            reason: Some(OperationReceiptReason::HostExiting),
            ..failed.clone()
        };

        assert!(
            frame(FrameBody::StandaloneTerminateReceipt(failed))
                .validate(&FrameLimits::default())
                .is_err()
        );
        assert!(
            frame(FrameBody::StandaloneTerminateReceipt(explained))
                .validate(&FrameLimits::default())
                .is_ok()
        );
    }

    #[test]
    fn managed_provider_stop_receipt_requires_a_reason_on_failure() {
        let failed = crate::ManagedProviderStopReceipt {
            request_id: "stop-1".into(),
            state: ManagedProviderStopReceiptState::Failed,
            reason: None,
        };
        let explained = crate::ManagedProviderStopReceipt {
            reason: Some(OperationReceiptReason::HostExiting),
            ..failed.clone()
        };

        assert!(
            frame(FrameBody::ManagedProviderStopReceipt(failed))
                .validate(&FrameLimits::default())
                .is_err()
        );
        assert!(
            frame(FrameBody::ManagedProviderStopReceipt(explained))
                .validate(&FrameLimits::default())
                .is_ok()
        );

        let stale_quiescence = crate::ManagedProviderStopReceipt {
            request_id: "stop-stale-quiescence".into(),
            state: ManagedProviderStopReceiptState::Refused,
            reason: Some(OperationReceiptReason::AgentRuntimeChanged),
        };
        assert!(
            frame(FrameBody::ManagedProviderStopReceipt(stale_quiescence))
                .validate(&FrameLimits::default())
                .is_ok()
        );
    }

    #[test]
    fn dismiss_limit_menu_receipt_requires_reason_only_when_not_written() {
        use crate::DismissLimitMenuReceipt;

        assert!(
            frame(FrameBody::DismissLimitMenuReceipt(
                DismissLimitMenuReceipt {
                    request_id: "dismiss-1".into(),
                    state: DismissLimitMenuState::Written,
                    reason: None,
                }
            ))
            .validate(&FrameLimits::default())
            .is_ok()
        );
        assert!(
            frame(FrameBody::DismissLimitMenuReceipt(
                DismissLimitMenuReceipt {
                    request_id: "dismiss-1".into(),
                    state: DismissLimitMenuState::Written,
                    reason: Some(DismissLimitMenuRefusal::NotOpen),
                }
            ))
            .validate(&FrameLimits::default())
            .is_err()
        );
        for (state, reason, expected_ok) in [
            (DismissLimitMenuState::Refused, None, false),
            (DismissLimitMenuState::Failed, None, false),
            (
                DismissLimitMenuState::Refused,
                Some(DismissLimitMenuRefusal::PersonActive),
                true,
            ),
            (
                DismissLimitMenuState::Failed,
                Some(DismissLimitMenuRefusal::PtyWriteFailed),
                true,
            ),
            (
                DismissLimitMenuState::Failed,
                Some(DismissLimitMenuRefusal::PersonActive),
                false,
            ),
            (
                DismissLimitMenuState::Refused,
                Some(DismissLimitMenuRefusal::PtyWriteFailed),
                false,
            ),
        ] {
            assert_eq!(
                frame(FrameBody::DismissLimitMenuReceipt(
                    DismissLimitMenuReceipt {
                        request_id: "dismiss-1".into(),
                        state,
                        reason,
                    }
                ))
                .validate(&FrameLimits::default())
                .is_ok(),
                expected_ok,
                "state={state:?} reason={reason:?}"
            );
        }
    }

    #[test]
    fn receipt_reasons_must_match_the_operation_and_final_state() {
        let impossible = [
            frame(FrameBody::InputReceipt(InputReceipt {
                request_id: "input-request".into(),
                controller_generation: 2,
                state: InputReceiptState::Failed,
                reason: Some(OperationReceiptReason::PlatformResizeFailed),
                detail: None,
            })),
            frame(FrameBody::ResizeReceipt(ResizeReceipt {
                request_id: "resize-request".into(),
                controller_generation: 2,
                rows: None,
                columns: None,
                state: ResizeReceiptState::Refused,
                reason: Some(OperationReceiptReason::PlatformResizeFailed),
            })),
            frame(FrameBody::ControlReceipt(ControlReceipt {
                request_id: "control-request".into(),
                previous_controller_generation: 2,
                controller_generation: 2,
                state: ControlReceiptState::Failed,
                reason: Some(OperationReceiptReason::InputTooLarge),
            })),
        ];

        for receipt in impossible {
            assert!(receipt.validate(&FrameLimits::default()).is_err());
        }
    }

    #[test]
    fn failure_receipts_accept_only_their_operation_specific_reasons() {
        let valid = [
            frame(FrameBody::InputReceipt(InputReceipt {
                request_id: "input-request".into(),
                controller_generation: 2,
                state: InputReceiptState::Failed,
                reason: Some(OperationReceiptReason::PtyWriteFailed),
                detail: None,
            })),
            frame(FrameBody::ResizeReceipt(ResizeReceipt {
                request_id: "resize-request".into(),
                controller_generation: 2,
                rows: None,
                columns: None,
                state: ResizeReceiptState::Failed,
                reason: Some(OperationReceiptReason::PlatformResizeFailed),
            })),
            frame(FrameBody::ControlReceipt(ControlReceipt {
                request_id: "control-request".into(),
                previous_controller_generation: 2,
                controller_generation: 2,
                state: ControlReceiptState::Failed,
                reason: Some(OperationReceiptReason::ResourceLimit),
            })),
        ];

        for receipt in valid {
            assert!(receipt.validate(&FrameLimits::default()).is_ok());
        }
    }

    #[test]
    fn input_receipt_detail_is_a_bounded_token_and_survives_the_wire() {
        // A bounded snake_case detail is accepted and round-trips through the codec.
        let codec = FrameCodec::new(FrameLimits::default());
        let receipt = frame(FrameBody::InputReceipt(InputReceipt {
            request_id: "input-request".into(),
            controller_generation: 2,
            state: InputReceiptState::Failed,
            reason: Some(OperationReceiptReason::PtyWriteFailed),
            detail: Some("terminal_input_write_timeout".into()),
        }));
        assert!(receipt.validate(&FrameLimits::default()).is_ok());
        let encoded = codec.encode(&receipt).unwrap();
        let decoded = codec.decode(&encoded).unwrap();
        let FrameBody::InputReceipt(decoded) = decoded.body else {
            panic!("expected input receipt")
        };
        assert_eq!(
            decoded.detail.as_deref(),
            Some("terminal_input_write_timeout")
        );

        // Prose or an oversized value from an untrusted peer is rejected.
        for bad in [
            "wrote the instruction",
            "UPPER",
            "x",
            "1abc",
            "_abc",
            &"a".repeat(65),
        ] {
            let poisoned = frame(FrameBody::InputReceipt(InputReceipt {
                request_id: "input-request".into(),
                controller_generation: 2,
                state: InputReceiptState::Failed,
                reason: Some(OperationReceiptReason::PtyWriteFailed),
                detail: Some(bad.into()),
            }));
            assert!(
                poisoned.validate(&FrameLimits::default()).is_err(),
                "must reject detail {bad}"
            );
        }
    }

    #[test]
    fn control_request_and_release_are_bounded_protocol_frames() {
        let codec = FrameCodec::new(FrameLimits::default());
        for body in [
            FrameBody::ControlRequest(ControlRequest {
                request_id: "control-request".into(),
                expected_controller_generation: 5,
            }),
            FrameBody::ControlRelease(ControlRelease {
                request_id: "control-release".into(),
                controller_generation: 6,
            }),
        ] {
            let wire = frame(body);
            assert_eq!(codec.decode(&codec.encode(&wire).unwrap()).unwrap(), wire);
        }
    }

    #[test]
    fn control_receipt_correlates_success_and_advances_generation() {
        let granted = ControlReceipt {
            request_id: "control-request".into(),
            previous_controller_generation: 5,
            controller_generation: 6,
            state: ControlReceiptState::Granted,
            reason: None,
        };
        let stale_success = ControlReceipt {
            controller_generation: 5,
            ..granted.clone()
        };

        assert!(
            frame(FrameBody::ControlReceipt(granted))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert_eq!(
            frame(FrameBody::ControlReceipt(stale_success)).validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "control_receipt.controller_generation",
            })
        );
    }

    #[test]
    fn default_maximum_snapshot_fits_the_default_frame_cap() {
        let limits = FrameLimits::default();
        let identifier = "i".repeat(limits.max_identifier_bytes);
        let snapshot = frame(FrameBody::ScreenSnapshot(ScreenSnapshot {
            fence: fence(&identifier),
            sequence_through: 1,
            rows: 24,
            columns: 80,
            encoding: ScreenSnapshotEncoding::AnsiRedrawV1,
            controller_input_pending: None,
            semantic_idle_ms: None,
            repaint_bytes: vec![0; limits.max_snapshot_bytes],
            alternate_screen: false,
            cursor_visible: true,
            truncated: false,
            working_directory: None,
            execution_location: None,
            agent_identity: None,
            agent_runtime_state: None,
            provider_conversation_identity: None,
            process_load: None,
            recovered_presentation: None,
            actual_profile: None,
            in_reply_to_request_id: Some("i".repeat(limits.max_identifier_bytes)),
        }));

        assert!(FrameCodec::new(limits).encode(&snapshot).is_ok());
    }

    #[test]
    fn process_load_snapshot_is_additive_and_names_a_measured_tree() {
        let load = ProcessLoadProjection {
            cpu_percent: 230,
            process_count: 12,
            window_ms: 3_250,
        };
        let snapshot = ScreenSnapshot {
            fence: fence("terminal-1"),
            sequence_through: 4,
            rows: 24,
            columns: 80,
            encoding: ScreenSnapshotEncoding::AnsiRedrawV1,
            controller_input_pending: None,
            semantic_idle_ms: None,
            repaint_bytes: b"screen".to_vec(),
            alternate_screen: false,
            cursor_visible: true,
            truncated: false,
            working_directory: None,
            execution_location: None,
            agent_identity: None,
            agent_runtime_state: None,
            provider_conversation_identity: None,
            process_load: Some(load),
            recovered_presentation: None,
            actual_profile: None,
            in_reply_to_request_id: None,
        };
        let limits = FrameLimits::default();
        assert_eq!(
            frame(FrameBody::ScreenSnapshot(snapshot.clone())).validate(&limits),
            Ok(())
        );
        let wire = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            wire["process_load"],
            serde_json::json!({ "cpu_percent": 230, "process_count": 12, "window_ms": 3250 })
        );
        // Older Hosts omit it, and older clients ignore it.
        let mut legacy = wire;
        legacy.as_object_mut().unwrap().remove("process_load");
        let legacy: ScreenSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.process_load, None);
        for malformed in [
            ProcessLoadProjection {
                process_count: 0,
                ..load
            },
            ProcessLoadProjection {
                window_ms: 0,
                ..load
            },
        ] {
            let snapshot = ScreenSnapshot {
                process_load: Some(malformed),
                ..snapshot.clone()
            };
            assert_eq!(
                frame(FrameBody::ScreenSnapshot(snapshot)).validate(&limits),
                Err(FrameValidationError::Inconsistent {
                    field: "screen_snapshot.process_load"
                })
            );
        }
    }

    #[test]
    fn working_directory_projection_is_fenced_and_ordered() {
        let valid = WorkingDirectoryProjection {
            terminal_epoch: "terminal-1".into(),
            observed_through_output_seq: 4,
            path: "/workspace".into(),
            source: WorkingDirectorySource::ProcessInspection,
        };
        let delta = frame(FrameBody::OutputDelta(OutputDelta {
            terminal_epoch: "terminal-1".into(),
            output_seq: 4,
            bytes: b"prompt".to_vec(),
            rows: None,
            columns: None,
            working_directory: Some(valid.clone()),
            execution_location: None,
            agent_identity: None,
        }));
        assert!(delta.validate(&FrameLimits::default()).is_ok());

        for projection in [
            WorkingDirectoryProjection {
                terminal_epoch: "terminal-stale".into(),
                ..valid.clone()
            },
            WorkingDirectoryProjection {
                observed_through_output_seq: 5,
                ..valid.clone()
            },
        ] {
            let invalid = frame(FrameBody::OutputDelta(OutputDelta {
                terminal_epoch: "terminal-1".into(),
                output_seq: 4,
                bytes: b"prompt".to_vec(),
                rows: None,
                columns: None,
                working_directory: Some(projection),
                execution_location: None,
                agent_identity: None,
            }));
            assert_eq!(
                invalid.validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "working_directory.fence_or_sequence",
                })
            );
        }
    }

    #[test]
    fn output_geometry_is_complete_and_bounded() {
        let output = |rows, columns| {
            frame(FrameBody::OutputDelta(OutputDelta {
                terminal_epoch: "terminal-1".into(),
                output_seq: 1,
                bytes: b"redraw".to_vec(),
                rows,
                columns,
                working_directory: None,
                execution_location: None,
                agent_identity: None,
            }))
        };

        assert!(
            output(Some(41), Some(132))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert_eq!(
            output(Some(41), None).validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "output_delta.geometry",
            })
        );
        assert!(
            output(Some(0), Some(132))
                .validate(&FrameLimits::default())
                .is_err()
        );
    }

    #[test]
    fn execution_location_projection_is_fenced_ordered_and_bounded() {
        use crate::{ExecutionLocation, ExecutionLocationProjection, ExecutionLocationSource};

        let valid = ExecutionLocationProjection {
            terminal_epoch: "terminal-1".into(),
            observed_through_output_seq: 4,
            location: ExecutionLocation::Ssh {
                target: "rts@211.181.122.124".into(),
            },
            source: ExecutionLocationSource::ProcessInspection,
        };
        let delta = frame(FrameBody::OutputDelta(OutputDelta {
            terminal_epoch: "terminal-1".into(),
            output_seq: 4,
            bytes: b"prompt".to_vec(),
            rows: None,
            columns: None,
            working_directory: None,
            execution_location: Some(valid.clone()),
            agent_identity: None,
        }));
        assert!(delta.validate(&FrameLimits::default()).is_ok());

        for projection in [
            ExecutionLocationProjection {
                observed_through_output_seq: 5,
                ..valid.clone()
            },
            ExecutionLocationProjection {
                location: ExecutionLocation::Ssh {
                    target: "bad target".into(),
                },
                ..valid.clone()
            },
        ] {
            let invalid = frame(FrameBody::OutputDelta(OutputDelta {
                terminal_epoch: "terminal-1".into(),
                output_seq: 4,
                bytes: b"prompt".to_vec(),
                rows: None,
                columns: None,
                working_directory: None,
                execution_location: Some(projection),
                agent_identity: None,
            }));
            assert!(invalid.validate(&FrameLimits::default()).is_err());
        }
    }

    #[test]
    fn agent_identity_projection_is_fenced_and_ordered() {
        let valid = AgentIdentityProjection {
            terminal_epoch: "terminal-1".into(),
            observed_through_output_seq: 4,
            agent: Some(AgentProvider::Claude),
            source: AgentIdentitySource::ProcessInspection,
        };
        assert!(
            frame(FrameBody::AgentIdentity(valid.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        let delta = frame(FrameBody::OutputDelta(OutputDelta {
            terminal_epoch: "terminal-1".into(),
            output_seq: 4,
            bytes: b"prompt".to_vec(),
            rows: None,
            columns: None,
            working_directory: None,
            execution_location: None,
            agent_identity: Some(valid.clone()),
        }));
        assert!(delta.validate(&FrameLimits::default()).is_ok());

        let invalid = frame(FrameBody::OutputDelta(OutputDelta {
            terminal_epoch: "terminal-1".into(),
            output_seq: 4,
            bytes: b"prompt".to_vec(),
            rows: None,
            columns: None,
            working_directory: None,
            execution_location: None,
            agent_identity: Some(AgentIdentityProjection {
                observed_through_output_seq: 5,
                ..valid
            }),
        }));
        assert_eq!(
            invalid.validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "agent_identity.fence_or_sequence",
            })
        );
    }

    #[test]
    fn held_senders_are_a_few_bounded_identities_within_the_count() {
        use crate::{HeldMessageSender, MAX_HELD_MESSAGE_SENDER_BYTES, MAX_HELD_MESSAGE_SENDERS};

        let held = |count: u64, senders: Vec<HeldMessageSender>| AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: None,
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: Some(crate::HeldAgentPromptsProjection {
                count,
                since_unix_ms: 1_000,
                opened_by_enter: false,
                draft: None,
                senders,
            }),
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        let sender = |agent_id: Option<&str>, label: Option<&str>, messages| HeldMessageSender {
            agent_id: agent_id.map(str::to_owned),
            label: label.map(str::to_owned),
            decision_answer: false,
            messages,
        };
        let valid = |state: AgentRuntimeStateProjection| {
            frame(FrameBody::AgentRuntimeState(state))
                .validate(&FrameLimits::default())
                .is_ok()
        };

        let answers = |messages| HeldMessageSender {
            decision_answer: true,
            ..sender(None, None, messages)
        };
        let state = held(
            7,
            vec![
                sender(Some("agent-lead"), None, 3),
                sender(None, Some("nightly"), 2),
                sender(None, None, 1),
                answers(1),
            ],
        );
        assert!(valid(state.clone()));
        assert_eq!(
            serde_json::to_value(&state).unwrap()["held_prompts"]["senders"],
            serde_json::json!([
                { "agent_id": "agent-lead", "messages": "3" },
                { "label": "nightly", "messages": "2" },
                { "messages": "1" },
                { "decision_answer": true, "messages": "1" },
            ])
        );
        assert!(valid(held(
            5,
            vec![sender(None, None, 1); MAX_HELD_MESSAGE_SENDERS]
        )));
        for (count, senders) in [
            (6, vec![sender(None, None, 1); MAX_HELD_MESSAGE_SENDERS + 1]),
            (2, vec![sender(Some("agent-lead"), None, 3)]),
            (1, vec![sender(None, None, 0)]),
            (1, vec![sender(Some("agent-lead"), Some("lead"), 1)]),
            (
                1,
                vec![HeldMessageSender {
                    decision_answer: true,
                    ..sender(None, Some("lead"), 1)
                }],
            ),
            (1, vec![sender(None, Some(""), 1)]),
            (1, vec![sender(None, Some("a\u{1b}[31m"), 1)]),
            (
                1,
                vec![sender(
                    Some(&"a".repeat(MAX_HELD_MESSAGE_SENDER_BYTES + 1)),
                    None,
                    1,
                )],
            ),
        ] {
            assert!(!valid(held(count, senders)));
        }
        // Older Hosts never send it, and decoders without the field ignore it.
        let mut older = serde_json::to_value(held(6, Vec::new())).unwrap();
        assert!(older["held_prompts"].get("senders").is_none());
        older["held_prompts"]["senders"] = serde_json::json!([{ "messages": "1" }]);
        assert!(serde_json::from_value::<AgentRuntimeStateProjection>(older).is_ok());
    }

    #[test]
    fn a_held_draft_is_bounded_plain_text_that_debug_never_prints() {
        use crate::{HeldDraftProjection, MAX_HELD_DRAFT_PREVIEW_CHARS};

        let held = |draft: HeldDraftProjection| AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: None,
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: Some(crate::HeldAgentPromptsProjection {
                count: 6,
                since_unix_ms: 1_000,
                opened_by_enter: false,
                draft: Some(draft),
                senders: Vec::new(),
            }),
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        let draft = |revision: u64, preview: String| HeldDraftProjection { revision, preview };
        let longest = format!("{}…", "x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS));
        for preview in ["fix the flaky test\n\tthen ship".to_string(), longest] {
            assert!(
                frame(FrameBody::AgentRuntimeState(held(draft(7, preview))))
                    .validate(&FrameLimits::default())
                    .is_ok()
            );
        }
        for invalid in [
            draft(0, "text".into()),
            draft(7, String::new()),
            draft(7, "x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS + 2)),
            draft(7, "a\u{1b}[31mb".into()),
            draft(7, "a\rb".into()),
        ] {
            assert_eq!(
                frame(FrameBody::AgentRuntimeState(held(invalid)))
                    .validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "agent_runtime_state.held_prompts",
                })
            );
        }

        // What an Enter opened holds them without a text to send or clear.
        // Hosts name it only then, and a reader without the field skips it.
        let mut opened = held(draft(7, "text".into()));
        let unsent = serde_json::to_value(&opened).unwrap();
        assert!(unsent["held_prompts"].get("opened_by_enter").is_none());
        opened.held_prompts.as_mut().unwrap().opened_by_enter = true;
        assert!(
            frame(FrameBody::AgentRuntimeState(opened.clone()))
                .validate(&FrameLimits::default())
                .is_err()
        );
        opened.held_prompts.as_mut().unwrap().draft = None;
        assert!(
            frame(FrameBody::AgentRuntimeState(opened.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        let opened = serde_json::to_value(&opened).unwrap();
        assert_eq!(opened["held_prompts"]["opened_by_enter"], true);

        let state = held(draft(7, "my secret plan".into()));
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(
            json["held_prompts"]["draft"],
            serde_json::json!({ "revision": "7", "preview": "my secret plan" })
        );
        let rendered = format!("{state:?}");
        assert!(!rendered.contains("secret"), "{rendered}");
        assert!(rendered.contains("preview_chars: 14"), "{rendered}");
        // Older Hosts never send it, and decoders without the field ignore it.
        let mut older = json.clone();
        older["held_prompts"]
            .as_object_mut()
            .unwrap()
            .remove("draft");
        let decoded: AgentRuntimeStateProjection = serde_json::from_value(older).unwrap();
        assert_eq!(decoded.held_prompts.unwrap().draft, None);
    }

    #[test]
    fn agent_runtime_state_is_fenced_revisioned_and_semantically_consistent() {
        let valid = AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::ApprovalRequired,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: Some("attention-2".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 0,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        let state = frame(FrameBody::AgentRuntimeState(valid.clone()));
        assert!(state.validate(&FrameLimits::default()).is_ok());
        // A later Host may keep the display clock beside attention or background work.
        let codec = FrameCodec::new(FrameLimits::default());
        let compacting = AgentRuntimeStateProjection {
            compacting_since_unix_ms: Some(42),
            ..valid.clone()
        };
        let quiet = AgentRuntimeStateProjection {
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            attention_id: None,
            quiet_since_unix_ms: Some(1_700_000_000_000),
            ..valid.clone()
        };
        for projection in [
            quiet.clone(),
            compacting.clone(),
            AgentRuntimeStateProjection {
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                background_work: true,
                ..compacting.clone()
            },
        ] {
            let wire = frame(FrameBody::AgentRuntimeState(projection));
            assert_eq!(codec.decode(&codec.encode(&wire).unwrap()).unwrap(), wire);
        }
        let held = AgentRuntimeStateProjection {
            held_prompts: Some(crate::HeldAgentPromptsProjection {
                count: 3,
                since_unix_ms: 1_700_000_000_000,
                opened_by_enter: false,
                draft: None,
                senders: Vec::new(),
            }),
            ..valid.clone()
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(held.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        let with_request = AgentRuntimeStateProjection {
            approval_request: Some(Box::new(crate::AgentApprovalRequest {
                tool_name: "Bash".into(),
                summary: String::new(),
                choices: vec![
                    crate::AgentApprovalChoice::Approve,
                    crate::AgentApprovalChoice::Deny,
                ],
                whole: false,
                dialog: None,
                dialog_name: None,
                always: None,
                reason: None,
            })),
            ..valid.clone()
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(with_request.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );

        for (projection, field) in [
            (
                AgentRuntimeStateProjection {
                    background_work: true,
                    ..quiet
                },
                "agent_runtime_state.quiet_since_unix_ms",
            ),
            (
                AgentRuntimeStateProjection {
                    lifecycle: AgentRuntimeLifecycle::Exited,
                    attention: AgentRuntimeAttention::None,
                    attention_id: None,
                    ..compacting
                },
                "agent_runtime_state.compacting_since_unix_ms",
            ),
            (
                AgentRuntimeStateProjection {
                    attention: AgentRuntimeAttention::InputRequired,
                    ..with_request
                },
                "agent_runtime_state.approval_request",
            ),
            (
                AgentRuntimeStateProjection {
                    lifecycle: AgentRuntimeLifecycle::Exited,
                    attention: AgentRuntimeAttention::None,
                    attention_id: None,
                    ..held.clone()
                },
                "agent_runtime_state.held_prompts",
            ),
            (
                AgentRuntimeStateProjection {
                    held_prompts: Some(crate::HeldAgentPromptsProjection {
                        count: 0,
                        since_unix_ms: 1_700_000_000_000,
                        opened_by_enter: false,
                        draft: None,
                        senders: Vec::new(),
                    }),
                    ..valid.clone()
                },
                "agent_runtime_state.held_prompts",
            ),
            (
                AgentRuntimeStateProjection {
                    revision: 0,
                    ..valid.clone()
                },
                "agent_runtime_state.revision",
            ),
            (
                AgentRuntimeStateProjection {
                    activity: AgentRuntimeActivity::Working,
                    ..valid.clone()
                },
                "agent_runtime_state.attention_activity",
            ),
            (
                AgentRuntimeStateProjection {
                    attention_id: None,
                    ..valid.clone()
                },
                "agent_runtime_state.attention_id",
            ),
            (
                AgentRuntimeStateProjection {
                    attention: AgentRuntimeAttention::None,
                    attention_id: None,
                    attention_since_unix_ms: Some(1_700_000_000_000),
                    ..valid.clone()
                },
                "agent_runtime_state.attention_since_unix_ms",
            ),
        ] {
            let result = frame(FrameBody::AgentRuntimeState(projection.clone()))
                .validate(&FrameLimits::default());
            assert!(
                matches!(
                    result,
                    Err(FrameValidationError::OutOfRange { field: actual })
                        | Err(FrameValidationError::Inconsistent { field: actual })
                        if actual == field
                ),
                "unexpected validation result for {projection:?}: {result:?}"
            );
        }

        let snapshot = frame(FrameBody::ScreenSnapshot(ScreenSnapshot {
            fence: fence("terminal-1"),
            sequence_through: 3,
            rows: 24,
            columns: 80,
            encoding: ScreenSnapshotEncoding::AnsiRedrawV1,
            controller_input_pending: None,
            semantic_idle_ms: None,
            repaint_bytes: vec![],
            alternate_screen: false,
            cursor_visible: true,
            truncated: false,
            working_directory: None,
            execution_location: None,
            agent_identity: None,
            agent_runtime_state: Some(valid),
            provider_conversation_identity: None,
            process_load: None,
            recovered_presentation: None,
            actual_profile: None,
            in_reply_to_request_id: None,
        }));
        assert_eq!(
            snapshot.validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "agent_runtime_state.fence_or_sequence",
            })
        );
    }

    #[test]
    fn semantic_idle_snapshot_is_additive_and_requires_current_quiescent_state() {
        let mut snapshot = ScreenSnapshot {
            fence: fence("terminal-1"),
            sequence_through: 4,
            rows: 24,
            columns: 80,
            encoding: ScreenSnapshotEncoding::AnsiRedrawV1,
            controller_input_pending: Some(false),
            semantic_idle_ms: Some(86_400_000),
            repaint_bytes: b"screen".to_vec(),
            alternate_screen: false,
            cursor_visible: true,
            truncated: false,
            working_directory: None,
            execution_location: None,
            agent_identity: None,
            agent_runtime_state: Some(AgentRuntimeStateProjection {
                approval_request: None,
                question_request: None,
                progress: None,
                terminal_epoch: "terminal-1".into(),
                revision: 3,
                observed_through_output_seq: 4,
                lifecycle: AgentRuntimeLifecycle::Running,
                activity: AgentRuntimeActivity::Waiting,
                attention: AgentRuntimeAttention::None,
                attention_since_unix_ms: None,
                compacting_since_unix_ms: None,
                quiet_since_unix_ms: None,
                attention_id: None,
                source: AgentRuntimeStateSource::ProviderEvent,
                turn_completed_count: 1,
                last_turn_by_person: false,
                program_status: None,
                background_work: false,
                scheduled_only: false,
                held_prompts: None,
                turn_failure: None,
                startup_gate: None,
                input_reason: None,
                fresh_prompt: None,
                limit_menu_since_unix_ms: None,
            }),
            provider_conversation_identity: None,
            process_load: None,
            recovered_presentation: None,
            actual_profile: None,
            in_reply_to_request_id: None,
        };
        assert_eq!(
            frame(FrameBody::ScreenSnapshot(snapshot.clone())).validate(&FrameLimits::default()),
            Ok(())
        );
        let wire = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(wire["semantic_idle_ms"], "86400000");
        for value in [
            serde_json::json!(0),
            serde_json::json!("01"),
            serde_json::json!("18446744073709551616"),
        ] {
            let mut malformed = wire.clone();
            malformed["semantic_idle_ms"] = value;
            assert!(serde_json::from_value::<ScreenSnapshot>(malformed).is_err());
        }
        let mut legacy = wire;
        legacy.as_object_mut().unwrap().remove("semantic_idle_ms");
        let legacy: ScreenSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.semantic_idle_ms, None);
        for pending in [None, Some(true)] {
            snapshot.controller_input_pending = pending;
            assert_eq!(
                frame(FrameBody::ScreenSnapshot(snapshot.clone()))
                    .validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "screen_snapshot.semantic_idle_ms"
                })
            );
        }
        snapshot.controller_input_pending = Some(false);
        snapshot.agent_runtime_state.as_mut().unwrap().source =
            AgentRuntimeStateSource::ProcessLifecycle;
        assert!(
            frame(FrameBody::ScreenSnapshot(snapshot.clone()))
                .validate(&FrameLimits::default())
                .is_err()
        );
        snapshot.agent_runtime_state = None;
        assert!(
            frame(FrameBody::ScreenSnapshot(snapshot))
                .validate(&FrameLimits::default())
                .is_err()
        );
    }

    #[test]
    fn conversation_continuations_require_an_exact_fence() {
        let report = crate::AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            request_id: "continuation".into(),
            identity_only: false,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            turn_completed: false,
            turn_completion_id: None,
            causality: Some(crate::AgentStateReportCausality {
                sequence: 1,
                work_id: Some("work".into()),
            }),
            working_ttl_ms: None,
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            conversation_identity: Some(crate::ProviderConversationIdentityReport {
                provider_id: "claude".into(),
                conversation_id: "next".into(),
                previous_conversation_id: Some("previous".into()),
                expected_fence: Some(fence("session")),
            }),
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        };
        let codec = FrameCodec::new(FrameLimits::default());
        let wire = frame(FrameBody::AgentStateReport(report.clone()));
        assert_eq!(codec.decode(&codec.encode(&wire).unwrap()).unwrap(), wire);
        // agy's hooks carry no order.
        let mut unordered = report.clone();
        unordered.causality = None;
        frame(FrameBody::AgentStateReport(unordered))
            .validate(&FrameLimits::default())
            .unwrap();
        for invalid in 0..3 {
            let mut changed = report.clone();
            match invalid {
                0 => {
                    changed
                        .conversation_identity
                        .as_mut()
                        .unwrap()
                        .expected_fence = None
                }
                1 => {
                    changed
                        .conversation_identity
                        .as_mut()
                        .unwrap()
                        .previous_conversation_id = Some("next".into())
                }
                _ => {
                    changed
                        .conversation_identity
                        .as_mut()
                        .unwrap()
                        .previous_conversation_id = Some("../invalid".into())
                }
            }
            assert!(
                frame(FrameBody::AgentStateReport(changed))
                    .validate(&FrameLimits::default())
                    .is_err()
            );
        }
    }

    #[test]
    fn background_work_is_an_additive_busy_fact_with_a_ready_prompt() {
        let report = crate::AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            request_id: "background".into(),
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            turn_completed: false,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: Some(crate::AGENT_STATE_REPORT_MAX_WORKING_TTL_MS),
            conversation_identity: None,
            expected_observation: None,
            background_work: true,
            scheduled_only: false,
            startup_gate: None,
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        };
        let codec = FrameCodec::new(FrameLimits::default());
        let wire = frame(FrameBody::AgentStateReport(report.clone()));
        assert_eq!(codec.decode(&codec.encode(&wire).unwrap()).unwrap(), wire);
        for invalid in 0..3 {
            let mut changed = report.clone();
            match invalid {
                0 => changed.attention = AgentRuntimeAttention::ApprovalRequired,
                1 => changed.turn_completed = true,
                _ => changed.identity_only = true,
            }
            assert_eq!(
                frame(FrameBody::AgentStateReport(changed)).validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "agent_state_report.background_work",
                })
            );
        }
        // Only the end of a turn says that nothing but scheduled work is left.
        for (activity, background_work, valid) in [
            (AgentRuntimeActivity::Waiting, true, true),
            (AgentRuntimeActivity::Working, true, false),
            (AgentRuntimeActivity::Waiting, false, false),
        ] {
            let scheduled = crate::AgentStateReport {
                activity,
                background_work,
                scheduled_only: true,
                ..report.clone()
            };
            assert_eq!(
                frame(FrameBody::AgentStateReport(scheduled))
                    .validate(&FrameLimits::default())
                    .is_ok(),
                valid
            );
        }
        let plain = crate::AgentStateReport {
            background_work: false,
            scheduled_only: false,
            ..report
        };
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("background_work")
                .is_none()
        );

        let busy = AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: None,
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 0,
            last_turn_by_person: false,
            program_status: None,
            background_work: true,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(busy.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert!(!busy.is_semantically_quiescent());
        // Work that runs is never a boundary a stop may end; prompts that are
        // only scheduled are, for a stop that accepts it.
        assert!(!busy.is_settled_with_scheduled_work());
        assert!(
            serde_json::to_value(&busy)
                .unwrap()
                .get("scheduled_only")
                .is_none()
        );
        let scheduled = AgentRuntimeStateProjection {
            scheduled_only: true,
            ..busy.clone()
        };
        assert!(scheduled.is_settled_with_scheduled_work());
        assert!(!scheduled.is_semantically_quiescent());
        assert!(
            frame(FrameBody::AgentRuntimeState(scheduled.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        for other in [
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::ApprovalRequired,
                attention_id: Some("approval-1".into()),
                ..scheduled.clone()
            },
            AgentRuntimeStateProjection {
                source: AgentRuntimeStateSource::ControllerInput,
                ..scheduled.clone()
            },
        ] {
            assert!(!other.is_settled_with_scheduled_work());
        }
        assert_eq!(
            frame(FrameBody::AgentRuntimeState(AgentRuntimeStateProjection {
                background_work: false,
                ..scheduled
            }))
            .validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "agent_runtime_state.scheduled_only",
            })
        );
        // Decoders that predate the field keep reading a working session.
        let encoded = serde_json::to_value(&busy).unwrap();
        assert_eq!(encoded["activity"], "working");
        assert_eq!(encoded["background_work"], true);
        let idle = AgentRuntimeStateProjection {
            activity: AgentRuntimeActivity::Waiting,
            ..busy.clone()
        };
        assert_eq!(
            frame(FrameBody::AgentRuntimeState(idle.clone())).validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "agent_runtime_state.background_work",
            })
        );
        let plain = AgentRuntimeStateProjection {
            background_work: false,
            scheduled_only: false,
            ..idle
        };
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("background_work")
                .is_none()
        );
    }

    #[test]
    fn agent_state_report_startup_gate_is_valid_only_while_waiting_for_input() {
        use crate::{
            AgentRuntimeActivity, AgentRuntimeAttention, AgentStartupGate, AgentStateReport,
        };

        let codec = FrameCodec::new(FrameLimits::default());
        let valid = AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            request_id: "report-1".into(),
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::InputRequired,
            turn_completed: false,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: None,
            conversation_identity: None,
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: Some(AgentStartupGate::Login),
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        };
        let wire = frame(FrameBody::AgentStateReport(valid.clone()));
        let encoded = codec.encode(&wire).unwrap();
        assert!(String::from_utf8_lossy(&encoded).contains(r#""startup_gate":"login""#));
        assert_eq!(codec.decode(&encoded).unwrap(), wire);

        for invalid in [
            AgentStateReport {
                attention: AgentRuntimeAttention::None,
                ..valid.clone()
            },
            AgentStateReport {
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..valid.clone()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                ..valid.clone()
            },
            AgentStateReport {
                turn_completed: true,
                ..valid.clone()
            },
        ] {
            let result =
                frame(FrameBody::AgentStateReport(invalid)).validate(&FrameLimits::default());
            assert!(
                matches!(
                    result,
                    Err(FrameValidationError::Inconsistent { field })
                        if field == "agent_state_report.startup_gate"
                ),
                "unexpected validation result: {result:?}"
            );
        }
    }

    #[test]
    fn a_question_request_rides_only_beside_the_question_it_asks() {
        use crate::{
            AgentQuestion, AgentQuestionOption, AgentQuestionRequest, AgentRuntimeActivity,
            AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeStateProjection,
            AgentRuntimeStateSource, AgentStartupGate, AgentStateReport,
        };

        let request = AgentQuestionRequest {
            questions: vec![AgentQuestion {
                header: "Database".into(),
                question: "Which database?".into(),
                options: vec![AgentQuestionOption {
                    label: "SQLite".into(),
                    description: "One file".into(),
                }],
                multi_select: false,
                other_answer: true,
            }],
            ..Default::default()
        };
        let codec = FrameCodec::new(FrameLimits::default());
        let valid = AgentStateReport {
            approval_request: None,
            question_request: Some(request.clone()),
            progress: None,
            request_id: "report-1".into(),
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::InputRequired,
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
        let wire = frame(FrameBody::AgentStateReport(valid.clone()));
        let encoded = codec.encode(&wire).unwrap();
        assert!(String::from_utf8_lossy(&encoded).contains(r#""question":"Which database?""#));
        assert_eq!(codec.decode(&encoded).unwrap(), wire);
        let mut unasked = request.clone();
        unasked.questions.clear();
        for invalid in [
            AgentStateReport {
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..valid.clone()
            },
            AgentStateReport {
                startup_gate: Some(AgentStartupGate::Login),
                ..valid.clone()
            },
            AgentStateReport {
                turn_completed: true,
                ..valid.clone()
            },
            AgentStateReport {
                question_request: Some(unasked.clone()),
                ..valid.clone()
            },
        ] {
            let result =
                frame(FrameBody::AgentStateReport(invalid)).validate(&FrameLimits::default());
            assert!(
                matches!(
                    result,
                    Err(FrameValidationError::Inconsistent { field })
                        if field == "agent_state_report.question_request"
                ),
                "unexpected validation result: {result:?}"
            );
        }

        let projection = AgentRuntimeStateProjection {
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 0,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::InputRequired,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: Some("attention-2".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 0,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            approval_request: None,
            question_request: Some(Box::new(request)),
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(projection.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        for invalid in [
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..projection.clone()
            },
            AgentRuntimeStateProjection {
                startup_gate: Some(AgentStartupGate::Login),
                ..projection.clone()
            },
            AgentRuntimeStateProjection {
                question_request: Some(Box::new(unasked.clone())),
                ..projection.clone()
            },
        ] {
            let result =
                frame(FrameBody::AgentRuntimeState(invalid)).validate(&FrameLimits::default());
            assert!(
                matches!(
                    result,
                    Err(FrameValidationError::Inconsistent { field })
                        if field == "agent_runtime_state.question_request"
                ),
                "unexpected validation result: {result:?}"
            );
        }
    }

    #[test]
    fn a_turn_failure_rides_only_beside_the_error_it_ended_with() {
        use crate::{
            AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, AgentTurnFailure,
        };

        let codec = FrameCodec::new(FrameLimits::default());
        let valid = AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            request_id: "report-1".into(),
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::Error,
            turn_completed: false,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: None,
            conversation_identity: None,
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            turn_failure: Some(AgentTurnFailure::RateLimit),
            resolved_startup_gate: None,
            compaction: None,
        };
        let wire = frame(FrameBody::AgentStateReport(valid.clone()));
        let encoded = codec.encode(&wire).unwrap();
        assert!(String::from_utf8_lossy(&encoded).contains(r#""turn_failure":"rate_limit""#));
        assert_eq!(codec.decode(&encoded).unwrap(), wire);

        // Without the field the report is byte-identical to the one older
        // Hosts have always received.
        let plain = AgentStateReport {
            turn_failure: None,
            ..valid.clone()
        };
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("turn_failure")
                .is_none()
        );

        for invalid in [
            AgentStateReport {
                attention: AgentRuntimeAttention::None,
                ..valid.clone()
            },
            AgentStateReport {
                attention: AgentRuntimeAttention::InputRequired,
                ..valid.clone()
            },
            AgentStateReport {
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..valid.clone()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                ..valid.clone()
            },
            AgentStateReport {
                turn_completed: true,
                ..valid.clone()
            },
            AgentStateReport {
                background_work: true,
                scheduled_only: false,
                ..valid.clone()
            },
        ] {
            let result =
                frame(FrameBody::AgentStateReport(invalid)).validate(&FrameLimits::default());
            assert!(
                matches!(
                    result,
                    Err(FrameValidationError::Inconsistent { field })
                        if field == "agent_state_report.turn_failure"
                        || field == "agent_state_report.background_work"
                ),
                "unexpected validation result: {result:?}"
            );
        }
    }

    #[test]
    fn a_projected_turn_failure_is_a_settled_failure_only_beside_its_error() {
        use crate::AgentTurnFailure;

        let failed = AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::Error,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: Some("attention-2".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 0,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: Some(AgentTurnFailure::UsageLimit),
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(failed.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert!(failed.is_settled_turn_failure());
        assert!(!failed.is_semantically_quiescent());
        assert_eq!(
            serde_json::to_value(&failed).unwrap()["turn_failure"],
            "usage_limit"
        );
        let untyped = AgentRuntimeStateProjection {
            turn_failure: None,
            ..failed.clone()
        };
        // A turn that ended on an error its reporter did not name is just as
        // settled; only the projected reason is absent.
        assert!(untyped.is_settled_turn_failure());
        assert!(
            serde_json::to_value(&untyped)
                .unwrap()
                .get("turn_failure")
                .is_none()
        );
        for source in [
            AgentRuntimeStateSource::OrchestrationEvent,
            AgentRuntimeStateSource::ControllerInput,
            AgentRuntimeStateSource::ProcessLifecycle,
        ] {
            assert!(
                !AgentRuntimeStateProjection {
                    source,
                    ..failed.clone()
                }
                .is_settled_turn_failure()
            );
        }
        for projection in [
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                ..failed.clone()
            },
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::InputRequired,
                ..failed.clone()
            },
            AgentRuntimeStateProjection {
                lifecycle: AgentRuntimeLifecycle::Exited,
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                ..failed.clone()
            },
        ] {
            assert!(!projection.is_settled_turn_failure());
            assert_eq!(
                frame(FrameBody::AgentRuntimeState(projection)).validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "agent_runtime_state.turn_failure",
                })
            );
        }
    }

    #[test]
    fn a_resolved_startup_gate_rides_only_on_an_idle_report() {
        use crate::{
            AgentRuntimeActivity, AgentRuntimeAttention, AgentStartupGate, AgentStateReport,
        };

        let resolved = AgentStateReport {
            request_id: "request".into(),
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
            approval_request: None,
            question_request: None,
            turn_failure: None,
            resolved_startup_gate: Some(AgentStartupGate::Login),
            compaction: None,
        };
        assert!(
            frame(FrameBody::AgentStateReport(resolved.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        for report in [
            AgentStateReport {
                attention: AgentRuntimeAttention::InputRequired,
                ..resolved.clone()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Working,
                ..resolved.clone()
            },
            AgentStateReport {
                turn_completed: true,
                ..resolved.clone()
            },
        ] {
            assert_eq!(
                frame(FrameBody::AgentStateReport(report)).validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "agent_state_report.resolved_startup_gate",
                })
            );
        }
        // Nor can one report raise a gate and resolve one: a gate rides only
        // on the input request a resolution never carries.
        assert!(
            frame(FrameBody::AgentStateReport(AgentStateReport {
                startup_gate: Some(AgentStartupGate::Login),
                ..resolved.clone()
            }))
            .validate(&FrameLimits::default())
            .is_err()
        );
        assert_eq!(
            serde_json::to_value(&resolved).unwrap()["resolved_startup_gate"],
            "login"
        );
        let plain = AgentStateReport {
            resolved_startup_gate: None,
            compaction: None,
            ..resolved
        };
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("resolved_startup_gate")
                .is_none()
        );
    }

    #[test]
    fn a_projected_startup_gate_is_settled_only_beside_its_input_request() {
        use crate::AgentStartupGate;

        let signed_out = AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 3,
            observed_through_output_seq: 9,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::InputRequired,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: Some("attention-3".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 4,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: None,
            input_reason: None,
            startup_gate: Some(AgentStartupGate::Login),
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(signed_out.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert!(signed_out.is_settled_startup_gate());
        assert!(!signed_out.is_settled_turn_failure());
        assert!(!signed_out.is_semantically_quiescent());
        assert_eq!(
            serde_json::to_value(&signed_out).unwrap()["startup_gate"],
            "login"
        );
        // A question without a gate is not settled: a person answers it.
        let question = AgentRuntimeStateProjection {
            startup_gate: None,
            ..signed_out.clone()
        };
        assert!(!question.is_settled_startup_gate());
        assert!(
            serde_json::to_value(&question)
                .unwrap()
                .get("startup_gate")
                .is_none()
        );
        // The Host raises the gate over a start the provider said nothing of.
        for (source, settled) in [
            (AgentRuntimeStateSource::ProcessLifecycle, true),
            (AgentRuntimeStateSource::OrchestrationEvent, false),
            (AgentRuntimeStateSource::ControllerInput, false),
        ] {
            assert_eq!(
                AgentRuntimeStateProjection {
                    source,
                    ..signed_out.clone()
                }
                .is_settled_startup_gate(),
                settled,
                "{source:?}"
            );
        }
        for projection in [
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                ..signed_out.clone()
            },
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::Error,
                ..signed_out.clone()
            },
            AgentRuntimeStateProjection {
                lifecycle: AgentRuntimeLifecycle::Exited,
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                ..signed_out.clone()
            },
        ] {
            assert!(!projection.is_settled_startup_gate());
            assert_eq!(
                frame(FrameBody::AgentRuntimeState(projection)).validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "agent_runtime_state.startup_gate",
                })
            );
        }
    }

    /// A reader released before a reason, with the reasons it knew then, reads
    /// the Host's new wait as a plain input wait.
    #[test]
    fn a_reader_that_predates_a_reason_reads_it_as_a_plain_wait() {
        #[derive(Debug, serde::Deserialize, Eq, PartialEq)]
        #[serde(rename_all = "snake_case")]
        enum ReleasedAgentInputReason {
            TerminalDialog,
            HeldPrompts,
            #[serde(other)]
            Unknown,
        }
        for (reason, name) in [
            (crate::AgentInputReason::FirstRunPrompt, "first_run_prompt"),
            (crate::AgentInputReason::ResumeChoice, "resume_choice"),
            (crate::AgentInputReason::StartHeld, "start_held"),
        ] {
            let published = serde_json::to_value(reason).unwrap();
            assert_eq!(published, serde_json::json!(name));
            assert_eq!(
                serde_json::from_value::<ReleasedAgentInputReason>(published).unwrap(),
                ReleasedAgentInputReason::Unknown
            );
        }
    }

    #[test]
    fn an_input_reason_rides_only_beside_a_running_input_wait() {
        use crate::AgentInputReason;

        let dialog = AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::InputRequired,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: Some("attention-2".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: Some(AgentInputReason::TerminalDialog),
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(dialog.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert!(!dialog.is_semantically_quiescent());
        assert_eq!(
            serde_json::to_value(&dialog).unwrap()["input_reason"],
            "terminal_dialog"
        );
        let untyped = AgentRuntimeStateProjection {
            input_reason: None,
            ..dialog.clone()
        };
        assert!(
            serde_json::to_value(&untyped)
                .unwrap()
                .get("input_reason")
                .is_none()
        );
        for projection in [
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                ..dialog.clone()
            },
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..dialog.clone()
            },
            AgentRuntimeStateProjection {
                lifecycle: AgentRuntimeLifecycle::Exited,
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                ..dialog.clone()
            },
        ] {
            assert_eq!(
                frame(FrameBody::AgentRuntimeState(projection)).validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "agent_runtime_state.input_reason",
                })
            );
        }

        // A reason a newer Host adds decodes as a plain input wait, and is
        // not checked against the state it rides beside.
        let mut newer = serde_json::to_value(&dialog).unwrap();
        newer["input_reason"] = "signed_out".into();
        let newer: AgentRuntimeStateProjection = serde_json::from_value(newer).unwrap();
        assert_eq!(newer.input_reason, Some(AgentInputReason::Unknown));
        for projection in [
            newer.clone(),
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..newer
            },
        ] {
            assert!(
                frame(FrameBody::AgentRuntimeState(projection))
                    .validate(&FrameLimits::default())
                    .is_ok()
            );
        }
    }

    fn state_with_fresh_prompt(fresh_prompt: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "terminal_epoch": "terminal-1",
            "revision": "2",
            "observed_through_output_seq": "4",
            "lifecycle": "exited",
            "activity": "waiting",
            "attention": "none",
            "source": "process_lifecycle",
            "fresh_prompt": fresh_prompt,
        })
    }

    #[test]
    fn a_fresh_prompt_reads_the_same_in_every_state_and_is_left_out_when_absent() {
        use crate::{FreshPromptLetGoReason, FreshPromptProjection};

        for (projection, wire) in [
            (
                FreshPromptProjection::HELD,
                serde_json::json!({"state": "held"}),
            ),
            (
                FreshPromptProjection::WRITTEN,
                serde_json::json!({"state": "written"}),
            ),
            (
                FreshPromptProjection::let_go(FreshPromptLetGoReason::PersonPrompt),
                serde_json::json!({"state": "let_go", "reason": "person_prompt"}),
            ),
            (
                FreshPromptProjection::let_go(FreshPromptLetGoReason::AgentExited),
                serde_json::json!({"state": "let_go", "reason": "agent_exited"}),
            ),
            (
                FreshPromptProjection::let_go(FreshPromptLetGoReason::WriteFailed),
                serde_json::json!({"state": "let_go", "reason": "write_failed"}),
            ),
        ] {
            let state: AgentRuntimeStateProjection =
                serde_json::from_value(state_with_fresh_prompt(wire.clone())).unwrap();
            assert_eq!(state.fresh_prompt, Some(projection));
            assert_eq!(serde_json::to_value(&state).unwrap()["fresh_prompt"], wire);
            assert_eq!(
                state.fresh_prompt.unwrap().let_go_reason(),
                projection.reason
            );
            assert!(
                frame(FrameBody::AgentRuntimeState(state))
                    .validate(&FrameLimits::default())
                    .is_ok()
            );
        }

        // An older Host never sends it, and its frame reads as before.
        let mut older = state_with_fresh_prompt(serde_json::Value::Null);
        older.as_object_mut().unwrap().remove("fresh_prompt");
        let older: AgentRuntimeStateProjection = serde_json::from_value(older).unwrap();
        assert_eq!(older.fresh_prompt, None);
        assert!(
            serde_json::to_value(&older)
                .unwrap()
                .get("fresh_prompt")
                .is_none()
        );
    }

    /// What a newer Host says in words this build does not know is "not
    /// known": the frame stays valid, and no reason is made up.
    #[test]
    fn an_unknown_fresh_prompt_state_or_reason_reads_as_not_known() {
        for (wire, state) in [
            (
                serde_json::json!({"state": "parked", "reason": "person_prompt"}),
                crate::FreshPromptState::Unknown,
            ),
            (
                serde_json::json!({"state": "let_go", "reason": "sun_spot"}),
                crate::FreshPromptState::LetGo,
            ),
            (
                serde_json::json!({"state": "let_go"}),
                crate::FreshPromptState::LetGo,
            ),
            (
                serde_json::json!({"state": "held", "reason": "write_failed", "since": 7}),
                crate::FreshPromptState::Held,
            ),
        ] {
            let read: AgentRuntimeStateProjection =
                serde_json::from_value(state_with_fresh_prompt(wire)).unwrap();
            let fresh_prompt = read.fresh_prompt.unwrap();
            assert_eq!(fresh_prompt.state, state);
            assert_eq!(fresh_prompt.let_go_reason(), None);
            assert!(
                frame(FrameBody::AgentRuntimeState(read))
                    .validate(&FrameLimits::default())
                    .is_ok()
            );
        }
    }

    /// A reader released before the field ignores it.
    #[test]
    fn a_reader_that_predates_the_fresh_prompt_reads_the_rest_of_the_state() {
        #[derive(serde::Deserialize)]
        struct ReleasedAgentRuntimeState {
            terminal_epoch: String,
            lifecycle: AgentRuntimeLifecycle,
        }
        let read: ReleasedAgentRuntimeState = serde_json::from_value(state_with_fresh_prompt(
            serde_json::json!({"state": "let_go", "reason": "write_failed"}),
        ))
        .unwrap();
        assert_eq!(read.terminal_epoch, "terminal-1");
        assert_eq!(read.lifecycle, AgentRuntimeLifecycle::Exited);
    }

    #[test]
    fn limit_menu_since_rides_only_beside_a_running_agent() {
        let running = AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::Error,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: Some("attention-2".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: Some(1_000),
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(running.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert_eq!(
            serde_json::to_value(&running).unwrap()["limit_menu_since_unix_ms"],
            1_000
        );
        let closed = AgentRuntimeStateProjection {
            limit_menu_since_unix_ms: None,
            ..running.clone()
        };
        assert!(
            serde_json::to_value(&closed)
                .unwrap()
                .get("limit_menu_since_unix_ms")
                .is_none()
        );
        let exited = AgentRuntimeStateProjection {
            lifecycle: AgentRuntimeLifecycle::Exited,
            attention: AgentRuntimeAttention::None,
            attention_id: None,
            ..running
        };
        assert_eq!(
            frame(FrameBody::AgentRuntimeState(exited)).validate(&FrameLimits::default()),
            Err(FrameValidationError::Inconsistent {
                field: "agent_runtime_state.limit_menu_since_unix_ms",
            })
        );
    }

    #[test]
    fn a_held_prompts_wait_rides_only_beside_the_prompts_it_counts() {
        use crate::{AgentInputReason, HeldAgentPromptsProjection};

        let held = AgentRuntimeStateProjection {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 2,
            observed_through_output_seq: 4,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::InputRequired,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: Some("attention-2".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: Some(HeldAgentPromptsProjection {
                count: 3,
                since_unix_ms: 1_000,
                opened_by_enter: false,
                draft: None,
                senders: Vec::new(),
            }),
            turn_failure: None,
            startup_gate: None,
            input_reason: Some(AgentInputReason::HeldPrompts),
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        assert!(
            frame(FrameBody::AgentRuntimeState(held.clone()))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        assert_eq!(
            serde_json::to_value(&held).unwrap()["input_reason"],
            "held_prompts"
        );
        for projection in [
            AgentRuntimeStateProjection {
                held_prompts: None,
                ..held.clone()
            },
            AgentRuntimeStateProjection {
                attention: AgentRuntimeAttention::None,
                attention_id: None,
                ..held.clone()
            },
        ] {
            assert_eq!(
                frame(FrameBody::AgentRuntimeState(projection)).validate(&FrameLimits::default()),
                Err(FrameValidationError::Inconsistent {
                    field: "agent_runtime_state.input_reason",
                })
            );
        }
    }

    /// A Host that predates "Always allow" reads a request from a newer
    /// reporter, the option and all, as it reads any other (#2078): these
    /// mirror the released shapes, which deny no unknown field. It finds no
    /// key there that answers the option, so it never types one. A reporter's
    /// reason (#2704) it reads past just as well.
    #[test]
    fn a_host_that_predates_always_reads_its_request_and_takes_no_key_for_it() {
        use crate::{
            AgentApprovalChoice, AgentApprovalDialog, AgentApprovalDialogAlways,
            AgentApprovalDialogDrawing, AgentApprovalRequest,
        };
        #[derive(serde::Deserialize)]
        struct ReleasedRequest {
            tool_name: String,
            choices: Vec<AgentApprovalChoice>,
            dialog: Option<ReleasedDialog>,
        }
        #[derive(serde::Deserialize)]
        struct ReleasedDialog {
            name: String,
            drawing: Option<ReleasedDrawing>,
        }
        #[derive(serde::Deserialize)]
        struct ReleasedDrawing {
            #[allow(dead_code)]
            titles: Vec<String>,
            #[serde(default)]
            #[allow(dead_code)]
            lines: Vec<String>,
            #[allow(dead_code)]
            questions: Vec<String>,
            #[allow(dead_code)]
            first_option: String,
            #[allow(dead_code)]
            hint: String,
            keys: Vec<String>,
        }

        let newer = AgentApprovalRequest {
            tool_name: "Bash".into(),
            summary: "npm run build".into(),
            choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
            whole: true,
            dialog: Some(AgentApprovalDialog {
                name: "approve Bash: npm run build".into(),
                drawing: Some(Box::new(AgentApprovalDialogDrawing {
                    titles: vec!["Bash command".into()],
                    subjects: vec![],
                    lines: vec!["npm run build".into()],
                    more_lines: false,
                    questions: vec!["Do you want to proceed?".into()],
                    first_option: "1. Yes".into(),
                    hint: "esc to cancel".into(),
                    keys: vec!["1".into(), "Escape".into()],
                    always: Some(AgentApprovalDialogAlways {
                        key: "2".into(),
                        before: "Yes, and don’t ask again for: ".into(),
                        saved_before: "Bash(".into(),
                        saved_after: ")".into(),
                    }),
                })),
                terminal_only: false,
            }),
            dialog_name: None,
            always: Some(crate::AgentApprovalAlways {
                rule: "Bash(npm run *)".into(),
            }),
            reason: Some("Rule Bash from user settings says to ask.".into()),
        };
        assert!(newer.is_valid());
        let sent = serde_json::to_string(&newer).unwrap();
        assert!(sent.contains(r#""always""#) && sent.contains(r#""reason""#));
        let read: ReleasedRequest = serde_json::from_str(&sent).unwrap();
        assert_eq!(read.tool_name, "Bash");
        assert_eq!(
            read.choices,
            [AgentApprovalChoice::Approve, AgentApprovalChoice::Deny]
        );
        let dialog = read.dialog.unwrap();
        assert_eq!(dialog.name, "approve Bash: npm run build");
        assert_eq!(dialog.drawing.unwrap().keys, ["1", "Escape"]);
    }

    #[test]
    fn an_approval_request_rides_only_with_a_valid_pending_approval() {
        use crate::{
            AgentApprovalChoice, AgentApprovalDialog, AgentApprovalDialogDrawing,
            AgentApprovalRequest, AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport,
        };

        let request = AgentApprovalRequest {
            tool_name: "Bash".into(),
            summary: "cargo test\n  --all".into(),
            choices: vec![
                AgentApprovalChoice::Approve,
                AgentApprovalChoice::ApproveAlways,
                AgentApprovalChoice::Deny,
            ],
            whole: true,
            dialog: Some(AgentApprovalDialog {
                name: "approve Bash: cargo test --all".into(),
                drawing: Some(Box::new(AgentApprovalDialogDrawing {
                    titles: vec!["Bash command".into()],
                    subjects: vec![],
                    lines: vec!["cargo test".into(), "  --all".into()],
                    more_lines: false,
                    questions: vec!["Do you want to proceed?".into()],
                    first_option: "1. Yes".into(),
                    hint: "esc to cancel".into(),
                    keys: vec!["1".into(), "Escape".into()],
                    always: None,
                })),
                terminal_only: false,
            }),
            dialog_name: Some("approve Bash: cargo test --all".into()),
            always: None,
            reason: None,
        };
        // A peer that predates the dialog and `whole` sends neither and ignores
        // both, and one that cannot say the request is whole says nothing of it.
        let older = serde_json::from_str::<AgentApprovalRequest>(
            r#"{"tool_name":"Bash","choices":["approve","deny"],"later":1}"#,
        )
        .unwrap();
        assert!(!older.whole);
        assert!(!serde_json::to_string(&older).unwrap().contains("whole"));
        assert_eq!((older.dialog, older.dialog_name), (None, None));
        let codec = FrameCodec::new(FrameLimits::default());
        let valid = AgentStateReport {
            approval_request: Some(request.clone()),
            question_request: None,
            progress: None,
            request_id: "report-1".into(),
            identity_only: false,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::ApprovalRequired,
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
        let wire = frame(FrameBody::AgentStateReport(valid.clone()));
        let encoded = codec.encode(&wire).unwrap();
        assert!(String::from_utf8_lossy(&encoded).contains(r#""approve_always""#));
        assert_eq!(codec.decode(&encoded).unwrap(), wire);
        let mut undrawn = valid.clone();
        let request_of = undrawn.approval_request.as_mut().unwrap();
        request_of.dialog.as_mut().unwrap().drawing = None;
        assert!(
            frame(FrameBody::AgentStateReport(undrawn))
                .validate(&FrameLimits::default())
                .is_ok()
        );
        // Diagnostics never print the command, or why it is asked.
        let reasoned = AgentApprovalRequest {
            reason: Some("Dangerous rm operation".into()),
            ..request.clone()
        };
        assert!(reasoned.is_valid());
        let printed = format!("{reasoned:?}");
        assert!(!printed.contains("cargo test") && !printed.contains("Dangerous"));

        let invalid_request = |change: fn(&mut AgentApprovalRequest)| {
            let mut request = request.clone();
            change(&mut request);
            AgentStateReport {
                approval_request: Some(request),
                ..valid.clone()
            }
        };
        let invalid_dialog = |change: fn(&mut AgentApprovalDialogDrawing)| {
            let mut report = valid.clone();
            let request = report.approval_request.as_mut().unwrap();
            let dialog = request.dialog.as_mut().unwrap();
            change(dialog.drawing.as_mut().unwrap());
            report
        };
        for invalid in [
            AgentStateReport {
                attention: AgentRuntimeAttention::InputRequired,
                ..valid.clone()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Working,
                attention: AgentRuntimeAttention::None,
                ..valid.clone()
            },
            invalid_request(|request| request.tool_name.clear()),
            invalid_request(|request| request.summary = "\u{1b}[2J".into()),
            invalid_request(|request| {
                request.summary = "x".repeat(crate::AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES + 1)
            }),
            invalid_request(|request| request.choices = vec![AgentApprovalChoice::Approve]),
            invalid_request(|request| request.choices.push(AgentApprovalChoice::Deny)),
            invalid_request(|request| request.dialog_name = Some(String::new())),
            invalid_request(|request| request.dialog_name = Some("two\nlines".into())),
            invalid_request(|request| {
                request.dialog_name =
                    Some("x".repeat(crate::AGENT_APPROVAL_REQUEST_MAX_DIALOG_NAME_BYTES + 1));
            }),
            invalid_request(|request| request.dialog.as_mut().unwrap().name.clear()),
            invalid_request(|request| request.reason = Some(" ".into())),
            invalid_request(|request| request.reason = Some("two\nlines".into())),
            invalid_request(|request| {
                request.reason =
                    Some("x".repeat(crate::AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES + 1));
            }),
            invalid_dialog(|dialog| dialog.keys.clear()),
            invalid_dialog(|dialog| dialog.titles.clear()),
            invalid_dialog(|dialog| dialog.questions = vec![" ".into()]),
            invalid_dialog(|dialog| dialog.first_option = "1.\nYes".into()),
            invalid_dialog(|dialog| dialog.keys.push(String::new())),
            invalid_dialog(|dialog| dialog.hint = "\u{1b}".into()),
            // Nothing in it says what it asks.
            invalid_dialog(|dialog| dialog.lines.clear()),
            invalid_dialog(|dialog| dialog.lines = vec!["x".repeat(4097)]),
            invalid_dialog(|dialog| dialog.lines = vec!["x".repeat(2048); 3]),
            invalid_dialog(|dialog| dialog.lines = vec!["x".into(); 257]),
        ] {
            let result =
                frame(FrameBody::AgentStateReport(invalid)).validate(&FrameLimits::default());
            assert!(
                matches!(
                    result,
                    Err(FrameValidationError::Inconsistent { field })
                        if field == "agent_state_report.approval_request"
                ),
                "unexpected validation result: {result:?}"
            );
        }
    }

    #[test]
    fn agent_state_reports_are_bounded_consistent_and_round_trip() {
        use crate::{
            AGENT_STATE_REPORT_MAX_WORKING_TTL_MS, AgentStateReport,
            AgentStateReportObservationFence, AgentStateReportOutcome, AgentStateReportReceipt,
            ProviderConversationIdentityReport,
        };

        let codec = FrameCodec::new(FrameLimits::default());
        let valid = AgentStateReport {
            approval_request: None,
            question_request: None,
            progress: None,
            request_id: "report-1".into(),
            identity_only: false,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            turn_completed: true,
            turn_completion_id: Some("turn-0199aaaa-bbbb-7ac2".into()),
            causality: None,
            working_ttl_ms: Some(600_000),
            conversation_identity: None,
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        };
        for report in [
            valid.clone(),
            AgentStateReport {
                causality: Some(crate::AgentStateReportCausality {
                    sequence: 7,
                    work_id: valid.turn_completion_id.clone(),
                }),
                ..valid.clone()
            },
            AgentStateReport {
                working_ttl_ms: None,
                ..valid.clone()
            },
            AgentStateReport {
                activity: AgentRuntimeActivity::Waiting,
                attention: AgentRuntimeAttention::ApprovalRequired,
                ..valid.clone()
            },
            // The turn a resumed conversation had ended with.
            AgentStateReport {
                activity: AgentRuntimeActivity::Waiting,
                turn_completed: false,
                ..valid.clone()
            },
            AgentStateReport {
                expected_observation: Some(AgentStateReportObservationFence {
                    terminal_epoch: "terminal-1".into(),
                    runtime_revision: 4,
                    output_sequence: 0,
                }),
                background_work: false,
                scheduled_only: false,
                ..valid.clone()
            },
        ] {
            let wire = frame(FrameBody::AgentStateReport(report));
            assert_eq!(codec.decode(&codec.encode(&wire).unwrap()).unwrap(), wire);
        }

        for (invalid, field) in [
            (
                AgentStateReport {
                    causality: Some(crate::AgentStateReportCausality {
                        sequence: 0,
                        work_id: valid.turn_completion_id.clone(),
                    }),
                    ..valid.clone()
                },
                "agent_state_report.causality.sequence",
            ),
            (
                AgentStateReport {
                    causality: Some(crate::AgentStateReportCausality {
                        sequence: 8,
                        work_id: Some("different-work".into()),
                    }),
                    ..valid.clone()
                },
                "agent_state_report.causality",
            ),
            (
                AgentStateReport {
                    causality: Some(crate::AgentStateReportCausality {
                        sequence: 8,
                        work_id: None,
                    }),
                    ..valid.clone()
                },
                "agent_state_report.causality",
            ),
            (
                AgentStateReport {
                    turn_completed: false,
                    ..valid.clone()
                },
                "agent_state_report.turn_completion_id",
            ),
            (
                AgentStateReport {
                    activity: AgentRuntimeActivity::Waiting,
                    attention: AgentRuntimeAttention::ApprovalRequired,
                    turn_completed: false,
                    ..valid.clone()
                },
                "agent_state_report.turn_completion_id",
            ),
            (
                AgentStateReport {
                    activity: AgentRuntimeActivity::Waiting,
                    turn_completed: false,
                    background_work: true,
                    ..valid.clone()
                },
                "agent_state_report.turn_completion_id",
            ),
            (
                AgentStateReport {
                    identity_only: true,
                    conversation_identity: None,
                    ..valid.clone()
                },
                "agent_state_report.identity_only_conversation_identity",
            ),
            (
                AgentStateReport {
                    attention: AgentRuntimeAttention::InputRequired,
                    ..valid.clone()
                },
                "agent_state_report.attention_activity",
            ),
            (
                AgentStateReport {
                    working_ttl_ms: Some(0),
                    ..valid.clone()
                },
                "agent_state_report.working_ttl_ms",
            ),
            (
                AgentStateReport {
                    working_ttl_ms: Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS + 1),
                    ..valid.clone()
                },
                "agent_state_report.working_ttl_ms",
            ),
            (
                AgentStateReport {
                    expected_observation: Some(AgentStateReportObservationFence {
                        terminal_epoch: "terminal-1".into(),
                        runtime_revision: 0,
                        output_sequence: 0,
                    }),
                    background_work: false,
                    scheduled_only: false,
                    ..valid.clone()
                },
                "agent_state_report.expected_observation.runtime_revision",
            ),
            (
                AgentStateReport {
                    identity_only: true,
                    conversation_identity: Some(ProviderConversationIdentityReport {
                        provider_id: "codex".into(),
                        conversation_id: "conversation-1".into(),
                        previous_conversation_id: None,
                        expected_fence: None,
                    }),
                    expected_observation: Some(AgentStateReportObservationFence {
                        terminal_epoch: "terminal-1".into(),
                        runtime_revision: 1,
                        output_sequence: 0,
                    }),
                    background_work: false,
                    scheduled_only: false,
                    ..valid.clone()
                },
                "agent_state_report.identity_only_expected_observation",
            ),
            (
                AgentStateReport {
                    conversation_identity: Some(ProviderConversationIdentityReport {
                        provider_id: "codex".into(),
                        conversation_id: "conversation-1".into(),
                        previous_conversation_id: None,
                        expected_fence: None,
                    }),
                    expected_observation: Some(AgentStateReportObservationFence {
                        terminal_epoch: "terminal-1".into(),
                        runtime_revision: 1,
                        output_sequence: 0,
                    }),
                    background_work: false,
                    scheduled_only: false,
                    ..valid.clone()
                },
                "agent_state_report.expected_observation_conversation_identity",
            ),
        ] {
            let result =
                frame(FrameBody::AgentStateReport(invalid)).validate(&FrameLimits::default());
            assert!(
                matches!(
                    result,
                    Err(FrameValidationError::Inconsistent { field: actual })
                        | Err(FrameValidationError::OutOfRange { field: actual })
                        if actual == field
                ),
                "unexpected validation result: {result:?}"
            );
        }

        for outcome in [
            AgentStateReportOutcome::Applied,
            AgentStateReportOutcome::DroppedExited,
            AgentStateReportOutcome::NoOp,
        ] {
            let wire = frame(FrameBody::AgentStateReportReceipt(
                AgentStateReportReceipt {
                    request_id: "report-1".into(),
                    outcome,
                    provider_conversation_identity: None,
                },
            ));
            assert_eq!(codec.decode(&codec.encode(&wire).unwrap()).unwrap(), wire);
        }
    }

    #[test]
    fn turn_completed_count_is_additive_in_both_directions() {
        // Old host -> new client: a projection emitted before the field
        // existed deserializes with a zero count.
        let legacy = br#"{"terminal_epoch":"terminal-1","revision":"2","observed_through_output_seq":"1","lifecycle":"running","activity":"working","attention":"none","source":"provider_event"}"#;
        let decoded: AgentRuntimeStateProjection = serde_json::from_slice(legacy).unwrap();
        assert_eq!(decoded.turn_completed_count, 0);

        // New host -> old client: these projection structs tolerate unknown
        // fields, so a projection carrying the counter (or any later additive
        // field) still deserializes for peers that predate it.
        let future = br#"{"terminal_epoch":"terminal-1","revision":"2","observed_through_output_seq":"1","lifecycle":"running","activity":"working","attention":"none","source":"provider_event","turn_completed_count":"3","future_additive_field":true}"#;
        let decoded: AgentRuntimeStateProjection = serde_json::from_slice(future).unwrap();
        assert_eq!(decoded.turn_completed_count, 3);

        // A zero count is omitted, so unchanged hosts emit unchanged wire
        // bytes; a nonzero count round-trips as a canonical decimal string.
        let mut projection = decoded;
        projection.turn_completed_count = 0;
        let serialized = serde_json::to_string(&projection).unwrap();
        assert!(!serialized.contains("turn_completed_count"));
        projection.turn_completed_count = 3;
        let serialized = serde_json::to_string(&projection).unwrap();
        assert!(serialized.contains(r#""turn_completed_count":"3""#));
        assert!(!serialized.contains("last_turn_by_person"));
        assert_eq!(
            serde_json::from_str::<AgentRuntimeStateProjection>(&serialized).unwrap(),
            projection
        );

        // `last_turn_by_person` is additive in both directions and requires a
        // completed turn.
        projection.last_turn_by_person = true;
        let serialized = serde_json::to_string(&projection).unwrap();
        assert!(serialized.contains(r#""last_turn_by_person":true"#));
        assert_eq!(
            serde_json::from_str::<AgentRuntimeStateProjection>(&serialized).unwrap(),
            projection
        );
        validate_agent_runtime_state_projection(
            &projection,
            "terminal-1",
            10,
            &FrameLimits::default(),
        )
        .unwrap();
        projection.turn_completed_count = 0;
        assert!(
            validate_agent_runtime_state_projection(
                &projection,
                "terminal-1",
                10,
                &FrameLimits::default()
            )
            .is_err()
        );
    }

    #[test]
    fn legacy_frames_without_cwd_projection_still_decode() {
        let json = br#"{"protocol_version":{"major":1,"minor":0},"frame_id":"1","body":{"kind":"output_delta","payload":{"terminal_epoch":"terminal-1","output_seq":"1","bytes":"cHJvbXB0"}}}"#;
        let decoded: WireFrame = serde_json::from_slice(json).unwrap();
        let FrameBody::OutputDelta(delta) = decoded.body else {
            panic!("legacy output delta must retain its frame kind");
        };

        assert_eq!(delta.bytes, b"prompt");
        assert!(delta.working_directory.is_none());
        assert!(delta.agent_identity.is_none());
        assert!(delta.working_directory.is_none());
    }
}
