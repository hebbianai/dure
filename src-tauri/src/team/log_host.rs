//! A host that answers from a log, as the host's `members_page`,
//! `with_device`, `extend_log` and `keep_superseded` do: for
//! readings at any page size, for a host put back from an older copy, and for
//! apps that give it back what it lost. After K2's trial host of #1679.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use dure_hub_client::team::TeamHost;
use dure_hub_client::HubClientError;
use dure_team::frame::ToHost;
use dure_team::host::{Command, Query, Refusal};
use dure_team::id::OrgId;
use dure_team::identity::{Change, DeviceCertificate, LogEntry, LogHead};
use serde_json::{json, Value};

use super::client::{Called, Calls, Signer, Watching};
use super::test_host::{frame, open, page_of};

/// What the host was asked to change, by kind and entry number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Asked {
    Extend(u64),
    KeepBeside(u64),
}

#[derive(Clone)]
pub(super) struct LogHost(Arc<Hosted>);

struct Hosted {
    organization: OrgId,
    log: Mutex<Vec<LogEntry>>,
    beside: Mutex<Vec<LogEntry>>,
    devices: Mutex<HashMap<String, DeviceCertificate>>,
    page: usize,
    uses: AtomicU64,
    asked: Mutex<Vec<u64>>,
    /// Run once a question was answered, before the answer goes back.
    after_query: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Answers `done` and keeps nothing it is given.
    keeps_nothing: std::sync::atomic::AtomicBool,
    /// Serves all it keeps beside its log at every question, whatever it
    /// was asked to leave out, and says there are more.
    repeats_beside: std::sync::atomic::AtomicBool,
    /// Says more beside its log follow, and serves none of them.
    cuts_beside: std::sync::atomic::AtomicBool,
    /// Keeps only the first entry it is given after each question.
    keeps_first: std::sync::atomic::AtomicBool,
    kept_since_query: std::sync::atomic::AtomicBool,
    /// Refuses every `extend_log` so once it took this many more.
    refuses_after: Mutex<Option<(usize, Refusal)>>,
    /// Refuses every `extend_log` so.
    refuses_extend: Mutex<Option<Refusal>>,
    /// Refuses every `keep_superseded` so.
    refuses_keep: Mutex<Option<Refusal>>,
    /// Is not reached at all.
    unreachable: std::sync::atomic::AtomicBool,
    changes: Mutex<Vec<Asked>>,
}

impl LogHost {
    /// A host of `organization` with `log`, serving pages of at most `page`
    /// entries.
    pub(super) fn new(organization: &OrgId, log: &[LogEntry], page: usize) -> Self {
        Self(Arc::new(Hosted {
            organization: organization.clone(),
            log: Mutex::new(log.to_vec()),
            beside: Mutex::default(),
            devices: Mutex::default(),
            page,
            uses: AtomicU64::new(0),
            asked: Mutex::default(),
            after_query: Mutex::default(),
            keeps_nothing: std::sync::atomic::AtomicBool::new(false),
            repeats_beside: std::sync::atomic::AtomicBool::new(false),
            cuts_beside: std::sync::atomic::AtomicBool::new(false),
            keeps_first: std::sync::atomic::AtomicBool::new(false),
            kept_since_query: std::sync::atomic::AtomicBool::new(false),
            refuses_after: Mutex::default(),
            refuses_extend: Mutex::default(),
            refuses_keep: Mutex::default(),
            unreachable: std::sync::atomic::AtomicBool::new(false),
            changes: Mutex::default(),
        }))
    }

    /// The host put back from a copy that holds `log`, and nothing beside it.
    pub(super) fn put_back(&self, log: &[LogEntry]) {
        *self.0.log.lock().unwrap() = log.to_vec();
        self.0.beside.lock().unwrap().clear();
    }

    pub(super) fn log(&self) -> Vec<LogEntry> {
        self.0.log.lock().unwrap().clone()
    }

    pub(super) fn beside(&self) -> Vec<LogEntry> {
        self.0.beside.lock().unwrap().clone()
    }

    /// Runs `hook` once the next question was answered, before its answer
    /// goes back: what changes then, the asker does not see in it.
    pub(super) fn after_next_query(&self, hook: impl FnOnce() + Send + 'static) {
        *self.0.after_query.lock().unwrap() = Some(Box::new(hook));
    }

    /// From now on it answers `done` and keeps nothing it is given.
    pub(super) fn keep_nothing(&self) {
        self.0.keeps_nothing.store(true, Ordering::SeqCst);
    }

    /// From now on it keeps only the first entry it is given after each
    /// question, and answers done to the rest.
    pub(super) fn keep_first_only(&self) {
        self.0.keeps_first.store(true, Ordering::SeqCst);
    }

