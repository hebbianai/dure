use std::time::{Duration, Instant};

use dure_app::{AgentProviderPromptTargetV1, ProviderIdV1};
use dure_provider_adapter::NativeProviderLaunch;
use hmux_client::{
    ClientError, FreshAgentPromptDelivery, ProviderConversationIdentitySeed, SessionFence,
    SessionSelector, TerminalAgentPromptError, TerminalAgentPromptReceipt,
    TerminalCommandInputError, TerminalCommandInputReceipt, TerminalSurfaceAttachment,
};
use serde::{Deserialize, Serialize};

use crate::hmux::wire::{session::ManagedStopFence, validate_identifier};

/// Text the frontend types into one session's terminal, optionally submitted.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HmuxCommandInputRequest {
    pub(crate) session_id: String,
    pub(crate) workspace_id: String,
    pub(crate) expected_fence: Option<ManagedStopFence>,
    pub(crate) text: String,
    pub(crate) submit: bool,
    /// Present for automated input that must not merge into a person's
    /// unsubmitted draft; absent for the user's own UI actions.
    #[serde(default)]
    pub(crate) draft_guard_wait_ms: Option<u32>,
    /// True for input sent by a CLI, pane action, or automation rather than a
    /// person typing or clicking a send button (#3242).
    #[serde(default)]
    pub(crate) automated: bool,
}

/// The first prompt for a fresh managed agent, fenced to its generation.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HmuxInitialAgentPromptRequest {
    pub(crate) session_id: String,
    pub(crate) workspace_id: String,
    pub(crate) expected_fence: ManagedStopFence,
    pub(crate) prompt: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct HmuxSemanticInputReceipt {
    record_id: String,
    state: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HmuxCommandInputReceipt {
    terminal_epoch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<HmuxSemanticInputReceipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    submit: Option<HmuxSemanticInputReceipt>,
    /// Text and submit share one draft-guarded Host record.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    atomic: bool,
    /// Present only for a draft-guarded request: `false` when the Host or
    /// relay predates the guard and received ordinary input instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    draft_guarded: Option<bool>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HmuxInitialAgentPromptReceipt {
    terminal_epoch: String,
    record_id: String,
    /// Absent exactly when the prompt is `held`.
    #[serde(skip_serializing_if = "Option::is_none")]
    input_baseline_output_sequence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    initial_agent_runtime_revision: Option<String>,
    /// The agent was not ready within the wait: the Host holds the prompt
    /// and types it once the agent can take it. It must not be sent again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    held: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HmuxInputFailure {
    code: String,
    message: String,
    delivery_state: &'static str,
}

impl HmuxInputFailure {
    pub(crate) fn not_written(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            delivery_state: "not_written",
        }
    }

    pub(crate) fn unknown(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            delivery_state: "unknown",
        }
    }

    pub(crate) fn from_client(error: ClientError) -> Self {
        Self::not_written(error.code(), error.to_string())
    }

    pub(crate) fn from_command_input(error: TerminalCommandInputError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
            delivery_state: error.delivery_state(),
        }
    }

    pub(crate) fn from_agent_prompt(error: TerminalAgentPromptError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
            delivery_state: error.delivery_state(),
        }
    }
}

/// The exact session an input names, refused before anything is written when
/// either identifier is malformed.
pub(crate) fn input_selector(
    session_id: &str,
    workspace_id: &str,
) -> Result<SessionSelector, HmuxInputFailure> {
    validate_identifier("session id", session_id)
        .map_err(|message| HmuxInputFailure::not_written("hmux_command_input_invalid", message))?;
    validate_identifier("workspace id", workspace_id)
        .map_err(|message| HmuxInputFailure::not_written("hmux_command_input_invalid", message))?;
    Ok(SessionSelector::new(
        session_id,
        Some(workspace_id.to_string()),
    ))
}

