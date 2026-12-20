//! The hooks a provider leaves out because nobody has approved them, which a
//! timeline keeps as [`AGENT_HOOKS_SKIPPED_EVIDENCE_KIND_V1`] evidence where
//! that changed. In a terminal Codex asks the person about such a hook; behind
//! Dure's chat it skips it and says nothing (#2614).
//!
//! It is evidence for the reason a compaction's summary is (see
//! `conversation_summary`), and not Dure's notice, which is input the agent
//! reads: skipped hooks are the person's matter. The newest one says what is
//! true now, so a reader shows only that, and none when it names no hook.
//! Where a hook comes from is a fixed value; its file and its command stay out.

use serde::{Deserialize, Serialize};

use super::AgentTimelineItemBodyV1;

/// The provider evidence kind of skipped hooks, with an
/// [`AgentSkippedHooksV1`] as its value.
pub const AGENT_HOOKS_SKIPPED_EVIDENCE_KIND_V1: &str = "hooks_skipped";

/// How many hooks one evidence names; `count` has them all.
const MAX_NAMED_HOOKS: usize = 20;
const MAX_EVENT_BYTES: usize = 64;

/// Where a hook comes from.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentHookSourceV1 {
    /// The project's own files, which a cloned repository brings along.
    Project,
    /// The person's settings of the provider.
    User,
    Plugin,
    #[serde(other)]
    Other,
}

impl AgentHookSourceV1 {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::User => "user",
            Self::Plugin => "plugin",
            Self::Other => "other",
        }
    }
}

/// Why nobody's approval holds for a hook.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentSkippedHookReasonV1 {
    /// It was never approved.
    New,
    /// It changed since it was approved.
    Changed,
}

impl AgentSkippedHookReasonV1 {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Changed => "changed",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSkippedHookV1 {
    /// The event it runs on, as the provider's settings name it (`Stop`).
    pub event: String,
    pub source: AgentHookSourceV1,
    pub reason: AgentSkippedHookReasonV1,
}

/// The hooks the provider skips in this conversation from here on.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSkippedHooksV1 {
    pub count: usize,
    /// The first of them, in the provider's order.
    pub hooks: Vec<AgentSkippedHookV1>,
}

impl AgentSkippedHooksV1 {
    /// Takes `hooks` in the provider's order. An event that is no plain name
    /// is counted and not named.
    #[must_use]
    pub fn new(hooks: impl IntoIterator<Item = AgentSkippedHookV1>) -> Self {
        let mut skipped = Self::default();
        for hook in hooks {
            skipped.count += 1;
            let named = (1..=MAX_EVENT_BYTES).contains(&hook.event.len())
                && hook.event.bytes().all(|byte| byte.is_ascii_alphanumeric());
            if named && skipped.hooks.len() < MAX_NAMED_HOOKS {
                skipped.hooks.push(hook);
            }
        }
        skipped
    }

    /// The hooks `body` holds when it is evidence of this kind that reads as
    /// one; `None` for any other body.
    #[must_use]
    pub fn read(body: &AgentTimelineItemBodyV1) -> Option<Self> {
        match body {
            AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                if kind == AGENT_HOOKS_SKIPPED_EVIDENCE_KIND_V1 =>
            {
                serde_json::from_value(value.clone()).ok()
            }
            _ => None,
        }
    }

    /// The evidence body of these hooks under `namespace`.
    #[must_use]
    pub fn into_body(self, namespace: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: namespace.to_owned(),
            kind: AGENT_HOOKS_SKIPPED_EVIDENCE_KIND_V1.to_owned(),
            value: serde_json::to_value(self).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hook(event: &str) -> AgentSkippedHookV1 {
        AgentSkippedHookV1 {
            event: event.into(),
            source: AgentHookSourceV1::Project,
            reason: AgentSkippedHookReasonV1::New,
        }
    }

    #[test]
    fn the_evidence_names_each_hook_in_fixed_words() {
        let body = AgentSkippedHooksV1::new([
            hook("Stop"),
            AgentSkippedHookV1 {
                source: AgentHookSourceV1::User,
                reason: AgentSkippedHookReasonV1::Changed,
                ..hook("SessionStart")
            },
        ])
        .into_body("provider.codex");
        assert!(body.validate().is_ok());
        assert_eq!(AgentSkippedHooksV1::read(&body).unwrap().count, 2);
        let AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. } = body else {
            unreachable!()
        };
        assert_eq!(kind, "hooks_skipped");
        assert_eq!(
            value,
            json!({"count": 2, "hooks": [
                {"event": "Stop", "source": "project", "reason": "new"},
                {"event": "SessionStart", "source": "user", "reason": "changed"},
            ]})
        );
        // A source a later build records does not cost a reader the row.
        assert_eq!(
            serde_json::from_value::<AgentHookSourceV1>(json!("organization")).unwrap(),
            AgentHookSourceV1::Other
        );
    }

    #[test]
    fn every_hook_counts_and_a_long_list_or_a_strange_name_is_not_spelled_out() {
        let skipped = AgentSkippedHooksV1::new(
            ["", "../../x", &"A".repeat(65)]
                .map(hook)
                .into_iter()
                .chain((0..100).map(|_| hook("Stop"))),
        );
        assert_eq!((skipped.count, skipped.hooks.len()), (103, 20));
        assert!(skipped.hooks.iter().all(|hook| hook.event == "Stop"));
        assert!(skipped.into_body("provider.codex").validate().is_ok());
    }
}
