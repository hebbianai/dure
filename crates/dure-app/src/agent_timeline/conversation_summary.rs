//! A provider's summary of a compacted conversation, which a timeline keeps
//! as [`AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1`] evidence where the
//! compaction happened.
//!
//! It is evidence rather than a body of its own: every reader takes provider
//! evidence, and one that does not know this kind leaves it out, where a body
//! it does not know would make an older reader refuse the whole page. The
//! desktop chat and `dure transcript` read it as a row of its own
//! (`cli/lib/contracts/conversation-summary.mjs`), and the phone's chat as
//! one row from [`AgentConversationSummaryV1::read`].

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{
    AgentClientMessageIdV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineMessageRoleV1, AgentTimelineRowV1, clipped_texts,
};

/// The provider evidence kind of a compaction, with an
/// [`AgentConversationSummaryV1`] as its value.
pub const AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1: &str = "conversation_summary";

/// What had the provider compact the conversation.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentCompactionTriggerV1 {
    /// The person, with a command.
    Manual,
    /// The provider, as the conversation outgrew what its model reads.
    Auto,
}

/// A compaction: the summary the agent goes on from, and what led to it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentConversationSummaryV1 {
    /// The summary as Markdown, without the provider's notes to its model;
    /// empty when the provider kept it to itself.
    pub markdown: String,
    /// Absent when the provider does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<AgentCompactionTriggerV1>,
    /// The command the person typed for it. A reader shows the summary in
    /// place of the prompt that holds this command (the message of the same
    /// client message id), not after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl AgentConversationSummaryV1 {
    /// The summary `body` holds when it is a compaction's evidence that reads
    /// as one; `None` for any other body. Evidence of this kind that does not
    /// read stays evidence, which no reader shows (`readConversationSummary`).
    #[must_use]
    pub fn read(body: &AgentTimelineItemBodyV1) -> Option<Self> {
        let AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. } = body else {
            return None;
        };
        if kind != AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1 {
            return None;
        }
        serde_json::from_value::<Self>(value.clone())
            .ok()
            .filter(|summary| {
                summary
                    .command
                    .as_deref()
                    .is_none_or(|command| !command.trim().is_empty())
            })
    }

    /// The evidence body of this summary under `namespace`, with as much of
    /// its Markdown as one timeline item holds, marked as clipped when it is
    /// cut.
    #[must_use]
    pub fn into_body(self, namespace: &str) -> AgentTimelineItemBodyV1 {
        let body = |summary: &Self| AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: namespace.to_owned(),
            kind: AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1.to_owned(),
            value: serde_json::to_value(summary).unwrap_or_default(),
        };
        let whole = body(&self);
        if whole.validate().is_ok() {
            return whole;
        }
        clipped_texts(&self.markdown)
            .map(|markdown| {
                body(&Self {
                    markdown,
                    ..self.clone()
                })
            })
            .find(|clipped| clipped.validate().is_ok())
            .unwrap_or(whole)
    }
}

/// The prompts that compactions stand for. A summary that holds the command
/// its person typed (`/compact`) is shown in place of the message that is
/// that command, under the same client message id, never after it. Any other
/// message of that id stays.
///
/// The desktop chat and `dure transcript` read the same rule from the page
/// they show (`summarizedPrompt` in
/// `cli/lib/contracts/conversation-summary.mjs`). Both copies are held to
/// `testdata/summarized-prompts-v1.json`.
#[derive(Debug, Default)]
pub struct SummarizedPrompts(HashMap<AgentClientMessageIdV1, String>);

impl SummarizedPrompts {
    /// The prompts the summaries among `rows` stand for.
    #[must_use]
    pub fn of(rows: &[AgentTimelineRowV1]) -> Self {
        Self(
            rows.iter()
                .filter_map(|row| {
                    let id = row.item.client_message_id.clone()?;
                    let command = AgentConversationSummaryV1::read(&row.item.body)?.command?;
                    Some((id, command.trim().to_owned()))
                })
                .collect(),
        )
    }

