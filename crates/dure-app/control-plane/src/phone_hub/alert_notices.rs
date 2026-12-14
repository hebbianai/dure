//! How the owner sends a notice (`dure notify`) to the phones: apart from
//! every other alert, and in memory only (#1246 S3 PR 7, design 6).
//!
//! - Nothing of a notice is recorded: not in `pending`, not in `sent`, and
//!   the record is not written for it. So a notice cannot push an approval
//!   out of `pending`, and a restart leaves none behind.
//! - The task that raises it tries again, only the phones that failed, at the
//!   owner's backoff or when the service asks, for at most
//!   [`TRIES_FOR`]. A notice's push is old by then.
//! - At most [`SENDS_AT_ONCE`] are sent at once, so the other send slots stay
//!   free for approvals while the service is slow.

use super::{AlertOwner, retry_wait_ms};
use dure_hub_protocol::push::PushKind;
use dure_phone_hub::alerts::{AgentFacts, Alert, AlertRules, Occasion, Raised, held_by_rules};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::push::{self, Delivery, PushService};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

/// How many notices may wait for a phone at once.
pub(super) const MAX_WAITING: usize = 16;
/// How many notices dealt with are remembered, so none is sent twice.
const MAX_REMEMBERED: usize = 64;
/// How many notices are sent at once, of the hub's 8 send slots.
pub(super) const SENDS_AT_ONCE: usize = 2;
/// How long a notice is tried.
pub(super) const TRIES_FOR: Duration = Duration::from_secs(5 * 60);

/// The notices the owner deals with, by event id.
#[derive(Default)]
pub(super) struct Notices {
    waiting: HashSet<String>,
    /// The newest last.
    remembered: VecDeque<String>,
}

pub(super) fn sends() -> tokio::sync::Semaphore {
    tokio::sync::Semaphore::new(SENDS_AT_ONCE)
}

/// A notice waiting for its phones. Once dropped, it is remembered as dealt
/// with.
struct WaitingNotice<'a> {
    owner: &'a AlertOwner,
    event_id: String,
}

impl Drop for WaitingNotice<'_> {
    fn drop(&mut self) {
        let mut state = self.owner.state();
        let notices = &mut state.notices;
        notices.waiting.remove(&self.event_id);
        notices
            .remembered
            .push_back(std::mem::take(&mut self.event_id));
        while notices.remembered.len() > MAX_REMEMBERED {
            notices.remembered.pop_front();
        }
    }
}

impl AlertOwner {
    /// Send the notice `alert` to the paired phones that take messages, once
    /// each, and try again those it did not reach. Returns once every phone
    /// is dealt with or the notice is too old to try. The person's rules hold
    /// a notice back as they hold the watch's alerts, given what is known of
    /// the agent (`facts`).
    pub(crate) async fn raise_notice(
        &self,
        registry: Arc<DeviceRegistry>,
        push: Arc<PushService>,
        alert: Alert,
        facts: AgentFacts,
    ) -> Raised {
        if !matches!(alert.occasion, Occasion::Notice(_)) {
            return Raised::Failed("Only a notice is sent within its budget".into());
        }
        let rules: AlertRules = {
            let state = self.state();
            if state.closed {
                return Raised::NotHosted;
            }
            state.record.rules
        };
        if let Some(held) = held_by_rules(&alert.occasion, facts, rules) {
            return Raised::Held(held);
        }
        let _waiting = match self.wait_for_phones(&alert.event_id) {
            Ok(waiting) => waiting,
            Err(raised) => return raised,
        };
        let started = tokio::time::Instant::now();
        let mut done: HashSet<String> = HashSet::new();
        let mut phones = 0;
        let mut tries = 0;
        // A phone the service refused for good, which the result names.
        let mut refused: Option<String> = None;
        loop {
            if self.state().closed {
                return Raised::NotHosted;
            }
            let wanting = match registry.load() {
                Ok(devices) => devices
                    .into_iter()
                    .filter(|device| {
                        device
                            .push
                            .as_ref()
                            .is_some_and(|s| s.accepts(PushKind::Message))
                    })
                    .collect::<Vec<_>>(),
                Err(error) => return Raised::Failed(error.to_string()),
            };
            if wanting.is_empty() && tries == 0 {
                return Raised::NoPhone;
            }
            let (mut later, mut now) = (HashSet::new(), HashSet::new());
            for device in wanting {
                if done.contains(&device.device_id) {
                    continue;
                }
                // With no service at all, sending refuses each phone for good.
                if !device.registered && push.configured() {
                    later.insert(device.device_id);
                } else {
                    now.insert(device.device_id);
                }
            }
            let mut delivered = Vec::new();
            if !now.is_empty() {
                let Ok(_send) = self.notice_sends.acquire().await else {
                    return Raised::Failed("Phone notification delivery stopped".into());
                };
                match push::deliver_alert(
                    Arc::clone(&registry),
                    Arc::clone(&push),
                    alert.push_event(),
                    alert.provider(),
                    Some(now),
                )
                .await
                {
                    Ok(answers) => delivered = answers,
                    Err(why) => return Raised::Failed(why),
                }
            }
            // The service has not taken these yet: tried again as if it had
            // not answered.
            delivered.extend(later.into_iter().map(|id| (id, Delivery::not_taken())));
            phones += delivered
                .iter()
                .filter(|(_, delivery)| *delivery == Delivery::Delivered)
                .count();
            refused = refused.or_else(|| {
                delivered.iter().find_map(|(_, delivery)| match delivery {
                    Delivery::Refused(why) => Some(why.clone()),
                    _ => None,
                })
            });
            let later_why = delivered.iter().find_map(|(_, delivery)| match delivery {
                Delivery::Later { why, .. } => Some(why.clone()),
                _ => None,
            });
            let retry_after = delivered.iter().find_map(|(_, delivery)| match delivery {
                Delivery::Later { retry_after, .. } => Some(*retry_after),
                _ => None,
            });
            done.extend(
                delivered
                    .iter()
                    .filter(|(_, delivery)| delivery.settled())
                    .map(|(device, _)| device.clone()),
            );
            let Some(retry_after) = retry_after else {
                return refused.map_or(Raised::Sent { phones }, Raised::Failed);
            };
            tries += 1;
            let wait = retry_after.unwrap_or(Duration::from_millis(retry_wait_ms(tries)));
            if started.elapsed() + wait > TRIES_FOR {
                return Raised::Failed(
                    later_why.unwrap_or_else(|| "The notice was not sent in time".into()),
                );
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// Takes `event_id` as waiting for its phones, unless it is already, or
    /// was dealt with, or too many others wait.
    fn wait_for_phones(&self, event_id: &str) -> Result<WaitingNotice<'_>, Raised> {
        let mut state = self.state();
        let notices = &mut state.notices;
        if notices.waiting.contains(event_id) || notices.remembered.iter().any(|id| id == event_id)
        {
            return Err(Raised::AlreadySent);
        }
        if notices.waiting.len() >= MAX_WAITING {
            return Err(Raised::Failed("Too many notices wait for a phone".into()));
        }
        notices.waiting.insert(event_id.to_string());
        Ok(WaitingNotice {
            owner: self,
            event_id: event_id.to_string(),
        })
    }
}
