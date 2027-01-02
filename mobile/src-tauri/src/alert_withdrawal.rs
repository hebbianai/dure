//! Phone-side withdrawal of settled delivered alerts (#5689).
//!
//! One shared rule judges delivered remote notifications across every trigger:
//! when the app comes to the front, when the person reads or answers something
//! in the app, when an alert action succeeds, and inside the notification
//! service extension whenever the next alert arrives.
//!
//! Every decision is strict and hub-scoped:
//! - Only alerts from the computer whose fresh state proves them settled are
//!   removed; other paired computers' alerts are never touched.
//! - Unknown, unreachable, or incomplete state never removes an alert.
//! - Each alert is judged by its own message sequence, turn count, or request
//!   identifier, so reading an older item keeps newer unread alerts.
//! - An alert the extension could not rewrite carries no `alertMatter` note
//!   and stays unless its original push payload names the exact approval or
//!   all conversations on that computer's personal workspace are read and
//!   answered.

use crate::alert_line::chat_permission;
use crate::HubProbe;
#[cfg(any(target_os = "ios", test))]
use crate::HubProbeSession;
use dure_hub_protocol::agent_chat::AgentChatTimeline;
use dure_hub_protocol::catalog::SessionRead;
use dure_hub_protocol::push::{PushAlertContext, PushApproval, PushChatApproval, PushKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

/// The key beside `dure` and `answerReply` in `UNNotificationContent.userInfo`
/// under which the notification service extension records an alert's matter.
pub const ALERT_MATTER_KEY: &str = "alertMatter";

/// What a rewritten alert is about, stored as opaque identifiers only so later
/// reconciliation can tell whether this exact alert is settled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AlertMatter {
    /// An answer alert (`t.*`) for `(terminalEpoch, turns)` in `SessionRead`'s
    /// exact count.
    Answer {
        #[serde(rename = "terminalEpoch")]
        terminal_epoch: String,
        turns: u64,
        /// The agent's backend id (`SessionPresentation::agent_id`), allowing
        /// immediate withdrawal when `MarkAgentReadV1` succeeds for a terminal
        /// agent whose push session key differs from its agent id.
        #[serde(rename = "agentId", default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
    },
    /// One kept Work message (`<conversation>:<seq>`).
    Kept { conversation: String, seq: u64 },
    /// A Work summary of more than one kept message (`summary_count > 1`).
    Summary { conversation: String, seq: u64 },
    /// A single-agent usage-limit notice (`limit_facts` with no group count).
    Limit { waiting: bool },
    /// A non-approval wait (or older approval without a structured request id).
    Wait {
        wait: WaitKind,
        #[serde(
            rename = "terminalEpoch",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        terminal_epoch: Option<String>,
        #[serde(
            rename = "attentionId",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        attention_id: Option<String>,
    },
}

/// Which agent wait an `AlertMatter::Wait` alert was raised for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitKind {
    Approval,
    Input,
    SignIn,
    Failure,
}

/// One delivered remote notification read from `UNUserNotificationCenter`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveredAlert {
    pub identifier: String,
    pub payload: Vec<u8>,
    /// Notification delivery time (`UNNotification.date`, Unix ms), used to
    /// prevent a delayed state snapshot from withdrawing an alert that arrived
    /// after the snapshot was requested.
    pub delivered_at_ms: Option<i64>,
}

/// Wire form of [`DeliveredAlert`] passed from `NotificationService.m`.
#[cfg(any(target_os = "ios", test))]
#[derive(Deserialize)]
pub(crate) struct WireDeliveredAlert {
    pub(crate) identifier: String,
    #[serde(rename = "userInfo")]
    pub(crate) user_info: serde_json::Value,
}

#[cfg(any(target_os = "ios", test))]
impl WireDeliveredAlert {
    pub(crate) fn into_delivered(self) -> Option<DeliveredAlert> {
        if self.identifier.is_empty() || self.identifier.starts_with("dure.notice.") {
            return None;
        }
        let payload = serde_json::to_vec(&self.user_info).ok()?;
        Some(DeliveredAlert {
            identifier: self.identifier,
            payload,
            delivered_at_ms: None,
        })
    }
}

/// Compact, cloneable summary of one session from a fresh [`HubProbe`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeSessionSnapshot {
    pub session_id: String,
    pub box_id: String,
    pub provider_id: String,
    pub terminal_epoch: String,
    pub agent_chat: bool,
    pub display_state: Option<String>,
    pub signed_out: bool,
    pub approval_attention_id: Option<String>,
    pub question_attention_id: Option<String>,
    pub read: Option<SessionRead>,
}

#[cfg(any(target_os = "ios", test))]
impl ProbeSessionSnapshot {
    pub(crate) fn from_session(row: &HubProbeSession) -> Self {
        let presentation = row.presentation.as_ref();
        Self {
            session_id: row.session.session_id.clone(),
            box_id: row.box_id.clone(),
            provider_id: row.session.provider_id.clone(),
            terminal_epoch: row.session.terminal_epoch.clone(),
            agent_chat: row.agent_chat,
            display_state: presentation.and_then(|p| p.display_state.clone()),
            signed_out: presentation.is_some_and(|p| p.signed_out == Some(true)),
            approval_attention_id: presentation
                .and_then(|p| p.approval.as_ref())
                .map(|a| a.attention_id.clone()),
            question_attention_id: presentation
                .and_then(|p| p.question.as_ref())
                .map(|q| q.attention_id.clone()),
            read: presentation.and_then(|p| p.read.clone()),
        }
    }
}

/// Compact, cloneable summary of one fresh [`HubProbe`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeSnapshot {
    pub hub_id: String,
    pub personal: bool,
    pub sessions: Vec<ProbeSessionSnapshot>,
}

impl ProbeSnapshot {
    /// None when the probe's session list could not be read (`list_error`).
    #[cfg(any(target_os = "ios", test))]
    pub(crate) fn from_probe(probe: &HubProbe) -> Option<Self> {
        if probe.list_error.is_some() {
            return None;
        }
        Some(Self {
            hub_id: probe.id.clone(),
            personal: probe.personal,
            sessions: probe
                .sessions
                .iter()
                .map(ProbeSessionSnapshot::from_session)
                .collect(),
        })
    }

    fn session(&self, session_id: &str) -> Option<&ProbeSessionSnapshot> {
        self.sessions
            .iter()
            .find(|row| row.session_id == session_id)
    }
}

/// One row from a computer's own personal workspace `recent` list (`dm`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalRow {
    pub conversation: String,
    pub newest_seq: Option<u64>,
    pub last_read_seq: u64,
    pub unread: u64,
    pub asking: u64,
}

/// Snapshot of a computer's own personal workspace `recent` DM list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalSnapshot {
    pub rows: Vec<PersonalRow>,
    /// True when the response carried no `next` cursor, so `rows` covers every
    /// direct conversation on that computer.
    pub complete: bool,
}

fn optional_u64(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<u64> {
    match obj.get(key) {
        None | Some(serde_json::Value::Null) => Some(0),
        Some(value) => value.as_u64(),
    }
}

/// Parses a `PersonalOutcome::Result(document)` returned by
/// `PersonalQuery::Recent { kinds: [Dm], .. }`. `first_page` must be true only
/// when the query carried `after: None`, so a later page without a `next`
/// cursor is never treated as the full inbox.
pub fn parse_personal_recent(
    document: &serde_json::Value,
    first_page: bool,
) -> Option<PersonalSnapshot> {
    let answer = document.get("answer")?.as_object()?;
    if answer.get("answer")?.as_str()? != "recent" {
        return None;
    }
    let with = answer.get("with")?.as_object()?;
    let items = with.get("items")?.as_array()?;
    let complete = first_page && with.get("next").is_none_or(serde_json::Value::is_null);
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let obj = item.as_object()?;
        if obj.get("kind").and_then(|v| v.as_str()) != Some("dm") {
            continue;
        }
        let conversation = obj.get("conversation")?.as_str()?;
        let newest_seq = match obj.get("newest") {
            None | Some(serde_json::Value::Null) => None,
            Some(newest) => Some(newest.as_object()?.get("seq")?.as_u64()?),
        };
        // `unread` is always serialized on `Recent` rows; fail closed if absent or malformed.
        let unread = obj.get("unread")?.as_u64()?;
        let last_read_seq = optional_u64(obj, "lastReadSeq")?;
        let asking = optional_u64(obj, "asking")?;
        rows.push(PersonalRow {
            conversation: conversation.to_owned(),
            newest_seq,
            last_read_seq,
            unread,
            asking,
        });
    }
    Some(PersonalSnapshot { rows, complete })
}

