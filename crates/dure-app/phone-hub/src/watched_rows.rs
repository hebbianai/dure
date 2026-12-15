//! What this computer's terminal agents show, as the hub's own readers of
//! the Host pass last read them (#1246 S4, #1993).
//!
//! While no screen holds a row, the catalog serves from here the approval
//! the agent waits on, which Allow once and Deny on its alert answer (S3
//! design 5.5). In a build that lists `live_states.v1` it serves the row's
//! state and its last activity time too, by the same rule the desktop runs
//! (`row_state`). A row the attached screen's published layout seats is the
//! screen's, whole: nothing here is merged into it. Only a reading read in
//! the last two passes, of the Host generation the agent's binding names and
//! the row's census lists, is served; a state, only when the reading says it
//! is of that generation too. Without one the row has neither, and a silent
//! Host is never read as exited. It is held in memory alone, so neither the
//! kept layout nor the alert record ever holds it.
//!
//! Two readers write it: the alert watch, of every reading it is handed, and
//! the rows' own reader while it runs. A reading is the Host's, whoever read
//! it, so both write the same row, and the store lets go of what it holds
//! once neither writes it.

use crate::attention::Reading;
use crate::layout::{LayoutState, ScreenRows};
use crate::row_state;
use dure_hub_protocol::catalog::{
    HubCatalogEntry, SessionApproval, SessionApprovalRequest, SessionPresentation,
};
use dure_hub_protocol::push::PushId;
use hmux_session_protocol::{
    AgentApprovalRequest, AgentRuntimeAttention, AgentRuntimeLifecycle,
    is_program_status_format_char,
};
use serde::Deserialize as _;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How many agents' readings are held, the newest read: as many agents as
/// the hub's other records keep.
const MAX_HELD: usize = 512;

/// How long a reading is served: two passes of the Host pass, so one pass a
/// Host did not answer in costs its row nothing.
pub const FRESH_MS: u64 = 32_000;

/// The wall clock, in Unix milliseconds, as the catalog reads and serves by.
#[must_use]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// One agent's last reading.
#[derive(Clone, Debug)]
struct Row {
    /// The runtime workspace its Host is in, and the Host generation the
    /// pass read, as its catalog row names them: an attention id holds only
    /// in its terminal epoch.
    workspace_id: String,
    terminal_epoch: String,
    reading: Reading,
    /// The Host's revision of the reading, so an older one is never read
    /// over a newer one.
    revision: u64,
    read_at_ms: u64,
    /// When a turn started or ended between two of its readings, as the
    /// readers saw it. Never one the screen dated.
    activity_at_ms: Option<u64>,
    /// The request Allow once and Deny answer, as that reading holds it.
    approval: Option<SessionApproval>,
    /// The attached screen held the row at that reading.
    screen_held: bool,
    /// How many layouts a screen had published by that reading: if it moved
    /// by the next, a screen may have held the row in between.
    publishes: u64,
    /// The order it was read in, for which to let go first.
    order: u64,
}

/// One reading of an agent's Host, as the reader hands it over.
pub struct Read<'a> {
    /// The agent's phone key: the Hmux session its current binding names,
    /// which is its catalog row's `session_id`.
    pub key: &'a str,
    pub workspace_id: &'a str,
    /// The Host generation the pass read, as the agent's binding names it.
    pub terminal_epoch: &'a str,
    pub revision: u64,
    pub reading: Reading,
    /// The request it holds that Allow once and Deny answer ([`pending`],
    /// [`approval`]).
    pub approval: Option<SessionApproval>,
    pub now_ms: u64,
}

/// Who writes the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    /// The alert watch, of every reading it is handed.
    Alerts,
    /// The rows' own reader.
    Rows,
}

impl Writer {
    const fn bit(self) -> u8 {
        match self {
            Self::Alerts => 1,
            Self::Rows => 2,
        }
    }
}

/// The readings, by the agent's phone key. The pass's readers write it and
/// the catalog reads it (`LocalSessions`).
pub struct WatchedRows {
    /// Which rows the attached screen holds.
    layout: Arc<LayoutState>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    by_key: HashMap<String, Row>,
    reads: u64,
    /// The writers that write it now ([`Writer::bit`]).
    writers: u8,
    /// When a phone last asked for the catalog, in Unix milliseconds.
    asked_at_ms: Option<u64>,
}

