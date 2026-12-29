//! Dure's own notice in a conversation (#1795). The agent reads it as input,
//! and a person sees it as Dure's, never as their own message. Only the
//! backend writes one; a client reads it in the conversation read form that
//! first carries its kind (`agent_conversation.read.v8` for children's
//! results, `v9` for a message from an agent on another backend, `v10` for
//! every later kind), where a delivered notice is its own timeline row and a
//! waiting one is marked on its queued input. An older reader sees the same
//! input as before: a user message, and a queued input without the mark.
//!
//! From v10 every notice carries a summary, one English sentence that stands
//! alone, and a reader draws a kind it doesn't know as that sentence: a later
//! kind needs no version of its own (#2790). A notice of a later kind is
//! stored with its summary; children's results and remote messages are
//! stored as before, as an older backend reads them, and summarized when
//! read. The backend reads a kind it doesn't know from the summary stored
//! with it, so a notice a newer Dure wrote never makes a conversation
//! unreadable; it never writes such a notice back.

use serde::{Deserialize, Serialize};

use dure_app_protocol::valid_backend_profile_id;

use crate::domain_store::validate_domain_id;
use crate::{
    AccountRecoveryCauseV1, AgentIdV1, AgentTurnFailureReasonV1, ChildOutcomeV1,
    DomainStoreErrorV1, ProviderIdV1, agent_name,
};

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
    /// The conversation moved to another account, which continues the turn
    /// a stop ended (#2790). It names no account; only the provider, when
    /// the move went on with another one (#2857).
    AccountMove,
    /// Dure asks a cloud agent to repeat the answer of a turn it lost
    /// contact with (#4436).
    LostAnswer,
    /// Dure tells the agent that its last turn was cut off (#3099).
    CutTurn,
    /// A kind a newer Dure wrote, read as a plain notice with its summary.
    #[serde(other)]
    Unknown,
}

/// The read version from which every notice carries its summary, and the
/// last one a kind needs: a later kind is first read in it.
pub const AGENT_NOTICE_SUMMARY_READ_VERSION: u16 = 10;

impl AgentNoticeKindV1 {
    /// The first version of `agent_conversation.read` (and `subscribe`)
    /// that shows a notice of this kind typed; an older one shows it as the
    /// user message it was before.
    #[must_use]
    pub const fn first_read_version(self) -> u16 {
        match self {
            Self::ChildResults => 8,
            Self::RemoteMessage => 9,
            Self::AccountMove | Self::LostAnswer | Self::CutTurn | Self::Unknown => {
                AGENT_NOTICE_SUMMARY_READ_VERSION
            }
        }
    }