/// One action the person just completed on this phone, allowing immediate
/// withdrawal of its own alert before the next catalog refresh.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalSettlement {
    pub read_mark: Option<LocalReadMark>,
    pub terminal_approval: Option<LocalTerminalRequest>,
    pub terminal_question: Option<LocalTerminalRequest>,
    pub chat_approval: Option<LocalChatAnswer>,
    pub chat_question: Option<LocalChatAnswer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalReadMark {
    pub agent_id: String,
    pub terminal_epoch: String,
    pub read_through: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalTerminalRequest {
    pub session_id: String,
    pub terminal_epoch: String,
    pub attention_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalChatAnswer {
    pub agent_id: String,
    pub interaction_session_id: Option<String>,
    pub request_id: String,
}

/// Fresh authoritative facts gathered for ONE paired computer (`hub_id`).
pub struct HubSettlementFacts<'a> {
    pub hub_id: &'a str,
    pub probe: Option<&'a ProbeSnapshot>,
    pub personal: Option<&'a PersonalSnapshot>,
    pub chat_pages: &'a HashMap<String, AgentChatTimeline>,
    pub local: &'a LocalSettlement,
    /// When `probe` or `personal` was requested (Unix ms), set when delivered
    /// alerts were read *after* the request started (e.g., `hub_open` and
    /// `hub_personal_query`). State-based alerts and multi-message summaries
    /// delivered later than this (or without a delivery timestamp) are left
    /// alone so a suspended response never removes a newer alert.
    pub state_asked_at_ms: Option<i64>,
}

/// Reads the optional `alertMatter` note stored by the notification service
/// extension. Returns `None` when absent or unreadable.
pub fn read_alert_matter(payload: &[u8]) -> Option<AlertMatter> {
    let value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let matter = value.get(ALERT_MATTER_KEY)?;
    serde_json::from_value(matter.clone()).ok()
}

/// The `dure.kind` value carried by a silent APNs background wake (#5689).
pub const RECONCILE_KIND: &str = "reconcile";

/// Outcome of one silent APNs background wake, mapping directly to iOS
/// `UIBackgroundFetchResult`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundWakeOutcome {
    /// Fresh state from the paired computer proved at least one delivered alert
    /// settled and it was removed from Notification Center.
    NewData,
    /// Nothing stood to check for this computer, the computer is not paired, or
    /// fresh state was read cleanly and all standing alerts remain open.
    NoData,
    /// The paired computer could not be reached, timed out, or a required
    /// follow-up read failed with nothing settled.
    Failed,
}

/// Extracts the paired computer fingerprint from a silent APNs `reconcile`
/// wake payload (`{"dure":{"hub":"SHA256:...","kind":"reconcile"}}`).
/// Returns `None` for ordinary alert notifications, malformed JSON, or invalid
/// hub fingerprints.
pub fn reconcile_hub_from_payload(payload: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let dure = value
        .get(dure_hub_protocol::push::PUSH_ALERT_CONTEXT_KEY)?
        .as_object()?;
    if dure.get("kind")?.as_str()? != RECONCILE_KIND {
        return None;
    }
    let hub = dure.get("hub")?.as_str()?;
    dure_hub_protocol::fingerprint::is_fingerprint(hub).then(|| hub.to_owned())
}

/// Whether Notification Center currently holds at least one remote alert for
/// `hub_id` (excluding local failure notices `dure.notice.*`).
pub fn has_delivered_for_hub(delivered: &[DeliveredAlert], hub_id: &str) -> bool {
    delivered.iter().any(|item| {
        !item.identifier.starts_with("dure.notice.")
            && PushAlertContext::from_payload(&item.payload).hub.as_deref() == Some(hub_id)
    })
}

/// Unique hub identifiers across `delivered` that belong to remote alerts.
pub fn hubs_with_delivered(delivered: &[DeliveredAlert]) -> Vec<String> {
    let mut hubs = BTreeSet::new();
    for item in delivered {
        if item.identifier.starts_with("dure.notice.") {
            continue;
        }
        let context = PushAlertContext::from_payload(&item.payload);
        if let Some(hub) = context.hub {
            hubs.insert(hub);
        }
    }
    hubs.into_iter().collect()
}

/// Whether at least one delivered alert for `hub_id` depends on the computer's
/// personal workspace (`Kept`, `Summary`, or an unrewritten `<conv>:<seq>`).
pub fn needs_personal_for_hub(delivered: &[DeliveredAlert], hub_id: &str) -> bool {
    delivered.iter().any(|item| {
        if item.identifier.starts_with("dure.notice.") {
            return false;
        }
        let context = PushAlertContext::from_payload(&item.payload);
        if context.hub.as_deref() != Some(hub_id) {
            return false;
        }
        match read_alert_matter(&item.payload) {
            Some(AlertMatter::Kept { .. } | AlertMatter::Summary { .. }) => true,
            Some(_) => false,
            None => context.message().is_some(),
        }
    })
}

/// Chat sessions on `hub_id` that have a delivered `chatApproval` alert and
/// still read `"blocked"` in `probe`, so a fresh timeline page is needed to
/// tell whether that specific permission was replaced by another.
pub fn chat_approval_sessions_for_hub(
    delivered: &[DeliveredAlert],
    hub_id: &str,
    probe: &ProbeSnapshot,
    state_asked_at_ms: Option<i64>,
) -> Vec<(String, String)> {
    let mut needed = BTreeSet::new();
    for item in delivered {
        if item.identifier.starts_with("dure.notice.")
            || is_newer_than_state_ask(item, state_asked_at_ms)
        {
            continue;
        }
        let context = PushAlertContext::from_payload(&item.payload);
        if context.hub.as_deref() != Some(hub_id) || context.chat_approval.is_none() {
            continue;
        }
        let Some(session_id) = context.session.as_ref().map(|s| s.as_str()) else {
            continue;
        };
        if let Some(row) = probe.session(session_id) {
            if row.agent_chat && row.display_state.as_deref() == Some("blocked") {
                needed.insert((row.box_id.clone(), row.session_id.clone()));
            }
        }
    }
    needed.into_iter().collect()
}

fn is_newer_than_state_ask(item: &DeliveredAlert, state_asked_at_ms: Option<i64>) -> bool {
    let Some(asked_at_ms) = state_asked_at_ms else {
        return false;
    };
    item.delivered_at_ms
        .is_none_or(|delivered_at| delivered_at > asked_at_ms)
}

/// Returns the identifiers of delivered alerts in `delivered` whose matter is
/// proven settled by `facts` (for `facts.hub_id` only).
pub fn settled_identifiers(
    delivered: &[DeliveredAlert],
    facts: &HubSettlementFacts<'_>,
) -> Vec<String> {
    delivered
        .iter()
        .filter(|item| is_delivered_settled(item, facts))
        .map(|item| item.identifier.clone())
        .collect()
}

fn is_delivered_settled(item: &DeliveredAlert, facts: &HubSettlementFacts<'_>) -> bool {
    if item.identifier.starts_with("dure.notice.") {
        return false;
    }
    let context = PushAlertContext::from_payload(&item.payload);
    if context.hub.as_deref() != Some(facts.hub_id) {
        return false;
    }
    // Command notices and multi-agent Work group alerts have no single matter.
    if context.opens_work() {
        return false;
    }
    let session = context.session.as_ref().map(|id| id.as_str());
    let newer_than_ask = is_newer_than_state_ask(item, facts.state_asked_at_ms);

    // Structured approvals carry their exact identity in the APNs payload itself
    // and work even if the notification service extension could not rewrite them.
    if let (Some(session_id), Some(approval)) = (session, context.approval.as_ref()) {
        if newer_than_ask {
            return false;
        }
        return is_terminal_approval_settled(session_id, approval, facts);
    }
    if let (Some(session_id), Some(approval)) = (session, context.chat_approval.as_ref()) {
        if newer_than_ask {
            return false;
        }
        return is_chat_approval_settled(session_id, approval, facts);
    }

    if let Some(matter) = read_alert_matter(&item.payload) {
        return match matter {
            // Numbered turns and messages compare monotonic counts and are safe
            // even against an earlier snapshot.
            AlertMatter::Answer {
                terminal_epoch,
                turns,
                agent_id,
            } => is_answer_settled(session, agent_id.as_deref(), &terminal_epoch, turns, facts),
            AlertMatter::Kept { conversation, seq } => {
                is_kept_settled(&conversation, seq, facts.personal)
            }
            // A summary names only its first waiting message, so monotonic
            // numbers alone cannot protect a newer summary from an older inbox
            // snapshot.
            AlertMatter::Summary { conversation, seq } => {
                !newer_than_ask && is_summary_settled(&conversation, seq, facts.personal)
            }
            AlertMatter::Limit { waiting } => {
                !newer_than_ask && is_limit_settled(session, waiting, facts.probe)
            }
            AlertMatter::Wait {
                wait,
                terminal_epoch,
                attention_id,
            } => {
                !newer_than_ask
                    && is_wait_settled(
                        session,
                        wait,
                        terminal_epoch.as_deref(),
                        attention_id.as_deref(),
                        facts,
                    )
            }
        };
    }

    // Without an extension note, a `<conversation>:<seq>` notice might have
    // been a multi-message summary; settle it only with full-inbox certainty
    // from a snapshot not older than the alert.
    if context.kind == Some(PushKind::Message) {
        if let Some((conversation, seq)) = context.message() {
            return !newer_than_ask && is_summary_settled(conversation, seq, facts.personal);
        }
    }

    false
}

fn is_terminal_approval_settled(
    session_id: &str,
    alerted: &PushApproval,
    facts: &HubSettlementFacts<'_>,
) -> bool {
    if let Some(done) = &facts.local.terminal_approval {
        if done.session_id == session_id
            && done.terminal_epoch == alerted.terminal_epoch.as_str()
            && done.attention_id == alerted.attention_id.as_str()
        {
            return true;
        }
    }
    let Some(row) = facts.probe.and_then(|probe| probe.session(session_id)) else {
        return false;
    };
    let Some(state) = known_state(row) else {
        return false;
    };
    if row.agent_chat
        || (!row.terminal_epoch.is_empty() && row.terminal_epoch != alerted.terminal_epoch.as_str())
    {
        return true;
    }
    if state != "blocked" {
        return true;
    }
    // Still blocked in the same epoch: settle only if the catalog names a
    // different pending approval (older catalogs omitting `approval` keep it).
    row.approval_attention_id
        .as_deref()
        .is_some_and(|current| current != alerted.attention_id.as_str())
}

