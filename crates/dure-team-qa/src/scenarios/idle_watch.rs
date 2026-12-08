//! A watch on which nothing happens for longer than the relay lets a
//! direction be silent (contract 9.3: `quiet`, `ping` and their deadlines).

use super::Watcher;
use crate::device::Ending;
use crate::line::End;
use crate::report::Report;
use crate::under_test::HostUnderTest;
use std::time::{Duration, Instant};

pub const SCENARIO: &str = "a watch idle past the relay's cut";

pub const OUTLIVES_RELAY_CUT: &str = "a pinging member's watch outlives the relay's idle cut";
pub const QUIET_IN_TIME: &str = "on a watch where nothing happens, the host writes quiet once it has written nothing for a while";
pub const SILENT_CLIENT_ENDED: &str =
    "the host ends a watch whose client never pings, with close_notify, after its deadline";

#[must_use]
pub fn run(host: &dyn HostUnderTest) -> Report {
    let mut report = Report::new(SCENARIO);
    let member = host.admit();
    let clocks = host.clocks();

    let (outlived, longest_gap) = match Watcher::open(host, &member) {
        Ok(watcher) => pinging(
            watcher,
            clocks.relay_idle + clocks.relay_idle / 4,
            clocks.ping,
        ),
        Err(seen) => (Err(seen), None),
    };
    report.check(OUTLIVES_RELAY_CUT, outlived);
    report.check(
        QUIET_IN_TIME,
        match longest_gap {
            // `quiet` comes once the host has written nothing for that long.
            // Halfway from there to when a client gives up is late.
            Some(gap) if gap < (clocks.quiet + clocks.frame) / 2 => Ok(()),
            Some(gap) => Err(format!("{gap:?} passed without a frame")),
            None => Err("the watch did not run".to_string()),
        },
    );

    report.check(SILENT_CLIENT_ENDED, {
        let silent = Watcher::open(host, &member);
        silent.and_then(|mut watcher| {
            let opened = Instant::now();
            let (_, ending) = watcher.until_end(clocks.ping_timeout + clocks.frame);
            let lasted = opened.elapsed();
            match ending {
                Some(Ending::After(End::Closed)) if lasted >= clocks.ping_timeout => Ok(()),
                other => Err(format!("after {lasted:?} the watch ended {other:?}")),
            }
        })
    });
    report
}

/// Keep `watcher` open for `idle`, writing nothing but `ping` every `every`.
/// Returns whether it lasted, with a frame after the relay's cut would have
/// come, and the longest wait between two frames.
fn pinging(
    mut watcher: Watcher,
    idle: Duration,
    every: Duration,
) -> (Result<(), String>, Option<Duration>) {
    let started = Instant::now();
    let mut last_frame = Instant::now();
    let mut longest = Duration::ZERO;
    while started.elapsed() < idle {
        if let Err(ending) = watcher.ping() {
            return (
                Err(format!("after {:?}: {ending:?}", started.elapsed())),
                Some(longest),
            );
        }
        let next_ping = Instant::now() + every;
        while let Some(left) = next_ping.checked_duration_since(Instant::now()) {
            match watcher.poll(left) {
                Ok(Some(_)) => {
                    longest = longest.max(last_frame.elapsed());
                    last_frame = Instant::now();
                }
                Ok(None) => break,
                Err(ending) => {
                    return (
                        Err(format!("after {:?}: {ending:?}", started.elapsed())),
                        Some(longest.max(last_frame.elapsed())),
                    );
                }
            }
        }
    }
    let longest = longest.max(last_frame.elapsed());
    if last_frame.duration_since(started) < idle * 4 / 5 {
        return (
            Err(format!(
                "no frame came after {:?}",
                last_frame.duration_since(started)
            )),
            Some(longest),
        );
    }
    (Ok(()), Some(longest))
}
