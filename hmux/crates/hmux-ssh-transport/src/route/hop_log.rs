//! Where a jump chain stopped, read from what each hop's `ssh` logged.
//!
//! Every hop of a chain is an `ssh` of its own with a log of its own
//! (`chain`), so what one of them says is never taken for another's. OpenSSH
//! logs in to them in order, and each carries the next one's connection.
//!
//! A jump host is named only on evidence that it was the one, since naming
//! another machine is worse than naming none:
//!
//! - its own `ssh` says that it failed there, or ended with nothing in front of
//!   it;
//! - the hop before it says that its server could not connect to it;
//! - nothing came from it, the way to it was open, and it was given a fair
//!   time.
//!
//! Anything else is [`Stopped::Unclear`]. Such are a hop whose own
//! `ProxyCommand` never got there, a server that refuses to carry a connection
//! (old ones say so for a name they can't find, too), and a connection the
//! person has open already (`ControlPath`), which does not tell a hop that
//! rides on it why the next one was not reached. A hop's server that freezes
//! right after the login is the one case left: the next hop did not answer.
//!
//! The logs are OpenSSH's, in its fixed English words. They hold accounts and
//! addresses, and text a server sent, so nothing of them leaves this module:
//! it answers with a hop's name in the person's own configuration and a kind of
//! failure.

use crate::error::{FailedJumpHost, JumpHostFailure, UNCLEAR};
use crate::host_key::ServerConnection;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How much of a log is read: its start, where a hop dials and logs in. That
/// is a few kilobytes.
const MAX_LOG_BYTES: u64 = 256 * 1024;

/// How long a hop must have been waited for before it is said not to answer.
/// The hops share the route's time, so the last one can be left with too
/// little of it by slow ones before it.
const FAIR_WAIT: Duration = Duration::from_secs(2);

/// One hop, and where its `ssh` logs.
#[derive(Debug)]
pub(super) struct HopLog {
    /// The hop as the person's configuration writes it.
    pub(super) name: String,
    pub(super) path: PathBuf,
    /// Whether it can ride on a connection the person has open already.
    pub(super) may_share: bool,
}

/// Where a chain stopped.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Stopped {
    JumpHost(FailedJumpHost),
    /// Past every jump host: the last one's server could not connect to the
    /// server.
    Server(JumpHostFailure),
    /// Past every jump host, and nothing says more.
    PastEveryHop,
    /// On the way, at a jump host or at the server, and nothing proves which.
    Unclear,
}

impl Stopped {
    /// Why, in words, where something says so.
    pub(super) fn why(&self) -> Option<String> {
        match self {
            Self::JumpHost(jump_host) => Some(jump_host.to_string()),
            Self::Server(failure) => Some(
                match failure {
                    JumpHostFailure::Refused => "the connection was refused",
                    JumpHostFailure::TimedOut => "the server did not answer in time",
                    JumpHostFailure::NotFound => "the last jump host finds no address for it",
                    _ => "the last jump host could not connect to it",
                }
                .to_string(),
            ),
            Self::PastEveryHop => None,
            Self::Unclear => Some(UNCLEAR.to_string()),
        }
    }
}

/// Where the chain of `hops` stopped. `waiting_since` is when it was started,
/// where it is still running: it is at a hop that has not answered yet.
pub(super) fn stopped(hops: &[HopLog], waiting_since: Option<SystemTime>) -> Stopped {
    let read: Vec<Hop> = hops.iter().map(Hop::read).collect();
    let at = |index: usize, failure: JumpHostFailure| {
        hops.get(index).map_or(Stopped::Server(failure), |hop| {
            Stopped::JumpHost(FailedJumpHost {
                name: hop.name.clone(),
                failure,
            })
        })
    };
    for (index, hop) in read.iter().enumerate() {
        let later = &read[index + 1..];
        match hop.said {
            Some(Said::Failed(failure)) => return at(index, failure),
            Some(Said::CouldNotConnect(failure)) => return at(index + 1, failure),
            Some(Said::NotCarried) => return Stopped::Unclear,
            Some(Said::GaveUp) | None => {}
        }
        // A hop that rides on an open connection says nothing of itself, but
        // carried a later one whose server spoke.
        if hop.got_past || (hop.way == Way::Unsaid && later.iter().any(|hop| hop.heard)) {
            continue;
        }
        // Whether this hop was really being reached. Each later one is, through
        // the hop before it. The first one's own `ProxyCommand` may not be past
        // what is in front of it.
        let its_turn = hop.heard
            || match hop.way {
                Way::Direct => true,
                Way::Through => index > 0,
                Way::Unsaid => false,
            };
        let silent = match waiting_since {
            Some(started) => waited_fairly(hops, index, started),
            // It ended because this hop or a later one gave up waiting for it.
            None => read[index..]
                .iter()
                .any(|hop| hop.said == Some(Said::GaveUp)),
        };
        return if its_turn && silent {
            at(index, JumpHostFailure::TimedOut)
        } else if waiting_since.is_none() && hop.way == Way::Direct {
            // Nothing is in front of it, so it ended there.
            at(index, JumpHostFailure::Other)
        } else {
            Stopped::Unclear
        };
    }
    Stopped::PastEveryHop
}

