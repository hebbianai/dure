//! How many files a process that hosts the hub may hold open, and the room it
//! makes for them.
//!
//! A process starts with the soft limit its parent gives it: 256 on macOS for
//! an app that launchd starts, 1024 on most Linux systems. Past it, every
//! `accept` and `open` of the process fails with `EMFILE`, whichever feature
//! asks. The hub's links alone can hold [`HUB_LINKS`] at once, beside what
//! the rest of the process holds, so a host raises its soft limit when it
//! starts ([`raise_at_startup`]): towards the hard limit, and to [`TARGET`]
//! at most.
//!
//! What the links hold is counted here from the places each one serves
//! (`places.rs`), and checked against [`TARGET`] when this crate builds. A link
//! that serves more, or holds more for each connection, has to fit there too.

use super::places::{Budget, PHONES, TEAM};
use super::relay_dial::MAX_DECLINES;
use super::trouble::{HubTrouble, report};
use std::fmt;

/// The soft limit a host asks for. A hard limit below it is kept: only a
/// privileged process may raise that.
const TARGET: libc::rlim_t = 4096;

/// What the rest of a hosting process may hold, besides the hub's links. The
/// desktop app held about 100 with many terminals open. The backend held
/// about 25 before Host subscriptions, which add up to 300 more (three
/// descriptors for each of at most 100 local Hosts).
const REST_OF_PROCESS: usize = 1024;

/// The most one phone's connection holds. An attach holds the most: its
/// socket, the clone the hub closes it by, three more for the stream's two
/// directions and their interrupt, and two pipes to its gateway process. That
/// is seven, and up to eleven while the gateway process starts.
const PHONE_CONNECTION: usize = 11;

/// The most one team member's connection holds: its socket, and the clone the
/// hub closes it by. What a member asks is answered from stores the host keeps
/// open, which count to the rest of the process.
const TEAM_CONNECTION: usize = 2;

/// What one of the hub's links can hold at once.
#[derive(Clone, Copy)]
struct Link {
    /// The connections it serves at a time.
    connections: usize,
    /// The most each of them holds.
    each: usize,
    /// The link's own, whatever it serves.
    own: usize,
}

impl Link {
    const fn through(places: Budget, each: usize, own: usize) -> Self {
        Self {
            connections: places.threads(),
            each,
            own,
        }
    }

    const fn most(self) -> usize {
        self.connections * self.each + self.own
    }
}

/// A relay link's own: its control connection, the clone a stop closes it by,
/// and the refusals it may be dialling.
const RELAY_OWN: usize = 2 + MAX_DECLINES;

/// The hub's links: the phones' relay link, and the team's, which the backend
/// hosts once it hosts organizations (#1433). Counting both covers a process
/// that hosts them all.
const LINKS: [Link; 2] = [
    // The phones' relay link.
    Link::through(PHONES, PHONE_CONNECTION, RELAY_OWN),
    // The team's relay link.
    Link::through(TEAM, TEAM_CONNECTION, RELAY_OWN),
];

/// The most the hub's links hold at once.
const HUB_LINKS: usize = {
    let mut total = 0;
    let mut link = 0;
    while link < LINKS.len() {
        total += LINKS[link].most();
        link += 1;
    }
    total
};

/// The soft limit a hosting process needs: the hub's links at their most,
/// beside the rest of the process.
const NEEDED: libc::rlim_t = (HUB_LINKS + REST_OF_PROCESS) as libc::rlim_t;

// Half of the target stays free beyond what is counted, for what the counts
// miss: a link restarted while the old one's connections still end, and the
// backend's screen link. A link that serves more has to count less, or raise
// the target.
const _: () = assert!(NEEDED * 2 <= TARGET);

/// A soft limit that is lower than what a hosting process needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct LowLimit {
    pub limit: u64,
    pub needed: u64,
}

impl LowLimit {
    fn of(soft: libc::rlim_t) -> Option<Self> {
        (soft < NEEDED).then_some(Self {
            limit: soft,
            needed: NEEDED,
        })
    }
}

/// This process's limit as it is now, when it is too low for the hub's links.
/// Nothing when the system does not tell it.
pub fn too_low() -> Option<LowLimit> {
    LowLimit::of(current().ok()?.rlim_cur)
}

/// A process's open-file limit, before and after [`raise`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenFileLimit {
    /// The soft limit the process had.
    was: libc::rlim_t,
    /// The soft limit it has.
    soft: libc::rlim_t,
    /// The hard limit, which the soft one can't pass.
    hard: libc::rlim_t,
}

