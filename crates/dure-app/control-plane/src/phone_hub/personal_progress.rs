//! Quiet interim progress for long-running Work direct conversations (#3568).
//!
//! Combines two strictly person-facing sources without waking any model on a
//! timer, without creating unread DM messages, and without suppressing the
//! automatic final reply when the turn completes:
//!
//! 1. Explicit quiet updates sent via `dure notify --progress -- "<finding>"`
//!    (`PersonalProgressStore`), persisted in a bounded private JSON record so
//!    they survive reconnects and backend restarts and update in place.
//! 2. Activity times from the exact Chat inputs matched by personal_receipts.
//!    A turn can serve several conversations. Only explicit updates supply text.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dure_app::AgentIdV1;
use dure_hub_protocol::notice::check_kept_notice_text;
use dure_team::conversation::{MAX_BODY_BYTES, beginning};
use dure_team::host::{ConversationProgress, MessagePage};
use dure_team::id::{AgentRef, OrgId, ResourceId};
use dure_team::redact::redact;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::team::Opened;
use crate::{BackendDispatchError, ServiceState, now_ms, private_record};

use super::notices::Sender;
use super::personal_ops::opened as opened_personal;

const FILE: &str = "personal-progress.json";
const VERSION: u16 = 1;
const MAX_FILE_BYTES: u64 = 128 * 1024;
const MAX_CONVERSATIONS: usize = 256;
/// Maximum Unicode characters for a single quiet progress line.
const MAX_SUMMARY_CHARS: usize = 200;
/// Wait for personal workspace hosting when recording explicit progress.
const HOSTING_WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredProgress {
    pub(crate) agent_id: String,
    pub(crate) through_seq: u64,
    pub(crate) summary: String,
    pub(crate) updated_at_ms: i64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProgressRecord {
    version: u16,
    #[serde(default)]
    entries: BTreeMap<String, StoredProgress>,
}

/// Durable, bounded in-place store for explicit quiet interim progress updates.
pub(crate) struct PersonalProgressStore {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, StoredProgress>>,
    wake: Arc<watch::Sender<i64>>,
    cutoff: Mutex<Option<(i64, tokio::task::JoinHandle<()>)>>,
}

impl PersonalProgressStore {
    pub(crate) fn new(dure_home: &Path) -> Self {
        let path = dure_home.join(FILE);
        let entries = load_entries(&path);
        Self {
            path,
            entries: Mutex::new(entries),
            wake: Arc::new(watch::Sender::new(0)),
            cutoff: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, StoredProgress>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn record(
        &self,
        organization: &OrgId,
        conversation: &ResourceId,
        agent_id: &AgentIdV1,
        through_seq: u64,
        summary: String,
        updated_at_ms: i64,
    ) -> StoredProgress {
        let entry = StoredProgress {
            agent_id: agent_id.as_str().to_owned(),
            through_seq,
            summary,
            updated_at_ms,
        };
        let key = entry_key(organization, conversation);
        {
            let mut entries = self.lock();
            entries.insert(key, entry.clone());
            trim_entries(&mut entries);
            save_entries(&self.path, &entries);
        }
        self.invalidate();
        entry
    }

    pub(crate) fn get_unanswered(
        &self,
        organization: &OrgId,
        conversation: &ResourceId,
        agent_id: &str,
        answered_seq: u64,
    ) -> Option<StoredProgress> {
        let key = entry_key(organization, conversation);
        let entries = self.lock();
        entries
            .get(&key)
            .filter(|entry| entry.agent_id == agent_id && entry.through_seq > answered_seq)
            .cloned()
    }

    pub(crate) fn clear_through(
        &self,
        organization: &OrgId,
        conversation: &ResourceId,
        answered_seq: u64,
    ) {
        let key = entry_key(organization, conversation);
        let removed = {
            let mut entries = self.lock();
            let should_remove = entries
                .get(&key)
                .is_some_and(|entry| entry.through_seq <= answered_seq);
            if should_remove {
                entries.remove(&key);
                save_entries(&self.path, &entries);
                true
            } else {
                false
            }
        };
        if removed {
            self.invalidate();
        }
    }

    /// A Work annotation changed without a new workspace event.
    pub(crate) fn invalidate(&self) {
        if let Some((_, timer)) = self
            .cutoff
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            timer.abort();
        }
        self.wake.send_replace(now_ms().unwrap_or_default());
    }

    /// One deadline across all phones. An earlier change already asks readers
    /// to check again, and the next page sets the next deadline if needed.
    pub(super) fn invalidate_at(&self, at: i64) {
        let mut cutoff = self.cutoff.lock().unwrap_or_else(PoisonError::into_inner);
        if cutoff
            .as_ref()
            .is_some_and(|(due, timer)| *due <= at && !timer.is_finished())
        {
            return;
        }
        if let Some((_, timer)) = cutoff.take() {
            timer.abort();
        }
        let wake = Arc::downgrade(&self.wake);
        let wait = at.saturating_sub(now_ms().unwrap_or(at)).max(0) as u64;
        *cutoff = Some((
            at,
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                if let Some(wake) = wake.upgrade() {
                    wake.send_replace(now_ms().unwrap_or(at));
                }
            }),
        ));
    }

    pub(crate) fn changes(&self) -> watch::Receiver<i64> {
        self.wake.subscribe()
    }
}

