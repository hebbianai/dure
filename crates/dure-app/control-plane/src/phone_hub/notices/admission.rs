use crate::backend_log::event::{FileStep, OwnFile};
use crate::backend_log::record_file_failed;
use crate::private_record;
use dure_phone_hub::notice::{HUB_PACE, SenderBudgets};
use dure_team::ask::Question;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The hub's count of today's notices, beside the backend's own state.
pub(crate) const DAY_FILE: &str = "phone-hub-notices.json";
/// The notices a hub admits in one UTC day.
pub(crate) const DAY_LIMIT: u32 = 100;
const SUMMARY_INTERVAL: Duration = Duration::from_secs(10 * 60);
const DAY_VERSION: u16 = 1;
const MAX_DAY_FILE_BYTES: u64 = 1024;

pub(super) struct Admission {
    pub(super) senders: SenderBudgets,
    hub: SenderBudgets,
    pub(super) day: Day,
}

/// The hub's day: today's UTC date and how many notices it admitted.
pub(super) struct Day {
    path: PathBuf,
    date: String,
    /// An unreadable day admits neither individual alerts nor summaries.
    count: Option<u32>,
    /// By the relay's sender key (`server:<name>`). Only admitted relays
    /// add a name, so at most 70 names are kept, with no eviction.
    by_server: HashMap<String, u32>,
    summary: Option<SummaryWindow>,
}

/// Only the monotonic deadline gates alerts. The wall time is for receipts.
struct SummaryWindow {
    due: Instant,
    at: SystemTime,
    pending: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) count: u32,
    at: SystemTime,
    /// None when this notice itself raises the summary.
    pub(super) pending_until: Option<Instant>,
}

impl Summary {
    pub(super) fn json(self) -> Value {
        json!({
            "count": self.count,
            "atMs": chrono::DateTime::<chrono::Utc>::from(self.at).timestamp_millis(),
            "pending": self.pending_until.is_some(),
        })
    }

    pub(super) fn text(self) -> String {
        match self.count {
            1 => "1 new message in Work".into(),
            n => format!("{n} new messages in Work"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DayRecord {
    version: u16,
    /// The UTC date, as `YYYY-MM-DD`.
    date: String,
    count: u32,
}

/// Why a notice was not admitted.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// Some budget is spent: try again after this long.
    RateLimited(Duration),
    /// The day's count could not be kept, so nothing is admitted.
    Unavailable,
}

/// What a notice leaves of this computer's limits when it alerts: the share
/// kept for questions (#3229). An agent that waits on the person's decision
/// costs them more than one more alert, so only a notice that asks spends
/// it. The limits themselves stay what they are for all notices together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reserve {
    /// Of the notices at once ([`HUB_PACE`]).
    pub(crate) pace: u32,
    /// Of the day's ([`DAY_LIMIT`]).
    pub(crate) day: u32,
    /// For a relay, how many of this server's notices may have gone
    /// through today, counting commands and agents together.
    server_limit: Option<u32>,
}

impl Reserve {
    /// What every notice that asks nothing leaves.
    pub(crate) const FOR_QUESTIONS: Self = Self {
        pace: 1,
        day: 10,
        server_limit: None,
    };
    /// What a notice relayed from a server leaves: the questions' share, and
    /// more of the day for this computer's own notices, which no server may
    /// use up (#1297).
    pub(crate) const FOR_THIS_COMPUTER: Self = Self {
        pace: 1,
        day: 30,
        server_limit: Some(Self::PER_SERVER),
    };
    const PER_SERVER: u32 = 35;
    /// A command leaves the last ten of its server's share for agents.
    pub(super) const FOR_SERVER_AGENTS: Self = Self {
        server_limit: Some(Self::PER_SERVER - 10),
        ..Self::FOR_THIS_COMPUTER
    };
    /// A question leaves nothing.
    const NONE: Self = Self {
        pace: 0,
        day: 0,
        server_limit: None,
    };

    /// What a notice leaves, by what it asks the person.
    pub(super) fn left_by(ask: Option<&Question>) -> Self {
        match ask {
            Some(_) => Self::NONE,
            None => Self::FOR_QUESTIONS,
        }
    }
}

// A share: every other notice still has some of each limit.
const _: () =
    assert!(Reserve::FOR_QUESTIONS.pace < HUB_PACE.burst && Reserve::FOR_QUESTIONS.day < DAY_LIMIT);
const _: () = assert!(
    Reserve::FOR_THIS_COMPUTER.pace == Reserve::FOR_QUESTIONS.pace
        && Reserve::FOR_THIS_COMPUTER.day > Reserve::FOR_QUESTIONS.day
        && Reserve::FOR_THIS_COMPUTER.day < DAY_LIMIT
);

/// Which of this computer's limits held back a kept notice's alert, and
/// what the notice left of it. Every sender on the computer shares them.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ComputerLimit {
    /// Its notices at once ([`HUB_PACE`]) are spent for this long.
    Pace(Duration, Reserve),
    /// Its notices of this UTC day ([`DAY_LIMIT`]) are spent for this long.
    Day(Duration, Reserve, Option<Summary>),
    /// The day's count could not be kept.
    Unavailable,
}

impl ComputerLimit {
    /// What the answer says of it (`computerLimit`), so the agent knows
    /// whether alerts come back in seconds or tomorrow: none when the day's
    /// count could not be kept. `most` is what a notice of its kind may
    /// spend, and `forQuestions` the rest, which only a question may.
    pub(super) fn json(&self) -> Value {
        let (limit, whole, kept, wait) = match self {
            Self::Pace(wait, left) => ("pace", HUB_PACE.burst, left.pace, wait),
            Self::Day(wait, left, _) => ("day", DAY_LIMIT, left.day, wait),
            Self::Unavailable => return Value::Null,
        };
        let mut held = json!({ "limit": limit, "most": whole - kept, "againInMs": millis(*wait) });
        if kept > 0 {
            held["forQuestions"] = json!(kept);
        }
        held
    }
}

pub(super) fn open(home: &Path, wall: SystemTime) -> Admission {
    Admission {
        senders: SenderBudgets::default(),
        hub: SenderBudgets::new(HUB_PACE),
        day: Day::open(home.join(DAY_FILE), wall),
    }
}

impl Admission {
    #[cfg(test)]
    pub(super) fn refill_pace(&mut self) {
        self.senders = SenderBudgets::default();
        self.hub = SenderBudgets::new(HUB_PACE);
    }