impl OpenFileLimit {
    /// Whether the hub's links fit beside the rest of the process.
    fn covers_hub(&self) -> bool {
        LowLimit::of(self.soft).is_none()
    }
}

impl fmt::Display for OpenFileLimit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.soft == self.was {
            write!(formatter, "open-file limit {} kept", self.soft)?;
        } else {
            write!(formatter, "open-file limit {} -> {}", self.was, self.soft)?;
        }
        if self.hard == libc::RLIM_INFINITY {
            write!(formatter, " (hard limit: unlimited)")
        } else {
            write!(formatter, " (hard limit: {})", self.hard)
        }
    }
}

/// The soft limit to ask for, or `None` to keep `soft`. Never lower.
fn wanted(soft: libc::rlim_t, hard: libc::rlim_t) -> Option<libc::rlim_t> {
    let most = TARGET.min(hard);
    (most > soft).then_some(most)
}

/// Raise this process's soft open-file limit towards its hard limit, to
/// [`TARGET`] at most. A higher soft limit is kept. The processes it starts
/// from then on inherit the limit it has.
fn raise() -> std::io::Result<OpenFileLimit> {
    let mut limit = current()?;
    let was = limit.rlim_cur;
    if let Some(wanted) = wanted(limit.rlim_cur, limit.rlim_max) {
        limit.rlim_cur = wanted;
        // SAFETY: setrlimit only reads the limit it is given.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    let now = current()?;
    Ok(OpenFileLimit {
        was,
        soft: now.rlim_cur,
        hard: now.rlim_max,
    })
}

fn current() -> std::io::Result<libc::rlimit> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit only writes the limit it is given.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(limit)
}

/// [`raise`], and report a limit that stays too low. A host calls it once,
/// when it starts, before it opens any of the hub's links.
pub fn raise_at_startup() {
    report_if_low(raise());
}

