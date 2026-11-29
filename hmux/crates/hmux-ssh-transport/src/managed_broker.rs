//! Exact managed-provider rehost and stop through an ordinary pinned SSH login.
//!
//! The remote runtime broker is the same private, idempotent authority used by
//! a colocated client. SSH supplies the outer account authority; no capability
//! token, attach grant, or provider credential crosses the transport. A stop
//! carries the complete generation fence the caller resolved from the remote
//! catalog, so a later generation is refused instead of adopted. Both brokers
//! journal their operation first: retrying the exact operation after a lost
//! SSH response replays the remote runtime's canonical receipt.

use crate::catalog::{finish_answer, read_answer};
use crate::{SshExecConfig, SshExecDialer, SshTransportError};
use hmux_runtime_contract::{
    MANAGED_REHOST_BROKER_SUBCOMMAND, MANAGED_REHOST_RECONCILE_BROKER_SUBCOMMAND,
    MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
    MAX_BROKER_FRAME_BYTES, ManagedRehostBrokerResponse, ManagedRehostReceipt,
    ManagedRehostReconcileRequest, ManagedRehostRequest, ManagedStopBrokerResponse,
    ManagedStopReceipt, ManagedStopReconcileRequest, ManagedStopRequest, write_json_frame,
};
use hmux_session_protocol::transport::FrameWriter;
use std::fmt;
use std::time::{Duration, Instant};

mod response;

#[derive(Debug)]
pub enum RemoteManagedRehostError {
    Ssh(SshTransportError),
    Request(String),
    OutcomeUnknown(String),
    IntentNotFound(String),
    RuntimeUpdateRequired(String),
    Refused { code: String, message: String },
}

impl RemoteManagedRehostError {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Ssh(error) => error.code(),
            Self::Request(_) => "hmux_remote_managed_rehost_request_failed",
            Self::OutcomeUnknown(_) => "hmux_remote_managed_rehost_outcome_unknown",
            Self::IntentNotFound(_) => "hmux_remote_managed_rehost_intent_not_found",
            Self::RuntimeUpdateRequired(_) => "hmux_remote_runtime_update_required",
            Self::Refused { code, .. } if code == "hmux_managed_rehost_precondition_refused" => {
                "hmux_remote_managed_rehost_precondition_refused"
            }
            Self::Refused { .. } => "hmux_remote_managed_rehost_refused",
        }
    }
}

impl fmt::Display for RemoteManagedRehostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ssh(error) => write!(formatter, "{error}"),
            Self::Request(detail) => write!(
                formatter,
                "could not request remote managed rehost: {detail}"
            ),
            Self::OutcomeUnknown(detail) => write!(
                formatter,
                "the remote managed-rehost request was admitted but its outcome is unknown: {detail}"
            ),
            Self::IntentNotFound(detail) => write!(
                formatter,
                "no durable remote managed-rehost intent exists: {detail}"
            ),
            Self::RuntimeUpdateRequired(detail) => write!(
                formatter,
                "the remote Hmux runtime must be updated before managed rehost: {detail}"
            ),
            Self::Refused { code, message } => write!(
                formatter,
                "the remote managed broker refused rehost ({code}): {message}"
            ),
        }
    }
}

impl std::error::Error for RemoteManagedRehostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Ssh(error) => Some(error),
            _ => None,
        }
    }
}

