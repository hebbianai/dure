//! Asks the push service again about each phone it has not taken.
//!
//! A phone's own sync asks once, while it is connected. The service may not
//! answer then, may refuse this computer until someone lists it, or may not
//! exist yet: a subscription is kept all the same. Until the service takes it
//! nothing is sent to that phone, and with no phone taken the watch does not
//! run (`Alerting::reaches_a_phone`), so the hub has to ask on its own. It
//! does so from the Host pass, which runs with or without the watch.
//!
//! Only a phone that was taken is remembered across backends
//! (`DeviceToken::alerted`). A refusal is kept here, in memory.
//!
//! A phone that has spoken V2 is never asked about here, whatever its last
//! answer was: asking would register it anew, and the service would send it
//! a challenge alert, a banner when Dure is not in front. Its own sync does
//! that, in the foreground (`dure_phone_hub::push`, #660 S3).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use dure_hub_protocol::push::PushSubscription;
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::identity::DeviceToken;
use dure_phone_hub::push::{self, PushService, Registration};

use super::alerts::retry_wait_ms;
use super::watch::Clock;

/// How long a refused phone waits. Someone has to change the service's mind,
/// as by listing this computer, and nobody tells the hub.
const REFUSED_WAIT_MS: u64 = 60 * 60 * 1000;

/// The phones the service has not taken, by device id.
#[derive(Default)]
pub(super) struct Registrations(Mutex<HashMap<String, Asked>>);

struct Asked {
    /// What was asked about. An answer about another one is none for it.
    subscription: PushSubscription,
    asking: bool,
    tries: u32,
    not_before_ms: u64,
}

impl Registrations {
    /// Ask about each of `phones` that takes alerts, is not taken, and is
    /// due: one request at a time for a phone, off the caller's thread.
    pub(super) fn ask(
        self: &Arc<Self>,
        registry: &Arc<DeviceRegistry>,
        push: &Arc<PushService>,
        phones: &[DeviceToken],
        clock: &Clock,
    ) {
        let now = clock();
        let mut asked = self.lock();
        asked.retain(|id, asked| {
            phones.iter().any(|phone| {
                phone.device_id == *id
                    && phone.alerted().is_none()
                    && phone.asked_by_computer()
                    && phone.push.as_ref() == Some(&asked.subscription)
            })
        });
        for phone in phones
            .iter()
            .filter(|phone| phone.alerted().is_none() && phone.asked_by_computer())
        {
            let Some(subscription) = &phone.push else {
                continue;
            };
            let entry = asked
                .entry(phone.device_id.clone())
                .or_insert_with(|| Asked {
                    subscription: subscription.clone(),
                    asking: false,
                    tries: 0,
                    not_before_ms: 0,
                });
            // No wait is longer than a refusal's: one that is comes from a
            // clock that was ahead, which is itself a reason to be refused.
            let wait = entry.not_before_ms.saturating_sub(now);
            if entry.asking || (1..=REFUSED_WAIT_MS).contains(&wait) {
                continue;
            }
            entry.asking = true;
            let (asking, clock) = (Arc::clone(self), Arc::clone(clock));
            let (registry, push, phone) = (Arc::clone(registry), Arc::clone(push), phone.clone());
            tokio::spawn(async move {
                let said = push::register_again(registry, push, phone.clone()).await;
                asking.heard(&phone, &said, clock());
            });
        }
    }

    fn heard(&self, phone: &DeviceToken, said: &Registration, now: u64) {
        let mut asked = self.lock();
        let Some(entry) = asked
            .get_mut(&phone.device_id)
            .filter(|entry| phone.push.as_ref() == Some(&entry.subscription))
        else {
            return;
        };
        entry.asking = false;
        let wait = match said {
            Registration::Taken => {
                asked.remove(&phone.device_id);
                return;
            }
            Registration::Unanswered(_) => {
                entry.tries += 1;
                retry_wait_ms(entry.tries)
            }
            Registration::Refused(_) => {
                entry.tries = 0;
                REFUSED_WAIT_MS
            }
        };
        entry.not_before_ms = now.saturating_add(wait);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Asked>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Once no request is on its way.
    #[cfg(test)]
    pub(super) async fn settled(&self) {
        while self.lock().values().any(|asked| asked.asking) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }
}
