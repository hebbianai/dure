//! A watch on which nothing happens for longer than the relay lets a
//! direction be silent (contract 9.3: `quiet`, `ping` and their deadlines).

use super::Watcher;
use crate::device::Ending;
use crate::line::End;
use crate::report::Report;
use crate::under_test::{HostUnderTest, Member};
use std::time::Instant;

pub const SCENARIO: &str = "a watch idle past the relay's cut";

pub const OUTLIVES_RELAY_CUT: &str = "a pinging member's watch outlives the relay's idle cut";
pub const QUIET_IN_TIME: &str = "on a watch where nothing happens, the host writes quiet once it has written nothing for a while";
pub const SILENT_CLIENT_ENDED: &str =
    "the host ends a watch whose client never pings, after its deadline and not before";

#[must_use]
pub fn run(host: &dyn HostUnderTest) -> Report {
    let mut report = Report::new(SCENARIO);
    let member = host.admit();
    pinging(host, &member, &mut report);
    never_pinging(host, &member, &mut report);
    report
}

/// The rules about a watch whose client pings, without the wait for the host
/// to end one that never does. On the contract's clocks that wait alone is
/// five minutes.
#[must_use]
pub fn run_pinging(host: &dyn HostUnderTest) -> Report {
    let mut report = Report::new(SCENARIO);
    pinging(host, &host.admit(), &mut report);
    report
}

/// The rule about a watch whose client never pings, alone.
#[must_use]
pub fn run_never_pinging(host: &dyn HostUnderTest) -> Report {
    let mut report = Report::new(SCENARIO);
    never_pinging(host, &host.admit(), &mut report);
    report
}

fn pinging(host: &dyn HostUnderTest, member: &Member, report: &mut Report) {
    let clocks = host.clocks();
    // The longest the host may write nothing: halfway from when it owes `quiet`
    // to when a client gives up.
    let late = (clocks.quiet + clocks.frame) / 2;
    // Past the relay's cut by a quarter of it, and by at least that long, so
    // that a frame is due after the cut however the frames before it fell.
    let idle = clocks.relay_idle + (clocks.relay_idle / 4).max(late);
    let held = Watcher::open(host, member).map(|mut watcher| {
        let until = Instant::now() + idle;
        watcher.hold(clocks.ping, || Instant::now() < until)
    });
    report.check(
        OUTLIVES_RELAY_CUT,
        held.as_ref()
            .map_err(Clone::clone)
            .and_then(|held| match &held.ended {
                Some(ending) => Err(format!("after {:?}: {ending}", held.lasted)),
                None if held.last_frame < clocks.relay_idle => {
                    Err(format!("no frame came after {:?}", held.last_frame))
                }
                None => Ok(()),
            }),
    );
    report.check(
        QUIET_IN_TIME,
        match &held {
            Ok(held) if held.longest_gap < late => Ok(()),
            Ok(held) => Err(format!("{:?} passed without a frame", held.longest_gap)),
            Err(seen) => Err(seen.clone()),
        },
    );
}

fn never_pinging(host: &dyn HostUnderTest, member: &Member, report: &mut Report) {
    let clocks = host.clocks();
    report.check(SILENT_CLIENT_ENDED, {
        let silent = Watcher::open(host, member);
        silent.and_then(|mut watcher| {
            let opened = Instant::now();
            let (_, ending) = watcher.until_end(clocks.ping_timeout + clocks.frame);
            let lasted = opened.elapsed();
            // Either end: a watch that ends without a refusal says nothing
            // about why (contract 9.3), and the app comes back (9.4). The host
            // counts from a moment before this client could.
            let deadline = clocks.ping_timeout * 9 / 10;
            match ending {
                Some(Ending::After(End::Closed | End::Lost(_))) if lasted >= deadline => Ok(()),
                other => Err(format!("after {lasted:?} the watch ended {other:?}")),
            }
        })
    });
}
