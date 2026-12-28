//! The backend takes `dure notify` (#1246 S3 PR 7c, #1297): it admits a
//! notice, names its sender, tells the person's subscribed apps and hands the
//! paired phones a `message` alert. Design: #1246 comment 7657441771.
//!
//! - **On in every build** (PR 10): `phone_hub.status` lists [`FEATURE`].
//!   A backend from before it answers each operation as unsupported.
//! - **Admission** charges the sender's budget, the hub's pace and the hub's
//!   day together or not at all. The day's count is the only thing written: a
//!   number and the UTC date, beside the backend's own state ([`DAY_FILE`]),
//!   before the notice is admitted. A restart refills the buckets, not the
//!   day. A share of the hub's pace and day is kept for an agent's questions
//!   ([`Reserve`], #3229): every other notice leaves it. A notice relayed
//!   from a server leaves more of the day, for this computer's own (#1297).
//!   Each server has its own share in memory, reset on restart (#3936).
//! - **The sender** is what the backend resolves from the caller's claim. Any
//!   process of this user may claim any sender, so a sender grants nothing:
//!   the hub's bound holds for all of them together, but for an agent's
//!   answer to the person (below). Its sender's budget and the person's
//!   messages bound that, and any process of this user can write as the
//!   person too. The server a relayed notice names is its caller's claim in
//!   the same way: any process of this user may hand words on under any
//!   name, so the name grants nothing either, and the same bounds hold.
//! - **Nothing else of a notice touches the disk.** Its text lives in the
//!   feed's queues and, for the phones, in the hub's [`NoticeStore`].
//! - **It needs no hosted home.** A backend that hosts no hub, such as a
//!   server's, admits, feeds and takes receipts the same way; only the phone
//!   part needs the hub.
//! - **An agent's notice is kept** (#2651): as its message in its direct
//!   conversation with the person, in the personal workspace of the backend
//!   that runs it, which every backend hosts. Only the sender's own budget
//!   can stop that; this computer's pace and day, alerts turned off or a
//!   muted agent only hold back the alert, and the answer says which limit
//!   held it and for how long. Past the day limit, a summary of kept
//!   messages can alert once every ten minutes. A restart forgets the
//!   summary window, like the pace bucket, leaving the v1 day intact.
//!   An answer to the person's own message alerts
//!   whatever this computer's pace and day stand at, and spends neither
//!   (#3151): they asked, and wait for it. A server's answer relayed for the
//!   phones is not marked so, and this computer charges it as any relay. It
//!   may be as long as a message, and what alerts and the feed carry is its
//!   beginning, with what looks like a secret taken out. A command's notice
//!   is shown as before and not kept.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use dure_app::{AgentIdV1, DomainStore, WorkspaceIdV1};
use dure_backend_client::local_stream::LocalStream;
use dure_hub_protocol::notice::{
    HubNoticeAnswer, LimitFacts, MAX_NOTICE_CODE_POINTS, NoticeTextRefusal, check_kept_notice_text,
    check_notice_text, check_server_name, is_notice_id,
};
use dure_hub_protocol::push::{PushId, PushKind};
use dure_phone_hub::alerts::{AgentFacts, Alert, Occasion, Subject};
use dure_phone_hub::notice::{HUB_PACE, KEPT_FOR, NoticeStore, Pace, SenderBudgets};
use dure_team::ask::Question;
use dure_team::conversation::{MAX_BODY_BYTES, beginning};
use dure_team::decision::check_project;
use dure_team::file::MAX_ATTACHMENTS;
use dure_team::host::RECENT_TEXT_CHARACTERS;
use dure_team::id::AttachmentId;
use dure_team::redact::redact;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, mpsc, watch};

use super::held_pushes::{DesktopReads, PHONE_WAIT, unread_after};
use super::notice_record::NoticeRecord;
use super::personal_direct::{Keeping, KeptAt, keep_notice};
use super::{Alerting, PhoneHubService};
use crate::agent_conversation_api::{serve_subscription, write_subscription_event};
use crate::backend_log::event::{
    AlertUnsent, FileStep, OwnFile, notice_slow, phone_alert_not_sent,
};
use crate::backend_log::{self, record_file_failed};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::team::Said;
use crate::{BackendDispatchError, BackendRequest, ServiceState, private_record};

pub(crate) const NOTIFY: &str = "phone_hub.notify";
pub(crate) const RECEIPT: &str = "phone_hub.notice_receipt";
pub(crate) const SUBSCRIBE_OPERATION: &str = "phone_hub.notices.subscribe";
/// The request operations; the subscription is served on its own connection.
pub(crate) const OPERATIONS: [&str; 2] = [NOTIFY, RECEIPT];

/// What `phone_hub.status` lists while this backend takes notices.
pub(crate) const FEATURE: &str = "notices.v1";

const TOPIC: &str = "phone_hub.notices";
/// A notice's text is at most this long before its code points are counted.
const MAX_TEXT_BYTES: usize = 1_120;
const MAX_SUBSCRIBERS: usize = 8;
/// The notices a subscriber may fall behind; past them it is sent none and
/// not waited for.
const QUEUE: usize = 8;
/// An alert of the answer to what the person typed at an agent (#3242). An
/// app that knows it shows none while the person looks at that agent.
const ANSWER_NOTICE_PREFIX: &str = "t.";
/// The answers of one agent that alert: as many as a person asks for in a
/// busy hour, then one every 20 minutes, should something else be asking.
const ANSWER_PACE: Pace = Pace {
    burst: 30,
    refill: Duration::from_secs(20 * 60),
    hourly: 30,
};
/// How long a notice waits for the apps it told.
const RECEIPT_WAIT: Duration = Duration::from_secs(3);
/// Total backend time budget for a kept agent notice before cutting the
/// desktop-receipt wait short, leaving margin inside the CLI's 10 s
/// transport wait so a kept message never returns as a timeout error (#3042).
const NOTICE_RESPONSE_BUDGET: Duration = Duration::from_secs(7);
/// Agent notices taking at least this long log their per-step timings (#3042).
const SLOW_NOTICE_LOG_MS: u64 = 1_000;

/// The hub's count of today's notices, beside the backend's own state.
pub(crate) const DAY_FILE: &str = "phone-hub-notices.json";
/// The notices a hub admits in one UTC day.
pub(crate) const DAY_LIMIT: u32 = 100;
const SUMMARY_INTERVAL: Duration = Duration::from_secs(10 * 60);
const DAY_VERSION: u16 = 1;
const MAX_DAY_FILE_BYTES: u64 = 1024;

/// The reasons an app may give for a notice it did not show, as today's
/// desktop words them. Any other reads as `dispatch-failed`.
const DESKTOP_REASONS: [&str; 10] = [
    "permission-denied",
    "permission-not-requested",
    "no_agent",
    "dispatched_worker",
    "managed_agent",
    "muted",
    "rate_limited",
    "visible",
    "throttled",
    "dispatch-failed",
];

/// Whether this build takes notices: every build does (#1246 S3 PR 10).
pub(crate) fn offered() -> bool {
    // Tests turn them on by hand.
    !cfg!(test)
}

/// Everything the backend keeps of notices, in memory but for the day's count.
pub(crate) struct Notices {
    on: bool,
    /// The answers already alerted, across restarts.
    pub(crate) record: NoticeRecord,
    /// The limit notices sent, across restarts.
    pub(super) limits: NoticeRecord,
    /// How often each agent's answers alert. Apart from what the agent may
    /// send itself.
    answers: Mutex<SenderBudgets>,
    admission: Arc<Mutex<Admission>>,
    feed: Mutex<Feed>,
    /// What a paired phone reads by the id its alert named.
    pub(super) store: Arc<NoticeStore>,
    /// The relayed notices answered lately: an agent's by its server and
    /// its id, a command's by its id alone.
    relayed: Mutex<VecDeque<Relayed>>,
    desktop_reads: Arc<DesktopReads>,
    /// Tests that charge relays without hosting a phone say one would take
    /// them.
    #[cfg(test)]
    phone_takes_relays: std::sync::atomic::AtomicBool,
    /// Tests hold a push for less than [`PHONE_WAIT`].
    #[cfg(test)]
    phone_wait: Mutex<Option<Duration>>,
    /// Tests cap the kept-notice response budget without sleeping seconds.
    #[cfg(test)]
    response_budget: Mutex<Option<Duration>>,
}

struct Admission {
    senders: SenderBudgets,
    hub: SenderBudgets,
    day: Day,
}

