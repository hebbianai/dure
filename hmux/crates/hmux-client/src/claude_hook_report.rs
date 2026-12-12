//! The Host broker decides a Claude Code hook event (#1277).
//!
//! Claude's hook hands each event to the managed runtime's state-report
//! broker as Claude delivered it. The broker decides what the event reports
//! with the provider-owned rules (`dure-provider-hooks`) and delivers it to
//! the exact Host generation, so one owner decides Claude's state on every
//! platform, whether or not the desktop app runs.

use crate::runtime_broker::RuntimeBroker;
use crate::{AgentStateReportOutcome, ClientError, SessionFence};
use hmux_runtime_contract::{
    ClaudeHookObservation, MANAGED_AGENT_STATE_REPORT_BROKER_SUBCOMMAND,
    ManagedAgentStateReportBrokerResponse, ManagedAgentStateReportRequest,
};
use std::path::PathBuf;
use std::process::Command;

/// Reports Claude hook events through one `hmux-runtime`.
#[derive(Clone, Debug)]
pub struct ManagedClaudeHookReporter {
    runtime_executable: PathBuf,
    runtime_working_directory: PathBuf,
    discovery_root: Option<PathBuf>,
}

/// What the Host made of one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeHookReceipt {
    pub outcome: AgentStateReportOutcome,
    /// The conversation the report named, when it named one.
    pub reported_conversation_id: Option<String>,
}

impl ManagedClaudeHookReporter {
    #[must_use]
    pub fn new(
        runtime_executable: impl Into<PathBuf>,
        runtime_working_directory: impl Into<PathBuf>,
    ) -> Self {
        Self {
            runtime_executable: runtime_executable.into(),
            runtime_working_directory: runtime_working_directory.into(),
            discovery_root: None,
        }
    }

    #[must_use]
    pub fn with_discovery_root(mut self, discovery_root: impl Into<PathBuf>) -> Self {
        self.discovery_root = Some(discovery_root.into());
        self
    }

    /// Hand `event` to the broker for the session `expected_fence` names.
    /// `source_sequence` is the event's place in the source order, captured
    /// before the hook read it; `announced_by_process` is the Claude process
    /// that ran the hook, when the hook knows it.
    pub fn report(
        &self,
        expected_fence: SessionFence,
        event: serde_json::Value,
        source_sequence: u64,
        announced_by_process: Option<u32>,
    ) -> Result<ClaudeHookReceipt, ClientError> {
        if !self.runtime_executable.is_absolute() {
            return Err(runtime_error("managed Hmux runtime path must be absolute"));
        }
        if !self.runtime_working_directory.is_absolute() || !self.runtime_working_directory.is_dir()
        {
            return Err(runtime_error(
                "managed Hmux runtime working directory must be an existing absolute directory",
            ));
        }
        let request = ManagedAgentStateReportRequest::claude_hook(
            expected_fence,
            ClaudeHookObservation {
                event,
                source_sequence,
            },
            announced_by_process,
        )
        .map_err(|error| {
            ClientError::transport("hmux_claude_hook_report_invalid", error.to_string())
        })?;
        let mut command = Command::new(&self.runtime_executable);
        command
            .arg("--no-autostart")
            .arg(MANAGED_AGENT_STATE_REPORT_BROKER_SUBCOMMAND)
            .current_dir(&self.runtime_working_directory);
        if let Some(discovery_root) = &self.discovery_root {
            command.env(crate::DISCOVERY_ROOT_ENV, discovery_root);
        }
        let mut broker = RuntimeBroker::<ManagedAgentStateReportBrokerResponse>::spawn(
            &mut command,
            "managed Claude hook report",
            "hmux_managed_runtime_failed",
        )?;
        broker.write(&request)?;
        broker.close_input();
        let response = broker.read_response()?;
        broker.finish()?;
        match response.outcome() {
            Ok(outcome) => Ok(ClaudeHookReceipt {
                outcome: outcome.into(),
                reported_conversation_id: response.reported_conversation_id().map(str::to_owned),
            }),
            Err(failure) => Err(ClientError::transport(
                "hmux_claude_hook_report_refused",
                format!("{}: {}", failure.code, failure.message),
            )),
        }
    }
}

fn runtime_error(message: &str) -> ClientError {
    ClientError::transport("hmux_managed_runtime_failed", message.to_string())
}