fn is_chat_approval_settled(
    session_id: &str,
    alerted: &PushChatApproval,
    facts: &HubSettlementFacts<'_>,
) -> bool {
    if let Some(done) = &facts.local.chat_approval {
        let same_interaction = done
            .interaction_session_id
            .as_deref()
            .is_none_or(|id| id == alerted.interaction_session_id.as_str());
        if done.agent_id == session_id
            && done.request_id == alerted.request_id.as_str()
            && same_interaction
        {
            return true;
        }
    }
    let Some(row) = facts.probe.and_then(|probe| probe.session(session_id)) else {
        return false;
    };
    let Some(state) = known_state(row) else {
        return false;
    };
    if !row.agent_chat || state != "blocked" {
        return true;
    }
    let Some(page) = facts.chat_pages.get(session_id) else {
        return false;
    };
    page.provider_id == row.provider_id
        && page.interaction_session_id.is_some()
        && chat_permission(page, alerted).is_none()
}

fn is_answer_settled(
    session: Option<&str>,
    agent_id: Option<&str>,
    terminal_epoch: &str,
    turns: u64,
    facts: &HubSettlementFacts<'_>,
) -> bool {
    if let Some(mark) = &facts.local.read_mark {
        let same_agent =
            agent_id == Some(mark.agent_id.as_str()) || session == Some(mark.agent_id.as_str());
        if same_agent && mark.terminal_epoch == terminal_epoch && mark.read_through >= turns {
            return true;
        }
    }
    let Some(session_id) = session else {
        return false;
    };
    let Some(read) = facts
        .probe
        .and_then(|probe| probe.session(session_id))
        .and_then(|row| row.read.as_ref())
    else {
        return false;
    };
    read.terminal_epoch == terminal_epoch && read.read_through.is_some_and(|rt| rt >= turns)
}

fn is_kept_settled(conversation: &str, seq: u64, personal: Option<&PersonalSnapshot>) -> bool {
    let Some(row) = personal.and_then(|snap| {
        snap.rows
            .iter()
            .find(|candidate| candidate.conversation == conversation)
    }) else {
        return false;
    };
    row.newest_seq.is_some_and(|newest| newest >= seq)
        && row.last_read_seq >= seq
        && row.asking == 0
}

fn is_summary_settled(conversation: &str, seq: u64, personal: Option<&PersonalSnapshot>) -> bool {
    let Some(snap) = personal.filter(|snap| snap.complete) else {
        return false;
    };
    let Some(anchor) = snap
        .rows
        .iter()
        .find(|candidate| candidate.conversation == conversation)
    else {
        return false;
    };
    if anchor.newest_seq.is_none_or(|newest| newest < seq)
        || anchor.last_read_seq < seq
        || anchor.asking > 0
    {
        return false;
    }
    snap.rows
        .iter()
        .all(|candidate| candidate.unread == 0 && candidate.asking == 0)
}

fn is_limit_settled(session: Option<&str>, waiting: bool, probe: Option<&ProbeSnapshot>) -> bool {
    let Some(row) = session.and_then(|id| probe?.session(id)) else {
        return false;
    };
    let Some(state) = known_state(row) else {
        return false;
    };
    if waiting {
        state == "working"
    } else {
        !matches!(state, "limit" | "error" | "input" | "exited")
    }
}

fn is_wait_settled(
    session: Option<&str>,
    wait: WaitKind,
    terminal_epoch: Option<&str>,
    attention_id: Option<&str>,
    facts: &HubSettlementFacts<'_>,
) -> bool {
    let Some(session_id) = session else {
        return false;
    };
    if wait == WaitKind::Input {
        if let Some(done) = &facts.local.terminal_question {
            let epoch_ok =
                terminal_epoch.is_some_and(|epoch| epoch == done.terminal_epoch.as_str());
            let id_ok = attention_id.is_some_and(|id| id == done.attention_id.as_str());
            if done.session_id == session_id && epoch_ok && id_ok {
                return true;
            }
        }
        if let Some(done) = &facts.local.chat_question {
            let id_ok = attention_id.is_some_and(|id| id == done.request_id.as_str());
            if done.agent_id == session_id && id_ok {
                return true;
            }
        }
    }
    let Some(row) = facts.probe.and_then(|probe| probe.session(session_id)) else {
        return false;
    };
    let Some(state) = known_state(row) else {
        return false;
    };
    let epoch_changed = terminal_epoch
        .filter(|epoch| !epoch.is_empty())
        .is_some_and(|epoch| !row.terminal_epoch.is_empty() && row.terminal_epoch != epoch);
    match wait {
        WaitKind::Approval => {
            epoch_changed
                || state != "blocked"
                || attention_id
                    .zip(row.approval_attention_id.as_deref())
                    .is_some_and(|(alerted, current)| alerted != current)
        }
        WaitKind::Input => {
            epoch_changed
                || state != "input"
                || row.signed_out
                || attention_id
                    .zip(row.question_attention_id.as_deref())
                    .is_some_and(|(alerted, current)| alerted != current)
        }
        WaitKind::SignIn => epoch_changed || state != "input" || !row.signed_out,
        WaitKind::Failure => epoch_changed || !matches!(state, "error" | "limit" | "exited"),
    }
}

fn known_state(row: &ProbeSessionSnapshot) -> Option<&str> {
    row.display_state
        .as_deref()
        .filter(|state| !state.is_empty() && *state != "unknown")
}

/// Fetches the computer's own personal workspace DM list (`read: "recent"`,
/// read-only) over the pinned channel within `deadline`.
#[cfg(any(target_os = "ios", test))]
pub(crate) fn fetch_personal_recent_within(
    entry: &crate::hub_store::HubEntry,
    deadline: std::time::Instant,
) -> Option<PersonalSnapshot> {
    use dure_hub_protocol::hello::HubRequest;
    use dure_hub_protocol::personal::{self, PersonalKind, PersonalOutcome, PersonalQuery};

    let relay = entry
        .relay_endpoint
        .as_deref()
        .zip(entry.server_id.as_deref());
    let left = deadline.checked_duration_since(std::time::Instant::now())?;
    let mut stream = crate::hub_client::dial_within(relay, &entry.fingerprint, left).ok()?;
    let request = HubRequest::PersonalQueryV1 {
        box_id: crate::hub_personal::OWN_BOX.to_string(),
    };
    let query = PersonalQuery::Recent {
        kinds: vec![PersonalKind::Dm],
        limit: 50,
        after: None,
    };
    let framed = personal::encode_query(&query);
    let answer = crate::hub_conversation::framed_ask_on_stream(
        &mut stream,
        &entry.token,
        request,
        framed,
        personal::read_answer,
    )
    .ok()?;
    if std::time::Instant::now() >= deadline {
        return None;
    }
    match answer.outcome {
        PersonalOutcome::Result(document) => parse_personal_recent(&document, true),
        PersonalOutcome::Failed(_) => None,
    }
}

/// Fetches a Chat timeline page (`person_views: false`, read-only) for
/// checking whether a delivered `chatApproval` was replaced while still blocked.
#[cfg(any(target_os = "ios", test))]
pub(crate) fn fetch_chat_page_within(
    entry: &crate::hub_store::HubEntry,
    box_id: &str,
    agent_id: &str,
    deadline: std::time::Instant,
) -> Option<AgentChatTimeline> {
    use dure_hub_protocol::agent_chat::AgentChatTimelineOutcome;
    use dure_hub_protocol::hello::HubRequest;

    let relay = entry
        .relay_endpoint
        .as_deref()
        .zip(entry.server_id.as_deref());
    let left = deadline.checked_duration_since(std::time::Instant::now())?;
    let mut stream = crate::hub_client::dial_within(relay, &entry.fingerprint, left).ok()?;
    let request = HubRequest::AgentChatTimelineV1 {
        box_id: box_id.to_string(),
        agent_id: agent_id.to_string(),
        before: None,
        limit: Some(8),
        person_views: Some(false),
    };
    let answer =
        crate::hub_conversation::agent_chat_timeline_on_stream(&mut stream, &entry.token, request)
            .ok()?;
    if answer.outcome != AgentChatTimelineOutcome::Timeline || std::time::Instant::now() >= deadline
    {
        return None;
    }
    answer.timeline
}

/// Reconciles delivered alerts for `hub_id` against an already-fetched probe
/// (spawning non-blocking I/O on iOS only; no-op on other targets).
/// `asked_at_ms` is when the probe was requested so a delayed response never
/// removes a state-based alert that arrived afterward.
pub(crate) fn reconcile_from_probe(app: &tauri::AppHandle, probe: &HubProbe, asked_at_ms: i64) {
    #[cfg(target_os = "ios")]
    {
        let Some(snapshot) = ProbeSnapshot::from_probe(probe) else {
            return;
        };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let delivered = crate::push_ios::delivered_remote_alerts().await;
            if delivered.is_empty() {
                return;
            }
            let hub_id = snapshot.hub_id.clone();
            let entry = crate::hub_target(&app, &hub_id).ok();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut chat_pages = HashMap::new();
            if let Some(entry) = entry.as_ref() {
                let sessions = chat_approval_sessions_for_hub(
                    &delivered,
                    &hub_id,
                    &snapshot,
                    Some(asked_at_ms),
                );
                for (box_id, session_id) in sessions {
                    let entry = entry.clone();
                    let agent_id = session_id.clone();
                    let page = tauri::async_runtime::spawn_blocking(move || {
                        fetch_chat_page_within(&entry, &box_id, &agent_id, deadline)
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(page) = page {
                        chat_pages.insert(session_id, page);
                    }
                }
            }
            let local = LocalSettlement::default();
            let facts = HubSettlementFacts {
                hub_id: &hub_id,
                probe: Some(&snapshot),
                personal: None,
                chat_pages: &chat_pages,
                local: &local,
                state_asked_at_ms: Some(asked_at_ms),
            };
            let settled = settled_identifiers(&delivered, &facts);
            if !settled.is_empty() {
                crate::push_ios::remove_delivered_alerts(&settled);
            }
        });
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (app, probe, asked_at_ms);
}

/// Reconciles delivered alerts for `hub_id` using an already-fetched personal
/// workspace `recent` response (non-blocking on iOS; no-op on other targets).
/// `asked_at_ms` is when the query was requested so a delayed inbox snapshot
/// never removes a newer summary alert.
pub(crate) fn reconcile_from_personal(
    hub_id: String,
    document: &serde_json::Value,
    first_page: bool,
    asked_at_ms: i64,
) {
    #[cfg(target_os = "ios")]
    {
        let Some(snapshot) = parse_personal_recent(document, first_page) else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            let delivered = crate::push_ios::delivered_remote_alerts().await;
            if delivered.is_empty() {
                return;
            }
            let chat_pages = HashMap::new();
            let local = LocalSettlement::default();
            let facts = HubSettlementFacts {
                hub_id: &hub_id,
                probe: None,
                personal: Some(&snapshot),
                chat_pages: &chat_pages,
                local: &local,
                state_asked_at_ms: Some(asked_at_ms),
            };
            let settled = settled_identifiers(&delivered, &facts);
            if !settled.is_empty() {
                crate::push_ios::remove_delivered_alerts(&settled);
            }
        });
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (hub_id, document, first_page, asked_at_ms);
}

