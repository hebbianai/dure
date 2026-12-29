//! How many notices (`dure notify`) each sender may send, and the notices a
//! hub keeps for its phones to read. The app admits its notices by the
//! budget (`src-tauri/src/agent_notice.rs`), and so does the backend
//! (`control-plane/src/phone_hub/notices.rs`). The text rules are the
//! protocol's (`dure_hub_protocol::notice`), since the phone applies them too.
//!
//! A sender names itself within the same OS user, so a sender's budget is
//! fairness between senders. The same budgets pace each phone's terminal
//! pastes, by its device (`session_file::PasteBudget`). The bound on all of them together is the hub's
//! ([`HUB_PACE`], and its day, kept by the backend).

use dure_hub_protocol::notice::{HubNoticeAnswer, is_answer_notice};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, Instant};

const HOUR: Duration = Duration::from_secs(60 * 60);

/// How fast one sender may send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    /// Notices it may send at once before the refill paces it.
    pub burst: u32,
    /// One more notice is allowed this long after the last one was spent.
    pub refill: Duration,
    /// It never exceeds this many notices in any rolling hour.
    pub hourly: usize,
}

/// Each sender's pace: 3 at once, then one every 20 seconds, at most 30 an
/// hour.
pub const SENDER_PACE: Pace = Pace {
    burst: 3,
    refill: Duration::from_secs(20),
    hourly: 30,
};

/// The pace of every notice a hub admits together: 6 at once, then one a
/// minute. In any hour that is at most 66, so the hour cap never binds; the
/// day's bound is the backend's.
pub const HUB_PACE: Pace = Pace {
    burst: 6,
    refill: Duration::from_secs(60),
    hourly: 66,
};

/// How many notices a hub keeps for its phones to read.
pub const MAX_KEPT: usize = 64;

/// How long a hub keeps a notice: five minutes of tries to send its push, and
/// the five minutes the push itself lives.
pub const KEPT_FOR: Duration = Duration::from_secs(10 * 60);

/// The most senders whose budgets are kept at once. A new sender is refused
/// while the table is full, rather than a limit forgotten.
pub const MAX_SENDERS: usize = 256;

/// One sender's budget: a token bucket for bursts and a rolling hour cap.
#[derive(Debug)]
struct Budget {
    tokens: u32,
    /// The instant the next token is earned from.
    refill_from: Instant,
    /// When each notice in the last hour was spent, oldest first.
    spent: VecDeque<Instant>,
}

impl Budget {
    fn new(pace: Pace, now: Instant) -> Self {
        Self {
            tokens: pace.burst,
            refill_from: now,
            spent: VecDeque::new(),
        }
    }

    fn settle(&mut self, pace: Pace, now: Instant) {
        while self
            .spent
            .front()
            .is_some_and(|&at| now.saturating_duration_since(at) >= HOUR)
        {
            self.spent.pop_front();
        }
        if self.tokens >= pace.burst {
            self.refill_from = now;
            return;
        }
        let elapsed = now.saturating_duration_since(self.refill_from);
        let earned = elapsed.as_millis() / pace.refill.as_millis().max(1);
        if earned == 0 {
            return;
        }
        let earned = u32::try_from(earned).unwrap_or(u32::MAX);
        let tokens = self.tokens.saturating_add(earned);
        if tokens >= pace.burst {
            self.tokens = pace.burst;
            self.refill_from = now;
        } else {
            self.tokens = tokens;
            self.refill_from += pace.refill * earned;
        }
    }

    /// As full as a new budget, so forgetting it changes nothing.
    fn is_fresh(&self, pace: Pace) -> bool {
        self.tokens >= pace.burst && self.spent.is_empty()
    }

    /// How long until it is as full as a new one, after [`Self::settle`].
    fn fresh_in(&self, pace: Pace, now: Instant) -> Duration {
        let missing = pace.burst.saturating_sub(self.tokens);
        let refilled = (self.refill_from + pace.refill * missing).saturating_duration_since(now);
        let forgotten = self.spent.back().map_or(Duration::ZERO, |&last| {
            (last + HOUR).saturating_duration_since(now)
        });
        refilled.max(forgotten)
    }