/// The hub's day: today's UTC date and how many notices it admitted.
struct Day {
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
struct Summary {
    count: u32,
    at: SystemTime,
    /// None when this notice itself raises the summary.
    pending_until: Option<Instant>,
}

impl Summary {
    fn json(self) -> Value {
        json!({
            "count": self.count,
            "atMs": chrono::DateTime::<chrono::Utc>::from(self.at).timestamp_millis(),
            "pending": self.pending_until.is_some(),
        })
    }

    fn text(self) -> String {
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

#[derive(Default)]
struct Feed {
    subscribers: HashMap<String, mpsc::Sender<FeedEvent>>,
    waits: HashMap<String, ReceiptWait>,
}

/// The apps a notice waits for, and what they answered.
struct ReceiptWait {
    awaiting: HashSet<String>,
    answers: Vec<DesktopReceipt>,
    remaining: watch::Sender<usize>,
}

struct Relayed {
    /// The server an agent's notice is one of. None for a command's.
    server: Option<String>,
    notice: String,
    /// None while it is being sent.
    answer: Option<Value>,
    at: Instant,
}

/// One notice as a subscribed app is told it.
#[derive(Clone)]
pub(crate) struct FeedEvent {
    pub(crate) limit: Option<super::watch::LimitNotice>,
    pub(crate) id: String,
    pub(crate) summary_count: Option<u32>,
    /// Its beginning, as the alert shows it.
    pub(crate) text: String,
    pub(crate) sender: Option<Sender>,
    /// Where it is kept, for an app to open it there.
    pub(crate) kept: Option<KeptAt>,
}

/// Its `Debug` leaves the text out.
impl std::fmt::Debug for FeedEvent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FeedEvent")
            .field("id", &self.id)
            .field("sender", &self.sender)
            .finish_non_exhaustive()
    }
}

/// The agent a notice is from, as this backend's records name it.
#[derive(Clone, Debug)]
pub(crate) struct Sender {
    pub(crate) agent_id: AgentIdV1,
    /// The key the phone lists it under: its id on chat, its bound session
    /// in a terminal.
    pub(crate) key: String,
    /// What the person knows it by ([`super::PhoneHubService::agent_name`]).
    pub(crate) name: String,
    pub(crate) project: Option<String>,
    pub(crate) provider: Option<String>,
    /// Where it runs, which names the project its questions are asked for.
    pub(crate) workspace_id: Option<WorkspaceIdV1>,
}

impl Sender {
    fn json(&self) -> Value {
        let mut agent = json!({ "id": self.agent_id, "name": self.name });
        if let Some(project) = &self.project {
            agent["project"] = json!(project);
        }
        agent
    }

    fn feed_json(&self) -> Value {
        let mut sender = self.json();
        sender["agentId"] = json!(self.agent_id);
        sender["key"] = json!(self.key);
        sender.as_object_mut().map(|fields| fields.remove("id"));
        sender
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NotifyRequest {
    schema_version: u16,
    text: String,
    #[serde(default)]
    sender: Option<CallerAgentClaimV1>,
    #[serde(default)]
    origin: Option<Origin>,
    /// The files an agent's notice carries: ones it uploaded for its
    /// person with `team.personal_upload` (#2651).
    #[serde(default)]
    attachments: Vec<AttachmentId>,
    /// What an agent's notice asks the person, with choices or fields
    /// (#2843): it goes only with a notice that is kept.
    #[serde(default)]
    ask: Option<Question>,
    /// The agent's own message whose files these replace (#4573).
    #[serde(default)]
    replaces: Option<u64>,
    /// The newest decision of the project the agent read (#2846): a
    /// question goes out only once it read every decision the person kept
    /// for its project. 0 for none. An agent that does not say asks as
    /// before.
    #[serde(default)]
    decisions_read: Option<u64>,
    /// Quiet interim progress update (#3568): leaves the request awaiting its
    /// final answer and sends no desktop or phone alert.
    #[serde(default)]
    progress: bool,
}

/// Its `Debug` leaves the text out, and what it asks.
impl std::fmt::Debug for NotifyRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NotifyRequest")
            .field("schema_version", &self.schema_version)
            .field("sender", &self.sender)
            .field("origin", &self.origin)
            .field("attachments", &self.attachments.len())
            .field("asks", &self.ask.is_some())
            .field("replaces", &self.replaces)
            .field("decisions_read", &self.decisions_read)
            .field("progress", &self.progress)
            .finish_non_exhaustive()
    }
}

/// Where a relayed notice came from, as the relaying app says.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Origin {
    /// The app's name for the server. Caller text.
    server: String,
    /// The server's id of the notice.
    notice: String,
    /// The sender's phone key, when the sender is an agent there.
    #[serde(default)]
    key: Option<String>,
    /// The source feed's limit count, when the notice covers a group.
    #[serde(default)]
    limit_count: Option<u16>,
    /// What a limit notice's text says, for the phone's own words. Any this
    /// build can't read leave the text alone.
    #[serde(
        default,
        deserialize_with = "dure_hub_protocol::notice::readable_limit_facts"
    )]
    limit_facts: Option<LimitFacts>,
    /// This computer's phones that have the notice from that server's own
    /// phone hub, by device id (#2247). None is sent it again.
    #[serde(default)]
    told_by_host: Vec<String>,
}

/// Its `Debug` leaves the server's name out: it is caller text.
impl std::fmt::Debug for Origin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Origin")
            .field("notice", &self.notice)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptRequest {
    schema_version: u16,
    notice: String,
    subscriber: String,
    desktop: DesktopReceipt,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeRequest {
    schema_version: u16,
}

/// What an app did with a notice, in a closed set.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DesktopReceipt {
    status: String,
    #[serde(default)]
    reason: Option<String>,
}

impl DesktopReceipt {
    fn not_sent(reason: &str) -> Self {
        Self {
            status: "not_sent".into(),
            reason: Some(reason.into()),
        }
    }

    /// An app was told and has not said what it did with the notice: it may
    /// have shown it, or may still.
    fn unconfirmed() -> Self {
        Self {
            status: "unconfirmed".into(),
            reason: Some("no_answer".into()),
        }
    }

    /// The receipt as the backend repeats it: a status or reason outside
    /// today's set is a failed dispatch.
    fn closed(self) -> Self {
        let failed = || Self {
            status: "failed".into(),
            reason: Some("dispatch-failed".into()),
        };
        match self.status.as_str() {
            "shown" | "disabled" if self.reason.is_none() => self,
            "permission_denied" | "failed" | "not_sent"
                if self
                    .reason
                    .as_deref()
                    .is_some_and(|reason| DESKTOP_REASONS.contains(&reason)) =>
            {
                self
            }
            _ => failed(),
        }
    }

    fn json(&self) -> Value {
        let mut receipt = json!({ "status": self.status });
        if let Some(reason) = &self.reason {
            receipt["reason"] = json!(reason);
        }
        receipt
    }
}

/// What became of the phone part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PhonePart {
    Queued,
    NotSent(&'static str),
}

impl PhonePart {
    fn json(&self) -> Value {
        match self {
            Self::Queued => json!({ "status": "queued" }),
            Self::NotSent(reason) => json!({ "status": "not_sent", "reason": reason }),
        }
    }
}

