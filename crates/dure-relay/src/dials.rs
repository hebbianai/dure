//! The clients the relay has announced to their hub, until the hub answers.

use dure_hub_protocol::relay::{RelayHello, RelayUnavailable, encode_nonce};
use ring::rand::{SecureRandom as _, SystemRandom};
use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How many random bytes name a dial.
///
/// Holding the name is the right to answer for the hub, and the relay sends it
/// only on the hub's control connection. So it has to be unguessable.
const CONNECTION_ID_BYTES: usize = 16;

// The protocol promises at least 128 bits (`dure_hub_protocol::relay`).
const _: () = assert!(CONNECTION_ID_BYTES * 8 >= 128);

/// How a client's dial ends: with its hub's data connection, to be joined with
/// the client, or with the reason the relay turns the client away.
pub(crate) type Outcome = Result<TcpStream, RelayUnavailable>;

/// Every announced client that waits for its hub, by `connection_id`.
///
/// An answer for a client that isn't waiting here is dropped without a word:
/// one that expired, was answered already, was made up, or, for a decline, was
/// announced on another server. Telling these apart would show whoever tries
/// ids which of them were live.
#[derive(Default)]
pub(crate) struct Dials {
    waiting: Mutex<HashMap<String, Waiting>>,
}

struct Waiting {
    /// The server the client was announced on.
    server_id: String,
    /// The registration of that server the client was announced on, by its
    /// generation (`LiveHub::generation`).
    generation: usize,
    outcome: Sender<Outcome>,
}

/// One client's dial, from before its hub is called until the client stops
/// waiting. Dropping it forgets the dial, whichever way the client went.
pub(crate) struct Dial<'a> {
    dials: &'a Dials,
    connection_id: String,
    outcome: Receiver<Outcome>,
}

impl Dials {
    /// A new dial for a client of `server_id`, announced on its registration
    /// `generation`, or `None` when the system has no random bytes to name it.
    pub(crate) fn open(&self, server_id: &str, generation: usize) -> Option<Dial<'_>> {
        let connection_id = fresh_id()?;
        let (sender, outcome) = channel();
        self.lock().insert(
            connection_id.clone(),
            Waiting {
                server_id: server_id.to_string(),
                generation,
                outcome: sender,
            },
        );
        Some(Dial {
            dials: self,
            connection_id,
            outcome,
        })
    }

    /// A hub's data connection for the client it names.
    ///
    /// Its `server_id` is not compared: the relay never has, and a connection
    /// that takes another server's client gets nothing past the client's
    /// pinned TLS.
    pub(crate) fn accept(&self, hello: &RelayHello, data: TcpStream) {
        self.answer(hello, |_| true, Ok(data));
    }

    /// A hub won't serve the client it names, which hears that its server is
    /// busy.
    ///
    /// Holding the `connection_id` is the right to decline, as it is the right
    /// to accept. The decline names its own `server_id`, and nothing checks
    /// that against a registration, so matching it to the server the client
    /// was announced on is a consistency check: a decline that names the wrong
    /// server declines nothing.
    pub(crate) fn decline(&self, hello: &RelayHello) {
        self.answer(
            hello,
            |waiting| waiting.server_id == hello.server_id,
            Err(RelayUnavailable::Busy),
        );
    }

    /// The hub of `server_id` is gone: its registration `generation` ended, and
    /// no other registration took its place. Each client announced on it, or on
    /// a registration it replaced, hears that its computer is offline, as the
    /// next client does, and doesn't wait out the time a hub has to answer.
    ///
    /// A server's generations go up in the order it registered, so the ones
    /// below `generation` are the registrations it replaced, and one made since
    /// is above it and keeps its clients.
    pub(crate) fn hub_left(&self, server_id: &str, generation: usize) {
        // A send never blocks, so it can happen under the lock.
        self.lock().retain(|_, waiting| {
            let left = waiting.server_id == server_id && waiting.generation <= generation;
            if left {
                let _ = waiting.outcome.send(Err(RelayUnavailable::Offline));
            }
            !left
        });
    }

    fn answer(
        &self,
        hello: &RelayHello,
        from_its_hub: impl FnOnce(&Waiting) -> bool,
        outcome: Outcome,
    ) {
        let Some(connection_id) = hello.connection_id.as_deref() else {
            return;
        };
        let taken = {
            let mut waiting = self.lock();
            match waiting.get(connection_id) {
                Some(dial) if from_its_hub(dial) => waiting.remove(connection_id),
                _ => None,
            }
        };
        // A client that stopped waiting in between drops the answer, and with
        // it the hub's socket.
        if let Some(dial) = taken {
            let _ = dial.outcome.send(outcome);
        }
    }

    /// Every change inserts or removes whole entries, so the map is whole even
    /// if a holder panicked.
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Dial<'_> {
    /// What the relay tells the hub, which the hub's answer names.
    pub(crate) fn connection_id(&self) -> &str {
        &self.connection_id
    }

    /// How the dial ended, or [`RelayUnavailable::Timeout`] when nothing ended
    /// it within `timeout`. The dial is over then: a later answer finds nothing.
    pub(crate) fn wait(self, timeout: Duration) -> Outcome {
        self.outcome
            .recv_timeout(timeout)
            .unwrap_or(Err(RelayUnavailable::Timeout))
    }
}