/// Fetches the computer's personal workspace `recent` list only if `hub_id`
/// currently has delivered message alerts on this phone, then removes settled
/// ones, awaiting completion (including the Notification Center removal
/// barrier) within `deadline`.
pub(crate) async fn reconcile_personal_hub_within(
    app: &tauri::AppHandle,
    hub_id: &str,
    deadline: std::time::Instant,
) {
    #[cfg(target_os = "ios")]
    {
        if std::time::Instant::now() >= deadline {
            return;
        }
        let delivered =
            tokio::time::timeout_at(deadline.into(), crate::push_ios::delivered_remote_alerts())
                .await
                .unwrap_or_default();
        if !needs_personal_for_hub(&delivered, hub_id) {
            return;
        }
        let Ok(entry) = crate::hub_target(app, hub_id) else {
            return;
        };
        let personal = tokio::time::timeout_at(
            deadline.into(),
            tauri::async_runtime::spawn_blocking(move || {
                fetch_personal_recent_within(&entry, deadline)
            }),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .flatten();
        let Some(personal) = personal else {
            return;
        };
        let chat_pages = HashMap::new();
        let local = LocalSettlement::default();
        let facts = HubSettlementFacts {
            hub_id,
            probe: None,
            personal: Some(&personal),
            chat_pages: &chat_pages,
            local: &local,
            state_asked_at_ms: None,
        };
        let settled = settled_identifiers(&delivered, &facts);
        if !settled.is_empty() {
            crate::push_ios::remove_delivered_alerts_and_wait(&settled).await;
        }
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (app, hub_id, deadline);
}

/// Fire-and-forget variant of [`reconcile_personal_hub_within`] for in-app
/// commands (`MarkRead` / `Post`).
pub(crate) fn reconcile_personal_hub(app: &tauri::AppHandle, hub_id: String) {
    #[cfg(target_os = "ios")]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            reconcile_personal_hub_within(&app, &hub_id, deadline).await;
        });
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (app, hub_id);
}

/// Immediately withdraws delivered alerts for `hub_id` matched by one local
/// read mark or answered request (zero network I/O), awaiting the Notification
/// Center removal barrier so background alert actions finish removing the alert
/// before invoking iOS's completion handler.
pub(crate) async fn withdraw_local_now(hub_id: &str, local: LocalSettlement) {
    #[cfg(target_os = "ios")]
    {
        let delivered = crate::push_ios::delivered_remote_alerts().await;
        if delivered.is_empty() {
            return;
        }
        let chat_pages = HashMap::new();
        let facts = HubSettlementFacts {
            hub_id,
            probe: None,
            personal: None,
            chat_pages: &chat_pages,
            local: &local,
            state_asked_at_ms: None,
        };
        let settled = settled_identifiers(&delivered, &facts);
        if !settled.is_empty() {
            crate::push_ios::remove_delivered_alerts_and_wait(&settled).await;
        }
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (hub_id, local);
}

/// Fire-and-forget variant of [`withdraw_local_now`] for in-app commands.
pub(crate) fn withdraw_local(hub_id: String, local: LocalSettlement) {
    #[cfg(target_os = "ios")]
    {
        tauri::async_runtime::spawn(async move {
            withdraw_local_now(&hub_id, local).await;
        });
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (hub_id, local);
}

/// Reconciles every paired computer that currently has at least one delivered
/// remote notification on this phone (called when the app launches or comes to
/// the front). Each computer runs concurrently with its own deadline so one
/// offline computer cannot starve another, and zero network calls run when no
/// alerts are delivered.
pub(crate) async fn reconcile_all_delivered(app: &tauri::AppHandle) {
    #[cfg(target_os = "ios")]
    {
        let delivered = crate::push_ios::delivered_remote_alerts().await;
        let hubs = hubs_with_delivered(&delivered);
        if hubs.is_empty() {
            return;
        }
        let mut tasks = Vec::with_capacity(hubs.len());
        for hub_id in hubs {
            let Ok(entry) = crate::hub_target(app, &hub_id) else {
                continue;
            };
            let delivered_for_hub = delivered.clone();
            tasks.push(tauri::async_runtime::spawn(async move {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
                let settled = tauri::async_runtime::spawn_blocking(move || {
                    reconcile_hub_blocking(&entry, &delivered_for_hub, deadline)
                })
                .await
                .ok()
                .unwrap_or_default();
                if !settled.is_empty() {
                    crate::push_ios::remove_delivered_alerts(&settled);
                }
            }));
        }
        for task in tasks {
            let _ = task.await;
        }
    }
    #[cfg(not(target_os = "ios"))]
    let _ = app;
}

/// Result of reconciling one paired computer's delivered alerts.
#[cfg(any(target_os = "ios", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReconcileOutcome {
    pub(crate) settled: Vec<String>,
    /// True when a required follow-up fetch (personal inbox or Chat timeline
    /// page for a still-blocked `chatApproval`) failed or timed out.
    pub(crate) incomplete: bool,
}

#[cfg(any(target_os = "ios", test))]
impl ReconcileOutcome {
    pub(crate) fn wake_outcome(&self) -> BackgroundWakeOutcome {
        if !self.settled.is_empty() {
            BackgroundWakeOutcome::NewData
        } else if self.incomplete {
            BackgroundWakeOutcome::Failed
        } else {
            BackgroundWakeOutcome::NoData
        }
    }
}

/// How lookup of a paired computer turned out for a background wake.
#[cfg(any(target_os = "ios", test))]
enum WakeTarget<T> {
    Paired(T),
    Unknown,
    StoreFailed,
}

/// Pure orchestration for a silent APNs `kind: "reconcile"` wake (#5689):
/// checks Notification Center first (zero network I/O when no alerts stand for
/// `hub_id`), reconciles only `hub_id` within `network_deadline`, awaits the
/// removal barrier when anything settled, and never touches the WebView or
/// marks anything read/seen.
#[cfg(any(target_os = "ios", test))]
async fn reconcile_background_wake_with<T, FD, FT, FR, RM, FutD, FutT, FutR, FutM>(
    hub_id: &str,
    total_budget: std::time::Duration,
    network_budget: std::time::Duration,
    list_delivered: FD,
    lookup_target: FT,
    reconcile_hub: FR,
    remove_and_wait: RM,
) -> BackgroundWakeOutcome
where
    FD: FnOnce() -> FutD,
    FutD: std::future::Future<Output = Vec<DeliveredAlert>>,
    FT: FnOnce(&str) -> FutT,
    FutT: std::future::Future<Output = WakeTarget<T>>,
    FR: FnOnce(T, Vec<DeliveredAlert>, std::time::Instant) -> FutR,
    FutR: std::future::Future<Output = Option<ReconcileOutcome>>,
    RM: FnOnce(Vec<String>) -> FutM,
    FutM: std::future::Future<Output = ()>,
{
    tokio::time::timeout(total_budget, async move {
        let network_deadline = std::time::Instant::now() + network_budget;
        let delivered = list_delivered().await;
        if !has_delivered_for_hub(&delivered, hub_id) {
            return BackgroundWakeOutcome::NoData;
        }
        let target = match lookup_target(hub_id).await {
            WakeTarget::Paired(target) => target,
            WakeTarget::Unknown => return BackgroundWakeOutcome::NoData,
            WakeTarget::StoreFailed => return BackgroundWakeOutcome::Failed,
        };
        let Some(outcome) = reconcile_hub(target, delivered, network_deadline).await else {
            return BackgroundWakeOutcome::Failed;
        };
        let wake = outcome.wake_outcome();
        if !outcome.settled.is_empty() {
            remove_and_wait(outcome.settled).await;
        }
        wake
    })
    .await
    .unwrap_or(BackgroundWakeOutcome::Failed)
}

/// Handles one silent APNs `kind: "reconcile"` wake natively without touching
/// the WebView or marking anything read/seen (#5689). Bounded under iOS's
/// ~30 s background execution limit so `fetchCompletionHandler` always runs.
#[cfg(target_os = "ios")]
pub(crate) async fn reconcile_background_wake(
    app: &tauri::AppHandle,
    hub_id: &str,
) -> BackgroundWakeOutcome {
    const TOTAL_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);
    const NETWORK_BUDGET: std::time::Duration = std::time::Duration::from_secs(18);
    reconcile_background_wake_with(
        hub_id,
        TOTAL_BUDGET,
        NETWORK_BUDGET,
        crate::push_ios::delivered_remote_alerts,
        |id| {
            let app = app.clone();
            let id = id.to_owned();
            async move {
                tauri::async_runtime::spawn_blocking(move || match crate::hub_target(&app, &id) {
                    Ok(entry) => WakeTarget::Paired(entry),
                    Err(error) if error.code == "hub_unknown" => WakeTarget::Unknown,
                    Err(_) => WakeTarget::StoreFailed,
                })
                .await
                .unwrap_or(WakeTarget::StoreFailed)
            }
        },
        |entry, delivered, deadline| async move {
            tauri::async_runtime::spawn_blocking(move || {
                reconcile_hub_blocking_outcome(&entry, &delivered, deadline)
            })
            .await
            .ok()
            .flatten()
        },
        |settled| async move {
            crate::push_ios::remove_delivered_alerts_and_wait(&settled).await;
        },
    )
    .await
}

