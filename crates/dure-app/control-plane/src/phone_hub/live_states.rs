//! The hub's reader of the Host pass for its rows (#1246 S4, #1993): while
//! a paired phone looks, it keeps what each terminal agent's Host shows, so
//! the catalog serves the rows no screen holds
//! (`dure_phone_hub::watched_rows`).
//!
//! It is its own reader beside the alert watch, so its rows never wait on
//! the push service, and it reads while a phone takes no alerts too. It
//! widens the pass only while a phone is paired and either takes alerts or
//! asked for the catalog in the last day; between passes it reads the
//! working agents at the quick pace only while no screen is attached and a
//! phone takes alerts or asked in the last two minutes. It leaves nudged
//! reads to the alert watch.
//!
//! The alert watch writes the same rows, of every reading it is handed
//! (`RowsWriter`), and reads the pass for them while its own task is behind.
//! So an approval is in the rows before its alert goes, and a nudged read,
//! which this reader leaves to the watch, refreshes them too: while the
//! watch keeps up, the nudged read after a phone answered takes the request
//! away at once; otherwise the next pass does.
//!
//! Both count time by the rows' own clock, which also dates each reading
//! and the readers' first sight of a sign-out.
//!
//! The chat agents' rows come from the feed of their conversations
//! (`chat_watch.rs`), with no probe: the alert watch's while the watch
//! writes the rows, which writes them before its news waits, otherwise one
//! this reader opens while it writes the rows.

use std::collections::BTreeSet;
use std::sync::Arc;

use dure_app::AgentCheckpointBindingAuthorityV1;
use dure_app_sqlite::NativeTerminalAgentV1;
use dure_phone_hub::attention::Reading;
use dure_phone_hub::questions;
use dure_phone_hub::watched_rows::{self, Read, WatchedRows, Writer};
use serde::Deserialize;

use super::Alerting;
use super::chat_watch::ChatFeed;
use crate::ServiceState;
use crate::host_pass::{Between, HostReader, HostReading};

/// What `phone_hub.status` lists: this backend reads rows for its phones.
pub(crate) const FEATURE: &str = "live_states.v1";

/// How long after a phone asked for the catalog the pass is widened for it.
const ASKED_WIDENS_MS: u64 = 24 * 60 * 60 * 1_000;
/// How long after a phone asked the working agents are read between passes.
const ASKED_QUICK_MS: u64 = 2 * 60 * 1_000;

/// The Host's revision of a reading, which orders two of one generation.
#[derive(Deserialize)]
struct Revision {
    #[serde(with = "hmux_session_protocol::json_u64")]
    revision: u64,
}

/// What one reader of the pass writes of the hub's rows, in the pass's task:
/// each reading it is handed, at once, so a row never waits on what the
/// reader does next, and which agents a complete pass listed.
pub(super) struct RowsWriter {
    by: Writer,
    /// The rows it writes in this pass, while its reader runs.
    rows: Option<Arc<WatchedRows>>,
    /// The agents this pass listed, by phone key.
    listed: BTreeSet<String>,
    /// The pass could not read the binding of an agent it listed: which
    /// session it is bound to is not known, so nothing is let go.
    unread: bool,
}

impl RowsWriter {
    pub(super) fn new(by: Writer) -> Self {
        Self {
            by,
            rows: None,
            listed: BTreeSet::new(),
            unread: false,
        }
    }

    /// A pass starts, in which its reader writes `rows`, or, with none, no
    /// longer writes.
    pub(super) fn begin(&mut self, rows: Option<&Arc<WatchedRows>>) {
        self.again();
        if let (Some(before), Some(now)) = (&self.rows, rows)
            && Arc::ptr_eq(before, now)
        {
            return;
        }
        if let Some(before) = self.rows.take() {
            before.leaves(self.by);
        }
        if let Some(now) = rows {
            now.joins(self.by);
            self.rows = Some(Arc::clone(now));
        }
    }

    /// A pass starts, in which its reader writes the same rows as in the
    /// last.
    pub(super) fn again(&mut self) {
        self.listed.clear();
        self.unread = false;
    }

    pub(super) fn writes(&self) -> bool {
        self.rows.is_some()
    }

    /// The pass listed the agent bound to `key`.
    pub(super) fn listed(&mut self, key: &str) {
        self.listed.insert(key.to_owned());
    }

    /// The pass listed an agent whose binding it could not read.
    pub(super) fn unread(&mut self) {
        self.unread = true;
    }

