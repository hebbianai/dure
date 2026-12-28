//! Push registration belongs to a paired device, not a terminal attachment.
use serde::{Deserialize, Serialize};

mod grant;
mod registration;

pub use grant::{
    MAX_GRANT_CLAIMS_BYTES, MAX_GRANT_SIGNATURE_BYTES, PUSH_GRANT_CONTEXT,
    PUSH_GRANT_LIFETIME_SECS, PUSH_GRANT_MAX_FUTURE_SKEW_SECS, PUSH_GRANT_MAX_LIFETIME_SECS,
    PUSH_GRANT_VERSION, PUSH_KEY_BYTES, PushChallenge, PushGrant, PushGrantClaims,
    PushGrantClaimsRead, PushGrantError, PushNonce, grant_signing_input, push_key_id,
};
pub use registration::{
    MAX_RESULT_BYTES, PUSH_REGISTRATION_VERSION, PushRefusal, PushRegistration,
    PushRegistrationResult, encode_registration_result, read_registration_result,
};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct ApnsToken(String);

impl TryFrom<String> for ApnsToken {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        // APNs token lengths are not a public fixed-size contract.
        if value.is_empty()
            || value.len() > 512
            || value.len() % 2 != 0
            || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("Invalid APNs device token");
        }
        Ok(Self(value.to_ascii_lowercase()))
    }
}

impl From<ApnsToken> for String {
    fn from(value: ApnsToken) -> Self {
        value.0
    }
}

impl std::fmt::Debug for ApnsToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ApnsToken(<redacted>)")
    }
}

impl ApnsToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApnsEnvironment {
    Sandbox,
    Production,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PushPreference {
    All,
    Approvals,
}

impl PushPreference {
    /// Whether a phone with this preference takes alerts of `kind`.
    #[must_use]
    pub fn accepts(self, kind: PushKind) -> bool {
        self == Self::All || kind == PushKind::Approval
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PushKind {
    Approval,
    /// The turn failed. The phone can open the session but has nothing to answer.
    Failure,
    /// The agent finished its turn and waits for its next prompt.
    Done,
    /// The provider asks a question, or shows a trust or sign-in prompt, in
    /// its terminal. A prompt written now would answer it, so none is sent.
    Input,
    /// A notice (`dure notify`): an agent's, or a command's. Only the hub's
    /// own notices send one, within their budget. The words of an agent's,
    /// and of a command's relayed from a server, stay on the computer, which
    /// the phone asks by the notice's id.
    Message,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PushLanguage {
    En,
    Ko,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PushSubscription {
    pub token: ApnsToken,
    pub environment: ApnsEnvironment,
    pub preference: PushPreference,
    pub language: PushLanguage,
}

impl PushSubscription {
    pub fn accepts(&self, kind: PushKind) -> bool {
        self.preference.accepts(kind)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PushSubscriptionResult {
    Saved,
    Refused { detail: String },
}

/// An identifier an alert carries: the agent's catalog key (a chat-owned
/// agent's id, else its Hmux session id), or its approval's attention id and
/// terminal epoch.
///
/// It crosses the push relay and APNs, so it must stay an identifier. The
/// alphabet is the one Hmux mints opaque ids from: no space a title needs and
/// no separator a path needs, so neither can pass for one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct PushId(String);

impl TryFrom<String> for PushId {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty()
            || value.len() > 256
            || !value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'+' | b'-')
            })
        {
            return Err("Invalid push identifier");
        }
        Ok(Self(value))
    }
}

impl From<PushId> for String {
    fn from(value: PushId) -> Self {
        value.0
    }
}

impl PushId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The approval an approval alert is about: what an answer from the alert
/// must name, so it can never answer a later request of the same agent.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PushApproval {
    /// The Host's id of the pending approval.
    pub attention_id: PushId,
    /// The provider process that raised it.
    pub terminal_epoch: PushId,
}

/// Chat request ids are unique within one interaction session. The agent
/// and paired computer are already named by the surrounding alert.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushChatApproval {
    pub interaction_session_id: PushId,
    pub request_id: PushId,
}

/// Separate from terminal approvals so earlier phones offer neither action.
pub const PUSH_CHAT_APPROVAL_CATEGORY: &str = "dure.chat.request";
pub const PUSH_WHOLE_CHAT_APPROVAL_CATEGORY: &str = "dure.chat.request.whole";

/// The category the push service gives an alert about a [`PushApproval`]. The
/// service never sees the request, so the alert may not show it: its only
/// action is Deny, and a tap opens the agent. Not `dure.approval`, under which
/// older phones registered other actions: they show a category they don't know
/// without any.
pub const PUSH_APPROVAL_CATEGORY: &str = "dure.request";

/// The category the phone itself moves such an alert to once its text is the
/// whole request: Allow once and Deny.
pub const PUSH_WHOLE_APPROVAL_CATEGORY: &str = "dure.request.whole";

/// The process a finished turn's alert was raised in: a reply from the
/// alert is a prompt the Host admits only while that process is idle.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PushReply {
    pub terminal_epoch: PushId,
}