/// Whether a connection to the server behind `hops` may have stood. None did
/// where a machine on the way could not connect to the next one, or this
/// computer still dialled the first hop when time ran out for the route, still
/// `waiting`, or for a later hop. A silent one may have taken the connection.
pub(super) fn connection(hops: &[HopLog], waiting: bool) -> ServerConnection {
    let read: Vec<Hop> = hops.iter().map(Hop::read).collect();
    let timed_out = waiting || read.iter().any(|hop| hop.said == Some(Said::GaveUp));
    let never_stood = read.iter().any(|hop| hop.dial_failed)
        || (timed_out && read.first().is_some_and(|first| first.dials));
    ServerConnection::unless(never_stood)
}

/// Whether the hop at `index` of a chain started at `started` was waited for
/// long enough to say that it does not answer. Its turn came when the hop
/// before it logged in, the last thing that one logs while it carries.
fn waited_fairly(hops: &[HopLog], index: usize, started: SystemTime) -> bool {
    let its_turn = index
        .checked_sub(1)
        .and_then(|before| std::fs::metadata(&hops[before].path).ok()?.modified().ok())
        .unwrap_or(started);
    SystemTime::now()
        .duration_since(its_turn)
        .is_ok_and(|waited| waited >= FAIR_WAIT)
}

/// What one hop's log tells.
#[derive(Debug)]
struct Hop {
    way: Way,
    /// Its server spoke.
    heard: bool,
    /// It logged in, or the connection it shares reached the next one.
    got_past: bool,
    /// It dials its server itself, and no connection stood yet.
    dials: bool,
    /// It could not connect to its server, or its server to the next one.
    dial_failed: bool,
    said: Option<Said>,
}

/// How a hop goes to its server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Way {
    /// It dials it itself.
    Direct,
    /// Through the hop before it, or a `ProxyCommand` of its own.
    Through,
    /// It rides on an open connection, or did not get as far as saying.
    Unsaid,
}

/// What a hop says went wrong.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Said {
    /// It failed itself.
    Failed(JumpHostFailure),
    /// Its server could not connect to the next one.
    CouldNotConnect(JumpHostFailure),
    /// The next one's connection was not carried: its server does not allow it,
    /// or the connection it shares does not say why.
    NotCarried,
    /// It stopped waiting, after the time the person's configuration gives.
    GaveUp,
}

impl Hop {
    fn read(hop: &HopLog) -> Self {
        let log = read_log(&hop.path);
        let lines = || log.lines().map(str::trim).filter(|line| !line.is_empty());
        let says = |starts: &[&str]| {
            lines().any(|line| starts.iter().any(|start| line.starts_with(start)))
        };
        let way = if says(&["debug1: Executing proxy command: "]) {
            Way::Through
        } else if says(&[
            "debug1: Connecting to ",
            // It looked for a connection to share, and found none.
            "debug1: Control socket ",
            "Control socket ",
        ]) || (!hop.may_share && lines().next().is_some())
        {
            Way::Direct
        } else {
            Way::Unsaid
        };
        let got_past = says(&[
            "Authenticated to ",
            "debug1: mux_client_request_stdio_fwd: master session id: ",
        ]);
        let heard = got_past || says(&["debug1: Remote protocol version "]);
        let connected = heard || says(&["debug1: Connection established."]);
        Self {
            way,
            heard,
            got_past,
            dials: !connected && says(&["debug1: Connecting to "]),
            dial_failed: lines().any(|line| could_not_connect(line, connected)),
            said: lines().find_map(went_wrong),
        }
    }
}