fn entry_key(organization: &OrgId, conversation: &ResourceId) -> String {
    format!("{organization}/{conversation}")
}

fn trim_entries(entries: &mut BTreeMap<String, StoredProgress>) {
    while entries.len() > MAX_CONVERSATIONS {
        let Some(oldest) = entries
            .iter()
            .min_by_key(|(_, entry)| entry.updated_at_ms)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        entries.remove(&oldest);
    }
}

fn load_entries(path: &Path) -> BTreeMap<String, StoredProgress> {
    let Ok(Some(bytes)) = private_record::read_bounded(path, MAX_FILE_BYTES) else {
        return BTreeMap::new();
    };
    match serde_json::from_slice::<ProgressRecord>(&bytes) {
        Ok(record) if record.version == VERSION => record.entries,
        _ => BTreeMap::new(),
    }
}

fn save_entries(path: &Path, entries: &BTreeMap<String, StoredProgress>) {
    let record = ProgressRecord {
        version: VERSION,
        entries: entries.clone(),
    };
    let _ = private_record::write(path, &record);
}

/// Records an explicit quiet interim progress update from `dure notify --progress`.
///
/// Never posts a DM message (so `unread` and automatic final-reply suppression
/// are untouched) and never alerts desktop or phone.
pub(crate) async fn from_agent_progress(
    state: &ServiceState,
    sender: &Sender,
    text: &str,
) -> Result<Value, BackendDispatchError> {
    check_kept_notice_text(text, MAX_BODY_BYTES).map_err(|_| {
        BackendDispatchError::terminal("phone_hub_notice_invalid")
            .with_details(json!({ "reason": "invalid" }))
    })?;
    let Some(summary) = summarize_finding(text) else {
        return Err(BackendDispatchError::terminal("phone_hub_notice_invalid")
            .with_details(json!({ "reason": "empty" })));
    };
    let notices = &state.phone_hub.notices;
    let key = sender.agent_id.as_str().to_owned();
    let now = Instant::now();
    let wait = notices.sender_wait(&key, now);
    if !wait.is_zero() {
        let retry_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX).max(1);
        return Ok(json!({
            "schemaVersion": 1,
            "status": "rate_limited",
            "alerted": false,
            "progress": true,
            "retryAfterMs": retry_ms,
            "agent": sender_json(sender),
            "kept": Value::Null,
            "notKept": "rate_limited",
            "desktop": { "status": "not_sent", "reason": "rate_limited" },
            "phone": { "status": "not_sent", "reason": "rate_limited" },
        }));
    }
    let Ok(agent_ref) = AgentRef::new(sender.agent_id.as_str()) else {
        return Ok(quiet_not_kept(sender, "not_an_agent"));
    };
    let deadline = tokio::time::Instant::now() + HOSTING_WAIT;
    let (opened, home) = loop {
        match opened_personal(state, None).await {
            Ok(opened) => break opened,
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(_) => return Ok(quiet_not_kept(sender, "store_unavailable")),
        }
    };
    let Ok(candidates) = opened.reply_candidates(home, agent_ref).await else {
        return Ok(quiet_not_kept(sender, "store_unavailable"));
    };
    let Some(first) = candidates.first() else {
        return Ok(quiet_not_kept(sender, "no_pending_request"));
    };
    let through_seq = candidates
        .iter()
        .map(|message| message.seq)
        .max()
        .unwrap_or(first.seq);
    let recorded_at_ms = now_ms().unwrap_or(0);
    let entry = state.phone_hub.personal_progress.record(
        &opened.organization,
        &first.conversation,
        &sender.agent_id,
        through_seq,
        summary,
        recorded_at_ms,
    );
    notices.spend_sender(&key, now);
    Ok(json!({
        "schemaVersion": 1,
        "status": "kept",
        "alerted": false,
        "progress": true,
        "agent": sender_json(sender),
        "shown": entry.summary,
        "kept": {
            "organizationId": opened.organization,
            "conversation": first.conversation,
            "throughSeq": entry.through_seq,
        },
        "desktop": { "status": "not_sent", "reason": "quiet_progress" },
        "phone": { "status": "not_sent", "reason": "quiet_progress" },
    }))
}

