//! The remote boxes' rows, remembered per box, so a catalog never waits long
//! on one that is asleep or out of reach.
//!
//! Every catalog a phone reads, the 2 s poll included, lists each remote box in
//! the desktop's sidebar. Asked inline, one sleeping box held every catalog for
//! its whole listing budget, and was dialed again on the next poll. Here each
//! box has one refresh at a time, which every catalog joins:
//!
//! - a box that has answered before is waited on briefly, and otherwise read
//!   from its last answer while the refresh finishes on its own;
//! - a box whose last answer was a failure is read from that failure for a
//!   while, then refreshed without anyone waiting on it;
//! - only a box never asked before is waited on for the whole of `within`.
//!
//! The rows a catalog carries stay the box's own: they are its last answer,
//! never invented, and the box goes on being asked.

use super::host::{ListedBox, RemoteBoxes, RemoteGateway};
use super::layout::RemoteHost;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a catalog waits for and keeps a remote box's answer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timing {
    /// How long a catalog waits for a refresh of a box that answered before.
    pub answer_wait: Duration,
    /// How long a box that failed is read from its failure before it is asked
    /// again.
    pub failure_hold: Duration,
    /// How long one refresh may take.
    pub refresh_budget: Duration,
}

const TIMING: Timing = Timing {
    answer_wait: Duration::from_millis(1_500),
    failure_hold: Duration::from_secs(30),
    refresh_budget: super::server::REMOTE_LIST_BUDGET,
};

/// [`RemoteBoxes`] whose rows are remembered per box; see the module.
pub struct RemoteRows {
    boxes: Arc<dyn RemoteBoxes>,
    timing: Timing,
    known: Arc<Known>,
}

#[derive(Default)]
struct Known {
    boxes: Mutex<HashMap<String, Remembered>>,
    answered: Condvar,
    /// Names each refresh, so a late answer from one that was given up on,
    /// or that asked a box since reached another way, is told apart.
    refreshes: AtomicU64,
}

struct Remembered {
    /// The box as it was last asked: one reached another way is a new box.
    host: RemoteHost,
    last: Option<Answer>,
    refreshing: Option<Refresh>,
    /// Refreshes finished, so a waiter can tell that its own one answered.
    answers: u64,
}

/// The refresh out for a box.
struct Refresh {
    name: u64,
    since: Instant,
}

struct Answer {
    rows: Result<ListedBox, String>,
    at: Instant,
}

impl RemoteRows {
    #[must_use]
    pub fn new(boxes: Arc<dyn RemoteBoxes>) -> Self {
        Self::with_timing(boxes, TIMING)
    }

    pub(crate) fn with_timing(boxes: Arc<dyn RemoteBoxes>, timing: Timing) -> Self {
        Self {
            boxes,
            timing,
            known: Arc::default(),
        }
    }

    /// Forgets every box: what it last said is too old to go by.
    pub(crate) fn forget(&self) {
        self.known.lock().clear();
    }

    /// Asks `host` on a thread of its own, within the refresh budget, and
    /// keeps what it says for the catalogs that follow.
    fn refresh(&self, host: RemoteHost, name: u64) -> std::io::Result<()> {
        let boxes = Arc::clone(&self.boxes);
        let known = Arc::clone(&self.known);
        let budget = self.timing.refresh_budget;
        std::thread::Builder::new()
            .name("hub-remote-rows".to_string())
            .spawn(move || {
                let rows = catch_unwind(AssertUnwindSafe(|| boxes.catalog(&host, budget)))
                    .unwrap_or_else(|_| Err("remote catalog task stopped".to_string()));
                known.answer(&host.id, name, rows);
            })
            .map(drop)
    }

    /// Whether `remembered` needs a refresh started: none is out, or the one
    /// out has run past twice its budget and is given up on.
    fn due(&self, remembered: &Remembered) -> bool {
        remembered
            .refreshing
            .as_ref()
            .is_none_or(|refresh| refresh.since.elapsed() > self.timing.refresh_budget * 2)
    }
}

