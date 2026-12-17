//! Dure's own notice in a conversation (#1795). The agent reads it as input,
//! and a person sees it as Dure's, never as their own message. Only the
//! backend writes one; a client reads it in the conversation read form that
//! first carries its kind (`agent_conversation.read.v8` for children's
//! results, `v9` for a message from an agent on another backend), where a
//! delivered notice is its own timeline row and a waiting one is marked on
//! its queued input. An older reader sees the same input as before: a user
//! message, and a queued input without the mark.

use serde::{Deserialize, Serialize};

use dure_app_protocol::valid_backend_profile_id;

use crate::domain_store::validate_domain_id;
use crate::{AgentIdV1, ChildOutcomeV1, DomainStoreErrorV1, agent_name};

/// How many parts a notice names. A lead hears from at most this many
/// children in one notice; its text counts the rest.
pub const MAX_AGENT_NOTICE_PARTS_V1: usize = 256;
const MAX_NOTICE_TOKEN_BYTES: usize = 256;

/// What a notice is about.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentNoticeKindV1 {
    /// What became of the Runs the agent started.
    ChildResults,
    /// A message an agent on another backend left for the agent, which this
    /// computer's link delivered (#1799).
    RemoteMessage,
}

impl AgentNoticeKindV1 {
    /// The first version of `agent_conversation.read` (and `subscribe`)
    /// that shows a notice of this kind typed; an older one shows it as the
    /// user message it was before.
    #[must_use]
    pub const fn first_read_version(self) -> u16 {
        match self {
            Self::ChildResults => 8,
            Self::RemoteMessage => 9,
        }
    }
}

/// What one notice says, in the terms a client words itself: the client
/// writes the title from these parts in its own language, never from text a
/// child wrote.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNoticeV1 {
    pub kind: AgentNoticeKindV1,
    pub parts: Vec<AgentNoticePartV1>,
    /// Names what the notice holds. Withdrawing a waiting notice names the
    /// revision the person saw, so one that changed since is not withdrawn
    /// unseen.
    pub revision: String,
    /// Who a remote message is from; no other kind has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<AgentNoticeSenderV1>,
}

/// Who a remote message is from, as this backend recorded it: a label of its
/// own words, and the agent on another backend that its link read, when it
/// read one. On the backend a computer relays a message to, the sender is a
/// claim, by label alone. Only a client shows the remote agent's ID and
/// name; the agent's input is the message as this backend framed it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNoticeSenderV1 {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<AgentNoticeRemoteSenderV1>,
}

/// An agent on another backend: this computer's profile of that backend,
/// and the agent's ID and Run name there. Text from another machine, bounded
/// and checked, never resolved against this backend's agents.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNoticeRemoteSenderV1 {
    pub profile_id: String,
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One child's part in a notice.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNoticePartV1 {
    /// The child Agent, when this backend recorded it.
    pub agent_id: Option<AgentIdV1>,
    /// The name the Run was started under.
    pub name: String,
    pub outcome: ChildOutcomeV1,
}

impl AgentNoticeV1 {
    /// A message from `sender`, which never changes while it waits.
    #[must_use]
    pub fn remote_message(sender: AgentNoticeSenderV1) -> Self {
        Self {
            kind: AgentNoticeKindV1::RemoteMessage,
            parts: Vec::new(),
            revision: "remote-message".into(),
            sender: Some(sender),
        }
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        let token = |value: &str| {
            !value.is_empty() && value.len() <= MAX_NOTICE_TOKEN_BYTES && !value.contains('\0')
        };
        if !token(&self.revision) {
            return invalid("notice.revision", "must be bounded and nonempty");
        }
        match (self.kind, &self.sender) {
            (AgentNoticeKindV1::ChildResults, None) => {
                if self.parts.is_empty() || self.parts.len() > MAX_AGENT_NOTICE_PARTS_V1 {
                    return invalid("notice.parts", "must name 1 to 256 parts");
                }
                if !self.parts.iter().all(|part| token(&part.name)) {
                    return invalid("notice", "must hold bounded, nonempty names");
                }
                Ok(())
            }
            (AgentNoticeKindV1::RemoteMessage, Some(sender)) if self.parts.is_empty() => {
                sender.validate()
            }
            _ => invalid("notice", "holds what its kind doesn't"),
        }
    }
}