/// Runs one journal-first replacement entirely on the remote account. Retrying
/// the exact operation after an SSH response loss replays the remote runtime's
/// canonical receipt. Once replayed, changed client fences and replacement
/// hints cannot override the journal; they are first-admission checks only.
pub fn rehost_managed_over_ssh(
    mut ssh: SshExecConfig,
    request: ManagedRehostRequest,
    timeout: Duration,
) -> Result<ManagedRehostReceipt, RemoteManagedRehostError> {
    request
        .validate()
        .map_err(|error| RemoteManagedRehostError::Request(error.to_string()))?;
    ssh.command = format!(
        "\"$HOME/.local/bin/hmux-runtime\" --no-autostart {MANAGED_REHOST_BROKER_SUBCOMMAND}"
    );
    let mut encoded = Vec::new();
    write_json_frame(&mut encoded, &request)
        .map_err(|error| RemoteManagedRehostError::Request(error.to_string()))?;
    let mut transport = SshExecDialer::open_halves(ssh).map_err(RemoteManagedRehostError::Ssh)?;
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| RemoteManagedRehostError::Request("the timeout overflowed".into()))?;
    transport
        .writer
        .write_frame_before(&encoded, Some(deadline))
        .map_err(|error| RemoteManagedRehostError::Request(error.to_string()))?;
    transport
        .writer
        .close_write()
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    transport.reader.set_absolute_deadline(Some(deadline));

    let payload = read_answer(&mut transport.reader, MAX_BROKER_FRAME_BYTES)
        .map_err(RemoteManagedRehostError::from)?
        .ok_or_else(|| {
            RemoteManagedRehostError::OutcomeUnknown("the broker returned no receipt".into())
        })?;
    let response: ManagedRehostBrokerResponse = serde_json::from_slice(&payload)
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    finish_answer(&mut transport.reader, MAX_BROKER_FRAME_BYTES)
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    let receipt = match response {
        ManagedRehostBrokerResponse::Completed(receipt) => *receipt,
        ManagedRehostBrokerResponse::Refused(failure) => {
            return Err(classify_managed_rehost_refusal(
                failure.code,
                failure.message,
            ));
        }
    };
    receipt
        .validate_against(&request)
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    Ok(receipt)
}

/// Resumes or replays only an existing remote rehost intent. An absent intent
/// is a definite non-destructive result, allowing callers to run target
/// preflight only for a genuinely new operation.
pub fn reconcile_managed_rehost_over_ssh(
    mut ssh: SshExecConfig,
    request: ManagedRehostReconcileRequest,
    timeout: Duration,
) -> Result<ManagedRehostReceipt, RemoteManagedRehostError> {
    request
        .validate()
        .map_err(|error| RemoteManagedRehostError::Request(error.to_string()))?;
    ssh.command = format!(
        "\"$HOME/.local/bin/hmux-runtime\" --no-autostart {MANAGED_REHOST_RECONCILE_BROKER_SUBCOMMAND}"
    );
    let mut encoded = Vec::new();
    write_json_frame(&mut encoded, &request)
        .map_err(|error| RemoteManagedRehostError::Request(error.to_string()))?;
    let mut transport = SshExecDialer::open_halves(ssh).map_err(RemoteManagedRehostError::Ssh)?;
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| RemoteManagedRehostError::Request("the timeout overflowed".into()))?;
    transport
        .writer
        .write_frame_before(&encoded, Some(deadline))
        .map_err(|error| RemoteManagedRehostError::Request(error.to_string()))?;
    transport
        .writer
        .close_write()
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    transport.reader.set_absolute_deadline(Some(deadline));

    let payload = read_answer(&mut transport.reader, MAX_BROKER_FRAME_BYTES)
        .map_err(RemoteManagedRehostError::from)?
        .ok_or_else(|| {
            RemoteManagedRehostError::OutcomeUnknown(
                "the reconcile broker returned no receipt".into(),
            )
        })?;
    let response: ManagedRehostBrokerResponse = serde_json::from_slice(&payload)
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    finish_answer(&mut transport.reader, MAX_BROKER_FRAME_BYTES)
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    let receipt = match response {
        ManagedRehostBrokerResponse::Completed(receipt) => *receipt,
        ManagedRehostBrokerResponse::Refused(failure) => {
            return Err(classify_managed_rehost_refusal(
                failure.code,
                failure.message,
            ));
        }
    };
    receipt
        .validate_against_reconcile(&request)
        .map_err(|error| RemoteManagedRehostError::OutcomeUnknown(error.to_string()))?;
    Ok(receipt)
}

