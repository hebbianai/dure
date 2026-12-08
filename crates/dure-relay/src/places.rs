//! How many clients each server has at this relay.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The clients of every server, counted by `server_id`.
///
/// The count belongs to the `server_id` and not to one registration: a pair
/// outlives the control connection it was made through, and a hub that
/// reconnects would otherwise start again from zero.
pub(crate) struct ClientPlaces {
    per_server: usize,
    taken: Mutex<HashMap<String, usize>>,
}

/// One client's place, held from before its hub is called until its pair has
/// ended. Dropping it gives the place back, whichever way the client went.
pub(crate) struct ClientPlace<'a> {
    places: &'a ClientPlaces,
    server_id: &'a str,
}

impl ClientPlaces {
    pub(crate) fn new(per_server: usize) -> Self {
        Self {
            per_server,
            taken: Mutex::default(),
        }
    }

    /// A place with this server, or `None` when all of them are taken.
    pub(crate) fn take<'a>(&'a self, server_id: &'a str) -> Option<ClientPlace<'a>> {
        let mut taken = self.lock();
        let clients = taken.get(server_id).copied().unwrap_or(0);
        if clients >= self.per_server {
            return None;
        }
        taken.insert(server_id.to_string(), clients + 1);
        Some(ClientPlace {
            places: self,
            server_id,
        })
    }

    /// A count is one number, so it is whole even if a holder panicked.
    fn lock(&self) -> MutexGuard<'_, HashMap<String, usize>> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for ClientPlace<'_> {
    fn drop(&mut self) {
        let mut taken = self.places.lock();
        match taken.get_mut(self.server_id) {
            Some(clients) if *clients > 1 => *clients -= 1,
            _ => {
                taken.remove(self.server_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_given_back_is_the_next_clients() {
        let places = ClientPlaces::new(2);
        let first = places.take("server").expect("the first place");
        let _second = places.take("server").expect("the second place");
        assert!(places.take("server").is_none());

        drop(first);
        let _third = places.take("server").expect("the place given back");
        assert!(places.take("server").is_none());
    }

    /// The relay runs for months and every paired computer passes through it.
    #[test]
    fn a_server_without_clients_is_forgotten() {
        let places = ClientPlaces::new(2);
        let held = [places.take("server"), places.take("server")];
        assert_eq!(places.lock().len(), 1);

        drop(held);
        assert!(places.lock().is_empty());
    }
}
