//! A flood on the team id's pre-auth pool: strangers who know the id dial it
//! and never say hello (the amendment's H4, contract 9.1 and 9.2).
//!
//! Each stranger holds its connection until the host drops it, then dials
//! again after a pause, as many sockets as the flood has.

use super::{Watcher, answered, ask_hello, retrying};
use crate::device::Device;
use crate::report::Report;
use crate::under_test::{HostUnderTest, Member};
use dure_hub_client::HubAddress;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const SCENARIO: &str = "a flood on the pre-auth pool";

pub const MEMBERS_REACH: &str = "members reach the host while strangers flood its team id";
pub const OWNER_REACHES: &str = "the owner reaches the host while strangers flood its team id";
pub const WATCH_SURVIVES: &str = "a member's watch opened before the flood stays open through it";
pub const MEMBERS_RECOVER: &str = "once the flood stops, every member is answered at the first try";

/// How hard the strangers press.
#[derive(Clone, Copy, Debug)]
pub struct Flood {
    /// Connections held at once. Fewer than the relay's 64 per server id,
    /// so what turns a member away is the host and not the relay.
    pub strangers: usize,
    /// How long a stranger waits to dial again once dropped.
    pub pause: Duration,
}

impl Default for Flood {
    fn default() -> Self {
        Self {
            strangers: 24,
            pause: Duration::from_millis(200),
        }
    }
}

#[must_use]
pub fn run(host: &dyn HostUnderTest, flood: Flood) -> Report {
    let mut report = Report::new(SCENARIO);
    let members = [host.admit(), host.admit(), host.admit()];
    let owner = host.owner();
    let clocks = host.clocks();
    let flood_over = AtomicBool::new(false);

    let (settled, held, members_reach, owner_reaches) = thread::scope(|scope| {
        // The watch pings all through the flood, as an app's does, and is let
        // go however this scope ends: a panic here must not leave the scope
        // waiting for it.
        let flood_over = &flood_over;
        let let_go = Raise(flood_over);
        let held = Watcher::open(host, &members[0]).map(|mut watcher| {
            scope.spawn(move || watcher.hold(clocks.ping, || !flood_over.load(Ordering::SeqCst)))
        });

        // Once every stranger has dialled, the pool is as full as they can
        // make it. Everyone then tries at once, and has to be answered while
        // the first stranger may still have its first place. A host that
        // keeps strangers for as long as it keeps anyone silent turns every
        // member away until then, and would let them in right after.
        let by = Instant::now() + clocks.pre_auth * 5 / 6;
        let strangers = Strangers::start(host.team_address(), clocks.frame, flood);
        let settled = strangers.settle(by);
        let tries: Vec<_> = members
            .iter()
            .map(|member| scope.spawn(move || reach(host, member, by)))
            .collect();
        let owner_reaches = reach(host, &owner, by);
        let members_reach = tries
            .into_iter()
            .try_for_each(|attempt| attempt.join().expect("a member's attempt"));
        strangers.stop();

        drop(let_go);
        let held = held.map(|holding| holding.join().expect("the watch"));
        (settled, held, members_reach, owner_reaches)
    });
    // Nothing that happened is evidence if the flood never got going.
    let flooded = |seen: Result<(), String>| settled.clone().and(seen);
    report.check(MEMBERS_REACH, flooded(members_reach));
    report.check(OWNER_REACHES, flooded(owner_reaches));
    report.check(
        WATCH_SURVIVES,
        flooded(held.and_then(|held| match held.ended {
            Some(ending) => Err(format!("after {:?} the watch ended: {ending}", held.lasted)),
            None if held.longest_gap >= clocks.frame => {
                Err(format!("{:?} passed without a frame", held.longest_gap))
            }
            None => Ok(()),
        })),
    );
    report.check(
        MEMBERS_RECOVER,
        flooded(
            members
                .iter()
                .try_for_each(|member| answered(&ask_hello(host, member))),
        ),
    );
    report
}

/// `member` gets an answer from the host before `by`.
fn reach(host: &dyn HostUnderTest, member: &Member, by: Instant) -> Result<(), String> {
    retrying(by.saturating_duration_since(Instant::now()), || {
        answered(&ask_hello(host, member))?;
        match Instant::now().checked_duration_since(by) {
            None => Ok(()),
            Some(late) => Err(format!("answered {late:?} too late")),
        }
    })
    .map_err(|seen| format!("{}: {seen}", member.device_id()))
}

/// The flooding strangers: each a thread that dials, holds what it got until
/// the host drops it, and dials again. They leave when this is dropped.
pub struct Strangers {
    stop: Arc<AtomicBool>,
    /// Strangers whose first dial has come back, held or turned away.
    settled: Arc<AtomicUsize>,
    count: usize,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Strangers {
    /// Let `flood` loose on the host at `address`. Each dial waits at most
    /// `wait` for what comes back.
    #[must_use]
    pub fn start(address: &HubAddress, wait: Duration, flood: Flood) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let settled = Arc::new(AtomicUsize::new(0));
        let threads = (0..flood.strangers)
            .map(|_| {
                let device = Device::new(address);
                let (stop, settled) = (Arc::clone(&stop), Arc::clone(&settled));
                thread::spawn(move || {
                    let mut first = true;
                    while !stop.load(Ordering::SeqCst) {
                        let dialled = device.connect(wait);
                        if std::mem::take(&mut first) {
                            settled.fetch_add(1, Ordering::SeqCst);
                        }
                        if let Ok(mut session) = dialled {
                            // Ends when the host drops it; a frame from the
                            // host would end it too, and none comes before a
                            // hello.
                            while !stop.load(Ordering::SeqCst)
                                && matches!(session.poll(Duration::from_millis(50)), Ok(None))
                            {
                            }
                        }
                        thread::sleep(flood.pause);
                    }
                })
            })
            .collect();
        Self {
            stop,
            settled,
            count: flood.strangers,
            threads,
        }
    }

    /// Wait until every stranger's first dial has come back, and no longer
    /// than `by`.
    ///
    /// # Errors
    /// When it has not, and how many did.
    pub fn settle(&self, by: Instant) -> Result<(), String> {
        retrying(by.saturating_duration_since(Instant::now()), || {
            let settled = self.settled.load(Ordering::SeqCst);
            if settled >= self.count {
                Ok(())
            } else {
                Err(format!(
                    "the flood never got going: {settled} of {} strangers dialled",
                    self.count
                ))
            }
        })
    }

    /// Stop the flood and close its connections.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// A flood that is dropped without [`Strangers::stop`] stops too.
impl Drop for Strangers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Raises its flag when dropped.
struct Raise<'a>(&'a AtomicBool);

impl Drop for Raise<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}