fn classify_managed_rehost_refusal(code: String, message: String) -> RemoteManagedRehostError {
    if code == "hmux_managed_rehost_intent_not_found" {
        RemoteManagedRehostError::IntentNotFound(message)
    } else {
        RemoteManagedRehostError::Refused { code, message }
    }
}

#[derive(Debug)]
pub enum RemoteManagedStopError {
    Ssh(SshTransportError),
    Request(String),
    OutcomeUnknown(String),
    RuntimeUpdateRequired(String),
    IntentNotFound(String),
    Capacity(String),
    Refused { code: String, message: String },
}

impl RemoteManagedStopError {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Ssh(error) => error.code(),
            Self::Request(_) => "hmux_remote_managed_stop_request_failed",
            Self::OutcomeUnknown(_) => "hmux_remote_managed_stop_outcome_unknown",
            Self::RuntimeUpdateRequired(_) => "hmux_remote_runtime_update_required",
            Self::IntentNotFound(_) => "hmux_remote_managed_stop_intent_not_found",
            Self::Capacity(_) => "hmux_remote_managed_stop_capacity_exceeded",
            Self::Refused { .. } => "hmux_remote_managed_stop_refused",
        }
    }
}

impl fmt::Display for RemoteManagedStopError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ssh(error) => write!(formatter, "{error}"),
            Self::Request(detail) => {
                write!(formatter, "could not request remote managed stop: {detail}")
            }
            Self::OutcomeUnknown(detail) => write!(
                formatter,
                "the remote managed-stop request was admitted but its outcome is unknown: {detail}"
            ),
            Self::RuntimeUpdateRequired(detail) => write!(
                formatter,
                "the remote Hmux runtime must be updated before managed stop: {detail}"
            ),
            Self::IntentNotFound(detail) => {
                write!(
                    formatter,
                    "no durable remote managed-stop receipt exists: {detail}"
                )
            }
            Self::Capacity(detail) => {
                write!(
                    formatter,
                    "remote managed-stop capacity is exhausted: {detail}"
                )
            }
            Self::Refused { code, message } => write!(
                formatter,
                "the remote managed broker refused stop ({code}): {message}"
            ),
        }
    }
}

impl std::error::Error for RemoteManagedStopError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Ssh(error) => Some(error),
            _ => None,
        }
    }
}

/// Stops one exact remote managed provider with the complete generation fence
/// already resolved from the remote catalog by the caller.
pub fn stop_managed_over_ssh(
    ssh: SshExecConfig,
    request: ManagedStopRequest,
    timeout: Duration,
) -> Result<ManagedStopReceipt, RemoteManagedStopError> {
    request
        .validate()
        .map_err(|error| RemoteManagedStopError::Request(error.to_string()))?;
    let expected = CompleteRemoteStopFence::from_request(&request)?;

    let mut encoded = Vec::new();
    write_json_frame(&mut encoded, &request)
        .map_err(|error| RemoteManagedStopError::Request(error.to_string()))?;
    let receipt =
        request_managed_stop_broker(ssh, MANAGED_STOP_BROKER_SUBCOMMAND, encoded, timeout)?;
    if !expected.matches_receipt(&receipt) {
        return Err(RemoteManagedStopError::OutcomeUnknown(
            "the receipt did not match the exact request fence".into(),
        ));
    }
    Ok(receipt)
}

/// Reconciles only an already-journaled stop intent. A completed intent returns
/// its exact receipt; a pending intent resumes from its canonical stored
/// request. An absent intent is never created by this endpoint.
pub fn reconcile_managed_stop_over_ssh(
    ssh: SshExecConfig,
    request: ManagedStopReconcileRequest,
    timeout: Duration,
) -> Result<ManagedStopReceipt, RemoteManagedStopError> {
    request
        .validate()
        .map_err(|error| RemoteManagedStopError::Request(error.to_string()))?;
    let expected = CompleteRemoteStopFence::from_reconcile_request(&request)?;
    let mut encoded = Vec::new();
    write_json_frame(&mut encoded, &request)
        .map_err(|error| RemoteManagedStopError::Request(error.to_string()))?;
    let receipt = request_managed_stop_broker(
        ssh,
        MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
        encoded,
        timeout,
    )?;
    if !expected.matches_receipt(&receipt) {
        return Err(RemoteManagedStopError::OutcomeUnknown(
            "the replayed receipt did not match the exact operation and generation fence".into(),
        ));
    }
    Ok(receipt)
}