/// Blocking reconciliation for ONE paired computer, used by foreground
/// reconciliation and Slice 3 background wakes.
#[cfg(target_os = "ios")]
pub(crate) fn reconcile_hub_blocking(
    entry: &crate::hub_store::HubEntry,
    delivered: &[DeliveredAlert],
    deadline: std::time::Instant,
) -> Vec<String> {
    reconcile_hub_blocking_outcome(entry, delivered, deadline)
        .map(|outcome| outcome.settled)
        .unwrap_or_default()
}

#[cfg(target_os = "ios")]
fn reconcile_hub_blocking_outcome(
    entry: &crate::hub_store::HubEntry,
    delivered: &[DeliveredAlert],
    deadline: std::time::Instant,
) -> Option<ReconcileOutcome> {
    let probe = crate::connect_to_within(entry, deadline)
        .ok()
        .and_then(|probe| ProbeSnapshot::from_probe(&probe))?;
    Some(reconcile_hub_with_probe_outcome(
        entry,
        &probe,
        delivered,
        HashMap::new(),
        deadline,
    ))
}

/// Like [`reconcile_hub_blocking`], reusing an already-fetched [`ProbeSnapshot`]
/// (and any already-fetched Chat timeline pages, as in the notification service
/// extension).
#[cfg(any(target_os = "ios", test))]
pub(crate) fn reconcile_hub_with_probe(
    entry: &crate::hub_store::HubEntry,
    probe: &ProbeSnapshot,
    delivered: &[DeliveredAlert],
    chat_pages: HashMap<String, AgentChatTimeline>,
    deadline: std::time::Instant,
) -> Vec<String> {
    reconcile_hub_with_probe_outcome(entry, probe, delivered, chat_pages, deadline).settled
}