fn report_if_low(raised: std::io::Result<OpenFileLimit>) {
    let low = |limit| HubTrouble::OpenFilesLow {
        limit,
        needed: NEEDED,
    };
    match raised {
        Ok(limit) if limit.covers_hub() => {}
        Ok(limit) => report(low(Some(limit.soft)), None, &limit),
        Err(error) => {
            // What it could not raise may be enough as it is.
            let soft = current().ok().map(|limit| limit.rlim_cur);
            if soft.is_none_or(|soft| LowLimit::of(soft).is_some()) {
                report(low(soft), error.raw_os_error(), &error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trouble::take_reported;
    use std::net::{TcpListener, TcpStream};
    use std::os::fd::OwnedFd;
    use std::process::{Command, Output};

    const UNLIMITED: libc::rlim_t = libc::RLIM_INFINITY;

    #[test]
    fn the_soft_limit_rises_to_the_target_while_the_hard_limit_allows() {
        assert_eq!(wanted(256, UNLIMITED), Some(TARGET));
        assert_eq!(wanted(1024, 524_288), Some(TARGET));
    }

    #[test]
    fn a_hard_limit_below_the_target_is_as_far_as_it_rises() {
        assert_eq!(wanted(256, 2048), Some(2048));
        assert_eq!(wanted(256, 256), None);
    }

    #[test]
    fn a_soft_limit_at_or_above_the_target_is_kept() {
        assert_eq!(wanted(TARGET, UNLIMITED), None);
        assert_eq!(wanted(1_048_576, UNLIMITED), None);
    }

    #[test]
    fn the_log_says_what_changed_and_what_bounds_it() {
        let raised = OpenFileLimit {
            was: 256,
            soft: TARGET,
            hard: UNLIMITED,
        };
        assert_eq!(
            raised.to_string(),
            "open-file limit 256 -> 4096 (hard limit: unlimited)"
        );
        let kept = OpenFileLimit {
            was: 1024,
            soft: 1024,
            hard: 1024,
        };
        assert_eq!(
            kept.to_string(),
            "open-file limit 1024 kept (hard limit: 1024)"
        );
    }

    #[test]
    fn the_hub_is_covered_from_what_it_needs_up() {
        let at = |soft| OpenFileLimit {
            was: MACOS_LAUNCH_LIMIT,
            soft,
            hard: UNLIMITED,
        };
        assert!(at(TARGET).covers_hub());
        assert!(at(NEEDED).covers_hub());
        assert!(!at(NEEDED - 1).covers_hub());
        assert!(!at(MACOS_LAUNCH_LIMIT).covers_hub());
    }

    #[test]
    fn only_a_limit_that_stays_too_low_is_reported() {
        let at = |soft| OpenFileLimit {
            was: MACOS_LAUNCH_LIMIT,
            soft,
            hard: soft,
        };
        let _ = take_reported();
        report_if_low(Ok(at(NEEDED)));
        assert_eq!(take_reported(), []);
        report_if_low(Ok(at(NEEDED - 1)));
        let low = HubTrouble::OpenFilesLow {
            limit: Some(NEEDED - 1),
            needed: NEEDED,
        };
        assert_eq!(take_reported(), [(low, None)]);
    }

    /// The hub's links at their most fit once the limit is raised: in a process
    /// that starts as macOS starts an app, beside the rest of the process.
    #[test]
    fn the_hubs_links_at_their_most_fit_once_the_limit_is_raised() {
        let output = in_a_fresh_process(Start::Raised);
        assert!(output.status.success(), "{}", described(&output));
    }

    /// What the first one fixes, and why it can't pass by holding too few: left
    /// at the limit macOS starts an app with, the same process runs out of files
    /// on the hub's links alone.
    #[test]
    fn the_hubs_links_at_their_most_do_not_fit_in_the_limit_macos_starts_with() {
        let output = in_a_fresh_process(Start::AsLaunched);
        assert!(!output.status.success(), "{}", described(&output));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("EMFILE holding the hub's links"),
            "{}",
            described(&output)
        );
    }

    /// What the two tests above run, alone in a process of its own: a limit
    /// is the whole process's, and other tests open files too.
    #[test]
    #[ignore = "run in a process of its own by the tests above"]
    fn hold_the_hubs_links_at_their_most() {
        let Ok(start) = std::env::var(START) else {
            return;
        };
        lower_soft_limit_to(MACOS_LAUNCH_LIMIT);
        if start == "raised" {
            let limit = raise().unwrap();
            assert!(limit.covers_hub(), "{limit}");
        }
        let mut held = Vec::new();
        ran_out_unless(hold_the_hubs_links(&mut held), "the hub's links");
        assert_eq!(held.len(), HUB_LINKS);
        ran_out_unless(hold_the_rest(&mut held), "the rest of the process");
        assert_eq!(held.len(), HUB_LINKS + REST_OF_PROCESS);
    }

    fn ran_out_unless(held: std::io::Result<()>, what: &str) {
        if let Err(error) = held {
            assert_eq!(error.raw_os_error(), Some(libc::EMFILE), "{what}: {error}");
            panic!("EMFILE holding {what}: {error}");
        }
    }

    const START: &str = "DURE_OPEN_FILES_TEST_START";

    /// What launchd gives an app it starts on macOS.
    const MACOS_LAUNCH_LIMIT: libc::rlim_t = 256;

    enum Start {
        Raised,
        AsLaunched,
    }

    fn in_a_fresh_process(start: Start) -> Output {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "open_files::tests::hold_the_hubs_links_at_their_most",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(
                START,
                match start {
                    Start::Raised => "raised",
                    Start::AsLaunched => "as-launched",
                },
            )
            .output()
            .unwrap()
    }

    fn described(output: &Output) -> String {
        format!(
            "{}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    fn lower_soft_limit_to(soft: libc::rlim_t) {
        let mut limit = current().unwrap();
        limit.rlim_cur = soft.min(limit.rlim_max);
        // SAFETY: setrlimit only reads the limit it is given.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) }, 0);
    }

    /// Each link's connections at their most, as connected sockets with as many
    /// clones as one holds, and the link's own beside them.
    fn hold_the_hubs_links(held: &mut Vec<OwnedFd>) -> std::io::Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        for link in LINKS {
            for _ in 0..link.connections {
                // The caller's end is another process's, as a phone's is.
                drop(TcpStream::connect(address)?);
                let (served, _) = listener.accept()?;
                for _ in 1..link.each {
                    held.push(served.try_clone()?.into());
                }
                held.push(served.into());
            }
            for _ in 0..link.own {
                held.push(listener.try_clone()?.into());
            }
        }
        Ok(())
    }

    /// The rest of the process at what it may hold, as open files.
    fn hold_the_rest(held: &mut Vec<OwnedFd>) -> std::io::Result<()> {
        for _ in 0..REST_OF_PROCESS {
            held.push(std::fs::File::open("/dev/null")?.into());
        }
        Ok(())
    }
}
