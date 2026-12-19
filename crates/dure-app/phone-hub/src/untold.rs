//! The phones this hub removed that have not been back to hear so.
//!
//! A removed phone is cut off at once, and is told when it connects again
//! ([`super::listener::end_unaccepted`]). Until then it may still list this
//! computer. Whoever takes the hub away for good can wait for that here, and
//! name to the person the phones that did not come.
//!
//! # What it can't say
//!
//! It is a list to name phones by, not a proof. A phone that was paired again
//! meanwhile holds a new token, so its old entry stays. Told means that the
//! answer left this computer, not that the phone read it.
//!
//! It lasts as long as this hub runs: the next one begins with nobody on it.
//! The device list remembers every removal itself, so a phone that comes later
//! hears of it all the same.

use super::devices::token_digest;
use super::pairing_codes::Revoked;
use serde::Serialize;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A removed phone, as the device list named it.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UntoldPhone {
    pub device_id: String,
    pub label: String,
}

/// The removed phones that have not heard of it yet, by the digest of their
/// token: the phones' connections strike them off, and the host reads them.
#[derive(Default)]
pub struct Untold(Mutex<Vec<(String, UntoldPhone)>>);

impl Untold {
    /// Removes phones with `remove` and notes them. One that comes back at that
    /// moment is struck off only after it was noted.
    pub fn removing<E>(&self, remove: impl FnOnce() -> Result<Revoked, E>) -> Result<Revoked, E> {
        let mut untold = self.phones();
        let revoked = remove()?;
        untold.extend(revoked.phones.iter().map(|phone| {
            let named = UntoldPhone {
                device_id: phone.device_id.clone(),
                label: phone.label.clone(),
            };
            (token_digest(&phone.token), named)
        }));
        Ok(revoked)
    }

    /// The phone that holds `token` heard that it was removed.
    pub(super) fn told(&self, token: &str) {
        let digest = token_digest(token);
        self.phones().retain(|(removed, _)| *removed != digest);
    }

    /// The phones that have not heard, the first removed first.
    #[must_use]
    pub fn list(&self) -> Vec<UntoldPhone> {
        self.phones()
            .iter()
            .map(|(_, phone)| phone.clone())
            .collect()
    }

    fn phones(&self) -> MutexGuard<'_, Vec<(String, UntoldPhone)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing_codes::Whom;
    use crate::test_hub::TestHub;
    use dure_hub_protocol::hello::{self, HubRequest};
    use std::sync::Arc;

    /// Only a phone that asked for its list, and for the removal notice, drops
    /// this computer. Its other requests, and a phone from before the notice, end
    /// just the same.
    #[test]
    fn a_phone_has_heard_once_its_own_list_was_refused_with_the_notice() {
        let untold = Arc::new(Untold::default());
        let hub = TestHub::start(|services| services.telling_removed(Arc::clone(&untold)));
        let registry = hub.registry();
        let other = registry.register("Another phone".into()).unwrap();
        let remove = |whom| untold.removing(|| hub.codes.revoke(registry, whom));
        assert!(!remove(Whom::One("device_of_nobody")).unwrap().any());
        assert_eq!(remove(Whom::Everyone).unwrap().phones.len(), 2);
        let names = || -> Vec<_> { untold.list().into_iter().map(|phone| phone.label).collect() };
        // Answered to its end, so whoever heard is struck off.
        let greet = |greeting: Vec<u8>| {
            assert!(hello::read_ack(&mut hub.send(&greeting)).is_err());
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let token = hub.token();
        greet(hello::encode_hello_for(token, HubRequest::Catalog).unwrap());
        greet(hello::encode_phone_hello_for("a stranger's", HubRequest::Catalog).unwrap());
        let chat = HubRequest::AgentChatWatchV1 {
            box_id: crate::test_hub::BOX_ID.into(),
            agent_id: "agent-1".into(),
        };
        greet(hello::encode_phone_hello_for(token, chat).unwrap());
        assert_eq!(names(), ["test phone", "Another phone"]);

        greet(hello::encode_phone_hello_for(token, HubRequest::Catalog).unwrap());
        assert_eq!(names(), ["Another phone"]);
        greet(hello::encode_phone_hello_for(&other.token, HubRequest::Catalog).unwrap());
        assert!(names().is_empty());
    }

    /// One that comes back while it is being removed is not named for ever.
    #[test]
    fn a_phone_told_while_it_is_removed_is_struck_off_after() {
        let untold = Arc::new(Untold::default());
        let hub = TestHub::start(|services| services);
        let token = hub.token().to_owned();
        let telling = std::cell::RefCell::new(None);
        let removed = untold.removing(|| {
            let revoked = hub.codes.revoke(hub.registry(), Whom::Everyone);
            let untold = Arc::clone(&untold);
            let token = token.clone();
            *telling.borrow_mut() = Some(std::thread::spawn(move || untold.told(&token)));
            std::thread::sleep(std::time::Duration::from_millis(50));
            revoked
        });
        assert_eq!(removed.unwrap().phones.len(), 1);
        telling.into_inner().unwrap().join().unwrap();
        assert!(untold.list().is_empty());
    }
}