/// Why a notice was not admitted.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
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
    const FOR_SERVER_AGENTS: Self = Self {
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
    fn left_by(ask: Option<&Question>) -> Self {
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
enum ComputerLimit {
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
    fn json(&self) -> Value {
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

impl Notices {
    pub(crate) fn new(dure_home: &Path, on: bool) -> Self {
        Self {
            on,
            record: NoticeRecord::answers(dure_home),
            limits: NoticeRecord::limits(dure_home),
            answers: Mutex::new(SenderBudgets::new(ANSWER_PACE)),
            admission: Arc::new(Mutex::new(Admission {
                senders: SenderBudgets::default(),
                hub: SenderBudgets::new(HUB_PACE),
                day: Day::open(dure_home.join(DAY_FILE), SystemTime::now()),
            })),
            feed: Mutex::new(Feed::default()),
            store: Arc::new(NoticeStore::default()),
            relayed: Mutex::new(VecDeque::new()),
            desktop_reads: Arc::default(),
            #[cfg(test)]
            phone_takes_relays: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            phone_wait: Mutex::new(None),
            #[cfg(test)]
            response_budget: Mutex::new(None),
        }
    }

    pub(crate) fn on(&self) -> bool {
        self.on
    }

    /// Have relays charged as though a phone would take them.
    #[cfg(test)]
    pub(crate) fn let_a_phone_take_relays(&self) {
        self.phone_takes_relays
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn hold_phones_for(&self, wait: Duration) {
        *self
            .phone_wait
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(wait);
    }

    /// Holds a push of message `seq` of `conversation` as one of an agent's
    /// message a desktop was told of: whether it is unread once the wait is
    /// over.
    #[cfg(test)]
    pub(crate) async fn hold_a_push(
        &self,
        conversation: &dure_team::id::ResourceId,
        seq: u64,
    ) -> bool {
        let reads = Arc::clone(&self.desktop_reads);
        unread_after(reads, conversation.clone(), seq, self.phone_wait()).await
    }

    fn phone_wait(&self) -> Duration {
        #[cfg(test)]
        if let Some(wait) = *self
            .phone_wait
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            return wait;
        }
        PHONE_WAIT
    }

    #[cfg(test)]
    pub(crate) fn cap_response_budget(&self, budget: Duration) {
        *self
            .response_budget
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(budget);
    }

    fn response_budget(&self) -> Duration {
        #[cfg(test)]
        if let Some(budget) = *self
            .response_budget
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            return budget;
        }
        NOTICE_RESPONSE_BUDGET
    }

    /// The person read `conversation` through `seq` on a desktop: a push of
    /// it held back up to there is not sent.
    pub(super) fn read_on_desktop(&self, conversation: &dure_team::id::ResourceId, seq: u64) {
        self.desktop_reads.read(conversation, seq);
    }

    fn feed(&self) -> MutexGuard<'_, Feed> {
        self.feed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Charge one notice from `key` to every budget at once, or to none.
    async fn admit(
        &self,
        key: String,
        now: Instant,
        wall: SystemTime,
        left: Reserve,
    ) -> Result<(), Refused> {
        let admission = Arc::clone(&self.admission);
        tokio::task::spawn_blocking(move || {
            let mut admission = admission.lock().unwrap_or_else(PoisonError::into_inner);
            admission.admit(&key, now, wall, left)
        })
        .await
        .unwrap_or(Err(Refused::Unavailable))
    }

    /// How long the sender must wait before its own budget takes another
    /// notice: zero when it takes one now. Nothing is charged.
    pub(crate) fn sender_wait(&self, key: &str, now: Instant) -> Duration {
        let mut admission = self
            .admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        admission.senders.wait(key, now)
    }

    /// Charge the sender's own budget alone, for an agent's notice that was
    /// kept.
    pub(super) fn spend_sender(&self, key: &str, now: Instant) {
        let mut admission = self
            .admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _ = admission.senders.spend(key, now);
    }

    /// Charge this computer's pace and day: what a kept notice's alert
    /// takes, leaving `left` of them.
    async fn admit_computer(&self, muted: bool, left: Reserve) -> Result<(), ComputerLimit> {
        let admission = Arc::clone(&self.admission);
        tokio::task::spawn_blocking(move || {
            let mut admission = admission.lock().unwrap_or_else(PoisonError::into_inner);
            admission.admit_computer(Instant::now(), SystemTime::now(), muted, left)
        })
        .await
        .unwrap_or(Err(ComputerLimit::Unavailable))
    }

    /// Tell every subscribed app of `event`, without waiting on any. What it
    /// returns counts down the apps still to answer, and forgets the wait
    /// however the request ends; none when nobody was told.
    fn tell(&self, event: &FeedEvent) -> Option<Told<'_>> {
        let mut feed = self.feed();
        let told: HashSet<String> = feed
            .subscribers
            .iter()
            .filter(|(_, queue)| queue.try_send(event.clone()).is_ok())
            .map(|(subscriber, _)| subscriber.clone())
            .collect();
        if told.is_empty() {
            return None;
        }
        let (remaining, receiver) = watch::channel(told.len());
        feed.waits.insert(
            event.id.clone(),
            ReceiptWait {
                awaiting: told,
                answers: Vec::new(),
                remaining,
            },
        );
        Some(Told {
            notices: self,
            id: event.id.clone(),
            receiver,
        })
    }

    /// The best of what the apps `told` answered within [`RECEIPT_WAIT`]: one
    /// that showed it first. `not_sent` when no app was told, `unconfirmed`
    /// when none showed it and one has not answered.
    #[cfg(test)]
    async fn desktop(&self, told: Option<Told<'_>>) -> DesktopReceipt {
        self.desktop_within(told, RECEIPT_WAIT).await
    }

    /// Like [`Self::desktop`], waiting at most `wait` for the apps `told`.
    async fn desktop_within(&self, told: Option<Told<'_>>, wait: Duration) -> DesktopReceipt {
        let Some(mut told) = told else {
            return DesktopReceipt::not_sent("no_app");
        };
        if !wait.is_zero() {
            let _ = tokio::time::timeout(wait, told.receiver.wait_for(|left| *left == 0)).await;
        }
        let wait = self.feed().waits.remove(&told.id);
        let (silent, answers) = wait.map_or((true, Vec::new()), |wait| {
            (!wait.awaiting.is_empty(), wait.answers)
        });
        let shown = answers.iter().find(|answer| answer.status == "shown");
        shown
            .or_else(|| answers.first().filter(|_| !silent))
            .cloned()
            .unwrap_or_else(DesktopReceipt::unconfirmed)
    }

    fn receipt(&self, request: ReceiptRequest) {
        let mut feed = self.feed();
        let Some(wait) = feed.waits.get_mut(&request.notice) else {
            return;
        };
        if wait.awaiting.remove(&request.subscriber) {
            wait.answers.push(request.desktop.closed());
            let _ = wait.remaining.send(wait.awaiting.len());
        }
    }

    /// A subscriber joins, unless [`MAX_SUBSCRIBERS`] already have. One whose
    /// feed closed without leaving, such as one whose subscription never
    /// opened, counts no longer.
    pub(crate) fn join(&self) -> Result<(String, mpsc::Receiver<FeedEvent>), BackendDispatchError> {
        let mut feed = self.feed();
        feed.subscribers.retain(|_, queue| !queue.is_closed());
        if feed.subscribers.len() >= MAX_SUBSCRIBERS {
            return Err(BackendDispatchError::retry_same(
                "backend_subscription_capacity",
                "too many apps read the notices",
            ));
        }
        let subscriber = format!("s.{}", random_hex()?);
        let (queue, receiver) = mpsc::channel(QUEUE);
        feed.subscribers.insert(subscriber.clone(), queue);
        Ok((subscriber, receiver))
    }

    /// How many apps read the notices now.
    pub(crate) fn subscribers(&self) -> usize {
        self.feed().subscribers.len()
    }

    /// How many notices wait for their apps' answers now.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.feed().waits.len()
    }

    /// A subscriber left: no notice waits for it any longer.
    pub(crate) fn leave(&self, subscriber: &str) {
        let mut feed = self.feed();
        feed.subscribers.remove(subscriber);
        for wait in feed.waits.values_mut() {
            if wait.awaiting.remove(subscriber) {
                let _ = wait.remaining.send(wait.awaiting.len());
            }
        }
    }

    /// Claim the relayed notice `notice`, or say what became of the same
    /// one: its answer, or that it is being sent now. An agent's is one of
    /// its `server`'s. A command's names none: its id is random, and an app
    /// that follows one server under two names hands it on under each, so it
    /// is claimed by its id alone and sent once (#1297).
    fn claim_relayed(
        &self,
        server: Option<&str>,
        notice: &str,
        now: Instant,
    ) -> Result<RelayClaim<'_>, Value> {
        let mut relayed = self.relayed();
        while relayed
            .front()
            .is_some_and(|old| now.saturating_duration_since(old.at) >= KEPT_FOR)
        {
            relayed.pop_front();
        }
        if let Some(old) = relayed
            .iter()
            .find(|old| old.server.as_deref() == server && old.notice == notice)
        {
            return Err(old.answer.clone().unwrap_or_else(busy));
        }
        relayed.push_back(Relayed {
            server: server.map(str::to_string),
            notice: notice.to_string(),
            answer: None,
            at: now,
        });
        while relayed.len() > dure_phone_hub::notice::MAX_KEPT {
            relayed.pop_front();
        }
        Ok(RelayClaim {
            notices: self,
            server: server.map(str::to_string),
            notice: notice.to_string(),
            answered: false,
        })
    }

    /// This computer's own command sent `notice`, and its phones have their
    /// part. A copy that comes back as a relay, from an app that follows
    /// this computer as a server too, is answered so and sent to no phone
    /// again.
    fn sent_here(&self, notice: &str, now: Instant) {
        if let Ok(claim) = self.claim_relayed(None, notice, now) {
            claim.answered(&not_relayed(&PhonePart::NotSent("told_by_host")));
        }
    }

    fn relayed(&self) -> MutexGuard<'_, VecDeque<Relayed>> {
        self.relayed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The apps a notice was told to, as one request waits for them. Dropped,
/// however the request ends, the notice waits for them no longer.
struct Told<'a> {
    notices: &'a Notices,
    id: String,
    receiver: watch::Receiver<usize>,
}

