//! The prompts a source session had scheduled to run later when a restart
//! someone asked for ended its provider.
//!
//! A scheduled prompt, such as a Claude Code session cron job, runs nothing
//! until it fires, so a requested restart may go ahead while nothing else is
//! pending. Whether the resumed conversation gets it back is the provider's
//! to decide, so the restarted session is told what was scheduled. Each is
//! named by the provider's job id and schedule, never by the prompt it
//! submits; a prompt the provider's records do not name is not listed.

use super::{
    AgentRuntimeBindingAuthorityV1, AgentRuntimeSourceStopPolicyV1, DomainStoreErrorV1, invalid,
};
use crate::domain_store::validate_token;
use serde::{Deserialize, Serialize};

/// At most this many are recorded; the provider's records list no more.
pub const MAX_AGENT_RUNTIME_PENDING_SCHEDULED_PROMPTS: usize = 64;
/// A schedule is one short line, as the provider shows it.
pub const MAX_AGENT_RUNTIME_SCHEDULE_CHARS: usize = 120;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeScheduledPromptV1 {
    /// The provider's job id, which its own tools take.
    pub id: String,
    /// When it fires, as the provider shows it, such as a cron expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// False for a job that fires once.
    pub recurring: bool,
}

impl AgentRuntimeScheduledPromptV1 {
    /// One scheduled prompt as the provider's records name it.
    pub fn new(
        id: impl Into<String>,
        schedule: Option<String>,
        recurring: bool,
    ) -> Result<Self, DomainStoreErrorV1> {
        let prompt = Self {
            id: id.into(),
            schedule,
            recurring,
        };
        prompt.validate()?;
        Ok(prompt)
    }

    fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        validate_token(FIELD, &self.id)?;
        if self.schedule.as_deref().is_some_and(|schedule| {
            schedule.trim().is_empty()
                || schedule.chars().count() > MAX_AGENT_RUNTIME_SCHEDULE_CHARS
                || schedule.chars().any(char::is_control)
        }) {
            return Err(invalid(FIELD, "a schedule must be one short line"));
        }
        Ok(())
    }
}

const FIELD: &str = "pendingScheduledPrompts";

/// Only a requested restart of a terminal session in place may end a provider
/// that holds scheduled prompts: a hibernation or a project move refuses.
pub(super) fn validate_pending_scheduled_prompts(
    prompts: Option<&[AgentRuntimeScheduledPromptV1]>,
    stop_policy: AgentRuntimeSourceStopPolicyV1,
    source_authority: &AgentRuntimeBindingAuthorityV1,
    moves_workspace: bool,
) -> Result<(), DomainStoreErrorV1> {
    let Some(prompts) = prompts else {
        return Ok(());
    };
    if prompts.len() > MAX_AGENT_RUNTIME_PENDING_SCHEDULED_PROMPTS
        || stop_policy != AgentRuntimeSourceStopPolicyV1::Preserve
        || moves_workspace
        || !matches!(
            source_authority,
            AgentRuntimeBindingAuthorityV1::NativeCli { .. }
        )
    {
        return Err(invalid(
            FIELD,
            "only a requested restart of a terminal session may hold scheduled prompts",
        ));
    }
    for (index, prompt) in prompts.iter().enumerate() {
        prompt.validate()?;
        if prompts[..index]
            .iter()
            .any(|earlier| earlier.id == prompt.id)
        {
            return Err(invalid(FIELD, "names a scheduled prompt twice"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scheduled_prompt_is_named_by_a_token_and_one_short_line() {
        let prompt =
            AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
                .unwrap();
        assert_eq!(
            serde_json::to_value(&prompt).unwrap(),
            serde_json::json!({"id": "e5a8992b", "schedule": "41 * * * *", "recurring": true})
        );
        assert!(AgentRuntimeScheduledPromptV1::new("e5a8992b", None, false).is_ok());
        for (id, schedule) in [
            ("", None),
            ("job id", None),
            ("e5a8992b", Some(" ".to_owned())),
            ("e5a8992b", Some("41 *\n* * *".to_owned())),
            (
                "e5a8992b",
                Some("*".repeat(MAX_AGENT_RUNTIME_SCHEDULE_CHARS + 1)),
            ),
        ] {
            assert!(
                AgentRuntimeScheduledPromptV1::new(id, schedule.clone(), false).is_err(),
                "{id:?} {schedule:?}"
            );
        }
    }
}
