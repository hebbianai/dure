//! What this computer's terminal agents show, as the hub's own readers of
//! the Host pass last read them (#1246 S4, #1993).
//!
//! While no screen holds a row, the catalog serves from here the approval
//! the agent waits on, which Allow once and Deny on its alert answer (S3
//! design 5.5), or the question it asks. In a build that lists `live_states.v1` it serves the row's
//! state and its last activity time too, by the same rule the desktop runs
//! (`row_state`). A row the attached screen's published layout seats is the
//! screen's, whole: nothing here is merged into it. Once the screen leaves,
//! the row keeps the time the screen last published for it, until a turn
//! the readers see moves it. Only a reading read in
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
//!
//! What the backend's account recovery does for an agent is its records, not
//! a Host's: the catalog reads them as it serves ([`Recovery`]). The time a
//! sign-out was first read is kept here, once for both readers, so a row and
//! the alert watch count one grace from one moment: the row reads that
//! recovery is moving the agent until it ends, and the watch holds the
//! sign-in alert until its first look after that. Every time here is on the
//! store's one clock ([`WatchedRows::now_ms`]).
//!
//! Chat agents have no Host: the backend's feed of their conversations tells
//! what each does ([`WatchedRows::chat_read`]), and their rows are served
//! while a feed tells them, by the same rule, dated by their timeline's
//! newest committed row (`row_state::chat_activity_at`), the time the
//! desktop dates them by. That the backend doesn't know how an agent's last
//! turn in a cloud ended is the one thing said of a row the screen holds and
//! of an agent that ended too (#4607): the screen doesn't publish it.

use crate::agent_read::{Marks, read_of};
use crate::attention::{self, Reading};
use crate::layout::{LayoutState, ScreenRows};
use crate::row_state;
use crate::seats::SessionKey;
use dure_hub_protocol::agent_chat::HubChatSession;
use dure_hub_protocol::catalog::{
    HubCatalogEntry, SessionApproval, SessionApprovalRequest, SessionPresentation,
    SessionRecoveryFault, SessionTurnFailure,
};
use dure_hub_protocol::push::PushId;
use dure_hub_protocol::question::SessionQuestion;
use hmux_session_protocol::{
    AgentApprovalRequest, AgentInputReason, AgentRuntimeAttention, AgentRuntimeLifecycle,
    is_program_status_format_char,
};
use serde::Deserialize as _;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How many agents' readings are held, the newest read: as many agents as
/// the hub's other records keep.
const MAX_HELD: usize = 512;

/// How many chat agents' rows are held, the newest told: as many as the
/// feed's list holds (`MAX_SNAPSHOT_AGENTS` in the control plane).
const MAX_CHATS: usize = 4_096;

/// How long a reading is served: two passes of the Host pass, so one pass a
/// Host did not answer in costs its row nothing.
pub const FRESH_MS: u64 = 32_000;

/// A clock in Unix milliseconds.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The wall clock, in Unix milliseconds: the store's, outside tests, and
/// the one the hub dates its answers by.
pub(crate) fn wall_clock() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// One agent's last reading.
#[derive(Clone, Debug)]
struct Row {
    /// The Agent, as the backend's records name it.
    agent_id: String,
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
    /// readers saw it, or the time the screen last published for the row, for
    /// the Host generation read then.
    activity_at_ms: Option<u64>,
    /// The request Allow once and Deny answer, as that reading holds it.
    approval: Option<SessionApproval>,
    /// The question it waits on, as that reading holds it.
    question: Option<SessionQuestion>,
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
    /// The Agent, as the backend's records name it.
    pub agent_id: &'a str,
    pub workspace_id: &'a str,
    /// The Host generation the pass read, as the agent's binding names it.
    pub terminal_epoch: &'a str,
    pub revision: u64,
    pub reading: Reading,
    /// The request it holds that Allow once and Deny answer ([`pending`],
    /// [`approval`]).
    pub approval: Option<SessionApproval>,
    /// The question it holds ([`crate::questions::question`]).
    pub question: Option<SessionQuestion>,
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

/// That an agent rests, by its backend's records (#3928).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rest {
    /// Since when, in Unix milliseconds.
    pub since_ms: u64,
    /// Its last turn had failed, which its row goes on saying.
    pub after_failure: bool,
    /// Beside `after_failure`: a usage or rate limit stopped that turn (#4724).
    pub at_limit: bool,
}