    /// Whether `item` is a prompt a summary stands for.
    #[must_use]
    pub fn contains(&self, item: &AgentTimelineItemDraftV1) -> bool {
        let AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown,
        } = &item.body
        else {
            return false;
        };
        item.client_message_id
            .as_ref()
            .and_then(|id| self.0.get(id))
            .is_some_and(|command| command == markdown.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_AGENT_TIMELINE_JSON_BYTES_V1;
    use serde_json::json;

    /// The table, read past its `about` line.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        schema_version: u32,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Case {
        case: String,
        rows: Vec<AgentTimelineRowV1>,
        summarized: Vec<String>,
    }

    #[test]
    fn summarized_prompts_follow_the_shared_vectors() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../testdata/summarized-prompts-v1.json"))
                .expect("the vectors read");
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            let prompts = SummarizedPrompts::of(&case.rows);
            let summarized: Vec<String> = case
                .rows
                .iter()
                .filter(|row| prompts.contains(&row.item))
                .map(|row| row.item.item_id.to_string())
                .collect();
            assert_eq!(summarized, case.summarized, "{}", case.case);
        }
    }

    #[test]
    fn a_summary_reads_only_from_its_own_evidence() {
        let summary = AgentConversationSummaryV1 {
            markdown: "Summary".into(),
            trigger: Some(AgentCompactionTriggerV1::Manual),
            command: Some("/compact".into()),
        };
        let body = summary.clone().into_body("provider.pi");
        assert_eq!(AgentConversationSummaryV1::read(&body), Some(summary));
        let evidence = |kind: &str, value| AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.pi".into(),
            kind: kind.into(),
            value,
        };
        for unread in [
            evidence("prompt_state", json!({"markdown": "Summary"})),
            evidence(
                AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1,
                json!({"text": "Summary"}),
            ),
            evidence(
                AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1,
                json!({"markdown": "Summary", "command": " "}),
            ),
            evidence(
                AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1,
                json!({"markdown": "Summary", "trigger": "hook"}),
            ),
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown: "Summary".into(),
            },
        ] {
            assert_eq!(
                AgentConversationSummaryV1::read(&unread),
                None,
                "{unread:?}"
            );
        }
    }

    #[test]
    fn a_summary_is_evidence_of_its_kind_with_only_what_is_known() {
        let summary = AgentConversationSummaryV1 {
            markdown: "Summary:\n1. Fix the menu".into(),
            trigger: Some(AgentCompactionTriggerV1::Manual),
            command: Some("/compact keep the tests".into()),
        };
        assert_eq!(
            serde_json::to_value(summary.into_body("provider.claude")).unwrap(),
            json!({"type": "provider_evidence", "namespace": "provider.claude",
                "kind": "conversation_summary", "value": {"markdown": "Summary:\n1. Fix the menu",
                    "trigger": "manual", "command": "/compact keep the tests"}})
        );
        let unknown = AgentConversationSummaryV1 {
            markdown: String::new(),
            trigger: None,
            command: None,
        };
        let AgentTimelineItemBodyV1::ProviderEvidence { value, .. } = unknown.into_body("p") else {
            panic!("evidence");
        };
        assert_eq!(value, json!({"markdown": ""}));
        assert_eq!(
            serde_json::from_value::<AgentConversationSummaryV1>(value)
                .unwrap()
                .trigger,
            None
        );
    }

    #[test]
    fn a_long_summary_keeps_its_beginning_within_one_item() {
        let summary = AgentConversationSummaryV1 {
            markdown: "한".repeat(MAX_AGENT_TIMELINE_JSON_BYTES_V1),
            trigger: Some(AgentCompactionTriggerV1::Auto),
            command: None,
        };
        let body = summary.into_body("provider.claude");
        assert!(body.validate().is_ok());
        let AgentTimelineItemBodyV1::ProviderEvidence { value, .. } = body else {
            panic!("evidence");
        };
        let kept: AgentConversationSummaryV1 = serde_json::from_value(value).unwrap();
        assert!(kept.markdown.starts_with("한한") && kept.markdown.ends_with('…'));
        assert_eq!(kept.trigger, Some(AgentCompactionTriggerV1::Auto));
    }
}