impl Drop for Dial<'_> {
    fn drop(&mut self) {
        self.dials.lock().remove(&self.connection_id);
    }
}

fn fresh_id() -> Option<String> {
    let mut bytes = [0u8; CONNECTION_ID_BYTES];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(encode_nonce(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::relay::{RELAY_PROTOCOL_VERSION, RelayRole, decode_nonce};

    fn declining(server_id: &str, connection_id: &str) -> RelayHello {
        RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role: RelayRole::HubDecline,
            server_id: server_id.to_string(),
            connection_id: Some(connection_id.to_string()),
        }
    }

    #[test]
    fn a_decline_that_names_another_server_does_not_use_up_the_dial() {
        let dials = Dials::default();
        let dial = dials.open("server", 0).expect("a dial");
        let connection_id = dial.connection_id().to_string();

        dials.decline(&declining("another server", &connection_id));
        dials.decline(&declining("server", &connection_id));

        assert!(matches!(
            dial.wait(Duration::ZERO),
            Err(RelayUnavailable::Busy)
        ));
    }

    #[test]
    fn a_decline_from_another_server_leaves_the_client_waiting() {
        let dials = Dials::default();
        let dial = dials.open("server", 0).expect("a dial");

        dials.decline(&declining("another server", dial.connection_id()));

        assert!(matches!(
            dial.wait(Duration::ZERO),
            Err(RelayUnavailable::Timeout)
        ));
    }

    /// A hub that left turns away the clients announced on its registration and
    /// on the ones it replaced. A registration made since keeps its clients
    /// waiting, and so does another server.
    #[test]
    fn a_hub_that_left_turns_away_only_the_clients_announced_on_it() {
        let dials = Dials::default();
        let replaced = dials.open("server", 1).expect("a dial");
        let left = dials.open("server", 2).expect("a dial");
        let since = dials.open("server", 3).expect("a dial");
        let another = dials.open("another server", 1).expect("a dial");

        dials.hub_left("server", 2);

        for turned_away in [replaced, left] {
            assert!(matches!(
                turned_away.wait(Duration::ZERO),
                Err(RelayUnavailable::Offline)
            ));
        }
        for waiting in [since, another] {
            assert!(matches!(
                waiting.wait(Duration::ZERO),
                Err(RelayUnavailable::Timeout)
            ));
        }
        assert!(dials.lock().is_empty());
    }

    /// The relay runs for months, and a client that stopped waiting must not
    /// leave its dial behind.
    #[test]
    fn a_dial_is_forgotten_when_its_client_stops_waiting() {
        let dials = Dials::default();
        let answered = dials.open("server", 0).expect("a dial");
        dials.decline(&declining("server", answered.connection_id()));
        let unanswered = dials.open("server", 0).expect("a dial");

        assert!(matches!(
            answered.wait(Duration::ZERO),
            Err(RelayUnavailable::Busy)
        ));
        assert!(matches!(
            unanswered.wait(Duration::ZERO),
            Err(RelayUnavailable::Timeout)
        ));
        assert!(dials.lock().is_empty());
    }

    #[test]
    fn a_dial_is_named_by_128_random_bits() {
        let dials = Dials::default();
        let first = dials.open("server", 0).expect("a dial");
        let second = dials.open("server", 0).expect("a dial");

        let named = decode_nonce(first.connection_id()).expect("base64");
        assert_eq!(named.len() * 8, 128);
        assert_ne!(first.connection_id(), second.connection_id());
    }
}