impl Rest {
    /// A failed turn supersedes any confirmation kept from the last screen.
    pub(crate) fn present(self, shown: &mut SessionPresentation) {
        shown.resting_since_ms = Some(self.since_ms);
        shown.display_state = Some(self.display_state().to_owned());
        shown.turn_failure = None;
        shown.at_limit = (self.after_failure && self.at_limit).then_some(true);
        shown.heavy_turn_wait = None;
        if self.after_failure {
            shown.settled_at_ms = None;
            shown.stopped_at_ms = None;
        }
    }

    /// The state its row shows, in a word every phone knows: a phone that
    /// doesn't know rests reads the agent as ended, or as failed.
    #[must_use]
    pub fn display_state(self) -> &'static str {
        if self.after_failure {
            "error"
        } else {
            "exited"
        }
    }
}

/// What the backend's account recovery does for this box's agents, by its own
/// records and by Agent id, and which of them rest: what a row says beside its
/// state (`row_state`). Empty where they were not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    /// Where recovery moves an expired sign-in to another account.
    pub sign_out_moves: HashMap<String, row_state::SignOutMove>,
    /// When the same account continues the Agent after its usage limit
    /// resets, in Unix milliseconds, while recovery waits for that.
    pub continues_at_ms: HashMap<String, u64>,
    /// Why recovery keeps a waiting Agent on its own account, beside
    /// `continues_at_ms`, and the account name when not the provider default.
    pub held: HashMap<String, (String, Option<String>)>,
    /// The Agents that wait to go on by themselves after a passing fault
    /// (#4529).
    pub fault_waits: HashMap<String, FaultWait>,
    /// The error each Agent's recovery was last done with; none when it
    /// could not be read, and then no error waits for what recovery says.
    pub faults_over: Option<HashMap<String, row_state::FaultOver>>,
    /// When the usage limit a chat agent's last turn stopped at resets, in
    /// Unix milliseconds (#4588).
    pub limit_resets_at_ms: HashMap<String, u64>,
    /// The limit `agent_recovery.waits` lists a terminal agent at, with the
    /// episode its reading must stand at to show it (#4708).
    pub limits_reached: HashMap<String, row_state::LimitReached>,
    /// The terminal Sessions whose Agent rests (#3928). A chat agent's own
    /// listing says it.
    pub resting_sessions: HashMap<SessionKey, Rest>,
    /// The Agents whose open request is still their lead's to answer (#4149).
    pub wait_for_leads: HashSet<String>,
    /// The Agents waiting in line for a heavy command turn (`dure turn`, #4860).
    pub heavy_turn_waits: HashMap<String, dure_hub_protocol::catalog::HeavyTurnWait>,
}

/// A wait to go on after a passing fault.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FaultWait {
    pub fault: SessionRecoveryFault,
    /// When it goes on, in Unix milliseconds; none once that has passed, or
    /// while it waits for the provider to answer.
    pub continues_at_ms: Option<u64>,
}

impl Recovery {
    /// What the row of `agent_id` says of a lead it waits for, beside a
    /// `reading` that still shows a request a lead can answer.
    fn waits_for_lead(&self, agent_id: &str, reading: &Reading) -> Option<bool> {
        (attention::lead_can_resolve(reading) && self.wait_for_leads.contains(agent_id))
            .then_some(true)
    }

    fn heavy_turn_wait(
        &self,
        agent_id: &str,
        state: row_state::RowState,
    ) -> Option<dure_hub_protocol::catalog::HeavyTurnWait> {
        matches!(
            state,
            row_state::RowState::Working | row_state::RowState::Waiting
        )
        .then(|| self.heavy_turn_waits.get(agent_id).cloned())
        .flatten()
    }
}

/// The readings, by the agent's phone key. The pass's readers write it and
/// the catalog reads it (`LocalSessions`).
pub struct WatchedRows {
    /// Which rows the attached screen holds.
    layout: Arc<LayoutState>,
    clock: Clock,
    held: Mutex<Held>,
    /// Told when a phone asks while no reader writes the rows.
    wake: std::sync::OnceLock<Arc<dyn Fn() + Send + Sync>>,
}