#[cfg(any(target_os = "ios", test))]
pub(crate) fn reconcile_hub_with_probe_outcome(
    entry: &crate::hub_store::HubEntry,
    probe: &ProbeSnapshot,
    delivered: &[DeliveredAlert],
    mut chat_pages: HashMap<String, AgentChatTimeline>,
    deadline: std::time::Instant,
) -> ReconcileOutcome {
    let hub_id = &entry.id;
    let mut incomplete = false;
    let personal = if probe.personal && needs_personal_for_hub(delivered, hub_id) {
        let fetched = fetch_personal_recent_within(entry, deadline);
        if fetched.is_none() {
            incomplete = true;
        }
        fetched
    } else {
        None
    };
    for (box_id, session_id) in chat_approval_sessions_for_hub(delivered, hub_id, probe, None) {
        if chat_pages.contains_key(&session_id) {
            continue;
        }
        match fetch_chat_page_within(entry, &box_id, &session_id, deadline) {
            Some(page) => {
                chat_pages.insert(session_id, page);
            }
            None => incomplete = true,
        }
    }
    let local = LocalSettlement::default();
    let facts = HubSettlementFacts {
        hub_id,
        probe: Some(probe),
        personal: personal.as_ref(),
        chat_pages: &chat_pages,
        local: &local,
        state_asked_at_ms: None,
    };
    ReconcileOutcome {
        settled: settled_identifiers(delivered, &facts),
        incomplete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::agent_chat::{AgentChatPending, AgentChatPendingKind};
    use serde_json::json;

    const HUB_A: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const HUB_B: &str = "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

    fn delivered(id: &str, user_info: serde_json::Value) -> DeliveredAlert {
        DeliveredAlert {
            identifier: id.into(),
            payload: serde_json::to_vec(&user_info).unwrap(),
            delivered_at_ms: None,
        }
    }

    fn delivered_at(id: &str, at_ms: i64, user_info: serde_json::Value) -> DeliveredAlert {
        DeliveredAlert {
            identifier: id.into(),
            payload: serde_json::to_vec(&user_info).unwrap(),
            delivered_at_ms: Some(at_ms),
        }
    }

    fn session(session_id: &str, state: Option<&str>) -> ProbeSessionSnapshot {
        ProbeSessionSnapshot {
            session_id: session_id.into(),
            box_id: "this-laptop".into(),
            provider_id: "claude".into(),
            terminal_epoch: "epoch-1".into(),
            agent_chat: false,
            display_state: state.map(str::to_owned),
            signed_out: false,
            approval_attention_id: None,
            question_attention_id: None,
            read: None,
        }
    }

    fn probe(hub_id: &str, sessions: Vec<ProbeSessionSnapshot>) -> ProbeSnapshot {
        ProbeSnapshot {
            hub_id: hub_id.into(),
            personal: true,
            sessions,
        }
    }

    fn check(
        items: &[DeliveredAlert],
        hub_id: &str,
        p: Option<&ProbeSnapshot>,
        personal: Option<&PersonalSnapshot>,
        chat_pages: &HashMap<String, AgentChatTimeline>,
        local: &LocalSettlement,
    ) -> Vec<String> {
        settled_identifiers(
            items,
            &HubSettlementFacts {
                hub_id,
                probe: p,
                personal,
                chat_pages,
                local,
                state_asked_at_ms: None,
            },
        )
    }

    #[test]
    fn multi_computer_isolation_and_unreachable_preservation() {
        let items = vec![
            delivered(
                "alert-a",
                json!({
                    "dure": {
                        "hub": HUB_A, "session": "agent-1", "kind": "approval",
                        "approval": { "attentionId": "att-1", "terminalEpoch": "epoch-1" }
                    }
                }),
            ),
            delivered(
                "alert-b",
                json!({
                    "dure": {
                        "hub": HUB_B, "session": "agent-1", "kind": "approval",
                        "approval": { "attentionId": "att-1", "terminalEpoch": "epoch-1" }
                    }
                }),
            ),
            delivered(
                "dure.notice.1",
                json!({
                    "dure": {
                        "hub": HUB_A, "session": "agent-1", "kind": "approval",
                        "approval": { "attentionId": "att-1", "terminalEpoch": "epoch-1" }
                    }
                }),
            ),
        ];
        let empty_pages = HashMap::new();
        let no_local = LocalSettlement::default();

        // Unreachable hub (no probe) removes nothing.
        assert_eq!(
            check(&items, HUB_A, None, None, &empty_pages, &no_local),
            Vec::<String>::new()
        );

        // Unknown display state removes nothing.
        let unknown = probe(HUB_A, vec![session("agent-1", Some("unknown"))]);
        assert_eq!(
            check(&items, HUB_A, Some(&unknown), None, &empty_pages, &no_local),
            Vec::<String>::new()
        );

        // Hub A working settles only Hub A's remote alert; Hub B and local failure notices stay.
        let working = probe(HUB_A, vec![session("agent-1", Some("working"))]);
        assert_eq!(
            check(&items, HUB_A, Some(&working), None, &empty_pages, &no_local),
            vec!["alert-a"]
        );
    }

    #[test]
    fn terminal_approval_judges_exact_epoch_and_attention_id() {
        let items = vec![delivered(
            "appr-1",
            json!({
                "dure": {
                    "hub": HUB_A, "session": "s-1", "kind": "approval",
                    "approval": { "attentionId": "att-1", "terminalEpoch": "epoch-1" }
                }
            }),
        )];
        let pages = HashMap::new();
        let local = LocalSettlement::default();

        // Still blocked on the same approval -> stays.
        let mut s = session("s-1", Some("blocked"));
        s.approval_attention_id = Some("att-1".into());
        assert!(check(
            &items,
            HUB_A,
            Some(&probe(HUB_A, vec![s.clone()])),
            None,
            &pages,
            &local
        )
        .is_empty());

        // Older catalog omits `approval_attention_id` while still blocked -> stays.
        let older = session("s-1", Some("blocked"));
        assert!(check(
            &items,
            HUB_A,
            Some(&probe(HUB_A, vec![older])),
            None,
            &pages,
            &local
        )
        .is_empty());

        // Newer approval replaced att-1 while still blocked -> settles att-1.
        s.approval_attention_id = Some("att-2".into());
        assert_eq!(
            check(
                &items,
                HUB_A,
                Some(&probe(HUB_A, vec![s])),
                None,
                &pages,
                &local
            ),
            vec!["appr-1"]
        );

        // Epoch changed while still blocked -> settles old epoch's approval.
        let mut new_epoch = session("s-1", Some("blocked"));
        new_epoch.terminal_epoch = "epoch-2".into();
        assert_eq!(
            check(
                &items,
                HUB_A,
                Some(&probe(HUB_A, vec![new_epoch])),
                None,
                &pages,
                &local
            ),
            vec!["appr-1"]
        );

        // Local in-app approval answer settles immediately without probe.
        let answered = LocalSettlement {
            terminal_approval: Some(LocalTerminalRequest {
                session_id: "s-1".into(),
                terminal_epoch: "epoch-1".into(),
                attention_id: "att-1".into(),
            }),
            ..LocalSettlement::default()
        };
        assert_eq!(
            check(&items, HUB_A, None, None, &pages, &answered),
            vec!["appr-1"]
        );
    }

    #[test]
    fn chat_approval_checks_timeline_when_still_blocked() {
        let items = vec![delivered(
            "chat-appr-1",
            json!({
                "dure": {
                    "hub": HUB_A, "session": "agent-c", "kind": "approval",
                    "chatApproval": { "interactionSessionId": "c-chat", "requestId": "req-1" }
                }
            }),
        )];
        let mut row = session("agent-c", Some("blocked"));
        row.agent_chat = true;
        let blocked = probe(HUB_A, vec![row.clone()]);
        let empty = HashMap::new();
        let local = LocalSettlement::default();

        // Still blocked and no timeline fetched -> stays.
        assert!(check(&items, HUB_A, Some(&blocked), None, &empty, &local).is_empty());

        let page_with_permission = |request_id: &str| AgentChatTimeline {
            provider_id: "claude".into(),
            interaction_session_id: Some("c-chat".into()),
            context_usage: None,
            items: Vec::new(),
            older: None,
            history_complete: true,
            latest: 1,
            turn: None,
            latest_failure: None,
            live_text: None,
            pending: vec![AgentChatPending {
                request_id: request_id.into(),
                kind: AgentChatPendingKind::Permission {
                    tool_name: Some("Bash".into()),
                    display_name: None,
                    summary: Some("ls".into()),
                    whole: true,
                    allow_scope: None,
                    files: Vec::new(),
                    more_files: 0,
                    whole_with_files: false,
                },
            }],
            queued: Vec::new(),
        };

        // Timeline still holds req-1 -> stays.
        let mut pending_pages = HashMap::new();
        pending_pages.insert("agent-c".into(), page_with_permission("req-1"));
        assert!(check(&items, HUB_A, Some(&blocked), None, &pending_pages, &local).is_empty());

        // Timeline now holds req-2 instead of req-1 -> settles req-1.
        let mut replaced_pages = HashMap::new();
        replaced_pages.insert("agent-c".into(), page_with_permission("req-2"));
        assert_eq!(
            check(&items, HUB_A, Some(&blocked), None, &replaced_pages, &local),
            vec!["chat-appr-1"]
        );

        // Agent no longer blocked -> settles without needing a timeline page.
        row.display_state = Some("working".into());
        assert_eq!(
            check(
                &items,
                HUB_A,
                Some(&probe(HUB_A, vec![row])),
                None,
                &empty,
                &local
            ),
            vec!["chat-appr-1"]
        );
    }

    #[test]
    fn answer_alerts_judge_each_turn_by_epoch_and_read_through() {
        let items = vec![
            delivered(
                "ans-1",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": format!("t.{}", "a".repeat(32)) },
                    "alertMatter": { "kind": "answer", "terminalEpoch": "epoch-1", "turns": 1, "agentId": "agent-1" }
                }),
            ),
            delivered(
                "ans-2",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": format!("t.{}", "b".repeat(32)) },
                    "alertMatter": { "kind": "answer", "terminalEpoch": "epoch-1", "turns": 2, "agentId": "agent-1" }
                }),
            ),
            // Unrewritten answer alert has no alertMatter -> stays.
            delivered(
                "ans-unnoted",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": format!("t.{}", "c".repeat(32)) }
                }),
            ),
        ];
        let pages = HashMap::new();
        let no_local = LocalSettlement::default();

        // Different epoch never settles.
        let mut wrong_epoch = session("s-1", Some("waiting"));
        wrong_epoch.read = Some(SessionRead {
            terminal_epoch: "epoch-2".into(),
            turns: 5,
            read_through: Some(5),
        });
        assert!(check(
            &items,
            HUB_A,
            Some(&probe(HUB_A, vec![wrong_epoch])),
            None,
            &pages,
            &no_local
        )
        .is_empty());

        // Reading turn 1 settles ONLY ans-1, keeping newer unread ans-2 and ans-unnoted.
        let mut read_one = session("s-1", Some("waiting"));
        read_one.read = Some(SessionRead {
            terminal_epoch: "epoch-1".into(),
            turns: 2,
            read_through: Some(1),
        });
        assert_eq!(
            check(
                &items,
                HUB_A,
                Some(&probe(HUB_A, vec![read_one])),
                None,
                &pages,
                &no_local
            ),
            vec!["ans-1"]
        );

        // Local MarkAgentReadV1 with agent_id settles ans-1 & ans-2 immediately.
        let local_read = LocalSettlement {
            read_mark: Some(LocalReadMark {
                agent_id: "agent-1".into(),
                terminal_epoch: "epoch-1".into(),
                read_through: 2,
            }),
            ..LocalSettlement::default()
        };
        assert_eq!(
            check(&items, HUB_A, None, None, &pages, &local_read),
            vec!["ans-1", "ans-2"]
        );
    }

    #[test]
    fn kept_summary_and_unrewritten_messages_follow_read_and_asking_rules() {
        let items = vec![
            delivered(
                "kept-1",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:1" },
                    "alertMatter": { "kind": "kept", "conversation": "cnv-1", "seq": 1 }
                }),
            ),
            delivered(
                "kept-2",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:2" },
                    "alertMatter": { "kind": "kept", "conversation": "cnv-1", "seq": 2 }
                }),
            ),
            delivered(
                "summary-1",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:1" },
                    "alertMatter": { "kind": "summary", "conversation": "cnv-1", "seq": 1 }
                }),
            ),
            // Unrewritten `<conv>:<seq>` uses summary-level certainty.
            delivered(
                "unrewritten-msg",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:1" }
                }),
            ),
        ];
        let pages = HashMap::new();
        let local = LocalSettlement::default();

        // Read seq 1 while seq 2 unread -> settles ONLY kept-1.
        let partial = PersonalSnapshot {
            rows: vec![PersonalRow {
                conversation: "cnv-1".into(),
                newest_seq: Some(2),
                last_read_seq: 1,
                unread: 1,
                asking: 0,
            }],
            complete: true,
        };
        assert_eq!(
            check(&items, HUB_A, None, Some(&partial), &pages, &local),
            vec!["kept-1"]
        );

        // Open question keeps all alerts even when last_read_seq >= newest_seq.
        let asking = PersonalSnapshot {
            rows: vec![PersonalRow {
                conversation: "cnv-1".into(),
                newest_seq: Some(2),
                last_read_seq: 2,
                unread: 0,
                asking: 1,
            }],
            complete: true,
        };
        assert!(check(&items, HUB_A, None, Some(&asking), &pages, &local).is_empty());

        // Paginated (complete: false) settles kept alerts, keeps summary & unrewritten.
        let paginated = PersonalSnapshot {
            rows: vec![PersonalRow {
                conversation: "cnv-1".into(),
                newest_seq: Some(2),
                last_read_seq: 2,
                unread: 0,
                asking: 0,
            }],
            complete: false,
        };
        assert_eq!(
            check(&items, HUB_A, None, Some(&paginated), &pages, &local),
            vec!["kept-1", "kept-2"]
        );

        // Complete + all read & answered -> settles all four.
        let complete = PersonalSnapshot {
            complete: true,
            ..paginated
        };
        assert_eq!(
            check(&items, HUB_A, None, Some(&complete), &pages, &local),
            vec!["kept-1", "kept-2", "summary-1", "unrewritten-msg"]
        );
    }

    #[test]
    fn failure_and_limit_alerts_survive_resting_exit_and_terminal_dialog_input() {
        let items = vec![
            delivered(
                "fail-1",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "failure" },
                    "alertMatter": { "kind": "wait", "wait": "failure", "terminalEpoch": "epoch-1" }
                }),
            ),
            delivered(
                "lim-manual",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "n.1" },
                    "alertMatter": { "kind": "limit", "waiting": false }
                }),
            ),
            delivered(
                "lim-auto",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "n.2" },
                    "alertMatter": { "kind": "limit", "waiting": true }
                }),
            ),
        ];
        let pages = HashMap::new();
        let local = LocalSettlement::default();

        // Resting "exited" keeps failure & limit alerts.
        let exited = probe(HUB_A, vec![session("s-1", Some("exited"))]);
        assert!(check(&items, HUB_A, Some(&exited), None, &pages, &local).is_empty());

        // Claude terminal_dialog "input" keeps limit alerts, settles failure alert.
        let dialog = probe(HUB_A, vec![session("s-1", Some("input"))]);
        assert_eq!(
            check(&items, HUB_A, Some(&dialog), None, &pages, &local),
            vec!["fail-1"]
        );

        // Waiting settles failure & manual limit, keeps auto-waiting limit.
        let waiting = probe(HUB_A, vec![session("s-1", Some("waiting"))]);
        assert_eq!(
            check(&items, HUB_A, Some(&waiting), None, &pages, &local),
            vec!["fail-1", "lim-manual"]
        );

        // Working settles all three.
        let working = probe(HUB_A, vec![session("s-1", Some("working"))]);
        assert_eq!(
            check(&items, HUB_A, Some(&working), None, &pages, &local),
            vec!["fail-1", "lim-manual", "lim-auto"]
        );
    }

    #[test]
    fn parse_personal_recent_reads_items_and_pagination_flag() {
        let complete_doc = json!({
            "answer": {
                "answer": "recent",
                "with": {
                    "items": [
                        {
                            "conversation": "cnv-1",
                            "kind": "dm",
                            "newest": { "seq": 4, "atMs": 1000, "author": "a" },
                            "unread": 0,
                            "lastReadSeq": 4,
                            "asking": 0
                        },
                        {
                            "conversation": "ch-1",
                            "kind": "channel",
                            "newest": { "seq": 9, "atMs": 1000, "author": "a" },
                            "unread": 5,
                            "lastReadSeq": 4
                        }
                    ]
                }
            }
        });
        let snap = parse_personal_recent(&complete_doc, true).unwrap();
        assert!(snap.complete);
        assert!(
            !parse_personal_recent(&complete_doc, false)
                .unwrap()
                .complete
        );
        assert_eq!(
            snap.rows,
            vec![PersonalRow {
                conversation: "cnv-1".into(),
                newest_seq: Some(4),
                last_read_seq: 4,
                unread: 0,
                asking: 0,
            }]
        );

        // A DM row without `newest` does not abort the snapshot for other DMs.
        let mixed_doc = json!({
            "answer": {
                "answer": "recent",
                "with": {
                    "items": [
                        { "conversation": "cnv-empty", "kind": "dm", "unread": 0 },
                        {
                            "conversation": "cnv-live",
                            "kind": "dm",
                            "newest": { "seq": 3 },
                            "unread": 0,
                            "lastReadSeq": 3,
                            "asking": 0
                        }
                    ]
                }
            }
        });
        let mixed = parse_personal_recent(&mixed_doc, true).unwrap();
        assert_eq!(mixed.rows.len(), 2);
        assert_eq!(mixed.rows[0].newest_seq, None);
        assert_eq!(mixed.rows[1].newest_seq, Some(3));

        // Missing `unread` or malformed `asking` fails closed (returns None).
        let missing_unread = json!({
            "answer": {
                "answer": "recent",
                "with": {
                    "items": [{ "conversation": "cnv-1", "kind": "dm", "newest": { "seq": 1 } }]
                }
            }
        });
        assert!(parse_personal_recent(&missing_unread, true).is_none());
        let bad_asking = json!({
            "answer": {
                "answer": "recent",
                "with": {
                    "items": [{ "conversation": "cnv-1", "kind": "dm", "unread": 0, "asking": "yes" }]
                }
            }
        });
        assert!(parse_personal_recent(&bad_asking, true).is_none());

        let paged_doc = json!({
            "answer": {
                "answer": "recent",
                "with": {
                    "items": [],
                    "next": { "atMs": 500, "conversation": "cnv-old" }
                }
            }
        });
        assert!(!parse_personal_recent(&paged_doc, true).unwrap().complete);
        assert!(parse_personal_recent(
            &json!({ "answer": { "answer": "messages", "with": {} } }),
            true
        )
        .is_none());
    }

    #[test]
    fn local_chat_permission_never_withdraws_an_unanswered_input_wait() {
        let items = vec![
            delivered(
                "chat-input-unid",
                json!({
                    "dure": { "hub": HUB_A, "session": "agent-c", "kind": "input" },
                    "alertMatter": { "kind": "wait", "wait": "input" }
                }),
            ),
            delivered(
                "chat-input-id",
                json!({
                    "dure": { "hub": HUB_A, "session": "agent-c", "kind": "input" },
                    "alertMatter": { "kind": "wait", "wait": "input", "attentionId": "q-1" }
                }),
            ),
            delivered(
                "chat-appr-1",
                json!({
                    "dure": {
                        "hub": HUB_A, "session": "agent-c", "kind": "approval",
                        "chatApproval": { "interactionSessionId": "c-chat", "requestId": "perm-1" }
                    }
                }),
            ),
        ];
        let pages = HashMap::new();

        // Answering a Chat permission settles only chat-appr-1, never either Wait::Input.
        let perm_done = LocalSettlement {
            chat_approval: Some(LocalChatAnswer {
                agent_id: "agent-c".into(),
                interaction_session_id: Some("c-chat".into()),
                request_id: "perm-1".into(),
            }),
            ..LocalSettlement::default()
        };
        assert_eq!(
            check(&items, HUB_A, None, None, &pages, &perm_done),
            vec!["chat-appr-1"]
        );

        // Answering question q-1 settles only chat-input-id (exact ID), keeping un-ID'd wait.
        let q_done = LocalSettlement {
            chat_question: Some(LocalChatAnswer {
                agent_id: "agent-c".into(),
                interaction_session_id: Some("c-chat".into()),
                request_id: "q-1".into(),
            }),
            ..LocalSettlement::default()
        };
        assert_eq!(
            check(&items, HUB_A, None, None, &pages, &q_done),
            vec!["chat-input-id"]
        );

        // Empty terminal_epoch on a non-chat row fails closed on terminal approval.
        let term_items = vec![delivered(
            "term-appr",
            json!({
                "dure": {
                    "hub": HUB_A, "session": "s-1", "kind": "approval",
                    "approval": { "attentionId": "att-1", "terminalEpoch": "epoch-1" }
                }
            }),
        )];
        let mut empty_epoch = session("s-1", Some("blocked"));
        empty_epoch.terminal_epoch = String::new();
        assert!(check(
            &term_items,
            HUB_A,
            Some(&probe(HUB_A, vec![empty_epoch])),
            None,
            &pages,
            &LocalSettlement::default()
        )
        .is_empty());
    }

    #[test]
    fn alert_newer_than_probe_question_stays_while_numbered_turns_and_messages_still_settle() {
        let items = vec![
            // Older approval (delivered before question) -> settles when state is "working".
            delivered_at(
                "older-appr",
                900,
                json!({
                    "dure": {
                        "hub": HUB_A, "session": "s-1", "kind": "approval",
                        "approval": { "attentionId": "att-1", "terminalEpoch": "epoch-1" }
                    }
                }),
            ),
            // Newer approval (delivered after question while app was suspended) -> must stay.
            delivered_at(
                "newer-appr",
                1_500,
                json!({
                    "dure": {
                        "hub": HUB_A, "session": "s-1", "kind": "approval",
                        "approval": { "attentionId": "att-2", "terminalEpoch": "epoch-1" }
                    }
                }),
            ),
            // Newer wait & limit alerts -> must stay against older "working" probe.
            delivered_at(
                "newer-input",
                1_500,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "input" },
                    "alertMatter": { "kind": "wait", "wait": "input", "terminalEpoch": "epoch-1" }
                }),
            ),
            delivered_at(
                "newer-limit",
                1_500,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "n.1" },
                    "alertMatter": { "kind": "limit", "waiting": true }
                }),
            ),
            // Missing delivery date on state-based alert -> fails closed.
            delivered(
                "undated-appr",
                json!({
                    "dure": {
                        "hub": HUB_A, "session": "s-1", "kind": "approval",
                        "approval": { "attentionId": "att-3", "terminalEpoch": "epoch-1" }
                    }
                }),
            ),
            // Numbered turn & kept message delivered after question -> safe because they compare numbers.
            delivered_at(
                "newer-turn-already-read",
                1_500,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": format!("t.{}", "a".repeat(32)) },
                    "alertMatter": { "kind": "answer", "terminalEpoch": "epoch-1", "turns": 1 }
                }),
            ),
            delivered_at(
                "newer-kept-already-read",
                1_500,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:2" },
                    "alertMatter": { "kind": "kept", "conversation": "cnv-1", "seq": 2 }
                }),
            ),
        ];

        let mut working = session("s-1", Some("working"));
        working.read = Some(SessionRead {
            terminal_epoch: "epoch-1".into(),
            turns: 1,
            read_through: Some(1),
        });
        let p = probe(HUB_A, vec![working]);
        let personal = PersonalSnapshot {
            rows: vec![PersonalRow {
                conversation: "cnv-1".into(),
                newest_seq: Some(2),
                last_read_seq: 2,
                unread: 0,
                asking: 0,
            }],
            complete: true,
        };
        let pages = HashMap::new();
        let local = LocalSettlement::default();
        let settled = settled_identifiers(
            &items,
            &HubSettlementFacts {
                hub_id: HUB_A,
                probe: Some(&p),
                personal: Some(&personal),
                chat_pages: &pages,
                local: &local,
                state_asked_at_ms: Some(1_000),
            },
        );
        assert_eq!(
            settled,
            vec![
                "older-appr",
                "newer-turn-already-read",
                "newer-kept-already-read"
            ]
        );
    }

    #[test]
    fn newer_summary_alert_stays_when_inbox_answer_predates_delivery() {
        let items = vec![
            delivered_at(
                "older-summary",
                900,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:5" },
                    "alertMatter": { "kind": "summary", "conversation": "cnv-1", "seq": 5 }
                }),
            ),
            delivered_at(
                "newer-summary",
                1_500,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:5" },
                    "alertMatter": { "kind": "summary", "conversation": "cnv-1", "seq": 5 }
                }),
            ),
            delivered(
                "undated-summary",
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:5" },
                    "alertMatter": { "kind": "summary", "conversation": "cnv-1", "seq": 5 }
                }),
            ),
            delivered_at(
                "older-unannotated-msg",
                900,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:5" }
                }),
            ),
            delivered_at(
                "newer-unannotated-msg",
                1_500,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:5" }
                }),
            ),
            // Single kept message delivered after the query still settles by sequence number.
            delivered_at(
                "newer-kept",
                1_500,
                json!({
                    "dure": { "hub": HUB_A, "session": "s-1", "kind": "message", "notice": "cnv-1:5" },
                    "alertMatter": { "kind": "kept", "conversation": "cnv-1", "seq": 5 }
                }),
            ),
        ];

        let personal = PersonalSnapshot {
            rows: vec![PersonalRow {
                conversation: "cnv-1".into(),
                newest_seq: Some(5),
                last_read_seq: 5,
                unread: 0,
                asking: 0,
            }],
            complete: true,
        };
        let pages = HashMap::new();
        let local = LocalSettlement::default();
        let settled = settled_identifiers(
            &items,
            &HubSettlementFacts {
                hub_id: HUB_A,
                probe: None,
                personal: Some(&personal),
                chat_pages: &pages,
                local: &local,
                state_asked_at_ms: Some(1_000),
            },
        );
        assert_eq!(
            settled,
            vec!["older-summary", "older-unannotated-msg", "newer-kept"]
        );
    }

    #[test]
    fn reconcile_hub_from_payload_accepts_only_valid_reconcile_wakes() {
        let valid = serde_json::to_vec(&json!({
            "aps": { "content-available": 1 },
            "dure": { "hub": HUB_A, "kind": "reconcile" }
        }))
        .unwrap();
        assert_eq!(reconcile_hub_from_payload(&valid).as_deref(), Some(HUB_A));

        for invalid in [
            json!({ "aps": { "alert": "hi" }, "dure": { "hub": HUB_A, "kind": "approval" } }),
            json!({ "aps": { "content-available": 1 }, "dure": { "hub": "not-a-fp", "kind": "reconcile" } }),
            json!({ "aps": { "content-available": 1 }, "dure": { "kind": "reconcile" } }),
            json!({ "aps": { "content-available": 1 } }),
        ] {
            let bytes = serde_json::to_vec(&invalid).unwrap();
            assert_eq!(reconcile_hub_from_payload(&bytes), None, "{invalid}");
        }
        assert_eq!(reconcile_hub_from_payload(b"not json"), None);
    }

    #[test]
    fn has_delivered_for_hub_ignores_other_hubs_and_local_notices() {
        let items = vec![
            delivered(
                "dure.notice.1",
                json!({ "dure": { "hub": HUB_A, "kind": "message" } }),
            ),
            delivered(
                "alert-b",
                json!({ "dure": { "hub": HUB_B, "kind": "approval" } }),
            ),
        ];
        assert!(!has_delivered_for_hub(&items, HUB_A));
        assert!(has_delivered_for_hub(&items, HUB_B));
    }

    #[test]
    fn background_wake_skips_network_when_no_alerts_stand_for_hub() {
        let budget = std::time::Duration::from_secs(5);
        let items = vec![
            delivered(
                "dure.notice.1",
                json!({ "dure": { "hub": HUB_A, "kind": "message" } }),
            ),
            delivered(
                "alert-b",
                json!({ "dure": { "hub": HUB_B, "kind": "approval" } }),
            ),
        ];
        let outcome = tauri::async_runtime::block_on(reconcile_background_wake_with(
            HUB_A,
            budget,
            budget,
            move || std::future::ready(items),
            |_| -> std::future::Ready<WakeTarget<()>> {
                panic!("must not read hub store when no alerts stand")
            },
            |_, _, _| async { panic!("must not dial computer when no alerts stand") },
            |_| async { panic!("must not remove anything when no alerts stand") },
        ));
        assert_eq!(outcome, BackgroundWakeOutcome::NoData);
    }

    #[test]
    fn background_wake_maps_unpaired_unreachable_settled_unsettled_and_incomplete_outcomes() {
        let budget = std::time::Duration::from_secs(5);
        let alert_a = || {
            vec![delivered(
                "alert-a",
                json!({ "dure": { "hub": HUB_A, "session": "s-1", "kind": "approval" } }),
            )]
        };

        // Unpaired hub -> NoData with zero dial.
        assert_eq!(
            tauri::async_runtime::block_on(reconcile_background_wake_with(
                HUB_A,
                budget,
                budget,
                || std::future::ready(alert_a()),
                |_| std::future::ready(WakeTarget::<()>::Unknown),
                |_, _, _| async { panic!("unpaired hub must not dial") },
                |_| async { panic!("nothing to remove") },
            )),
            BackgroundWakeOutcome::NoData
        );

        // Hub store error -> Failed with zero dial.
        assert_eq!(
            tauri::async_runtime::block_on(reconcile_background_wake_with(
                HUB_A,
                budget,
                budget,
                || std::future::ready(alert_a()),
                |_| std::future::ready(WakeTarget::<()>::StoreFailed),
                |_, _, _| async { panic!("store error must not dial") },
                |_| async { panic!("nothing to remove") },
            )),
            BackgroundWakeOutcome::Failed
        );

        // Computer unreachable / probe error -> Failed.
        assert_eq!(
            tauri::async_runtime::block_on(reconcile_background_wake_with(
                HUB_A,
                budget,
                budget,
                || std::future::ready(alert_a()),
                |_| std::future::ready(WakeTarget::Paired(())),
                |_, _, _| async { None },
                |_| async { panic!("nothing to remove") },
            )),
            BackgroundWakeOutcome::Failed
        );

        // Computer reached, all standing alerts still open -> NoData.
        assert_eq!(
            tauri::async_runtime::block_on(reconcile_background_wake_with(
                HUB_A,
                budget,
                budget,
                || std::future::ready(alert_a()),
                |_| std::future::ready(WakeTarget::Paired(())),
                |_, _, _| async {
                    Some(ReconcileOutcome {
                        settled: Vec::new(),
                        incomplete: false,
                    })
                },
                |_| async { panic!("nothing to remove") },
            )),
            BackgroundWakeOutcome::NoData
        );

        // Follow-up read failed and nothing settled -> Failed.
        assert_eq!(
            tauri::async_runtime::block_on(reconcile_background_wake_with(
                HUB_A,
                budget,
                budget,
                || std::future::ready(alert_a()),
                |_| std::future::ready(WakeTarget::Paired(())),
                |_, _, _| async {
                    Some(ReconcileOutcome {
                        settled: Vec::new(),
                        incomplete: true,
                    })
                },
                |_| async { panic!("nothing to remove") },
            )),
            BackgroundWakeOutcome::Failed
        );

        // Settled alert -> awaited removal barrier + NewData (even if another follow-up failed).
        let removed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let removed_ref = std::sync::Arc::clone(&removed);
        assert_eq!(
            tauri::async_runtime::block_on(reconcile_background_wake_with(
                HUB_A,
                budget,
                budget,
                || std::future::ready(alert_a()),
                |_| std::future::ready(WakeTarget::Paired(())),
                |_, _, _| async {
                    Some(ReconcileOutcome {
                        settled: vec!["alert-a".into()],
                        incomplete: true,
                    })
                },
                move |ids| {
                    let removed_ref = std::sync::Arc::clone(&removed_ref);
                    async move {
                        *removed_ref.lock().unwrap() = ids;
                    }
                },
            )),
            BackgroundWakeOutcome::NewData
        );
        assert_eq!(*removed.lock().unwrap(), vec!["alert-a".to_string()]);

        // Overall budget timeout -> Failed.
        assert_eq!(
            tauri::async_runtime::block_on(reconcile_background_wake_with(
                HUB_A,
                std::time::Duration::from_millis(20),
                std::time::Duration::from_millis(10),
                || std::future::ready(alert_a()),
                |_| std::future::ready(WakeTarget::Paired(())),
                |_, _, _| async {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    Some(ReconcileOutcome {
                        settled: vec!["alert-a".into()],
                        incomplete: false,
                    })
                },
                |_| async { panic!("timed out before removal") },
            )),
            BackgroundWakeOutcome::Failed
        );
    }

    #[test]
    fn reconcile_hub_with_probe_outcome_marks_incomplete_when_followup_budget_expires() {
        let entry = crate::hub_store::HubEntry {
            id: HUB_A.into(),
            box_label: "Laptop".into(),
            endpoint: "127.0.0.1:0".into(),
            fingerprint: HUB_A.into(),
            token: "tok".into(),
            relay_endpoint: None,
            server_id: None,
            push_registration: None,
            account: None,
            device_id: None,
            boxes: Vec::new(),
            held_hosts: false,
            told_hosts: Vec::new(),
            direct_hosts: None,
            offline_since_unix_ms: None,
        };
        let past = std::time::Instant::now() - std::time::Duration::from_secs(1);

        // No follow-up needed: unsettled approval stays NoData (`incomplete == false`).
        let mut blocked = session("agent-1", Some("blocked"));
        blocked.approval_attention_id = Some("att-1".into());
        let p = probe(HUB_A, vec![blocked]);
        let open_approval = vec![delivered(
            "appr-1",
            json!({
                "dure": {
                    "hub": HUB_A, "session": "agent-1", "kind": "approval",
                    "approval": { "attentionId": "att-1", "terminalEpoch": "epoch-1" }
                }
            }),
        )];
        let complete =
            reconcile_hub_with_probe_outcome(&entry, &p, &open_approval, HashMap::new(), past);
        assert!(complete.settled.is_empty());
        assert!(!complete.incomplete);
        assert_eq!(complete.wake_outcome(), BackgroundWakeOutcome::NoData);

        // Kept message requires personal workspace follow-up; expired deadline marks incomplete.
        let kept_msg = vec![delivered(
            "msg-1",
            json!({
                "dure": { "hub": HUB_A, "session": "agent-1", "kind": "message", "notice": "cnv-1:4" },
                "alertMatter": { "kind": "kept", "conversation": "cnv-1", "seq": 4 }
            }),
        )];
        let failed_personal =
            reconcile_hub_with_probe_outcome(&entry, &p, &kept_msg, HashMap::new(), past);
        assert!(failed_personal.settled.is_empty());
        assert!(failed_personal.incomplete);
        assert_eq!(
            failed_personal.wake_outcome(),
            BackgroundWakeOutcome::Failed
        );

        // Still-blocked chatApproval requires Chat timeline page; expired deadline marks incomplete.
        let mut chat = session("chat-1", Some("blocked"));
        chat.agent_chat = true;
        let p_chat = probe(HUB_A, vec![chat]);
        let chat_appr = vec![delivered(
            "chat-appr-1",
            json!({
                "dure": {
                    "hub": HUB_A, "session": "chat-1", "kind": "approval",
                    "chatApproval": {
                        "interactionSessionId": "is-1",
                        "requestId": "req-1",
                        "providerId": "claude"
                    }
                }
            }),
        )];
        let failed_chat =
            reconcile_hub_with_probe_outcome(&entry, &p_chat, &chat_appr, HashMap::new(), past);
        assert!(failed_chat.settled.is_empty());
        assert!(failed_chat.incomplete);
        assert_eq!(failed_chat.wake_outcome(), BackgroundWakeOutcome::Failed);
    }
}
