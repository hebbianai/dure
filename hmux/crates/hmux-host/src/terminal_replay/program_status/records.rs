//! The terminal's program status records (Program Status Protocol 0.3).
//!
//! One record per id; a report replaces its record whole. Records belong to
//! the terminal, not to a screen. `working` and `blocked` end at the next
//! prompt; `idle`, `done` and `error` last until replaced or cleared. A
//! starting agent keeps only the records `attribution` lets it call its own.
use super::attribution::{StartAttribution, StartingAgentKeeps, Tick};
use super::report::RecordId;
use crate::local_protocol::{AgentProvider, ProgramStatusProjection, ProgramStatusState};
use std::collections::BTreeMap;
use std::time::Instant;

/// The protocol requires at least 64 and allows at most 256.
pub(super) const MAX_RECORDS: usize = 256;

struct StoredRecord {
    record: ProgramStatusProjection,
    updated: Tick,
}

/// Only the root can confirm a turn. A drawn indicator occupies the same
/// slot as a report, but is never published as an OSC record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RootWork {
    Reported(Instant),
    Drawn {
        provider: AgentProvider,
        working_at: Instant,
        state: ProgramStatusState,
        unreadable_since: Option<Instant>,
        interrupted_at: Option<Instant>,
    },
}

#[derive(Default)]
pub(super) struct ProgramStatusRecords {
    records: BTreeMap<RecordId, StoredRecord>,
    pub(super) work: Option<RootWork>,
    clock: Tick,
    attribution: StartAttribution,
}

impl ProgramStatusRecords {
    /// Returns whether any record changed. A full table evicts its least
    /// recently updated record.
    pub(super) fn report(
        &mut self,
        id: RecordId,
        record: ProgramStatusProjection,
        now: Instant,
    ) -> bool {
        let updated = self.tick();
        if id == RecordId::root() {
            if record.state == ProgramStatusState::Working {
                self.work = Some(RootWork::Reported(now));
            } else if self
                .records
                .get(&id)
                .is_none_or(|old| old.record.app != record.app)
            {
                self.work = None;
            }
        }
        if let Some(stored) = self.records.get_mut(&id) {
            stored.updated = updated;
            let changed = stored.record != record;
            stored.record = record;
            return changed;
        }
        if self.records.len() >= MAX_RECORDS {
            let oldest = self
                .records
                .iter()
                .min_by_key(|(_, stored)| stored.updated)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                if oldest == RecordId::root() {
                    self.work = None;
                }
                self.records.remove(&oldest);
            }
        }
        self.records.insert(id, StoredRecord { record, updated });
        true
    }

    /// Removes the addressed record and its descendants.
    pub(super) fn clear(&mut self, id: &RecordId) -> bool {
        if id == &RecordId::root() {
            return self.clear_all();
        }
        self.retain(|candidate, _| !id.contains(candidate))
    }

    /// A new prompt ends whatever was running or waiting on the user.
    pub(super) fn end_activity(&mut self) -> bool {
        self.retain(|_, stored| {
            !matches!(
                stored.record.state,
                ProgramStatusState::Working | ProgramStatusState::Blocked
            )
        })
    }

    pub(super) fn mark_probe_answered(&mut self) {
        let at = self.tick();
        self.attribution.probe_answered(at);
    }

    pub(super) fn mark_direct_launch(&mut self) {
        self.attribution.direct_launch();
    }

    pub(super) fn mark_managed_shell(&mut self, provider: AgentProvider) {
        self.attribution.managed_shell(provider);
    }

    pub(super) fn mark_seen_without_agent(&mut self, current_until: Instant) {
        let at = self.tick();
        self.attribution.no_agent_seen(at, current_until);
    }

    /// Removes what a starting agent cannot call its own. Returns whether
    /// any record was removed.
    pub(super) fn keep_for_starting_agent(
        &mut self,
        now: Instant,
        observed: Option<AgentProvider>,
    ) -> bool {
        match self.attribution.starting_agent_keeps(now, observed) {
            StartingAgentKeeps::All => false,
            StartingAgentKeeps::ReportedAfter(probe) => {
                self.retain(|_, stored| stored.updated > probe)
            }
            StartingAgentKeeps::Nothing => self.clear_all(),
        }
    }

    pub(super) fn clear_all(&mut self) -> bool {
        let changed = !self.records.is_empty();
        self.records.clear();
        self.work = None;
        changed
    }

    pub(super) fn root_app(&self) -> Option<&str> {
        self.records.get(&RecordId::root())?.record.app.as_deref()
    }

    pub(super) fn root_state(&self) -> Option<ProgramStatusState> {
        self.records
            .get(&RecordId::root())
            .map(|stored| stored.record.state)
    }

    pub(super) fn root(&self) -> Option<ProgramStatusProjection> {
        self.records
            .get(&RecordId::root())
            .map(|stored| stored.record.clone())
    }

    fn tick(&mut self) -> Tick {
        self.clock += 1;
        self.clock
    }

    fn retain(&mut self, mut keep: impl FnMut(&RecordId, &StoredRecord) -> bool) -> bool {
        let before = self.records.len();
        self.records.retain(|id, stored| keep(id, stored));
        if matches!(self.work, Some(RootWork::Reported(_)))
            && !self.records.contains_key(&RecordId::root())
        {
            self.work = None;
        }
        self.records.len() != before
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.records.len()
    }
}

#[cfg(test)]
mod tests {
    use super::super::report::{ProgramStatusCommand, parse};
    use super::*;