    /// Whether Dure gives a notice of this kind again under a second ID, as
    /// the notice it was, when its agent never had it: every kind this build
    /// knows. One a newer Dure wrote is left as it is.
    #[must_use]
    pub const fn given_again(self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

/// What one notice says, in the terms a client words itself: the client
/// writes the title from these parts in its own language, never from text a
/// child wrote. Fields a newer Dure added are not read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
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
    /// Why the turn an account move continues stopped, as a turn-failure
    /// reason; no other kind has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<AgentTurnFailureReasonV1>,
    /// The provider an account move went on with, when it moved the
    /// conversation to another provider (#2857); no other kind has one. An
    /// app that predates it draws the notice by its summary, which names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderIdV1>,
    /// The provider that move left, whose recovery settings can make the
    /// next one without a person; an app that predates it reads the summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_provider: Option<ProviderIdV1>,
    /// What the notice says, in one English sentence that stands alone:
    /// stored with a notice of a kind an older backend doesn't know, and
    /// otherwise summarized when read ([`Self::for_read`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl<'de> Deserialize<'de> for AgentNoticeV1 {
    /// A kind this version knows reads as it was written, without the fields
    /// a newer Dure added. Any other notice, a known kind with values only a
    /// newer Dure writes among them, reads as a plain notice with the summary
    /// stored with it, when that is one this version would store.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Known {
            kind: AgentNoticeKindV1,
            parts: Vec<AgentNoticePartV1>,
            revision: String,
            #[serde(default)]
            sender: Option<AgentNoticeSenderV1>,
            #[serde(default)]
            stopped_by: Option<AgentTurnFailureReasonV1>,
            #[serde(default)]
            provider: Option<ProviderIdV1>,
            #[serde(default)]
            from_provider: Option<ProviderIdV1>,
            #[serde(default)]
            summary: Option<String>,
        }
        let value = serde_json::Value::deserialize(deserializer)?;
        if let Ok(known) = Known::deserialize(&value) {
            // A kind an older backend reads keeps the form it reads.
            let summary = known
                .summary
                .filter(|_| known.kind.first_read_version() >= AGENT_NOTICE_SUMMARY_READ_VERSION);
            let notice = Self {
                kind: known.kind,
                parts: known.parts,
                revision: known.revision,
                sender: known.sender,
                stopped_by: known.stopped_by,
                provider: known.provider,
                from_provider: known.from_provider,
                summary,
            };
            if notice.kind != AgentNoticeKindV1::Unknown && notice.validate().is_ok() {
                return Ok(notice);
            }
        }
        let text = |field: &str| value.get(field).and_then(serde_json::Value::as_str);
        Ok(Self {
            kind: AgentNoticeKindV1::Unknown,
            parts: Vec::new(),
            revision: text("revision")
                .filter(|revision| notice_token(revision))
                .unwrap_or("unknown")
                .into(),
            sender: None,
            stopped_by: None,
            provider: None,
            from_provider: None,
            summary: text("summary")
                .filter(|summary| summary_fits(summary))
                .map(Into::into),
        })
    }
}

/// The longest summary a notice stores.
const MAX_NOTICE_SUMMARY_BYTES: usize = 512;

fn notice_token(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_NOTICE_TOKEN_BYTES && !value.contains('\0')
}

fn summary_fits(summary: &str) -> bool {
    !summary.is_empty()
        && summary.len() <= MAX_NOTICE_SUMMARY_BYTES
        && !summary.chars().any(char::is_control)
}