    /// It takes `kept` more `extend_log`s, then refuses every one with
    /// `refusal`.
    pub(super) fn refuse_extend_after(&self, kept: usize, refusal: Refusal) {
        *self.0.refuses_after.lock().unwrap() = Some((kept, refusal));
    }

    /// From now on it says more beside its log follow, and serves none.
    pub(super) fn cut_beside(&self) {
        self.0.cuts_beside.store(true, Ordering::SeqCst);
    }

    /// From now on it serves all it keeps beside its log at every question.
    pub(super) fn repeat_beside(&self) {
        self.0.repeats_beside.store(true, Ordering::SeqCst);
    }

    /// From now on it refuses every `extend_log` with `refusal`.
    pub(super) fn refuse_extend(&self, refusal: Refusal) {
        *self.0.refuses_extend.lock().unwrap() = Some(refusal);
    }

    /// From now on it refuses every `keep_superseded` with `refusal`.
    pub(super) fn refuse_keep(&self, refusal: Refusal) {
        *self.0.refuses_keep.lock().unwrap() = Some(refusal);
    }

    /// From now on it keeps what it is given beside its log again.
    pub(super) fn keep_again(&self) {
        *self.0.refuses_keep.lock().unwrap() = None;
    }

    /// From now on it is not reached at all.
    pub(super) fn go_away(&self) {
        self.0.unreachable.store(true, Ordering::SeqCst);
    }

    /// Keeps `entries` beside its log, as apps gave them.
    pub(super) fn keep(&self, entries: &[LogEntry]) {
        self.0
            .beside
            .lock()
            .unwrap()
            .extend(entries.iter().cloned());
    }

    /// Serves `device` beside the entry that let its person in.
    pub(super) fn certify(&self, device: DeviceCertificate) {
        let principal = device.statement.principal.as_str().to_owned();
        self.0.devices.lock().unwrap().insert(principal, device);
    }

    /// Where each `members` question asked to go on from, since last asked.
    pub(super) fn asked_after(&self) -> Vec<u64> {
        std::mem::take(&mut *self.0.asked.lock().unwrap())
    }

    /// The changes it was asked for, since last asked.
    pub(super) fn changes(&self) -> Vec<Asked> {
        std::mem::take(&mut *self.0.changes.lock().unwrap())
    }

    fn head(&self, log: &[LogEntry]) -> LogHead {
        log.last().map_or(LogHead::START, |entry| LogHead {
            seq: entry.statement.seq,
            hash: entry.hash(&self.0.organization).unwrap(),
        })
    }

