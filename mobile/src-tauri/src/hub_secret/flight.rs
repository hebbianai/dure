//! One deadline starts at the native callback and survives the sole retry.
//! While the socket is opening or waiting for a reply, the native lifecycle
//! can still discard the entire input, including an entry queued for Rust.
use super::{hub_client, Header, HubEntry, Lost, Outgoing, Refusal, Zeroizing};
use dure_hub_client::{Closer, HubStream};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BUDGET: Duration = Duration::from_secs(20);

enum Body {
    Input(Zeroizing<Vec<u8>>),
    Packet(Outgoing),
}

pub(super) struct Flight {
    deadline: Instant,
    body: Mutex<Option<Body>>,
    socket: Mutex<Option<Closer>>,
}

impl Flight {
    pub(super) fn start(bytes: Zeroizing<Vec<u8>>) -> Arc<Self> {
        Self::until(bytes, Instant::now() + BUDGET)
    }

    fn until(bytes: Zeroizing<Vec<u8>>, deadline: Instant) -> Arc<Self> {
        let flight = Arc::new(Self {
            deadline,
            body: Mutex::new(Some(Body::Input(bytes))),
            socket: Mutex::new(None),
        });
        // A system name lookup can outlast the dial budget. The timer holds
        // no bytes and cannot keep a finished operation alive.
        let weak = Arc::downgrade(&flight);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep_until(deadline.into()).await;
            if let Some(active) = weak.upgrade() {
                active.cancel();
            }
        });
        flight
    }

    pub(super) fn cancel(&self) {
        let mut socket = self.socket.lock().unwrap_or_else(|e| e.into_inner());
        // Interrupt a blocked write before taking the body lock. Keep the
        // socket lock until the body is gone so a dial can't attach late.
        if let Some(handle) = socket.take() {
            handle.close();
        }
        self.body.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    pub(super) fn remaining(&self) -> Result<Duration, Lost> {
        if self.body.lock().map_err(|_| Lost)?.is_none() {
            return Err(Lost);
        }
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(Lost)
    }

    pub(super) fn prepare(&self, header: &Header) -> Result<(), Refusal> {
        let mut body = self.body.lock().map_err(|_| Refusal::TargetUnavailable)?;
        let Some(Body::Input(bytes)) = body.take() else {
            return Err(Refusal::TargetUnavailable);
        };
        *body = Some(Body::Packet(Outgoing::new(header, &bytes)?));
        Ok(())
    }

    pub(super) fn connect(&self, entry: &HubEntry) -> Result<HubStream, Lost> {
        let relay = entry
            .relay_endpoint
            .as_deref()
            .zip(entry.server_id.as_deref());
        let stream = hub_client::dial_within(relay, &entry.fingerprint, self.remaining()?)
            .map(dure_hub_client::opened)
            .map_err(|_| Lost)?;
        let mut socket = self.socket.lock().map_err(|_| Lost)?;
        self.remaining()?;
        *socket = Some(stream.closer().map_err(|_| Lost)?);
        Ok(stream)
    }

    pub(super) fn send(&self, out: &mut impl Write) -> Result<(), Lost> {
        let body = self.body.lock().map_err(|_| Lost)?;
        match body.as_ref() {
            Some(Body::Packet(packet)) if Instant::now() < self.deadline => {
                packet.send(out).map_err(|_| Lost)
            }
            _ => Err(Lost),
        }
    }
}

#[test]
fn an_expired_first_attempt_cannot_dial_or_send_a_second_time() {
    use super::tests::{marker, submission};
    let deadline = Instant::now() + Duration::from_millis(200);
    let flight = Flight::until(marker(), deadline);
    let mut attempts = 0;
    let outcome = super::submit(submission(), flight, |packet| {
        attempts += 1;
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        assert!(packet.send(&mut std::io::sink()).is_err());
        Err(Lost)
    });
    assert!(outcome == super::Outcome::Unknown);
    assert_eq!(attempts, 1);
}