impl Drop for Told<'_> {
    fn drop(&mut self) {
        self.notices.feed().waits.remove(&self.id);
    }
}

/// A relayed notice being sent. Kept with its answer once one is given;
/// forgotten if the request ends without one, so a retry sends it.
struct RelayClaim<'a> {
    notices: &'a Notices,
    server: Option<String>,
    notice: String,
    answered: bool,
}

impl RelayClaim<'_> {
    /// Answer every later copy of this notice with `answer`.
    fn answered(mut self, answer: &Value) {
        if let Some(entry) = self
            .notices
            .relayed()
            .iter_mut()
            .find(|entry| entry.server == self.server && entry.notice == self.notice)
        {
            entry.answer = Some(answer.clone());
        }
        self.answered = true;
    }
}

impl Drop for RelayClaim<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.notices
                .relayed()
                .retain(|entry| !(entry.server == self.server && entry.notice == self.notice));
        }
    }
}

/// What a copy of a relayed notice that is being sent now is answered: try
/// again in a second, for the first one's answer. Nothing is charged.
fn busy() -> Value {
    let limited = DesktopReceipt::not_sent("rate_limited").json();
    json!({
        "schemaVersion": 1,
        "status": "rate_limited",
        "retryAfterMs": 1000,
        "agent": Value::Null,
        "desktop": limited,
        "phone": limited,
    })
}

impl Admission {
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
    fn admit_computer(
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
    fn admit(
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

    fn flush(&mut self, due: Instant, now: Instant, wall: SystemTime) -> Option<Summary> {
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

pub(super) fn random_hex() -> Result<String, BackendDispatchError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| BackendDispatchError::from("phone_hub_notice_entropy_unavailable"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn invalid(reason: &str) -> BackendDispatchError {
    BackendDispatchError::terminal("phone_hub_notice_invalid")
        .with_details(json!({ "reason": reason }))
}

fn refusal_name(refusal: NoticeTextRefusal) -> &'static str {
    match refusal {
        NoticeTextRefusal::Empty => "empty",
        NoticeTextRefusal::TooLong => "too_long",
        NoticeTextRefusal::ControlCharacter => "control_character",
        NoticeTextRefusal::FormatCharacter => "format_character",
    }
}

fn unsupported() -> BackendDispatchError {
    BackendDispatchError::from("backend_operation_unsupported")
}

/// Answer one of [`OPERATIONS`].
pub(crate) async fn dispatch(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let notices = &state.phone_hub.notices;
    if !notices.on() {
        return Err(unsupported());
    }
    match operation {
        NOTIFY => notify(state, body).await,
        RECEIPT => {
            let request: ReceiptRequest = serde_json::from_value(body.clone())
                .ok()
                .filter(|request: &ReceiptRequest| request.schema_version == 1)
                .ok_or_else(|| invalid("request"))?;
            notices.receipt(request);
            Ok(json!({ "schemaVersion": 1 }))
        }
        _ => Err(unsupported()),
    }
}

async fn notify(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let request: NotifyRequest = serde_json::from_value(body.clone())
        .ok()
        .filter(|request: &NotifyRequest| request.schema_version == 1)
        .ok_or_else(|| invalid("request"))?;
    // Nobody's is longer than an agent's may be.
    if request.text.len() > MAX_BODY_BYTES {
        return Err(invalid("too_long"));
    }
    let attachments = request.attachments;
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(invalid("attachments"));
    }
    let mut ask = request.ask;
    // Only an agent's files replace what it sent: without any, nothing does.
    if request.replaces.is_some()
        && (request.sender.is_none() || attachments.is_empty() || ask.is_some())
    {
        return Err(invalid("replaces"));
    }
    match (request.sender, request.origin) {
        (Some(_), Some(_)) => Err(invalid("request")),
        // Only an agent's notice, which is kept, asks.
        (None, Some(_)) if ask.is_some() => Err(invalid("ask")),
        // Only a notice that is kept carries files.
        (None, Some(_)) if !attachments.is_empty() => Err(invalid("attachments")),
        (None, Some(_)) if request.progress => Err(invalid("request")),
        (None, Some(origin)) => {
            check_short(&request.text)?;
            let answer = relay(state, request.text, origin).await?;
            Ok(with_keeping(answer, &Keeping::NotKept("relayed", None)))
        }
        (claim, None) => {
            let started = Instant::now();
            let sender = match claim {
                Some(claim) if !claim.is_valid() => return Err(invalid("sender")),
                Some(claim) => resolve(state, &claim).await,
                None => None,
            };
            let resolve_ms = elapsed_ms(started.elapsed());
            let Some(sender) = sender else {
                if request.progress {
                    return Err(invalid("sender"));
                }
                if !attachments.is_empty() {
                    return Err(invalid("attachments"));
                }
                if ask.is_some() {
                    return Err(invalid("ask"));
                }
                check_short(&request.text)?;
                let answer = send(state, request.text, "command".to_string(), None, None).await?;
                return Ok(with_keeping(
                    answer,
                    &Keeping::NotKept("not_an_agent", None),
                ));
            };
            if request.progress {
                if !attachments.is_empty() {
                    return Err(invalid("attachments"));
                }
                if ask.is_some() {
                    return Err(invalid("ask"));
                }
                return super::personal_progress::from_agent_progress(
                    state,
                    &sender,
                    &request.text,
                )
                .await;
            }
            check_kept_notice_text(&request.text, MAX_BODY_BYTES)
                .map_err(|refusal| invalid(refusal_name(refusal)))?;
            if let Some(question) = &mut ask {
                // Only this backend names the project, from where the agent
                // runs: one the request names is not taken.
                question.project = project_of(state, &sender).await;
                if let Some(held) =
                    held_for_decisions(state, &sender, question, request.decisions_read).await
                {
                    return Ok(held);
                }
            }
            let said = Said {
                text: request.text,
                attachments,
                ask,
                replaces: request.replaces,
                held: false,
            };
            from_agent(state, said, sender, started, resolve_ms).await
        }
    }
}

/// The rules for a notice that is not kept: a command's, or one relayed
/// from a server.
fn check_short(text: &str) -> Result<(), BackendDispatchError> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(invalid("too_long"));
    }
    check_notice_text(text).map_err(|refusal| invalid(refusal_name(refusal)))
}

/// Per-step timings of one agent notice in the backend (#3042).
struct NoticeTimings {
    resolve_ms: u64,
    keep_ms: u64,
    admit_ms: u64,
    alert_ms: u64,
    total_ms: u64,
}

impl NoticeTimings {
    fn json(&self) -> Value {
        json!({
            "resolve": self.resolve_ms,
            "keep": self.keep_ms,
            "admit": self.admit_ms,
            "alert": self.alert_ms,
            "total": self.total_ms,
        })
    }

