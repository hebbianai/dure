//! The approvals this computer's terminal agents wait on, as the hub's own
//! watch last read them from their Hosts (#1246 S3 design 5.5).
//!
//! An alert raised while the app is closed offers Allow once and Deny, and
//! the phone shows what they answer from the catalog row's
//! `presentation.approval` (`mobile/src-tauri/src/alert_content.rs`). The
//! screen publishes that field while it is attached. Without a screen, the
//! catalog serves what the watch read here: only the request the last
//! reading of the agent's Host holds, under that reading's attention id. It
//! is held in memory alone, so neither the kept layout nor the alert record
//! ever holds it.

use crate::screen_link::hub::HubLink;
use dure_hub_protocol::catalog::{
    HubCatalogEntry, SessionApproval, SessionApprovalRequest, SessionPresentation,
};
use hmux_session_protocol::{AgentApprovalRequest, is_program_status_format_char};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How many agents' approvals are held, the newest read: as many agents as
/// the alert record keeps what the watch heard of.
const MAX_HELD: usize = 512;

/// One agent's approval as one reading of its Host showed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedApproval {
    /// The Host generation that was read, as its catalog row names it: an
    /// attention id holds only in its terminal epoch.
    pub workspace_id: String,
    pub terminal_epoch: String,
    pub approval: SessionApproval,
}

/// The approvals the watch read, by the agent's phone key: the Hmux session
/// its current binding names, which is its catalog row's `session_id` and the
/// key its alert names. The watch writes it and the catalog reads it
/// (`LocalSessions`).
pub struct WatchedApprovals {
    /// Whose own presentation stands while it is attached.
    screen: Arc<HubLink>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// Each approval, with when it was read.
    by_key: HashMap<String, (u64, WatchedApproval)>,
    reads: u64,
}

impl WatchedApprovals {
    /// Served while `screen` has no screen attached.
    #[must_use]
    pub fn new(screen: Arc<HubLink>) -> Self {
        Self {
            screen,
            held: Mutex::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A reading of the agent bound to `key` showed `approval`, or none that
    /// Allow once and Deny answer: it replaces what was held.
    pub fn read(&self, key: &str, approval: Option<WatchedApproval>) {
        let mut held = self.held();
        let Some(approval) = approval else {
            held.by_key.remove(key);
            return;
        };
        held.reads += 1;
        let read = held.reads;
        held.by_key.insert(key.to_owned(), (read, approval));
        if held.by_key.len() > MAX_HELD {
            let oldest = held
                .by_key
                .iter()
                .min_by_key(|(_, (read, _))| *read)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                held.by_key.remove(&oldest);
            }
        }
    }

    /// A complete pass listed only the agents bound to `keys`.
    pub fn keep_only(&self, keys: &BTreeSet<String>) {
        self.held().by_key.retain(|key, _| keys.contains(key));
    }

    /// The watch stopped.
    pub fn clear(&self) {
        self.held().by_key.clear();
    }

    /// While no screen is attached, gives each of this box's `rows` that has
    /// no approval of its own the one read of its session, when it was read
    /// in the row's Host generation.
    pub fn serve(&self, rows: &mut [HubCatalogEntry]) {
        if self.screen.attached() {
            return;
        }
        let held = self.held();
        for row in rows {
            let Some((_, watched)) = held.by_key.get(&row.session_id) else {
                continue;
            };
            if watched.workspace_id != row.workspace_id
                || watched.terminal_epoch != row.terminal_epoch
            {
                continue;
            }
            let presentation = row
                .presentation
                .get_or_insert_with(SessionPresentation::default);
            if presentation.approval.is_none() {
                presentation.approval = Some(watched.approval.clone());
            }
        }
    }
}

/// What the desktop publishes of the valid `request` the Host holds as
/// `attention_id` (`pendingApproval` in `src/lib/agents/approvalRequest.ts`):
/// the tool, the summary, the choices that can be given now and the dialog
/// they answer, without the characters that only format text (Unicode Cf), and
/// with no summary when none is left. It is the whole request when the Host
/// says so and there were none of those.
/// `AgentApprovalRequest::is_valid` holds the desktop's bounds.
#[must_use]
pub fn approval(attention_id: &str, request: &AgentApprovalRequest) -> SessionApproval {
    let shown = |text: &str| -> String {
        text.chars()
            .filter(|&character| !is_program_status_format_char(character))
            .collect()
    };
    let tool_name = shown(&request.tool_name);
    let summary = shown(&request.summary);
    let whole = request.whole && tool_name == request.tool_name && summary == request.summary;
    SessionApproval {
        attention_id: attention_id.to_owned(),
        request: SessionApprovalRequest {
            tool_name,
            summary: (!summary.is_empty()).then_some(summary),
            choices: request
                .offered_choices()
                .iter()
                .map(|choice| choice.as_str().to_owned())
                .collect(),
            whole,
            dialog_name: request.dialog_name.as_deref().map(shown),
        },
    }
}

#[cfg(test)]
#[path = "watched_approvals_tests.rs"]
mod tests;