/// The generation a managed input write must match, refused before anything
/// is written when the expected fence is malformed.
pub(crate) fn input_fence(
    session_id: &str,
    workspace_id: &str,
    expected: &ManagedStopFence,
) -> Result<SessionFence, HmuxInputFailure> {
    expected.validate().map_err(|message| {
        HmuxInputFailure::not_written("hmux_expected_generation_invalid", message)
    })?;
    let channel_epoch = expected.channel_epoch.parse::<u64>().map_err(|_| {
        HmuxInputFailure::not_written(
            "hmux_expected_generation_invalid",
            "managed input channel epoch is invalid",
        )
    })?;
    Ok(SessionFence {
        workspace_id: workspace_id.to_string(),
        session_id: session_id.to_string(),
        runner_principal: expected.runner_principal.clone(),
        runner_instance: expected.runner_instance.clone(),
        channel_epoch,
        host_instance_id: expected.host_instance_id.clone(),
        terminal_epoch: expected.terminal_epoch.clone(),
    })
}

impl std::fmt::Display for HmuxInputFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

fn project_command_input_receipt(
    receipt: &TerminalCommandInputReceipt,
    draft_guard_requested: bool,
) -> HmuxCommandInputReceipt {
    HmuxCommandInputReceipt {
        terminal_epoch: receipt.terminal_epoch().to_string(),
        text: receipt.text().map(|receipt| HmuxSemanticInputReceipt {
            record_id: receipt.in_reply_to_record_id.to_string(),
            state: "written_to_pty",
        }),
        submit: receipt.submit().map(|receipt| HmuxSemanticInputReceipt {
            record_id: receipt.in_reply_to_record_id.to_string(),
            state: "written_to_pty",
        }),
        atomic: receipt.atomic(),
        draft_guarded: draft_guard_requested.then_some(receipt.draft_guarded()),
    }
}

/// Sends one command input, through the Host draft guard when the caller
/// asked for it. A Host or relay without the guard receives ordinary input,
/// and the receipt's `draftGuarded: false` says the draft was not checked.
pub(crate) fn send_command_input(
    surface: &mut TerminalSurfaceAttachment,
    text: String,
    submit: bool,
    draft_guard_wait_ms: Option<u32>,
    timeout: Duration,
) -> Result<HmuxCommandInputReceipt, HmuxInputFailure> {
    let receipt = match draft_guard_wait_ms {
        Some(wait_ms) if wait_ms > terminal_state_protocol::MAX_DRAFT_GUARD_ADMISSION_WAIT_MS => {
            return Err(HmuxInputFailure::not_written(
                "hmux_command_input_invalid",
                "draft guard wait exceeds its bound",
            ));
        }
        Some(wait_ms) => {
            let draft_wait = Duration::from_millis(u64::from(wait_ms));
            surface.send_draft_guarded_command_input_confirmed(
                text,
                submit,
                draft_wait,
                draft_wait + timeout,
            )
        }
        None => surface.send_command_input_confirmed(text, submit, timeout),
    }
    .map_err(HmuxInputFailure::from_command_input)?;
    Ok(project_command_input_receipt(
        &receipt,
        draft_guard_wait_ms.is_some(),
    ))
}

pub(crate) fn project_agent_prompt_receipt(
    receipt: &TerminalAgentPromptReceipt,
) -> HmuxInitialAgentPromptReceipt {
    HmuxInitialAgentPromptReceipt {
        terminal_epoch: receipt.terminal_epoch().to_string(),
        record_id: receipt.input().in_reply_to_record_id.to_string(),
        input_baseline_output_sequence: Some(receipt.input_baseline_output_sequence().to_string()),
        initial_agent_runtime_revision: receipt
            .admitted_agent_runtime_revision()
            .map(|revision| revision.to_string()),
        held: false,
    }
}

fn project_fresh_agent_prompt_delivery(
    delivery: &FreshAgentPromptDelivery,
) -> HmuxInitialAgentPromptReceipt {
    match delivery {
        FreshAgentPromptDelivery::Written(receipt) => project_agent_prompt_receipt(receipt),
        FreshAgentPromptDelivery::Held(held) => HmuxInitialAgentPromptReceipt {
            terminal_epoch: held.terminal_epoch().to_string(),
            record_id: held.record_id().to_string(),
            input_baseline_output_sequence: None,
            initial_agent_runtime_revision: None,
            held: true,
        },
    }
}