    fn log_if_slow(&self) {
        if self.total_ms >= SLOW_NOTICE_LOG_MS {
            backend_log::record(notice_slow(
                Duration::from_millis(self.resolve_ms),
                Duration::from_millis(self.keep_ms),
                Duration::from_millis(self.admit_ms),
                Duration::from_millis(self.alert_ms),
                Duration::from_millis(self.total_ms),
            ));
        }
    }
}

fn elapsed_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// An agent's notice: kept for the person unless the sender's own budget
/// is spent, then alerted as this computer's pace and day allow, or
/// whatever they stand at when it answers the person. A question may spend
/// the share of them kept for questions ([`Reserve`]). What
/// alerts and the feed carry is its beginning, without what looks like a
/// secret; the answer carries it too (`shown`), for an app the feed does
/// not reach. The sender's budget is charged only for a notice that was
/// kept or shown.
pub(super) async fn from_agent(
    state: &ServiceState,
    said: Said,
    sender: Sender,
    started: Instant,
    resolve_ms: u64,
) -> Result<Value, BackendDispatchError> {
    let notices = &state.phone_hub.notices;
    let key = sender.agent_id.as_str().to_string();
    let now = Instant::now();
    let wait = notices.sender_wait(&key, now);
    if !wait.is_zero() {
        let mut answer = rate_limited(wait, sender.json());
        let timings = NoticeTimings {
            resolve_ms,
            keep_ms: 0,
            admit_ms: 0,
            alert_ms: 0,
            total_ms: elapsed_ms(started.elapsed()),
        };
        timings.log_if_slow();
        answer["timingsMs"] = timings.json();
        return Ok(with_keeping(
            answer,
            &Keeping::NotKept("rate_limited", None),
        ));
    }
    let redacted = redact(&said.text).text;
    let shown = beginning(&redacted, RECENT_TEXT_CHARACTERS);
    // Files go only with a notice that is kept, and so does a question: one
    // shown as words alone would be answered without its choices.
    let whole = shown == redacted && said.attachments.is_empty() && said.ask.is_none();
    let left = Reserve::left_by(said.ask.as_ref());
    let keep_started = Instant::now();
    let keeping = keep_notice(state, &sender, said).await;
    let keep_ms = elapsed_ms(keep_started.elapsed());
    let mut admit_ms = 0;
    let mut alert_ms = 0;
    let mut answer = match &keeping {
        // A newer version of what the person has already, and they wrote
        // nothing since: it takes its place in the conversation quietly, and
        // costs none of this computer's alerts (#4573).
        Keeping::Kept(at, versions) if versions.replaced.is_some() && !at.answers_the_person => {
            notices.spend_sender(&key, now);
            let quiet = DesktopReceipt::not_sent("replaces");
            alerted(
                &at.notice(),
                sender.json(),
                &quiet,
                &PhonePart::NotSent("replaces"),
            )
        }
        Keeping::Kept(at, _) => {
            notices.spend_sender(&key, now);
            let admit_started = Instant::now();
            let limit = kept_limit(state, &sender, at, left).await;
            admit_ms = elapsed_ms(admit_started.elapsed());
            let desktop_wait =
                RECEIPT_WAIT.min(notices.response_budget().saturating_sub(started.elapsed()));
            let alert_started = Instant::now();
            let answer = kept_alert(state, &sender, &shown, at, limit, desktop_wait).await;
            alert_ms = elapsed_ms(alert_started.elapsed());
            answer
        }
        // Not kept, and an alert would carry only its beginning, none of
        // its files, or its question without the choices: nothing is shown,
        // so the person never takes a part for the whole, and the agent can
        // send it again.
        Keeping::NotKept(..) if !whole => {
            let id = format!("n.{}", random_hex()?);
            let held = DesktopReceipt::not_sent("not_kept");
            alerted(&id, sender.json(), &held, &PhonePart::NotSent("not_kept"))
        }
        Keeping::NotKept(..) => {
            let admit_started = Instant::now();
            let admitted = notices
                .admit(key, now, SystemTime::now(), Reserve::FOR_QUESTIONS)
                .await;
            admit_ms = elapsed_ms(admit_started.elapsed());
            match admitted {
                Ok(()) => {
                    let id = format!("n.{}", random_hex()?);
                    let alert_started = Instant::now();
                    let (desktop, phone) = alert(state, &id, &shown, Some(&sender), None).await;
                    alert_ms = elapsed_ms(alert_started.elapsed());
                    alerted(&id, sender.json(), &desktop, &phone)
                }
                Err(Refused::RateLimited(wait)) => rate_limited(wait, sender.json()),
                Err(Refused::Unavailable) => return Err(day_unavailable()),
            }
        }
    };
    if answer["status"] != "rate_limited" && answer.get("summary").is_none() {
        answer["shown"] = json!(shown);
    }
    let timings = NoticeTimings {
        resolve_ms,
        keep_ms,
        admit_ms,
        alert_ms,
        total_ms: elapsed_ms(started.elapsed()),
    };
    timings.log_if_slow();
    answer["timingsMs"] = timings.json();
    Ok(with_keeping(answer, &keeping))
}

/// Alerts once for a newly kept automatic reply. The caller's transaction
/// decides whether this reply was new, so a retry never reaches this path.
pub(crate) async fn alert_kept(state: &ServiceState, sender: &Sender, text: &str, at: KeptAt) {
    let notices = &state.phone_hub.notices;
    let now = Instant::now();
    if !notices.sender_wait(sender.agent_id.as_str(), now).is_zero() {
        return;
    }
    notices.spend_sender(sender.agent_id.as_str(), now);
    let shown = beginning(&redact(text).text, RECENT_TEXT_CHARACTERS);
    let limit = kept_limit(state, sender, &at, Reserve::FOR_QUESTIONS).await;
    kept_alert(state, sender, &shown, &at, limit, RECEIPT_WAIT).await;
}

/// Replies the person asked for still bypass both computer limits. Any
/// other kept notice's alert leaves `left` of them.
async fn kept_limit(
    state: &ServiceState,
    sender: &Sender,
    at: &KeptAt,
    left: Reserve,
) -> Option<ComputerLimit> {
    if at.answers_the_person {
        return None;
    }
    let muted = state.agent_mutes.held(sender.agent_id.as_str()) == Some(true);
    let notices = &state.phone_hub.notices;
    notices.admit_computer(muted, left).await.err()
}

/// Keep the individual message in Work regardless of the computer's limit.
async fn kept_alert(
    state: &ServiceState,
    sender: &Sender,
    shown: &str,
    at: &KeptAt,
    limit: Option<ComputerLimit>,
    desktop_wait: Duration,
) -> Value {
    let id = at.notice();
    let summary = match &limit {
        Some(ComputerLimit::Day(_, _, summary)) => *summary,
        _ => None,
    };
    let text = summary.map(Summary::text);
    let (desktop, phone) = if limit.is_none() || summary.is_some_and(|s| s.pending_until.is_none())
    {
        let event = FeedEvent {
            limit: None,
            id: id.clone(),
            text: text.as_deref().unwrap_or(shown).to_string(),
            sender: Some(sender.clone()),
            kept: Some(at.clone()),
            summary_count: summary.map(|s| s.count),
        };
        alert_within(state, event, None, desktop_wait).await
    } else {
        if let Some(Summary {
            count: 1,
            pending_until: Some(due),
            ..
        }) = summary
        {
            schedule_summary(state, due, sender.clone(), at.clone()).await;
        }
        (
            DesktopReceipt::not_sent("computer_limit"),
            PhonePart::NotSent("computer_limit"),
        )
    };
    let mut answer = alerted(&id, sender.json(), &desktop, &phone);
    if let Some(limit) = limit
        && limit != ComputerLimit::Unavailable
    {
        answer["computerLimit"] = limit.json();
    }
    if let Some(summary) = summary {
        answer["summary"] = summary.json();
        // An app from before the feed may show this through the CLI.
        answer["shown"] = json!(text);
    }
    answer
}

/// One timer for the first waiting message. It opens that conversation
/// even if no more messages arrive. A newer window invalidates this timer.
async fn schedule_summary(state: &ServiceState, due: Instant, sender: Sender, at: KeptAt) {
    let hosting = state.phone_hub.hosting.lock().await;
    let Some(host) = hosting.as_ref() else {
        return;
    };
    let backend = host.backend.clone();
    tokio::spawn(async move {
        tokio::time::sleep_until(due.into()).await;
        let Some(state) = backend.upgrade() else {
            return;
        };
        if state.phone_hub.hosting.lock().await.is_none() {
            return;
        }
        let summary = state
            .phone_hub
            .notices
            .admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .day
            .flush(
                due,
                tokio::time::Instant::now().into_std(),
                SystemTime::now(),
            );
        if let Some(summary) = summary {
            let event = FeedEvent {
                limit: None,
                id: at.notice(),
                text: summary.text(),
                sender: Some(sender),
                kept: Some(at),
                summary_count: Some(summary.count),
            };
            alert_within(&state, event, None, RECEIPT_WAIT).await;
        }
    });
}

/// An answer that also says whether the notice was kept, and whether it
/// alerted anyone. A kept one that alerted nobody is `kept`.
fn with_keeping(mut answer: Value, keeping: &Keeping) -> Value {
    let alerted = answer["status"] == "delivered";
    answer["alerted"] = json!(alerted);
    match keeping {
        Keeping::Kept(at, versions) => {
            answer["kept"] = at.json();
            if let Some(replaced) = versions.replaced {
                answer["kept"]["replaced"] = json!(replaced);
            }
            if let Some(same) = &versions.same_name {
                answer["kept"]["sameName"] = json!({ "seq": same.seq, "name": same.name });
            }
            if !alerted {
                answer["status"] = json!("kept");
            }
        }
        Keeping::NotKept(why, refusal) => {
            answer["kept"] = Value::Null;
            answer["notKept"] = json!(why);
            if let Some(refusal) = refusal {
                answer["refusal"] = refusal.clone();
            }
        }
    }
    answer
}

/// A relayed notice: checked again, charged to its server, told to no app.
async fn relay(
    state: &ServiceState,
    text: String,
    origin: Origin,
) -> Result<Value, BackendDispatchError> {
    let notices = &state.phone_hub.notices;
    check_server_name(&origin.server).map_err(|refusal| invalid(refusal_name(refusal)))?;
    if let Some(count) = origin.limit_count
        && (origin.key.is_none() || dure_hub_protocol::notice::group_detail(&text, count).is_none())
    {
        return Err(invalid("origin"));
    }
    if !is_notice_id(&origin.notice) || origin.key.as_deref().is_some_and(|key| !is_notice_id(key))
    {
        return Err(invalid("origin"));
    }
    if let Some(key) = &origin.key
        && !is_foreign(state, key).await
    {
        return Err(BackendDispatchError::terminal(
            "phone_hub_notice_origin_refused",
        ));
    }
    // A relayed notice is for the phones alone, so one no phone would take is
    // answered before anything is charged: it would only spend this
    // computer's day and pace, and hold back its own notices.
    if let Err(not_sent) = state.phone_hub.relay_reaches_a_phone(&origin) {
        return Ok(not_relayed(&not_sent));
    }
    let of_server = origin.key.as_ref().map(|_| origin.server.as_str());
    let claim = match notices.claim_relayed(of_server, &origin.notice, Instant::now()) {
        Ok(claim) => claim,
        Err(answer) => return Ok(answer),
    };
    let key = format!("server:{}", origin.server);
    let answer = send(state, text, key, None, Some(&origin)).await?;
    // A rate-limited one is not sent: a retry may send it.
    if answer["status"] != "rate_limited" {
        claim.answered(&answer);
    }
    Ok(answer)
}

/// The answer to a relayed notice no phone would take now: nothing was
/// charged, kept or sent.
fn not_relayed(phone: &PhonePart) -> Value {
    json!({
        "schemaVersion": 1,
        "status": "not_delivered",
        "agent": Value::Null,
        "desktop": DesktopReceipt::not_sent("relayed").json(),
        "phone": phone.json(),
    })
}

/// Whether `key` names no agent of this backend: neither an agent's id nor a
/// session a current binding names. One the store cannot say is not.
async fn is_foreign(state: &ServiceState, key: &str) -> bool {
    if let Ok(agent_id) = AgentIdV1::new(key) {
        match state.store.agent(&agent_id).await {
            Ok(None) => {}
            Ok(Some(_)) | Err(_) => return false,
        }
    }
    crate::agent_runtime_session_lookup::session_owners(state, key, None, 1)
        .await
        .is_some_and(|owners| owners.is_empty())
}

/// The agent `claim` names, as this backend records it: the claimed agent
/// when this backend binds it now, else the one agent bound to the claimed
/// session. Anything else sends as a command.
pub(crate) async fn resolve(state: &ServiceState, claim: &CallerAgentClaimV1) -> Option<Sender> {
    use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
    let agent_id = match (&claim.agent_id, &claim.session) {
        (Some(agent_id), _) => agent_id.clone(),
        (None, Some(session)) => {
            crate::agent_runtime_session_lookup::session_agent(
                state,
                &session.session_id,
                &session.workspace_id,
            )
            .await?
        }
        (None, None) => return None,
    };
    let key = match current_binding(state, &agent_id).await {
        CurrentBinding::Chat => agent_id.to_string(),
        CurrentBinding::Terminal(session) => session.session_id,
        CurrentBinding::Unbound | CurrentBinding::Unknown => return None,
    };
    let agent = state.store.agent(&agent_id).await.ok()??;
    let project = super::unplaced::project_name(state, &agent.workspace_id).await;
    Some(Sender {
        key,
        project: (!project.is_empty()).then_some(project),
        provider: Some(agent.provider_id.as_str().to_string()),
        workspace_id: Some(agent.workspace_id.clone()),
        name: state.phone_hub.agent_name(&state.store, agent).await,
        agent_id,
    })
}

/// The project an agent runs in, as a decision the person keeps from its
/// question's answer holds for ([`project_folder`]).
///
/// [`project_folder`]: crate::project_catalog::project_folder
pub(super) async fn project_of(state: &ServiceState, sender: &Sender) -> Option<String> {
    let workspace = state
        .store
        .workspace(sender.workspace_id.as_ref()?)
        .await
        .ok()??;
    let root = PathBuf::from(&workspace.root_path);
    let project = tokio::task::spawn_blocking(move || project_folder(&root));
    let project = project.await.ok()??;
    // A folder the host can't name holds no decisions: its questions go out
    // as ever, and none of their answers is kept.
    check_project(&project).is_ok().then_some(project)
}

/// The project `root` belongs to (#2846): the Git directory every worktree
/// of its repository shares, found from any folder of it, or the folder
/// itself outside Git. None when it can't be read.
fn project_folder(root: &Path) -> Option<String> {
    match dure_git_checkout::locate_checkout(root) {
        Ok(checkout) => Some(checkout.git_common_dir),
        Err(_) => dunce::canonicalize(root)
            .ok()?
            .into_os_string()
            .into_string()
            .ok(),
    }
}

/// The answer for a question that waits for its agent to read what the
/// person decided for its project (#2846): the decisions kept since
/// `read`, the newest it said it read. None, and the question goes out,
/// for an agent that did not say, for a permission, when nothing was kept
/// since, and when what was kept can't be read: a fault here never holds a
/// question back.
async fn held_for_decisions(
    state: &ServiceState,
    sender: &Sender,
    question: &Question,
    read: Option<u64>,
) -> Option<Value> {
    let read = read?;
    if question.permission {
        return None;
    }
    let project = question.project.as_deref()?;
    let (opened, _) = super::personal_ops::opened(state, None).await.ok()?;
    let kept = opened.decisions(project).await.ok()?;
    let since: Vec<Value> = kept
        .iter()
        .filter(|decision| decision.number > read)
        .map(|decision| {
            json!({
                "number": decision.number,
                "question": decision.question,
                "answer": decision.answer,
                "decidedAtMs": decision.decided_at_ms,
            })
        })
        .collect();
    let newest = kept.iter().map(|decision| decision.number).max()?;
    if since.is_empty() {
        return None;
    }
    Some(json!({
        "schemaVersion": 1,
        "status": "held",
        "agent": sender.json(),
        "held": { "newest": newest, "since": read, "decisions": since },
    }))
}

fn notice_id(random: String, group: Option<u16>) -> String {
    let prefix = if group.is_some() {
        dure_hub_protocol::notice::WORK_NOTICE_PREFIX
    } else {
        "n."
    };
    format!("{prefix}{random}")
}

/// A limit is an alert only. Charge the same budgets as a short notice
/// and count it once an app or the phone service has taken it.
pub(super) async fn announce_limit(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    key: &str,
    limit: super::watch::LimitNotice,
) -> bool {
    let notices = &state.phone_hub.notices;
    if notices.subscribers() == 0
        && state
            .phone_hub
            .notice_route(Some(key), Some(agent_id.as_str()), &[])
            .is_err()
    {
        return false;
    }
    let claim = CallerAgentClaimV1 {
        agent_id: Some(agent_id.clone()),
        session: None,
    };
    let Some(sender) = resolve(state, &claim)
        .await
        .filter(|sender| sender.key == key)
    else {
        return false;
    };
    let Ok(id) = random_hex() else {
        return false;
    };
    let (now, wall) = (Instant::now(), SystemTime::now());
    if notices
        .admit(sender.key.clone(), now, wall, Reserve::FOR_QUESTIONS)
        .await
        .is_err()
    {
        return false;
    }
    let (text, limit) = limit.words(super::alerts::now_ms() as i64);
    let event = FeedEvent {
        id: notice_id(id, limit.group_count()),
        limit: Some(limit),
        text,
        sender: Some(sender),
        kept: None,
        summary_count: None,
    };
    let (desktop, phone) = alert_within(state, event, None, Duration::ZERO).await;
    desktop.status != "not_sent" || phone == PhonePart::Queued
}

/// How long a phone push for an answer alert waits so an open phone chat
/// screen can re-read the conversation and silence itself.
const ANSWER_PHONE_WAIT: Duration = Duration::from_secs(2);

/// Context for an answer alert (#3242).
#[derive(Clone, Copy)]
struct AnswerAlert {
    finished_at_ms: i64,
    from_phone: bool,
}

/// Alerts once with the beginning of an answer the person typed for, under
/// the turn's `id`. It spends [`ANSWER_PACE`] alone, and only once an app or a
/// phone took it. It is not kept: the answer is in the agent.
pub(super) async fn alert_answer(
    state: &ServiceState,
    sender: Sender,
    id: &str,
    text: String,
    finished_at_ms: i64,
    from_phone: bool,
) {
    let agent = sender.agent_id.clone();
    let budgets = || {
        let budgets = &state.phone_hub.notices.answers;
        budgets.lock().unwrap_or_else(PoisonError::into_inner)
    };
    if !budgets().wait(agent.as_str(), Instant::now()).is_zero() {
        return;
    }
    let event = FeedEvent {
        limit: None,
        id: format!("{ANSWER_NOTICE_PREFIX}{}", &id[..32]),
        text,
        sender: Some(sender),
        kept: None,
        summary_count: None,
    };
    let (desktop, phone) = alert_within_answer(
        state,
        event,
        None,
        RECEIPT_WAIT,
        Some(AnswerAlert {
            finished_at_ms,
            from_phone,
        }),
    )
    .await;
    // An app that has not answered may have shown it.
    let shown = ["shown", "unconfirmed"].contains(&desktop.status.as_str());
    if shown || phone == PhonePart::Queued {
        let _ = budgets().spend(agent.as_str(), Instant::now());
    }
}

/// Admit, tell the apps, hand the phones their part and answer.
async fn send(
    state: &ServiceState,
    text: String,
    key: String,
    sender: Option<Sender>,
    relayed: Option<&Origin>,
) -> Result<Value, BackendDispatchError> {
    let notices = &state.phone_hub.notices;
    let agent = sender.as_ref().map_or(Value::Null, Sender::json);
    let left = match relayed {
        Some(origin) if origin.key.is_none() => Reserve::FOR_SERVER_AGENTS,
        Some(_) => Reserve::FOR_THIS_COMPUTER,
        None => Reserve::FOR_QUESTIONS,
    };
    match notices
        .admit(key, Instant::now(), SystemTime::now(), left)
        .await
    {
        Ok(()) => {}
        Err(Refused::RateLimited(wait)) => return Ok(rate_limited(wait, agent)),
        Err(Refused::Unavailable) => return Err(day_unavailable()),
    }
    let id = notice_id(random_hex()?, relayed.and_then(|origin| origin.limit_count));
    if relayed.is_none() {
        notices.sent_here(&id, Instant::now());
    }
    let (desktop, phone) = alert(state, &id, &text, sender.as_ref(), relayed).await;
    Ok(alerted(&id, agent, &desktop, &phone))
}

/// Tells the apps and hands the phones their part: what each came to.
async fn alert(
    state: &ServiceState,
    id: &str,
    text: &str,
    sender: Option<&Sender>,
    relayed: Option<&Origin>,
) -> (DesktopReceipt, PhonePart) {
    let event = FeedEvent {
        limit: None,
        id: id.to_string(),
        text: text.to_string(),
        sender: sender.cloned(),
        kept: None,
        summary_count: None,
    };
    alert_within(state, event, relayed, RECEIPT_WAIT).await
}

/// Like [`alert`], waiting at most `desktop_wait` for the subscribed apps'
/// receipts.
async fn alert_within(
    state: &ServiceState,
    event: FeedEvent,
    relayed: Option<&Origin>,
    desktop_wait: Duration,
) -> (DesktopReceipt, PhonePart) {
    alert_within_answer(state, event, relayed, desktop_wait, None).await
}

async fn alert_within_answer(
    state: &ServiceState,
    event: FeedEvent,
    relayed: Option<&Origin>,
    desktop_wait: Duration,
    answer: Option<AnswerAlert>,
) -> (DesktopReceipt, PhonePart) {
    let notices = &state.phone_hub.notices;
    let sender = event.sender.as_ref();
    // A relayed notice is told to no app: the one that relayed it shows it.
    let told = match relayed {
        Some(_) => None,
        None => notices.tell(&event),
    };
    // The person who looks at the agent on the desktop reads a desktop-prompted
    // answer there, so no phone rings for it. When a prompt of the turn came
    // from a phone, desktop visibility does not silence the phones (#3242).
    let (told, answered) = if let Some(answer) = answer
        && relayed.is_none()
    {
        let desktop = notices.desktop_within(told, desktop_wait).await;
        if !answer.from_phone && desktop.reason.as_deref() == Some("visible") {
            return (desktop, PhonePart::NotSent("visible"));
        }
        (None, Some(desktop))
    } else {
        (told, None)
    };
    let phone = state.phone_hub.notice_to_phones(PhoneNotice {
        id: &event.id,
        // The extension offers Reply only beside words it reads by this
        // place. Keep the place for a tap, even on a delayed summary.
        text: event
            .kept
            .as_ref()
            .is_none_or(|at| !at.secret)
            .then_some(event.text.as_str()),
        summary_count: event.summary_count,
        limit_count: relayed.map_or_else(
            || event.limit.as_ref().and_then(|limit| limit.group_count()),
            |origin| origin.limit_count,
        ),
        limit_facts: relayed.map_or_else(
            || event.limit.as_ref().and_then(|limit| limit.phone_facts()),
            |origin| origin.limit_facts.clone(),
        ),
        server: relayed.map(|origin| origin.server.as_str()),
        key: match relayed {
            Some(origin) => origin.key.as_deref(),
            None => sender.map(|sender| sender.key.as_str()),
        },
        sender,
        told_by_host: relayed.map_or(&[], |origin| &origin.told_by_host),
        unless_read: event.kept.as_ref().filter(|_| told.is_some()),
        answer_finished_at_ms: answer.map(|answer| answer.finished_at_ms),
    });
    let desktop = match (relayed, answered) {
        (Some(_), _) => DesktopReceipt::not_sent("relayed"),
        (None, Some(desktop)) => desktop,
        (None, None) => notices.desktop_within(told, desktop_wait).await,
    };
    (desktop, phone)
}

/// The answer to a notice that was admitted.
fn alerted(id: &str, agent: Value, desktop: &DesktopReceipt, phone: &PhonePart) -> Value {
    let delivered = desktop.status == "shown" || *phone == PhonePart::Queued;
    json!({
        "schemaVersion": 1,
        "status": if delivered { "delivered" } else { "not_delivered" },
        "notice": id,
        "agent": agent,
        "desktop": desktop.json(),
        "phone": phone.json(),
    })
}

/// The answer to a notice some budget held back.
fn rate_limited(wait: Duration, agent: Value) -> Value {
    let limited = DesktopReceipt::not_sent("rate_limited").json();
    json!({
        "schemaVersion": 1,
        "status": "rate_limited",
        "retryAfterMs": millis(wait),
        "agent": agent,
        "desktop": limited,
        "phone": limited,
    })
}

/// A wait as an answer gives it: whole milliseconds, at least one.
fn millis(wait: Duration) -> u64 {
    u64::try_from(wait.as_millis().max(1)).unwrap_or(u64::MAX)
}

fn day_unavailable() -> BackendDispatchError {
    BackendDispatchError::retry_same(
        "phone_hub_notice_unavailable",
        "the count of today's notices could not be kept",
    )
}

/// What the phone part of one notice needs.
pub(crate) struct PhoneNotice<'a> {
    pub(crate) id: &'a str,
    pub(crate) text: Option<&'a str>,
    pub(crate) summary_count: Option<u32>,
    pub(crate) limit_count: Option<u16>,
    pub(crate) limit_facts: Option<LimitFacts>,
    pub(crate) server: Option<&'a str>,
    /// The key the phone lists the sender under. None for a command.
    pub(crate) key: Option<&'a str>,
    pub(crate) sender: Option<&'a Sender>,
    /// The phones that have it from the sender's own Host.
    pub(crate) told_by_host: &'a [String],
    /// Where an agent's message a desktop was told of is kept: its push
    /// waits for a desktop to read it ([`super::held_pushes`]).
    pub(crate) unless_read: Option<&'a KeptAt>,
    /// When an answer alert's turn finished (UTC ms): wait briefly for open
    /// phones to re-read the conversation and leave out any phone that read it
    /// after this time or holds the agent's terminal open.
    pub(crate) answer_finished_at_ms: Option<i64>,
}