/// Nothing for a log that can't be read: its `ssh` never started.
fn read_log(path: &Path) -> String {
    let mut bytes = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = file.take(MAX_LOG_BYTES).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// What `line` of a hop's log says went wrong, if anything.
fn went_wrong(line: &str) -> Option<Said> {
    if let Some((_, why)) = line
        .strip_prefix("channel ")
        .and_then(|line| line.split_once(": open failed: "))
    {
        // Only this one says that the next one could not be connected to. Some
        // servers give it no reason.
        return Some(match why.strip_prefix("connect failed") {
            Some(why) => Said::CouldNotConnect(reason(why)),
            None => Said::NotCarried,
        });
    }
    if line.starts_with("Stdio forwarding request failed") {
        return Some(Said::NotCarried);
    }
    if line.starts_with("Connection ") && line.contains(" timed out") {
        return Some(Said::GaveUp);
    }
    let failure = if line == "Host key verification failed." {
        JumpHostFailure::HostKey
    } else if line.contains(": Permission denied (")
        || line.ends_with(": Too many authentication failures")
    {
        JumpHostFailure::SignIn
    } else if line.starts_with("Timeout, server ") {
        JumpHostFailure::TimedOut
    } else if let Some(why) = line.strip_prefix("ssh: ") {
        // `ssh: connect to host …` and `ssh: Could not resolve hostname …`.
        reason(why)
    } else if ended_by_its_server(line) {
        JumpHostFailure::Other
    } else {
        return None;
    };
    Some(Said::Failed(failure))
}

/// Whether `line` says that no connection stood: the hop's own to its server,
/// unless it is `connected`, or its server's to the next one. Only a reason
/// that proves it counts, and some servers give none.
fn could_not_connect(line: &str, connected: bool) -> bool {
    const NO_WAY: [&str; 3] = ["No route to host", "unreachable", "Host is down"];
    let why = match line.strip_prefix("ssh: ") {
        Some(why) => (!connected).then_some(why),
        None => line
            .strip_prefix("channel ")
            .and_then(|line| line.split_once(": open failed: connect failed: "))
            .map(|(_, why)| why),
    };
    why.is_some_and(|why| {
        reason(why) != JumpHostFailure::Other || NO_WAY.iter().any(|said| why.contains(said))
    })
}

/// Whether `line` says that the hop's server ended the connection. Over
/// another hop `ssh` knows no address for it, and the hop before it may have
/// ended instead.
fn ended_by_its_server(line: &str) -> bool {
    ["Connection closed by ", "Connection reset by "]
        .iter()
        .any(|start| line.starts_with(start))
        && !line.contains(" by UNKNOWN port ")
}

/// The kind of failure the system's words for one name.
fn reason(words: &str) -> JumpHostFailure {
    const NO_SUCH_NAME: [&str; 5] = [
        "Could not resolve hostname",
        "not known",
        "name resolution",
        "No address associated with",
        "No such host",
    ];
    if words.contains("Connection refused") {
        JumpHostFailure::Refused
    } else if words.contains("timed out") {
        JumpHostFailure::TimedOut
    } else if NO_SUCH_NAME.iter().any(|said| words.contains(said)) {
        JumpHostFailure::NotFound
    } else {
        JumpHostFailure::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use JumpHostFailure::{HostKey, NotFound, Other, Refused, SignIn, TimedOut};

    const DIALS: &str =
        "debug1: OpenSSH_10.3p1\ndebug1: Connecting to 10.0.0.5 [10.0.0.5] port 22.\n";
    const THROUGH: &str = "debug1: OpenSSH_10.3p1\n\
                           debug1: Executing proxy command: exec 'ssh' -F /p -W '[10.0.0.6]:22' a\n";
    const SPOKE: &str =
        "debug1: Remote protocol version 2.0, remote software version OpenSSH_10.3\n";
    const LOGGED_IN: &str = "Authenticated to 10.0.0.5 ([10.0.0.5]:22) using \"publickey\".\n";
    /// What a hop says once the one before it is gone, or its own server ended
    /// the connection without a word.
    const LEFT_ALONE: &str = "kex_exchange_identification: Connection closed by remote host\r\n\
                              Connection closed by UNKNOWN port 65535\r\n";
    const KEY_CHANGED: &str = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
                               Host key for b has changed and you have requested strict checking.\r\n\
                               Host key verification failed.\r\n";
    const DENIED: &str = "dev@10.0.0.6: Permission denied (publickey).\r\n";
    const GAVE_UP: &str = "Connection timed out during banner exchange\r\n";

    /// A chain of hops named `a`, `b`, … that logged `logs`.
    struct Chain {
        hops: Vec<HopLog>,
        _folder: tempfile::TempDir,
    }

    impl Chain {
        fn new(logs: &[&str]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let hops = logs
                .iter()
                .zip(["a", "b", "c"])
                .enumerate()
                .map(|(index, (log, name))| {
                    let path = folder.path().join(name);
                    std::fs::write(&path, log).unwrap();
                    HopLog {
                        name: name.into(),
                        path,
                        may_share: index > 0,
                    }
                })
                .collect();
            Self {
                hops,
                _folder: folder,
            }
        }

        /// `a` has a connection it can share.
        fn sharing(logs: &[&str]) -> Self {
            let mut chain = Self::new(logs);
            chain.hops[0].may_share = true;
            chain
        }

        fn ended(&self) -> Stopped {
            stopped(&self.hops, None)
        }

        /// Where it is while it still runs, started `waited` ago. Each hop
        /// logged that long ago too, so every one was given the time.
        fn after(&self, waited: Duration) -> Stopped {
            let started = SystemTime::now() - waited;
            for hop in &self.hops {
                let log = File::options().write(true).open(&hop.path).unwrap();
                log.set_modified(started).unwrap();
            }
            stopped(&self.hops, Some(started))
        }
    }

    fn at(name: &str, failure: JumpHostFailure) -> Stopped {
        Stopped::JumpHost(FailedJumpHost {
            name: name.into(),
            failure,
        })
    }

    #[test]
    fn names_the_first_hop_by_what_it_says() {
        let left_alone = format!("{THROUGH}{LEFT_ALONE}");
        for (said, failure) in [
            (
                "ssh: connect to host 10.0.0.5 port 22: Connection refused\r\n",
                Refused,
            ),
            (
                "ssh: connect to host 10.0.0.5 port 22: Operation timed out\r\n",
                TimedOut,
            ),
            (
                "ssh: Could not resolve hostname a: Name or service not known\r\n",
                NotFound,
            ),
            (KEY_CHANGED, HostKey),
            (DENIED, SignIn),
            (
                "Received disconnect from 10.0.0.5 port 22:2: Too many authentication failures\r\n\
                 Disconnected from 10.0.0.5 port 22\r\n",
                SignIn,
            ),
            (
                "ssh: connect to host 10.0.0.5 port 22: No route to host\r\n",
                Other,
            ),
            (
                "kex_exchange_identification: read: Connection reset by peer\r\n\
                 Connection reset by 10.0.0.5 port 22\r\n",
                Other,
            ),
            (GAVE_UP, TimedOut),
            // It ended without a reason, with nothing in front of it.
            ("", Other),
        ] {
            let first = format!("{DIALS}{said}");
            assert_eq!(
                Chain::new(&[&first, &left_alone]).ended(),
                at("a", failure),
                "{said}"
            );
        }
        // The last hop's ConnectTimeout ran out on the silent one before it.
        let gave_up = format!("{THROUGH}{GAVE_UP}");
        assert_eq!(Chain::new(&[DIALS, &gave_up]).ended(), at("a", TimedOut));
    }

    /// The second hop is dialled from the first one's server, which says how
    /// that went; what happens on the connection the second one logs itself.
    #[test]
    fn names_a_later_hop_on_what_it_or_the_one_before_it_says() {
        let past = |said: &str| format!("{DIALS}{SPOKE}{LOGGED_IN}{said}");
        let left_alone = format!("{THROUGH}{LEFT_ALONE}");
        for (why, stopped) in [
            ("connect failed: Connection refused", at("b", Refused)),
            ("connect failed: Connection timed out", at("b", TimedOut)),
            (
                "connect failed: Temporary failure in name resolution",
                at("b", NotFound),
            ),
            // Some servers give no reason.
            ("connect failed: ", at("b", Other)),
            // The first one's server may forbid it, and old ones answer the
            // same for a name they can't find.
            ("administratively prohibited: open failed", Stopped::Unclear),
        ] {
            let first = past(&format!(
                "channel 0: open failed: {why}\r\nstdio forwarding failed\r\n"
            ));
            assert_eq!(Chain::new(&[&first, &left_alone]).ended(), stopped, "{why}");
        }
        let ended = past("Killed by signal 1.\r\n");
        for (said, stopped) in [
            (KEY_CHANGED, at("b", HostKey)),
            (DENIED, at("b", SignIn)),
            (GAVE_UP, at("b", TimedOut)),
            // The second one's server ended it, or the first one lost its own,
            // which OpenSSH does not log.
            (LEFT_ALONE, Stopped::Unclear),
        ] {
            let second = format!("{THROUGH}{said}");
            assert_eq!(Chain::new(&[&ended, &second]).ended(), stopped, "{said}");
        }
        let froze = past("Timeout, server 10.0.0.5 not responding.\r\n");
        assert_eq!(
            Chain::new(&[&froze, &left_alone]).ended(),
            at("a", TimedOut)
        );
    }

    #[test]
    fn a_hop_does_not_answer_only_after_a_fair_wait_for_it() {
        let past = format!("{DIALS}{SPOKE}{LOGGED_IN}");
        for (chain, name) in [
            (Chain::new(&[DIALS, THROUGH]), "a"),
            (Chain::new(&[&past, THROUGH]), "b"),
            // Some releases log nothing while they look a name up.
            (Chain::new(&["debug1: OpenSSH_9.6p1\n", THROUGH]), "a"),
        ] {
            assert_eq!(chain.after(FAIR_WAIT), at(name, TimedOut));
            assert_eq!(chain.after(FAIR_WAIT / 2), Stopped::Unclear);
        }
        // The first hop took nearly all of the time there was.
        let slow_first = Chain::new(&[&past, THROUGH]);
        let started = SystemTime::now() - FAIR_WAIT * 2;
        assert_eq!(stopped(&slow_first.hops, Some(started)), Stopped::Unclear);
    }

    /// What its own `ProxyCommand` goes through is not a jump host Dure knows.
    #[test]
    fn a_first_hop_behind_a_command_is_named_only_once_its_server_spoke() {
        let never_there = format!("{THROUGH}{LEFT_ALONE}");
        let gave_up = format!("{THROUGH}{GAVE_UP}");
        for first in [&never_there, &gave_up] {
            assert_eq!(Chain::new(&[first, &never_there]).ended(), Stopped::Unclear);
        }
        assert_eq!(
            Chain::new(&[THROUGH, THROUGH]).after(FAIR_WAIT),
            Stopped::Unclear
        );
        let refused = format!("{THROUGH}{SPOKE}{DENIED}");
        assert_eq!(
            Chain::new(&[&refused, &never_there]).ended(),
            at("a", SignIn)
        );
    }

    #[test]
    fn a_hop_on_a_shared_connection_is_named_only_where_a_log_proves_it() {
        let shares = "debug1: OpenSSH_9.6p1\ndebug1: Reading configuration data /p\n";
        let reached =
            format!("{shares}debug1: mux_client_request_stdio_fwd: master session id: 4\n");
        assert_eq!(
            Chain::sharing(&[&reached, THROUGH]).after(FAIR_WAIT),
            at("b", TimedOut)
        );
        for (said, failure) in [(KEY_CHANGED, HostKey), (DENIED, SignIn)] {
            let second = format!("{THROUGH}{SPOKE}{said}");
            assert_eq!(Chain::sharing(&[shares, &second]).ended(), at("b", failure));
        }
        // It found no connection to share.
        for alone in [
            "debug1: Control socket \"/cm\" does not exist\n",
            "Control socket connect(/cm): Connection refused\r\n",
        ] {
            let first = format!("{shares}{alone}");
            assert_eq!(
                Chain::sharing(&[&first, THROUGH]).after(FAIR_WAIT),
                at("a", TimedOut)
            );
        }
        // It may wait for its own name, or for the next one.
        assert_eq!(
            Chain::sharing(&[shares, THROUGH]).after(FAIR_WAIT),
            Stopped::Unclear
        );
        // Its server may forbid it, or the next one refuse it, be it a jump
        // host or the server itself.
        let refused =
            format!("{shares}Stdio forwarding request failed: Session open refused by peer\r\n");
        let left_alone = format!("{THROUGH}{LEFT_ALONE}");
        for logs in [vec![refused.as_str(), &left_alone], vec![&refused]] {
            assert_eq!(Chain::sharing(&logs).ended(), Stopped::Unclear);
        }
        // No `ssh` started.
        assert_eq!(Chain::sharing(&["", ""]).ended(), Stopped::Unclear);
    }

    #[test]
    fn a_server_past_every_hop_is_not_a_jump_host_that_failed() {
        let first = format!("{DIALS}{SPOKE}{LOGGED_IN}");
        let last = format!("{THROUGH}{SPOKE}{LOGGED_IN}");
        let refused = format!(
            "{last}channel 0: open failed: connect failed: Connection refused\r\n\
             stdio forwarding failed\r\n"
        );
        let chain = Chain::new(&[&first, &refused]);
        assert_eq!(chain.ended(), Stopped::Server(Refused));
        assert_eq!(
            chain.ended().why().as_deref(),
            Some("the connection was refused")
        );
        let chain = Chain::new(&[&first, &last]);
        for stopped in [chain.ended(), chain.after(FAIR_WAIT)] {
            assert_eq!(stopped, Stopped::PastEveryHop);
            assert_eq!(stopped.why(), None);
        }
    }

    /// Whether a connection to the server behind the chain of `logs`, which
    /// ended or is `waiting`, may have stood.
    fn stood(logs: &[&str], waiting: bool) -> bool {
        connection(&Chain::new(logs).hops, waiting) == ServerConnection::MayHaveStood
    }

    #[test]
    fn no_connection_stood_only_where_a_machine_on_the_way_says_so() {
        const CONNECTED: &str = "debug1: Connection established.\n";
        let past = format!("{DIALS}{CONNECTED}{SPOKE}{LOGGED_IN}");
        for (why, may_have_stood) in [
            ("Connection refused", false),
            ("Connection timed out", false),
            ("No route to host", false),
            ("Network is unreachable", false),
            ("Host is down", false),
            ("Name or service not known", false),
            // It took the connection first, or the reason is not known.
            ("Connection reset by peer", true),
            ("Too many open files", true),
            ("", true),
        ] {
            let next = format!("{past}channel 0: open failed: connect failed: {why}\r\n");
            assert_eq!(stood(&[&next], false), may_have_stood, "{why}");
            assert_eq!(stood(&[&next, THROUGH], false), may_have_stood, "{why}");
            let own = format!("{DIALS}ssh: connect to host 10.0.0.5 port 22: {why}\r\n");
            assert_eq!(stood(&[&own, THROUGH], false), may_have_stood, "{why}");
        }
        let forbidden = format!(
            "{past}channel 0: open failed: administratively prohibited: Connection refused\r\n"
        );
        assert!(stood(&[&forbidden], false));
        let unnamed = "ssh: Could not resolve hostname a: Name or service not known\r\n";
        assert!(!stood(&[unnamed, THROUGH], false));
    }

    #[test]
    fn a_hop_that_did_not_answer_may_have_taken_the_connection() {
        let connected = format!("{DIALS}debug1: Connection established.\n");
        let past = format!("{connected}{SPOKE}{LOGGED_IN}");
        // This computer's own dial of the first hop was still going on.
        assert!(!stood(&[DIALS, THROUGH], true));
        for logs in [
            [connected.as_str(), THROUGH],
            [&past, THROUGH],
            // It did not get as far as dialling.
            ["debug1: OpenSSH_9.6p1\n", THROUGH],
        ] {
            assert!(stood(&logs, true), "{logs:?}");
        }
        // Or a later hop gave up waiting for it.
        let gave_up = format!("{THROUGH}{GAVE_UP}");
        assert!(!stood(&[DIALS, &gave_up], false));
        assert!(stood(&[&connected, &gave_up], false));
        // It answered, and refused or was refused.
        for said in [KEY_CHANGED, DENIED] {
            let first = format!("{connected}{SPOKE}{said}");
            assert!(stood(&[&first, THROUGH], false), "{said}");
        }
        // Its `ssh` ended while it dialled, and nothing says why.
        assert!(stood(&[DIALS, THROUGH], false));
    }
}