fn sender_json(sender: &Sender) -> Value {
    let mut agent = json!({ "id": sender.agent_id, "name": sender.name });
    if let Some(project) = &sender.project {
        agent["project"] = json!(project);
    }
    agent
}

fn quiet_not_kept(sender: &Sender, reason: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "status": "not_delivered",
        "alerted": false,
        "progress": true,
        "agent": sender_json(sender),
        "kept": Value::Null,
        "notKept": reason,
        "desktop": { "status": "not_sent", "reason": "quiet_progress" },
        "phone": { "status": "not_sent", "reason": "quiet_progress" },
    })
}

/// Annotates a personal direct-conversation message page with quiet interim
/// progress while at least one person message awaits an answer.
pub(super) fn annotate(
    state: &ServiceState,
    opened: &Opened,
    page: &mut MessagePage,
    agent: &AgentRef,
    answered: u64,
    activity_at_ms: Option<i64>,
) {
    let Some(first) = page.messages.first() else {
        return;
    };
    let conversation = first.conversation.clone();
    let unanswered: Vec<_> = page
        .messages
        .iter()
        .filter(|message| {
            message.author == opened.person
                && message.deleted_at_ms.is_none()
                && page
                    .receipts
                    .iter()
                    .find(|receipt| receipt.seq == message.seq)
                    .map_or(message.seq > answered, |receipt| {
                        receipt.status != dure_team::host::MessageStatus::Answered
                    })
        })
        .collect();
    if unanswered.is_empty() {
        state.phone_hub.personal_progress.clear_through(
            &opened.organization,
            &conversation,
            answered,
        );
        return;
    }

    let explicit = state
        .phone_hub
        .personal_progress
        .get_unanswered(
            &opened.organization,
            &conversation,
            agent.as_str(),
            unanswered[0].seq.saturating_sub(1),
        )
        .filter(|entry| {
            unanswered.iter().any(|message| {
                message.seq <= entry.through_seq
                    && message
                        .edited_at_ms
                        .is_none_or(|at| at <= entry.updated_at_ms)
            })
        });
    if let Some(stored) = explicit {
        page.progress = Some(ConversationProgress {
            explicit: true,
            summary: Some(stored.summary),
            updated_at_ms: Some(stored.updated_at_ms),
            activity_at_ms: Some(activity_at_ms.unwrap_or_default().max(stored.updated_at_ms)),
        });
    } else if activity_at_ms.is_some() {
        page.progress = Some(ConversationProgress {
            explicit: false,
            summary: None,
            updated_at_ms: None,
            activity_at_ms,
        });
    }
}