impl PhoneHubService {
    /// Hand the notice to the phones that can be sent it, from its own task,
    /// and say so without waiting for the push service: `queued` only when a
    /// push service is configured and a phone that takes messages is
    /// registered with it. One that waits for a desktop to read it is
    /// `queued` too: unless the person reads it there, it goes.
    pub(crate) fn notice_to_phones(&self, notice: PhoneNotice<'_>) -> PhonePart {
        let agent_id = notice.sender.map(|sender| sender.agent_id.as_str());
        let route = self.notice_route(notice.key, agent_id, notice.told_by_host);
        let NoticeRoute {
            alerting,
            subject,
            phones,
            registered,
        } = match route {
            Ok(route) => route,
            Err(not_sent) => return not_sent,
        };
        let Ok(notice_id) = PushId::try_from(notice.id.to_string()) else {
            return PhonePart::NotSent("no_agent");
        };
        let event_id = format!("notify:{}", notice.id);
        // A computer asks which phones have it from here before it relays the
        // notice itself, and waits seconds, not the hold: it leaves out
        // those this hub sends it to unless the person reads it.
        let held = notice.unless_read.map(|at| {
            alerting.owner.note_held(&event_id, &registered);
            let reads = Arc::clone(&self.notices.desktop_reads);
            unread_after(
                reads,
                at.conversation.clone(),
                at.seq,
                self.notices.phone_wait(),
            )
        });
        // This computer's own command reaches the phones as the push
        // service's own sentence, with nothing for them to read. An agent's
        // notice is kept, and a command's relayed from a server, whose words
        // are shown only together with its name: each only for the phones it
        // is pushed to. One that comes with no words keeps none.
        let answer = match (&subject, notice.server, notice.text) {
            (Some(subject), server, Some(text)) => {
                let mut answer = HubNoticeAnswer::found(
                    text.to_string(),
                    server.map(str::to_string),
                    subject.as_str().to_string(),
                );
                answer.summary_count = notice.summary_count;
                answer.limit_count = notice.limit_count;
                Some(answer.with_limit_facts(notice.limit_facts))
            }
            // Its server took no secret out of a command's words.
            (None, Some(server), Some(text)) => Some(HubNoticeAnswer::from_server_command(
                beginning(&redact(text).text, MAX_NOTICE_CODE_POINTS),
                server.to_string(),
            )),
            (_, _, None) | (None, None, _) => None,
        };
        // An agent's push names its notice with or without kept words: the
        // id is also the place a tap opens.
        let named = subject.is_some() || answer.is_some();
        if let Some(answer) = answer {
            self.notices
                .store
                .keep_answer(notice.id, answer, phones, Instant::now());
        }
        let alert = Alert {
            event_id,
            about: subject.map(|key| Subject {
                key,
                provider: notice.sender.and_then(|sender| sender.provider.clone()),
            }),
            occasion: Occasion::Notice(named.then_some(notice_id)),
        };
        let mut told_by_host = notice.told_by_host.to_vec();
        let phone_readers = notice
            .answer_finished_at_ms
            .zip(notice.key.map(str::to_string))
            .map(|(finished_at_ms, agent_key)| {
                (
                    Arc::clone(&self.notices.store),
                    agent_key,
                    finished_at_ms,
                    self.notices.phone_wait().min(ANSWER_PHONE_WAIT),
                )
            });
        tokio::spawn(async move {
            if let Some(unread) = held
                && !unread.await
            {
                return;
            }
            if let Some((store, agent_key, finished_at_ms, wait)) = phone_readers {
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
                told_by_host.extend(store.activity().quiet_devices(&agent_key, finished_at_ms));
            }
            raise(alerting, alert, told_by_host).await;
        });
        PhonePart::Queued
    }