impl fmt::Debug for WatchedRows {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WatchedRows")
            .finish_non_exhaustive()
    }
}

/// A wait the readers read of an agent ([`row_state::waits_on`]), and when
/// they first read it.
#[derive(Debug)]
struct Wait {
    terminal_epoch: String,
    attention_id: String,
    since_ms: u64,
}

impl Wait {
    /// Whether it is the wait `reading` shows.
    fn shown_by(&self, reading: &Reading) -> bool {
        self.terminal_epoch == reading.terminal_epoch
            && row_state::waits_on(reading) == Some(self.attention_id.as_str())
    }
}

#[derive(Default)]
struct Held {
    by_key: HashMap<String, Row>,
    /// The wait each agent's last readable reading showed, by phone key.
    /// Apart from the rows, so a row let go, for a newer one, for a reading
    /// the rule cannot read or while nobody writes, keeps its first sight:
    /// only agents that wait on someone are here, and a complete pass that no
    /// longer lists one lets go of it.
    waits: HashMap<String, Wait>,
    reads: u64,
    /// The writers that write it now ([`Writer::bit`]).
    writers: u8,
    /// When a phone last asked for the catalog, in Unix milliseconds.
    asked_at_ms: Option<u64>,
    /// The chat agents' rows, by Agent id, while a feed writes them.
    chats: HashMap<String, ChatRow>,
    /// The chat agents, ended ones too, whose last turn in a cloud ended in a
    /// way the backend doesn't know, while a feed writes them, and when each
    /// one's row was last active.
    unconfirmed: HashMap<String, Option<u64>>,
    /// The feeds that write the chat agents' rows now ([`Writer::bit`]).
    chat_writers: u8,
}

/// A chat agent's last activity, as the backend's feed told it.
#[derive(Clone, Debug)]
struct ChatRow {
    reading: Reading,
    turn_failure: Option<SessionTurnFailure>,
    /// When its row was last active, by its timeline's committed rows
    /// (`row_state::chat_activity_at`).
    activity_at_ms: Option<u64>,
    /// The order it was told in, for which to let go first.
    order: u64,
}

impl Held {
    /// The agent bound to `key` showed `reading` at `now_ms`: a wait it
    /// shows is first read now unless its last reading showed it too.
    fn saw(&mut self, key: &str, reading: &Reading, now_ms: u64) {
        let Some(attention_id) = row_state::waits_on(reading) else {
            self.waits.remove(key);
            return;
        };
        if self
            .waits
            .get(key)
            .is_some_and(|seen| seen.shown_by(reading))
        {
            return;
        }
        self.waits.insert(
            key.to_owned(),
            Wait {
                terminal_epoch: reading.terminal_epoch.clone(),
                attention_id: attention_id.to_owned(),
                since_ms: now_ms,
            },
        );
        if self.waits.len() > MAX_HELD {
            let oldest = self
                .waits
                .iter()
                .min_by_key(|(_, seen)| seen.since_ms)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.waits.remove(&oldest);
            }
        }
    }

    fn wait_age(&self, key: &str, reading: &Reading, now_ms: u64) -> u64 {
        self.waits
            .get(key)
            .filter(|seen| seen.shown_by(reading))
            .map_or(0, |seen| now_ms.saturating_sub(seen.since_ms))
    }
}

impl WatchedRows {
    /// Served for the rows `layout`'s published screen does not hold, on
    /// the wall clock.
    #[must_use]
    pub fn new(layout: Arc<LayoutState>) -> Self {
        Self::timed(layout, Arc::new(wall_clock))
    }

    /// As [`Self::new`], on `clock`.
    #[must_use]
    pub fn timed(layout: Arc<LayoutState>, clock: Clock) -> Self {
        Self {
            layout,
            clock,
            held: Mutex::default(),
            wake: std::sync::OnceLock::new(),
        }
    }

