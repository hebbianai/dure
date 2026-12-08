//! A flood on the team id's pre-auth pool: strangers who know the id dial it
//! and never say hello (the amendment's H4, contract 9.1 and 9.2).
//!
//! Each stranger holds its connection until the host drops it, then dials
//! again after a pause, as many sockets as the flood has.

use super::{Watcher, answered, ask_hello, retrying};
use crate::device::Device;
use crate::report::Report;
use crate::under_test::{HostUnderTest, Member};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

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
    /// How long a member keeps trying during the flood.
    pub patience: Duration,
}

impl Default for Flood {
    fn default() -> Self {
        Self {
            strangers: 24,
            pause: Duration::from_millis(200),
            patience: Duration::from_secs(20),
        }
    }
}

#[must_use]
pub fn run(host: &dyn HostUnderTest, flood: Flood) -> Report {
    let mut report = Report::new(SCENARIO);
    let members = [host.admit(), host.admit(), host.admit()];
    let owner = host.owner();
    let watch = Watcher::open(host, &members[0]);

    let strangers = Strangers::start(host, flood);
    strangers.wait_until_held(flood.strangers, host.clocks().frame);

    // Everyone tries at once, so all of them try while the same strangers
    // hold their places.
    let (members_reach, owner_reaches) = thread::scope(|scope| {
        let members = scope.spawn(|| {
            let tries: Vec<_> = members
                .iter()
                .map(|member| scope.spawn(move || reach(host, member, flood.patience)))
                .collect();
            tries
                .into_iter()
                .try_for_each(|attempt| attempt.join().expect("a member's attempt"))
        });
        let owner = reach(host, &owner, flood.patience);
        (members.join().expect("the members' attempts"), owner)
    });
    report.check(MEMBERS_REACH, members_reach);
    report.check(OWNER_REACHES, owner_reaches);
    report.check(
        WATCH_SURVIVES,
        watch.and_then(|mut watch| {
            // The watch has to be open still, so a `quiet` or more has to come
            // within a frame's wait, and the watch must not have ended.
            watch.ping().map_err(|ending| format!("ping: {ending:?}"))?;
            match watch.poll(host.clocks().frame) {
                Ok(Some(_)) => Ok(()),
                Ok(None) => Err("nothing came within a frame's wait".to_string()),
                Err(ending) => Err(format!("the watch ended: {ending:?}")),
            }
        }),
    );

    let dials = strangers.stop();
    report.check(
        MEMBERS_RECOVER,
        if dials < flood.strangers {
            Err(format!("the flood dialled only {dials} times"))
        } else {
            members
                .iter()
                .try_for_each(|member| answered(&ask_hello(host, member)))
        },
    );
    report
}

/// `member` gets an answer from the host within `patience`.
fn reach(host: &dyn HostUnderTest, member: &Member, patience: Duration) -> Result<(), String> {
    retrying(patience, || answered(&ask_hello(host, member)))
        .map_err(|seen| format!("{}: {seen}", member.device_id()))
}

/// The flooding strangers: each a thread that dials, holds what it got until
/// the host drops it, and dials again.
struct Strangers {
    stop: Arc<AtomicBool>,
    /// Connections that are open now.
    held: Arc<AtomicUsize>,
    /// Dials made so far.
    dials: Arc<AtomicUsize>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Strangers {
    fn start(host: &dyn HostUnderTest, flood: Flood) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicUsize::new(0));
        let dials = Arc::new(AtomicUsize::new(0));
        let wait = host.clocks().frame;
        let threads = (0..flood.strangers)
            .map(|_| {
                let device = Device::new(host.team_address());
                let (stop, held, dials) =
                    (Arc::clone(&stop), Arc::clone(&held), Arc::clone(&dials));
                thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        dials.fetch_add(1, Ordering::SeqCst);
                        if let Ok(mut session) = device.connect(wait) {
                            held.fetch_add(1, Ordering::SeqCst);
                            // Ends when the host drops it; a frame from the
                            // host would end it too, and none comes before a
                            // hello.
                            while !stop.load(Ordering::SeqCst)
                                && matches!(session.poll(Duration::from_millis(50)), Ok(None))
                            {
                            }
                            held.fetch_sub(1, Ordering::SeqCst);
                        }
                        thread::sleep(flood.pause);
                    }
                })
            })
            .collect();
        Self {
            stop,
            held,
            dials,
            threads,
        }
    }

    /// Wait until `count` connections were made at least once, at most
    /// `within`.
    fn wait_until_held(&self, count: usize, within: Duration) {
        let _ = retrying(within, || {
            if self.dials.load(Ordering::SeqCst) >= count && self.held.load(Ordering::SeqCst) > 0 {
                Ok(())
            } else {
                Err(String::new())
            }
        });
    }

    /// Stop the flood and close its connections. Returns how many dials it
    /// made.
    fn stop(self) -> usize {
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads {
            let _ = thread.join();
        }
        self.dials.load(Ordering::SeqCst)
    }
}