impl WatchedRows {
    /// Served for the rows `layout`'s published screen does not hold.
    #[must_use]
    pub fn new(layout: Arc<LayoutState>) -> Self {
        Self {
            layout,
            held: Mutex::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A reading of one agent's Host. It dates the row when a turn started
    /// or ended since the reading before of the same Host generation, at
    /// this reading's time. It dates nothing on a first reading, a new
    /// generation, while the screen holds the row, or on the first reading
    /// after a screen may have held it, even between two readings: the
    /// screen dated that turn, and a later time would bring back a result the
    /// person dismissed.
    pub fn read(&self, read: Read<'_>) {
        let screen = self.layout.screen_hold(read.key);
        let screen_held = screen.holds;
        let mut held = self.held();
        held.reads += 1;
        let order = held.reads;
        let before = held.by_key.get(read.key).filter(|before| {
            before.workspace_id == read.workspace_id
                && before.terminal_epoch == read.terminal_epoch
                && before.reading.terminal_epoch == read.reading.terminal_epoch
        });
        if let Some(before) = before.filter(|before| read.revision <= before.revision) {
            // The same revision again is the same state, read again now; an
            // older one is not news.
            if read.revision == before.revision {
                let row = held.by_key.get_mut(read.key).expect("just read");
                row.read_at_ms = read.now_ms;
                row.approval = read.approval;
                row.screen_held = screen_held;
                row.publishes = screen.publishes;
                row.order = order;
                if screen_held {
                    row.activity_at_ms = None;
                }
            }
            return;
        }
        let activity_at_ms = match before {
            _ if screen_held => None,
            Some(before) if before.screen_held || before.publishes != screen.publishes => None,
            Some(before) if row_state::turn_moved(Some(&before.reading), &read.reading) => {
                Some(read.now_ms)
            }
            Some(before) => before.activity_at_ms,
            None => None,
        };
        held.by_key.insert(
            read.key.to_owned(),
            Row {
                workspace_id: read.workspace_id.to_owned(),
                terminal_epoch: read.terminal_epoch.to_owned(),
                reading: read.reading,
                revision: read.revision,
                read_at_ms: read.now_ms,
                activity_at_ms,
                approval: read.approval,
                screen_held,
                publishes: screen.publishes,
                order,
            },
        );
        if held.by_key.len() > MAX_HELD {
            let oldest = held
                .by_key
                .iter()
                .min_by_key(|(_, row)| row.order)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                held.by_key.remove(&oldest);
            }
        }
    }

    /// The Host of the agent bound to `key` answered with nothing this rule
    /// reads: what was held of it no longer stands.
    pub fn forget(&self, key: &str) {
        self.held().by_key.remove(key);
    }

    /// A complete pass listed only the agents bound to `keys`.
    pub fn keep_only(&self, keys: &BTreeSet<String>) {
        self.held().by_key.retain(|key, _| keys.contains(key));
    }

    /// `writer` writes the rows from now on.
    pub fn joins(&self, writer: Writer) {
        self.held().writers |= writer.bit();
    }

    /// `writer` stopped writing the rows. Once no writer is left, nothing is
    /// held: what was read before would only go stale. While another writes,
    /// its rows and their times stand.
    pub fn leaves(&self, writer: Writer) {
        let mut held = self.held();
        held.writers &= !writer.bit();
        if held.writers == 0 {
            held.by_key.clear();
        }
    }

    /// A phone asked for the catalog at `now_ms`.
    pub fn asked(&self, now_ms: u64) {
        self.held().asked_at_ms = Some(now_ms);
    }

    /// Whether a phone asked for the catalog in the `within_ms` before
    /// `now_ms`.
    #[must_use]
    pub fn asked_within(&self, within_ms: u64, now_ms: u64) -> bool {
        self.held()
            .asked_at_ms
            .is_some_and(|asked| now_ms.saturating_sub(asked) <= within_ms)
    }

    /// Gives each of this box's `rows` that `screen` does not hold what its
    /// Host showed, from a fresh reading of the row's own Host generation:
    /// the approval it waits on, and with `states` its state, the flags
    /// beside it and its last activity time, when the reading is of that
    /// generation by its own word too. Without them, a row whose reading
    /// holds no approval is left as it is. `screen` is read with the layout
    /// the rows were presented by.
    pub fn serve(
        &self,
        rows: &mut [HubCatalogEntry],
        screen: &ScreenRows,
        now_ms: u64,
        states: bool,
    ) {
        let held = self.held();
        for row in rows {
            if screen.holds(&row.session_id) {
                continue;
            }
            let Some(watched) = held.by_key.get(&row.session_id).filter(|watched| {
                watched.workspace_id == row.workspace_id
                    && watched.terminal_epoch == row.terminal_epoch
                    && now_ms.saturating_sub(watched.read_at_ms) <= FRESH_MS
            }) else {
                continue;
            };
            let states = states && watched.reading.terminal_epoch == row.terminal_epoch;
            if !states && watched.approval.is_none() {
                continue;
            }
            let presentation = row
                .presentation
                .get_or_insert_with(SessionPresentation::default);
            presentation.approval.clone_from(&watched.approval);
            if !states {
                continue;
            }
            let shows = row_state::shows(&watched.reading, None);
            presentation.display_state = Some(shows.display_state.as_str().to_owned());
            presentation.signed_out = shows.signed_out.then_some(true);
            presentation.switching_account = shows.switching_account.then_some(true);
            presentation.terminal_dialog = shows.terminal_dialog.then_some(true);
            presentation.held_prompts = shows.held_prompts;
            presentation.activity_at = watched.activity_at_ms;
        }
    }
}

/// The request `reading` holds that a person can answer now, under its
/// attention id: the agent runs and waits on an approval, and its Host
/// reported a valid request beside it (`reported`, the whole state). Only
/// under an attention id and a generation an alert can name.
#[must_use]
pub fn pending<'a>(
    reading: &'a Reading,
    reported: &serde_json::Value,
) -> Option<(&'a str, AgentApprovalRequest)> {
    if reading.lifecycle != AgentRuntimeLifecycle::Running
        || reading.attention != AgentRuntimeAttention::ApprovalRequired
    {
        return None;
    }
    let attention_id = reading.attention_id.as_deref()?;
    let named = |id: &str| PushId::try_from(id.to_owned()).is_ok();
    if !named(attention_id) || !named(&reading.terminal_epoch) {
        return None;
    }
    let request = AgentApprovalRequest::deserialize(reported.get("approval_request")?).ok()?;
    request.is_valid().then_some((attention_id, request))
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
#[path = "watched_rows_tests.rs"]
mod tests;