    fn apply(records: &mut ProgramStatusRecords, body: &str) -> bool {
        match parse(body.as_bytes()).expect(body) {
            ProgramStatusCommand::Report { id, record } => {
                records.report(id, record, Instant::now())
            }
            ProgramStatusCommand::Clear { id } => records.clear(&id),
            ProgramStatusCommand::Query => unreachable!("{body}"),
        }
    }

    fn root_state(records: &ProgramStatusRecords) -> Option<ProgramStatusState> {
        records.root().map(|status| status.state)
    }

    #[test]
    fn a_report_replaces_its_record_whole_and_repeats_are_not_changes() {
        let mut records = ProgramStatusRecords::default();
        assert!(apply(&mut records, "state=working:app=claude-code"));
        assert!(!apply(&mut records, "state=working:app=claude-code"));
        assert!(
            !apply(&mut records, "state=working:app=claude-code:progress=30"),
            "progress is not presented, so it is not a change"
        );
        assert!(apply(&mut records, "state=working"));
        assert_eq!(records.root().unwrap().app, None);
    }

    #[test]
    fn clearing_removes_a_subtree_and_a_bare_clear_removes_everything() {
        let mut records = ProgramStatusRecords::default();
        for body in [
            "state=working",
            "state=working:id=task",
            "state=done:id=task/a",
            "state=idle:id=taskbar",
        ] {
            apply(&mut records, body);
        }
        assert!(apply(&mut records, "state=clear:id=task"));
        assert_eq!(records.len(), 2, "task and task/a are gone; taskbar is not");
        assert!(!apply(&mut records, "state=clear:id=task"));
        assert!(apply(&mut records, "state=clear"));
        assert_eq!(records.len(), 0);
    }

    #[test]
    fn a_prompt_ends_running_and_blocked_records_only() {
        let mut records = ProgramStatusRecords::default();
        for body in [
            "state=working:id=a",
            "state=blocked:id=b",
            "state=idle:id=c",
            "state=done:id=d",
            "state=error:id=e",
        ] {
            apply(&mut records, body);
        }
        assert!(records.end_activity());
        assert_eq!(records.len(), 3);
        assert!(!records.end_activity());
    }

    #[test]
    fn a_starting_agent_keeps_only_what_follows_the_probe_after_no_agent_was_seen() {
        let now = Instant::now();
        let current = now + std::time::Duration::from_secs(2);
        let mut records = ProgramStatusRecords::default();
        apply(&mut records, "state=error:app=make");
        assert!(
            records.keep_for_starting_agent(now, None),
            "nothing grounds it"
        );
        assert_eq!(records.len(), 0);

        records.mark_seen_without_agent(current);
        records.mark_probe_answered();
        apply(&mut records, "state=error:app=make");
        apply(&mut records, "state=done:id=build");
        records.mark_probe_answered();
        apply(&mut records, "state=blocked:id=build");
        apply(&mut records, "state=idle:id=lint");
        assert!(records.keep_for_starting_agent(now, None));
        assert_eq!(root_state(&records), None, "make's failure is make's");
        assert_eq!(records.len(), 2, "build was reported again after the probe");

        records.mark_direct_launch();
        apply(&mut records, "state=working");
        records.mark_seen_without_agent(current);
        assert!(!records.keep_for_starting_agent(now, None));
        assert_eq!(
            records.len(),
            3,
            "a direct launch's records are all its own"
        );
    }

    #[test]
    fn a_full_table_evicts_the_least_recently_updated_record() {
        let mut records = ProgramStatusRecords::default();
        apply(&mut records, "state=idle");
        for index in 1..MAX_RECORDS {
            apply(&mut records, &format!("state=idle:id=r{index}"));
        }
        // Refresh the root so r1 becomes the oldest record.
        apply(&mut records, "state=working");
        apply(&mut records, "state=idle:id=newest");
        assert_eq!(records.len(), MAX_RECORDS);
        assert_eq!(root_state(&records), Some(ProgramStatusState::Working));
        assert!(!apply(&mut records, "state=clear:id=r1"), "r1 was evicted");
    }

    #[test]
    fn only_the_root_record_is_projected() {
        let mut records = ProgramStatusRecords::default();
        apply(&mut records, "state=working:id=task/a");
        assert_eq!(records.root(), None);
        apply(&mut records, "state=blocked:kind=question:app=pi");
        assert_eq!(root_state(&records), Some(ProgramStatusState::Blocked));
        assert!(records.clear_all());
        assert!(!records.clear_all());
    }

    #[test]
    fn only_a_root_report_can_replace_drawn_work() {
        let mut records = ProgramStatusRecords::default();
        let now = Instant::now();
        records.mark_managed_shell(AgentProvider::Continue);
        let drawn = Some(RootWork::Drawn {
            provider: AgentProvider::Continue,
            working_at: now,
            state: ProgramStatusState::Working,
            unreadable_since: None,
            interrupted_at: None,
        });
        records.work = drawn;
        apply(&mut records, "state=working:id=task");
        apply(&mut records, "state=clear:id=task");
        assert_eq!(records.work, drawn);
        assert!(records.root().is_none());
        apply(&mut records, "state=idle:app=other");
        assert!(records.work.is_none());
        apply(&mut records, "state=working:app=goose");
        apply(&mut records, "state=done:app=goose");
        assert_eq!(records.root_app(), Some("goose"));
        assert_eq!(records.root_state(), Some(ProgramStatusState::Done));
        assert!(matches!(records.work, Some(RootWork::Reported(at)) if at >= now));
        records.clear(&RecordId::root());
        assert!(records.work.is_none());
    }
}