fn provider_fresh_prompt_target(
    launch: NativeProviderLaunch,
    provider_id: &str,
) -> AgentProviderPromptTargetV1 {
    // A resumed Gemini leaves its brief for the Host even though a new
    // conversation accepts an argument. Wait for the editor in that case.
    if dure_provider_hooks::start::provider_reports_start(provider_id) {
        return AgentProviderPromptTargetV1::ProviderEvent;
    }
    ProviderIdV1::new(provider_id)
        .ok()
        .and_then(|provider_id| launch.prompt_target(&provider_id, None))
        .unwrap_or_default()
}

/// Types a fresh agent's first prompt. A provider that reports its own start
/// may leave it with the Host when it is not ready within the wait (`held`):
/// behind a dialog or before it reports itself ready. A Host that predates the
/// hold refuses it as not written instead.
pub(crate) fn send_fresh_agent_prompt(
    surface: &mut TerminalSurfaceAttachment,
    launch: NativeProviderLaunch,
    provider_id: &str,
    prompt: String,
    timeout: Duration,
) -> Result<HmuxInitialAgentPromptReceipt, HmuxInputFailure> {
    let delivery = match provider_fresh_prompt_target(launch, provider_id) {
        AgentProviderPromptTargetV1::ProviderEvent => {
            surface.send_or_hold_fresh_agent_prompt_confirmed(prompt, timeout)
        }
        // LaunchArgument is the preferred managed-create path. This endpoint
        // remains the explicit fallback when that create receipt says the
        // launch did not accept the prompt (old backend, custom command, or
        // bounded argv overflow).
        AgentProviderPromptTargetV1::LaunchArgument => surface
            .send_process_observed_fresh_agent_prompt_confirmed(prompt, timeout)
            .map(FreshAgentPromptDelivery::Written),
    }
    .map_err(HmuxInputFailure::from_agent_prompt)?;
    Ok(project_fresh_agent_prompt_delivery(&delivery))
}

/// A resumed conversation has no fresh-brief authority. Only a targeted
/// write can confirm its delivery, including when the Host predates holds.
pub(crate) fn send_remote_agent_prompt(
    surface: &mut TerminalSurfaceAttachment,
    provider_id: &str,
    expected: Option<&ProviderConversationIdentitySeed>,
    prompt: String,
    timeout: Duration,
) -> Result<HmuxInitialAgentPromptReceipt, HmuxInputFailure> {
    let Some(expected) = expected else {
        return send_fresh_agent_prompt(
            surface,
            NativeProviderLaunch::Direct,
            provider_id,
            prompt,
            timeout,
        );
    };
    if expected.validate().is_err()
        || provider_id != expected.provider_id()
        || surface
            .initial_provider_conversation_identity()
            .is_some_and(|seen| {
                seen.provider_id != expected.provider_id()
                    || seen.conversation_id != expected.conversation_id()
            })
    {
        return Err(HmuxInputFailure::not_written(
            "remote_hmux_input_identity_invalid",
            "The terminal does not match the resumed conversation.",
        ));
    }
    wait_for_resumed_prompt(timeout, |remaining| {
        surface
            .send_existing_idle_agent_prompt_confirmed(prompt.clone(), expected, remaining)
            .map(|receipt| project_agent_prompt_receipt(&receipt))
            .map_err(HmuxInputFailure::from_agent_prompt)
    })
}