/// The alert category whose text action replies to [`PushReply`].
pub const PUSH_REPLY_CATEGORY: &str = "dure.reply";

/// The key beside `aps` under which the push relay puts [`PushAlertContext`].
pub const PUSH_ALERT_CONTEXT_KEY: &str = "dure";

/// What an APNs alert carries for the app beyond its text. Only identifiers:
/// what the agent asked or said is read from the paired computer.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushAlertContext {
    /// The agent a tap on the alert opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<PushId>,
    /// What happened, which the alert's text already says in general terms:
    /// it tells the phone what to read about the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PushKind>,
    /// The computer that raised the alert, as the phone's paired entry names
    /// it ([`crate::fingerprint::of_der`]). Sent with every alert that names
    /// an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<String>,
    /// The approval Allow once and Deny answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<PushApproval>,
    /// The Chat permission this alert answers, instead of a Host approval.
    #[serde(
        default,
        rename = "chatApproval",
        skip_serializing_if = "Option::is_none"
    )]
    pub chat_approval: Option<PushChatApproval>,
    /// The process a reply from a finished turn's alert reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<PushReply>,
    /// The id a message's words (`dure notify`) are kept under on the
    /// computer, which the phone asks for them (`HubRequest::NoticeV1`): an
    /// agent's, or a command's relayed from a server. Only ever an id: the
    /// words never ride in the push.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<PushId>,
}

impl PushAlertContext {
    /// Reads the context from a delivered alert's whole JSON payload, field
    /// by field: an alert from an older relay has none, and a malformed field
    /// is absent rather than taking the others with it.
    pub fn from_payload(payload: &[u8]) -> Self {
        let Ok(serde_json::Value::Object(mut payload)) = serde_json::from_slice(payload) else {
            return Self::default();
        };
        let Some(serde_json::Value::Object(mut context)) = payload.remove(PUSH_ALERT_CONTEXT_KEY)
        else {
            return Self::default();
        };
        if context.contains_key("approval") && context.contains_key("chatApproval") {
            context.remove("approval");
            context.remove("chatApproval");
        }
        let mut field = |name: &str| context.remove(name).unwrap_or_default();
        let kind = serde_json::from_value(field("kind")).ok();
        Self {
            session: serde_json::from_value(field("session")).ok(),
            kind,
            hub: serde_json::from_value::<String>(field("hub"))
                .ok()
                .filter(|hub| crate::fingerprint::is_fingerprint(hub)),
            approval: serde_json::from_value(field("approval")).ok(),
            chat_approval: serde_json::from_value(field("chatApproval"))
                .ok()
                .filter(|_| kind == Some(PushKind::Approval)),
            reply: serde_json::from_value(field("reply")).ok(),
            // Only a message is about a notice.
            notice: serde_json::from_value::<PushId>(field("notice"))
                .ok()
                .filter(|notice| {
                    kind == Some(PushKind::Message) && crate::notice::is_notice_id(notice.as_str())
                }),
        }
    }