    /// How long until one notice is allowed that leaves `kept` of the burst
    /// unspent, after [`Self::settle`]: zero when it is now.
    fn wait(&self, pace: Pace, now: Instant, kept: u32) -> Duration {
        let token_wait = if self.tokens > kept {
            Duration::ZERO
        } else {
            let missing = kept - self.tokens + 1;
            (self.refill_from + pace.refill * missing).saturating_duration_since(now)
        };
        let hour_wait = match self.spent.front() {
            Some(&oldest) if self.spent.len() >= pace.hourly => {
                (oldest + HOUR).saturating_duration_since(now)
            }
            _ => Duration::ZERO,
        };
        token_wait.max(hour_wait)
    }

    /// Spends one notice at `now`, which [`Self::wait`] allowed.
    fn take(&mut self, now: Instant) {
        self.tokens = self.tokens.saturating_sub(1);
        self.spent.push_back(now);
    }

    /// Takes back what [`Self::take`] spent at `at`, once.
    fn give_back(&mut self, pace: Pace, at: Instant) {
        if let Some(index) = self.spent.iter().rposition(|&spent| spent == at) {
            self.spent.remove(index);
            self.tokens = self.tokens.saturating_add(1).min(pace.burst);
        }
    }
}

/// Every sender's budget, at one pace.
#[derive(Debug)]
pub struct SenderBudgets {
    pace: Pace,
    senders: HashMap<String, Budget>,
}

impl Default for SenderBudgets {
    fn default() -> Self {
        Self::new(SENDER_PACE)
    }
}

impl SenderBudgets {
    #[must_use]
    pub fn new(pace: Pace) -> Self {
        Self {
            pace,
            senders: HashMap::new(),
        }
    }

    /// Spends one of `sender`'s notices at `now`, or says how long until one
    /// is allowed. While [`MAX_SENDERS`] others have budgets that are not yet
    /// full again, a new sender waits until the first of them is.
    pub fn spend(&mut self, sender: &str, now: Instant) -> Result<(), Duration> {
        let wait = self.wait(sender, now);
        if !wait.is_zero() {
            return Err(wait);
        }
        let pace = self.pace;
        self.senders
            .entry(sender.to_string())
            .or_insert_with(|| Budget::new(pace, now))
            .take(now);
        Ok(())
    }

    /// Gives back what `sender` spent at `at`, for something that came to
    /// nothing after all.
    pub fn refund(&mut self, sender: &str, at: Instant) {
        if let Some(budget) = self.senders.get_mut(sender) {
            budget.give_back(self.pace, at);
        }
    }

    /// How long until `sender` may send one notice at `now`, spending
    /// nothing: zero when it may now. So a notice charged to two budgets is
    /// charged to both or to neither.
    pub fn wait(&mut self, sender: &str, now: Instant) -> Duration {
        self.wait_leaving(sender, now, 0)
    }

    /// Like [`Self::wait`], for a notice that leaves `kept` of the burst
    /// unspent: a share only other notices spend. `kept` is less than the
    /// burst, or no such notice is ever allowed.
    pub fn wait_leaving(&mut self, sender: &str, now: Instant, kept: u32) -> Duration {
        let pace = self.pace;
        // Budgets that have fully recovered are the same as new ones; dropping
        // them keeps the table to the senders active in the last hour.
        self.senders.retain(|_, budget| {
            budget.settle(pace, now);
            !budget.is_fresh(pace)
        });
        match self.senders.get(sender) {
            Some(budget) => budget.wait(pace, now, kept),
            None if self.senders.len() >= MAX_SENDERS => self
                .senders
                .values()
                .map(|budget| budget.fresh_in(pace, now))
                .min()
                .unwrap_or(Duration::ZERO)
                .max(Duration::from_millis(1)),
            None => Duration::ZERO,
        }
    }
}

