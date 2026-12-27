//! Which phones this hub told of an alert (#2247).
//!
//! A phone paired with a full Host's own hub also hears of that Host's agents
//! from its person's computers. Before a computer alerts such a phone it asks
//! the Host's hub whether the phone has the alert from there, by the event id
//! both give it ([`AlertOwner::told`]), and leaves its own copy out only then.
//!
//! What counts is what the push service took, never what was only tried, held
//! by a rule or settled: the computer sends anything else itself. One thing
//! more counts: an agent's message whose push waits for a desktop's read
//! (#2968), for the phones registered with the push service, which this hub
//! sends it to unless the person reads it there. It is kept in memory alone.
//! After a restart a computer is told of nothing and sends its copy: a
//! duplicate, never a missed alert, but for such a push: one this hub held
//! when it stopped, or the push service refused, reaches nobody.

use super::{AlertOwner, State};
use dure_phone_hub::push::Delivery;
use std::collections::{BTreeSet, VecDeque};

/// How many alerts this remembers the phones of, the newest. A computer asks
/// within seconds of an alert.
const MAX_TOLD: usize = 128;

/// The alerts the push service took, by event id, each with the phones it
/// took it for. The newest last.
#[derive(Default)]
pub(super) struct Told(VecDeque<(String, BTreeSet<String>)>);

impl Told {
    fn add(&mut self, event_id: &str, phones: impl Iterator<Item = String>) {
        let at = self.0.iter().position(|(told, _)| told == event_id);
        let (_, mut told) = at
            .and_then(|at| self.0.remove(at))
            .unwrap_or_else(|| (String::new(), BTreeSet::new()));
        told.extend(phones);
        self.0.push_back((event_id.to_owned(), told));
        while self.0.len() > MAX_TOLD {
            self.0.pop_front();
        }
    }

    fn of(&self, event_id: &str, phones: &[String]) -> Vec<String> {
        let told = self.0.iter().find(|(told, _)| told == event_id);
        phones
            .iter()
            .filter(|phone| told.is_some_and(|(_, told)| told.contains(*phone)))
            .cloned()
            .collect()
    }
}

impl State {
    /// Whether `event_id` is being sent now, as an episode or as a notice.
    fn sends(&self, event_id: &str) -> bool {
        self.in_flight.contains(event_id) || self.notices.waits(event_id)
    }
}

impl AlertOwner {
    /// The push service answered for the phones in `outcome`.
    pub(super) fn note_told(&self, event_id: &str, outcome: &[(String, Delivery)]) {
        use crate::backend_log::{
            self,
            event::{AlertUnsent, phone_alert_not_sent},
        };
        for (_, delivery) in outcome {
            if *delivery == Delivery::UnsupportedKind {
                backend_log::record(phone_alert_not_sent(AlertUnsent::UnsupportedKind));
            }
        }
        let mut took = outcome
            .iter()
            .filter(|(_, delivery)| *delivery == Delivery::Delivered)
            .map(|(phone, _)| phone.clone())
            .peekable();
        if took.peek().is_some() {
            self.state().told.add(event_id, took);
            self.landed.notify_waiters();
        }
    }

    /// This hub sends `event_id` to `phones` once a desktop's wait is over,
    /// unless the person read it there meanwhile ([`super::held_pushes`]).
    pub(crate) fn note_held(&self, event_id: &str, phones: &[String]) {
        self.state().told.add(event_id, phones.iter().cloned());
        self.landed.notify_waiters();
    }

    /// Which of `phones` have `event_id` from this hub by now.
    pub(crate) fn told_by_now(&self, event_id: &str, phones: &[String]) -> Vec<String> {
        self.state().told.of(event_id, phones)
    }

    /// Which of `phones` have `event_id` from this hub, once none of them is
    /// still being sent it. The caller bounds the wait.
    pub(crate) async fn told(&self, event_id: &str, phones: &[String]) -> Vec<String> {
        loop {
            let landed = self.landed.notified();
            tokio::pin!(landed);
            // Before looking, so nothing that lands meanwhile is missed.
            landed.as_mut().enable();
            {
                let state = self.state();
                let told = state.told.of(event_id, phones);
                if told.len() == phones.len() || !state.sends(event_id) {
                    return told;
                }
            }
            landed.await;
        }
    }
}