    /// What `host` shows of an agent: a reading the rule cannot read lets
    /// go of what was held of it.
    pub(super) fn read(&self, host: &HostReading) {
        let Some(rows) = &self.rows else {
            return;
        };
        let key = &host.authority.binding.session_id;
        let read = Reading::deserialize(&host.reported)
            .ok()
            .zip(Revision::deserialize(&host.reported).ok());
        let Some((reading, Revision { revision })) = read else {
            rows.forget(key);
            return;
        };
        let approval = watched_rows::pending(&reading, &host.reported)
            .map(|(attention_id, request)| watched_rows::approval(attention_id, &request));
        let question = questions::question(&reading, &host.reported);
        rows.read(Read {
            key,
            agent_id: host.agent_id.as_str(),
            workspace_id: &host.authority.runtime_workspace_id,
            terminal_epoch: host.terminal_epoch(),
            revision,
            reading,
            approval,
            question,
            now_ms: rows.now_ms(),
        });
    }

    /// The pass ended: a complete one that read every listed binding keeps
    /// only the agents it listed.
    pub(super) fn finish(&self, complete: bool) {
        if let Some(rows) = self.rows.as_ref().filter(|_| complete && !self.unread) {
            rows.keep_only(&self.listed);
        }
    }
}

/// The reader. It runs in the pass's task and writes the hub's rows.
pub(crate) struct LiveStates {
    rows: RowsWriter,
    /// The chat agents' feed it opened, and the rows it writes, while the
    /// alert watch does not write the rows.
    chats: Option<(Arc<WatchedRows>, ChatFeed)>,
}

impl LiveStates {
    /// The reader of this backend's hub.
    pub(crate) fn new() -> Self {
        Self {
            rows: RowsWriter::new(Writer::Rows),
            chats: None,
        }
    }

    /// While it writes the rows, the chat agents' rows are written too: by
    /// the alert watch's feed while the watch writes the rows (its reader
    /// joins them earlier in the same pass), otherwise by a feed of its own,
    /// for the rows it writes now. One that failed starts over at the next
    /// pass.
    fn read_chats(&mut self, state: &ServiceState, rows: Option<&Arc<WatchedRows>>) {
        let Some(rows) = rows.filter(|rows| !rows.written_by(Writer::Alerts)) else {
            self.chats = None;
            return;
        };
        let current = self
            .chats
            .as_ref()
            .is_some_and(|(writes, feed)| Arc::ptr_eq(writes, rows) && !feed.ended());
        if !current {
            self.chats = Some((
                Arc::clone(rows),
                ChatFeed::open(
                    Arc::clone(&state.store),
                    Arc::clone(&state.agent_conversation_runtimes),
                    state.agent_conversations.state_notifications(),
                    Some((Arc::clone(rows), Writer::Rows)),
                ),
            ));
        }
    }
}

impl HostReader for LiveStates {
    /// It runs while the hub hosts a home a phone is paired to that takes
    /// alerts or asked for the catalog in the last day, and then reads every
    /// open terminal agent.
    fn widens(&mut self, state: &ServiceState) -> bool {
        let alerting = state
            .phone_hub
            .alerting()
            .filter(|alerting| alerting.looked_at(ASKED_WIDENS_MS));
        let rows = alerting.as_ref().map(|alerting| &alerting.rows);
        self.rows.begin(rows);
        self.read_chats(state, rows);
        self.rows.writes()
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        _: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        let Some(authority) = authority.filter(|_| self.rows.writes()) else {
            return false;
        };
        self.rows.listed(&authority.binding.session_id);
        true
    }

    fn unread(&mut self, _: &ServiceState, _: &NativeTerminalAgentV1) {
        self.rows.unread();
    }

    fn read(&mut self, _: &ServiceState, host: &HostReading) {
        self.rows.read(host);
    }

    fn finish(&mut self, complete: bool) {
        self.rows.finish(complete);
    }

    /// Between two passes it reads the working agents while no screen is
    /// attached and a phone takes alerts or asked for the catalog in the last
    /// two minutes, as the hub stands then. It takes no nudged read: those
    /// wait for the alert watch to look, and a read the watch sat out would
    /// answer that the session is not here (`Nudges::here`).
    fn reads_between(&mut self, state: &ServiceState, between: Between) -> bool {
        if !self.rows.writes() || between != Between::Quick {
            return false;
        }
        state.phone_hub.alerting().is_some_and(|alerting| {
            !alerting.screen.attached() && alerting.looked_at(ASKED_QUICK_MS)
        })
    }

    fn reads_host_changes(&self) -> bool {
        self.rows.writes()
    }

    fn reads_working(&self) -> bool {
        self.rows.writes()
    }
}

impl Alerting {
    /// Whether a paired phone looks at this computer's rows: it takes alerts
    /// the push service took, or asked for the catalog in the last
    /// `within_ms` by the rows' clock. The push service is not asked here;
    /// the alert watch asks it at the pass's pace.
    fn looked_at(&self, within_ms: u64) -> bool {
        let Ok(phones) = self.registry.load() else {
            return false;
        };
        !phones.is_empty()
            && ((self.push.configured() && phones.iter().any(|phone| phone.alerted().is_some()))
                || self.rows.asked_within(within_ms, self.rows.now_ms()))
    }
}

// Tested over the alert watch's harness (`watch_live_states_tests.rs`).