const MAX_PRESSES: usize = 4096;
const REMEMBER_MS: u64 = 48 * 60 * 60 * 1000;

/// Only the digest of the authenticated device and notice, and when the
/// write was reserved. A notice may have expired long before its first press.
/// Never make room by dropping a recent reservation: a lost receipt can be
/// followed by another delivery, even to a different hub process.
pub(super) fn claim_terminal(
    registry: &crate::devices::DeviceRegistry,
    id: &str,
    phone: &str,
    now: u64,
) -> Result<bool, ()> {
    if !is_answer_notice(id) {
        return Err(());
    }
    let _lock = registry
        .writer_until(Instant::now() + Duration::from_secs(2))
        .map_err(|_| ())?
        .ok_or(())?;
    let path = registry.root().join("terminal-replies.json");
    let mut claims = read_terminal_claims(&path, now)?;
    claims.retain(|_, at| now.saturating_sub(*at) < REMEMBER_MS);
    let key = crate::devices::token_digest(&format!("{phone}:{}", id.to_ascii_lowercase()));
    if claims.contains_key(&key) {
        return Ok(false);
    }
    if claims.len() >= MAX_PRESSES {
        return Err(());
    }
    claims.insert(key, now);
    let bytes = serde_json::to_vec(&claims).map_err(|_| ())?;
    registry.write_private(&path, &bytes).map_err(|_| ())?;
    Ok(true)
}

// The registry writer lock covers reading, setting aside and replacing the file.
// Until the last possible reservation expires, an unreadable record must block writes.
fn read_terminal_claims(path: &std::path::Path, now: u64) -> Result<BTreeMap<String, u64>, ()> {
    use std::io::{ErrorKind, Read};
    const LIMIT: u64 = MAX_PRESSES as u64 * 96;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(_) => return Err(()),
    };
    let mut bytes = Vec::new();
    (&file)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 <= LIMIT
        && let Ok(claims) = serde_json::from_slice::<BTreeMap<String, u64>>(&bytes)
        && claims.len() <= MAX_PRESSES
        && claims.keys().all(|key| {
            key.len() == 64
                && key
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    {
        return Ok(claims);
    }
    let metadata = file.metadata().map_err(|_| ())?;
    let modified = metadata
        .modified()
        .map_err(|_| ())?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ())?;
    if !metadata.is_file()
        || Duration::from_millis(now).saturating_sub(modified) <= Duration::from_millis(REMEMBER_MS)
    {
        return Err(());
    }
    drop(file);
    let aside = (1..1000)
        .map(|n| path.with_extension(format!("json.unreadable-{n}")))
        .find(|p| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == ErrorKind::NotFound))
        .ok_or(())?;
    std::fs::rename(path, aside).map_err(|_| ())?;
    crate::trouble::report(
        crate::trouble::HubTrouble::TerminalRepliesSetAside,
        None,
        &"retention period elapsed",
    );
    Ok(BTreeMap::new())
}

#[test]
fn only_expired_damaged_terminal_records_are_set_aside_and_reported_once() {
    use crate::trouble::take_reported;
    use std::time::UNIX_EPOCH;
    let id = "t.0123456789abcdef0123456789abcdef";
    let oversized = vec![b'x'; MAX_PRESSES * 96 + 1];
    for broken in [
        b"{private".as_slice(),
        br#"{"bad":123}"#,
        oversized.as_slice(),
    ] {
        let root = tempfile::tempdir().unwrap();
        let registry = crate::devices::DeviceRegistry::new(root.path());
        let path = root.path().join("terminal-replies.json");
        std::fs::write(&path, broken).unwrap();
        let modified = Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(UNIX_EPOCH + modified)
            .unwrap();
        let claim = |age| claim_terminal(&registry, id, "phone", 1_700_000_000_000 + age);
        assert_eq!(claim(REMEMBER_MS), Err(()));
        assert_eq!(std::fs::read(&path).unwrap(), broken);
        assert!(take_reported().is_empty());
        assert_eq!(claim(REMEMBER_MS + 1), Ok(true));
        let reports = take_reported();
        assert_eq!(reports.len(), 1);
        assert!(!reports[0].0.to_string().contains("private"));
        assert_eq!(
            std::fs::read(path.with_extension("json.unreadable-1")).unwrap(),
            broken
        );
        assert_eq!(claim(REMEMBER_MS + 2), Ok(false));
        assert!(take_reported().is_empty());
    }
}