fn request_managed_stop_broker(
    mut ssh: SshExecConfig,
    subcommand: &str,
    encoded: Vec<u8>,
    timeout: Duration,
) -> Result<ManagedStopReceipt, RemoteManagedStopError> {
    ssh.command = format!("\"$HOME/.local/bin/hmux-runtime\" --no-autostart {subcommand}");
    let mut transport = SshExecDialer::open_halves(ssh).map_err(RemoteManagedStopError::Ssh)?;
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| RemoteManagedStopError::Request("the timeout overflowed".into()))?;
    transport
        .writer
        .write_frame_before(&encoded, Some(deadline))
        .map_err(|error| RemoteManagedStopError::Request(error.to_string()))?;
    transport
        .writer
        .close_write()
        .map_err(|error| RemoteManagedStopError::OutcomeUnknown(error.to_string()))?;
    transport.reader.set_absolute_deadline(Some(deadline));

    let payload = read_answer(&mut transport.reader, MAX_BROKER_FRAME_BYTES)
        .map_err(RemoteManagedStopError::from)?
        .ok_or_else(|| {
            RemoteManagedStopError::OutcomeUnknown("the broker returned no receipt".into())
        })?;
    let response: ManagedStopBrokerResponse = serde_json::from_slice(&payload)
        .map_err(|error| RemoteManagedStopError::OutcomeUnknown(error.to_string()))?;
    finish_answer(&mut transport.reader, MAX_BROKER_FRAME_BYTES)
        .map_err(|error| RemoteManagedStopError::OutcomeUnknown(error.to_string()))?;

    let receipt = match response {
        ManagedStopBrokerResponse::Completed(receipt) => receipt,
        ManagedStopBrokerResponse::Refused(failure) => {
            if failure.code == "hmux_managed_stop_outcome_unknown" {
                return Err(RemoteManagedStopError::OutcomeUnknown(failure.message));
            }
            if failure.code == "hmux_managed_stop_intent_not_found" {
                return Err(RemoteManagedStopError::IntentNotFound(failure.message));
            }
            if failure.code == "hmux_managed_stop_capacity_exceeded" {
                return Err(RemoteManagedStopError::Capacity(failure.message));
            }
            return Err(RemoteManagedStopError::Refused {
                code: failure.code,
                message: failure.message,
            });
        }
    };
    receipt
        .validate()
        .map_err(|error| RemoteManagedStopError::OutcomeUnknown(error.to_string()))?;
    Ok(*receipt)
}

#[derive(Debug)]
struct CompleteRemoteStopFence {
    stop_id: String,
    session_id: String,
    workspace_id: String,
    runner_principal: String,
    runner_instance: String,
    channel_epoch: u64,
    host_instance_id: String,
    terminal_epoch: String,
}