    /// The store's clock, in Unix milliseconds: what its readers read at,
    /// and what the catalog serves and its readers count by.
    #[must_use]
    pub fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A reading of one agent's Host. It dates the row when a turn started
    /// or ended since the reading before of the same Host generation, at
    /// this reading's time. It dates nothing on a first reading or a new
    /// generation. While the screen holds the row, and once it held it or
    /// published since the reading before, the row has the time the screen
    /// last published for it, which the layout keeps after the screen leaves
    /// (`ScreenHold::activity_at`): the screen dated that turn, and a later
    /// time would bring back a result the person dismissed, while no time at
    /// all would take away the age and the results of earlier turns until the
    /// next one. A row the screen published no time for keeps its own.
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
                if screen_held || row.screen_held || row.publishes != screen.publishes {
                    row.activity_at_ms = screen.activity_at.or(row.activity_at_ms);
                }
                row.read_at_ms = read.now_ms;
                row.approval = read.approval;
                row.question = read.question;
                row.screen_held = screen_held;
                row.publishes = screen.publishes;
                row.order = order;
                held.saw(read.key, &read.reading, read.now_ms);
            }
            return;
        }
        let activity_at_ms = match before {
            _ if screen_held => screen.activity_at,
            Some(before) if before.screen_held || before.publishes != screen.publishes => {
                screen.activity_at.or(before.activity_at_ms)
            }
            Some(before) if row_state::turn_moved(Some(&before.reading), &read.reading) => {
                Some(read.now_ms)
            }
            Some(before) => before.activity_at_ms,
            None => None,
        };
        held.saw(read.key, &read.reading, read.now_ms);
        held.by_key.insert(
            read.key.to_owned(),
            Row {
                agent_id: read.agent_id.to_owned(),
                workspace_id: read.workspace_id.to_owned(),
                terminal_epoch: read.terminal_epoch.to_owned(),
                reading: read.reading,
                revision: read.revision,
                read_at_ms: read.now_ms,
                activity_at_ms,
                approval: read.approval,
                question: read.question,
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

    /// How long before `now_ms` the readers first read the wait
    /// `reading` shows, for the agent bound to `key`: 0 when they have only
    /// just read it, or the agent's last reading shows another one
    /// (`signOutAgeMs`).
    #[must_use]
    pub fn wait_age(&self, key: &str, reading: &Reading, now_ms: u64) -> u64 {
        self.held().wait_age(key, reading, now_ms)
    }

    /// When the wait `reading` shows began, for the agent bound to `key`: as
    /// its Host says, but never after the readers first read it, so a Host
    /// whose clock is ahead hides nothing longer.
    #[must_use]
    pub fn wait_began_ms(&self, key: &str, reading: &Reading, now_ms: u64) -> u64 {
        let first_read = now_ms.saturating_sub(self.wait_age(key, reading, now_ms));
        reading
            .attention_since_unix_ms
            .map_or(first_read, |since| since.min(first_read))
    }

    /// The agents whose last reading shows a request a lead can answer: each
    /// one's phone key, its id and that reading.
    #[must_use]
    pub fn asking(&self) -> Vec<(String, String, Reading)> {
        let held = self.held();
        let terminals = held
            .by_key
            .iter()
            .map(|(key, row)| (key, &row.agent_id, &row.reading));
        let chats = held.chats.iter().map(|(id, row)| (id, id, &row.reading));
        terminals
            .chain(chats)
            .filter(|(_, _, reading)| attention::lead_can_resolve(reading))
            .map(|(key, id, reading)| (key.clone(), id.clone(), reading.clone()))
            .collect()
    }

    /// Whether the last reading of the agent `agent_id` shows that it takes
    /// no message ([`row_state::takes_no_message`]). One that was not read
    /// proves nothing.
    #[must_use]
    pub fn takes_no_message(&self, agent_id: &str) -> bool {
        let held = self.held();
        let reading = held
            .chats
            .get(agent_id)
            .map(|chat| &chat.reading)
            .or_else(|| {
                held.by_key
                    .values()
                    .filter(|row| row.agent_id == agent_id)
                    .max_by_key(|row| row.order)
                    .map(|row| &row.reading)
            });
        reading.is_some_and(row_state::takes_no_message)
    }

    /// The Host of the agent bound to `key` answered with nothing this rule
    /// reads: what was held of it no longer stands. When its wait was
    /// first read stays: a reading of that wait again is no new one.
    pub fn forget(&self, key: &str) {
        self.held().by_key.remove(key);
    }

    /// A complete pass listed only the agents bound to `keys`.
    pub fn keep_only(&self, keys: &BTreeSet<String>) {
        let mut held = self.held();
        held.by_key.retain(|key, _| keys.contains(key));
        held.waits.retain(|key, _| keys.contains(key));
    }

    /// `writer`'s feed writes the chat agents' rows from now on.
    pub fn chat_joins(&self, writer: Writer) {
        self.held().chat_writers |= writer.bit();
    }

    /// `writer`'s feed stopped. Once no feed writes them, no chat row is
    /// served: nothing tells it any more.
    pub fn chat_leaves(&self, writer: Writer) {
        let mut held = self.held();
        held.chat_writers &= !writer.bit();
        if held.chat_writers == 0 {
            held.chats.clear();
            held.unconfirmed.clear();
        }
    }

    /// Whether `writer`'s feed writes the chat agents' rows.
    #[must_use]
    pub fn chats_written_by(&self, writer: Writer) -> bool {
        self.held().chat_writers & writer.bit() != 0
    }

    /// Whether `writer` writes the rows now ([`Self::joins`]).
    #[must_use]
    pub fn written_by(&self, writer: Writer) -> bool {
        self.held().writers & writer.bit() != 0
    }

    /// What a feed told of the chat agent `agent_id`: its activity, and
    /// when its row was last active, if that could be read. Within one
    /// timeline the time never goes back, as on the desktop: a read that
    /// failed keeps the time read before. An agent whose provider exited is
    /// let go, except for an unconfirmed cloud turn and its time: its row
    /// shows nothing else of it.
    pub fn chat_read(
        &self,
        agent_id: &str,
        activity: &row_state::ChatActivity,
        activity_at_ms: Option<u64>,
    ) {
        let reading = row_state::chat_reading(activity);
        let mut held = self.held();
        if !activity.cloud_turn_unconfirmed {
            held.unconfirmed.remove(agent_id);
        } else if held.unconfirmed.len() < MAX_CHATS || held.unconfirmed.contains_key(agent_id) {
            held.unconfirmed.insert(agent_id.to_owned(), activity_at_ms);
        }
        if reading.lifecycle == AgentRuntimeLifecycle::Exited {
            held.chats.remove(agent_id);
            return;
        }
        held.reads += 1;
        let order = held.reads;
        let before = held
            .chats
            .get(agent_id)
            .filter(|before| before.reading.terminal_epoch == reading.terminal_epoch)
            .and_then(|before| before.activity_at_ms);
        held.chats.insert(
            agent_id.to_owned(),
            ChatRow {
                reading,
                turn_failure: activity.turn_failure.clone(),
                activity_at_ms: activity_at_ms.max(before),
                order,
            },
        );
        if held.chats.len() > MAX_CHATS {
            let oldest = held
                .chats
                .iter()
                .min_by_key(|(_, row)| row.order)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                held.chats.remove(&oldest);
            }
        }
    }

    /// The chat agent `agent_id` is on the chat runtime no more.
    pub fn chat_left(&self, agent_id: &str) {
        let mut held = self.held();
        held.chats.remove(agent_id);
        held.unconfirmed.remove(agent_id);
    }

    /// A feed's complete list names only the chat agents `agents`.
    pub fn chat_listed(&self, agents: &BTreeSet<String>) {
        let mut held = self.held();
        held.chats.retain(|agent, _| agents.contains(agent));
        held.unconfirmed.retain(|agent, _| agents.contains(agent));
    }

    /// The chat agents, ended ones too, whose last turn in a cloud a feed told
    /// as unconfirmed. None while no feed tells them.
    #[must_use]
    pub fn unconfirmed(&self) -> Vec<String> {
        self.held().unconfirmed.keys().cloned().collect()
    }

    /// Whether any watched terminal reading currently shows an expired sign-in.
    #[must_use]
    pub fn has_signed_out(&self) -> bool {
        self.held()
            .by_key
            .values()
            .any(|row| row_state::signs_out(&row.reading).is_some())
    }

    /// The agents whose rows the hub may serve now: those of the readings
    /// it holds and of the chat agents a feed told. The backend's marks of
    /// them are what those rows say of how far they were read.
    #[must_use]
    pub fn agents(&self) -> Vec<String> {
        let held = self.held();
        let mut agents: BTreeSet<String> = held
            .by_key
            .values()
            .map(|row| row.agent_id.clone())
            .collect();
        agents.extend(held.chats.keys().cloned());
        agents.into_iter().collect()
    }

    /// Gives each of this box's chat `rows` that `screen` does not hold its
    /// state and its activity time, with `states`, while a feed tells them:
    /// the state by the rule a Host's reading goes by, the time of its
    /// timeline's newest committed row that marks activity, when recovery
    /// continues it, and when the limit that stopped it resets, which one
    /// that rests after it says without a feed's word. A chat agent's row
    /// carries no approval, as on the desktop. With the backend's `marks`, it
    /// says how far it was read in the count the feed told ([`read_of`]).
    /// Without a feed, or a row a feed did not tell, it is as the hub keeps it.
    /// Each row of this backend, one the screen holds too, says when its
    /// agent's last cloud turn is unconfirmed, and then has a time where
    /// nothing else gives it one.
    pub fn serve_chats(
        &self,
        rows: &mut [HubChatSession],
        screen: &ScreenRows,
        states: bool,
        recovery: &Recovery,
        marks: Option<&Marks>,
    ) {
        if !states {
            return;
        }
        let held = self.held();
        if held.chat_writers == 0 {
            return;
        }
        for row in rows {
            if row.runs_on.is_none()
                && let Some(active_at) = held.unconfirmed.get(&row.agent_id)
            {
                let presentation = row
                    .presentation
                    .get_or_insert_with(SessionPresentation::default);
                presentation.cloud_turn_unconfirmed = Some(true);
                if presentation.resting_since_ms.is_none() {
                    presentation.activity_at = presentation.activity_at.or(*active_at);
                }
            }
            if screen.holds(&row.agent_id) {
                // Fill only facts an older screen omitted about this local Chat's error.
                if row.runs_on.is_none()
                    && let Some(presentation) = &mut row.presentation
                    && presentation.display_state.as_deref() == Some("error")
                    && let Some(chat) = held.chats.get(&row.agent_id)
                {
                    let shows = row_state::shows(&chat.reading, None, None);
                    if presentation.at_limit.is_none() && shows.at_limit {
                        presentation.at_limit = Some(true);
                    }
                    if presentation.turn_failure.is_none()
                        && shows.display_state == row_state::RowState::Error
                    {
                        presentation.turn_failure.clone_from(&chat.turn_failure);
                    }
                }
                continue;
            }
            if let Some(chat) = held.chats.get(&row.agent_id) {
                let shows = row_state::shows(&chat.reading, None, None);
                let presentation = row
                    .presentation
                    .get_or_insert_with(SessionPresentation::default);
                // One that rests after a failure still says so (`Rest`).
                if presentation.resting_since_ms.is_none() {
                    presentation.display_state = Some(shows.display_state.as_str().to_owned());
                    presentation.turn_failure = if shows.display_state == row_state::RowState::Error
                    {
                        chat.turn_failure.clone()
                    } else {
                        None
                    };
                    presentation.at_limit = shows.at_limit.then_some(true);
                }
                presentation.compacting_since_ms = chat.reading.compacting_since_unix_ms;
                presentation.signed_out = None;
                presentation.switching_account = None;
                presentation.terminal_dialog = None;
                presentation.resume_choice = None;
                presentation.remember_resume = None;
                presentation.held_prompts = None;
                presentation.activity_at = chat.activity_at_ms;
                // Its backend reports no error of a turn it repairs (#4529).
                let fault_wait = recovery
                    .fault_waits
                    .get(&row.agent_id)
                    .filter(|_| shows.display_state == row_state::RowState::Waiting);
                presentation.continues_at_ms = match fault_wait {
                    Some(wait) => wait.continues_at_ms,
                    None => recovery.continues_at_ms.get(&row.agent_id).copied(),
                };
                presentation.recovery_fault = fault_wait.map(|wait| wait.fault.clone());
                presentation.heavy_turn_wait = if presentation.resting_since_ms.is_none()
                    && presentation.compacting_since_ms.is_none()
                    && presentation.continues_at_ms.is_none()
                    && presentation.recovery_fault.is_none()
                {
                    recovery.heavy_turn_wait(&row.agent_id, shows.display_state)
                } else {
                    None
                };
                if fault_wait.is_none()
                    && presentation.continues_at_ms.is_some()
                    && let Some((reason, account)) = recovery.held.get(&row.agent_id)
                {
                    presentation.held_reason = Some(reason.clone());
                    presentation.held_account = account.clone();
                } else {
                    presentation.held_reason = None;
                    presentation.held_account = None;
                }
                presentation.waits_for_lead = recovery.waits_for_lead(&row.agent_id, &chat.reading);
                presentation.read = marks.map(|marks| read_of(&chat.reading, &row.agent_id, marks));
            }
            // No feed tells of one that rests, which stands on its failure too.
            if let Some(presentation) = &mut row.presentation {
                let failed = presentation.display_state.as_deref() == Some("error");
                let resets_at_ms = recovery.limit_resets_at_ms.get(&row.agent_id);
                presentation.limit_resets_at_ms = resets_at_ms.copied().filter(|_| failed);
            }
        }
    }

    /// `writer` writes the rows from now on.
    pub fn joins(&self, writer: Writer) {
        self.held().writers |= writer.bit();
    }

    /// `writer` stopped writing the rows. Once no writer is left, no row is
    /// held: what was read before would only go stale. When each sign-out
    /// was first read stays, for a writer that reads it again. While another
    /// writes, its rows and their times stand.
    pub fn leaves(&self, writer: Writer) {
        let mut held = self.held();
        held.writers &= !writer.bit();
        if held.writers == 0 {
            held.by_key.clear();
        }
    }

    /// `wake` is told when a phone asks for the catalog while no reader
    /// writes the rows, so the readers need not wait for their next pass to
    /// start reading for it. Only the first one named is kept.
    pub fn wakes(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.wake.set(wake);
    }

    /// A phone asked for the catalog at `now_ms`. While no reader writes
    /// the rows, whoever [`Self::wakes`] named is told.
    pub fn asked(&self, now_ms: u64) {
        let unread = {
            let mut held = self.held();
            held.asked_at_ms = Some(now_ms);
            held.writers == 0
        };
        if unread && let Some(wake) = self.wake.get() {
            wake();
        }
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
    /// the approval or the question it waits on, and with `states` its state, the flags
    /// beside it and its last activity time, when the reading is of that
    /// generation by its own word too. Beside a state, `recovery` says
    /// whether recovery is moving its sign-out, counted from the readers'
    /// first sight of it, and when recovery continues it. With the backend's
    /// `marks`, a row with a state says how far it was read in that
    /// generation ([`read_of`]). Without states, a row whose reading holds
    /// neither is left as it is. `screen` is read with the layout the
    /// rows were presented by.
    pub fn serve(
        &self,
        rows: &mut [HubCatalogEntry],
        screen: &ScreenRows,
        now_ms: u64,
        states: bool,
        recovery: &Recovery,
        marks: Option<&Marks>,
    ) {
        let held = self.held();
        for row in rows {
            if screen.holds(&row.session_id) {
                continue;
            }
            if states {
                // The Session of one that rests exited, so no Host is read.
                let key = SessionKey {
                    session_id: row.session_id.clone(),
                    workspace_id: row.workspace_id.clone(),
                };
                rests(
                    &mut row.presentation,
                    recovery.resting_sessions.get(&key).copied(),
                );
            }
            let Some(watched) = held.by_key.get(&row.session_id).filter(|watched| {
                watched.workspace_id == row.workspace_id
                    && watched.terminal_epoch == row.terminal_epoch
                    && now_ms.saturating_sub(watched.read_at_ms) <= FRESH_MS
            }) else {
                continue;
            };
            let states = states && watched.reading.terminal_epoch == row.terminal_epoch;
            if !states && watched.approval.is_none() && watched.question.is_none() {
                continue;
            }
            let presentation = row
                .presentation
                .get_or_insert_with(SessionPresentation::default);
            presentation.approval.clone_from(&watched.approval);
            presentation.question.clone_from(&watched.question);
            if !states {
                continue;
            }
            let age_ms = held.wait_age(&row.session_id, &watched.reading, now_ms);
            let sign_out = recovery
                .sign_out_moves
                .get(&watched.agent_id)
                .map(|move_| (move_, age_ms));
            // A wait listed for an agent whose turn finished since is over.
            let fault_wait = recovery
                .fault_waits
                .get(&watched.agent_id)
                .filter(|_| watched.reading.attention == AgentRuntimeAttention::Error);
            let fault = match (fault_wait, &recovery.faults_over) {
                (Some(_), _) => Some(row_state::Fault::Waits),
                (None, Some(over)) if dure_app::repairs_terminal_faults(&row.provider_id) => {
                    Some(row_state::Fault::Recorded {
                        over: over.get(&watched.agent_id),
                        age_ms,
                    })
                }
                (None, _) => None,
            };
            let limit = recovery.limits_reached.get(&watched.agent_id);
            let shows = row_state::shows(&watched.reading, sign_out, fault).at_limit(
                &watched.reading,
                limit,
                now_ms,
            );
            presentation.display_state = Some(shows.display_state.as_str().to_owned());
            presentation.compacting_since_ms = watched.reading.compacting_since_unix_ms;
            presentation.turn_failure = watched
                .reading
                .turn_failure
                .filter(|_| {
                    shows.display_state == row_state::RowState::Error
                        && watched.reading.attention == AgentRuntimeAttention::Error
                })
                .map(|reason| SessionTurnFailure {
                    reason: reason.as_str().to_owned(),
                    ..SessionTurnFailure::default()
                });
            presentation.signed_out = shows.signed_out.then_some(true);
            presentation.at_limit = shows.at_limit.then_some(true);
            presentation.switching_account = shows.switching_account.then_some(true);
            presentation.terminal_dialog = shows.terminal_dialog.then_some(true);
            presentation.resume_choice = if shows.terminal_dialog
                && watched.reading.input_reason == Some(AgentInputReason::ResumeChoice)
            {
                watched.reading.attention_id.clone()
            } else {
                None
            };
            presentation.remember_resume = presentation
                .resume_choice
                .as_ref()
                .filter(|_| {
                    row.capabilities
                        .iter()
                        .any(|cap| cap == hmux_runtime_contract::TERMINAL_RESUME_FULL_CAPABILITY)
                })
                .map(|_| crate::conversation::REMEMBERS_RESUME);
            presentation.held_prompts = shows.held_prompts;
            presentation.limit_resets_at_ms = shows.limit_resets_at_ms;
            presentation.activity_at =
                if watched.screen_held || watched.publishes != screen.publishes() {
                    screen.dated(&row.session_id).or(watched.activity_at_ms)
                } else {
                    watched.activity_at_ms
                };
            presentation.continues_at_ms = match fault_wait {
                Some(wait) => wait.continues_at_ms,
                None => recovery.continues_at_ms.get(&watched.agent_id).copied(),
            };
            presentation.recovery_fault = fault_wait.map(|wait| wait.fault.clone());
            presentation.heavy_turn_wait = if presentation.resting_since_ms.is_none()
                && presentation.compacting_since_ms.is_none()
                && presentation.continues_at_ms.is_none()
                && presentation.recovery_fault.is_none()
            {
                recovery.heavy_turn_wait(&watched.agent_id, shows.display_state)
            } else {
                None
            };
            if fault_wait.is_none()
                && presentation.continues_at_ms.is_some()
                && let Some((reason, account)) = recovery.held.get(&watched.agent_id)
            {
                presentation.held_reason = Some(reason.clone());
                presentation.held_account = account.clone();
            } else {
                presentation.held_reason = None;
                presentation.held_account = None;
            }
            presentation.waits_for_lead =
                recovery.waits_for_lead(&watched.agent_id, &watched.reading);
            // Only of the agent the row names, which the phone marks by.
            let same_agent = presentation
                .agent_id
                .as_ref()
                .is_none_or(|agent| *agent == watched.agent_id);
            presentation.read = marks
                .filter(|_| same_agent)
                .map(|marks| read_of(&watched.reading, &watched.agent_id, marks));
        }
    }
}

/// Says on a row since when its Agent rests, or that it doesn't.
fn rests(presentation: &mut Option<SessionPresentation>, rest: Option<Rest>) {
    let Some(rest) = rest else {
        if let Some(presentation) = presentation {
            presentation.resting_since_ms = None;
        }
        return;
    };
    rest.present(presentation.get_or_insert_with(SessionPresentation::default));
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

/// `text` without the characters that only format it (Unicode Cf), so no Host
/// can reorder what a person reads.
pub(crate) fn shown(text: &str) -> String {
    text.chars()
        .filter(|&character| !is_program_status_format_char(character))
        .collect()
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