    /// What the phone reads to say who and what this alert is about: the
    /// computer to ask, the agent and what happened. None for an alert from
    /// an older relay, which keeps its generic text.
    pub fn subject(&self) -> Option<(&str, &PushId, PushKind)> {
        Some((self.hub.as_deref()?, self.session.as_ref()?, self.kind?))
    }

    /// Only a group message names the Work list. Older phones still have
    /// the representative session. No notice text or count crosses the relay.
    #[must_use]
    pub fn opens_work(&self) -> bool {
        self.kind == Some(PushKind::Message)
            && self
                .notice
                .as_ref()
                .and_then(|id| id.as_str().strip_prefix(crate::notice::WORK_NOTICE_PREFIX))
                .is_some_and(|suffix| {
                    suffix.len() == 32 && suffix.bytes().all(|c| c.is_ascii_hexdigit())
                })
    }

    /// The message this alert is about: the conversation its computer keeps
    /// it in, and its number there. A kept message's notice is named by that
    /// place (`<conversation>:<seq>`). None for a notice that is in no
    /// conversation.
    pub fn message(&self) -> Option<(&str, u64)> {
        let (conversation, seq) = self.notice.as_ref()?.as_str().rsplit_once(':')?;
        let numbered = seq.bytes().all(|byte| byte.is_ascii_digit());
        (numbered && !conversation.is_empty()).then_some((conversation, seq.parse().ok()?))
    }

    /// What a reply from this alert needs: the computer to ask, the agent
    /// and its process. None for any alert that takes no reply.
    pub fn repliable(&self) -> Option<(&str, &PushId, &PushReply)> {
        Some((
            self.hub.as_deref()?,
            self.session.as_ref()?,
            self.reply.as_ref()?,
        ))
    }