#[test]
fn terminal_claims_distinguish_phones_and_never_evict_a_recent_press() {
    let root = tempfile::tempdir().unwrap();
    let registry = crate::devices::DeviceRegistry::new(root.path());
    let id = "t.0123456789abcdef0123456789abcdef";
    let claim = |phone, now| claim_terminal(&registry, id, phone, now);
    assert_eq!(claim("one", 1), Ok(true));
    assert_eq!(claim("two", 2), Ok(true));
    let two_days = 48 * 60 * 60 * 1000;
    assert_eq!(claim("one", two_days), Ok(false));
    assert_eq!(claim("one", two_days + 2), Ok(true));
    let path = root.path().join("terminal-replies.json");
    let full = (0..MAX_PRESSES)
        .map(|n| (format!("{n:064x}"), two_days))
        .collect::<std::collections::BTreeMap<_, _>>();
    std::fs::write(path, serde_json::to_vec(&full).unwrap()).unwrap();
    assert_eq!(claim("three", two_days + 1), Err(()));
}

/// One notice a phone may read, in memory only.
struct Kept {
    id: String,
    answer: HubNoticeAnswer,
    /// The paired phones it is for: those whose alerts take messages when it
    /// was kept. No other phone reads it.
    phones: Vec<String>,
    at: Instant,
}

/// The notices a hub's phones may read by the id a `message` alert named. In
/// memory only: never written, and not serializable. A restart forgets them,
/// and a phone then reads that they are gone.
#[derive(Default)]
pub struct NoticeStore {
    /// The oldest first.
    kept: std::sync::Mutex<VecDeque<Kept>>,
    /// Ephemeral phone reads, open terminals, and phone prompts observed on this hub.
    activity: crate::phone_activity::PhoneActivity,
}

/// Its `Debug` counts the notices: their texts stay out of logs.
impl std::fmt::Debug for NoticeStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NoticeStore")
            .field("kept", &self.kept().len())
            .finish()
    }
}