/// Turns a complete person-facing update into a single quiet line: redacts
/// secrets, strips fenced code blocks so raw commands or tool output never
/// leak, strips basic Markdown framing, and caps to [`MAX_SUMMARY_CHARS`].
pub(crate) fn summarize_finding(text: &str) -> Option<String> {
    let redacted = redact(text).text;
    let mut in_fence = false;
    let mut paragraph = Vec::new();
    for raw_line in redacted.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            if !paragraph.is_empty() {
                break;
            }
            continue;
        }
        if in_fence {
            continue;
        }
        if trimmed.is_empty() {
            if !paragraph.is_empty() {
                break;
            }
            continue;
        }
        if is_horizontal_rule(trimmed) {
            if !paragraph.is_empty() {
                break;
            }
            continue;
        }
        let cleaned = strip_markdown_line(trimmed);
        if !cleaned.is_empty() {
            paragraph.push(cleaned);
        }
    }
    let joined = paragraph
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if joined.is_empty() {
        return None;
    }
    Some(beginning(&joined, MAX_SUMMARY_CHARS))
}

fn is_horizontal_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|ch| !ch.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|ch| ch == '-')
            || compact.chars().all(|ch| ch == '*')
            || compact.chars().all(|ch| ch == '_'))
}

fn strip_markdown_line(line: &str) -> String {
    let mut s = line.trim();
    loop {
        if let Some(rest) = s.strip_prefix('#') {
            s = rest.trim_start_matches('#').trim_start();
        } else if let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
        } else if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = rest.trim_start();
        } else if let Some(rest) = strip_ordered_list_prefix(s) {
            s = rest;
        } else {
            break;
        }
    }
    s.replace("**", "").replace("__", "").replace('`', "")
}

fn strip_ordered_list_prefix(line: &str) -> Option<&str> {
    let digits = line
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let after = &line[digits..];
    after
        .strip_prefix(". ")
        .or_else(|| after.strip_prefix(") "))
        .map(str::trim_start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn summarize_finding_strips_code_fences_and_markdown_and_keeps_first_paragraph() {
        let input = "## Root cause\nFound **retry storm** in `worker.rs`.\n\n```bash\ncargo test --all\n```\nSecond paragraph.";
        assert_eq!(
            summarize_finding(input).as_deref(),
            Some("Root cause Found retry storm in worker.rs.")
        );
    }

    #[test]
    fn summarize_finding_returns_none_for_code_only_messages() {
        let input = "```sh\nls -la /tmp\n```";
        assert_eq!(summarize_finding(input), None);
    }

    #[test]
    fn store_updates_in_place_persists_across_reload_and_clears_when_answered() {
        let dir = TempDir::new().unwrap();
        let org = OrgId::new("org-1").unwrap();
        let conv = ResourceId::new("cnv-1").unwrap();
        let agent = AgentIdV1::new("agent-1").unwrap();

        let store = PersonalProgressStore::new(dir.path());
        store.record(&org, &conv, &agent, 10, "Checked logs.".into(), 1_000);
        store.record(
            &org,
            &conv,
            &agent,
            11,
            "Patching retry loop.".into(),
            2_000,
        );

        // Reload simulates reconnect / backend restart.
        let reloaded = PersonalProgressStore::new(dir.path());
        let found = reloaded
            .get_unanswered(&org, &conv, agent.as_str(), 9)
            .expect("progress survives restart while unanswered");
        assert_eq!(found.summary, "Patching retry loop.");
        assert_eq!(found.through_seq, 11);
        assert_eq!(found.updated_at_ms, 2_000);

        // Once answered through seq 11, progress is no longer surfaced and clears cleanly.
        assert_eq!(
            reloaded.get_unanswered(&org, &conv, agent.as_str(), 11),
            None
        );
        reloaded.clear_through(&org, &conv, 11);
        let after_clear = PersonalProgressStore::new(dir.path());
        assert_eq!(
            after_clear.get_unanswered(&org, &conv, agent.as_str(), 0),
            None
        );
    }
}