impl CompleteRemoteStopFence {
    fn from_request(request: &ManagedStopRequest) -> Result<Self, RemoteManagedStopError> {
        request
            .validate_complete_fence()
            .map_err(|error| RemoteManagedStopError::Request(error.to_string()))?;
        let runner_principal = request
            .expected_runner_principal()
            .ok_or_else(|| {
                RemoteManagedStopError::Request("the complete runner fence is required".into())
            })?
            .to_string();
        let runner_instance = request
            .expected_runner_instance()
            .ok_or_else(|| {
                RemoteManagedStopError::Request("the complete runner fence is required".into())
            })?
            .to_string();
        let channel_epoch = request.expected_channel_epoch().ok_or_else(|| {
            RemoteManagedStopError::Request("the complete runner fence is required".into())
        })?;
        let host_instance_id = request
            .expected_host_instance_id()
            .ok_or_else(|| {
                RemoteManagedStopError::Request("the complete Host fence is required".into())
            })?
            .to_string();
        let terminal_epoch = request
            .expected_terminal_epoch()
            .ok_or_else(|| {
                RemoteManagedStopError::Request("the complete terminal fence is required".into())
            })?
            .to_string();
        Ok(Self {
            stop_id: request.stop_id().to_string(),
            session_id: request.session_id().to_string(),
            workspace_id: request.workspace_id().to_string(),
            runner_principal,
            runner_instance,
            channel_epoch,
            host_instance_id,
            terminal_epoch,
        })
    }

    fn from_reconcile_request(
        request: &ManagedStopReconcileRequest,
    ) -> Result<Self, RemoteManagedStopError> {
        request
            .validate()
            .map_err(|error| RemoteManagedStopError::Request(error.to_string()))?;
        Ok(Self {
            stop_id: request.stop_id().to_string(),
            session_id: request.session_id().to_string(),
            workspace_id: request.workspace_id().to_string(),
            runner_principal: request.expected_runner_principal().to_string(),
            runner_instance: request.expected_runner_instance().to_string(),
            channel_epoch: request.expected_channel_epoch(),
            host_instance_id: request.expected_host_instance_id().to_string(),
            terminal_epoch: request.expected_terminal_epoch().to_string(),
        })
    }

    fn matches_receipt(&self, receipt: &ManagedStopReceipt) -> bool {
        receipt.stop_id() == self.stop_id
            && receipt.session_id() == self.session_id
            && receipt.workspace_id() == self.workspace_id
            && receipt.runner_principal() == self.runner_principal
            && receipt.runner_instance() == self.runner_instance
            && receipt.channel_epoch() == self.channel_epoch
            && receipt.host_instance_id() == self.host_instance_id
            && receipt.terminal_epoch() == self.terminal_epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_definitive_rehost_refusals_allow_another_operation() {
        let refused = classify_managed_rehost_refusal(
            "hmux_managed_rehost_precondition_refused".into(),
            "refused before stop".into(),
        );
        assert_eq!(
            refused.code(),
            "hmux_remote_managed_rehost_precondition_refused"
        );
        let unknown = classify_managed_rehost_refusal(
            "hmux_managed_rehost_outcome_unknown".into(),
            "no receipt".into(),
        );
        assert_eq!(unknown.code(), "hmux_remote_managed_rehost_refused");
    }

    #[test]
    fn remote_stop_rejects_a_partial_v2_fence_before_dialing_ssh() {
        let partial = ManagedStopRequest::new("stop-1", "session-1", "workspace-1")
            .unwrap()
            .with_expected_generation("host-1", "terminal-1")
            .unwrap();

        let error = CompleteRemoteStopFence::from_request(&partial).unwrap_err();

        assert_eq!(error.code(), "hmux_remote_managed_stop_request_failed");
        assert!(error.to_string().contains("complete fence"));
    }

    #[test]
    fn remote_stop_accepts_only_a_complete_generation_fence() {
        let complete = ManagedStopRequest::new("stop-1", "session-1", "workspace-1")
            .unwrap()
            .with_expected_fence("principal-1", "runner-1", 7, "host-1", "terminal-1")
            .unwrap();

        let expected = CompleteRemoteStopFence::from_request(&complete).unwrap();

        assert_eq!(expected.stop_id, "stop-1");
        assert_eq!(expected.runner_principal, "principal-1");
        assert_eq!(expected.runner_instance, "runner-1");
        assert_eq!(expected.channel_epoch, 7);
        assert_eq!(expected.host_instance_id, "host-1");
        assert_eq!(expected.terminal_epoch, "terminal-1");
    }
}