    /// How long this computer's pace and its day each hold a notice that
    /// leaves `left` of them: zero for one that takes it now. Nothing is
    /// charged.
    fn computer_wait(
        &mut self,
        now: Instant,
        wall: SystemTime,
        left: Reserve,
    ) -> (Duration, Duration) {
        (
            self.hub.wait_leaving("hub", now, left.pace),
            self.day.wait(wall, left.day),
        )
    }

    /// A full day bundles kept messages independently of the burst bucket.
    /// Otherwise charge both budgets together or neither. A muted agent's
    /// question alerts nobody, so it leaves the questions' share like a
    /// notice that asks nothing.
    pub(super) fn admit_computer(
        &mut self,
        now: Instant,
        wall: SystemTime,
        muted: bool,
        left: Reserve,
    ) -> Result<(), ComputerLimit> {
        let left = if muted { Reserve::FOR_QUESTIONS } else { left };
        let (pace, day) = self.computer_wait(now, wall, left);
        if !day.is_zero() {
            // A muted agent must neither start a window for other agents
            // nor add to a summary that will be shown under another name.
            let summary = (!muted && self.day.count.is_some()).then(|| self.day.bundle(now, wall));
            return Err(ComputerLimit::Day(day, left, summary));
        }
        if !pace.is_zero() {
            return Err(ComputerLimit::Pace(pace, left));
        }
        self.day.charge().map_err(|()| ComputerLimit::Unavailable)?;
        let _ = self.hub.spend("hub", now);
        Ok(())
    }

    /// A notice that is not kept carries no question: a command's, a
    /// limit's, or one relayed from a server, whose question this computer
    /// cannot tell from its other notices. Each leaves `left`: at least the
    /// questions' share, like a kept one that asks nothing.
    pub(super) fn admit(
        &mut self,
        key: &str,
        now: Instant,
        wall: SystemTime,
        left: Reserve,
    ) -> Result<(), Refused> {
        let (pace, day) = self.computer_wait(now, wall, left);
        let mut wait = self.senders.wait(key, now).max(pace).max(day);
        if let Some(limit) = left.server_limit
            && self
                .day
                .by_server
                .get(key)
                .is_some_and(|&used| used >= limit)
        {
            wait = wait.max(until_tomorrow(wall));
        }
        if !wait.is_zero() {
            return Err(Refused::RateLimited(wait));
        }
        self.day.charge().map_err(|()| Refused::Unavailable)?;
        if left.server_limit.is_some() {
            *self.day.by_server.entry(key.to_owned()).or_default() += 1;
        }
        // All waits were zero under this same lock.
        let _ = self.senders.spend(key, now);
        let _ = self.hub.spend("hub", now);
        Ok(())
    }
}

impl Day {
    /// Today's count as the file has it. One that cannot be read counts as a
    /// full day: the next UTC day starts a new one.
    fn open(path: PathBuf, wall: SystemTime) -> Self {
        let today = utc_date(wall);
        let count = match read_day(&path) {
            Ok(Some(record)) if record.date == today => Some(record.count),
            Ok(_) => Some(0),
            Err(()) => None,
        };
        Self {
            path,
            date: today,
            count,
            by_server: HashMap::new(),
            summary: None,
        }
    }