impl AgentNoticeSenderV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        if self.label.is_empty()
            || self.label.len() > MAX_NOTICE_TOKEN_BYTES
            || self.label.chars().any(char::is_control)
        {
            return invalid("notice.sender.label", "must be bounded plain text");
        }
        let Some(remote) = &self.remote else {
            return Ok(());
        };
        if !valid_backend_profile_id(&remote.profile_id) {
            return invalid("notice.sender.remote.profileId", "must be a profile ID");
        }
        if validate_domain_id(&remote.agent_id).is_err() {
            return invalid("notice.sender.remote.agentId", "must be an Agent ID");
        }
        if let Some(name) = &remote.name {
            agent_name("notice.sender.remote.name", name)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn notice(parts: usize) -> AgentNoticeV1 {
        AgentNoticeV1 {
            kind: AgentNoticeKindV1::ChildResults,
            parts: (0..parts)
                .map(|index| AgentNoticePartV1 {
                    agent_id: Some(AgentIdV1::new(format!("agent-{index}")).unwrap()),
                    name: format!("work-{index}"),
                    outcome: ChildOutcomeV1::TurnCompleted,
                })
                .collect(),
            revision: "3f2a".into(),
            sender: None,
        }
    }

    #[test]
    fn a_notice_names_its_parts_on_the_wire_and_refuses_none_or_too_many() {
        let one = notice(1);
        one.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&one).unwrap(),
            json!({
                "kind": "child_results",
                "parts": [{"agentId": "agent-0", "name": "work-0", "outcome": "turn_completed"}],
                "revision": "3f2a",
            })
        );
        assert!(notice(0).validate().is_err());
        assert!(notice(MAX_AGENT_NOTICE_PARTS_V1 + 1).validate().is_err());
        let mut unnamed = notice(1);
        unnamed.parts[0].name.clear();
        assert!(unnamed.validate().is_err());
    }

    fn sender(remote: Option<(&str, &str, Option<&str>)>) -> AgentNoticeSenderV1 {
        AgentNoticeSenderV1 {
            label: "an agent on build-box".into(),
            remote: remote.map(|(profile_id, agent_id, name)| AgentNoticeRemoteSenderV1 {
                profile_id: profile_id.into(),
                agent_id: agent_id.into(),
                name: name.map(Into::into),
            }),
        }
    }

    /// A remote message names its sender, which no other kind does, and holds
    /// no parts; its sender is bounded and checked text from another machine.
    #[test]
    fn a_remote_message_names_its_sender_and_nothing_else() {
        let message = AgentNoticeV1::remote_message(sender(Some((
            "build-box",
            "agent-remote-1",
            Some("claude-3"),
        ))));
        message.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            json!({
                "kind": "remote_message",
                "parts": [],
                "revision": "remote-message",
                "sender": {
                    "label": "an agent on build-box",
                    "remote": { "profileId": "build-box", "agentId": "agent-remote-1", "name": "claude-3" }
                }
            })
        );
        // A relayed sender is a claim: a label alone.
        AgentNoticeV1::remote_message(sender(None))
            .validate()
            .unwrap();
        for bad in [
            sender(Some(("Build-Box", "agent-remote-1", None))),
            sender(Some(("build-box", "agent remote", None))),
            sender(Some(("build-box", "agent-remote-1", Some("claude 3")))),
            AgentNoticeSenderV1 {
                label: "an agent\non build-box".into(),
                remote: None,
            },
        ] {
            assert!(AgentNoticeV1::remote_message(bad).validate().is_err());
        }
        // Neither kind holds what the other does.
        let mut with_parts = AgentNoticeV1::remote_message(sender(None));
        with_parts.parts = notice_parts();
        assert!(with_parts.validate().is_err());
        let mut child_with_sender = notice(1);
        child_with_sender.sender = Some(sender(None));
        assert!(child_with_sender.validate().is_err());
        // A reader before v9 sees no remote message typed.
        assert_eq!(AgentNoticeKindV1::ChildResults.first_read_version(), 8);
        assert_eq!(AgentNoticeKindV1::RemoteMessage.first_read_version(), 9);
    }

    fn notice_parts() -> Vec<AgentNoticePartV1> {
        notice(1).parts
    }
}