    fn opened(&self, host: &TeamHost, sign: Signer<'_>) -> Option<Vec<u8>> {
        sign(&[host.organization_id.len() as u8; 32]).unwrap();
        open(self.0.uses.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// As `members_page` and `with_device`: the log after `after`, then what
    /// is kept beside it once the rest of the log fits.
    fn members(&self, after: u64, superseded_after: u64, limit: usize) -> Value {
        self.0.kept_since_query.store(false, Ordering::SeqCst);
        let limit = self.0.page.min(limit).max(1);
        let log = self.0.log.lock().unwrap();
        let rest: Vec<_> = log
            .iter()
            .filter(|entry| entry.statement.seq > after)
            .cloned()
            .collect();
        let entries: Vec<_> = rest.iter().take(limit).cloned().collect();
        let beside = self.0.beside.lock().unwrap();
        let skip = match self.0.repeats_beside.load(Ordering::SeqCst) {
            true => 0,
            false => usize::try_from(superseded_after).unwrap_or(usize::MAX),
        };
        let waiting: Vec<_> = beside.iter().skip(skip).cloned().collect();
        let room = limit - entries.len();
        let cuts = self.0.cuts_beside.load(Ordering::SeqCst);
        let kept: Vec<_> = match rest.len() <= limit && !cuts {
            true => waiting.iter().take(room).cloned().collect(),
            false => Vec::new(),
        };
        // One that serves its beside entries again says there are more too.
        let more = rest.len() > limit
            || kept.len() < waiting.len()
            || cuts
            || self.0.repeats_beside.load(Ordering::SeqCst);
        let mut served = page_of(&entries, more);
        let devices = self.0.devices.lock().unwrap();
        for (index, entry) in entries.iter().enumerate() {
            if let Change::Member { member, .. } = &entry.statement.change {
                if let Some(device) = devices.get(member.principal.as_str()) {
                    served["document"]["with"]["entries"][index]["device"] =
                        serde_json::to_value(device).unwrap();
                }
            }
        }
        served["document"]["with"]["superseded"] = kept
            .iter()
            .map(|entry| json!({ "entry": entry }))
            .collect::<Vec<_>>()
            .into();
        served
    }

    /// As `extend_log`: the log's next entry is taken; one it holds is done.
    fn extend(&self, entry: LogEntry, device: Option<DeviceCertificate>) -> Result<(), Refusal> {
        if let Some(refusal) = self.0.refuses_extend.lock().unwrap().clone() {
            return Err(refusal);
        }
        if let Some((left, refusal)) = self.0.refuses_after.lock().unwrap().as_mut() {
            match *left {
                0 => return Err(refusal.clone()),
                _ => *left -= 1,
            }
        }
        if self.0.keeps_nothing.load(Ordering::SeqCst) {
            return Ok(());
        }
        if self.0.keeps_first.load(Ordering::SeqCst)
            && self.0.kept_since_query.swap(true, Ordering::SeqCst)
        {
            return Ok(());
        }
        let organization = &self.0.organization;
        let mut log = self.0.log.lock().unwrap();
        let seq = entry.statement.seq;
        let held = log
            .iter()
            .find(|there| there.statement.seq == seq)
            .map(|there| there.hash(organization) == entry.hash(organization));
        match held {
            Some(true) => return Ok(()),
            Some(false) => return Err(Refusal::LogConflict(self.head(&log))),
            None => {}
        }
        let head = self.head(&log);
        if seq > head.seq + 1 {
            return Err(Refusal::LogOutOfOrder { seq: head.seq });
        }
        if entry.statement.prev != head.hash {
            return Err(Refusal::LogConflict(head));
        }
        if let (Some(device), Change::Member { .. }) = (device, &entry.statement.change) {
            let principal = device.statement.principal.as_str().to_owned();
            self.0.devices.lock().unwrap().insert(principal, device);
        }
        log.push(entry);
        Ok(())
    }

    /// As `keep_superseded`: kept beside the log once, unless the log has it.
    fn keep_beside(&self, entry: LogEntry) {
        if self.0.keeps_nothing.load(Ordering::SeqCst) {
            return;
        }
        let organization = &self.0.organization;
        let hash = entry.hash(organization);
        let log = self.0.log.lock().unwrap();
        let mut beside = self.0.beside.lock().unwrap();
        let held = log
            .iter()
            .chain(beside.iter())
            .any(|there| there.hash(organization) == hash);
        if !held {
            beside.push(entry);
        }
    }
}

impl Calls for LogHost {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called {
        if self.0.unreachable.load(Ordering::SeqCst) {
            return Called {
                opened: None,
                ended: Err(HubClientError::Unreachable("gone".into())),
            };
        }
        let opened = self.opened(host, sign);
        let asked: ToHost<Query> = serde_json::from_slice(query).unwrap();
        let ToHost::Query {
            document:
                Query::Members {
                    after,
                    superseded_after,
                    limit,
                },
            ..
        } = asked
        else {
            panic!("not a members query")
        };
        self.0.asked.lock().unwrap().push(after);
        let answer = frame(self.members(after, superseded_after, limit));
        let hook = self.0.after_query.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        Called {
            opened,
            ended: Ok(answer),
        }
    }

    fn command(
        &self,
        host: &TeamHost,
        _: &str,
        sign: Signer<'_>,
        command: &[u8],
        _: &[u8],
    ) -> Called {
        if self.0.unreachable.load(Ordering::SeqCst) {
            return Called {
                opened: None,
                ended: Err(HubClientError::Unreachable("gone".into())),
            };
        }
        let opened = self.opened(host, sign);
        let asked: ToHost<Command> = serde_json::from_slice(command).unwrap();
        let ToHost::Command { document, .. } = asked else {
            panic!("not a command")
        };
        let answered = match document {
            Command::ExtendLog {
                entry,
                device_certificate,
            } => {
                let seq = entry.statement.seq;
                self.0.changes.lock().unwrap().push(Asked::Extend(seq));
                self.extend(*entry, device_certificate.map(|device| *device))
            }
            Command::KeepSuperseded { entry } => {
                let seq = entry.statement.seq;
                self.0.changes.lock().unwrap().push(Asked::KeepBeside(seq));
                match self.0.refuses_keep.lock().unwrap().clone() {
                    Some(refusal) => Err(refusal),
                    None => {
                        self.keep_beside(*entry);
                        Ok(())
                    }
                }
            }
            other => panic!("not a change of the log: {other:?}"),
        };
        let ended = match answered {
            Ok(()) => Ok(frame(
                json!({ "frame": "reply", "document": { "reply": "done" } }),
            )),
            Err(refusal) => Err(HubClientError::Refused(frame(json!({
                "frame": "refused",
                "document": serde_json::to_value(refusal).unwrap(),
            })))),
        };
        Called { opened, ended }
    }

    fn watch(&self, _: &TeamHost, _: Signer<'_>, _: &[u8]) -> Called<Box<dyn Watching>> {
        panic!("no watch")
    }
}
