//! How many notices (`dure notify`) each sender may send. The app admits its
//! notices by it (`src-tauri/src/agent_notice.rs`). The text rules are the
//! protocol's (`dure_hub_protocol::notice`), since the phone applies them too.
//!
//! A sender names itself within the same OS user, so a budget is fairness
//! between senders, not a bound on all of them together.

use std::collections::{HashMap, VecDeque};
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

    /// Spends one notice at `now`, or says how long until one is allowed.
    fn spend(&mut self, pace: Pace, now: Instant) -> Result<(), Duration> {
        let token_wait = if self.tokens > 0 {
            Duration::ZERO
        } else {
            (self.refill_from + pace.refill).saturating_duration_since(now)
        };
        let hour_wait = match self.spent.front() {
            Some(&oldest) if self.spent.len() >= pace.hourly => {
                (oldest + HOUR).saturating_duration_since(now)
            }
            _ => Duration::ZERO,
        };
        let wait = token_wait.max(hour_wait);
        if !wait.is_zero() {
            return Err(wait);
        }
        self.tokens -= 1;
        self.spent.push_back(now);
        Ok(())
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
        let pace = self.pace;
        // Budgets that have fully recovered are the same as new ones; dropping
        // them keeps the table to the senders active in the last hour.
        self.senders.retain(|_, budget| {
            budget.settle(pace, now);
            !budget.is_fresh(pace)
        });
        if !self.senders.contains_key(sender) && self.senders.len() >= MAX_SENDERS {
            let wait = self
                .senders
                .values()
                .map(|budget| budget.fresh_in(pace, now))
                .min()
                .unwrap_or(Duration::ZERO);
            return Err(wait.max(Duration::from_millis(1)));
        }
        self.senders
            .entry(sender.to_string())
            .or_insert_with(|| Budget::new(pace, now))
            .spend(pace, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