    /// Whether a phone would be sent a relayed notice from `origin` now, as
    /// [`Self::notice_to_phones`] decides it, without keeping or sending
    /// anything.
    fn relay_reaches_a_phone(&self, origin: &Origin) -> Result<(), PhonePart> {
        #[cfg(test)]
        if self
            .notices
            .phone_takes_relays
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(());
        }
        self.notice_route(origin.key.as_deref(), None, &origin.told_by_host)
            .map(drop)
    }

    /// The phones a notice from the sender `key` would go to now, the key
    /// they list it under and those phones' ids, or why it would go to none.
    /// `agent_id` is the agent's own id when the sender is one of this
    /// backend's; a muted seat holds either. None of `told_by_host` is sent
    /// it again.
    fn notice_route(
        &self,
        key: Option<&str>,
        agent_id: Option<&str>,
        told_by_host: &[String],
    ) -> Result<NoticeRoute, PhonePart> {
        let Some(alerting) = self.alerting() else {
            return Err(PhonePart::NotSent("no_phone"));
        };
        if !alerting.owner.rules().agent_messages {
            return Err(PhonePart::NotSent("off"));
        }
        // A command has no seat to mute: the switch above holds it.
        if let Some(key) = key
            && alerting.muted(key, agent_id.unwrap_or(key))
        {
            return Err(PhonePart::NotSent("muted"));
        }
        if !alerting.push.configured() {
            return Err(PhonePart::NotSent("no_push_service"));
        }
        let mut takers: Vec<_> = match alerting.registry.load() {
            Ok(devices) => devices
                .into_iter()
                .filter(|device| {
                    device
                        .push
                        .as_ref()
                        .is_some_and(|subscription| subscription.accepts(PushKind::Message))
                })
                .collect(),
            Err(_) => return Err(PhonePart::NotSent("no_phone")),
        };
        if takers.is_empty() {
            return Err(PhonePart::NotSent("no_phone"));
        }
        takers.retain(|device| !told_by_host.contains(&device.device_id));
        if takers.is_empty() {
            return Err(PhonePart::NotSent("told_by_host"));
        }
        if !takers.iter().any(|device| device.alerted().is_some()) {
            return Err(PhonePart::NotSent("not_registered"));
        }
        let subject = match key.map(|key| PushId::try_from(key.to_string())) {
            Some(Ok(subject)) => Some(subject),
            Some(Err(_)) => return Err(PhonePart::NotSent("no_agent")),
            None => None,
        };
        let registered = (takers.iter())
            .filter(|device| device.alerted().is_some())
            .map(|device| device.device_id.clone())
            .collect();
        let phones = takers.into_iter().map(|device| device.device_id).collect();
        Ok(NoticeRoute {
            alerting,
            subject,
            phones,
            registered,
        })
    }
}

