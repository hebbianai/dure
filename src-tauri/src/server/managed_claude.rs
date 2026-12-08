//! The app's `/hooks/claude`, kept for one release for hooks published before
//! the Host broker decided Claude's events (#1277). It reads what the hook
//! names besides the event (the exact Host generation, the event's place in
//! the source order and the Claude process that ran it) and hands the event,
//! as Claude delivered it, to the state-report broker of this app's runtime.
//! It decides nothing itself, so local and remote sessions and hooks old and
//! new are decided by one owner.

use serde_json::Value;

pub(super) const HOST_REPORT_CAPABILITY: &str = "managed_claude_host_report_v1";
pub(super) const CAUSAL_HOST_REPORT_CAPABILITY: &str = "managed_claude_host_report_causality_v1";

/// One hook event on its way to the broker.
#[derive(Debug)]
pub(super) struct ForwardedClaudeHook {
    pub(super) fence: hmux_client::SessionFence,
    pub(super) event: Value,
    pub(super) source_sequence: u64,
    /// The Claude process that ran the hook, when the hook names one.
    pub(super) announced_by_process: Option<u32>,
}

/// The workspace and session a report's Host serves.
pub(super) type HostSession = (String, String);

impl ForwardedClaudeHook {
    pub(super) fn host_session(&self) -> HostSession {
        (
            self.fence.workspace_id.clone(),
            self.fence.session_id.clone(),
        )
    }
}

/// The Claude process that ran the hook, as the app-owned hook companion
/// names it. Older companions and the script hook name none.
fn hook_parent_process(header: Option<String>) -> Option<u32> {
    header
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|process| *process > 1)
}

/// The exact Host generation the hook's headers fence a report to.
fn reported_fence(
    mut header: impl FnMut(&str) -> Option<String>,
) -> Result<hmux_client::SessionFence, String> {
    let mut required = |name: &str| {
        header(name).ok_or_else(|| format!("managed Claude hook header is missing: {name}"))
    };
    crate::hmux::ReportedSessionFence {
        session_id: required("X-Hebbian-Hmux-Session-Id")?,
        workspace_id: required("X-Hebbian-Hmux-Workspace-Id")?,
        runner_principal: required("X-Hebbian-Hmux-Runner-Principal")?,
        runner_instance: required("X-Hebbian-Hmux-Runner-Instance")?,
        channel_epoch: required("X-Hebbian-Hmux-Channel-Epoch")?,
        host_instance_id: required("X-Hebbian-Hmux-Host-Instance-Id")?,
        terminal_epoch: required("X-Hebbian-Hmux-Terminal-Epoch")?,
    }
    .into_session_fence()
}

/// Read what the hook names besides the event, and keep the event exactly as
/// Claude delivered it for the broker to decide.
pub(super) fn forwarded_hook(
    event: Value,
    mut header: impl FnMut(&str) -> Option<String>,
) -> Result<ForwardedClaudeHook, String> {
    if !event.is_object() {
        return Err("managed Claude hook event must be an object".to_string());
    }
    let source_sequence = header("X-Hebbian-Hmux-Source-Sequence")
        .ok_or_else(|| "Claude hook source sequence is missing".to_string())
        .and_then(|value| {
            value
                .parse::<u64>()
                .ok()
                .filter(|sequence| *sequence > 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or_else(|| "Claude hook source sequence is invalid".to_string())
        })?;
    let fence = reported_fence(&mut header)?;
    Ok(ForwardedClaudeHook {
        fence,
        event,
        source_sequence,
        announced_by_process: hook_parent_process(header("X-Hebbian-Hook-Parent-Process-Id")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(
        sequence: Option<&'static str>,
        process: Option<&'static str>,
    ) -> impl FnMut(&str) -> Option<String> {
        move |name: &str| match name {
            "X-Hebbian-Hmux-Source-Sequence" => sequence.map(str::to_string),
            "X-Hebbian-Hook-Parent-Process-Id" => process.map(str::to_string),
            "X-Hebbian-Hmux-Channel-Epoch" => Some("7".to_string()),
            _ => Some(format!("fixture-{}", name.len())),
        }
    }

    /// The event reaches the broker exactly as the hook posted it, with the
    /// generation, the source order and the process the hook named. What it
    /// reports is the broker's to decide, with the provider-owned rules.
    #[test]
    fn the_event_goes_to_the_broker_as_claude_delivered_it() {
        let event = serde_json::json!({
            "hook_event_name": "PermissionRequest", "session_id": "fixture-conversation",
            "tool_name": "Bash", "tool_input": { "command": "cargo test" },
        });
        let forwarded = forwarded_hook(event.clone(), header(Some("123"), Some("4242"))).unwrap();
        assert_eq!(forwarded.event, event);
        assert_eq!(forwarded.source_sequence, 123);
        assert_eq!(forwarded.announced_by_process, Some(4242));
        assert_eq!(forwarded.fence.channel_epoch, 7);
        assert_eq!(
            forwarded.host_session(),
            (
                forwarded.fence.workspace_id.clone(),
                forwarded.fence.session_id.clone()
            )
        );
    }

    #[test]
    fn the_hook_must_name_its_generation_and_source_order() {
        let event = serde_json::json!({ "hook_event_name": "Stop", "session_id": "c" });
        let error = forwarded_hook(event.clone(), |name: &str| {
            (name == "X-Hebbian-Hmux-Source-Sequence").then(|| "1".to_string())
        })
        .unwrap_err();
        assert!(error.contains("X-Hebbian-Hmux-Session-Id"), "{error}");
        for sequence in [
            None,
            Some("0"),
            Some("+1"),
            Some("-1"),
            Some("invalid"),
            Some("18446744073709551616"),
        ] {
            assert!(
                forwarded_hook(event.clone(), header(sequence, None)).is_err(),
                "{sequence:?}"
            );
        }
        assert!(forwarded_hook(serde_json::json!("Stop"), header(Some("1"), None)).is_err());
    }

    /// A hook that names no process, or no valid one, names none.
    #[test]
    fn only_a_valid_process_is_named() {
        let event = serde_json::json!({ "hook_event_name": "SessionStart", "session_id": "c" });
        for process in [
            None,
            Some("0"),
            Some("1"),
            Some("+4242"),
            Some("4242x"),
            Some("4294967296"),
        ] {
            let forwarded = forwarded_hook(event.clone(), header(Some("1"), process)).unwrap();
            assert_eq!(forwarded.announced_by_process, None, "{process:?}");
        }
    }
}