    /// How long until one more notice fits in the day and leaves `kept` of
    /// it.
    fn wait(&mut self, wall: SystemTime, kept: u32) -> Duration {
        let today = utc_date(wall);
        if self.date != today {
            self.date = today;
            self.count = Some(0);
            self.by_server.clear();
            // An earlier day's pending timer can still tell the person.
            // The new day has its own full budget of individual alerts.
            if self
                .summary
                .as_ref()
                .is_some_and(|window| window.pending == 0)
            {
                self.summary = None;
            }
        }
        // Another process of this home may have counted too.
        if let Ok(Some(record)) = read_day(&self.path)
            && record.date == self.date
        {
            self.count = self.count.map(|count| count.max(record.count));
        }
        if self.count.is_some_and(|count| count < DAY_LIMIT - kept) {
            return Duration::ZERO;
        }
        until_tomorrow(wall)
    }

    /// Count one more notice, written before it is admitted.
    fn charge(&mut self) -> Result<(), ()> {
        let record = DayRecord {
            version: DAY_VERSION,
            date: self.date.clone(),
            count: self.count.ok_or(())? + 1,
        };
        private_record::write(&self.path, &record).map_err(|error| {
            record_file_failed(OwnFile::NoticeCount, FileStep::Write, &error);
        })?;
        self.count = Some(record.count);
        Ok(())
    }

    /// A notice arriving at the deadline can win the race with the timer.
    /// Both take the count under the admission lock, including this notice.
    fn bundle(&mut self, now: Instant, wall: SystemTime) -> Summary {
        if let Some(window) = &mut self.summary {
            window.pending = window.pending.saturating_add(1);
            if now < window.due {
                return Summary {
                    count: window.pending,
                    at: window.at,
                    pending_until: Some(window.due),
                };
            }
        }
        self.start_summary(now, wall)
    }

    fn start_summary(&mut self, now: Instant, wall: SystemTime) -> Summary {
        let previous = self.summary.replace(SummaryWindow {
            due: now + SUMMARY_INTERVAL,
            at: wall + SUMMARY_INTERVAL,
            pending: 0,
        });
        Summary {
            count: previous.map_or(1, |window| window.pending),
            at: wall,
            pending_until: None,
        }
    }

    pub(super) fn flush(
        &mut self,
        due: Instant,
        now: Instant,
        wall: SystemTime,
    ) -> Option<Summary> {
        let window = self.summary.as_ref()?;
        (window.due == due && now >= due && window.pending > 0)
            .then(|| self.start_summary(now, wall))
    }
}

/// The day's record, none when there is no file, and `Err` when one cannot
/// be read.
fn read_day(path: &Path) -> Result<Option<DayRecord>, ()> {
    let Some(bytes) = private_record::read_bounded(path, MAX_DAY_FILE_BYTES).map_err(|_| ())?
    else {
        return Ok(None);
    };
    match serde_json::from_slice::<DayRecord>(&bytes) {
        Ok(record) if record.version == DAY_VERSION => Ok(Some(record)),
        _ => Err(()),
    }
}

fn utc_date(wall: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(wall)
        .date_naive()
        .to_string()
}

fn until_tomorrow(wall: SystemTime) -> Duration {
    let now = chrono::DateTime::<chrono::Utc>::from(wall);
    let tomorrow = now
        .date_naive()
        .succ_opt()
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .map(|midnight| midnight.and_utc());
    tomorrow
        .and_then(|tomorrow| (tomorrow - now).to_std().ok())
        .unwrap_or(Duration::from_secs(24 * 60 * 60))
        .max(Duration::from_millis(1))
}

/// A wait as an answer gives it: whole milliseconds, at least one.
pub(super) fn millis(wait: Duration) -> u64 {
    u64::try_from(wait.as_millis().max(1)).unwrap_or(u64::MAX)
}

#[cfg(test)]
pub(super) fn day_file(home: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(home.join(DAY_FILE)).unwrap()).unwrap()
}