    /// What an answer from this alert needs: the computer to ask, the agent
    /// and its approval. None for any alert that is not answerable.
    pub fn answerable(&self) -> Option<(&str, &PushId, &PushApproval)> {
        Some((
            self.hub.as_deref()?,
            self.session.as_ref()?,
            self.approval.as_ref()?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_bounded_normalized_and_redacted() {
        let token = ApnsToken::try_from("AA12".to_string()).unwrap();
        assert_eq!(token.as_str(), "aa12");
        assert!(!format!("{token:?}").contains("aa12"));
        for invalid in [
            "".to_string(),
            "abc".to_string(),
            "../../device".to_string(),
            "aa".repeat(257),
        ] {
            assert!(ApnsToken::try_from(invalid).is_err());
        }
    }

    #[test]
    fn approvals_only_does_not_send_completion() {
        let mut subscription = PushSubscription {
            token: "aa12".to_string().try_into().unwrap(),
            environment: ApnsEnvironment::Sandbox,
            preference: PushPreference::Approvals,
            language: PushLanguage::En,
        };
        assert!(subscription.accepts(PushKind::Approval));
        for kind in [
            PushKind::Done,
            PushKind::Failure,
            PushKind::Input,
            PushKind::Message,
        ] {
            assert!(!subscription.accepts(kind), "{kind:?}");
        }
        subscription.preference = PushPreference::All;
        assert!(subscription.accepts(PushKind::Done));
        assert!(subscription.accepts(PushKind::Failure));
        assert!(subscription.accepts(PushKind::Message));
    }

    #[test]
    fn a_push_id_is_an_identifier_never_a_path_or_a_title() {
        for valid in [
            "managed_0123456789abcdef01234567",
            "session-7a1d1b2f352c9cc587a6b8bfd7b6d2f7",
            "3f2c1a9e-58b4-4c4e-9a4f-1d2e3f4a5b6c",
            "attention-12",
        ] {
            assert_eq!(PushId::try_from(valid.to_string()).unwrap().as_str(), valid);
        }
        for invalid in [
            String::new(),
            "/Users/me/project".to_string(),
            "C:\\work\\repo".to_string(),
            "Fix the build".to_string(),
            "a".repeat(257),
        ] {
            assert!(PushId::try_from(invalid).is_err());
        }
    }

    #[test]
    fn an_alert_context_is_read_from_the_relay_payload_and_absent_otherwise() {
        let delivered =
            br#"{"aps":{"alert":{"title":"Dure","body":"x"}},"dure":{"session":"agent-1"}}"#;
        let context = PushAlertContext::from_payload(delivered);
        assert_eq!(
            context.session.map(String::from),
            Some("agent-1".to_string())
        );
        assert_eq!((context.hub, context.approval), (None, None));
        for unusable in [
            br#"{"aps":{"alert":{"title":"Dure","body":"x"}}}"#.as_slice(),
            br#"{"aps":{},"dure":{"session":"/Users/me/project"}}"#,
            br#"{"aps":{},"dure":"agent-1"}"#,
            b"not json",
        ] {
            assert_eq!(
                PushAlertContext::from_payload(unusable),
                PushAlertContext::default()
            );
        }
    }

    #[test]
    fn an_alert_names_its_subject_only_with_its_computer_agent_and_kind() {
        let hub = crate::fingerprint::of_der(b"hub certificate");
        let context = |dure: &str| {
            PushAlertContext::from_payload(format!(r#"{{"aps":{{}},"dure":{dure}}}"#).as_bytes())
        };
        let done = context(&format!(
            r#"{{"session":"managed_1","kind":"done","hub":"{hub}"}}"#
        ));
        let (computer, session, kind) = done.subject().unwrap();
        assert_eq!(
            (computer, session.as_str(), kind),
            (hub.as_str(), "managed_1", PushKind::Done)
        );
        let message = context(&format!(
            r#"{{"session":"managed_1","kind":"message","hub":"{hub}"}}"#
        ));
        assert_eq!(message.subject().unwrap().2, PushKind::Message);
        // An older relay names no kind or computer; an unknown kind is absent.
        for unusable in [
            r#"{"session":"managed_1"}"#.to_string(),
            format!(r#"{{"session":"managed_1","hub":"{hub}"}}"#),
            format!(r#"{{"session":"managed_1","kind":"later","hub":"{hub}"}}"#),
            format!(r#"{{"kind":"approval","hub":"{hub}"}}"#),
        ] {
            let context = context(&unusable);
            assert!(context.subject().is_none(), "{unusable}");
        }
    }

    /// A message names the notice its words are kept under; any other alert,
    /// or an id that is not a short push id, names none.
    #[test]
    fn only_a_message_alert_names_its_notice() {
        let hub = crate::fingerprint::of_der(b"hub certificate");
        let notice = |kind: &str, notice: &str| {
            PushAlertContext::from_payload(
                format!(
                    r#"{{"aps":{{}},"dure":{{"session":"managed_1","kind":"{kind}","hub":"{hub}","notice":{notice}}}}}"#
                )
                .as_bytes(),
            )
            .notice
            .map(String::from)
        };
        assert_eq!(notice("message", r#""n.7f3a""#), Some("n.7f3a".to_string()));
        // A message kept in a conversation is named by its place there.
        for (named, place) in [
            ("cnv-0b:7", Some(("cnv-0b", 7))),
            ("n.7f3a", None),
            (":7", None),
            ("cnv-0b:", None),
            ("cnv-0b:+7", None),
            ("cnv-0b:99999999999999999999", None),
        ] {
            let context = PushAlertContext {
                notice: PushId::try_from(named.to_string()).ok(),
                ..PushAlertContext::default()
            };
            assert_eq!(context.message(), place, "{named}");
        }
        assert_eq!(
            notice("message", &format!(r#""n.{}""#, "a".repeat(62))).map(|id| id.len()),
            Some(64)
        );
        for (kind, id) in [
            ("done", r#""n.7f3a""#.to_string()),
            ("approval", r#""n.7f3a""#.to_string()),
            ("message", r#""n 7f3a""#.to_string()),
            ("message", format!(r#""n.{}""#, "a".repeat(63))),
            ("message", "7".to_string()),
        ] {
            assert_eq!(notice(kind, &id), None, "{kind} {id}");
        }
        // The rest of the alert stays readable without it.
        let message = PushAlertContext::from_payload(
            format!(r#"{{"aps":{{}},"dure":{{"session":"managed_1","kind":"message","hub":"{hub}","notice":7}}}}"#)
                .as_bytes(),
        );
        assert_eq!(message.subject().unwrap().2, PushKind::Message);
    }

    #[test]
    fn a_finished_turn_alert_takes_a_reply_only_with_its_computer_agent_and_process() {
        let hub = crate::fingerprint::of_der(b"hub certificate");
        let context = |reply: &str| {
            PushAlertContext::from_payload(
                format!(
                    r#"{{"aps":{{"category":"dure.reply"}},"dure":{{"session":"managed_1","hub":"{hub}","reply":{reply}}}}}"#
                )
                .as_bytes(),
            )
        };
        let replying = context(r#"{"terminalEpoch":"7"}"#);
        let (computer, session, reply) = replying.repliable().unwrap();
        assert_eq!(
            (computer, session.as_str(), reply.terminal_epoch.as_str()),
            (hub.as_str(), "managed_1", "7")
        );
        assert!(replying.answerable().is_none());
        for unusable in [r#"{"terminalEpoch":"/dev/ttys001"}"#, r#"{}"#, r#""7""#] {
            assert!(context(unusable).repliable().is_none());
        }
        assert_eq!(
            serde_json::to_value(PushKind::Input).unwrap(),
            serde_json::json!("input")
        );
    }

    #[test]
    fn chat_approval_round_trips_without_changing_older_alerts() {
        use serde_json::json;
        let read = |dure| {
            let bytes = serde_json::to_vec(&json!({"dure": dure})).unwrap();
            serde_json::to_value(PushAlertContext::from_payload(&bytes)).unwrap()
        };
        let old =
            json!({"session":"agent","kind":"approval","hub":crate::fingerprint::of_der(b"hub")});
        assert_eq!(read(old.clone()), old);
        let mut alert = old.clone();
        alert["chatApproval"] = json!({"interactionSessionId":"chat-1","requestId":"ask-2"});
        assert_eq!(read(alert.clone()), alert);
        for bad in [
            json!({"interactionSessionId":"chat-1","requestId":"a b"}),
            json!({"interactionSessionId":"/tmp","requestId":"ask-2"}),
            json!({"interactionSessionId":"chat-1","requestId":"ask-2","tool":"ls"}),
            json!({"requestId":"ask-2"}),
            json!("ask-2"),
        ] {
            alert["chatApproval"] = bad;
            assert_eq!(read(alert.clone()), old);
        }
    }

    #[test]
    fn an_approval_alert_is_answerable_only_with_its_computer_agent_and_approval() {
        let hub = crate::fingerprint::of_der(b"hub certificate");
        let payload = |hub: &str, approval: &str| {
            format!(
                r#"{{"aps":{{"category":"dure.request"}},"dure":{{"session":"managed_1","hub":"{hub}","approval":{approval}}}}}"#
            )
        };
        let context = PushAlertContext::from_payload(
            payload(&hub, r#"{"attentionId":"attention-3","terminalEpoch":"7"}"#).as_bytes(),
        );
        let (computer, session, approval) = context.answerable().unwrap();
        assert_eq!(
            (
                computer,
                session.as_str(),
                approval.attention_id.as_str(),
                approval.terminal_epoch.as_str()
            ),
            (hub.as_str(), "managed_1", "attention-3", "7")
        );
        // A malformed field is absent; the others still open the agent.
        for (hub, approval) in [
            (
                "SHA256:short",
                r#"{"attentionId":"attention-3","terminalEpoch":"7"}"#,
            ),
            (
                hub.as_str(),
                r#"{"attentionId":"attention 3","terminalEpoch":"7"}"#,
            ),
            (hub.as_str(), r#"{"attentionId":"attention-3"}"#),
        ] {
            let context = PushAlertContext::from_payload(payload(hub, approval).as_bytes());
            assert!(context.answerable().is_none());
            assert_eq!(
                context.session.map(String::from),
                Some("managed_1".to_string())
            );
        }
    }
}