/// ExistingConversation is an immediate check on the wire. Give the provider
/// time to reach its editor on this same attachment. Only a runtime refusal
/// proving no bytes were written allows another check.
fn wait_for_resumed_prompt<T>(
    timeout: Duration,
    mut send: impl FnMut(Duration) -> Result<T, HmuxInputFailure>,
) -> Result<T, HmuxInputFailure> {
    let started = Instant::now();
    let pause = Duration::from_millis(250);
    let margin = hmux_client::agent_prompt_receipt_margin(timeout);
    loop {
        match send(timeout.saturating_sub(started.elapsed())) {
            Err(error)
                if error.delivery_state == "not_written"
                    && error.code == "hmux_agent_prompt_runtime_changed"
                    && started.elapsed() + pause + margin < timeout =>
            {
                std::thread::sleep(pause);
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resumed_prompt_waits_only_for_a_proven_zero_byte_readiness_refusal() {
        let mut attempts = 0;
        let result = wait_for_resumed_prompt(Duration::from_secs(12), |remaining| {
            attempts += 1;
            if attempts == 1 {
                Err(HmuxInputFailure::not_written(
                    "hmux_agent_prompt_runtime_changed",
                    "starting",
                ))
            } else {
                assert!(remaining < Duration::from_secs(12));
                Ok("written")
            }
        });
        assert_eq!(result.unwrap(), "written");
        assert_eq!(attempts, 2);
    }

    #[test]
    fn a_resumed_prompt_never_retries_a_draft_uncertainty_or_an_unsupported_host() {
        for failure in [
            HmuxInputFailure::unknown("hmux_agent_prompt_runtime_changed", "reply lost"),
            HmuxInputFailure::not_written("hmux_input_draft_pending", "unsent text"),
            HmuxInputFailure::not_written("hmux_capability_missing", "older Host"),
        ] {
            let mut once = Some(failure);
            wait_for_resumed_prompt(Duration::from_secs(12), |_| {
                Err::<(), _>(once.take().expect("must not retry"))
            })
            .unwrap_err();
        }
    }

    #[test]
    fn a_resumed_prompt_leaves_time_for_the_receipt_and_returns_the_last_refusal() {
        let mut attempts = 0;
        let failure = wait_for_resumed_prompt(Duration::from_millis(200), |_| {
            attempts += 1;
            Err::<(), _>(HmuxInputFailure::not_written(
                "hmux_agent_prompt_runtime_changed",
                "starting",
            ))
        })
        .unwrap_err();
        assert_eq!(attempts, 1);
        assert_eq!(failure.delivery_state, "not_written");
    }

    #[test]
    fn provider_adapter_is_the_only_fresh_prompt_target_authority() {
        for provider_id in ["qwen-code", "pi"] {
            assert_eq!(
                provider_fresh_prompt_target(NativeProviderLaunch::Direct, provider_id),
                AgentProviderPromptTargetV1::LaunchArgument
            );
            // A managed launch on Windows has no hook that reports.
            assert_eq!(
                provider_fresh_prompt_target(NativeProviderLaunch::Managed, provider_id),
                if cfg!(windows) {
                    AgentProviderPromptTargetV1::LaunchArgument
                } else {
                    AgentProviderPromptTargetV1::ProviderEvent
                }
            );
        }
        for launch in [NativeProviderLaunch::Managed, NativeProviderLaunch::Direct] {
            assert_eq!(
                provider_fresh_prompt_target(launch, "codex"),
                AgentProviderPromptTargetV1::LaunchArgument
            );
            for provider_id in ["claude", "kimi", "unknown"] {
                assert_eq!(
                    provider_fresh_prompt_target(launch, provider_id),
                    AgentProviderPromptTargetV1::ProviderEvent
                );
            }
        }
    }

    #[test]
    fn a_deferred_gemini_brief_waits_for_the_editor() {
        for launch in [NativeProviderLaunch::Managed, NativeProviderLaunch::Direct] {
            assert_eq!(
                provider_fresh_prompt_target(launch, "gemini"),
                AgentProviderPromptTargetV1::ProviderEvent
            );
        }
    }

    #[test]
    fn local_windows_and_ssh_share_one_command_receipt_shape() {
        let receipt = HmuxCommandInputReceipt {
            terminal_epoch: "terminal-1".into(),
            text: Some(HmuxSemanticInputReceipt {
                record_id: "7".into(),
                state: "written_to_pty",
            }),
            submit: Some(HmuxSemanticInputReceipt {
                record_id: "8".into(),
                state: "written_to_pty",
            }),
            atomic: false,
            draft_guarded: None,
        };

        assert_eq!(
            serde_json::to_value(receipt).unwrap(),
            serde_json::json!({
                "terminalEpoch": "terminal-1",
                "text": { "recordId": "7", "state": "written_to_pty" },
                "submit": { "recordId": "8", "state": "written_to_pty" }
            })
        );

        let guarded = HmuxCommandInputReceipt {
            terminal_epoch: "terminal-1".into(),
            text: Some(HmuxSemanticInputReceipt {
                record_id: "9".into(),
                state: "written_to_pty",
            }),
            submit: Some(HmuxSemanticInputReceipt {
                record_id: "9".into(),
                state: "written_to_pty",
            }),
            atomic: true,
            draft_guarded: Some(true),
        };
        assert_eq!(
            serde_json::to_value(guarded).unwrap(),
            serde_json::json!({
                "terminalEpoch": "terminal-1",
                "text": { "recordId": "9", "state": "written_to_pty" },
                "submit": { "recordId": "9", "state": "written_to_pty" },
                "atomic": true,
                "draftGuarded": true
            })
        );

        let unguarded = HmuxCommandInputReceipt {
            terminal_epoch: "terminal-1".into(),
            text: Some(HmuxSemanticInputReceipt {
                record_id: "10".into(),
                state: "written_to_pty",
            }),
            submit: Some(HmuxSemanticInputReceipt {
                record_id: "11".into(),
                state: "written_to_pty",
            }),
            atomic: false,
            draft_guarded: Some(false),
        };
        assert_eq!(
            serde_json::to_value(unguarded).unwrap(),
            serde_json::json!({
                "terminalEpoch": "terminal-1",
                "text": { "recordId": "10", "state": "written_to_pty" },
                "submit": { "recordId": "11", "state": "written_to_pty" },
                "draftGuarded": false
            })
        );
    }

    #[test]
    fn agent_prompt_receipt_preserves_optional_runtime_revision() {
        let receipt = HmuxInitialAgentPromptReceipt {
            terminal_epoch: "terminal-1".into(),
            record_id: "9".into(),
            input_baseline_output_sequence: Some("12".into()),
            initial_agent_runtime_revision: Some("3".into()),
            held: false,
        };
        assert_eq!(
            serde_json::to_value(receipt).unwrap(),
            serde_json::json!({
                "terminalEpoch": "terminal-1",
                "recordId": "9",
                "inputBaselineOutputSequence": "12",
                "initialAgentRuntimeRevision": "3"
            })
        );

        let legacy = HmuxInitialAgentPromptReceipt {
            terminal_epoch: "terminal-1".into(),
            record_id: "10".into(),
            input_baseline_output_sequence: Some("12".into()),
            initial_agent_runtime_revision: None,
            held: false,
        };
        assert_eq!(
            serde_json::to_value(legacy).unwrap(),
            serde_json::json!({
                "terminalEpoch": "terminal-1",
                "recordId": "10",
                "inputBaselineOutputSequence": "12"
            })
        );

        // A prompt the Host holds for the agent's start claims no write.
        let held = HmuxInitialAgentPromptReceipt {
            terminal_epoch: "terminal-1".into(),
            record_id: "11".into(),
            input_baseline_output_sequence: None,
            initial_agent_runtime_revision: None,
            held: true,
        };
        assert_eq!(
            serde_json::to_value(held).unwrap(),
            serde_json::json!({
                "terminalEpoch": "terminal-1",
                "recordId": "11",
                "held": true
            })
        );
    }

    #[test]
    fn failure_delivery_certainty_is_explicit() {
        assert_eq!(
            serde_json::to_value(HmuxInputFailure::not_written("refused", "retry safely")).unwrap(),
            serde_json::json!({
                "code": "refused",
                "message": "retry safely",
                "deliveryState": "not_written"
            })
        );
        assert_eq!(
            serde_json::to_value(HmuxInputFailure::unknown("transport", "inspect first")).unwrap(),
            serde_json::json!({
                "code": "transport",
                "message": "inspect first",
                "deliveryState": "unknown"
            })
        );
    }
}