impl NoticeStore {
    /// Ephemeral phone reads, open terminals, and phone prompts on this hub.
    pub fn activity(&self) -> &crate::phone_activity::PhoneActivity {
        &self.activity
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, VecDeque<Kept>> {
        self.kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keep the notice `id` from the sender `key` for the paired `phones`
    /// from `now`, dropping the oldest past [`MAX_KEPT`].
    pub fn keep(
        &self,
        id: &str,
        text: &str,
        server: Option<&str>,
        key: &str,
        phones: Vec<String>,
        now: Instant,
    ) {
        let answer = HubNoticeAnswer::found(
            text.to_string(),
            server.map(str::to_string),
            key.to_string(),
        );
        self.keep_answer(id, answer, phones, now);
    }

    /// Keep the complete answer, including a summary count when present.
    pub fn keep_answer(
        &self,
        id: &str,
        answer: HubNoticeAnswer,
        phones: Vec<String>,
        now: Instant,
    ) {
        let mut kept = self.kept();
        kept.push_back(Kept {
            id: id.to_string(),
            answer,
            phones,
            at: now,
        });
        while kept.len() > MAX_KEPT {
            kept.pop_front();
        }
    }

    /// What the paired phone `phone` asking for `id` at `now` is told: the
    /// notice only if it was for that phone. One answer for every miss.
    pub fn answer(&self, id: &str, phone: &str, now: Instant) -> HubNoticeAnswer {
        let mut kept = self.kept();
        while kept
            .front()
            .is_some_and(|notice| now.saturating_duration_since(notice.at) >= KEPT_FOR)
        {
            kept.pop_front();
        }
        kept.iter()
            .find(|notice| notice.id == id && notice.phones.iter().any(|kept| kept == phone))
            .map_or_else(HubNoticeAnswer::gone, |notice| notice.answer.clone())
    }

    /// Forget every notice: the hub starts over.
    pub fn clear(&self) {
        self.kept().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: &str = "device-1";

    /// A notice is read only by the phones it was for: another paired phone,
    /// one whose alerts take no messages included, is told it is gone.
    #[test]
    fn a_kept_notice_is_read_only_by_the_phones_it_was_for() {
        let store = NoticeStore::default();
        let now = Instant::now();
        store.keep(
            "n.1",
            "canary-1",
            None,
            "managed_1",
            vec![PHONE.into(), "device-2".into()],
            now,
        );
        for phone in [PHONE, "device-2"] {
            assert_eq!(
                store.answer("n.1", phone, now),
                HubNoticeAnswer::found("canary-1".into(), None, "managed_1".into())
            );
        }
        for other in ["device-3", ""] {
            assert_eq!(store.answer("n.1", other, now), HubNoticeAnswer::gone());
        }
        store.keep("n.2", "canary-2", None, "managed_1", Vec::new(), now);
        assert_eq!(store.answer("n.2", PHONE, now), HubNoticeAnswer::gone());
    }

    #[test]
    fn a_kept_notice_is_read_for_ten_minutes_and_among_the_newest_sixty_four() {
        let store = NoticeStore::default();
        let start = Instant::now();
        store.keep(
            "n.1",
            "canary-1",
            Some("build box"),
            "managed_1",
            vec![PHONE.into()],
            start,
        );
        assert_eq!(
            store.answer("n.1", PHONE, start + KEPT_FOR - Duration::from_millis(1)),
            HubNoticeAnswer::found(
                "canary-1".into(),
                Some("build box".into()),
                "managed_1".into()
            )
        );
        assert_eq!(
            store.answer("n.1", PHONE, start + KEPT_FOR),
            HubNoticeAnswer::gone()
        );
        assert_eq!(
            store.answer("n.unknown", PHONE, start),
            HubNoticeAnswer::gone()
        );

        for id in 0..=MAX_KEPT {
            store.keep(
                &format!("n.{id}"),
                "text",
                None,
                "agent-1",
                vec![PHONE.into()],
                start + KEPT_FOR,
            );
        }
        assert_eq!(
            store.answer("n.0", PHONE, start + KEPT_FOR),
            HubNoticeAnswer::gone()
        );
        assert_eq!(
            store.answer(&format!("n.{MAX_KEPT}"), PHONE, start + KEPT_FOR),
            HubNoticeAnswer::found("text".into(), None, "agent-1".into())
        );
        assert!(!format!("{store:?}").contains("text"));
        store.clear();
        assert_eq!(
            store.answer(&format!("n.{MAX_KEPT}"), PHONE, start + KEPT_FOR),
            HubNoticeAnswer::gone()
        );
    }

    #[test]
    fn a_wait_spends_nothing() {
        let mut budgets = SenderBudgets::default();
        let now = Instant::now();
        for _ in 0..10 {
            assert_eq!(budgets.wait("seat-a", now), Duration::ZERO);
        }
        for _ in 0..3 {
            assert_eq!(budgets.spend("seat-a", now), Ok(()));
        }
        assert_eq!(budgets.wait("seat-a", now), Duration::from_secs(20));
    }

    /// A share of a burst can be left for other notices: one that leaves
    /// it waits while only that share is unspent, and what refills fills
    /// the share first.
    #[test]
    fn a_notice_that_leaves_a_share_waits_while_only_the_share_is_unspent() {
        let mut hub = SenderBudgets::new(HUB_PACE);
        let start = Instant::now();
        let minute = Duration::from_secs(60);
        assert_eq!(hub.wait_leaving("hub", start, 2), Duration::ZERO);
        for _ in 0..4 {
            assert_eq!(hub.spend("hub", start), Ok(()));
        }
        // Two are unspent: one for a notice that leaves one, none for one
        // that leaves two.
        assert_eq!(hub.wait_leaving("hub", start, 1), Duration::ZERO);
        assert_eq!(hub.wait_leaving("hub", start, 2), minute);
        assert_eq!(hub.wait("hub", start), Duration::ZERO);
        for _ in 0..2 {
            assert_eq!(hub.spend("hub", start), Ok(()));
        }
        assert_eq!(hub.wait("hub", start), minute);
        assert_eq!(hub.wait_leaving("hub", start, 1), minute * 2);
        assert_eq!(hub.wait_leaving("hub", start + minute, 1), minute);
        assert_eq!(
            hub.wait_leaving("hub", start + minute * 2, 1),
            Duration::ZERO
        );
        assert_eq!(hub.wait_leaving("hub", start + minute * 2, 2), minute);
    }

    #[test]
    fn the_hub_admits_six_at_once_then_one_a_minute() {
        let mut hub = SenderBudgets::new(HUB_PACE);
        let start = Instant::now();
        for _ in 0..6 {
            assert_eq!(hub.spend("hub", start), Ok(()));
        }
        assert_eq!(hub.spend("hub", start), Err(Duration::from_secs(60)));
        let sent = (1..=120u32)
            .filter(|minute| {
                hub.spend("hub", start + Duration::from_secs(60) * *minute)
                    .is_ok()
            })
            .count();
        assert_eq!(sent, 120, "one a minute, and the hour cap never binds");
    }

    #[test]
    fn a_full_table_refuses_a_new_sender_until_the_first_budget_is_whole_again() {
        let mut budgets = SenderBudgets::default();
        let start = Instant::now();
        for sender in 0..MAX_SENDERS {
            let at = start + Duration::from_secs(sender as u64);
            assert_eq!(budgets.spend(&format!("seat-{sender}"), at), Ok(()));
        }
        let full = start + Duration::from_secs(600);
        // The first sender's notice leaves its hour at `start + HOUR`.
        assert_eq!(
            budgets.spend("seat-new", full),
            Err(HOUR - Duration::from_secs(600))
        );
        // A sender that has a budget keeps its own.
        assert_eq!(budgets.spend("seat-3", full), Ok(()));
        assert_eq!(budgets.spend("seat-new", start + HOUR), Ok(()));
        assert_eq!(budgets.senders.len(), MAX_SENDERS);
    }

    #[test]
    fn a_budget_whole_again_is_forgotten() {
        let mut budgets = SenderBudgets::default();
        let start = Instant::now();
        assert_eq!(budgets.spend("seat-a", start), Ok(()));
        assert_eq!(budgets.spend("seat-b", start + HOUR), Ok(()));
        assert_eq!(budgets.senders.keys().collect::<Vec<_>>(), ["seat-b"]);
    }

    #[test]
    fn a_new_sender_waits_until_a_budget_is_refilled_and_out_of_its_hour() {
        let pace = Pace {
            burst: 1,
            refill: 2 * HOUR,
            hourly: 100,
        };
        let mut budgets = SenderBudgets::new(pace);
        let start = Instant::now();
        for sender in 0..MAX_SENDERS {
            assert_eq!(budgets.spend(&format!("seat-{sender}"), start), Ok(()));
        }
        // Each notice leaves its hour at `start + HOUR`, but its token comes
        // back only at `start + 2 h`.
        let later = start + Duration::from_secs(4);
        assert_eq!(
            budgets.spend("seat-new", later),
            Err(2 * HOUR - Duration::from_secs(4))
        );
    }
}