impl Known {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Remembered>> {
        self.boxes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps a refresh's answer, if it is still the one out for that box.
    fn answer(&self, id: &str, name: u64, rows: Result<ListedBox, String>) {
        let mut boxes = self.lock();
        let current = |remembered: &&mut Remembered| {
            remembered
                .refreshing
                .as_ref()
                .is_some_and(|refresh| refresh.name == name)
        };
        if let Some(remembered) = boxes.get_mut(id).filter(current) {
            remembered.answered(rows);
        }
        self.answered.notify_all();
    }
}

impl RemoteRows {
    /// The exact session `target` names on the box `host_id`, from the rows
    /// that box last answered, at the terminal the phone is attached to. A
    /// paste names its session by the row it was pasted from, so this asks
    /// nothing and waits for nothing.
    pub fn listed_fence(
        &self,
        host_id: &str,
        target: &crate::session_file::PasteTarget,
    ) -> Option<hmux_client::SessionFence> {
        let boxes = self.known.lock();
        match &boxes.get(host_id)?.last {
            Some(Answer {
                rows: Ok(listed), ..
            }) => crate::session_file::listed_fence(&listed.rows, target),
            _ => None,
        }
    }
}

impl RemoteBoxes for RemoteRows {
    fn takes_pastes(&self) -> bool {
        self.boxes.takes_pastes()
    }

    fn paste(
        &self,
        host: &RemoteHost,
        target: &crate::session_file::PasteTarget,
        image: &dure_hub_protocol::prompt_image::PromptImageHeader,
        picture: &[u8],
        until: Instant,
        permission: &crate::permission::PhonePermission,
    ) -> dure_hub_protocol::session_file::SessionFileResult {
        self.boxes
            .paste(host, target, image, picture, until, permission)
    }

    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<ListedBox, String> {
        let mut boxes = self.known.lock();
        let remembered = boxes
            .entry(host.id.clone())
            .and_modify(|known| {
                if known.host != *host {
                    *known = Remembered::new(host);
                }
            })
            .or_insert_with(|| Remembered::new(host));
        let wait = match &remembered.last {
            Some(Answer {
                rows: Err(detail),
                at,
            }) if at.elapsed() < self.timing.failure_hold => {
                return Err(detail.clone());
            }
            Some(Answer { rows: Err(_), .. }) => Duration::ZERO,
            Some(Answer { rows: Ok(_), .. }) => self.timing.answer_wait.min(within),
            None => within,
        };
        let waiting_for = remembered.answers;
        if self.due(remembered) {
            let name = self.known.refreshes.fetch_add(1, Ordering::Relaxed);
            remembered.refreshing = Some(Refresh {
                name,
                since: Instant::now(),
            });
            if let Err(error) = self.refresh(host.clone(), name) {
                remembered.answered(Err(error.to_string()));
            }
        }
        let until = Instant::now() + wait;
        loop {
            // Forgotten meanwhile: somebody else answers for it now.
            let Some(remembered) = boxes.get(&host.id) else {
                return Err(format!("{} did not answer in time", host.name));
            };
            let answered = remembered.answers > waiting_for;
            let left = until.saturating_duration_since(Instant::now());
            if answered || left.is_zero() {
                return match &remembered.last {
                    Some(answer) => answer.rows.clone(),
                    None => Err(format!("{} did not answer in time", host.name)),
                };
            }
            boxes = self
                .known
                .answered
                .wait_timeout(boxes, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn gateway(
        &self,
        host: &RemoteHost,
        writable: bool,
        asked: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        self.boxes.gateway(host, writable, asked)
    }
}

impl Remembered {
    fn new(host: &RemoteHost) -> Self {
        Self {
            host: host.clone(),
            last: None,
            refreshing: None,
            answers: 0,
        }
    }

    fn answered(&mut self, rows: Result<ListedBox, String>) {
        self.last = Some(Answer {
            rows,
            at: Instant::now(),
        });
        self.refreshing = None;
        self.answers += 1;
    }
}

#[cfg(test)]
#[path = "remote_rows_tests.rs"]
mod tests;