/// `text` as a summary that fits: a control character becomes a space, and
/// the text is cut at a character's end.
fn fitted(text: &str) -> String {
    let mut fitted = String::new();
    for c in text.chars() {
        let c = if c.is_control() { ' ' } else { c };
        if fitted.len() + c.len_utf8() > MAX_NOTICE_SUMMARY_BYTES {
            break;
        }
        fitted.push(c);
    }
    fitted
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
            stopped_by: None,
            provider: None,
            from_provider: None,
            summary: None,
        }
    }

    /// The move to another account that continues a turn `stopped_by` ended.
    #[must_use]
    pub fn account_move(stopped_by: AgentTurnFailureReasonV1) -> Self {
        Self::moved(Some(stopped_by), None)
    }

    /// The move to another provider's account, which hands the work over;
    /// it continues the turn `stopped_by` ended, when it continues one
    /// (#2857).
    #[must_use]
    pub fn provider_move(
        from: ProviderIdV1,
        provider: ProviderIdV1,
        stopped_by: Option<AgentTurnFailureReasonV1>,
    ) -> Self {
        Self {
            from_provider: Some(from),
            ..Self::moved(stopped_by, Some(provider))
        }
    }

    /// Whether this is the handover of a move that continues no stopped turn:
    /// the Agent rests, so its next turn's provider is given it, and it
    /// starts none.
    #[must_use]
    pub fn hands_over_at_rest(&self) -> bool {
        self.from_provider.is_some() && self.stopped_by.is_none()
    }

    fn moved(stopped_by: Option<AgentTurnFailureReasonV1>, provider: Option<ProviderIdV1>) -> Self {
        Self {
            kind: AgentNoticeKindV1::AccountMove,
            parts: Vec::new(),
            revision: "account-move".into(),
            sender: None,
            stopped_by,
            provider,
            from_provider: None,
            summary: None,
        }
        .summarized()
    }

    /// Dure's question for the answer of a lost cloud turn.
    #[must_use]
    pub fn lost_answer() -> Self {
        Self::plain(AgentNoticeKindV1::LostAnswer, "lost-answer")
    }

    /// That the agent's last turn was cut off.
    #[must_use]
    pub fn cut_turn() -> Self {
        Self::plain(AgentNoticeKindV1::CutTurn, "cut-turn")
    }

    fn plain(kind: AgentNoticeKindV1, revision: &str) -> Self {
        Self {
            kind,
            parts: Vec::new(),
            revision: revision.into(),
            sender: None,
            stopped_by: None,
            provider: None,
            from_provider: None,
            summary: None,
        }
        .summarized()
    }

    /// The notice with the summary it is stored with.
    #[must_use]
    fn summarized(mut self) -> Self {
        self.summary = Some(self.summary_text());
        self
    }

    /// The notice as version `version` of the conversation read shows it:
    /// `None` when that version doesn't type its kind, which then reads as
    /// the input it is; from v10 with its summary, and before without it.
    #[must_use]
    pub fn for_read(mut self, version: u16) -> Option<Self> {
        if self.kind.first_read_version() > version {
            return None;
        }
        let summary = self.summary.take();
        self.summary = (version >= AGENT_NOTICE_SUMMARY_READ_VERSION)
            .then(|| summary.unwrap_or_else(|| self.summary_text()));
        Some(self)
    }

    /// One English sentence that says what the notice is, as one line that
    /// fits: a name in it never stops the notice.
    fn summary_text(&self) -> String {
        fitted(&match self.kind {
            AgentNoticeKindV1::ChildResults => match self.parts.as_slice() {
                [one] => format!("{} reported back.", one.name),
                parts => format!("{} Runs this agent started reported back.", parts.len()),
            },
            AgentNoticeKindV1::RemoteMessage => match &self.sender {
                Some(sender) => format!("A message from {}.", sender.label),
                None => "A message from another backend.".into(),
            },
            AgentNoticeKindV1::AccountMove => {
                let to = self
                    .provider
                    .as_ref()
                    .map_or("another account", |provider| {
                        crate::provider_display_name(provider.as_str())
                    });
                match self
                    .stopped_by
                    .and_then(AgentTurnFailureReasonV1::account_recovery_cause)
                {
                    Some(AccountRecoveryCauseV1::Limit) => {
                        format!("Moved to {to} after a usage limit. The agent continues.")
                    }
                    _ if self.stopped_by.is_none() => format!("Moved to {to}."),
                    _ => format!("Moved to {to}. The agent continues."),
                }
            }
            AgentNoticeKindV1::LostAnswer => {
                "Dure asks the agent to repeat its lost answer.".into()
            }
            AgentNoticeKindV1::CutTurn => {
                "Dure tells the agent that its last turn was cut off.".into()
            }
            AgentNoticeKindV1::Unknown => {
                "A newer Dure wrote a line here that this version can't show.".into()
            }
        })
    }

    /// Whether the notice is one this backend may store: of a kind it knows,
    /// with its summary when an older backend may not know the kind. A
    /// notice read from what a newer Dure wrote is never written back.
    pub fn validate_written(&self) -> Result<(), DomainStoreErrorV1> {
        self.validate()?;
        let summarized = self.summary.is_some()
            || self.kind.first_read_version() < AGENT_NOTICE_SUMMARY_READ_VERSION;
        if self.kind == AgentNoticeKindV1::Unknown || !summarized {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "notice",
                reason: "is written only of a known kind, with its summary".into(),
            });
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        if !notice_token(&self.revision) {
            return invalid("notice.revision", "must be bounded and nonempty");
        }
        if self
            .summary
            .as_deref()
            .is_some_and(|summary| !summary_fits(summary))
        {
            return invalid("notice.summary", "must be one bounded line");
        }
        if self.stopped_by.is_some() && self.kind != AgentNoticeKindV1::AccountMove {
            return invalid("notice.stoppedBy", "belongs to an account move alone");
        }
        if self.from_provider.is_some() && self.provider.is_none() {
            return invalid(
                "notice.fromProvider",
                "belongs to a move to another provider",
            );
        }
        if self.provider.is_some() && self.kind != AgentNoticeKindV1::AccountMove {
            return invalid("notice.provider", "belongs to an account move alone");
        }
        match (self.kind, &self.sender) {
            (AgentNoticeKindV1::ChildResults, None) => {
                if self.parts.is_empty() || self.parts.len() > MAX_AGENT_NOTICE_PARTS_V1 {
                    return invalid("notice.parts", "must name 1 to 256 parts");
                }
                if !self.parts.iter().all(|part| notice_token(&part.name)) {
                    return invalid("notice", "must hold bounded, nonempty names");
                }
                Ok(())
            }
            (AgentNoticeKindV1::RemoteMessage, Some(sender)) if self.parts.is_empty() => {
                sender.validate()
            }
            (
                AgentNoticeKindV1::AccountMove
                | AgentNoticeKindV1::LostAnswer
                | AgentNoticeKindV1::CutTurn
                | AgentNoticeKindV1::Unknown,
                None,
            ) if self.parts.is_empty() => Ok(()),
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
            stopped_by: None,
            provider: None,
            from_provider: None,
            summary: None,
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

    #[test]
    fn what_dure_asks_or_tells_an_agent_is_stored_with_its_sentence() {
        for (notice, kind) in [
            (AgentNoticeV1::lost_answer(), "lost_answer"),
            (AgentNoticeV1::cut_turn(), "cut_turn"),
        ] {
            notice.validate_written().unwrap();
            let wire = serde_json::to_value(&notice).unwrap();
            assert_eq!(wire["kind"], kind);
            assert_eq!(
                serde_json::from_value::<AgentNoticeV1>(wire).unwrap(),
                notice
            );
            assert_eq!(notice.clone().for_read(9), None);
            assert_eq!(notice.clone().for_read(10), Some(notice));
        }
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

    /// An account move names only why the turn had stopped, and says in its
    /// summary that the agent goes on, with no account's name.
    #[test]
    fn an_account_move_says_why_and_names_no_account() {
        let moved = AgentNoticeV1::account_move(AgentTurnFailureReasonV1::UsageLimit);
        moved.validate_written().unwrap();
        assert_eq!(
            serde_json::to_value(&moved).unwrap(),
            json!({
                "kind": "account_move",
                "parts": [],
                "revision": "account-move",
                "stoppedBy": "usage_limit",
                "summary": "Moved to another account after a usage limit. The agent continues."
            })
        );
        assert_eq!(
            AgentNoticeV1::account_move(AgentTurnFailureReasonV1::AuthenticationFailed).summary,
            Some("Moved to another account. The agent continues.".into())
        );
        let mut child_with_reason = notice(1);
        child_with_reason.stopped_by = Some(AgentTurnFailureReasonV1::UsageLimit);
        assert!(child_with_reason.validate().is_err());
        // Only a kind an older backend may not know is stored with its
        // summary; today's kinds are stored as before.
        let unsummarized = AgentNoticeV1 {
            summary: None,
            ..moved
        };
        assert!(unsummarized.validate_written().is_err());
        notice(1).validate_written().unwrap();
        AgentNoticeV1::remote_message(sender(None))
            .validate_written()
            .unwrap();
    }

    #[test]
    fn a_move_to_another_provider_names_the_provider_and_no_account() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let codex = ProviderIdV1::new("codex").unwrap();
        let moved = AgentNoticeV1::provider_move(
            claude.clone(),
            codex.clone(),
            Some(AgentTurnFailureReasonV1::UsageLimit),
        );
        moved.validate_written().unwrap();
        let wire = serde_json::to_value(&moved).unwrap();
        assert_eq!(
            wire,
            json!({
                "kind": "account_move",
                "parts": [],
                "revision": "account-move",
                "stoppedBy": "usage_limit",
                "provider": "codex",
                "fromProvider": "claude",
                "summary": "Moved to Codex after a usage limit. The agent continues."
            })
        );
        let read: AgentNoticeV1 = serde_json::from_value(wire).unwrap();
        assert_eq!(read, moved);
        assert_eq!(
            read.for_read(AGENT_NOTICE_SUMMARY_READ_VERSION)
                .unwrap()
                .summary,
            moved.summary
        );
        assert_eq!(
            AgentNoticeV1::provider_move(claude.clone(), codex.clone(), None).summary,
            Some("Moved to Codex.".into())
        );
        // The released app reads it by its summary, so none is written
        // without one.
        let mut unsummarized = moved.clone();
        unsummarized.summary = None;
        assert!(unsummarized.validate_written().is_err());
        // One an earlier Dure stored has no provider it left.
        let mut stored = serde_json::to_value(&moved).unwrap();
        stored.as_object_mut().unwrap().remove("fromProvider");
        let stored: AgentNoticeV1 = serde_json::from_value(stored).unwrap();
        assert_eq!(stored.kind, AgentNoticeKindV1::AccountMove);
        assert_eq!(stored.from_provider, None);
        let mut child_with_provider = notice(1);
        child_with_provider.provider = Some(codex);
        assert!(child_with_provider.validate().is_err());
    }

    /// From v10 on, a notice of a kind this version doesn't know, or with a
    /// field it doesn't, reads as a plain notice by its summary; one without
    /// a summary, by a sentence of its own. None is ever written.
    #[test]
    fn a_notice_this_version_cannot_show_reads_by_its_summary() {
        let later: AgentNoticeV1 = serde_json::from_value(json!({
            "kind": "a_later_kind",
            "parts": [],
            "revision": "later-1",
            "colour": "teal",
            "summary": "Something a later Dure says."
        }))
        .unwrap();
        assert_eq!(later.kind, AgentNoticeKindV1::Unknown);
        assert_eq!(
            later.summary.as_deref(),
            Some("Something a later Dure says.")
        );
        assert!(later.validate().is_ok());
        assert!(later.validate_written().is_err());
        let read = later.clone().for_read(10).unwrap();
        assert_eq!(
            read.summary.as_deref(),
            Some("Something a later Dure says.")
        );
        assert!(later.for_read(9).is_none());

        let bare: AgentNoticeV1 = serde_json::from_value(json!({"kind": "another"})).unwrap();
        assert_eq!(
            bare.for_read(10).unwrap().summary.as_deref(),
            Some("A newer Dure wrote a line here that this version can't show.")
        );

        // A known kind with a field it doesn't know keeps its kind.
        let mut known = serde_json::to_value(notice(1)).unwrap();
        known["colour"] = json!("teal");
        let known: AgentNoticeV1 = serde_json::from_value(known).unwrap();
        assert_eq!(known.kind, AgentNoticeKindV1::ChildResults);
        assert_eq!(known.parts.len(), 1);

        // A summary a newer Dure stored with today's kinds is not kept: they
        // stay in the form an older backend reads.
        let mut stored = serde_json::to_value(notice(1)).unwrap();
        stored["summary"] = json!("Newer words.");
        let stored: AgentNoticeV1 = serde_json::from_value(stored).unwrap();
        assert_eq!(
            (stored.kind, stored.summary),
            (AgentNoticeKindV1::ChildResults, None)
        );

        // Today's notices without a stored summary are given theirs at v10,
        // and none before.
        assert_eq!(
            notice(1).for_read(10).unwrap().summary.as_deref(),
            Some("work-0 reported back.")
        );
        assert_eq!(notice(1).for_read(9).unwrap().summary, None);
        assert_eq!(
            AgentNoticeV1::remote_message(sender(None))
                .for_read(9)
                .unwrap()
                .summary,
            None
        );
    }

    #[test]
    fn a_summary_is_made_to_fit_never_refused() {
        // A name with a line break in it reads on one line.
        let mut broken = notice(1);
        broken.parts[0].name = "work\n5".into();
        broken.validate_written().unwrap();
        let read = broken.for_read(10).unwrap();
        assert_eq!(read.summary.as_deref(), Some("work 5 reported back."));
        read.validate().unwrap();
        // A long one is cut at a character's end.
        let long = fitted(&"가".repeat(200));
        assert_eq!(long, "가".repeat(170));
        assert!(summary_fits(&long));
    }
}