/// Where a notice goes now ([`PhoneHubService::notice_route`]).
struct NoticeRoute {
    alerting: Alerting,
    /// The key the phones list the sender under; none for a command.
    subject: Option<PushId>,
    /// Every phone that takes it, by device id.
    phones: Vec<String>,
    /// Those of them this hub can send it to now, registered with the push
    /// service.
    registered: Vec<String>,
}

async fn raise(alerting: Alerting, alert: Alert, told_by_host: Vec<String>) {
    let raised = alerting
        .owner
        .raise_notice(
            alerting.registry,
            alerting.push,
            alert,
            AgentFacts::default(),
            &told_by_host,
        )
        .await;
    if let dure_phone_hub::alerts::Raised::Failed(_) = raised {
        backend_log::record(phone_alert_not_sent(AlertUnsent::NotEveryPhone));
    }
}

/// Serve one app's subscription to the notices.
pub(crate) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    serve_subscription(
        state,
        reader,
        request,
        |state, body| async move {
            let notices = &state.phone_hub.notices;
            if !notices.on() {
                return Err(unsupported());
            }
            match serde_json::from_value::<SubscribeRequest>(body) {
                Ok(request) if request.schema_version == 1 => {}
                _ => return Err(invalid("request")),
            }
            let (subscriber, events) = notices.join()?;
            Ok((
                json!({ "schemaVersion": 1, "subscriber": subscriber }),
                (subscriber, events),
            ))
        },
        stream,
    )
    .await
}

/// Leaves the feed however the stream ends. No `Debug`: the subscriber is
/// what answers for the app.
struct Subscribed {
    state: Arc<ServiceState>,
    subscriber: String,
}

impl Drop for Subscribed {
    fn drop(&mut self) {
        self.state.phone_hub.notices.leave(&self.subscriber);
    }
}

async fn stream(
    state: Arc<ServiceState>,
    stream: LocalStream,
    request_id: String,
    (subscriber, mut events): (String, mpsc::Receiver<FeedEvent>),
    _subscription_permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    let _subscribed = Subscribed {
        state: Arc::clone(&state),
        subscriber: subscriber.clone(),
    };
    let (mut reader, mut writer) = stream.into_split();
    loop {
        let event = tokio::select! {
            read = reader.read_u8() => {
                let _ = read;
                return Ok(());
            }
            event = events.recv() => event,
        };
        let Some(event) = event else {
            return Ok(());
        };
        // The subscriber each event is for, so an app whose feed opened again
        // answers under the subscriber it is now. It is a random id, read
        // only by this backend's own user, and printed nowhere.
        let mut body = json!({
            "schemaVersion": 1,
            "topic": TOPIC,
            "subscriptionRequestId": request_id,
            "subscriber": subscriber,
            "notice": {
                "id": event.id,
                "text": event.text,
                "sender": event.sender.as_ref().map_or(Value::Null, Sender::feed_json),
                "kept": event.kept.as_ref().map_or(Value::Null, KeptAt::json),
            },
        });
        if let Some(limit) = event.limit {
            body["notice"]["limit"] = json!(limit);
        }
        if let Some(count) = event.summary_count {
            body["notice"]["summaryCount"] = json!(count);
        }
        write_subscription_event(&mut writer, &state, body).await?;
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
